//! Interactions with a rendered surface: a click on a button or a modal's trigger, a select
//! change, and a modal submit, decided from the caller's stored entry and answered with the
//! full interaction callback (`docs/discord/renderer.md`, "Message lifecycle" and "Stale
//! interactions").
//!
//! Nothing is committed here. A response carries the writes and the action record; the
//! caller stores them, answers Discord, then commits the writes with
//! `MessageProcessor::write_all` and sends the action (`docs/discord/connection.md`,
//! "Recording before answering").

use std::collections::BTreeMap;

use meolli_a2ui::{
    A2uiError, ErrorKind, MessageProcessor, Node, NodeAction, PROTOCOL_VERSION, Prop, Surface,
    Timestamp, Tree,
};
use serde_json::{Map, Value, json};

use crate::inbound::{Answer, ComponentData, ModalData, Resolved, Submitted};
use crate::render::{Control, RenderContext, Rendered, find, find_component, is_resolved};
use crate::rules::SELECTS;
use crate::shown::{local_write, set_value_call, shown};
use crate::{DiscordCheck, MAX_NODES, check_action, render_message, render_modal};

/// Discord's `EPHEMERAL` message flag.
const EPHEMERAL: u64 = 1 << 6;
/// Discord's `IS_COMPONENTS_V2` message flag.
const COMPONENTS_V2: u64 = 1 << 15;
/// How long a modal may stay open: its interaction token's lifetime
/// (interactions/receiving-and-responding.mdx:352).
const MODAL_LIFETIME_MS: u64 = 15 * 60 * 1000;
/// The most characters one notice message holds.
const NOTICE_TEXT: usize = 4000;

#[derive(Clone, Copy)]
enum Hint {
    Ended,
    Changed,
    NotApplied,
    NoWeb,
    TooLarge,
}

impl Hint {
    fn text(self, origin: &Origin<'_>) -> &'static str {
        let (ko, en) = match self {
            Self::Ended => (
                "이 카드는 더 이상 쓸 수 없습니다. 세션에 새 카드를 요청하세요.",
                "This screen has ended. Ask the session for a new card.",
            ),
            Self::Changed => (
                "입력 중에 양식이 바뀌었습니다. 아래 내용을 복사한 뒤 양식을 다시 열어 주세요.",
                "The screen changed while the form was open. Copy your answers below and reopen the form.",
            ),
            Self::NotApplied => (
                "입력한 내용을 반영하지 못했습니다. 최신 카드에서 다시 시도하세요.",
                "That input could not be applied. Try again on the latest card.",
            ),
            Self::NoWeb => (
                "이곳에서는 웹 화면을 열 수 없습니다. 세션에 내용을 글로 요청하세요.",
                "Web views are not set up here. Ask the session for a text version.",
            ),
            Self::TooLarge => (
                "입력한 내용이 너무 깁니다. 내용을 줄여 다시 보내세요.",
                "That input is too large. Shorten it and try again.",
            ),
        };
        if matches!(origin.locale, Some("ko" | "ko-KR")) {
            ko
        } else {
            en
        }
    }
}

/// What the caller stores for each message control's `custom_id`, from
/// [`Rendered::controls`](crate::Rendered) and the revision it was rendered at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlEntry {
    pub surface_id: String,
    pub revision: u64,
    pub path: String,
}

/// What the caller stores for an opened modal, under its `custom_id`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModalEntry {
    pub surface_id: String,
    /// The `Modal` node's path.
    pub path: String,
    /// The surface's revision when the modal opened.
    pub revision: u64,
    /// What the person saw and what a submit would do, if a later revision may still take
    /// the submit.
    #[serde(default)]
    pub form: Option<Form>,
    pub opener_id: String,
    /// The message whose trigger opened it.
    pub message_id: String,
    pub opened_ms: u64,
    /// Each input's `custom_id` and its label's text at opening, so a stale submit can name
    /// the values even after the form was replaced.
    pub labels: Vec<(String, String)>,
}

/// Everything a submit depends on. As long as it is the same, changes elsewhere on the
/// surface do not matter to the person who fills in the form.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Form {
    /// The `Modal` component, which may move within the message.
    pub component_id: String,
    body: Value,
    /// Each input's type, write target and value.
    inputs: Vec<(String, String, Value)>,
    /// The action as the agent wrote it, and as it would be sent, without its time. Two
    /// bindings can have the same value before a submit and different ones after it.
    action: Option<(Value, Value)>,
}

