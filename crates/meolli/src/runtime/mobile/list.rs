//! One Discord message per list. Navigation and refresh always edit that message.
use meolli_discord_render::{SendMarker, render_plain_text};
use meolli_relay::{Client, Session};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    cards::tag,
    details::{Details, EntryView, State},
};

const PAGE: usize = 5;
const IDLE_NAMES: usize = 20;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
pub(super) struct View {
    page: usize,
    all: bool,
}

#[derive(Clone, Copy)]
pub(in crate::runtime) enum Language {
    Korean,
    English,
}

impl Language {
    pub(super) fn of(locale: Option<&str>) -> Self {
        match locale {
            None | Some("ko" | "ko-KR") => Self::Korean,
            _ => Self::English,
        }
    }

    pub(super) fn pick<T>(self, ko: T, en: T) -> T {
        match self {
            Self::Korean => ko,
            Self::English => en,
        }
    }

    fn state(self, state: State) -> &'static str {
        match state {
            State::Working => self.pick("작업 중", "working"),
            State::Waiting => self.pick("응답 대기", "waiting"),
            State::Available => self.pick("상태 미확인", "available"),
            State::Idle => self.pick("쉬는 중", "idle"),
        }
    }
}

pub(super) struct Panel<'a> {
    entries: Vec<EntryView<'a>>,
    pub lang: Language,
    pub at: i64,
}

impl<'a> Panel<'a> {
    pub fn new(sessions: &'a [Session], details: &Details, lang: Language, at: i64) -> Self {
        let mut entries: Vec<_> = sessions.iter().map(|s| details.entry(s)).collect();
        entries.sort_by_key(|e| e.state);
        Self { entries, lang, at }
    }

    pub fn render(&self, marker: SendMarker, mut view: View) -> Value {
        let l = self.lang;
        let total = self.entries.len();
        let working = self
            .entries
            .iter()
            .take_while(|e| e.state == State::Working)
            .count();
        let awake = self
            .entries
            .iter()
            .take_while(|e| e.state != State::Idle)
            .count();
        let idle = total - awake;
        let visible = if view.all { total } else { awake };
        let pages = visible.div_ceil(PAGE).max(1);
        view.page = view.page.min(pages - 1);
        let n = view.page + 1;
        let stamp = format!("<t:{}:T>", self.at / 1000);
        let title = l.pick(
            format!("세션 {total}개 · 작업 중 {working}개"),
            format!("Sessions · {working} working of {total}"),
        );
        let mut meta = l.pick(format!("{stamp} 기준"), format!("Updated {stamp}"));
        if pages > 1 {
            meta.push_str(&l.pick(format!(" · {n}/{pages}쪽"), format!(" · Page {n}/{pages}")));
        }
        let mut body = render_plain_text(&format!("## {title}\n-# {meta}"), marker);
        let rows = body["components"]
            .as_array_mut()
            .expect("text has components");
        let page = &self.entries[view.page * PAGE..(n * PAGE).min(visible)];
        for entry in page {
            rows.push(self.line(entry, marker));
        }
        if total == 0 {
            rows.push(text(
                l.pick("연결된 세션이 없습니다.", "No live sessions here."),
            ));
        } else if idle > 0 && !view.all {
            let names = self.entries[awake..]
                .iter()
                .take(IDLE_NAMES)
                .map(|e| format!("`@{}`", e.session.name))
                .collect::<Vec<_>>()
                .join(" ");
            let more = if idle > IDLE_NAMES {
                format!(" +{}", idle - IDLE_NAMES)
            } else {
                String::new()
            };
            let label = l.pick(format!("쉬는 중 {idle}개"), format!("{idle} idle"));
            rows.push(text(&format!("**{label}**  {names}{more}")));
        }
        if page.iter().any(|e| stoppable(e)) {
            rows.push(text(l.pick(
                "-# 이 목록에서 60초 동안 중지할 수 있습니다.",
                "-# Stop controls expire after 60 seconds.",
            )));
        }
        rows.push(view.buttons(marker, l, pages, idle, awake));
        body
    }

