//! Keeps the open views up to date and hears what their pages say.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::{Duration, SystemTime};

use meolli_a2ui::Timestamp;
use meolli_agent::web_input_notice;
use meolli_discord_render::WebView;
use meolli_store::{Record, Store};
use meolli_web::{ClientId, Command, Event, InputValue, PageFrame, Refusal, Ticket, ViewId};
use serde_json::{Value, json};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::mpsc;

use super::draft::{Content, Draft, State, is_showable};
use super::scribe::{Count, Job, Posting};
use super::{Opening, Wake, Web};
use crate::runtime::outbound::Nudge;
use crate::runtime::surface::{Look, Surfaces};
use crate::runtime::{Result, now_ms};
use crate::streams::{Streams, Tail};

/// How long a change of the surface or of the stream may stay unseen.
const TICK: Duration = Duration::from_millis(200);
/// The most direct inputs of one view. A test reaches a smaller number.
const MAX_INPUTS: u32 = if cfg!(test) { 2 } else { 500 };
/// The most parts of a stream that go out before the page is heard again.
const STREAM_PARTS: usize = 8;

pub(in crate::runtime) struct Lane {
    pub(in crate::runtime) web: Arc<Web>,
    pub(in crate::runtime) store: Store,
    pub(in crate::runtime) surfaces: Arc<Surfaces>,
    pub(in crate::runtime) streams: Streams,
    pub(in crate::runtime) outbound: Nudge,
    pub(in crate::runtime) jobs: Sender<Job>,
}

/// The connection to the Worker. It ends when this is dropped.
struct Link {
    commands: mpsc::Sender<Command>,
    events: mpsc::Receiver<Event>,
}

struct Shown {
    opening: Opening,
    look: Option<(u64, WebView)>,
    /// Lets the page return.
    pass: Option<Ticket>,
    /// What the page knows, but for the time left.
    told: Option<Value>,
    /// The number of the input that the session has yet to answer. All views of the same app
    /// wait together.
    pending: Option<u64>,
    used: u32,
    draft: Option<(u32, String)>,
    /// A draft is on its way to Discord.
    posting: bool,
    tail: Option<Tail>,
}

enum Step {
    Wake(Option<Wake>),
    Event(Option<Event>),
    Tick,
}

/// Why something of the page was not taken. The names are those of `web/PROTOCOL.md`.
#[derive(Clone, Copy)]
enum Problem {
    Busy,
    Outdated,
    Undeclared,
    Limit,
    Text,
    Failed,
}

impl Problem {
    fn name(self) -> &'static str {
        match self {
            Self::Busy => "busy",
            Self::Outdated => "outdated",
            Self::Undeclared => "undeclared",
            Self::Limit => "limit",
            Self::Text => "text",
            Self::Failed => "failed",
        }
    }
}

impl Lane {
    /// Works until [`Web::stop`].
    pub(in crate::runtime) fn run(
        mut self,
        mut wakes: mpsc::UnboundedReceiver<Wake>,
    ) -> std::io::Result<()> {
        let executor = Builder::new_current_thread().enable_time().build()?;
        let mut link: Option<Link> = None;
        let mut shown = BTreeMap::new();
        loop {
            match next(&executor, &mut wakes, link.as_mut()) {
                Step::Wake(None | Some(Wake::Stop)) => break,
                Step::Wake(Some(Wake::Opened(opening))) => {
                    if link.is_none() {
                        link = self.connect().unwrap_or_else(|error| {
                            tracing::warn!(reason = %error, "no link to the web views' Worker");
                            None
                        });
                    }
                    if link.is_none() {
                        self.web.views().end(opening.view);
                        continue;
                    }
                    // The way out when an answer never comes.
                    wait_for(&mut shown, &opening, None);
                    shown.insert(opening.view, Shown::new(*opening));
                }
                Step::Wake(Some(Wake::Posted { view, kind, posted })) => {
                    if let (Some(view), Some(link)) = (shown.get_mut(&view), &link) {
                        self.settle_draft(view, link, kind, posted);
                    }
                }
                Step::Event(Some(event)) => {
                    if let Some(link) = &link {
                        self.hear(&mut shown, link, event);
                    }
                }
                Step::Event(None) => {
                    tracing::warn!("the link to the web views' Worker stopped");
                    for view in std::mem::take(&mut shown).into_keys() {
                        self.end(view, None);
                    }
                    link = None;
                }
                Step::Tick => {}
            }
            let Some(connection) = &link else {
                continue;
            };
            shown.retain(|_, view| {
                let goes_on = self.keep(view, connection).unwrap_or_else(|error| {
                    tracing::warn!(reason = %error, "a web view ended");
                    false
                });
                if !goes_on {
                    self.end(view.opening.view, Some(connection));
                }
                goes_on
            });
            if shown.is_empty() {
                link = None;
            }
        }
        for view in shown.into_keys() {
            self.end(view, link.as_ref());
        }
        Ok(())
    }

