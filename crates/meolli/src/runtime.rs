//! Runs the durable Discord event consumer and its independent Gateway socket.

mod access;
mod backoff;
mod history;
mod mobile;
mod outbound;
mod recipients;
pub(crate) mod relay;
mod relay_delivery;
mod rooms;
mod surface;
#[cfg(test)]
mod tests;
mod web;
mod words;

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use meolli_discord::gateway::{self, Dispatch, Event, GatewayConfig, ResumeCheckpoint, Work};
use meolli_discord::{DiscordClient, ReplyReference, Snowflake, is_written};
use meolli_relay::Pager;
use meolli_store::{Checkpoint, DispatchCommit, Record, Store};
use meolli_web::LinkConfig;
use serde_json::json;
use tokio::sync::{mpsc, oneshot, watch};

use crate::files::Files;
use crate::streams::Streams;
use access::Access;
use backoff::Backoff;
use outbound::{Nudge, Outbound};
use surface::Surfaces;
use web::Web;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

enum Job {
    Gateway(Work),
    History(history::Progress),
    RetryHistory,
    OutboundLost,
}

/// The lane that stores Gateway events and answers interactions. Everything that can take
/// longer happens in the outbound lane.
struct Runtime {
    discord: Arc<DiscordClient>,
    store: Store,
    checkpoint: Option<Checkpoint>,
    floors: history::Floors,
    recovery: history::Recovery,
    surfaces: Arc<Surfaces>,
    access: Arc<Access>,
    web: Arc<Web>,
    outbound: Nudge,
}

/// What a running service connects to.
struct Endpoints {
    discord: DiscordClient,
    socket: GatewayConfig,
    state: PathBuf,
    pager: Pager,
    clients: mobile::Clients,
    /// The Worker that shows web views, once it is set up.
    web: Option<LinkConfig>,
}

/// A surface body to publish before the service starts taking events.
struct Seed {
    owner: String,
    place: Snowflake,
    body: String,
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
    let state = state_path()?;
    let _lock = lock_state(&state)?;
    let (target, token) = crate::live::configuration()?;
    let discord = DiscordClient::new(target, &token)?;
    let discovery = discord.gateway_info()?;
    let socket = GatewayConfig::new(&discovery.url, &token)?;
    let seed = seed
        .map(|file| {
            Ok::<_, Box<dyn Error>>(Seed {
                owner: agent.unwrap_or("local-preview").to_owned(),
                place: place.unwrap_or_else(|| discord.home_channel()),
                body: crate::read_body(Some(file))?,
            })
        })
        .transpose()?;
    let endpoints = Endpoints {
        discord,
        socket,
        state,
        pager: relay::installed(),
        clients: mobile::Clients::installed(),
        web: crate::web_settings::read()?,
    };
    #[cfg(windows)]
    if std::env::var_os("MEOLLI_SERVICE_STDIN").as_deref() == Some(std::ffi::OsStr::new("1")) {
        use std::io::Read as _;
        let (done, stopped) = oneshot::channel();
        std::thread::Builder::new()
            .name("meolli-launcher".into())
            .spawn(move || {
                let _ = std::io::stdin().read_exact(&mut [0]);
                let _ = done.send(());
            })?;
        return run(endpoints, seed, async {
            let _ = stopped.await;
        });
    }
    run(endpoints, seed, async {
        let _ = tokio::signal::ctrl_c().await;
    })
}