/// The parts of an interaction the Gateway envelope carries.
#[derive(Debug, Clone, Copy)]
pub struct Origin<'a> {
    /// Discord locale of the person pressing the control.
    pub locale: Option<&'a str>,
    pub interaction_id: &'a str,
    pub user_id: &'a str,
    pub message_id: &'a str,
    /// When the interaction happened, for the action's timestamp.
    pub at: &'a Timestamp,
    /// The same moment in milliseconds, for a modal's lifetime.
    pub now_ms: u64,
}

/// An action record: the action message and, when the surface sets `sendDataModel`, the
/// surface's data-model block sent with it.
#[derive(Debug, Clone, PartialEq)]
pub struct Outbound {
    pub action: Value,
    pub data_model: Option<Value>,
}

/// How to answer an interaction.
#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    /// The interaction callback: `{"type": 4 | 6 | 7 | 9, "data": ...}`.
    pub callback: Value,
    /// Ephemeral follow-up message bodies, sent after the callback.
    pub followups: Vec<Value>,
    /// The input counts, even one that writes nothing. This does not follow from the callback,
    /// because the caller may answer with another one and show the new version later.
    pub applied: bool,
    /// Commit these with `write_all` after the callback succeeds.
    pub writes: Vec<(String, Value)>,
    /// Store with the writes before answering; send after the commit.
    pub outbound: Option<Outbound>,
    /// An opened modal's entry, to store under its `custom_id`.
    pub opened: Option<ModalEntry>,
    /// The `WebView` component to open. The caller makes its link and answers with it instead.
    pub web_view: Option<String>,
    /// The controls of a type 7 body, to store under the revision it was rendered at.
    pub controls: Vec<Control>,
    /// Why the next version of the screen was refused, for the agent. The person got a notice.
    pub problem: Option<A2uiError>,
}

impl Response {
    fn reply(callback: Value) -> Self {
        Self {
            callback,
            followups: Vec::new(),
            applied: false,
            writes: Vec::new(),
            outbound: None,
            opened: None,
            web_view: None,
            controls: Vec::new(),
            problem: None,
        }
    }

    fn notice(text: &str) -> Self {
        Self::reply(json!({"type": 4, "data": notice_body(text)}))
    }

    /// A notice followed by the submitted values, split over the callback and follow-ups.
    fn notice_with(text: &str, values: &str) -> Self {
        let mut bodies = split(&format!("{text}\n{values}"))
            .into_iter()
            .map(|chunk| notice_body(&chunk));
        let first = bodies.next().unwrap_or_else(|| notice_body(text));
        Self {
            followups: bodies.collect(),
            ..Self::reply(json!({"type": 4, "data": first}))
        }
    }

    fn update(rendered: Rendered) -> Self {
        Self {
            controls: rendered.controls,
            ..Self::reply(json!({"type": 7, "data": rendered.body}))
        }
    }
}