    fn end(&self, view: ViewId, link: Option<&Link>) {
        let client = self.web.views().end(view);
        if let (Some(client), Some(link)) = (client, link) {
            link.close(client, Refusal::Ended);
        }
        // Without the scribe the service is stopping.
        let _ = self.jobs.send(Job::End(view));
    }

    /// Starts the link in a thread of its own, which ends with it.
    fn connect(&self) -> std::io::Result<Option<Link>> {
        let Some(worker) = self.web.worker.clone() else {
            return Ok(None);
        };
        let (commands, outgoing) = mpsc::channel(64);
        let (incoming, events) = mpsc::channel(64);
        let executor = Builder::new_current_thread().enable_all().build()?;
        std::thread::Builder::new()
            .name("meolli-web-link".into())
            .spawn(move || executor.block_on(meolli_web::run(worker, outgoing, incoming)))?;
        Ok(Some(Link { commands, events }))
    }

    /// Tells the page what has changed. Returns false when the view has ended.
    fn keep(&mut self, shown: &mut Shown, link: &Link) -> Result<bool> {
        let now = SystemTime::now();
        let client = {
            let views = self.web.views();
            match views.ends(shown.opening.view) {
                Some(end) if now < end => views.client(shown.opening.view, now),
                _ => return Ok(false),
            }
        };
        if !self.look(shown)? {
            return Ok(false);
        }
        if let Some(client) = client
            && shown.told.is_some()
        {
            self.tell(shown, link, client);
        }
        Ok(true)
    }

    /// Reads the surface again if it has changed. False when it no longer shows this view.
    fn look(&self, shown: &mut Shown) -> Result<bool> {
        let known = shown.look.as_ref().map(|(revision, _)| *revision);
        let opening = &shown.opening;
        match self
            .surfaces
            .look(&opening.scope, &opening.component, known)?
        {
            Look::Same => {}
            Look::Gone => return Ok(false),
            Look::Changed(revision, view) => {
                let stream = view.stream.as_deref();
                let followed = shown
                    .look
                    .as_ref()
                    .and_then(|(_, view)| view.stream.as_deref());
                if stream != followed {
                    shown.tail = stream.map(|name| self.streams.follow(name));
                }
                shown
                    .pending
                    .take_if(|pending| view.answered.is_some_and(|number| number >= *pending));
                shown.look = Some((revision, *view));
            }
        }
        Ok(true)
    }

    fn tell(&self, shown: &mut Shown, link: &Link, client: ClientId) {
        let Some(view) = self.view_frame(shown) else {
            return;
        };
        if shown.told.as_ref() != Some(&view) {
            link.tell(client, self.timed(shown, &view));
            shown.told = Some(view);
        }
        let Some(tail) = &mut shown.tail else {
            return;
        };
        for _ in 0..STREAM_PARTS {
            match tail.read() {
                Ok(Some(lines)) => link.tell(
                    client,
                    json!({"lines": {"stream": lines.stream, "from": lines.from,
                        "lines": lines.lines, "ended": lines.ended}}),
                ),
                Ok(None) => return,
                Err(error) => {
                    tracing::warn!(reason = %error, "a stream cannot be read");
                    shown.tail = None;
                    return;
                }
            }
        }
    }

    /// Everything the page is told, but for the time left, which always differs.
    fn view_frame(&self, shown: &Shown) -> Option<Value> {
        let (state, view) = shown.look.as_ref()?;
        let draft = shown.draft.as_ref().and_then(|(marker, url)| {
            let state = match self.web.drafts.state(*marker, SystemTime::now())? {
                State::Waiting => "waiting",
                State::Sent => "sent",
                State::Dropped => "dropped",
            };
            Some(json!({"url": url, "state": state}))
        });
        Some(json!({
            "title": view.title, "pass": shown.pass.as_ref()?.as_str(), "state": state,
            "data": view.data, "waiting": shown.pending.is_some(), "draft": draft,
        }))
    }

