//! One card with the work of the Gaebu teams, corrected in place whenever the work changes.
//!
//! The card is where `!board` was last written. A child `gaebu` waits for the next change, and
//! only while there is a card to correct.
use std::collections::HashMap;
use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use meolli_discord::{DiscordClient, Snowflake};
use meolli_discord_render::{SendMarker, render_plain_text, render_text_box};
use meolli_relay::Pager;
use meolli_store::{PendingSend, Record, Store};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::gaebu::{Answer, Board, Finished, Item, Team, follow};
use super::waiting::{Asks, Look, Rows, Watch};
use super::{Clients, Language, bounded, displayable};
use crate::runtime::backoff::Backoff;
use crate::runtime::outbound::Nudge;
use crate::runtime::relay_delivery::{keep_closed, send_body};
use crate::runtime::surface::Surfaces;
use crate::runtime::{Result, now_ms, refused, surface};
use crate::visible::escaped;

/// How long finished work stays on the card.
const FINISHED_MS: i64 = 24 * 60 * 60 * 1000;
/// How much longer than its wait a `gaebu` may take before it counts as stuck.
const GRACE: Duration = Duration::from_secs(10);
/// The least time between two questions, so that a burst of changes is one edit.
const PAUSE: Duration = Duration::from_secs(1);
/// Failed reads in a row, over a few seconds, before the card says that it stands still.
const MISSES: u8 = 3;

/// Discord counts 4,000 characters over all texts of a message.
const TEXT: usize = 3_900;
/// What a section takes besides its heading to say how much it leaves out.
const MORE: usize = 20;
const TITLE: usize = 80;
/// Room for a whole question, because a person has to decide on it.
const QUESTION: usize = 500;
/// The latest finished work. A phone shows the end of a message first, so a long list would push
/// the open work out of sight.
const FINISHED: usize = 5;
/// Discord allows 40 components in a message. The box, the title, the line below the answers and
/// the two texts at the end take the others.
const SECTIONS: usize = 35;

/// Something waits for an answer. The first line says the same, for whoever does not see it.
const RED: u32 = 0x00ED_4245;
/// Work stands still, but nobody has asked anything.
const YELLOW: u32 = 0x00F0_B232;
const GREY: u32 = 0x0080_848E;

/// The colour of a card, its parts and its title.
const COLOUR: &str = "/components/0/accent_color";
const PARTS: &str = "/components/0/components";
const TITLE_TEXT: &str = "/components/0/components/0/content";
/// What stands before the time in the last text, and nowhere else: names and titles are escaped.
const TIME: &str = " <t:";
/// Stands before the title of a card that no longer follows the work.
const WARNING: &str = "⚠️";

/// Posts the card a person asked for, or says why there is none.
pub(super) fn post(
    clients: &Clients,
    pager: &Pager,
    store: &mut Store,
    discord: &DiscordClient,
    surfaces: &Surfaces,
    (place, queued): (Snowflake, &Record),
    l: Language,
) -> Result<Option<&'static str>> {
    let now = now_ms()?;
    let since = now - FINISHED_MS;
    let answer = bounded(follow(&clients.gaebu, since, None, Duration::ZERO));
    let Some(Answer::Board(board)) = answer else {
        return Ok(Some(l.pick(
            "이 컴퓨터의 Gaebu에서 현황을 읽지 못했습니다. gaebu 0.13.0 이상이 필요합니다.",
            "No board from Gaebu on this computer. It needs gaebu 0.13.0 or later.",
        )));
    };
    let sessions = Look::take(clients, pager).asks(surfaces).rows(discord, l)?;
    let origin = format!("board:{}", queued.origin);
    let sent = send_body(discord, store, (place, &origin), None, |marker| {
        render(&board, &sessions, l, now / 1000, marker)
    });
    match sent {
        Ok(Some(_)) => {
            store.acknowledge(&queued.origin)?;
            return Ok(None);
        }
        // Discord did not say whether it took the card, so nothing could correct it.
        Ok(None) => tracing::warn!("a board may not have arrived"),
        // Trying again would hold back everything else written here.
        Err(error) if refused(error.as_ref()) => {
            tracing::warn!(reason = %error, "Discord refused a board");
        }
        Err(error) => return Err(error),
    }
    Ok(Some(l.pick(
        "현황판을 올리지 못했습니다. `!board`를 다시 보내세요.",
        "The board could not be posted. Write `!board` again.",
    )))
}

struct Waiter {
    stop: oneshot::Sender<()>,
    worker: JoinHandle<Option<Answer>>,
}