/// Decides a click on a button or menu item, or a select change.
///
/// `found` is the stored entry of the token [`token`](crate::token) read and the surface's
/// current marker and revision, or `None` when the token is unknown or its surface is gone.
#[must_use]
pub fn click(
    p: &MessageProcessor<DiscordCheck>,
    found: Option<(&ControlEntry, RenderContext)>,
    data: &Value,
    origin: &Origin<'_>,
) -> Response {
    let Some((entry, current)) = found else {
        return Response::notice(Hint::Ended.text(origin));
    };
    let Some(tree) = current_tree(p, &entry.surface_id) else {
        return Response::notice(Hint::Ended.text(origin));
    };
    if entry.revision != current.revision {
        return render_message(&tree, &current).map_or_else(
            || Response::notice(Hint::Ended.text(origin)),
            Response::update,
        );
    }
    let Some(node) = tree.root.as_ref().and_then(|root| find(root, &entry.path)) else {
        return Response::notice(Hint::Ended.text(origin));
    };
    let Some(data) = ComponentData::parse(data) else {
        return Response::notice(Hint::NotApplied.text(origin));
    };
    let kind = node.type_name.as_deref().unwrap_or_default();
    if is_resolved(node, "Modal") {
        return open(p, &tree, node, entry, origin);
    }
    if kind == "WebView" {
        return Response {
            web_view: Some(node.component_id.clone()),
            ..Response::notice(Hint::NoWeb.text(origin))
        };
    }
    if matches!(kind, "Button" | "MenuActionItem") {
        let Some(view) = p.view(&entry.surface_id) else {
            return Response::notice(Hint::Ended.text(origin));
        };
        let write = local_write(node, view.surface().data_model()).or_else(|| pressed(node));
        if let Some(write) = write {
            return apply(p, node, &entry.surface_id, vec![write], current, origin)
                .unwrap_or_else(|error| error.notice(origin));
        }
        let outbound = match action_of(node) {
            None => None,
            Some(action) => match record(view.surface(), p.dispatch(action, None, origin.at)) {
                Ok(outbound) => Some(outbound),
                Err(text) => return Response::notice(text.text(origin)),
            },
        };
        return Response {
            outbound,
            ..Response::reply(json!({"type": 6}))
        };
    }
    if !SELECTS.contains(&kind) {
        return Response::notice(Hint::Ended.text(origin));
    }
    let write = write_target(node, "value");
    let value = select_value(kind, &data.values, &data.resolved);
    let (Some(write), Some(value)) = (write, value) else {
        return Response::notice(Hint::NotApplied.text(origin));
    };
    apply(
        p,
        node,
        &entry.surface_id,
        vec![(write, value)],
        current,
        origin,
    )
    .unwrap_or_else(|error| error.notice(origin))
}

/// Decides a modal submit.
///
/// `found` is the stored entry of the modal's `custom_id` and the surface's current marker
/// and revision, or `None` when the token is unknown or its surface is gone.
#[must_use]
pub fn submit(
    p: &MessageProcessor<DiscordCheck>,
    found: Option<(&ModalEntry, RenderContext)>,
    data: &Value,
    origin: &Origin<'_>,
) -> Response {
    let Some(submitted) = ModalData::parse(data) else {
        return Response::notice(Hint::NotApplied.text(origin));
    };
    let labels: BTreeMap<&str, &str> = found.map_or_else(BTreeMap::new, |(entry, _)| {
        entry
            .labels
            .iter()
            .map(|(id, label)| (id.as_str(), label.as_str()))
            .collect()
    });
    let values = values_text(&submitted, &labels);
    let Some((entry, current)) = found else {
        return Response::notice_with(Hint::Ended.text(origin), &values);
    };
    let Some(tree) = current_tree(p, &entry.surface_id) else {
        return Response::notice_with(Hint::Ended.text(origin), &values);
    };
    let expired = origin.now_ms.saturating_sub(entry.opened_ms) > MODAL_LIFETIME_MS;
    if origin.user_id != entry.opener_id || origin.message_id != entry.message_id || expired {
        return Response::notice_with(Hint::Changed.text(origin), &values);
    }
    let modal = tree.root.as_ref().and_then(|root| {
        if entry.revision == current.revision {
            return find(root, &entry.path);
        }
        let opened = entry.form.as_ref()?;
        let modal = find_component(root, "Modal", &opened.component_id)?;
        (form_of(p, &tree, modal, origin.at).as_ref() == Some(opened)).then_some(modal)
    });
    let Some(modal) = modal else {
        return Response::notice_with(Hint::Changed.text(origin), &values);
    };
    let Some(inputs) = render_modal(&tree, &modal.path, "submit").map(|m| m.inputs) else {
        return Response::notice_with(Hint::Changed.text(origin), &values);
    };
    let Some(writes) = writes_of(&tree, &inputs, &submitted) else {
        return Response::notice_with(Hint::NotApplied.text(origin), &values);
    };
    apply(p, modal, &entry.surface_id, writes, current, origin).unwrap_or_else(|refused| Response {
        problem: refused.problem,
        ..Response::notice_with(refused.hint.text(origin), &values)
    })
}

/// Why an input was not applied: what the person reads, and what the agent has to fix.
struct Refused {
    hint: Hint,
    problem: Option<A2uiError>,
}

impl Refused {
    fn notice(self, origin: &Origin<'_>) -> Response {
        Response {
            problem: self.problem,
            ..Response::notice(self.hint.text(origin))
        }
    }
}

impl From<Hint> for Refused {
    fn from(hint: Hint) -> Self {
        Self {
            hint,
            problem: None,
        }
    }
}