    fn timed(&self, shown: &Shown, view: &Value) -> Value {
        let end = self.web.views().ends(shown.opening.view);
        let left = end.and_then(|end| end.duration_since(SystemTime::now()).ok());
        let mut view = view.clone();
        view["endsInMs"] = json!(left.unwrap_or_default().as_millis());
        json!({ "view": view })
    }

    fn hear(&mut self, shown: &mut BTreeMap<ViewId, Shown>, link: &Link, event: Event) {
        let now = SystemTime::now();
        match event {
            Event::Linked => {}
            Event::Lost => self.web.views().leave_all(now),
            Event::Left { client } => self.web.views().leave(client, now),
            Event::Enter {
                client,
                ticket,
                needs_app,
            } => {
                if let Err(reason) = self.enter(shown, link, client, &ticket, needs_app) {
                    link.send(Command::Refuse { client, reason });
                }
            }
            Event::From { client, frame } => {
                let looking = self.web.views().looking_at(client, now);
                let Some(view) = looking.and_then(|view| shown.get_mut(&view)) else {
                    return;
                };
                let waited = view.pending;
                let (what, taken) = match frame {
                    PageFrame::Draft { text } => ("draft", self.take_text(view, text)),
                    PageFrame::Input {
                        name,
                        values,
                        state,
                    } => {
                        let values = values.into_iter().map(|(name, value)| {
                            let value = match value {
                                InputValue::Integer(number) => json!(number),
                                InputValue::Choice(text) => json!(text),
                            };
                            (name, value)
                        });
                        (
                            "input",
                            self.take_input(view, name, &values.collect(), state),
                        )
                    }
                };
                let problem = taken.unwrap_or_else(|error| {
                    tracing::warn!(reason = %error, "nothing was taken from the web view");
                    Some(Problem::Failed)
                });
                if let Some(problem) = problem {
                    link.refuse(client, what, problem);
                }
                if view.pending != waited {
                    let (opening, number) = (view.opening.clone(), view.pending);
                    wait_for(shown, &opening, number);
                }
            }
        }
    }

    fn enter(
        &self,
        shown: &mut BTreeMap<ViewId, Shown>,
        link: &Link,
        client: ClientId,
        ticket: &str,
        needs_app: bool,
    ) -> std::result::Result<(), Refusal> {
        let entry = self
            .web
            .views()
            .enter(ticket, client, SystemTime::now())
            .map_err(|reason| {
                // Only a page that was in before keeps its app, so its view is what has gone.
                if needs_app { reason } else { Refusal::Ended }
            })?;
        if let Some(earlier) = entry.replaced {
            link.close(earlier, Refusal::Replaced);
        }
        let Some(shown) = shown.get_mut(&entry.view) else {
            self.web.views().end(entry.view);
            return Err(Refusal::Ended);
        };
        shown.pass = Some(entry.pass);
        // The page may have missed anything since it was last told.
        if let Some(tail) = &mut shown.tail {
            tail.restart();
        }
        let ready = matches!(self.look(shown), Ok(true));
        let view = self.view_frame(shown).filter(|_| ready);
        let app = shown.look.as_ref().and_then(|(_, view)| {
            if needs_app {
                self.web.files.app(&view.app).ok().map(Some)
            } else {
                Some(None)
            }
        });
        let Some((view, app)) = view.zip(app) else {
            self.web.views().leave(client, SystemTime::now());
            return Err(Refusal::Ended);
        };
        let frame = self.timed(shown, &view);
        link.send(Command::Admit { client, app, frame });
        shown.told = Some(view);
        Ok(())
    }

