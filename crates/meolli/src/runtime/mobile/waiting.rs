//! What waits for the owner's answer besides the questions in Gaebu: a prompt that is open in a
//! session's terminal, and an approval card nobody has answered.
//!
//! Only what a tool itself reports as waiting counts. A screen or a silence is never read as one.
use std::collections::BTreeSet;
use std::thread::JoinHandle;
use std::time::Instant;

use meolli_discord::{ChannelKind, DiscordClient};
use meolli_relay::{Activity, Client, Pager, Presence, Session};

use super::details::agents;
use super::{Clients, Language, Wait, bounded, displayable};
use crate::runtime::outbound::Nudge;
use crate::runtime::surface::Surfaces;
use crate::runtime::{Result, refused};

#[derive(Debug, Clone, PartialEq, Eq)]
struct Ask {
    /// The session's alias. The card names a session by nothing else, because a title or a
    /// folder can tell others in the conversation what the work is.
    who: Option<String>,
    wait: Wait,
}

/// Everything that waits now, as far as it could be read.
#[derive(Default, PartialEq, Eq)]
pub(super) struct Asks {
    list: Vec<Ask>,
    is_blind: bool,
}

/// What the card says about them.
#[derive(Default)]
pub(super) struct Rows {
    pub(super) asks: Vec<String>,
    /// Names what could not be read.
    pub(super) unread: Option<String>,
}

/// The sessions of this computer at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Look {
    /// None when pager did not say which sessions run.
    live: Option<BTreeSet<String>>,
    asks: Vec<Ask>,
    /// Whether a tool that has sessions here did not say what they wait for.
    is_blind: bool,
}

impl Look {
    pub(super) fn take(clients: &Clients, pager: &Pager) -> Self {
        let Ok(sessions) = pager.sessions() else {
            return Self::blind();
        };
        let name = |id: Option<&str>| {
            let named = sessions
                .iter()
                .find(|s| id.is_some() && s.id.as_deref() == id);
            named.map(|s| s.name.clone()).filter(|n| displayable(n))
        };
        let live = || sessions.iter().filter(|s| s.presence == Presence::Live);
        let claude = bounded(agents(&clients.claude));
        let codex = bounded(codex(clients, &sessions));
        let is_blind = codex.is_none()
            || claude.is_none() && live().any(|session| session.client == Client::Claude);
        let claude = claude.unwrap_or_default();
        let claude = claude.iter().filter_map(|agent| {
            let who = name(agent.session_id.as_deref());
            let wait = agent.waits_for()?;
            Some(Ask { who, wait })
        });
        let codex = codex.unwrap_or_default().into_iter();
        let codex = codex.map(|(id, wait)| Ask {
            who: name(Some(&id)),
            wait,
        });
        let mut asks: Vec<_> = claude.chain(codex).collect();
        asks.sort_by(|a, b| (a.who.is_none(), &a.who).cmp(&(b.who.is_none(), &b.who)));
        Self {
            live: Some(live().map(|s| s.name.clone()).collect()),
            asks,
            is_blind,
        }
    }

    fn blind() -> Self {
        Self {
            is_blind: true,
            ..Self::default()
        }
    }

    /// Adds the approvals. That of a session that has ended waits for nobody.
    pub(super) fn asks(&self, surfaces: &Surfaces) -> Asks {
        let is_live = |owner: &String| self.live.as_ref().is_some_and(|live| live.contains(owner));
        let cards = surfaces.open_approvals().into_iter();
        let list = cards
            .filter(|(owner, ..)| is_live(owner))
            .map(|(owner, place, message)| Ask {
                who: Some(owner).filter(|name| displayable(name)),
                wait: Wait::Card(place, message),
            })
            .chain(self.asks.iter().cloned())
            .collect();
        Asks {
            list,
            is_blind: self.is_blind,
        }
    }
}

#[cfg(unix)]
async fn codex(clients: &Clients, sessions: &[Session]) -> Option<Vec<(String, Wait)>> {
    let threads: Vec<_> = sessions
        .iter()
        .filter(|s| s.client == Client::Codex && s.activity == Activity::Active)
        .filter_map(|s| s.id.as_deref())
        .collect();
    if threads.is_empty() {
        return Some(vec![]);
    }
    super::codex::waiting(clients.socket.as_deref()?, &threads).await
}

/// The App Server listens on a Unix socket, so what an active thread waits for is unread here.
#[cfg(not(unix))]
fn codex(_: &Clients, sessions: &[Session]) -> impl Future<Output = Option<Vec<(String, Wait)>>> {
    let is_active = |session: &Session| session.activity == Activity::Active;
    std::future::ready((!sessions.iter().any(is_active)).then(Vec::new))
}