    fn line(&self, entry: &EntryView<'_>, marker: SendMarker) -> Value {
        let session = entry.session;
        let l = self.lang;
        let tool = match session.client {
            Client::Codex => " · Codex",
            Client::Claude => " · Claude",
            Client::Unknown => "",
        };
        let mut line = format!("`@{}`{tool} · {}", session.name, l.state(entry.state));
        if let Some(start) = entry.start
            && entry.state == State::Working
        {
            let mins = (self.at / 1000 - start).max(0) / 60;
            let elapsed = if mins == 0 {
                l.pick("방금 시작".into(), "just started".into())
            } else {
                l.pick(format!("{mins}분째"), format!("{mins} min"))
            };
            line.push_str(" · ");
            line.push_str(&elapsed);
        }
        let folder = entry.folder.as_ref().map(|f| format!("**{f}**"));
        let description = [folder.as_deref(), entry.task.as_deref()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        if !description.is_empty() {
            line.push('\n');
            line.push_str(&description);
        }
        if !stoppable(entry) {
            return text(&line);
        }
        let (verb, label) = if session.client == Client::Claude {
            ("r", l.pick("중지 요청", "Ask to stop"))
        } else {
            ("s", l.pick("중지", "Stop"))
        };
        let id = format!(
            "sessions:{verb}:{:x}:{:x}:{}:{}",
            marker.get(),
            self.at,
            tag(session),
            session.name
        );
        json!({"type":9,"components":[text(&line)],"accessory":{"type":2,"style":2,"label":label,"custom_id":id}})
    }
}

fn stoppable(entry: &EntryView<'_>) -> bool {
    entry.session.id.is_some()
        && match entry.session.client {
            Client::Claude => entry.state != State::Idle,
            Client::Codex => entry.state == State::Working,
            Client::Unknown => false,
        }
}

fn text(content: &str) -> Value {
    json!({"type":10,"content":content})
}

impl View {
    pub fn parse(id: &str) -> Option<Self> {
        let mut fields = id.split(':');
        let (
            Some("sessions"),
            Some("view"),
            Some(_marker),
            Some(_action),
            Some(page),
            Some(all),
            None,
        ) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        )
        else {
            return None;
        };
        Some(Self {
            page: page.parse().ok()?,
            all: all.parse().ok()?,
        })
    }

    fn buttons(
        self,
        marker: SendMarker,
        l: Language,
        pages: usize,
        idle: usize,
        awake: usize,
    ) -> Value {
        let button = |action: &str, label: &str, target: Self| {
            let id = format!(
                "sessions:view:{}:{action}:{}:{}",
                marker.get(),
                target.page,
                target.all
            );
            json!({"type":2,"style":if action=="refresh"{1}else{2},"label":label,"custom_id":id})
        };
        let mut buttons = vec![button("refresh", l.pick("새로 고침", "Refresh"), self)];
        if idle > 0 {
            let label = if self.all {
                l.pick("접기", "Hide idle")
            } else {
                l.pick("쉬는 세션 보기", "Show idle")
            };
            buttons.push(button(
                "idle",
                label,
                Self {
                    page: if self.all { 0 } else { awake / PAGE },
                    all: !self.all,
                },
            ));
        }
        if self.page > 0 {
            buttons.push(button(
                "back",
                l.pick("이전", "Previous"),
                Self {
                    page: self.page - 1,
                    ..self
                },
            ));
        }
        if self.page + 1 < pages {
            buttons.push(button(
                "next",
                l.pick("다음", "Next"),
                Self {
                    page: self.page + 1,
                    ..self
                },
            ));
        }
        json!({"type":1,"components":buttons})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meolli_relay::{Activity, Presence};

    #[test]
    fn idle_names_wrap_before_the_list_omits_any() {
        let sessions: Vec<_> = (0..21)
            .map(|i| Session {
                client: Client::Codex,
                activity: Activity::Idle,
                id: None,
                presence: Presence::Live,
                root: "/work/project".into(),
                name: format!("helper{i:02}"),
            })
            .collect();
        for count in [6, 20, 21] {
            let panel = Panel::new(
                &sessions[..count],
                &Details::default(),
                Language::of(Some("ko")),
                1_800_000_000_000,
            )
            .render(SendMarker::new(1).unwrap(), View::default());
            let summary = panel["components"][1]["content"].as_str().unwrap();
            assert_eq!(summary.matches("@helper").count(), count.min(20));
            assert_eq!(summary.ends_with(" +1"), count == 21);
            assert_eq!(
                panel["components"][2]["components"][1]["label"],
                "쉬는 세션 보기"
            );
        }
    }

    #[test]
    fn lists_have_one_header_and_fit_long_aliases_in_discord_buttons() {
        let marker = SendMarker::new(i32::MAX.cast_unsigned()).unwrap();
        let details = Details::default();
        let en = Language::of(Some("en-US"));
        let empty =
            Panel::new(&[], &details, en, 1_800_000_000_000).render(marker, View::default());
        assert_eq!(empty["components"][1]["content"], "No live sessions here.");
        let session = Session {
            client: Client::Codex,
            activity: Activity::Active,
            id: Some("thread".into()),
            presence: Presence::Live,
            root: "/work/studio".into(),
            name: "a".repeat(48),
        };
        for count in [1, 10, 20] {
            let sessions = vec![session.clone(); count];
            let panel = Panel::new(&sessions, &details, en, 1_800_000_000_000)
                .render(marker, View::default());
            let rows = panel["components"].as_array().unwrap();
            assert!(rows[0]["content"].as_str().unwrap().contains(&format!(
                "{count} working of {count}\n-# Updated <t:1800000000:T>"
            )));
            assert_eq!(
                rows.iter().filter(|r| r["type"] == 9).count(),
                count.min(PAGE)
            );
            assert_eq!(rows[1]["accessory"]["label"], "Stop");
            assert!(rows[1]["accessory"]["custom_id"].as_str().unwrap().len() <= 100);
            assert_eq!(rows.last().unwrap()["components"][0]["label"], "Refresh");
        }
    }
}
