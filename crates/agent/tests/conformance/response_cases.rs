//! Raw parts and Direct JSON block detection in the selected response cases.

use meolli_a2ui::SurfaceMode;
use meolli_agent::{
    DirectJsonParser, RawPart, ResponsePart, ResponseSyntax, decompile, has_format_content, unwrap,
    wrap,
};
use meolli_conformance::{Outcome, Repo, known_case_keys, known_keys};
use serde_json::{Value, json};

use crate::prompt_cases::{expect_snippet, format_catalogs};
use crate::support::expect_error;

fn check_case(case: &Value, keys: &[&str], args: &[&str], name: &str) -> Outcome {
    let mut keys = keys.to_vec();
    keys.extend(["action", "args"]);
    known_case_keys(case, &keys, name)?;
    let mut allowed = args.to_vec();
    allowed.push("format");
    known_keys(&case["args"], &allowed, "arg", name)?;
    if case["args"]["format"] != "direct_json" {
        return Err(format!("{name}: expected direct_json format"));
    }
    Ok(())
}

fn raw_parts<'a>(value: &'a Value, name: &str) -> Result<Vec<RawPart<'a>>, String> {
    value
        .as_array()
        .ok_or("expected a list of raw parts")?
        .iter()
        .map(|part| {
            if let Some(text) = part["text"].as_str() {
                known_keys(part, &["text"], "text part", name)?;
                return Ok(RawPart::Text(text));
            }
            known_keys(part, &["a2ui_raw", "is_final"], "block part", name)?;
            let content = part["a2ui_raw"]
                .as_str()
                .ok_or("a2ui_raw must be a string")?;
            let is_final = part.get("is_final").map_or(Ok(true), |v| {
                v.as_bool().ok_or("is_final must be a boolean")
            })?;
            Ok(RawPart::Block { content, is_final })
        })
        .collect()
}

fn input(case: &Value) -> Result<&str, String> {
    case["input"]
        .as_str()
        .ok_or_else(|| "input must be a string".to_owned())
}

pub fn unwrap_case(case: &Value, _: &Repo, name: &str) -> Outcome {
    check_case(case, &["input", "expect"], &[], name)?;
    let input = input(case)?;
    let expected = raw_parts(&case["expect"], name)?;
    let actual = unwrap(input);
    if actual != expected {
        return Err(format!("expected {expected:?}, found {actual:?}"));
    }
    for complete in [false, true] {
        let has_block = expected
            .iter()
            .any(|p| matches!(p, RawPart::Block { is_final, .. } if !complete || *is_final));
        if has_format_content(input, complete) != has_block {
            return Err(format!(
                "detection for complete={complete}: expected {has_block}"
            ));
        }
    }
    Ok(())
}

pub fn has_format_content_case(case: &Value, _: &Repo, name: &str) -> Outcome {
    check_case(case, &["input", "expect"], &["complete"], name)?;
    let expected = case["expect"].as_bool().ok_or("expect must be a boolean")?;
    let complete = case["args"].get("complete").map_or(Ok(false), |v| {
        v.as_bool().ok_or("complete must be a boolean")
    })?;
    if has_format_content(input(case)?, complete) != expected {
        return Err(format!("expected detection to be {expected}"));
    }
    Ok(())
}

pub fn wrap_case(case: &Value, _: &Repo, name: &str) -> Outcome {
    check_case(
        case,
        &[
            "parts",
            "expect_output",
            "expect_contains",
            "expect_round_trip",
        ],
        &[],
        name,
    )?;
    let parts = raw_parts(&case["parts"], name)?;
    let output = wrap(&parts);
    if let Some(expected) = case.get("expect_output")
        && expected.as_str() != Some(output.as_str())
    {
        return Err(format!("expected {expected}, found {output:?}"));
    }
    expect_snippet(&output, case)?;
    if case["expect_round_trip"] == true && unwrap(&output) != parts {
        return Err(format!(
            "raw parts changed on round trip through {output:?}"
        ));
    }
    Ok(())
}

pub fn compile_case(case: &Value, repo: &Repo, name: &str) -> Outcome {
    check_case(
        case,
        &["input", "expect", "expect_error"],
        &["catalog", "catalogs"],
        name,
    )?;
    let catalogs = format_catalogs(&case["args"], repo)?;
    let compiled = DirectJsonParser::new(&catalogs).compile(input(case)?);
    if let Some(spec) = case.get("expect_error") {
        return expect_error(compiled.map(|_| ()), spec, name);
    }
    let compiled = compiled.map_err(|e| e.to_string())?;
    let expected = case["expect"].as_array().ok_or("expect must be a list")?;
    if compiled.messages() != expected {
        return Err(format!(
            "expected {expected:?}, found {:?}",
            compiled.messages()
        ));
    }
    Ok(())
}

pub fn parse_response_case(case: &Value, repo: &Repo, name: &str) -> Outcome {
    check_case(
        case,
        &["input", "expect", "expect_error"],
        &["catalog", "catalogs", "wrapped"],
        name,
    )?;
    let args = &case["args"];
    let catalogs = format_catalogs(args, repo)?;
    let wrapped = args
        .get("wrapped")
        .map_or(Ok(true), |v| v.as_bool().ok_or("wrapped must be a boolean"))?;
    let syntax = if wrapped {
        ResponseSyntax::Tagged
    } else {
        ResponseSyntax::Bare
    };
    let parsed =
        DirectJsonParser::new(&catalogs).parse_response(input(case)?, syntax, SurfaceMode::Fresh);
    if let Some(spec) = case.get("expect_error") {
        return expect_error(parsed.map(|_| ()), spec, name);
    }
    let actual: Vec<_> = parsed
        .map_err(|e| e.to_string())?
        .iter()
        .map(|part| match part {
            ResponsePart::Text(text) => json!({"text": text}),
            ResponsePart::Payload(payload) => json!({"a2ui": payload.messages()}),
        })
        .collect();
    let expected = case["expect"].as_array().ok_or("expect must be a list")?;
    if actual != *expected {
        return Err(format!("expected {expected:?}, found {actual:?}"));
    }
    Ok(())
}

pub fn decompile_case(case: &Value, repo: &Repo, name: &str) -> Outcome {
    check_case(
        case,
        &[
            "messages",
            "expect_contains",
            "expect_absent",
            "expect_round_trip",
        ],
        &["catalog", "catalogs"],
        name,
    )?;
    let messages = case["messages"]
        .as_array()
        .ok_or("messages must be a list")?;
    let output = decompile(messages).map_err(|e| e.to_string())?;
    expect_snippet(&output, case)?;
    if case["expect_round_trip"] == true {
        let catalogs = format_catalogs(&case["args"], repo)?;
        let compiled = DirectJsonParser::new(&catalogs)
            .compile(&output)
            .map_err(|e| e.to_string())?;
        if compiled.messages() != messages {
            return Err(format!("messages changed on round trip via {output:?}"));
        }
    }
    Ok(())
}
