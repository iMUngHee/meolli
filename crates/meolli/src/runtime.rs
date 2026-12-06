//! Runs the durable Discord event consumer and its independent Gateway socket.

mod history;
pub(crate) mod relay;
mod relay_delivery;
mod surface;

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use meolli_discord::gateway::{self, Dispatch, Event, GatewayConfig, ResumeCheckpoint, Work};
use meolli_discord::{DiscordClient, Snowflake};
use meolli_store::{Checkpoint, DispatchCommit, Record, Store};
use serde_json::json;
use tokio::sync::{mpsc, oneshot, watch};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

enum Job {
    Gateway(Work),
    History(history::Progress),
    Relay,
}

struct Runtime {
    discord: Arc<DiscordClient>,
    store: Store,
    checkpoint: Option<Checkpoint>,
    history_session: Option<String>,
    surfaces: surface::Surfaces,
    relay: Option<relay::Bridge>,
}

pub(crate) fn serve(
    seed: Option<&Path>,
    place: Option<Snowflake>,
    agent: Option<&str>,
) -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_target(false)
        .try_init()
        .map_err(|_source| "could not initialize Discord service diagnostics")?;
    let path = state_path()?;
    let _lock = lock_state(&path)?;
    let (target, token) = crate::live::configuration()?;
    let discord = Arc::new(DiscordClient::new(target, &token)?);
    discord.verify_place(discord.home_channel())?;
    let discovery = discord.gateway_info()?;
    let socket = GatewayConfig::new(&discovery.url, &token)?;
    let mut store = Store::open(&path)?;
    store.recover_callbacks(now_ms()?)?;
    let checkpoint = store.checkpoint()?;
    let surfaces = surface::Surfaces::load(&store)?;
    let default_agent = agent.or_else(|| discord.default_agent()).map(str::to_owned);
    let relay = default_agent
        .as_deref()
        .map(|alias| relay::Bridge::open(&store, alias))
        .transpose()?;
    let mut service = Runtime {
        discord,
        store,
        checkpoint,
        history_session: None,
        surfaces,
        relay,
    };
    if let Some(file) = seed {
        let body = crate::read_body(Some(file))?;
        service.surfaces.publish(
            &mut service.store,
            &service.discord,
            default_agent.as_deref().unwrap_or("local-preview"),
            place.unwrap_or_else(|| service.discord.home_channel()),
            &body,
        )?;
    }
    service
        .surfaces
        .recover_sends(&mut service.store, &service.discord)?;
    service
        .surfaces
        .flush(&mut service.store, &service.discord)?;
    drive(service, socket)
}

fn drive(mut service: Runtime, socket: GatewayConfig) -> Result<()> {
    let (work_tx, mut work_rx) = mpsc::channel(128);
    let (history_tx, mut history_rx) = mpsc::channel(16);
    let (checkpoint_tx, checkpoint_rx) = watch::channel(service.resume_checkpoint()?);
    let (stop_tx, mut stop_rx) = watch::channel(false);
    let driver = std::thread::Builder::new()
        .name("meolli-gateway".into())
        .spawn(move || {
            let executor = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let result = executor.block_on(async {
                let (socket_stop, socket_stopped) = oneshot::channel();
                let run = gateway::run(socket, work_tx, checkpoint_rx, socket_stopped);
                tokio::pin!(run);
                tokio::select! {
                    result = &mut run => result,
                    () = async {
                        tokio::select! {
                            _ = tokio::signal::ctrl_c() => {}
                            _ = stop_rx.changed() => {}
                        }
                    } => {
                        let _ = socket_stop.send(());
                        run.await
                    }
                }
            });
            result.map_err(std::io::Error::other)
        })?;
    let events = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    let mut relay_tick = events.block_on(async {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(1));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        interval
    });
    let handled: Result<()> = (|| {
        service.start_history(&history_tx)?;
        loop {
            let job = events.block_on(async {
                tokio::select! {
                    biased;
                    work = work_rx.recv() => work.map(Job::Gateway),
                    history = history_rx.recv() => history.map(Job::History),
                    _ = relay_tick.tick(), if service.relay.is_some() => Some(Job::Relay),
                }
            });
            match job {
                Some(Job::Gateway(work)) => service.handle(work, &checkpoint_tx, &history_tx)?,
                Some(Job::History(history)) => service.finish_history(history)?,
                Some(Job::Relay) => {
                    if let Some(relay) = &mut service.relay
                        && let Err(error) =
                            relay.round(&mut service.store, &service.discord, &mut service.surfaces)
                    {
                        tracing::warn!(reason = %error, "pager relay round will be retried");
                    }
                }
                None => return Ok(()),
            }
        }
    })();
    let _ = stop_tx.send(true);
    drop(work_rx);
    drop(history_rx);
    let socket_result = driver
        .join()
        .map_err(|_source| "Discord Gateway worker stopped unexpectedly")?;
    handled?;
    Ok(socket_result?)
}

impl Runtime {
    fn resume_checkpoint(&self) -> Result<Option<ResumeCheckpoint>> {
        self.checkpoint
            .as_ref()
            .map(|point| {
                Ok(ResumeCheckpoint {
                    session_id: point.session.clone(),
                    resume_url: point.resume_url.clone(),
                    bot_user_id: point.bot.parse()?,
                    seq: u64::try_from(point.sequence)?,
                })
            })
            .transpose()
    }

