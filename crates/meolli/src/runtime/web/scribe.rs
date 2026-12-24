//! Writes into the thread what comes out of web views: drafts, and the line that counts inputs.
//!
//! It has a thread of its own, because Discord may take many seconds for a request and no view
//! may wait for that of another.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime};

use meolli_discord::{DiscordClient, Snowflake};
use meolli_discord_render::{SendMarker, render_plain_text};
use meolli_store::Store;
use meolli_web::ViewId;
use serde_json::Value;

use super::draft::Draft;
use super::words::Words;
use super::{Wake, Web};
use crate::runtime::Result;
use crate::runtime::relay_delivery::send_body;

/// The shortest time between two edits of the line that counts a view's inputs.
const PAUSE: Duration = Duration::from_secs(3);

pub(in crate::runtime) struct Scribe {
    web: Arc<Web>,
    discord: Arc<DiscordClient>,
    store: Store,
    tallies: BTreeMap<ViewId, Tally>,
}

pub(in crate::runtime) enum Job {
    Draft(Box<Posting>),
    Count(ViewId, Count),
    /// The view has ended. Its count is brought up to date a last time.
    End(ViewId),
}

pub(in crate::runtime) struct Posting {
    pub(super) view: ViewId,
    /// What the page sent, as it is named in `web/PROTOCOL.md`.
    pub(super) kind: &'static str,
    pub(super) guild: Option<Snowflake>,
    pub(super) draft: Draft,
}

/// The direct inputs of a view so far.
pub(in crate::runtime) struct Count {
    pub(super) place: String,
    pub(super) words: &'static Words,
    pub(super) used: u32,
    /// The name of the last one.
    pub(super) last: String,
}

struct Tally {
    count: Count,
    /// When the thread should get the count. None once it has it or Discord refused it.
    due: Option<Instant>,
    wrote: Option<Instant>,
    message: Option<(SendMarker, Snowflake)>,
    ended: bool,
}

impl Scribe {
    pub(in crate::runtime) fn new(
        web: Arc<Web>,
        discord: Arc<DiscordClient>,
        store: Store,
    ) -> Self {
        Self {
            web,
            discord,
            store,
            tallies: BTreeMap::new(),
        }
    }

    /// Works until the sender of the jobs is gone or [`Web::stop`]. What is left then stays
    /// undone, because no draft outlives the service.
    pub(in crate::runtime) fn run(mut self, jobs: &Receiver<Job>) {
        loop {
            let due = self.tallies.values().filter_map(|tally| tally.due).min();
            let wait = due.map(|due| due.saturating_duration_since(Instant::now()));
            let job = match wait.map(|wait| jobs.recv_timeout(wait)) {
                Some(Ok(job)) => Some(job),
                Some(Err(RecvTimeoutError::Timeout)) => None,
                Some(Err(RecvTimeoutError::Disconnected)) => return,
                None => match jobs.recv() {
                    Ok(job) => Some(job),
                    Err(_disconnected) => return,
                },
            };
            if self.web.is_stopped() {
                return;
            }
            match job {
                Some(Job::Draft(posting)) => self.post(*posting),
                Some(Job::Count(view, count)) => {
                    let now = Instant::now();
                    if let Some(tally) = self.tallies.get_mut(&view) {
                        tally.count = count;
                        let next = tally.wrote.map_or(now, |at| at + PAUSE);
                        tally.due.get_or_insert(next);
                    } else {
                        self.tallies.insert(view, Tally::new(count, now));
                    }
                }
                Some(Job::End(view)) => {
                    if let Some(tally) = self.tallies.get_mut(&view) {
                        tally.ended = true;
                        tally.due = tally.due.map(|due| due.min(Instant::now()));
                    }
                }
                None => {}
            }
            // Discord may have taken long for that job.
            if self.web.is_stopped() {
                return;
            }
            // One after each job, so that neither many jobs nor many counts hold up the other.
            self.write_tally();
            self.tallies
                .retain(|_, tally| !tally.ended || tally.due.is_some());
        }
    }

    /// Posts a draft with its buttons. Nothing reaches the session here.
    fn post(&mut self, posting: Posting) {
        let (view, kind) = (posting.view, posting.kind);
        let posted = self.try_post(posting).unwrap_or_else(|error| {
            tracing::warn!(reason = %error, "Discord did not take a draft");
            None
        });
        self.web.wake(Wake::Posted { view, kind, posted });
    }

    /// Returns the draft's marker and the address of its message.
    fn try_post(&mut self, posting: Posting) -> Result<Option<(u32, String)>> {
        let Posting { guild, draft, .. } = posting;
        let place: Snowflake = draft.scope.place.parse()?;
        let origin = format!("web-draft:{}", meolli_discord::nonce()?);
        let drafts = &self.web.drafts;
        let mut marker = None;
        let posted = send_body(
            &self.discord,
            &mut self.store,
            (place, &origin),
            None,
            |sent| {
                marker = Some(sent.get());
                drafts.add(sent, draft, SystemTime::now())
            },
        );
        if let (Ok(Some(message)), Some(marker)) = (&posted, marker) {
            let guild = guild.map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
            let url = format!("https://discord.com/channels/{guild}/{place}/{message}");
            return Ok(Some((marker, url)));
        }
        if let Some(marker) = marker {
            drafts.remove(marker);
        }
        posted.map(|_unconfirmed| None)
    }

    /// Writes the count that is due the longest, if any is.
    fn write_tally(&mut self) {
        let now = Instant::now();
        let due = self
            .tallies
            .values_mut()
            .filter(|tally| tally.due.is_some_and(|due| due <= now));
        let Some(tally) = due.min_by_key(|tally| tally.due) else {
            return;
        };
        if let Err(error) = tally.write(&self.discord, &mut self.store) {
            tracing::warn!(reason = %error, "the count of web inputs is out of date");
        }
        tally.due = None;
        tally.wrote = Some(Instant::now());
    }
}

impl Tally {
    fn new(count: Count, due: Instant) -> Self {
        Self {
            count,
            due: Some(due),
            wrote: None,
            message: None,
            ended: false,
        }
    }

    fn write(&mut self, discord: &DiscordClient, store: &mut Store) -> Result<()> {
        let count = &self.count;
        let place = count.place.parse()?;
        let text = format!("-# {}", count.words.tally(count.used, &count.last));
        let line = |marker: SendMarker| -> Value { render_plain_text(&text, marker) };
        if let Some((marker, message)) = self.message {
            discord.edit_in(place, message, marker.get(), &line(marker))?;
            return Ok(());
        }
        let origin = format!("web-inputs:{}", meolli_discord::nonce()?);
        let mut marker = None;
        let message = send_body(discord, store, (place, &origin), None, |sent| {
            marker = Some(sent);
            line(sent)
        })?;
        self.message = marker.zip(message);
        Ok(())
    }
}
