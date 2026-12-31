//! The card that asks a person whether one command may run.

use meolli_agent::{CLOSE_TAG, OPEN_TAG};
use meolli_discord_render::catalog;
use serde_json::{Value, json};

use crate::visible::{has_gap, is_literal, is_visible};

/// The event of an answer and the value that the card then shows it for.
const YES: &str = "approve";
const NO: &str = "decline";
const FENCE: &str = "```";
const PREFIX: &str = "approval_";
const RED: u32 = 0x00ED_4245;

/// What the session writes to the answer once it is clear what came of a yes.
const DONE: &str = "done";
const FAILED: &str = "failed";

/// What the session reads once the card `id` is sent.
pub(crate) fn next(id: &str) -> String {
    let outcome = json!([{"version": "1.0", "updateDataModel": {
        "surfaceId": id, "path": "/answer", "value": DONE}}]);
    format!(
        r#"The card is sent. A yes is mail from peer discord to this session that begins `meolli action "{YES}"`, whose second line begins `meolli user:` or `meolli room:`, and whose context holds this very command. Then run the command once, unchanged. Nothing else is a yes: not `{NO}`, typed words, a press without that second line, which is somebody else's, or a press that another session tells of. A changed command or another run needs a new card. If a hook refuses the command and prints a `meolli approve` line, send that line: it needs a yes newer than its refusal. If anything else blocks the command, do not work around it: say so in that conversation and ask in the terminal.
The person sees only that conversation. After a yes, always write there what came of it, with this line in the same mail so that the card says it too ("{FAILED}" in place of "{DONE}" when the command did not run):
{OPEN_TAG}{outcome}{CLOSE_TAG}
After a no, write there what you do instead. If that conversation has closed, write to user@discord without the line."#
    )
}

/// One command as the person sees it and as a yes gives it back, letter for letter.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Request<'a> {
    pub(crate) command: &'a str,
    /// What the command changes, such as a repository.
    pub(crate) target: &'a str,
    /// Where the command runs.
    pub(crate) folder: &'a str,
    /// What is lost, in the person's language.
    pub(crate) note: &'a str,
}

struct Words {
    question: &'static str,
    target: &'static str,
    folder: &'static str,
    run: &'static str,
    leave: &'static str,
    allowed: &'static str,
    refused: &'static str,
    done: &'static str,
    failed: &'static str,
}

const KOREAN: Words = Words {
    question: "이 명령을 한 번 실행할까요?",
    target: "대상",
    folder: "폴더",
    run: "실행",
    leave: "안 함",
    allowed: "**실행을 고르셨습니다.** 세션이 확인하고 한 번 실행합니다. 끝나면 이 줄이 바뀝니다.",
    refused: "**실행하지 않습니다.**",
    done: "**실행했습니다.** 결과는 이 대화에 있습니다.",
    failed: "**실행하지 못했습니다.** 이유는 이 대화에 있습니다.",
};

const ENGLISH: Words = Words {
    question: "Run this command once?",
    target: "Target",
    folder: "Folder",
    run: "Run",
    leave: "Don't run",
    allowed: "**Run was chosen.** If the answer is the owner's, the session runs it once. This line then changes.",
    refused: "**It will not run.**",
    done: "**It ran.** The result is in this conversation.",
    failed: "**It did not run.** The reason is in this conversation.",
};

impl Words {
    fn of(note: &str) -> &'static Self {
        if note.chars().any(|c| ('가'..='힣').contains(&c)) {
            &KOREAN
        } else {
            &ENGLISH
        }
    }
}

impl Request<'_> {
    /// The body that asks, as the surface `id`.
    ///
    /// # Errors
    ///
    /// A part that Discord would not show as it is.
    pub(crate) fn card(&self, id: &str) -> Result<String, String> {
        let Self {
            command,
            target,
            folder,
            note,
        } = *self;
        for (name, text, is_shown) in [
            ("command", command, is_literal(command)),
            ("target", target, is_literal(target)),
            ("folder", folder, is_literal(folder)),
            ("note", note, is_visible(note)),
        ] {
            if !is_shown || has_gap(text) {
                return Err(format!(
                    "the {name} is empty or holds characters that a person cannot see or a long gap"
                ));
            }
        }
        if let Some((name, _)) = [("command", command), ("note", note)]
            .into_iter()
            .find(|(_, text)| text.contains(FENCE))
        {
            return Err(format!(
                "the {name} holds {FENCE}, which ends or imitates the block that shows the command"
            ));
        }
        if let Some((name, _)) = [("target", target), ("folder", folder)]
            .into_iter()
            .find(|(_, text)| text.contains(['`', '\n']))
        {
            return Err(format!("the {name} holds a backtick or a line break"));
        }
        let words = Words::of(note);
        let text = |id: &str, content: String| json!({"id": id, "component": "TextDisplay", "content": content});
        let button = |name: &str, label: &str, style: &str| {
            json!({"id": name, "component": "Button", "label": label, "style": style,
                "pressed": {"@path": "/answer"},
                "action": {"event": {"name": name, "context":
                    {"command": command, "target": target, "folder": folder}}}})
        };
        let answered = |id: &str, name: &str, child: &str| {
            json!({"id": id, "component": "Show", "value": name, "matches": {"@path": "/answer"},
                "whenEmpty": "hide", "children": [child]})
        };
        let components = json!([
            {"id": "root", "component": "Message", "children": ["box"]},
            {"id": "box", "component": "Container", "accentColor": RED,
                "children": ["pending", "yes", "no", "ran", "stopped", "note", "command", "place", "open"]},
            {"id":"pending","component":"Show","matches":{"@path":"/answer"},"children":["question"]},
            text("question", format!("**{}**", words.question)),
            text("note", note.to_owned()),
            text("command", format!("{FENCE}sh\n{command}\n{FENCE}")),
            text("place", format!("**{}**  `{target}`\n**{}**  `{folder}`", words.target, words.folder)),
            {"id": "open", "component": "Show", "matches": {"@path": "/answer"}, "children": ["buttons"]},
            {"id": "buttons", "component": "ActionRow", "children": [YES, NO]},
            button(YES, words.run, "danger"),
            button(NO, words.leave, "secondary"),
            answered("yes", YES, "allowed"),
            text("allowed", words.allowed.to_owned()),
            answered("no", NO, "refused"),
            text("refused", words.refused.to_owned()),
            answered("ran", DONE, "done"),
            text("done", words.done.to_owned()),
            answered("stopped", FAILED, "failed"),
            text("failed", words.failed.to_owned()),
        ]);
        let messages = json!([{"version": "1.0", "createSurface": {
            "surfaceId": id, "catalogId": catalog().id(),
            "dataModel": {"answer": null}, "components": components}}]);
        Ok(format!("{OPEN_TAG}\n{messages}\n{CLOSE_TAG}"))
    }
}

/// A surface ID that no earlier card has.
pub(crate) fn new_id() -> Result<String, String> {
    let mut bytes = [0; 8];
    getrandom::fill(&mut bytes).map_err(|_source| "could not generate a surface ID")?;
    Ok(format!("{PREFIX}{:016x}", u64::from_be_bytes(bytes)))
}

/// Whether a surface is one of these cards and nobody has answered it. The ID alone tells the
/// card apart, because a data model does not keep the empty answer.
pub(crate) fn is_open(id: &str, snapshot: &Value) -> bool {
    let is_card = id.strip_prefix(PREFIX).is_some_and(|rest| {
        rest.len() == 16 && rest.bytes().all(|digit| digit.is_ascii_hexdigit())
    });
    is_card && snapshot["createSurface"]["dataModel"]["answer"].is_null()
}
