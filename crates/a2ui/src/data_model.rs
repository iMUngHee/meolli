//! A surface's data model: one JSON document read and written through JSON Pointers.

use serde_json::{Map, Value};

use crate::pointer::Pointer;
use crate::{A2uiError, ErrorKind};

/// The largest array index a write may use. A write further out would pad the array with
/// nulls up to that index, so the bound keeps one payload from allocating without limit.
pub const MAX_LIST_INDEX: usize = 10_000;

/// A JSON document owned by one surface.
///
/// Reads of missing data give `None`. Writes create missing parents (an array before a
/// numeric segment, otherwise an object), refuse to pass through a primitive, and treat a
/// `null` value as removal: an object key is removed and an array slot becomes `null`. A
/// `null` write where nothing is stored changes nothing. Writing `null` at the root resets
/// it to an empty object. The model owns what it stores: values are moved in, so a caller
/// cannot reach committed state afterwards.
#[derive(Debug, Clone, PartialEq)]
pub struct DataModel {
    root: Value,
}

impl Default for DataModel {
    fn default() -> Self {
        Self::new(Value::Object(Map::new()))
    }
}

impl DataModel {
    /// A data model holding `initial`.
    #[must_use]
    pub fn new(initial: Value) -> Self {
        let root = if initial.is_null() {
            Value::Object(Map::new())
        } else {
            initial
        };
        Self { root }
    }

    /// The whole document.
    #[must_use]
    pub fn root(&self) -> &Value {
        &self.root
    }

    /// The value at the absolute pointer `path`, or `None` when nothing is stored there.
    ///
    /// A stored `null` reads as `None`, the same as a missing value. A segment that is not
    /// a valid index into an array, or that would pass through a primitive, also reads as
    /// `None`.
    ///
    /// # Errors
    ///
    /// A [`ErrorKind::Data`] error for a malformed pointer or a forbidden segment.
    pub fn get(&self, path: &str) -> Result<Option<&Value>, A2uiError> {
        let pointer = Pointer::parse(path)?;
        Ok(lookup(&self.root, pointer.segments()).filter(|v| !v.is_null()))
    }

    /// Writes `value` at the absolute pointer `path`; `null` removes what is there.
    ///
    /// # Errors
    ///
    /// A [`ErrorKind::Data`] error for a malformed pointer or forbidden segment, a write
    /// through a primitive, a non-numeric or leading-zero segment into an array, and an
    /// array index above [`MAX_LIST_INDEX`]. A failed write leaves the model unchanged.
    pub fn set(&mut self, path: &str, value: Value) -> Result<(), A2uiError> {
        let pointer = Pointer::parse(path)?;
        let segments = pointer.segments();
        let Some((last, parents)) = segments.split_last() else {
            self.root = if value.is_null() {
                Value::Object(Map::new())
            } else {
                value
            };
            return Ok(());
        };
        if value.is_null() && lookup(&self.root, segments).is_none_or(Value::is_null) {
            return Ok(());
        }
        // Check the whole path before mutating, so a refused write changes nothing.
        check_writable(&self.root, segments, path)?;
        let mut node = &mut self.root;
        for (i, segment) in parents.iter().enumerate() {
            node = child_for_write(node, segment, &segments[i + 1], path)?;
        }
        write_leaf(node, last, value, path)
    }

    /// Removes the value at `path`; the same as writing `null`.
    ///
    /// # Errors
    ///
    /// As [`DataModel::set`].
    pub fn delete(&mut self, path: &str) -> Result<(), A2uiError> {
        self.set(path, Value::Null)
    }
}

/// The array index a segment names, if it is a canonical decimal number.
fn list_index(segment: &str) -> Option<usize> {
    let canonical = segment == "0"
        || (!segment.is_empty()
            && !segment.starts_with('0')
            && segment.bytes().all(|b| b.is_ascii_digit()));
    if canonical {
        segment.parse().ok()
    } else {
        None
    }
}

fn lookup<'a>(root: &'a Value, segments: &[String]) -> Option<&'a Value> {
    segments.iter().try_fold(root, |node, segment| match node {
        Value::Object(map) => map.get(segment),
        Value::Array(items) => list_index(segment).and_then(|i| items.get(i)),
        _ => None,
    })
}

fn cannot_set(path: &str, reason: &str) -> A2uiError {
    A2uiError::new(
        ErrorKind::Data,
        format!("Cannot set path '{path}': {reason}"),
    )
}

fn index_for_write(segment: &str, path: &str) -> Result<usize, A2uiError> {
    let index = list_index(segment).ok_or_else(|| {
        A2uiError::new(
            ErrorKind::Data,
            format!("Cannot set path '{path}': non-numeric segment '{segment}' into a list"),
        )
    })?;
    if index > MAX_LIST_INDEX {
        return Err(cannot_set(
            path,
            &format!("list index {index} exceeds {MAX_LIST_INDEX}"),
        ));
    }
    Ok(index)
}

/// Walks the path as a write would, without changing anything, and reports the first
/// segment the write would refuse. A container the write would create is an array exactly
/// when its segment is a canonical index, so only its index bound can still fail.
fn check_writable(root: &Value, segments: &[String], path: &str) -> Result<(), A2uiError> {
    let mut node = Some(root);
    for segment in segments {
        node = match node {
            Some(Value::Object(map)) => map.get(segment),
            Some(Value::Array(items)) => items.get(index_for_write(segment, path)?),
            Some(Value::Null) | None => {
                if list_index(segment).is_some() {
                    index_for_write(segment, path)?;
                }
                None
            }
            Some(_) => return Err(cannot_set(path, "it passes through a primitive value")),
        };
    }
    Ok(())
}

