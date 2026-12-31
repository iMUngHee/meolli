//! The lane that talks to Discord and pager for as long as they need.
//!
//! It has its own database connection, so a slow request never delays the lane that takes
//! Gateway events and answers interactions.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::{Duration, Instant};

use meolli_discord::{DiscordClient, Snowflake};
use meolli_store::{Record, Store};

use super::access::Access;
use super::backoff::Backoff;
use super::history::Floors;
use super::mobile::board::Boards;
use super::relay::Bridge;
use super::relay_delivery::{send_text, show_replies};
use super::surface::Surfaces;
use super::{Result, refused};

const BATCH: u32 = 8;
const TICK: Duration = Duration::from_secs(1);
/// How often old copies of attached files are looked for.
const SWEEP: Duration = Duration::from_hours(1);

/// Asks the outbound lane for a round now instead of at its next tick.
#[derive(Debug, Clone)]
pub(super) struct Nudge {
    wake: SyncSender<()>,
    stopped: Arc<AtomicBool>,
}

/// The receiving end of every [`Nudge`].
#[derive(Debug)]
pub(super) struct Nudges {
    woken: Receiver<()>,
    stopped: Arc<AtomicBool>,
}

impl Nudge {
    pub(super) fn channel() -> (Self, Nudges) {
        let (wake, woken) = sync_channel(1);
        let stopped = Arc::new(AtomicBool::new(false));
        let nudges = Nudges {
            woken,
            stopped: Arc::clone(&stopped),
        };
        (Self { wake, stopped }, nudges)
    }

    pub(super) fn send(&self) {
        // A full channel already holds a request that covers this one.
        let _ = self.wake.try_send(());
    }

    /// Ends the lane after its current round.
    pub(super) fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.send();
    }
}

/// What a check says about the messages that came from a place.
#[derive(Clone, Copy)]
enum Verdict {
    /// Those after this one count.
    ServedAfter(Snowflake),
    Refused,
}

/// Places whose last request failed for the moment.
#[derive(Default)]
pub(super) struct Places(BTreeMap<String, Backoff>);

impl Places {
    pub(super) fn waiting(&self) -> Vec<String> {
        self.0
            .iter()
            .filter(|(_, retry)| !retry.ready())
            .map(|(place, _)| place.clone())
            .collect()
    }

    pub(super) fn fail(&mut self, place: &str) {
        self.0.entry(place.to_owned()).or_default().fail();
    }

    pub(super) fn reset(&mut self, place: &str) {
        self.0.remove(place);
    }
}

pub(super) struct Outbound {
    discord: Arc<DiscordClient>,
    store: Store,
    surfaces: Arc<Surfaces>,
    access: Arc<Access>,
    floors: Floors,
    relay: Bridge,
    boards: Boards,
    checks: Backoff,
    places: Places,
    /// When old files were last looked for.
    swept: Option<Instant>,
}

impl Outbound {
    pub(super) fn new(
        discord: Arc<DiscordClient>,
        store: Store,
        surfaces: Arc<Surfaces>,
        access: Arc<Access>,
        floors: Floors,
        relay: Bridge,
        boards: Boards,
    ) -> Self {
        Self {
            discord,
            store,
            surfaces,
            access,
            floors,
            relay,
            boards,
            checks: Backoff::default(),
            places: Places::default(),
            swept: None,
        }
    }

    /// Works until [`Nudge::stop`].
    pub(super) fn run(mut self, nudges: &Nudges) {
        while !nudges.stopped.load(Ordering::Acquire) {
            let more = self.round();
            let wait = if more { Duration::ZERO } else { TICK };
            let _ = nudges.woken.recv_timeout(wait);
        }
    }