/// Serves Discord until `stop` completes or the connection fails for good.
fn run(
    endpoints: Endpoints,
    seed: Option<Seed>,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let discord = Arc::new(endpoints.discord);
    discord.verify_place(discord.home_channel())?;
    let mut store = Store::open(&endpoints.state)?;
    store.recover_callbacks(now_ms()?)?;
    let surfaces = Arc::new(Surfaces::load(
        &mut store,
        Files::beside(&endpoints.state),
        discord.dm_owner(),
    )?);
    let access = Arc::new(Access::default());
    let floors = history::Floors::settle(&discord, &store)?;
    let (nudge, nudges) = Nudge::channel();
    let boards = mobile::board::Boards::new(
        endpoints.clients.clone(),
        endpoints.pager.clone(),
        nudge.clone(),
    );
    let relay =
        relay::Bridge::open(&store, endpoints.pager)?.connected(nudge.clone(), endpoints.clients);
    if let Some(seed) = seed {
        surfaces.stage(&mut store, &seed.owner, seed.place, &seed.body, None)?;
    }
    let outbound = Outbound::new(
        Arc::clone(&discord),
        Store::open(&endpoints.state)?,
        Arc::clone(&surfaces),
        Arc::clone(&access),
        floors,
        relay,
        boards,
    );
    let (web, wakes) = Web::new(endpoints.web, Files::beside(&endpoints.state));
    let web = Arc::new(web);
    let (jobs, posted) = std::sync::mpsc::channel();
    let scribe = web::Scribe::new(
        Arc::clone(&web),
        Arc::clone(&discord),
        Store::open(&endpoints.state)?,
    );
    let lane = web::Lane {
        web: Arc::clone(&web),
        store: Store::open(&endpoints.state)?,
        surfaces: Arc::clone(&surfaces),
        streams: Streams::beside(&endpoints.state),
        outbound: nudge.clone(),
        jobs,
    };
    let service = Runtime {
        checkpoint: store.checkpoint()?,
        floors,
        discord,
        store,
        recovery: history::Recovery::default(),
        surfaces,
        access,
        web: Arc::clone(&web),
        outbound: nudge,
    };
    let stopping = service.outbound.clone();
    let (alive, lost) = oneshot::channel::<()>();
    let sender = std::thread::Builder::new()
        .name("meolli-outbound".into())
        .spawn(move || {
            // Dropped with the thread, whether it returns or panics.
            let _alive = alive;
            outbound.run(&nudges);
        })?;
    let viewer = std::thread::Builder::new()
        .name("meolli-web".into())
        .spawn(move || lane.run(wakes))?;
    let writer = std::thread::Builder::new()
        .name("meolli-web-out".into())
        .spawn(move || scribe.run(&posted))?;
    let result = drive(service, endpoints.socket, lost, stop);
    web.stop();
    stopping.stop();
    sender
        .join()
        .map_err(|_source| "the outbound worker stopped unexpectedly")?;
    viewer
        .join()
        .map_err(|_source| "the web view's worker stopped unexpectedly")??;
    writer
        .join()
        .map_err(|_source| "the web view's writer stopped unexpectedly")?;
    result
}