/// Previews `writes`, dispatches `node`'s action on the preview and renders the result at
/// the revision the commit creates. A refusal becomes a generic notice: the person sees no
/// detail of the agent's surface or data.
fn apply(
    p: &MessageProcessor<DiscordCheck>,
    node: &Node,
    surface_id: &str,
    writes: Vec<(String, Value)>,
    current: RenderContext,
    origin: &Origin<'_>,
) -> Result<Response, Refused> {
    let preview = p.preview(surface_id, &writes).map_err(|refusal| Refused {
        hint: Hint::NotApplied,
        problem: Some(A2uiError::new(
            ErrorKind::Validation,
            format!(
                "The input on component {} was refused: {}",
                node.component_id,
                refusal.first().message()
            ),
        )),
    })?;
    let outbound = match action_of(node) {
        None => None,
        Some(action) => Some(record(
            preview.view().surface(),
            preview.dispatch(action, None, origin.at),
        )?),
    };
    let tree = preview
        .view()
        .resolve(MAX_NODES)
        .map_err(|_refused| Refused::from(Hint::NotApplied))?;
    let next = RenderContext {
        marker: current.marker,
        revision: current.revision + 1,
    };
    let rendered = render_message(&tree, &next).ok_or(Refused::from(Hint::NotApplied))?;
    Ok(Response {
        applied: true,
        writes,
        outbound,
        ..Response::update(rendered)
    })
}

/// A click on a modal's trigger: the modal, and the entry to store for its submit.
fn open(
    p: &MessageProcessor<DiscordCheck>,
    tree: &Tree,
    modal: &Node,
    entry: &ControlEntry,
    origin: &Origin<'_>,
) -> Response {
    let custom_id = format!("m.{}", origin.interaction_id);
    let Some(rendered) = render_modal(tree, &modal.path, &custom_id) else {
        return Response::notice(Hint::Ended.text(origin));
    };
    let labels = labels_of(&rendered.body);
    Response {
        opened: Some(ModalEntry {
            surface_id: entry.surface_id.clone(),
            path: modal.path.clone(),
            revision: entry.revision,
            form: form_of(p, tree, modal, origin.at),
            opener_id: origin.user_id.to_owned(),
            message_id: origin.message_id.to_owned(),
            opened_ms: origin.now_ms,
            labels,
        }),
        ..Response::reply(json!({"type": 9, "data": rendered.body}))
    }
}

/// The form of a modal, or `None` when a part of it belongs to a list item: the list may
/// change its order, and the same path then leads to another item.
fn form_of(
    p: &MessageProcessor<DiscordCheck>,
    tree: &Tree,
    modal: &Node,
    at: &Timestamp,
) -> Option<Form> {
    let root = tree.root.as_ref()?;
    let rendered = render_modal(tree, &modal.path, "form")?;
    let inputs = rendered
        .inputs
        .iter()
        .map(|control| {
            let node = find(root, &control.path)?;
            let Some(Prop::Binding(binding)) = node.props.get("value") else {
                return None;
            };
            (node.data_path == root.data_path).then_some(())?;
            Some((
                node.type_name.clone()?,
                binding.write.clone()?,
                binding.value.clone(),
            ))
        })
        .collect::<Option<Vec<_>>>()?;
    let action = match action_of(modal) {
        None => None,
        Some(action) => {
            let mut sent = p.dispatch(action, None, at).ok()?;
            if let Some(time) = sent.pointer_mut("/action/timestamp") {
                time.take();
            }
            Some((action.action().clone(), sent))
        }
    };
    (modal.data_path == root.data_path).then(|| Form {
        component_id: modal.component_id.clone(),
        body: rendered.body,
        inputs,
        action,
    })
}

fn current_tree(p: &MessageProcessor<DiscordCheck>, surface_id: &str) -> Option<Tree> {
    let tree = p.view(surface_id)?.resolve(MAX_NODES).ok()?;
    Some(shown(&tree))
}

/// The action that tells the agent.
fn action_of(node: &Node) -> Option<&NodeAction> {
    if set_value_call(node).is_some() {
        return None;
    }
    match node.props.get("action") {
        Some(Prop::Action(action)) => Some(action),
        _ => None,
    }
}