    /// Does what is due. Returns true when a full batch leaves more for right now.
    fn round(&mut self) -> bool {
        self.check_access();
        let mut more = retried("message check", self.check_arrivals());
        more |= retried(
            "mail to pager",
            self.relay.export(
                &mut self.store,
                &self.discord,
                &self.surfaces,
                &mut self.places,
            ),
        );
        retried("reply state", show_replies(&mut self.store, &self.discord));
        more |= retried(
            "mail from pager",
            self.relay
                .receive(&mut self.store, &self.discord, &self.surfaces),
        );
        self.surfaces.deliver_due(&mut self.store, &self.discord);
        retried(
            "board",
            self.boards
                .round(&mut self.store, &self.discord, &self.surfaces),
        );
        more |= retried("notice", self.post_notices());
        if self.swept.is_none_or(|last| last.elapsed() > SWEEP) {
            self.swept = Some(Instant::now());
            retried("deleting old files", self.surfaces.sweep_files());
        }
        more
    }

    fn check_access(&mut self) {
        let Some(change) = self.access.unsettled().filter(|_| self.checks.ready()) else {
            return;
        };
        match self.discord.verify_place(self.discord.home_channel()) {
            Ok(_) => self.access.settle(change, true),
            Err(error) if error.is_refusal() => {
                tracing::warn!(reason = %error, "Discord home channel is suspended");
                self.access.settle(change, false);
            }
            Err(error) => {
                tracing::warn!(reason = %error, "Discord home channel could not be checked");
                self.checks.fail();
                return;
            }
        }
        self.checks.reset();
    }

    /// Releases people's messages for delivery once their place is known to be served.
    fn check_arrivals(&mut self) -> Result<bool> {
        let arrivals = self.store.arrivals(&self.places.waiting(), BATCH)?;
        let full = arrivals.len() == BATCH as usize;
        let mut verdicts = BTreeMap::<String, Option<Verdict>>::new();
        for record in arrivals {
            let verdict = if let Some(verdict) = verdicts.get(&record.place) {
                *verdict
            } else {
                let verdict = self.check_place(&record)?;
                verdicts.insert(record.place.clone(), verdict);
                verdict
            };
            match verdict {
                Some(Verdict::ServedAfter(floor))
                    if record.origin.parse::<Snowflake>()? > floor =>
                {
                    self.store.accept_arrival(&record)?;
                }
                // A resumed session also repeats what was written before the server was opened.
                Some(Verdict::ServedAfter(_)) => {
                    let place = &record.place;
                    tracing::warn!(%place, "Discord message is from before the place was served");
                    self.store.refuse_arrival(&record.origin)?;
                }
                Some(Verdict::Refused) => self.store.refuse_arrival(&record.origin)?,
                None => {}
            }
        }
        Ok(full)
    }

    /// None when Discord could not answer for now.
    fn check_place(&mut self, record: &Record) -> Result<Option<Verdict>> {
        let place: Snowflake = record.place.parse()?;
        Ok(match self.floors.of(&self.discord, place) {
            Ok(floor) => {
                self.places.reset(&record.place);
                Some(Verdict::ServedAfter(floor))
            }
            Err(error) if error.is_refusal() => {
                tracing::warn!(reason = %error, %place, "Discord message ignored");
                Some(Verdict::Refused)
            }
            Err(error) => {
                tracing::warn!(reason = %error, %place, "Discord message waits for its place");
                self.places.fail(&record.place);
                None
            }
        })
    }

    fn post_notices(&mut self) -> Result<bool> {
        let notices = self.store.notices(&self.places.waiting(), BATCH)?;
        let full = notices.len() == BATCH as usize;
        for notice in notices {
            let posted = send_text(
                &self.discord,
                &mut self.store,
                notice.place.parse()?,
                &notice.origin,
                &notice.text,
            );
            match posted {
                Ok(posted) => {
                    if posted.is_none() {
                        tracing::warn!(text = notice.text, "Discord may not have posted a notice");
                    }
                    self.places.reset(&notice.place);
                    self.store.finish_notice(&notice.origin)?;
                }
                Err(error) if refused(error.as_ref()) => {
                    tracing::warn!(reason = %error, text = notice.text, "Discord refused a notice");
                    self.store.finish_notice(&notice.origin)?;
                }
                Err(error) => {
                    self.places.fail(&notice.place);
                    return Err(error);
                }
            }
        }
        Ok(full)
    }
}

fn retried<T: Default>(what: &str, result: Result<T>) -> T {
    result.unwrap_or_else(|error| {
        tracing::warn!(reason = %error, "{what} will be retried");
        T::default()
    })
}