fn empty_container(next_segment: &str) -> Value {
    if list_index(next_segment).is_some() {
        Value::Array(Vec::new())
    } else {
        Value::Object(Map::new())
    }
}

fn child_for_write<'a>(
    node: &'a mut Value,
    segment: &str,
    next_segment: &str,
    path: &str,
) -> Result<&'a mut Value, A2uiError> {
    let child = match node {
        Value::Object(map) => map.entry(segment.to_owned()).or_insert(Value::Null),
        Value::Array(items) => {
            let index = index_for_write(segment, path)?;
            if index >= items.len() {
                items.resize(index + 1, Value::Null);
            }
            &mut items[index]
        }
        _ => return Err(cannot_set(path, "it passes through a primitive value")),
    };
    match child {
        Value::Null => *child = empty_container(next_segment),
        Value::Object(_) | Value::Array(_) => {}
        _ => return Err(cannot_set(path, "it passes through a primitive value")),
    }
    Ok(child)
}

fn write_leaf(node: &mut Value, segment: &str, value: Value, path: &str) -> Result<(), A2uiError> {
    match node {
        Value::Object(map) => {
            if value.is_null() {
                map.remove(segment);
            } else {
                map.insert(segment.to_owned(), value);
            }
        }
        Value::Array(items) => {
            let index = index_for_write(segment, path)?;
            if value.is_null() {
                if let Some(slot) = items.get_mut(index) {
                    *slot = Value::Null;
                }
            } else {
                if index >= items.len() {
                    items.resize(index + 1, Value::Null);
                }
                items[index] = value;
            }
        }
        _ => return Err(cannot_set(path, "it passes through a primitive value")),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn model() -> DataModel {
        DataModel::new(json!({"user": {"name": "Alice"}, "items": ["a", "b", "c"]}))
    }

    #[test]
    fn missing_and_null_values_read_as_none() {
        let m = DataModel::new(json!({"a": null, "list": [null]}));
        assert_eq!(m.get("/a").unwrap(), None);
        assert_eq!(m.get("/b/c").unwrap(), None);
        assert_eq!(m.get("/list/0").unwrap(), None);
        assert_eq!(model().get("/items/01").unwrap(), None);
        assert_eq!(model().get("/user/name/first").unwrap(), None);
    }

    #[test]
    fn root_replacement_and_reset() {
        let mut m = model();
        m.set("/", json!(1)).unwrap();
        assert_eq!(m.root(), &json!(1));
        assert_eq!(m.set("/a", json!(2)).unwrap_err().kind(), ErrorKind::Data);
        m.set("/", Value::Null).unwrap();
        assert_eq!(m.root(), &json!({}));
        assert_eq!(DataModel::new(Value::Null).root(), &json!({}));
    }

    #[test]
    fn writes_create_parents_by_next_segment() {
        let mut m = DataModel::default();
        m.set("/a/b/0/c", json!(123)).unwrap();
        assert_eq!(m.root(), &json!({"a": {"b": [{"c": 123}]}}));
        m.set("/data/lists/1/value", json!(42)).unwrap();
        assert_eq!(
            m.get("/data/lists").unwrap(),
            Some(&json!([null, {"value": 42}]))
        );
    }

    #[test]
    fn null_placeholders_are_replaced_by_containers() {
        let mut m = DataModel::new(json!({"user": null, "counts": [null]}));
        m.set("/user/name", json!("Bob")).unwrap();
        m.set("/counts/0/total", json!(1)).unwrap();
        assert_eq!(
            m.root(),
            &json!({"user": {"name": "Bob"}, "counts": [{"total": 1}]})
        );
    }

    #[test]
    fn deletion_removes_keys_and_empties_list_slots() {
        let mut m = model();
        m.delete("/user/name").unwrap();
        m.delete("/items/1").unwrap();
        m.delete("/items/10").unwrap();
        assert_eq!(m.root(), &json!({"user": {}, "items": ["a", null, "c"]}));
    }

    #[test]
    fn null_write_to_an_absent_value_creates_nothing() {
        let mut m = DataModel::default();
        m.set("/a/b/c", Value::Null).unwrap();
        assert_eq!(m.root(), &json!({}));
    }

    #[test]
    fn refused_writes_change_nothing() {
        let mut m = model();
        let before = m.clone();
        let refused = [
            ("/user/name/first", "Cannot set path"),
            ("/items/0/foo", "Cannot set path"),
            ("/items/foo", "non-numeric segment"),
            ("/items/foo/bar", "non-numeric segment"),
            ("/items/01", "non-numeric segment"),
            ("/items/10001", "exceeds"),
            ("/new/10001/x", "exceeds"),
        ];
        for (path, message) in refused {
            let e = m.set(path, json!("x")).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::Data, "{path}");
            assert!(e.message().contains(message), "{path}: {}", e.message());
            assert_eq!(m, before, "{path} changed the model");
        }
    }

    #[test]
    fn list_index_bound_is_inclusive() {
        let mut m = model();
        m.set("/items/10000", json!("max")).unwrap();
        assert_eq!(m.get("/items/10000").unwrap(), Some(&json!("max")));
    }

    #[test]
    fn forbidden_segments_fail_reads_and_writes() {
        let mut m = model();
        assert!(
            m.get("/__proto__/x")
                .unwrap_err()
                .message()
                .contains("Forbidden path segment")
        );
        assert!(m.set("/constructor/prototype/x", json!(1)).is_err());
        assert_eq!(m, model());
    }

    #[test]
    fn escaped_segments_name_literal_keys() {
        let mut m = model();
        m.set("/user/a~0b~1c", json!("v")).unwrap();
        assert_eq!(
            m.get("/user").unwrap(),
            Some(&json!({"name": "Alice", "a~b/c": "v"}))
        );
    }
}