/// Keeps the card current for as long as there is one.
pub(in crate::runtime) struct Boards {
    gaebu: PathBuf,
    wait: Duration,
    nudge: Nudge,
    /// The marker of the card that everything below is about.
    card: Option<u32>,
    waiter: Option<Waiter>,
    /// The last board Gaebu gave, or None once the card stands still.
    board: Option<Board>,
    asked: Option<Instant>,
    reads: Backoff,
    misses: u8,
    watch: Watch,
    asks: Asks,
    /// Something has changed that the card does not show yet.
    due: bool,
    edits: Backoff,
    ends: Backoff,
}

impl Drop for Boards {
    fn drop(&mut self) {
        self.rest();
    }
}

impl Boards {
    pub(in crate::runtime) fn new(clients: Clients, pager: Pager, nudge: Nudge) -> Self {
        Self {
            gaebu: clients.gaebu.clone(),
            wait: clients.board_wait,
            nudge: nudge.clone(),
            card: None,
            waiter: None,
            board: None,
            asked: None,
            reads: Backoff::default(),
            misses: 0,
            watch: Watch::new(clients, pager, nudge),
            asks: Asks::default(),
            due: false,
            edits: Backoff::default(),
            ends: Backoff::default(),
        }
    }

    pub(in crate::runtime) fn round(
        &mut self,
        store: &mut Store,
        discord: &DiscordClient,
        surfaces: &Surfaces,
    ) -> Result<()> {
        let cards = store.boards()?;
        let mut live = None;
        let mut over = vec![];
        for card in &cards {
            let closed = store.room(&card.place)?.is_some_and(|room| room.closed);
            if live.is_none() && !closed {
                live = Some(card);
            } else {
                over.push((card, closed));
            }
        }
        // An answer about an earlier card can be older than what a new one shows.
        if self.card != live.map(|card| card.marker) {
            self.rest();
            self.card = live.map(|card| card.marker);
        }
        let shown = match live {
            Some(card) => self.follow(store, discord, surfaces, card),
            None => Ok(()),
        };
        let mut ended = Ok(());
        if !over.is_empty() && self.ends.ready() {
            ended = over
                .into_iter()
                .try_for_each(|(card, closed)| retire(store, discord, card, closed));
            match ended {
                Ok(()) => self.ends.reset(),
                Err(_) => self.ends.fail(),
            }
        }
        shown.and(ended)
    }

    fn follow(
        &mut self,
        store: &Store,
        discord: &DiscordClient,
        surfaces: &Surfaces,
        card: &PendingSend,
    ) -> Result<()> {
        self.hear();
        self.ask()?;
        if !self.edits.ready() {
            return Ok(());
        }
        let shown = self.show(store, discord, surfaces, card);
        match shown {
            Ok(()) => self.edits.reset(),
            Err(_) => self.edits.fail(),
        }
        shown
    }

    /// Stops asking Gaebu. The next card starts from the beginning.
    fn rest(&mut self) {
        if let Some(Waiter { stop, worker }) = self.waiter.take() {
            drop(stop);
            let _ = worker.join();
        }
        self.board = None;
        self.asked = None;
        self.misses = 0;
        self.watch.rest();
        self.asks = Asks::default();
        self.due = false;
        self.reads.reset();
        self.edits.reset();
    }

    /// Takes the answer of a `gaebu` that has ended.
    fn hear(&mut self) {
        let Some(waiter) = self.waiter.take_if(|waiter| waiter.worker.is_finished()) else {
            return;
        };
        if let Some(answer) = waiter.worker.join().ok().flatten() {
            self.reads.reset();
            self.misses = 0;
            if let Answer::Board(board) = answer {
                self.board = Some(board);
                self.due = true;
            }
            return;
        }
        let limit = self.wait + GRACE;
        let stuck = self.asked.is_some_and(|asked| asked.elapsed() >= limit);
        self.reads.fail();
        self.misses = if stuck {
            MISSES
        } else {
            self.misses.saturating_add(1)
        };
        if self.misses >= MISSES {
            self.board = None;
            self.due = true;
        }
    }