/// Where a press on `node` writes its answer, and the answer: the name of its event.
fn pressed(node: &Node) -> Option<(String, Value)> {
    let path = write_target(node, "pressed")?;
    let name = action_of(node)?.action().pointer("/event/name")?;
    Some((path, name.clone()))
}

fn write_target(node: &Node, name: &str) -> Option<String> {
    match node.props.get(name) {
        Some(Prop::Binding(binding)) => binding.write.clone(),
        _ => None,
    }
}

/// The action record for a dispatched action, refused when dispatch failed or the action
/// with its data-model block is over the action budget.
fn record(surface: &Surface, action: Result<Value, A2uiError>) -> Result<Outbound, Hint> {
    let action = action.map_err(|_refused| Hint::NotApplied)?;
    let data_model = surface.send_data_model().then(|| {
        json!({"version": PROTOCOL_VERSION, "surfaces": {surface.id(): surface.data_model().root()}})
    });
    check_action(&action, data_model.as_ref()).map_err(|_refused| Hint::TooLarge)?;
    Ok(Outbound { action, data_model })
}

/// A select's chosen values as its bound value (`docs/discord/catalog.md`, "Input values
/// and actions"): ID strings, or for a mentionable select `{id, type}` typed by what
/// Discord resolved.
fn select_value(kind: &str, values: &[String], resolved: &Resolved) -> Option<Value> {
    if kind != "MentionableSelect" {
        return Some(json!(values));
    }
    values
        .iter()
        .map(|id| {
            let kind = if resolved.users.contains(id) {
                "user"
            } else if resolved.roles.contains(id) {
                "role"
            } else {
                return None;
            };
            Some(json!({"id": id, "type": kind}))
        })
        .collect::<Option<Vec<_>>>()
        .map(Value::from)
}

/// The writes of a submit: each answer at its input's write target, typed by the input.
fn writes_of(
    tree: &Tree,
    inputs: &[Control],
    submitted: &ModalData,
) -> Option<Vec<(String, Value)>> {
    let root = tree.root.as_ref()?;
    submitted
        .inputs
        .iter()
        .map(|Submitted { custom_id, answer }| {
            let control = inputs.iter().find(|c| &c.custom_id == custom_id)?;
            let node = find(root, &control.path)?;
            let kind = node.type_name.as_deref()?;
            let value = match (kind, answer) {
                ("TextInput", Answer::Text(text)) => json!(text),
                ("RadioGroup", Answer::Choice(choice)) => json!(choice),
                ("Checkbox", Answer::Checked(checked)) => json!(checked),
                ("CheckboxGroup", Answer::Values(values)) => json!(values),
                ("ColorPicker", Answer::Color(color)) => json!(color),
                ("FileUpload", Answer::Values(ids)) => ids
                    .iter()
                    .map(|id| submitted.resolved.attachments.get(id).map(attachment))
                    .collect::<Option<Vec<_>>>()?
                    .into(),
                (select, Answer::Values(values)) if SELECTS.contains(&select) => {
                    select_value(select, values, &submitted.resolved)?
                }
                _ => return None,
            };
            Some((write_target(node, "value")?, value))
        })
        .collect()
}

/// An uploaded file as the bound value records it; `contentType` is null when Discord
/// omits it.
fn attachment(file: &Map<String, Value>) -> Value {
    let field = |key: &str| file.get(key).cloned().unwrap_or(Value::Null);
    json!({
        "id": field("id"),
        "filename": field("filename"),
        "url": field("url"),
        "contentType": field("content_type"),
        "size": field("size"),
    })
}

/// Each input's `custom_id` and the text of the label around it, from a modal body.
fn labels_of(body: &Value) -> Vec<(String, String)> {
    body["components"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|label| {
            let id = label.pointer("/component/custom_id")?.as_str()?;
            let text = label.get("label")?.as_str()?;
            Some((id.to_owned(), text.to_owned()))
        })
        .collect()
}

