//! The one view that can be open, the link that opens it and the pass that returns to it.

use std::fmt;
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

const LINK_LIFE: Duration = Duration::from_mins(2);
const VIEW_LIFE: Duration = Duration::from_mins(60);

/// The number the Worker gives to one connection of a browser.
pub type ClientId = u64;

/// A view since this process started; numbers are not used again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ViewId(u64);

/// 256 random bits. Whoever has them gets in, so they are never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Ticket(String);

impl Ticket {
    fn random() -> Result<Self, Randomness> {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(|_error| Randomness)?;
        Ok(Self(URL_SAFE_NO_PAD.encode(bytes)))
    }

    /// The text to put into a link or to hand to the page.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Ticket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Ticket")
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("system randomness unavailable for a view's link")]
pub struct Randomness;

/// Why a browser does not get in, or may not stay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
pub enum Refusal {
    /// Wrong, already used, too old, or of an earlier view: the browser is not told which.
    #[error("this link does not open a view")]
    UnknownLink,
    #[error("the view has ended")]
    Ended,
    #[error("the view was opened elsewhere")]
    Replaced,
}

/// A view that was just opened.
#[derive(Debug, PartialEq, Eq)]
pub struct Opened {
    pub view: ViewId,
    /// Opens the view once.
    pub link: Ticket,
    /// The browser that was looking at the earlier view.
    pub displaced: Option<ClientId>,
}

/// A browser that got in.
#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    pub view: ViewId,
    /// Lets the same page return after its connection was lost.
    pub pass: Ticket,
    /// The connection whose place it took.
    pub replaced: Option<ClientId>,
}

#[derive(Debug)]
struct View {
    id: ViewId,
    opened: SystemTime,
    link: Option<Ticket>,
    pass: Ticket,
    client: Option<ClientId>,
}

impl View {
    /// The wall clock counts, so that a sleeping computer does not lengthen a view. A clock
    /// that went back before the start gives no age and therefore no access.
    fn is_open(&self, now: SystemTime) -> bool {
        self.younger_than(VIEW_LIFE, now)
    }

    fn younger_than(&self, limit: Duration, now: SystemTime) -> bool {
        now.duration_since(self.opened).is_ok_and(|age| age < limit)
    }
}

/// The view that is open, if any. Opening another one ends it.
#[derive(Debug, Default)]
pub struct Views {
    last: u64,
    current: Option<View>,
}

impl Views {
    /// Opens a view and ends the one before it, together with its unused link.
    ///
    /// # Errors
    ///
    /// The system has no randomness for the link; the earlier view stays open.
    pub fn open(&mut self, now: SystemTime) -> Result<Opened, Randomness> {
        let (link, pass) = (Ticket::random()?, Ticket::random()?);
        self.last += 1;
        let id = ViewId(self.last);
        let earlier = self.current.replace(View {
            id,
            opened: now,
            link: Some(link.clone()),
            pass,
            client: None,
        });
        Ok(Opened {
            view: id,
            link,
            displaced: earlier.and_then(|view| view.client),
        })
    }

    /// Lets a browser in with the link, once, or with the pass its page was given.
    ///
    /// # Errors
    ///
    /// The view has ended, or the ticket is not one of the open view.
    pub fn enter(
        &mut self,
        ticket: &str,
        client: ClientId,
        now: SystemTime,
    ) -> Result<Entry, Refusal> {
        let view = self.current.as_mut().ok_or(Refusal::UnknownLink)?;
        let by_link = view.link.as_ref().is_some_and(|link| link.0 == ticket);
        if !by_link && view.pass.0 != ticket {
            return Err(Refusal::UnknownLink);
        }
        if !view.is_open(now) {
            return Err(Refusal::Ended);
        }
        if by_link {
            view.link = None;
            if !view.younger_than(LINK_LIFE, now) {
                return Err(Refusal::UnknownLink);
            }
        }
        Ok(Entry {
            view: view.id,
            pass: view.pass.clone(),
            replaced: view.client.replace(client),
        })
    }

    /// Notes that a browser's connection closed. Its page may still return.
    pub fn leave(&mut self, client: ClientId) {
        if let Some(view) = &mut self.current
            && view.client == Some(client)
        {
            view.client = None;
        }
    }

    /// The browser that may be sent this view's content and heard about it.
    #[must_use]
    pub fn client(&self, view: ViewId, now: SystemTime) -> Option<ClientId> {
        self.find(view)
            .filter(|view| view.is_open(now))
            .and_then(|view| view.client)
    }

    /// When a view ends: with its unused link, or at the end of its time.
    #[must_use]
    pub fn ends(&self, view: ViewId) -> Option<SystemTime> {
        self.find(view).map(|view| {
            let life = if view.link.is_some() {
                LINK_LIFE
            } else {
                VIEW_LIFE
            };
            view.opened + life
        })
    }

    /// Ends a view before its time and returns the browser that was looking at it.
    pub fn end(&mut self, view: ViewId) -> Option<ClientId> {
        self.current
            .take_if(|current| current.id == view)
            .and_then(|view| view.client)
    }

    fn find(&self, id: ViewId) -> Option<&View> {
        self.current.as_ref().filter(|view| view.id == id)
    }
}