    fn ask(&mut self) -> Result<()> {
        let rested = self.asked.is_none_or(|asked| asked.elapsed() >= PAUSE);
        if self.waiter.is_some() || !rested || !self.reads.ready() {
            return Ok(());
        }
        self.asked = Some(Instant::now());
        let since = now_ms()? - FINISHED_MS;
        let token = self.board.as_ref().map(|board| board.token.clone());
        let (gaebu, wait) = (self.gaebu.clone(), self.wait);
        let nudge = self.nudge.clone();
        let (stop, stopped) = oneshot::channel();
        let worker = std::thread::spawn(move || {
            let answer = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok()?
                .block_on(async {
                    let answer = follow(&gaebu, since, token.as_deref(), wait);
                    tokio::select! {
                        _ = stopped => None,
                        answer = tokio::time::timeout(wait + GRACE, answer) => answer.ok().flatten(),
                    }
                });
            nudge.send();
            answer
        });
        self.waiter = Some(Waiter { stop, worker });
        Ok(())
    }

    fn show(
        &mut self,
        store: &Store,
        discord: &DiscordClient,
        surfaces: &Surfaces,
        card: &PendingSend,
    ) -> Result<()> {
        let Some(look) = self.watch.seen() else {
            return Ok(());
        };
        let asks = look.asks(surfaces);
        if asks != self.asks {
            self.asks = asks;
            self.due = true;
        }
        if !self.due {
            return Ok(());
        }
        let l = Language::owner(store, discord.dm_owner())?;
        let marker = SendMarker::new(card.marker).ok_or("invalid board marker")?;
        let old: Value = serde_json::from_str(card.body.as_deref().unwrap_or_default())?;
        let body = match &self.board {
            Some(board) => {
                let sessions = self.asks.rows(discord, l)?;
                let now = now_ms()? / 1000;
                let changed = stamp(&old).unwrap_or(now);
                let body = render(board, &sessions, l, changed, marker);
                if has_news(&body, &old) {
                    render(board, &sessions, l, now, marker)
                } else {
                    body
                }
            }
            None if self.misses >= MISSES => stopped(old.clone(), l),
            // The first answer is on its way.
            None => return Ok(()),
        };
        if body != old {
            match edit(discord, card, &body) {
                Ok(()) => store.save_panel(card.marker, &body)?,
                Err(error) if is_missing(error.as_ref()) => {
                    store.save_panel(card.marker, &json!({"components": []}))?;
                }
                Err(error) => return Err(error),
            }
        }
        self.due = false;
        Ok(())
    }
}

/// Ends a card that a newer one has replaced, or whose room has closed.
fn retire(store: &Store, discord: &DiscordClient, card: &PendingSend, closed: bool) -> Result<()> {
    let marker = SendMarker::new(card.marker).ok_or("invalid board marker")?;
    let l = Language::owner(store, discord.dm_owner())?;
    let text = if closed {
        l.pick(
            "-# 방이 닫혀 현황판도 끝났습니다. 다른 대화에서 !board를 보내면 다시 열립니다.",
            "-# The board ended with this room. Write !board elsewhere to open it again.",
        )
    } else {
        l.pick(
            "-# 지난 현황판 · 최신 현황판은 !board를 마지막으로 보낸 대화에 있습니다.",
            "-# Previous board · The current one is where !board was last written.",
        )
    };
    let body = render_plain_text(text, marker);
    match edit(discord, card, &body) {
        Err(error) if refused(error.as_ref()) => {
            tracing::warn!(reason = %error, "Discord refused to end an old board");
        }
        done => done?,
    }
    keep_closed(discord, store, card.place.parse()?)?;
    store.save_panel(card.marker, &body)?;
    Ok(())
}

fn edit(discord: &DiscordClient, card: &PendingSend, body: &Value) -> Result<()> {
    let id = card.message.as_deref().ok_or("a board without a message")?;
    let place = card.place.parse()?;
    surface::edit(
        discord,
        place,
        id.parse()?,
        (card.marker, false),
        body.into(),
    )?;
    Ok(())
}

