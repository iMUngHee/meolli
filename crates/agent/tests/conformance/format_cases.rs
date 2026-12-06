//! A configured Direct JSON format gives the prompt and parser the same catalogs.

use meolli_a2ui::SurfaceMode;
use meolli_agent::{
    CLOSE_TAG, DirectJsonFormat, DirectJsonParser, OPEN_TAG, RawPart, ResponsePart, ResponseSyntax,
    unwrap,
};
use meolli_conformance::{Outcome, Repo, known_case_keys, known_keys};
use serde_json::{Value, json};

use crate::prompt_cases::{allowed_messages, examples, expect_snippet, format_catalogs};

pub fn create_format(case: &Value, repo: &Repo, name: &str) -> Outcome {
    known_case_keys(case, &["action", "args", "expect"], name)?;
    let args = &case["args"];
    known_keys(
        args,
        &[
            "format",
            "catalog",
            "catalogs",
            "examples",
            "allowed_messages",
            "probe_chunks",
        ],
        "arg",
        name,
    )?;
    if args["format"] != "direct_json" {
        return Err(format!("{name}: expected direct_json format"));
    }
    let expected = &case["expect"];
    known_keys(
        expected,
        &[
            "prompt_snippet_contains",
            "prompt_snippet_absent",
            "parsers_are_distinct",
            "parser_state_isolated",
        ],
        "format expectation",
        name,
    )?;
    let catalogs = format_catalogs(args, repo)?;
    let examples = examples(args, repo)?;
    let allowed = allowed_messages(args);
    let format = DirectJsonFormat::new(&catalogs, &examples, allowed.as_deref());
    let first = format.create_parser();
    let second = format.create_parser();
    if expected["parsers_are_distinct"] == true && std::ptr::eq(&raw const first, &raw const second)
    {
        return Err("the two parser instances are the same".to_owned());
    }
    if expected["parser_state_isolated"] == true {
        check_isolation(&first, &second, &args["probe_chunks"])?;
    } else if args.get("probe_chunks").is_some() {
        return Err("probe_chunks requires a parser_state_isolated expectation".to_owned());
    }
    expect_snippet(
        &format.prompt().map_err(|e| e.to_string())?,
        &json!({
            "expect_contains": expected["prompt_snippet_contains"],
            "expect_absent": expected["prompt_snippet_absent"],
        }),
    )
}

fn check_isolation(
    first: &DirectJsonParser<'_>,
    second: &DirectJsonParser<'_>,
    chunks: &Value,
) -> Outcome {
    let chunks: Vec<&str> = chunks
        .as_array()
        .ok_or("probe_chunks must be an array")?
        .iter()
        .map(|v| v.as_str().ok_or("probe chunk must be a string"))
        .collect::<Result<_, _>>()?;
    let prefix = chunks.first().ok_or("empty isolation probe")?;
    if !matches!(
        unwrap(prefix).as_slice(),
        [RawPart::Block {
            is_final: false,
            ..
        }]
    ) {
        return Err("the probe prefix should be recognized as an incomplete block".into());
    }
    if first
        .parse_response(prefix, ResponseSyntax::Tagged, SurfaceMode::Fresh)
        .is_ok()
    {
        return Err("the first parser accepted the incomplete probe".into());
    }
    let complete = chunks.concat();
    let wire = complete
        .strip_prefix(OPEN_TAG)
        .and_then(|body| body.strip_suffix(CLOSE_TAG))
        .ok_or("the complete isolation fixture must be a tagged JSON block")?;
    let expected: Vec<Value> = serde_json::from_str(wire).map_err(|e| e.to_string())?;
    for parser in [first, second] {
        let parts = parser
            .parse_response(&complete, ResponseSyntax::Tagged, SurfaceMode::Fresh)
            .map_err(|e| e.to_string())?;
        if !matches!(parts.as_slice(), [ResponsePart::Payload(payload)] if payload.messages() == expected && !expected.is_empty())
        {
            return Err(format!(
                "the parser did not return the probe payload: {parts:?}"
            ));
        }
    }
    Ok(())
}
