//! Replays complete agent bodies and exercises their rendered Discord controls offline.

use std::env;
use std::error::Error;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use meolli_a2ui::{MessageProcessor, Timestamp};
use meolli_agent::{ResponsePart, check_body};
use meolli_discord_render::{
    ControlEntry, DiscordCheck, MAX_NODES, Origin, RenderContext, Rendered, Response, SendMarker,
    click, processor, render_message, retire, submit,
};
use serde_json::{Value, json};

fn main() -> ExitCode {
    match evaluate(env::args_os().skip(1).map(PathBuf::from)) {
        Ok(report) => {
            println!("{report}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn evaluate(files: impl IntoIterator<Item = PathBuf>) -> Result<Value, Box<dyn Error>> {
    let mut state = processor();
    let mut steps = Vec::new();
    let mut last_body = None;
    let marker = SendMarker::new(1).expect("1 is a valid send marker");
    for (revision, file) in files.into_iter().enumerate() {
        let previous_id = state.surfaces().keys().next().cloned();
        let body =
            fs::read_to_string(&file).map_err(|error| format!("{}: {error}", file.display()))?;
        let parts = check_body(&body).map_err(|error| format!("{}: {error}", file.display()))?;
        let mut changed = false;
        let mut operations = Vec::new();
        for part in parts {
            if let ResponsePart::Payload(payload) = part {
                for message in payload.messages() {
                    let outcome = state
                        .process(message)
                        .map_err(|failure| format!("{}: {}", file.display(), failure.error))?;
                    changed |= !outcome.changed.is_empty();
                    operations.extend(
                        message
                            .as_object()
                            .into_iter()
                            .flat_map(|object| object.keys())
                            .filter(|key| *key != "version")
                            .cloned(),
                    );
                }
            }
        }
        let current_id = state.surfaces().keys().next();
        if state.surfaces().len() > 1
            || matches!((&previous_id, current_id), (Some(previous), Some(current)) if previous != current)
        {
            return Err(format!("{}: expected one continuing surface", file.display()).into());
        }
        let context = RenderContext {
            marker,
            revision: u64::try_from(revision)?,
        };
        let (status, id, body, interactions) = if let Some(id) = current_id {
            let view = state
                .view(id)
                .expect("the surface ID came from this processor");
            match render_message(&view.resolve(MAX_NODES)?, &context) {
                Some(rendered) => {
                    let interactions = exercise(&state, id, context, &rendered)?;
                    last_body = Some(rendered.body.clone());
                    ("surface", Some(id), Some(rendered.body), interactions)
                }
                None => ("unrendered", Some(id), None, Vec::new()),
            }
        } else if let Some(id) = &previous_id {
            let body = last_body.take().as_ref().map(retire);
            ("deleted", Some(id), body, Vec::new())
        } else {
            ("no_surface", None, None, Vec::new())
        };
        steps.push(json!({
            "status": status, "changed": changed, "surface_id": id,
            "body": body, "operations": operations, "interactions": interactions,
        }));
    }
    if steps.is_empty() {
        return Err("usage: compose_interactions BODY [BODY ...], oldest first".into());
    }
    Ok(json!({"steps": steps}))
}

fn exercise(
    state: &MessageProcessor<DiscordCheck>,
    surface_id: &str,
    context: RenderContext,
    rendered: &Rendered,
) -> Result<Vec<Value>, Box<dyn Error>> {
    let at = Timestamp::parse("2026-01-01T00:00:00Z")?;
    let mut records = Vec::new();
    for control in &rendered.controls {
        let component = find_component(&rendered.body, &control.custom_id)
            .ok_or("renderer listed a control missing from the message body")?;
        let mut resolved = json!({});
        let mut input = sample(component, &mut resolved)?;
        let component_type = input
            .as_object_mut()
            .and_then(|input| input.remove("type"))
            .ok_or("component interaction has no type")?;
        input["component_type"] = component_type.clone();
        input["resolved"] = resolved;
        let interaction_id = format!("100000000000000{:03}", records.len() + 1);
        let origin = Origin {
            interaction_id: &interaction_id,
            user_id: "100000000000000000",
            message_id: "100000000000000001",
            at: &at,
            now_ms: 0,
        };
        let entry = ControlEntry {
            surface_id: surface_id.to_owned(),
            revision: context.revision,
            path: control.path.clone(),
        };
        // Each interaction starts from the agent's rendered state, before any sample writes.
        let response = (component["disabled"] != true)
            .then(|| click(state, Some((&entry, context)), &input, &origin));
        records.push(record(
            "click",
            &control.path,
            &control.custom_id,
            &component_type,
            &input,
            response.as_ref(),
        ));
        if let Some(response) = response.as_ref()
            && let Some(opened) = response.opened.as_ref()
        {
            let modal = &response.callback["data"];
            let custom_id = modal["custom_id"]
                .as_str()
                .ok_or("opened modal has no custom_id")?;
            let mut resolved = json!({});
            let mut components = Vec::new();
            for label in modal["components"].as_array().into_iter().flatten() {
                if let Some(field) = label.get("component") {
                    components.push(json!({
                        "type": label["type"], "id": label["id"],
                        "component": sample(field, &mut resolved)?,
                    }));
                }
            }
            let input = json!({
                "custom_id": custom_id, "components": components, "resolved": resolved,
            });
            let response = submit(state, Some((opened, context)), &input, &origin);
            records.push(record(
                "submit",
                &opened.path,
                custom_id,
                &json!(9),
                &input,
                Some(&response),
            ));
        }
    }
    Ok(records)
}

fn find_component<'a>(node: &'a Value, custom_id: &str) -> Option<&'a Value> {
    if node["custom_id"] == custom_id {
        return Some(node);
    }
    node["components"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(node.get("accessory"))
        .find_map(|child| find_component(child, custom_id))
}

fn record(
    kind: &str,
    path: &str,
    custom_id: &str,
    component_type: &Value,
    input: &Value,
    response: Option<&Response>,
) -> Value {
    let outbound = response.and_then(|response| response.outbound.as_ref());
    let action = outbound.map(|outbound| &outbound.action);
    json!({
        "kind": kind, "path": path, "custom_id": custom_id,
        "component_type": component_type, "input": input,
        "callback_type": response.map(|response| &response.callback["type"]),
        "callback": response.filter(|response| response.callback["type"] != 7)
            .map(|response| &response.callback),
        "action": action, "context": action.and_then(|action| action.pointer("/action/context")),
        "data_model": outbound.and_then(|outbound| outbound.data_model.as_ref()),
        "writes": response.map_or(&[][..], |response| response.writes.as_slice()),
    })
}

// Synthesizes Discord interaction data from the emitted component fields.
fn sample(component: &Value, resolved: &mut Value) -> Result<Value, Box<dyn Error>> {
    let kind = component["type"]
        .as_u64()
        .ok_or("rendered control has no type")?;
    let mut input = json!({"type": kind, "custom_id": component["custom_id"]});
    let option_values = || {
        component["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|option| option["value"].as_str())
    };
    let min = component["min_values"].as_u64().unwrap_or(1);
    let default_max = if kind == 22 {
        u64::try_from(option_values().count())?
    } else {
        1
    };
    let max = component["max_values"].as_u64().unwrap_or(default_max);
    let count = usize::try_from(min.max(1).min(max))?;
    match kind {
        2 => {}
        3 | 22 => {
            let values: Vec<_> = option_values().take(count).collect();
            if values.len() < count {
                return Err("rendered control requires more choices than it offers".into());
            }
            input["values"] = json!(values);
        }
        4 => {
            let min = usize::try_from(component["min_length"].as_u64().unwrap_or(0))?;
            let max = usize::try_from(component["max_length"].as_u64().unwrap_or(4000))?;
            let sample = "Sample response";
            let length = sample.len().max(min).min(max);
            let text: String = sample
                .chars()
                .chain(std::iter::repeat('x'))
                .take(length)
                .collect();
            input["value"] = json!(text);
        }
        5..=8 | 19 => {
            let values: Vec<_> = (0..count)
                .map(|index| {
                    let id = format!("100000000000{kind:02}{index:04}");
                    let (bucket, entity) = match kind {
                        6 => ("roles", json!({"id": id, "name": "Sample role"})),
                        8 => (
                            "channels",
                            json!({"id": id, "name": "sample-channel",
                            "type": component["channel_types"][0].as_u64().unwrap_or(0)}),
                        ),
                        19 => {
                            let (extension, mime) = match component["file_types"][0].as_str() {
                                Some("audio") => (".mp3", "audio/mpeg"),
                                Some("video") => (".mp4", "video/mp4"),
                                Some(extension) if extension.starts_with('.') => {
                                    (extension, "application/octet-stream")
                                }
                                _ => (".png", "image/png"),
                            };
                            (
                                "attachments",
                                json!({"id": id, "filename": format!("sample{extension}"),
                                "url": format!("https://example.com/{id}/sample"),
                                "content_type": mime, "size": 10}),
                            )
                        }
                        _ => ("users", json!({"id": id, "username": "sample-user"})),
                    };
                    resolved[bucket][id.as_str()] = entity;
                    id
                })
                .collect();
            input["values"] = json!(values);
        }
        21 => input["value"] = json!(option_values().next().ok_or("radio group has no choice")?),
        23 => input["value"] = json!(component["default"] != true),
        _ => return Err(format!("unsupported rendered control type {kind}").into()),
    }
    Ok(input)
}