impl Asks {
    /// One row for each that can be answered somewhere.
    pub(super) fn rows(&self, discord: &DiscordClient, l: Language) -> Result<Rows> {
        let mut asks = vec![];
        for Ask { who, wait } in &self.list {
            let what = match *wait {
                Wait::Answer => l.pick(
                    "PC 터미널에서 답을 기다림",
                    "waits for an answer in its terminal",
                ),
                Wait::Permission => l.pick(
                    "PC 터미널에서 허락을 기다림",
                    "waits for permission in its terminal",
                ),
                Wait::Card(place, message) => {
                    let guild = match discord.verify_place(place) {
                        Ok(ChannelKind::DirectMessage) => "@me".to_owned(),
                        Ok(_) => discord.guild().to_string(),
                        // Nobody can answer a card in a place that is no longer served.
                        Err(error) if refused(&error) => continue,
                        Err(error) => return Err(error.into()),
                    };
                    let label = l.pick(
                        "실행할지 묻는 카드 열기",
                        "Open the card that asks to run a command",
                    );
                    &format!("[{label}](https://discord.com/channels/{guild}/{place}/{message})")
                }
            };
            let who = who.as_ref().map_or_else(
                || l.pick("이름 없는 세션", "Unnamed session").to_owned(),
                |name| format!("`@{name}`"),
            );
            asks.push(format!("- {who} · {what}"));
        }
        let unread = l.pick("- 세션 상태", "- session states");
        Ok(Rows {
            asks,
            unread: self.is_blind.then(|| unread.to_owned()),
        })
    }
}

/// Looks at the sessions again and again.
pub(super) struct Watch {
    clients: Clients,
    pager: Pager,
    nudge: Nudge,
    worker: Option<JoinHandle<Look>>,
    began: Option<Instant>,
    last: Option<Look>,
    seen: Option<Look>,
}

impl Watch {
    pub(super) fn new(clients: Clients, pager: Pager, nudge: Nudge) -> Self {
        Self {
            clients,
            pager,
            nudge,
            worker: None,
            began: None,
            last: None,
            seen: None,
        }
    }

    /// Forgets what was seen. A look that is under way ends by itself within seconds.
    pub(super) fn rest(&mut self) {
        self.worker = None;
        self.began = None;
        self.last = None;
        self.seen = None;
    }

    /// The first look counts when it saw everything. Whatever a later one finds counts once the
    /// next one finds the same, so that a prompt answered at once and a failed read leave the card
    /// alone.
    fn note(&mut self, look: Look) {
        match (&mut self.seen, &self.last) {
            (Some(seen), Some(last)) => {
                if look.live.is_some() && look.live == last.live {
                    seen.live.clone_from(&look.live);
                }
                if (&look.asks, look.is_blind) == (&last.asks, last.is_blind) {
                    seen.asks.clone_from(&look.asks);
                    seen.is_blind = look.is_blind;
                }
            }
            (seen, last) if !look.is_blind || last.is_some() => *seen = Some(look.clone()),
            _ => {}
        }
        self.last = Some(look);
    }

    /// What the sessions wait for, or None before the first look.
    pub(super) fn seen(&mut self) -> Option<&Look> {
        if let Some(worker) = self.worker.take_if(|worker| worker.is_finished()) {
            self.note(worker.join().unwrap_or_else(|_| Look::blind()));
        }
        let due = self
            .began
            .is_none_or(|began| began.elapsed() >= self.clients.look_pause);
        if self.worker.is_none() && due {
            self.began = Some(Instant::now());
            let (clients, pager) = (self.clients.clone(), self.pager.clone());
            let nudge = self.nudge.clone();
            self.worker = Some(std::thread::spawn(move || {
                let look = Look::take(&clients, &pager);
                nudge.send();
                look
            }));
        }
        self.seen.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(live: &[&str], wait: Option<Wait>) -> Look {
        Look {
            live: Some(live.iter().map(|name| (*name).to_owned()).collect()),
            asks: wait
                .map(|wait| Ask { who: None, wait })
                .into_iter()
                .collect(),
            is_blind: false,
        }
    }

    fn watch() -> Watch {
        let (nudge, _nudges) = Nudge::channel();
        Watch::new(Clients::default(), Pager::new("pager", None), nudge)
    }

    #[test]
    fn a_change_counts_once_two_looks_find_it() {
        let (calm, asks) = (look(&["a"], None), look(&["a"], Some(Wait::Answer)));
        let blind = Look {
            live: calm.live.clone(),
            ..Look::blind()
        };
        let mut watch = watch();
        for (found, seen) in [
            (Look::blind(), None),
            (asks.clone(), Some(&asks)),
            (calm.clone(), Some(&asks)),
            (asks.clone(), Some(&asks)),
            // A session that comes in between is no reason to wait longer.
            (look(&["a", "b"], None), Some(&asks)),
            (calm.clone(), Some(&calm)),
            (Look::blind(), Some(&calm)),
            // Pager last said which sessions run, and that still holds.
            (Look::blind(), Some(&blind)),
        ] {
            watch.note(found);
            assert_eq!(watch.seen.as_ref(), seen);
        }
    }

    #[test]
    fn a_computer_that_never_answers_is_shown_as_unread() {
        let mut watch = watch();
        watch.note(Look::blind());
        watch.note(Look::blind());
        assert_eq!(watch.seen, Some(Look::blind()));
    }
}
