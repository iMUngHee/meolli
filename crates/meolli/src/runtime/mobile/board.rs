//! One card with the work of the Gaebu teams, corrected in place whenever the work changes.
//!
//! The card is where `!board` was last written. A child `gaebu` waits for the next change, and
//! only while there is a card to correct.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use meolli_discord::{DiscordClient, Snowflake};
use meolli_discord_render::{SendMarker, render_plain_text};
use meolli_store::{PendingSend, Record, Store};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::gaebu::{Answer, Board, Finished, Item, Team, follow};
use super::{Clients, Language, bounded};
use crate::runtime::backoff::Backoff;
use crate::runtime::outbound::Nudge;
use crate::runtime::relay_delivery::{keep_closed, send_body};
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
/// Discord allows 40 components in a message.
const SECTIONS: usize = 36;

/// Posts the card a person asked for, or says why there is none.
pub(super) fn post(
    gaebu: &Path,
    store: &mut Store,
    discord: &DiscordClient,
    place: Snowflake,
    queued: &Record,
    l: Language,
) -> Result<Option<&'static str>> {
    let now = now_ms()?;
    let since = now - FINISHED_MS;
    let answer = bounded(follow(gaebu, since, None, Duration::ZERO));
    let Some(Answer::Board(board)) = answer else {
        return Ok(Some(l.pick(
            "이 컴퓨터의 Gaebu에서 현황을 읽지 못했습니다. gaebu 0.13.0 이상이 필요합니다.",
            "No board from Gaebu on this computer. It needs gaebu 0.13.0 or later.",
        )));
    };
    let origin = format!("board:{}", queued.origin);
    let sent = send_body(discord, store, (place, &origin), None, |marker| {
        render(&board, l, now / 1000, marker)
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

/// What the card has to show.
#[derive(Default)]
enum News {
    /// Nothing that it does not show yet.
    #[default]
    None,
    Changed(Board),
    /// Gaebu does not answer.
    Silent,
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
    /// The marker of the card that `token` and `news` are about.
    card: Option<u32>,
    waiter: Option<Waiter>,
    token: Option<String>,
    asked: Option<Instant>,
    reads: Backoff,
    misses: u8,
    news: News,
    edits: Backoff,
    ends: Backoff,
}

impl Drop for Boards {
    fn drop(&mut self) {
        self.rest();
    }
}

impl Boards {
    pub(in crate::runtime) fn new(clients: &Clients, nudge: Nudge) -> Self {
        Self {
            gaebu: clients.gaebu.clone(),
            wait: clients.board_wait,
            nudge,
            card: None,
            waiter: None,
            token: None,
            asked: None,
            reads: Backoff::default(),
            misses: 0,
            news: News::None,
            edits: Backoff::default(),
            ends: Backoff::default(),
        }
    }

    pub(in crate::runtime) fn round(
        &mut self,
        store: &mut Store,
        discord: &DiscordClient,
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
            Some(card) => self.follow(store, discord, card),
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

    fn follow(&mut self, store: &Store, discord: &DiscordClient, card: &PendingSend) -> Result<()> {
        self.hear();
        self.ask()?;
        if !self.edits.ready() {
            return Ok(());
        }
        let shown = self.show(store, discord, card);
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
        self.token = None;
        self.asked = None;
        self.news = News::None;
        self.misses = 0;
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
                self.token = Some(board.token.clone());
                self.news = News::Changed(board);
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
            self.token = None;
            self.news = News::Silent;
        }
    }

    fn ask(&mut self) -> Result<()> {
        let rested = self.asked.is_none_or(|asked| asked.elapsed() >= PAUSE);
        if self.waiter.is_some() || !rested || !self.reads.ready() {
            return Ok(());
        }
        self.asked = Some(Instant::now());
        let since = now_ms()? - FINISHED_MS;
        let (gaebu, token, wait) = (self.gaebu.clone(), self.token.clone(), self.wait);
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

    fn show(&mut self, store: &Store, discord: &DiscordClient, card: &PendingSend) -> Result<()> {
        if matches!(self.news, News::None) {
            return Ok(());
        }
        let l = Language::owner(store, discord.dm_owner())?;
        let marker = SendMarker::new(card.marker).ok_or("invalid board marker")?;
        let old: Value = serde_json::from_str(card.body.as_deref().unwrap_or_default())?;
        let now = now_ms()? / 1000;
        let changed = stamp(&old).unwrap_or(now);
        let body = match &self.news {
            News::Changed(board) => {
                let body = render(board, l, changed, marker);
                if has_news(&body, &old) {
                    render(board, l, now, marker)
                } else {
                    body
                }
            }
            _ => stopped(old.clone(), l, changed),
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
        self.news = News::None;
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

/// The title, the teams and the rows of a card, without the lines that only count.
fn work(body: &Value) -> Vec<&str> {
    let texts = body["components"].as_array().into_iter().flatten();
    texts
        .filter_map(|text| text["content"].as_str())
        .flat_map(str::lines)
        .filter(|line| line.starts_with('#') || line.starts_with("- "))
        .collect()
}

/// When the work last changed, as the card says it.
fn stamp(body: &Value) -> Option<i64> {
    let text = body["components"][0]["content"].as_str()?;
    text.split_once("<t:")?.1.split(':').next()?.parse().ok()
}

fn header(title: &str, l: Language, changed: i64, silent: bool) -> String {
    let state = if silent {
        l.pick(
            "⚠️ Gaebu를 읽지 못해 갱신이 멈췄습니다",
            "⚠️ Gaebu does not answer, so this stands still",
        )
    } else {
        l.pick("자동 갱신", "updates itself")
    };
    let changed = format!("<t:{changed}:R>");
    let changed = l.pick(
        format!("마지막 변경 {changed}"),
        format!("Last change {changed}"),
    );
    format!("{title}\n-# {changed} · {state}")
}

/// The card as it is, with a note that it no longer follows the work.
fn stopped(mut card: Value, l: Language, changed: i64) -> Value {
    let content = &mut card["components"][0]["content"];
    let title = content
        .as_str()
        .and_then(|text| text.lines().next())
        .unwrap_or_default();
    *content = json!(header(title, l, changed, true));
    card
}

fn render(board: &Board, l: Language, changed: i64, marker: SendMarker) -> Value {
    let busy: Vec<_> = board
        .teams
        .iter()
        .filter_map(|team| Some((team, team.schedule.as_ref()?)))
        .filter(|(_, work)| !work.items.is_empty() || !work.finished.is_empty())
        .collect();
    let unread = unread_rows(board, l);
    let title = title(board, unread.len(), l);

    let mut sections = vec![];
    let asked = board.user_queue.iter().map(|q| row(q, QUESTION, "", ""));
    sections.push(Section {
        heading: l.pick("답을 기다리는 질문", "Questions waiting for you"),
        team: None,
        rows: asked.collect(),
        finished: false,
    });
    sections.push(Section {
        heading: l.pick("읽지 못한 기록", "Records that could not be read"),
        team: None,
        rows: unread,
        finished: false,
    });
    let several = busy.len() > 1;
    for (index, (team, work)) in busy.iter().enumerate() {
        let name = several.then_some((index, team.name.as_str()));
        sections.extend(Group::ALL.map(|group| Section {
            heading: group.heading(l),
            team: name,
            rows: open_rows(team, &work.items, group, l),
            finished: false,
        }));
    }
    let mut finished: Vec<_> = busy.iter().flat_map(|(_, work)| &work.finished).collect();
    finished.sort_by_key(|done| std::cmp::Reverse(done.at));
    sections.push(Section {
        heading: l.pick("지난 24시간에 끝난 일", "Finished in the last 24 hours"),
        // Without a name it would read as the work of the team above it.
        team: several.then_some((busy.len(), l.pick("모든 팀", "All teams"))),
        rows: finished.into_iter().map(finished_row).collect(),
        finished: true,
    });
    sections.retain(|section| !section.rows.is_empty());

    let mut body = render_plain_text(&header(&title, l, changed, false), marker);
    let texts = body["components"]
        .as_array_mut()
        .expect("text has components");
    if sections.is_empty() {
        texts.push(text(l.pick("열린 일이 없습니다.", "No open work.")));
    }
    texts.extend(lay_out(&sections, l).iter().map(|part| text(part)));
    body
}

/// What a glance has to tell: whether something waits for the reader or is stuck. A zero stays,
/// because a missing count says nothing.
fn title(board: &Board, unread: usize, l: Language) -> String {
    let asked = board.user_queue.len();
    let teams = board.teams.iter().filter_map(|team| team.schedule.as_ref());
    let groups: Vec<_> = teams.flat_map(|work| &work.items).map(Group::of).collect();
    let [stuck, active, waiting] = Group::ALL.map(|g| groups.iter().filter(|of| **of == g).count());
    let mut title = l.pick(
        format!("## 질문 {asked} · 멈춤 {stuck} · 진행 {active} · 대기 {waiting}"),
        format!("## Questions {asked} · Stuck {stuck} · Active {active} · Next {waiting}"),
    );
    if unread > 0 {
        title.push_str(&l.pick(
            format!(" · 읽지 못함 {unread}"),
            format!(" · Unreadable {unread}"),
        ));
    }
    title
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

fn text(content: &str) -> Value {
    json!({"type":10,"content":content})
}

fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

struct Section<'a> {
    heading: &'static str,
    /// The place and name of its team, when the card shows several.
    team: Option<(usize, &'a str)>,
    rows: Vec<String>,
    /// Finished work takes only the room that everything else leaves.
    finished: bool,
}

impl Section<'_> {
    fn heading(&self, team: Option<(usize, &str)>, l: Language) -> String {
        let total = self.rows.len();
        let mut text = team.map_or_else(String::new, |(_, name)| {
            format!("### {}\n", escaped(&cut(name, 24)))
        });
        text.push_str(&l.pick(
            format!("**{} {total}개**", self.heading),
            format!("**{} · {total}**", self.heading),
        ));
        text
    }

    /// Adds as many rows as fit into what is left, and says how many it leaves out.
    fn fill(&self, text: &mut String, l: Language, left: &mut usize) {
        let most = if self.finished { FINISHED } else { usize::MAX };
        for (index, row) in self.rows.iter().enumerate() {
            let size = length(row) + 1;
            if index == most || size > *left {
                let more = self.rows.len() - index;
                text.push_str(&l.pick(format!("\n-# 외 {more}개"), format!("\n-# {more} more")));
                break;
            }
            *left -= size;
            text.push('\n');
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
        let body = render(board, Language::of(locale), 1_800_000_000, marker);
        let parts = body["components"].as_array().unwrap().iter();
        parts
            .map(|part| part["content"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn a_long_board_fits_and_counts_what_it_leaves_out() {
        for (teams, open, finished) in [(1, 1, 200), (1, 30, 90), (4, 7, 40), (9, 3, 9), (60, 1, 1)]
        {
            for locale in [None, Some("en-US")] {
                let texts = texts(&board(teams, open, finished), locale);
                assert!(texts.len() <= 40, "{}", texts.len());
                let size: usize = texts.iter().map(|t| t.encode_utf16().count()).sum();
                assert!(size <= 4_000, "{size}");
                let all = texts.join("\n");
                let left_out: usize = all
                    .lines()
                    .filter_map(|line| line.strip_prefix("-# ")?.split(' ').find_map(count))
                    .sum();
                let rows = all.lines().filter(|line| line.starts_with("- ")).count();
                assert_eq!(rows + left_out, teams * (3 * open + finished) + 1);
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
    fn the_title_says_when_records_could_not_be_read() {
        let schedule = json!({"error":{"code":"x"},"finished_error":{"code":"x"}});
        let board = json!({"teams":[{"name":"shop","schedule":schedule}]});
        let board: Board = serde_json::from_value(board).unwrap();
        let title = "## 질문 0 · 멈춤 0 · 진행 0 · 대기 0 · 읽지 못함 2\n";
        assert!(texts(&board, None)[0].starts_with(title));
    }

    #[test]
    fn an_outage_is_no_change_of_the_work() {
        let marker = SendMarker::new(1).unwrap();
        let l = Language::of(None);
        let body = render(&board(1, 1, 1), l, 1_800_000_000, marker);
        let standing = stopped(body.clone(), l, stamp(&body).unwrap());
        assert_ne!(standing, body);
        assert!(!has_news(&standing, &body) && !has_news(&body, &standing));
        assert_eq!(stamp(&standing), Some(1_800_000_000));
    }

    #[test]
    fn finished_work_that_grows_too_old_is_no_news() {
        let marker = SendMarker::new(1).unwrap();
        let card = |open, finished| {
            let board = board(1, open, finished);
            render(&board, Language::of(None), 1_800_000_000, marker)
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
            render(&board, Language::of(None), 1_800_000_000, marker)
        };
        assert!(has_news(&queue(["one", "two"]), &queue(["two", "one"])));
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
        assert!(all.ends_with(listed), "{all}");
    }
}
