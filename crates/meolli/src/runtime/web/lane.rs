//! Keeps the open view up to date and hears what its page says.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use meolli_a2ui::Timestamp;
use meolli_agent::web_input_notice;
use meolli_discord::{DiscordClient, Snowflake};
use meolli_discord_render::{SendMarker, WebView, render_plain_text};
use meolli_store::{Record, Store};
use meolli_web::{ClientId, Command, Event, InputValue, PageFrame, Refusal, Ticket};
use serde_json::{Value, json};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::mpsc;

use super::draft::{Content, Draft, State, is_showable};
use super::{Opening, Wake, Web};
use crate::runtime::outbound::Nudge;
use crate::runtime::relay_delivery::send_body;
use crate::runtime::surface::{Look, Surfaces};
use crate::runtime::{Result, now_ms};
use crate::streams::{Streams, Tail};

/// How long a change of the surface or of the stream may stay unseen.
const TICK: Duration = Duration::from_millis(200);
/// The most direct inputs of one view. A test reaches a smaller number.
const MAX_INPUTS: u32 = if cfg!(test) { 2 } else { 500 };
/// The shortest time between two edits of the line that counts them.
const TALLY_PAUSE: Duration = Duration::from_secs(3);
/// The most parts of a stream that go out before the page is heard again.
const STREAM_PARTS: usize = 8;

pub(in crate::runtime) struct Lane {
    pub(in crate::runtime) web: Arc<Web>,
    pub(in crate::runtime) discord: Arc<DiscordClient>,
    pub(in crate::runtime) store: Store,
    pub(in crate::runtime) surfaces: Arc<Surfaces>,
    pub(in crate::runtime) streams: Streams,
    pub(in crate::runtime) outbound: Nudge,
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
    /// The number of the input that the session has yet to answer.
    pending: Option<u64>,
    used: u32,
    draft: Option<(u32, String)>,
    tail: Option<Tail>,
    tally: Option<Tally>,
}

/// The line in the thread that counts the direct inputs of a view.
struct Tally {
    marker: u32,
    message: Snowflake,
    shown: u32,
    at: Instant,
    last: String,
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
        let mut shown: Option<Shown> = None;
        loop {
            match next(&executor, &mut wakes, link.as_mut()) {
                Step::Wake(None | Some(Wake::Stop)) => break,
                Step::Wake(Some(Wake::Opened(opening))) => {
                    if let Some(earlier) = &mut shown {
                        self.count_inputs(earlier, true);
                    }
                    if let (Some(link), Some(client)) = (&link, opening.displaced) {
                        link.close(client, Refusal::Replaced);
                    }
                    if link.is_none() {
                        link = self.connect()?;
                    }
                    shown = Some(Shown::new(*opening));
                }
                Step::Event(Some(event)) => {
                    if let (Some(shown), Some(link)) = (&mut shown, &link) {
                        self.hear(shown, link, event);
                    }
                }
                Step::Event(None) => {
                    tracing::warn!("the link to the web view's Worker stopped");
                    if let Some(shown) = shown.take() {
                        self.web.views().end(shown.opening.view);
                    }
                    link = None;
                }
                Step::Tick => {}
            }
            let Some((view, connection)) = shown.as_mut().zip(link.as_ref()) else {
                continue;
            };
            let goes_on = self.keep(view, connection).unwrap_or_else(|error| {
                tracing::warn!(reason = %error, "the web view ended");
                false
            });
            if !goes_on {
                self.count_inputs(view, true);
                let client = self.web.views().end(view.opening.view);
                if let Some(client) = client {
                    connection.close(client, Refusal::Ended);
                }
                shown = None;
                link = None;
            }
        }
        if let Some((view, link)) = shown.zip(link) {
            let client = self.web.views().end(view.opening.view);
            if let Some(client) = client {
                link.close(client, Refusal::Ended);
            }
        }
        Ok(())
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
        self.count_inputs(shown, false);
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