fn drive(
    mut service: Runtime,
    socket: GatewayConfig,
    mut outbound_lost: oneshot::Receiver<()>,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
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
                            () = stop => {}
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
    let handled: Result<()> = (|| {
        service.start_history(&history_tx)?;
        loop {
            let retry = service.recovery.retry_at(service.checkpoint.as_ref());
            let job = events.block_on(async {
                tokio::select! {
                    biased;
                    work = work_rx.recv() => work.map(Job::Gateway),
                    history = history_rx.recv() => history.map(Job::History),
                    () = async {
                        match retry {
                            Some(at) => tokio::time::sleep_until(at.into()).await,
                            None => std::future::pending().await,
                        }
                    } => Some(Job::RetryHistory),
                    _ = &mut outbound_lost => Some(Job::OutboundLost),
                }
            });
            match job {
                Some(Job::Gateway(work)) => service.handle(work, &checkpoint_tx)?,
                Some(Job::History(history)) => service.record_history(history)?,
                Some(Job::RetryHistory) => {}
                Some(Job::OutboundLost) => {
                    return Err("the outbound worker stopped unexpectedly".into());
                }
                None => return Ok(()),
            }
            service.start_history(&history_tx)?;
            service.outbound.send();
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

/// Answers an Identify request once Discord reports the session budget.
fn grant_identify(discord: Arc<DiscordClient>, permit: oneshot::Sender<bool>) -> Result<()> {
    std::thread::Builder::new()
        .name("meolli-identify".into())
        .spawn(move || {
            let mut retry = Backoff::default();
            while !permit.is_closed() {
                if !retry.ready() {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
                match discord.gateway_info() {
                    Ok(info) => {
                        let limit = info.session_start_limit;
                        let _ = permit.send(limit.remaining > 1 && limit.max_concurrency > 0);
                        return;
                    }
                    Err(error) if error.is_refusal() => {
                        tracing::warn!(reason = %error, "Discord refused the Gateway lookup");
                        let _ = permit.send(false);
                        return;
                    }
                    Err(error) => {
                        tracing::warn!(reason = %error, "Discord Gateway lookup will be retried");
                        retry.fail();
                    }
                }
            }
        })?;
    Ok(())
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
                grant_identify(Arc::clone(&self.discord), request.permit)?;
            }
            Work::Dispatch(dispatch) => {
                self.dispatch(*dispatch)?;
                committed.send_replace(self.resume_checkpoint()?);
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
                let from_person = is_written(message.kind)
                    && !message.author.bot
                    && message.webhook_id.is_none()
                    && message.author.id != origin.bot_user_id
                    && self.discord.user_allowed(message.author.id);
                let attachments: Vec<_> = message.attachments.into_iter().map(|a| a.url).collect();
                let arrival = from_person.then(|| {
                    person_record(
                        message.id,
                        message.channel_id,
                        (message.author.id, &message.author.display_name()),
                        &message.content,
                        &attachments,
                        ReplyReference::target(message.kind, message.message_reference.as_ref()),
                    )
                });
                match arrival {
                    Some(arrival)
                        if needs_history && !self.recovery.has_read(message.channel_id) =>
                    {
                        self.store.buffer_message(&arrival, &checkpoint)?;
                    }
                    arrival => self.store.commit_dispatch(DispatchCommit {
                        checkpoint: Some(&checkpoint),
                        arrival: arrival.as_ref(),
                        ..DispatchCommit::default()
                    })?,
                }
            }
            Event::InteractionCreate(event) => {
                self.surfaces.interact(
                    &mut self.store,
                    &self.discord,
                    (&self.access, &self.web),
                    &event,
                    &checkpoint,
                )?;
            }
            Event::MessageDelete(event) => {
                self.surfaces
                    .remove_message(&mut self.store, event.channel_id, event.id)?;
                self.store.commit_dispatch(DispatchCommit {
                    checkpoint: Some(&checkpoint),
                    ..DispatchCommit::default()
                })?;
            }
            // A new session does not repeat the changes made since the last one.
            Event::Ready | Event::ChannelUpdate(_) | Event::GuildRoleUpdate(_) => {
                self.access.invalidate();
                self.store.commit_dispatch(DispatchCommit {
                    checkpoint: Some(&checkpoint),
                    ..DispatchCommit::default()
                })?;
            }
            Event::ThreadDelete(thread) => {
                self.surfaces.remove_place(&mut self.store, thread.id)?;
                self.store.forget_place(&thread.id.to_string())?;
                self.store.close_room(&thread.id.to_string())?;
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
    (author_id, author): (Snowflake, &str),
    text: &str,
    attachments: &[String],
    reply: Option<Snowflake>,
) -> Record {
    Record {
        origin: id.to_string(),
        place: place.to_string(),
        body: json!({
            "author": author, "author_id": author_id.to_string(), "text": text,
            "attachments": attachments, "reply": reply.map(|id| id.to_string()),
        }),
    }
}

/// Whether an error is Discord's final word on a request.
fn refused(error: &(dyn Error + 'static)) -> bool {
    error
        .downcast_ref::<meolli_discord::Error>()
        .is_some_and(meolli_discord::Error::is_refusal)
}

fn now_ms() -> Result<i64> {
    Ok(i64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    )?)
}

/// Where the service keeps its state, whether or not that exists.
pub(crate) fn state_file() -> Result<PathBuf> {
    let home = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or(crate::home()?.join(".local/state"));
    Ok(home.join("meolli/discord.sqlite"))
}

/// The state file in a directory that only the owner can open.
pub(crate) fn state_path() -> Result<PathBuf> {
    let state = state_file()?;
    let dir = state.parent().ok_or("the state directory has no path")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        if std::fs::metadata(dir)?.permissions().mode() & 0o077 != 0 {
            return Err("the meolli state directory must be accessible only by its owner".into());
        }
    }
    #[cfg(windows)]
    crate::live::private_dir(dir)?;
    Ok(state)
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
    #[cfg(windows)]
    crate::live::check_private(&file, "the meolli lock file")?;
    file.try_lock().map_err(|error| {
        format!(
            "another meolli process, perhaps the meolli service, uses {}: {error}",
            path.display()
        )
    })?;
    Ok(file)
}