/// The submitted values as `label: value` lines, shown literally.
fn values_text(submitted: &ModalData, labels: &BTreeMap<&str, &str>) -> String {
    submitted
        .inputs
        .iter()
        .map(|input| {
            let label = labels
                .get(input.custom_id.as_str())
                .map_or_else(|| format!("Field {}", input.custom_id), |l| (*l).to_owned());
            let value = match &input.answer {
                Answer::Text(text) => text.clone(),
                Answer::Values(values) => values
                    .iter()
                    .map(|v| {
                        submitted
                            .resolved
                            .attachments
                            .get(v)
                            .and_then(|a| a.get("filename"))
                            .and_then(Value::as_str)
                            .unwrap_or(v)
                            .to_owned()
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
                Answer::Choice(choice) => choice.clone().unwrap_or_else(|| "(none)".to_owned()),
                Answer::Color(color) => {
                    color.map_or_else(|| "(none)".to_owned(), |color| format!("#{color:06X}"))
                }
                Answer::Checked(checked) => if *checked { "yes" } else { "no" }.to_owned(),
            };
            format!("{}: {}", literal(&label), literal(&value))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `text` with every ASCII punctuation character escaped, which Discord's Markdown shows
/// as that character, so typed text neither formats nor becomes a link.
fn literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `text` in pieces of at most [`NOTICE_TEXT`] characters, split at line ends where it
/// can and never between a backslash and the character it escapes.
fn split(text: &str) -> Vec<String> {
    let mut chunks: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut length = 0;
    for line in text.split('\n') {
        let joined = length + 1 + line.chars().count();
        if length > 0 && joined <= NOTICE_TEXT {
            current.push('\n');
            current.push_str(line);
            length = joined;
            continue;
        }
        for piece in pieces(line) {
            if length > 0 {
                chunks.push(std::mem::take(&mut current));
            }
            length = piece.chars().count();
            current = piece;
        }
    }
    if length > 0 || chunks.is_empty() {
        chunks.push(current);
    }
    chunks
}

/// One line in pieces of at most [`NOTICE_TEXT`] characters, keeping escape pairs whole.
fn pieces(line: &str) -> Vec<String> {
    let mut pieces = vec![String::new()];
    let mut length = 0;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        let unit: String = if c == '\\' {
            chars
                .next()
                .map_or_else(|| c.to_string(), |next| format!("{c}{next}"))
        } else {
            c.to_string()
        };
        let size = unit.chars().count();
        if length + size > NOTICE_TEXT {
            pieces.push(String::new());
            length = 0;
        }
        pieces.last_mut().expect("never empty").push_str(&unit);
        length += size;
    }
    pieces
}

fn notice_body(text: &str) -> Value {
    json!({
        "flags": EPHEMERAL | COMPONENTS_V2,
        "allowed_mentions": {"parse": []},
        "components": [{"type": 10, "content": text}],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_text_escapes_markdown_and_links() {
        assert_eq!(literal("**x** http://a"), r"\*\*x\*\* http\:\/\/a");
        assert_eq!(literal(r"a\b"), r"a\\b");
        assert_eq!(literal("한글 ok"), "한글 ok");
    }

    #[test]
    fn splitting_keeps_lines_and_escape_pairs() {
        assert_eq!(split("a\nb"), ["a\nb"]);
        let long = format!("{}\n{}", "a".repeat(3000), "b".repeat(3000));
        assert_eq!(split(&long), ["a".repeat(3000), "b".repeat(3000)]);
        let escaped = format!("{}{}", "a".repeat(3999), r"\*\*");
        let chunks = split(&escaped);
        assert_eq!(chunks, ["a".repeat(3999), r"\*\*".to_owned()]);
        assert!(chunks.iter().all(|c| c.chars().count() <= NOTICE_TEXT));
        assert_eq!(split(""), [""]);
    }

    #[test]
    fn splitting_fills_messages_to_the_limit_exactly() {
        let fits = format!("{}\n{}", "a".repeat(1999), "b".repeat(2000));
        assert_eq!(
            split(&fits),
            std::slice::from_ref(&fits),
            "4000 characters with the line break"
        );
        let over = format!("{}\n{}", "a".repeat(2000), "b".repeat(2000));
        assert_eq!(split(&over), ["a".repeat(2000), "b".repeat(2000)]);
        assert_eq!(split(&"c".repeat(4000)), ["c".repeat(4000)]);
        assert_eq!(split(&"c".repeat(4001)), ["c".repeat(4000), "c".to_owned()]);
        assert_eq!(
            split(&format!("{}\n", "d".repeat(4000))),
            ["d".repeat(4000)],
            "no empty message"
        );
        assert_eq!(pieces(&"e".repeat(4000)), ["e".repeat(4000)]);
    }
}