    fn hear(&mut self, shown: &mut Shown, link: &Link, event: Event) {
        match event {
            Event::Linked => {}
            Event::Lost => {
                let mut views = self.web.views();
                if let Some(client) = views.client(shown.opening.view, SystemTime::now()) {
                    views.leave(client);
                }
            }
            Event::Left { client } => self.web.views().leave(client),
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
                let looking = self
                    .web
                    .views()
                    .client(shown.opening.view, SystemTime::now());
                if looking != Some(client) {
                    return;
                }
                let (what, taken) = match frame {
                    PageFrame::Draft { text } => ("draft", self.take_text(shown, text)),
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
                            self.take_input(shown, name, &values.collect(), state),
                        )
                    }
                };
                let problem = taken.unwrap_or_else(|error| {
                    tracing::warn!(reason = %error, "nothing was taken from the web view");
                    Some(Problem::Failed)
                });
                if let Some(problem) = problem {
                    let refused = json!({"what": what, "reason": problem.name()});
                    link.tell(client, json!({ "refused": refused }));
                }
            }
        }
    }

    fn enter(
        &self,
        shown: &mut Shown,
        link: &Link,
        client: ClientId,
        ticket: &str,
        needs_app: bool,
    ) -> std::result::Result<(), Refusal> {
        let entry = self.web.views().enter(ticket, client, SystemTime::now())?;
        if let Some(earlier) = entry.replaced {
            link.close(earlier, Refusal::Replaced);
        }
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
            self.web.views().leave(client);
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
            return self.post_draft(shown, Content::Action(input.action));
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
        self.start_tally(shown, name);
        Ok(None)
    }

    fn take_text(&mut self, shown: &mut Shown, text: String) -> Result<Option<Problem>> {
        if !is_showable(&text) {
            return Ok(Some(Problem::Text));
        }
        self.post_draft(shown, Content::Text(text))
    }

    /// Posts a draft with its buttons. Nothing reaches the session here.
    fn post_draft(&mut self, shown: &mut Shown, content: Content) -> Result<Option<Problem>> {
        let now = SystemTime::now();
        let drafts = &self.web.drafts;
        if let Some((marker, _)) = &shown.draft
            && drafts.state(*marker, now) == Some(State::Waiting)
        {
            return Ok(Some(Problem::Busy));
        }
        let opening = &shown.opening;
        let draft = Draft {
            scope: opening.scope.clone(),
            person: opening.person,
            words: opening.words,
            content,
        };
        let place = opening.scope.place.parse()?;
        let origin = format!("web-draft:{}", meolli_discord::nonce()?);
        let mut marker = None;
        let posted = send_body(
            &self.discord,
            &mut self.store,
            (place, &origin),
            None,
            |sent| {
                marker = Some(sent.get());
                drafts.add(sent, draft, now)
            },
        );
        match (posted, marker) {
            (Ok(Some(message)), Some(marker)) => {
                let guild = opening
                    .guild
                    .map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
                let url = format!("https://discord.com/channels/{guild}/{place}/{message}");
                shown.draft = Some((marker, url));
                Ok(None)
            }
            (posted, marker) => {
                if let Some(marker) = marker {
                    drafts.remove(marker);
                }
                if let Err(error) = posted {
                    tracing::warn!(reason = %error, "Discord did not take a draft");
                }
                Ok(Some(Problem::Failed))
            }
        }
    }

    /// Posts the line that counts the inputs with the first one.
    fn start_tally(&mut self, shown: &mut Shown, name: String) {
        if let Some(tally) = &mut shown.tally {
            tally.last = name;
            return;
        }
        let words = shown.opening.words;
        let posted = (|| {
            let place = shown.opening.scope.place.parse()?;
            let origin = format!("web-inputs:{}", meolli_discord::nonce()?);
            let mut marker = 0;
            let message = send_body(
                &self.discord,
                &mut self.store,
                (place, &origin),
                None,
                |sent| {
                    marker = sent.get();
                    line(sent, &words.tally(shown.used, &name))
                },
            )?;
            Ok::<_, Box<dyn std::error::Error>>(message.map(|message| (marker, message)))
        })();
        match posted {
            Ok(Some((marker, message))) => {
                shown.tally = Some(Tally {
                    marker,
                    message,
                    shown: shown.used,
                    at: Instant::now(),
                    last: name,
                });
            }
            Ok(None) => {}
            Err(error) => tracing::warn!(reason = %error, "the web inputs could not be counted"),
        }
    }

    /// Brings that line up to date, now or when the last edit is long enough ago.
    fn count_inputs(&self, shown: &mut Shown, now: bool) {
        let Some(tally) = &mut shown.tally else {
            return;
        };
        if tally.shown == shown.used || !(now || tally.at.elapsed() >= TALLY_PAUSE) {
            return;
        }
        let text = shown.opening.words.tally(shown.used, &tally.last);
        let edited = SendMarker::new(tally.marker)
            .zip(shown.opening.scope.place.parse().ok())
            .map(|(marker, place)| {
                let body = line(marker, &text);
                self.discord
                    .edit_in(place, tally.message, tally.marker, &body)
            });
        if let Some(Err(error)) = edited {
            tracing::warn!(reason = %error, "the count of web inputs is out of date");
        }
        tally.shown = shown.used;
        tally.at = Instant::now();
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

fn line(marker: SendMarker, text: &str) -> Value {
    render_plain_text(&format!("-# {text}"), marker)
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
            tail: None,
            tally: None,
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

    fn close(&self, client: ClientId, reason: Refusal) {
        self.send(Command::Close { client, reason });
    }
}
