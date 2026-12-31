//! What meolli itself says about a web view in Discord, in the language of the one who opened it.

#[derive(Debug)]
pub(super) struct Words {
    pub(super) open: &'static str,
    pub(super) once: &'static str,
    pub(super) no_app: &'static str,
    pub(super) stopped: &'static str,
    pub(super) written: &'static str,
    pub(super) chosen: &'static str,
    pub(super) send: &'static str,
    pub(super) discard: &'static str,
    pub(super) sent: &'static str,
    pub(super) dropped: &'static str,
    pub(super) too_late: &'static str,
    pub(super) not_yours: &'static str,
    tally: fn(u32, &str) -> String,
}

static KOREAN: Words = Words {
    open: "브라우저에서 열기",
    once: "이 링크는 2분 안에 한 번만 쓸 수 있습니다.",
    no_app: "앱 파일이 없거나 1 MiB보다 큽니다. 세션에 다시 만들어 달라고 하세요.",
    stopped: "지금은 화면을 열 수 없습니다. meolli를 다시 시작해 주세요.",
    written: "웹에서 쓴 글을 세션에 보낼까요?",
    chosen: "웹에서 고른 작업을 세션에 요청할까요?",
    send: "세션에 보내기",
    discard: "버리기",
    sent: "세션에 보냈습니다.",
    dropped: "버렸습니다.",
    too_late: "이 글은 더 보낼 수 없습니다. 화면을 다시 열어 주세요.",
    not_yours: "화면을 연 사람만 누를 수 있습니다.",
    tally: |count, name| format!("웹에서 보낸 입력 {count}개, 마지막: `{name}`"),
};

static ENGLISH: Words = Words {
    open: "Open in the browser",
    once: "The link works once, within 2 minutes.",
    no_app: "The app's file is gone or larger than 1 MiB. Ask the session to make it again.",
    stopped: "The view cannot be opened now. Restart meolli.",
    written: "Send this text from the web view to the session?",
    chosen: "Ask the session to start this task from the web view?",
    send: "Send to the session",
    discard: "Discard",
    sent: "Sent to the session.",
    dropped: "Discarded.",
    too_late: "This can no longer be sent. Open the view again.",
    not_yours: "Only the person who opened the view can press this.",
    tally: |count, name| format!("Inputs from the web: {count}, last: `{name}`"),
};

impl Words {
    pub(super) fn of(locale: Option<&str>) -> &'static Self {
        if locale == Some("ko") {
            &KOREAN
        } else {
            &ENGLISH
        }
    }

    pub(super) fn tally(&self, count: u32, name: &str) -> String {
        (self.tally)(count, name)
    }
}