fn is_missing(error: &(dyn std::error::Error + 'static)) -> bool {
    error
        .downcast_ref::<meolli_discord::Error>()
        .is_some_and(meolli_discord::Error::is_missing)
}

/// Whether a card tells more than that lines have left an older one. Finished work that grows
/// too old only leaves, and nobody did anything then.
fn has_news(card: &Value, older: &Value) -> bool {
    let mut known = work(older).into_iter();
    !work(card).iter().all(|line| known.any(|old| old == *line))
}

/// The teams, the rows and the counts of a card, without its title, which says the same, and the
/// lines that tell how much a section has or leaves out.
fn work(card: &Value) -> Vec<&str> {
    lines(card)
        .filter_map(|line| match line.split_once(TIME) {
            Some((counts, _)) => Some(counts),
            None => (line.starts_with("### ") || line.starts_with("- ")).then_some(line),
        })
        .collect()
}

/// When the work last changed, as the card says it.
fn stamp(card: &Value) -> Option<i64> {
    let (_, time) = lines(card).find_map(|line| line.split_once(TIME))?;
    time.split(':').next()?.parse().ok()
}

fn lines(card: &Value) -> impl Iterator<Item = &str> {
    let parts = card.pointer(PARTS).and_then(Value::as_array);
    let texts = parts
        .into_iter()
        .flatten()
        .filter_map(|part| part["content"].as_str());
    texts.flat_map(str::lines)
}

/// The card as it is, with a title that says how far it can be trusted. It loses the quiet
/// colour, because something may wait by now.
fn stopped(mut card: Value, l: Language) -> Value {
    let title = card.pointer(TITLE_TEXT).and_then(Value::as_str);
    let title = title.and_then(|title| title.strip_prefix("## "));
    let Some(title) = title.filter(|title| !title.starts_with(WARNING)) else {
        return card;
    };
    let title = l.pick(
        format!("## {WARNING} 갱신 멈춤 · {title}\n-# Gaebu를 읽지 못해 마지막으로 본 내용입니다."),
        format!("## {WARNING} Not updating · {title}\n-# Gaebu does not answer. This is the last it said."),
    );
    let quiet = card.pointer(COLOUR) == Some(&json!(GREY));
    let colour = quiet.then(|| json!(YELLOW));
    for (part, value) in [(TITLE_TEXT, Some(json!(title))), (COLOUR, colour)] {
        if let (Some(part), Some(value)) = (card.pointer_mut(part), value) {
            *part = value;
        }
    }
    card
}

fn render(board: &Board, sessions: &Rows, l: Language, changed: i64, marker: SendMarker) -> Value {
    let busy: Vec<_> = board
        .teams
        .iter()
        .filter_map(|team| Some((team, team.schedule.as_ref()?)))
        .filter(|(_, work)| !work.items.is_empty() || !work.finished.is_empty())
        .collect();
    let mut unread = unread_rows(board, l);
    unread.extend(sessions.unread.clone());
    let glance = Glance::of(board, sessions.asks.len(), unread.len());

    let mut sections = vec![];
    let questions = board.user_queue.iter().map(|asked| question(asked, l));
    sections.push(Section {
        heading: None,
        team: None,
        rows: questions.chain(sessions.asks.iter().cloned()).collect(),
        finished: false,
    });
    sections.push(Section {
        heading: Some(l.pick("읽지 못한 기록", "Records that could not be read")),
        team: None,
        rows: unread,
        finished: false,
    });
    let several = busy.len() > 1;
    for (index, (team, work)) in busy.iter().enumerate() {
        let name = several.then_some((index, team.name.as_str()));
        sections.extend(Group::ALL.map(|group| Section {
            heading: Some(group.heading(l)),
            team: name,
            rows: open_rows(team, &work.items, group, l),
            finished: false,
        }));
    }
    let mut finished: Vec<_> = busy.iter().flat_map(|(_, work)| &work.finished).collect();
    finished.sort_by_key(|done| std::cmp::Reverse(done.at));
    sections.push(Section {
        heading: Some(l.pick("지난 24시간에 끝난 일", "Finished in the last 24 hours")),
        // Without a name it would read as the work of the team above it.
        team: several.then_some((busy.len(), l.pick("모든 팀", "All teams"))),
        rows: finished.into_iter().map(finished_row).collect(),
        finished: true,
    });
    sections.retain(|section| !section.rows.is_empty());

    let mut texts = lay_out(&sections, l);
    if texts.is_empty() {
        texts.push(l.pick("열린 일이 없습니다.", "No open work.").to_owned());
    }
    texts.insert(0, glance.title(l));
    texts.push(glance.counts(l, changed));
    // A line sets the answers, which come first, apart from the work.
    let answers = if glance.asked > 0 { 2 } else { 0 };
    let work = texts.split_off(answers);
    render_text_box(&[texts, work], glance.colour(), marker)
}

/// What the colour, the first line and the last one tell before anything else is read.
struct Glance {
    asked: usize,
    stuck: usize,
    active: usize,
    waiting: usize,
    unread: usize,
}

impl Glance {
    fn of(board: &Board, asks: usize, unread: usize) -> Self {
        let teams = board.teams.iter().filter_map(|team| team.schedule.as_ref());
        let groups: Vec<_> = teams.flat_map(|work| &work.items).map(Group::of).collect();
        let [stuck, active, waiting] =
            Group::ALL.map(|g| groups.iter().filter(|of| **of == g).count());
        Self {
            asked: board.user_queue.len() + asks,
            stuck,
            active,
            waiting,
            unread,
        }
    }

    fn colour(&self) -> u32 {
        if self.asked > 0 {
            RED
        } else if self.stuck + self.unread > 0 {
            YELLOW
        } else {
            GREY
        }
    }

    /// The first line says whether something waits for the reader, also when nothing does,
    /// because a missing count says nothing.
    fn title(&self, l: Language) -> String {
        let Self {
            asked,
            stuck,
            unread,
            ..
        } = self;
        let mut title = if *asked == 0 {
            l.pick("## 답할 것 없음", "## Nothing to answer").to_owned()
        } else {
            l.pick(
                format!("## 답할 것 {asked}개"),
                format!("## {asked} to answer"),
            )
        };
        if *stuck > 0 {
            title.push_str(&l.pick(format!(" · 멈춘 일 {stuck}개"), format!(" · {stuck} stuck")));
        }
        if *unread > 0 {
            title.push_str(&l.pick(
                format!(" · 읽지 못한 기록 {unread}개"),
                format!(" · {unread} unreadable"),
            ));
        }
        title
    }

    /// The last line has the counts again, because a phone shows the end of a message first.
    fn counts(&self, l: Language, changed: i64) -> String {
        let Self {
            asked,
            stuck,
            active,
            waiting,
            ..
        } = self;
        let counts = l.pick(
            format!(
                "답할 것 {asked} · 멈춤 {stuck} · 진행 {active} · 대기 {waiting} · 마지막 변경"
            ),
            format!(
                "To answer {asked} · Stuck {stuck} · Active {active} · Next {waiting} · Last change"
            ),
        );
        format!("-# {counts}{TIME}{changed}:R>")
    }
}

/// Every section with its count, and as many rows as the message has room for.
fn lay_out(sections: &[Section<'_>], l: Language) -> Vec<String> {
    let mut team = None;
    let headings: Vec<_> = sections
        .iter()
        .map(|section| {
            let names_team = section.team.filter(|name| team != Some(*name));
            team = section.team.or(team);
            section.heading(names_team, l)
        })
        .collect();
    // The title and the line for the sections that have no room take the first part.
    let mut left = TEXT - 200;
    let fit = headings
        .iter()
        .take(SECTIONS)
        .take_while(|heading| {
            let size = length(heading) + MORE;
            let fits = size <= left;
            left = left.saturating_sub(size);
            fits
        })
        .count();
    let mut texts = headings;
    texts.truncate(fit);
    for finished in [false, true] {
        for (section, text) in sections.iter().zip(&mut texts) {
            if section.finished == finished {
                section.fill(text, l, &mut left);
            }
        }
    }
    let rest: usize = sections[fit..].iter().map(|s| s.rows.len()).sum();
    if rest > 0 {
        texts.push(l.pick(
            format!("-# 자리가 모자라 {rest}개를 더 보이지 못했습니다."),
            format!("-# {rest} more did not fit."),
        ));
    }
    texts
}

fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

struct Section<'a> {
    /// None for the one that the title of the card is about.
    heading: Option<&'static str>,
    /// The place and name of its team, when the card shows several.
    team: Option<(usize, &'a str)>,
    rows: Vec<String>,
    /// Finished work takes only the room that everything else leaves.
    finished: bool,
}

impl Section<'_> {
    fn heading(&self, team: Option<(usize, &str)>, l: Language) -> String {
        let Some(heading) = self.heading else {
            return String::new();
        };
        let total = self.rows.len();
        let mut text = team.map_or_else(String::new, |(_, name)| {
            format!("### {}\n", escaped(&cut(name, 24)))
        });
        text.push_str(&l.pick(
            format!("**{heading} {total}개**"),
            format!("**{heading} · {total}**"),
        ));
        text
    }

    /// Adds as many rows as fit into what is left, and says how many it leaves out.
    fn fill(&self, text: &mut String, l: Language, left: &mut usize) {
        let most = if self.finished { FINISHED } else { usize::MAX };
        for (index, row) in self.rows.iter().enumerate() {
            let size = length(row) + 1;
            if !text.is_empty() {
                text.push('\n');
            }
            if index == most || size > *left {
                let more = self.rows.len() - index;
                text.push_str(&l.pick(format!("-# 외 {more}개"), format!("-# {more} more")));
                break;
            }
            *left -= size;
            text.push_str(row);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Stuck,
    Active,
    Waiting,
}

impl Group {
    const ALL: [Self; 3] = [Self::Stuck, Self::Active, Self::Waiting];

    /// A stage this version does not know needs a person to look, so it is never hidden.
    fn of(item: &Item) -> Self {
        match item.stage.as_str() {
            "working" | "review" | "awaiting_acceptance" | "dispatching" => Self::Active,
            "ready" | "unassigned" | "dependency_wait" => Self::Waiting,
            _ => Self::Stuck,
        }
    }

    fn heading(self, l: Language) -> &'static str {
        match self {
            Self::Stuck => l.pick("멈춘 일", "Stuck"),
            Self::Active => l.pick("진행 중", "Active"),
            Self::Waiting => l.pick("대기 중", "Up next"),
        }
    }
}

/// What a stage adds to its group.
fn stage(item: &Item, l: Language) -> &str {
    match item.stage.as_str() {
        "working" | "ready" | "unassigned" => "",
        "review" => l.pick("확인 중", "in review"),
        "awaiting_acceptance" | "dispatching" => l.pick("맡기는 중", "being handed over"),
        "dependency_wait" => l.pick("앞 일을 기다림", "waits for earlier work"),
        "blocked" => l.pick("막힘", "blocked"),
        "held" => l.pick("보류", "on hold"),
        "vacant" => l.pick("담당 세션 없음", "no session"),
        "cancelled" => l.pick("취소 중", "being cancelled"),
        "unknown" => l.pick("확인 필요", "needs a look"),
        other => other,
    }
}

/// One row for each part of a team's records that Gaebu could not read.
fn unread_rows(board: &Board, l: Language) -> Vec<String> {
    let open = l.pick("열린 일", "open work");
    let finished = l.pick("끝난 일", "finished work");
    let teams = board
        .teams
        .iter()
        .filter_map(|team| Some((team, team.schedule.as_ref()?)));
    teams
        .flat_map(|(team, work)| {
            let open = work.error.as_ref().map(|_| open);
            let finished = work.finished_error.as_ref().map(|_| finished);
            let parts = [open, finished].into_iter().flatten();
            parts.map(|part| row(&team.name, TITLE, "", part))
        })
        .collect()
}

fn open_rows(team: &Team, items: &[Item], group: Group, l: Language) -> Vec<String> {
    let members: HashMap<_, _> = team
        .bus
        .iter()
        .flat_map(|unit| &unit.members)
        .filter_map(|member| Some((member.id.as_str(), member.alias.as_deref()?)))
        .collect();
    items
        .iter()
        .filter(|item| Group::of(item) == group)
        .map(|item| {
            let who = item
                .dispatches
                .last()
                .filter(|_| group != Group::Waiting)
                .and_then(|dispatch| members.get(dispatch.assignee.id.as_str()))
                .map(|alias| mention(alias));
            row(
                &item.title,
                TITLE,
                who.as_deref().unwrap_or_default(),
                stage(item, l),
            )
        })
        .collect()
}

/// A question with its asker. Gaebu writes `<id> <alias> (<team>): <question>`, with the state of
/// the asker's seat after the alias when no session is there to take the answer.
fn question(asked: &str, l: Language) -> String {
    let parts = asked.split_once("): ").and_then(|(asker, question)| {
        let alias = asker.split(' ').nth(1).filter(|name| displayable(name))?;
        Some((alias, question, asker.contains(" [")))
    });
    let Some((alias, question, absent)) = parts else {
        return row(asked, QUESTION, "", "");
    };
    let state = if absent {
        l.pick(" · 담당 세션 없음", " · no session")
    } else {
        ""
    };
    let question = escaped(&cut(question, QUESTION));
    format!("- {} · {question}{state}", mention(alias))
}

fn finished_row(done: &Finished) -> String {
    let who: Vec<_> = done.workers.iter().map(|w| mention(w)).collect();
    row(&done.title, TITLE, &who.join(" "), "")
}

fn mention(alias: &str) -> String {
    format!("`@{}`", alias.replace('`', ""))
}

fn row(title: &str, most: usize, who: &str, stage: &str) -> String {
    let title = escaped(&cut(title, most));
    let details = [title.as_str(), who, stage];
    let details: Vec<_> = details.into_iter().filter(|d| !d.is_empty()).collect();
    format!("- {}", details.join(" · "))
}

/// One line of at most `most` characters.
fn cut(text: &str, most: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= most {
        return line;
    }
    let mut line: String = line.chars().take(most - 1).collect();
    line.push('…');
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: &str = "가나다 * 가나다 * 가나다 * 가나다 * 가나다 * 가나다 * 가나다 * 가나다 * 가나다 * 가나다 * ";

    /// Teams with work in every group.
    fn board(teams: usize, open: usize, finished: usize) -> Board {
        let stages = ["working", "blocked", "ready"];
        let item = |stage| json!({"title":LONG,"stage":stage,"dispatches":[]});
        let items: Vec<_> = stages.iter().flat_map(|s| vec![item(s); open]).collect();
        let done = vec![json!({"title":LONG,"at":1,"workers":["helper"]}); finished];
        let schedule = json!({"items":items,"finished":done});
        let team = json!({"name":LONG,"bus":[],"schedule":schedule});
        serde_json::from_value(json!({"teams":vec![team; teams],"user_queue":[LONG]})).unwrap()
    }

    fn texts(board: &Board, locale: Option<&str>) -> Vec<String> {
        let marker = SendMarker::new(i32::MAX.cast_unsigned()).unwrap();
        let sessions = Rows {
            asks: vec!["- `@helper` · waits".to_owned(); 2],
            unread: None,
        };
        let body = render(
            board,
            &sessions,
            Language::of(locale),
            1_800_000_000,
            marker,
        );
        let parts = body.pointer(PARTS).unwrap().as_array().unwrap().iter();
        parts
            .map(|part| part["content"].as_str().unwrap_or_default().to_owned())
            .collect()
    }

    #[test]
    fn a_long_board_fits_and_counts_what_it_leaves_out() {
        for (teams, open, finished) in [(1, 1, 200), (1, 30, 90), (4, 7, 40), (9, 3, 9), (60, 1, 1)]
        {
            for locale in [None, Some("en-US")] {
                let texts = texts(&board(teams, open, finished), locale);
                assert!(texts.len() < 40, "{}", texts.len());
                let size: usize = texts.iter().map(|t| t.encode_utf16().count()).sum();
                assert!(size <= 4_000, "{size}");
                let all = texts.join("\n");
                let left_out: usize = all
                    .lines()
                    .filter(|line| !line.contains(TIME))
                    .filter_map(|line| line.strip_prefix("-# ")?.split(' ').find_map(count))
                    .sum();
                let rows = all.lines().filter(|line| line.starts_with("- ")).count();
                assert_eq!(rows + left_out, teams * (3 * open + finished) + 3);
            }
        }
    }

    fn count(word: &str) -> Option<usize> {
        word.split('개').next()?.parse().ok()
    }

    #[test]
    fn finished_work_leaves_room_for_open_work_of_every_team() {
        let all = texts(&board(2, 2, 100), None).join("\n");
        assert_eq!(all.matches("**멈춘 일 2개**\n- ").count(), 2);
        assert_eq!(all.matches(" · 막힘").count(), 4, "{all}");
        assert_eq!(all.matches("-# 외 195개").count(), 1, "{all}");
        // Two teams of one name are still two teams.
        assert_eq!(all.matches("### ").count(), 3);
        assert!(all.rfind("**대기 중") < all.find("### 모든 팀\n**지난 24시간"));
    }

    #[test]
    fn the_first_line_says_what_the_colour_says() {
        let stuck = json!({"items":[{"title":"Pick a host","stage":"blocked"}]});
        let unread = json!({"error":{"code":"x"},"finished_error":{"code":"x"}});
        let going = json!({"items":[{"title":"Launch","stage":"working"}]});
        let asks = ["- `@helper` · waits".to_owned()];
        let blind = Some("- session states".to_owned());
        for (work, asks, blind, colour, ko, en) in [
            (
                &stuck,
                &asks[..],
                &None,
                RED,
                "답할 것 1개 · 멈춘 일 1개",
                "1 to answer · 1 stuck",
            ),
            (
                &stuck,
                &[],
                &None,
                YELLOW,
                "답할 것 없음 · 멈춘 일 1개",
                "Nothing to answer · 1 stuck",
            ),
            (
                &unread,
                &[],
                &blind,
                YELLOW,
                "답할 것 없음 · 읽지 못한 기록 3개",
                "Nothing to answer · 3 unreadable",
            ),
            (
                &going,
                &[],
                &blind,
                YELLOW,
                "답할 것 없음 · 읽지 못한 기록 1개",
                "Nothing to answer · 1 unreadable",
            ),
            (
                &going,
                &[],
                &None,
                GREY,
                "답할 것 없음",
                "Nothing to answer",
            ),
        ] {
            let sessions = Rows {
                asks: asks.to_vec(),
                unread: blind.clone(),
            };
            let board = json!({"teams":[{"name":"shop","schedule":work}]});
            let board: Board = serde_json::from_value(board).unwrap();
            for (locale, line) in [(None, ko), (Some("en-US"), en)] {
                let marker = SendMarker::new(1).unwrap();
                let body = render(&board, &sessions, Language::of(locale), 1, marker);
                assert_eq!(body.pointer(TITLE_TEXT), Some(&json!(format!("## {line}"))));
                assert_eq!(body.pointer(COLOUR), Some(&json!(colour)));
            }
        }
    }

    #[test]
    fn an_outage_is_no_change_of_the_work() {
        let marker = SendMarker::new(1).unwrap();
        let l = Language::of(None);
        let body = render(&board(1, 1, 1), &Rows::default(), l, 1_800_000_000, marker);
        let standing = stopped(body.clone(), l);
        assert_ne!(standing, body);
        assert_eq!(stopped(standing.clone(), l), standing);
        assert!(!has_news(&standing, &body) && !has_news(&body, &standing));
        assert_eq!(stamp(&standing), Some(1_800_000_000));
        let title = standing.pointer(TITLE_TEXT).unwrap().as_str().unwrap();
        assert!(
            title.starts_with("## ⚠️ 갱신 멈춤 · 답할 것 1개 · 멈춘 일 1개\n-# "),
            "{title}"
        );
        assert_eq!(standing.pointer(COLOUR), Some(&json!(RED)));
        let empty: Board = serde_json::from_value(json!({"teams":[]})).unwrap();
        let calm = render(&empty, &Rows::default(), l, 1, marker);
        assert_eq!(calm.pointer(COLOUR), Some(&json!(GREY)));
        assert_eq!(stopped(calm, l).pointer(COLOUR), Some(&json!(YELLOW)));
        // A card of an earlier version keeps its form until there is work to show.
        let earlier = json!({"components":[{"type":10,"content":"## Old\n-# x"},{"type":10}]});
        assert_eq!(stopped(earlier.clone(), l), earlier);
    }

    #[test]
    fn finished_work_that_grows_too_old_is_no_news() {
        let marker = SendMarker::new(1).unwrap();
        let card = |open, finished| {
            let board = board(1, open, finished);
            render(
                &board,
                &Rows::default(),
                Language::of(None),
                1_800_000_000,
                marker,
            )
        };
        for (before, after) in [(9, 8), (2, 1), (1, 0)] {
            assert_ne!(card(1, after), card(1, before));
            assert!(!has_news(&card(1, after), &card(1, before)));
            assert!(!has_news(&card(0, after), &card(0, before)));
        }
        assert!(has_news(&card(1, 1), &card(1, 0)));
        assert!(has_news(&card(1, 0), &card(2, 0)));

        // The order of the work is part of it.
        let queue = |titles: [&str; 2]| {
            let items = titles.map(|title| json!({"title":title,"stage":"ready"}));
            let board = json!({"teams":[{"name":"shop","schedule":{"items":items}}]});
            let board = serde_json::from_value(board).unwrap();
            render(
                &board,
                &Rows::default(),
                Language::of(None),
                1_800_000_000,
                marker,
            )
        };
        assert!(has_news(&queue(["one", "two"]), &queue(["two", "one"])));
    }

    #[test]
    fn a_question_names_who_asked() {
        let l = Language::of(None);
        for (asked, shown) in [
            (
                "e-5 helper (shop): Ship it (now): yes?",
                "- `@helper` · Ship it \\(now\\)\\: yes\\?",
            ),
            (
                "e-5 helper [vacant] (shop): Ship it",
                "- `@helper` · Ship it · 담당 세션 없음",
            ),
            ("Ship it", "- Ship it"),
        ] {
            assert_eq!(question(asked, l), shown);
        }
    }

    #[test]
    fn records_that_cannot_be_read_are_named() {
        let board = json!({"teams":[
            {"name":"shop","bus":[],"schedule":{"registered":true,"state":"error",
                "error":"the file is damaged","reason":"internal"}},
            {"name":"site","bus":[],"schedule":{"items":[],"error":{"reason":"io","message":"gone"}}},
            {"name":"game","bus":[],"schedule":{"items":[],"finished_error":"damaged"}},
            {"name":"idle","bus":[],"schedule":{"items":[],"finished":[],"error":null}}]});
        let all = texts(&serde_json::from_value(board).unwrap(), None).join("\n");
        let listed = "**읽지 못한 기록 3개**\n- shop · 열린 일\n- site · 열린 일\n- game · 끝난 일";
        assert!(all.contains(listed), "{all}");
    }
}