    fn handle(
        &mut self,
        work: Work,
        committed: &watch::Sender<Option<ResumeCheckpoint>>,
        history: &mpsc::Sender<history::Progress>,
    ) -> Result<()> {
        match work {
            Work::PrepareIdentify(request) => {
                if let Some(old) = request.invalidate {
                    self.store.invalidate(&old)?;
                    if self
                        .checkpoint
                        .as_ref()
                        .is_some_and(|point| point.session == old)
                    {
                        self.checkpoint = None;
                        committed.send_replace(None);
                    }
                }
                let limit = self.discord.gateway_info()?.session_start_limit;
                let allowed = limit.remaining > 1 && limit.max_concurrency > 0;
                let _ = request.permit.send(allowed);
            }
            Work::Dispatch(dispatch) => {
                self.dispatch(*dispatch)?;
                committed.send_replace(self.resume_checkpoint()?);
                self.start_history(history)?;
            }
        }
        Ok(())
    }

    fn dispatch(&mut self, dispatch: Dispatch) -> Result<()> {
        let ready = matches!(&dispatch.event, Event::Ready);
        let resumed = matches!(&dispatch.event, Event::Resumed);
        let origin = dispatch.checkpoint;
        let sequence = i64::try_from(origin.seq)?;
        if self
            .checkpoint
            .as_ref()
            .is_some_and(|saved| saved.session == origin.session_id && saved.sequence >= sequence)
        {
            return Ok(());
        }
        let needs_history = matches!(dispatch.event, Event::Ready)
            || self
                .checkpoint
                .as_ref()
                .is_some_and(|saved| saved.needs_history);
        let checkpoint = Checkpoint {
            session: origin.session_id,
            resume_url: origin.resume_url,
            bot: origin.bot_user_id.to_string(),
            sequence,
            needs_history,
        };
        match dispatch.event {
            Event::MessageCreate(message) => {
                let record = if message.author.bot
                    || message.webhook_id.is_some()
                    || message.author.id == origin.bot_user_id
                    || !self.discord.user_allowed(message.author.id)
                {
                    None
                } else if self.discord.verify_place(message.channel_id).is_ok() {
                    Some(person_record(
                        message.id,
                        message.channel_id,
                        &message.author.id.to_string(),
                        &message.content,
                        &message
                            .attachments
                            .into_iter()
                            .map(|a| a.url)
                            .collect::<Vec<_>>(),
                    ))
                } else {
                    None
                };
                let place = message.channel_id.to_string();
                let id = message.id.to_string();
                if needs_history {
                    self.store
                        .buffer_message(&place, &id, record.as_ref(), &checkpoint)?;
                } else {
                    self.store.commit_dispatch(DispatchCommit {
                        checkpoint: Some(&checkpoint),
                        record: record.as_ref(),
                        cursor: record.as_ref().map(|_| (place.as_str(), id.as_str())),
                    })?;
                }
            }
            Event::InteractionCreate(event) => {
                self.surfaces
                    .interact(&mut self.store, &self.discord, &event, &checkpoint)?;
            }
            Event::MessageDelete(event) => {
                self.surfaces
                    .remove_message(&mut self.store, event.channel_id, event.id)?;
                self.store.commit_dispatch(DispatchCommit {
                    checkpoint: Some(&checkpoint),
                    ..DispatchCommit::default()
                })?;
            }
            Event::ChannelUpdate(_) | Event::GuildRoleUpdate(_) | Event::ThreadUpdate(_) => {
                if self
                    .discord
                    .verify_place(self.discord.home_channel())
                    .is_err()
                {
                    tracing::warn!("Discord home channel is suspended");
                }
                self.store.commit_dispatch(DispatchCommit {
                    checkpoint: Some(&checkpoint),
                    ..DispatchCommit::default()
                })?;
            }
            _ => self.store.commit_dispatch(DispatchCommit {
                checkpoint: Some(&checkpoint),
                ..DispatchCommit::default()
            })?,
        }
        self.checkpoint = Some(checkpoint);
        if ready {
            tracing::info!("Discord Gateway ready");
        }
        if resumed {
            tracing::info!("Discord Gateway resumed");
        }
        Ok(())
    }
}

fn person_record(
    id: Snowflake,
    place: Snowflake,
    author: &str,
    text: &str,
    attachments: &[String],
) -> Record {
    let body = meolli_agent::person_message(author, &place.to_string(), text, attachments);
    Record {
        origin: id.to_string(),
        place: place.to_string(),
        body: json!({
            "author": author, "text": text, "body": body,
        }),
    }
}

fn now_ms() -> Result<i64> {
    Ok(i64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    )?)
}

pub(crate) fn state_path() -> Result<PathBuf> {
    let home = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or(crate::home()?.join(".local/state"));
    let dir = home.join("meolli");
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
        builder.mode(0o700);
        builder.create(&dir)?;
        if std::fs::metadata(&dir)?.permissions().mode() & 0o077 != 0 {
            return Err("the meolli state directory must be accessible only by its owner".into());
        }
    }
    #[cfg(not(unix))]
    builder.create(&dir)?;
    Ok(dir.join("discord.sqlite"))
}

pub(crate) fn lock_state(path: &Path) -> Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600)
    };
    let file = options.open(path.with_extension("lock"))?;
    file.try_lock()
        .map_err(|error| format!("cannot lock the meolli state directory: {error}"))?;
    Ok(file)
}
