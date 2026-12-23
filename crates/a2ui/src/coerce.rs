//! What a value read from the data model becomes in a property of a dynamic type, by
//! `a2ui_protocol.md`, "Common types" and "`DynamicBoolean` and `CheckRule` Coercion".

use serde_json::{Number, Value};

/// The type a dynamic property's literals have, which its bound values take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Coercion {
    /// A `DynamicBoolean`.
    Boolean,
    /// A `DynamicString`.
    String,
    /// Any other dynamic type: the value stays as it is.
    None,
}

impl Coercion {
    /// `value` as this type holds it.
    pub(crate) fn apply(self, value: Value) -> Value {
        match self {
            Self::Boolean => Value::Bool(boolean(&value)),
            Self::String => string(value),
            Self::None => value,
        }
    }
}

fn boolean(value: &Value) -> bool {
    match value {
        Value::Bool(b) => *b,
        Value::String(s) => s.eq_ignore_ascii_case("true"),
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::Object(fields) => fields
            .get("valid")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        Value::Null | Value::Array(_) => false,
    }
}

/// `null` stays `null`, so a missing value is not shown as a word.
fn string(value: Value) -> Value {
    match value {
        Value::Null | Value::String(_) => value,
        Value::Number(n) => Value::String(number(&n)),
        Value::Bool(_) | Value::Object(_) | Value::Array(_) => Value::String(value.to_string()),
    }
}

/// A number as ECMAScript's `Number.prototype.toString` writes it. A 64-bit integer
/// keeps every digit, as in the Python reference SDK, so an ID is not rounded to a double.
fn number(n: &Number) -> String {
    if n.is_i64() || n.is_u64() {
        return n.to_string();
    }
    let value = n.as_f64().unwrap_or_default();
    if value == 0.0 {
        return "0".to_owned();
    }
    let written = shortest(value.abs());
    let (mantissa, exponent) = written.split_once('e').unwrap_or((&written, "0"));
    let digits = mantissa.replace('.', "");
    let exponent: i32 = exponent.parse().unwrap_or_default();
    let sign = if value < 0.0 { "-" } else { "" };
    let count = digits.len();
    match usize::try_from(exponent) {
        Ok(e) if e < 21 && count <= e + 1 => format!("{sign}{digits}{}", "0".repeat(e + 1 - count)),
        Ok(e) if e < 21 => format!("{sign}{}.{}", &digits[..=e], &digits[e + 1..]),
        Err(_) if exponent >= -6 => {
            let zeros = usize::try_from(-exponent - 1).unwrap_or_default();
            format!("{sign}0.{}{digits}", "0".repeat(zeros))
        }
        _ => format!("{sign}{mantissa}e{exponent:+}"),
    }
}

/// The fewest digits that read back as the same double, and of those the closest, with an even
/// last digit when two are equally close, as ECMAScript recommends.
fn shortest(value: f64) -> String {
    let shortest = format!("{value:e}");
    let mantissa = shortest.split('e').next().unwrap_or_default();
    let decimals = mantissa.len().saturating_sub(2);
    // Without a precision Rust rounds such a tie up, with one it rounds to even.
    let even = format!("{value:.decimals$e}");
    if even.parse() == Ok(value) {
        even
    } else {
        shortest
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn numbers_are_written_as_ecmascript_writes_them() {
        for (value, expected) in [
            (json!(100.0), "100"),
            (json!(-0.0), "0"),
            (json!(1e20), "100000000000000000000"),
            (json!(1e21), "1e+21"),
            (json!(-1.25e22), "-1.25e+22"),
            (json!(123_456.789), "123456.789"),
            (json!(-2.5), "-2.5"),
            (json!(1e-6), "0.000001"),
            (json!(2.5e-6), "0.0000025"),
            (json!(1e-7), "1e-7"),
            (json!(1.5e-9), "1.5e-9"),
            (json!(0.300_000_000_000_000_04), "0.30000000000000004"),
            // Two shortest forms are equally close: the one with the even last digit.
            (json!(1e15 + 0.25), "1000000000000000.2"),
            (json!(1e15 + 0.75), "1000000000000000.8"),
            (json!(5e-324), "5e-324"),
            (json!(9_007_199_254_740_993_u64), "9007199254740993"),
            (json!(-42), "-42"),
        ] {
            assert_eq!(Coercion::String.apply(value), json!(expected));
        }
    }

    #[test]
    fn a_string_takes_every_value_but_null() {
        for (value, expected) in [
            (json!("5"), json!("5")),
            (json!(true), json!("true")),
            (json!(false), json!("false")),
            (
                json!({"a": 1, "b": [true]}),
                json!("{\"a\":1,\"b\":[true]}"),
            ),
            (json!([1, "é"]), json!("[1,\"é\"]")),
            (json!(null), json!(null)),
        ] {
            assert_eq!(Coercion::String.apply(value), expected);
        }
        assert_eq!(Coercion::None.apply(json!(5)), json!(5));
    }
}
