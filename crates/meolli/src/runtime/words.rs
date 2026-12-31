//! Built-in Discord messages. Never put a sender's diagnostics into a public notice.
use meolli_discord::Snowflake;
use meolli_store::{Notice, Store};

use super::Result;

#[derive(Clone, Copy)]
pub(super) enum Language {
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

    pub(super) fn owner(store: &Store, owner: Option<Snowflake>) -> Result<Self> {
        let locale = match owner {
            Some(id) => store.session_locale(&id.to_string())?,
            None => None,
        };
        Ok(Self::of(locale.as_deref()))
    }
}

pub(super) enum CardIssue {
    Invalid,
    Unconfirmed,
    Stale,
    Ended,
}

impl CardIssue {
    pub(super) fn notice(self, lang: Language, origin: String, place: &str) -> Notice {
        let text = match self {
            Self::Invalid => lang.pick(
                "**카드를 표시하지 못했습니다.** 세션에 다시 보내 달라고 하세요.",
                "**Could not display a card.** Ask the session to send it again.",
            ),
            Self::Unconfirmed => lang.pick(
                "**카드가 도착했는지 확인할 수 없습니다.** 이 대화에 카드가 있는지 먼저 확인하세요.",
                "**Card delivery is uncertain.** Check this conversation before asking for another copy.",
            ),
            Self::Stale => lang.pick(
                "**카드를 갱신하지 못했습니다.** 이전 내용이 보입니다. 세션에 최신 상태를 물어보세요.",
                "**Could not update the card.** The previous version is still visible. Ask the session for the latest status.",
            ),
            Self::Ended => lang.pick(
                "**이 카드는 더 이상 쓸 수 없습니다.** 세션에 새 카드를 요청하세요.",
                "**This card is no longer available.** Ask the session for a new card.",
            ),
        };
        Notice {
            origin,
            place: place.into(),
            text: text.into(),
        }
    }
}