    /// Returns what is wrong with an input, or None once it is on its way to the session.
    fn take_input(
        &mut self,
        shown: &mut Shown,
        name: String,
        values: &BTreeMap<String, Value>,
        state: u64,
    ) -> Result<Option<Problem>> {
        if !self.look(shown)? {
            return Ok(Some(Problem::Outdated));
        }
        let Some((revision, view)) = &shown.look else {
            return Ok(Some(Problem::Outdated));
        };
        let at = jiff::Timestamp::from_millisecond(now_ms()?)?.to_string();
        let Ok(input) = view.input(&name, values, &Timestamp::parse(&at)?) else {
            return Ok(Some(Problem::Undeclared));
        };
        if shown.pending.is_some() {
            return Ok(Some(Problem::Busy));
        }
        if *revision != state {
            return Ok(Some(Problem::Outdated));
        }
        if input.confirm {
            return self.post_draft(shown, "input", Content::Action(input.action));
        }
        if shown.used >= MAX_INPUTS {
            return Ok(Some(Problem::Limit));
        }
        let Some(path) = &view.answered_path else {
            return Ok(Some(Problem::Undeclared));
        };
        let scope = &shown.opening.scope;
        let number = self.surfaces.take_input(
            &mut self.store,
            scope,
            (state, view.answered.unwrap_or_default()),
            |number, marker| Record {
                origin: format!("web-input:{marker}:{number}"),
                place: scope.place.clone(),
                body: json!({"to": scope.owner, "surface": scope.name,
                    "body": web_input_notice(&input.action, number, path)}),
            },
        )?;
        let Some(number) = number else {
            return Ok(Some(Problem::Outdated));
        };
        self.outbound.send();
        shown.pending = Some(number);
        shown.used += 1;
        let count = Count {
            place: scope.place.clone(),
            words: shown.opening.words,
            used: shown.used,
            last: name,
        };
        self.jobs.send(Job::Count(shown.opening.view, count))?;
        Ok(None)
    }

    fn take_text(&self, shown: &mut Shown, text: String) -> Result<Option<Problem>> {
        if !is_showable(&text) {
            return Ok(Some(Problem::Text));
        }
        self.post_draft(shown, "draft", Content::Text(text))
    }

    /// Notes what became of a view's draft. The page hears of a posted one with the view.
    fn settle_draft(
        &self,
        shown: &mut Shown,
        link: &Link,
        kind: &str,
        posted: Option<(u32, String)>,
    ) {
        shown.posting = false;
        if posted.is_some() {
            shown.draft = posted;
            return;
        }
        let client = self
            .web
            .views()
            .client(shown.opening.view, SystemTime::now());
        if let Some(client) = client {
            link.refuse(client, kind, Problem::Failed);
        }
    }

    /// Has a draft posted. The page hears when Discord has it.
    fn post_draft(
        &self,
        shown: &mut Shown,
        kind: &'static str,
        content: Content,
    ) -> Result<Option<Problem>> {
        let waits = shown.draft.as_ref().is_some_and(|(marker, _)| {
            self.web.drafts.state(*marker, SystemTime::now()) == Some(State::Waiting)
        });
        if shown.posting || waits {
            return Ok(Some(Problem::Busy));
        }
        let opening = &shown.opening;
        self.jobs.send(Job::Draft(Box::new(Posting {
            view: opening.view,
            kind,
            guild: opening.guild,
            draft: Draft {
                scope: opening.scope.clone(),
                person: opening.person,
                words: opening.words,
                content,
            },
        })))?;
        shown.posting = true;
        Ok(None)
    }
}

/// Tells every view of the same app which input the session has yet to answer.
fn wait_for(shown: &mut BTreeMap<ViewId, Shown>, opening: &Opening, number: Option<u64>) {
    for other in shown.values_mut() {
        let theirs = &other.opening;
        if theirs.scope == opening.scope && theirs.component == opening.component {
            other.pending = number;
        }
    }
}

/// Waits for whatever comes first. A tick is due only while a view is open.
fn next(
    executor: &Runtime,
    wakes: &mut mpsc::UnboundedReceiver<Wake>,
    link: Option<&mut Link>,
) -> Step {
    executor.block_on(async {
        let Some(link) = link else {
            return Step::Wake(wakes.recv().await);
        };
        tokio::select! {
            biased;
            wake = wakes.recv() => Step::Wake(wake),
            event = link.events.recv() => Step::Event(event),
            () = tokio::time::sleep(TICK) => Step::Tick,
        }
    })
}

impl Shown {
    fn new(opening: Opening) -> Self {
        Self {
            opening,
            look: None,
            pass: None,
            told: None,
            pending: None,
            used: 0,
            draft: None,
            posting: false,
            tail: None,
        }
    }
}

impl Link {
    fn send(&self, command: Command) {
        // A link that has ended reports that itself.
        let _ = self.commands.blocking_send(command);
    }

    fn tell(&self, client: ClientId, frame: Value) {
        self.send(Command::To { client, frame });
    }

    fn refuse(&self, client: ClientId, what: &str, problem: Problem) {
        let refused = json!({"what": what, "reason": problem.name()});
        self.tell(client, json!({ "refused": refused }));
    }

    fn close(&self, client: ClientId, reason: Refusal) {
        self.send(Command::Close { client, reason });
    }
}
