//! The direct JSON prompt snippet (F-AGT-04, F-AGT-19, F-AGT-50): the workflow rules, the
//! protocol schemas the catalogs need, one schema block per catalog, and the examples, as
//! the reference SDK assembles them (`prompt/generator.py`,
//! `inference_formats/direct_json/prompt_generator.py` and `schema_prompt.py`,
//! `utils/schema_pruning.py`, `constants.py`).

use std::collections::{BTreeSet, VecDeque};

use meolli_a2ui::{
    A2uiError, Catalog, CatalogOptions, ErrorKind, MessageProcessor, ValidationConfig,
    agent_to_renderer_schema, common_types_schema,
};
use serde_json::{Map, Value};

use crate::catalog::document;
use crate::pyjson::{compact, indented};

use crate::blocks::{CLOSE_TAG, OPEN_TAG};

const SCHEMA_BLOCK_START: &str = "---BEGIN A2UI JSON SCHEMA---";
const SCHEMA_BLOCK_END: &str = "---END A2UI JSON SCHEMA---";
/// The heading the examples sit under.
pub(crate) const EXAMPLES_HEADING: &str = "### Examples:\n\n";
const DEFS_REF: &str = "#/$defs/";

/// The reference's `DEFAULT_WORKFLOW_RULES`, with its leading and trailing line breaks.
const WORKFLOW_RULES: &str = "
The generated response MUST follow these rules:
- The response can contain one or more A2UI JSON blocks.
- Each A2UI JSON block MUST be wrapped in literal `<a2ui-json>` and `</a2ui-json>` tags (always include both the opening and closing tags; do NOT wrap the tags in backticks or replace the opening tag with a markdown code fence such as ```json).
- Between or around these blocks, you can provide conversational text.
- The JSON part MUST be a JSON array of A2UI messages, each following the provided A2UI JSON SCHEMA.
- Top-Down Component Ordering: Within the `components` list of a message:
    - The 'root' component MUST be the FIRST element.
    - Parent components MUST appear before their child components.
    This specific ordering allows the streaming parser to yield and render the UI incrementally as it arrives.
";

/// The rule the reference adds from protocol v1.0 on, which makes component IDs identifiers.
const COMPONENT_ID_RULE: &str = "- Component IDs MUST be identifiers made of letters, digits and underscores, not starting with a digit (UAX #31): `price_label` or `priceLabel` are valid, `price-label` and `1st_item` are NOT.
";

/// The prompt snippet for `catalogs`.
///
/// `examples` (each one turn: a list of messages) are rendered in order, and the
/// agent-to-renderer schema is pruned to `allowed_messages` (envelope keys such as
/// `createSurface`; `None` keeps every message).
///
/// Every example is first applied to a fresh processor with the catalogs and strict
/// validation (F-AGT-49), so the snippet never teaches a broken example.
///
/// # Errors
///
/// A [`ErrorKind::Catalog`] error without catalogs, or the core's refusal of an example,
/// naming it.
pub fn prompt_snippet(
    catalogs: &[Catalog],
    examples: &[Value],
    allowed_messages: Option<&[String]>,
) -> Result<String, A2uiError> {
    let mut parts = vec![base_rules(catalogs, allowed_messages)?];
    parts.push(catalog_instructions(catalogs));
    let examples = examples_text(catalogs, examples)?;
    if !examples.is_empty() {
        parts.push(format!("{EXAMPLES_HEADING}{examples}"));
    }
    Ok(parts.join("\n\n"))
}

/// The workflow rules and the protocol schemas the catalogs need (`generate_base_rules`).
///
/// # Errors
///
/// A [`ErrorKind::Catalog`] error without catalogs.
pub(crate) fn base_rules(
    catalogs: &[Catalog],
    allowed_messages: Option<&[String]>,
) -> Result<String, A2uiError> {
    if catalogs.is_empty() {
        return Err(A2uiError::new(
            ErrorKind::Catalog,
            "The schema prompt needs at least one catalog.",
        ));
    }
    let documents: Vec<Value> = catalogs.iter().map(document).collect();
    Ok(format!(
        "{WORKFLOW_RULES}{COMPONENT_ID_RULE}\n\n{}",
        schema_block(&protocol_sections(&documents, allowed_messages))
    ))
}

/// One schema block per catalog (`generate_catalog_instructions`).
pub(crate) fn catalog_instructions(catalogs: &[Catalog]) -> String {
    catalogs
        .iter()
        .map(|c| schema_block(&[format!("### Catalog Schema:\n{}", compact(&document(c)))]))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The examples as `<a2ui-json>` blocks (`generate_examples`), each validated first.
///
/// # Errors
///
/// The core's refusal of an example, naming it.
pub(crate) fn examples_text(catalogs: &[Catalog], examples: &[Value]) -> Result<String, A2uiError> {
    let mut blocks = Vec::new();
    for (i, example) in examples.iter().enumerate() {
        validate_example(catalogs, example).map_err(|e| {
            A2uiError::new(
                e.kind(),
                format!("Example {} is not valid for the catalogs: {e}", i + 1),
            )
        })?;
        blocks.push(format!("{OPEN_TAG}\n{}\n{CLOSE_TAG}", indented(example)));
    }
    Ok(blocks.join("\n\n"))
}

fn validate_example(catalogs: &[Catalog], example: &Value) -> Result<(), A2uiError> {
    let copies = catalogs
        .iter()
        .map(|c| {
            Catalog::from_json(
                &c.to_json(),
                &CatalogOptions {
                    catalog_id: Some(c.id().to_owned()),
                    protocol_version: c.protocol_version().map(str::to_owned),
                },
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut processor = MessageProcessor::new(copies, Some(ValidationConfig::STRICT))?;
    processor.process(example).map(|_| ()).map_err(|r| r.error)
}

fn schema_block(sections: &[String]) -> String {
    let mut lines = vec![SCHEMA_BLOCK_START.to_owned()];
    lines.extend(sections.iter().cloned());
    lines.push(SCHEMA_BLOCK_END.to_owned());
    lines.join("\n\n")
}

/// The agent-to-renderer and common types sections (`_protocol_schema_sections`).
fn protocol_sections(documents: &[Value], allowed_messages: Option<&[String]>) -> Vec<String> {
    let messages = match allowed_messages {
        Some(allowed) => prune_messages(agent_to_renderer_schema(), allowed),
        None => agent_to_renderer_schema().clone(),
    };
    let mut referencing: Vec<&Value> = documents.iter().collect();
    referencing.push(&messages);
    let common = prune_common_types(common_types_schema(), &referencing);
    let mut sections = vec![format!(
        "### Agent to Renderer Schema:\n{}",
        compact(&messages)
    )];
    if common
        .get("$defs")
        .and_then(Value::as_object)
        .is_some_and(|d| !d.is_empty())
    {
        sections.push(format!("### Common Types Schema:\n{}", compact(&common)));
    }
    sections
}

fn collect_refs(node: &Value, out: &mut Vec<String>) {
    match node {
        Value::Object(fields) => {
            for (key, value) in fields {
                match (key.as_str(), value) {
                    ("$ref", Value::String(r)) => out.push(r.clone()),
                    _ => collect_refs(value, out),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|v| collect_refs(v, out)),
        _ => {}
    }
}

/// The definitions of `defs` reachable from `roots` through `#/$defs/` references, in
/// their original order.
fn reachable_defs(defs: &Map<String, Value>, roots: Vec<String>) -> Map<String, Value> {
    let mut found = BTreeSet::new();
    let mut queue: VecDeque<String> = roots.into();
    while let Some(name) = queue.pop_front() {
        if let Some(schema) = defs.get(&name)
            && found.insert(name)
        {
            let mut refs = Vec::new();
            collect_refs(schema, &mut refs);
            queue.extend(
                refs.iter()
                    .filter_map(|r| r.strip_prefix(DEFS_REF).map(str::to_owned)),
            );
        }
    }
    defs.iter()
        .filter(|(name, _)| found.contains(*name))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// The agent-to-renderer schema admitting only the messages whose envelope key is allowed
/// (`prune_messages_schema`).
fn prune_messages(schema: &Value, allowed: &[String]) -> Value {
    let mut pruned = schema.clone();
    let mut allowed_defs: BTreeSet<String> = allowed.iter().cloned().collect();
    if let Some(defs) = schema.get("$defs").and_then(Value::as_object) {
        for (name, definition) in defs {
            if definition
                .get("properties")
                .and_then(Value::as_object)
                .is_some_and(|p| p.keys().any(|k| allowed.contains(k)))
            {
                allowed_defs.insert(name.clone());
            }
        }
    }
    if let Some(Value::Array(one_of)) = pruned.get_mut("oneOf") {
        one_of.retain(|item| {
            item.get("$ref")
                .and_then(Value::as_str)
                .and_then(|r| r.strip_prefix(DEFS_REF))
                .is_some_and(|name| allowed_defs.contains(name))
        });
    }
    if let Some(defs) = schema.get("$defs").and_then(Value::as_object) {
        pruned["$defs"] = Value::Object(reachable_defs(defs, allowed_defs.into_iter().collect()));
    }
    pruned
}

/// The common types schema keeping the definitions the referencing schemas reach
/// (`prune_common_types_schema`).
fn prune_common_types(schema: &Value, referencing: &[&Value]) -> Value {
    let mut pruned = schema.clone();
    let Some(defs) = schema.get("$defs").and_then(Value::as_object) else {
        return pruned;
    };
    let mut refs = Vec::new();
    for document in referencing {
        collect_refs(document, &mut refs);
    }
    let roots = refs
        .iter()
        .filter(|r| r.contains("common_types.json#/$defs/") || r.starts_with(DEFS_REF))
        .map(|r| r.rsplit(DEFS_REF).next().unwrap_or(r).to_owned())
        .collect();
    pruned["$defs"] = Value::Object(reachable_defs(defs, roots));
    pruned
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::catalog::{Transformer, provide_document, transform};

    #[test]
    fn an_example_using_a_pruned_component_is_refused() {
        let document = json!({
            "catalogId": "t", "protocolVersion": "1.0",
            "components": {
                "Text": {"type": "object", "properties": {"component": {"const": "Text"}, "text": {"type": "string"}}, "required": ["component", "text"]},
                "Box": {"type": "object", "properties": {"component": {"const": "Box"}}, "required": ["component"]}
            }
        });
        let catalog = provide_document(&document, None, None, "the test catalog").unwrap();
        let pruned = transform(&catalog, &[Transformer::Components(vec!["Text".into()])]).unwrap();
        let example = json!([
            {"version": "1.0", "createSurface": {"surfaceId": "s", "catalogId": "t"}},
            {"version": "1.0", "updateComponents": {"surfaceId": "s", "components": [{"id": "root", "component": "Box"}]}}
        ]);
        prompt_snippet(
            std::slice::from_ref(&catalog),
            std::slice::from_ref(&example),
            None,
        )
        .unwrap();
        let error = prompt_snippet(&[pruned], &[example], None).unwrap_err();
        assert!(
            error.message().starts_with("Example 1 is not valid"),
            "{error}"
        );
    }
}
