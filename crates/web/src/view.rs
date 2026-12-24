//! The views that are open, the links that open them and the passes that return to them.

use std::collections::BTreeMap;
use std::fmt;
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use crate::name;

const LINK_LIFE: Duration = Duration::from_mins(2);
const VIEW_LIFE: Duration = Duration::from_mins(60);
/// How long a view waits for a browser that left it to come back.
const PATIENCE: Duration = Duration::from_mins(10);

/// One connection of a browser.
///
/// The Worker numbers them anew when it starts again, so the number counts only within one link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientId {
    pub(crate) link: u64,
    pub(crate) number: u64,
}

impl ClientId {
    /// The Worker's `number` on the link that was made as the `link`th.
    #[must_use]
    pub const fn new(link: u64, number: u64) -> Self {
        Self { link, number }
    }
}

impl fmt::Display for ClientId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.link, self.number)
    }
}

/// The Worker knows only the number.
impl serde::Serialize for ClientId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(self.number)
    }
}

/// A view since this process started; numbers are not used again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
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
    /// Wrong, already used, too old, or of a view that is gone: the browser is not told which.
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
    /// Tells the view from the others that are open.
    pub name: String,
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
    name: String,
    opened: SystemTime,
    pass: Ticket,
    browser: Browser,
}

#[derive(Debug)]
enum Browser {
    /// Nobody has used the link yet.
    Awaited(Ticket),
    Here(ClientId),
    /// Its connection closed at this time.
    Left(SystemTime),
}

impl View {
    /// With its unused link, some time after its browser left, or at the end of its time.
    fn ends(&self) -> SystemTime {
        let end = self.opened + VIEW_LIFE;
        match self.browser {
            Browser::Awaited(_) => self.opened + LINK_LIFE,
            Browser::Here(_) => end,
            Browser::Left(at) => end.min(at + PATIENCE),
        }
    }

    /// The wall clock counts, so that a sleeping computer does not lengthen a view. A clock
    /// that went back before the start gives no access.
    fn is_open(&self, now: SystemTime) -> bool {
        self.opened <= now && now < self.ends()
    }

    fn client(&self) -> Option<ClientId> {
        match self.browser {
            Browser::Here(client) => Some(client),
            Browser::Awaited(_) | Browser::Left(_) => None,
        }
    }
}

/// The views that are open. Each stays until [`Views::end`], which its lane calls when its time
/// is up; from then on nobody gets in here either.
#[derive(Debug, Default)]
pub struct Views {
    last: u64,
    open: BTreeMap<ViewId, View>,
}

impl Views {
    /// Opens a view beside the others, named after its title.
    ///
    /// # Errors
    ///
    /// The system has no randomness for the link.
    pub fn open(&mut self, title: &str, now: SystemTime) -> Result<Opened, Randomness> {
        let (link, pass) = (Ticket::random()?, Ticket::random()?);
        let name = self.free_name(&name::from_title(title));
        self.last += 1;
        let id = ViewId(self.last);
        self.open.insert(
            id,
            View {
                name: name.clone(),
                opened: now,
                pass,
                browser: Browser::Awaited(link.clone()),
            },
        );
        Ok(Opened {
            view: id,
            link,
            name,
        })
    }

    /// The name itself, or with the lowest number that no open view has.
    fn free_name(&self, name: &str) -> String {
        let mut free = name.to_owned();
        let mut number = 1_u64;
        while self.open.values().any(|view| view.name == free) {
            number += 1;
            free = format!("{name}-{number}");
        }
        free
    }

    /// Lets a browser in with a link, once, or with the pass its page was given.
    ///
    /// # Errors
    ///
    /// The view has ended, or the ticket is not one of an open view.
    pub fn enter(
        &mut self,
        ticket: &str,
        client: ClientId,
        now: SystemTime,
    ) -> Result<Entry, Refusal> {
        let (id, view) = self
            .open
            .iter_mut()
            .find(|(_, view)| match &view.browser {
                Browser::Awaited(link) => link.0 == ticket,
                Browser::Here(_) | Browser::Left(_) => view.pass.0 == ticket,
            })
            .ok_or(Refusal::UnknownLink)?;
        if !view.is_open(now) {
            return Err(match view.browser {
                Browser::Awaited(_) => Refusal::UnknownLink,
                Browser::Here(_) | Browser::Left(_) => Refusal::Ended,
            });
        }
        let replaced = view.client();
        view.browser = Browser::Here(client);
        Ok(Entry {
            view: *id,
            pass: view.pass.clone(),
            replaced,
        })
    }

    /// Notes that a browser's connection closed. Its page may still return for a while.
    pub fn leave(&mut self, client: ClientId, now: SystemTime) {
        if let Some(view) = self
            .open
            .values_mut()
            .find(|view| view.client() == Some(client))
        {
            view.browser = Browser::Left(now);
        }
    }

    /// Notes that all connections closed, because the link did.
    pub fn leave_all(&mut self, now: SystemTime) {
        for view in self.open.values_mut() {
            if view.client().is_some() {
                view.browser = Browser::Left(now);
            }
        }
    }

    /// The browser that may be sent this view's content.
    #[must_use]
    pub fn client(&self, view: ViewId, now: SystemTime) -> Option<ClientId> {
        self.open
            .get(&view)
            .filter(|view| view.is_open(now))?
            .client()
    }

    /// The view that a browser may be heard about.
    #[must_use]
    pub fn looking_at(&self, client: ClientId, now: SystemTime) -> Option<ViewId> {
        self.open
            .iter()
            .find(|(_, view)| view.client() == Some(client) && view.is_open(now))
            .map(|(id, _)| *id)
    }

    /// When a view ends, if nothing happens before.
    #[must_use]
    pub fn ends(&self, view: ViewId) -> Option<SystemTime> {
        self.open.get(&view).map(View::ends)
    }

    /// Ends a view and returns the browser that was looking at it.
    pub fn end(&mut self, view: ViewId) -> Option<ClientId> {
        self.open.remove(&view)?.client()
    }
}
