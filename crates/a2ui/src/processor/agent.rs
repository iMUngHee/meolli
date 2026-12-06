//! A complete agent payload is checked against a temporary processor before delivery.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use super::{
    MessageProcessor, Outcome, Surface, check_binding_paths, check_catalog_version,
    check_update_input, validation,
};
use crate::catalog::Caller;
use crate::schema::pointer_token;
use crate::validation::{ROOT_ID, ValidationConfig, check_topology};
use crate::{A2uiError, Catalog, ErrorKind, Message, check_call_shape, function_calls};

/// What the agent knows about surfaces from outside the current payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceMode {
    /// Start with no existing surfaces.
    Fresh,
    /// A surface untouched by this payload's create/delete operations may already exist.
    AssumeUnknown,
}

/// Checks agent messages without executing functions or changing a renderer's state.
///
/// References between components on surfaces created by the payload must resolve by the
/// end of the sequence.
///
/// # Errors
///
/// Returns the first envelope-state, catalog, component, topology or function-call error.
pub fn validate_agent_payload(
    catalogs: &[Catalog],
    messages: &[Message],
    mode: SurfaceMode,
) -> Result<(), A2uiError> {
    if catalogs.is_empty() {
        return Err(A2uiError::new(
            ErrorKind::Catalog,
            "Agent validation needs at least one catalog",
        ));
    }
    for catalog in catalogs {
        check_catalog_version(catalog.id(), catalog.protocol_version())?;
    }
    let mut processor =
        MessageProcessor::new(catalogs.to_vec(), Some(ValidationConfig::PHASE_ONE))?;
    processor.check_agent_messages(catalogs, messages, mode)
}

impl MessageProcessor {
    fn check_agent_messages(
        &mut self,
        catalogs: &[Catalog],
        messages: &[Message],
        mode: SurfaceMode,
    ) -> Result<(), A2uiError> {
        let mut seen = BTreeSet::new();
        let mut assumed = BTreeSet::new();
        let mut known_models = BTreeSet::new();
        let mut outcome = Outcome::default();
        for (position, message) in messages.iter().enumerate() {
            let id = target(message);
            let may_assume = id.is_some_and(|id| {
                mode == SurfaceMode::AssumeUnknown
                    && !seen.contains(id)
                    && !will_create(id, &messages[position + 1..])
            });
            if let Some(id) = id {
                seen.insert(id);
            }
            match message {
                Message::CallRendererFunction {
                    surface_id,
                    function_call_id,
                    call,
                } => {
                    self.check_renderer_call(
                        surface_id.as_deref(),
                        call,
                        may_assume,
                        id.is_some_and(|id| assumed.contains(id)),
                    )
                    .map_err(|e| {
                        let error = e
                            .with_code("INVALID_FUNCTION_CALL")
                            .with_function_call(function_call_id);
                        if let Some(id) = &surface_id {
                            error.with_surface(id)
                        } else {
                            error
                        }
                    })?;
                    continue;
                }
                Message::UpdateComponents { surface_id, .. }
                | Message::UpdateDataModel { surface_id, .. }
                    if may_assume && !self.surfaces.contains_key(surface_id) =>
                {
                    let surface =
                        self.guess_surface(catalogs, surface_id, &messages[position..])?;
                    assumed.insert(surface_id.as_str());
                    self.surfaces.insert(surface_id.clone(), surface);
                }
                Message::DeleteSurface { surface_id } => {
                    assumed.remove(surface_id.as_str());
                    known_models.remove(surface_id.as_str());
                }
                _ => {}
            }
            if let Message::UpdateDataModel {
                surface_id,
                path,
                value,
            } = message
                && assumed.contains(surface_id.as_str())
                && !known_models.contains(surface_id.as_str())
            {
                let path = path.as_deref().unwrap_or("/");
                if path == "/" || path.is_empty() {
                    known_models.insert(surface_id.as_str());
                } else {
                    check_update_input(path, value).map_err(|e| e.with_surface(surface_id))?;
                    continue;
                }
            }
            self.apply(message.clone(), self.config, &mut outcome)
                .map_err(|failure| failure.first().clone())?;
        }
        for (id, surface) in &self.surfaces {
            if !assumed.contains(id.as_str()) && !surface.components.is_empty() {
                self.check_complete_surface(surface)
                    .map_err(|e| e.with_surface(id))?;
            }
        }
        Ok(())
    }

    /// A later update may distinguish two candidate catalogs that both accept the first
    /// update. Check one candidate against the entire span before applying it in order.
    fn guess_surface(
        &self,
        catalogs: &[Catalog],
        id: &str,
        messages: &[Message],
    ) -> Result<Surface, A2uiError> {
        let updates: Vec<_> = messages
            .iter()
            .filter(|message| target(message) == Some(id))
            .take_while(|message| {
                !matches!(
                    message,
                    Message::CreateSurface { .. } | Message::DeleteSurface { .. }
                )
            })
            .collect();
        let mut first_error = None;
        for catalog in catalogs {
            let surface = self.create_surface(
                id,
                Some(catalog.id().to_owned()),
                false,
                None,
                None,
                None,
                self.config,
            )?;
            let mut trial = surface.clone();
            let result = updates.iter().try_for_each(|message| match message {
                Message::UpdateComponents { components, .. } => {
                    self.update_components(&mut trial, components, self.config)
                }
                Message::UpdateDataModel { path, value, .. } => {
                    check_update_input(path.as_deref().unwrap_or("/"), value)
                }
                _ => Ok(()),
            });
            match result {
                Ok(()) => return Ok(surface),
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        Err(first_error
            .expect("at least one catalog was checked")
            .with_surface(id))
    }

    fn check_complete_surface(&self, surface: &Surface) -> Result<(), A2uiError> {
        let graph = self.component_graph(&surface.components, &[])?;
        check_topology(&graph, ValidationConfig::STRICT)?;
        let mut seen = BTreeSet::new();
        let mut static_children = vec![ROOT_ID];
        while let Some(id) = static_children.pop() {
            if !seen.insert(id) {
                continue;
            }
            let component = &surface.components[id];
            for (property, value) in &component.properties {
                if let Some((path, _)) = function_calls(value)
                    .into_iter()
                    .find(|(_, call)| call["@call"] == "@index")
                {
                    return Err(validation(format!(
                        "Component '{id}' calls '@index' outside a list template"
                    ))
                    .with_path(format!("/{}{path}", pointer_token(property))));
                }
            }
            static_children.extend(
                graph[id]
                    .children
                    .iter()
                    .filter(|child| !child.template)
                    .map(|child| child.id.as_str()),
            );
        }
        Ok(())
    }

    fn check_renderer_call(
        &self,
        surface_id: Option<&str>,
        call: &Value,
        may_assume: bool,
        assumed: bool,
    ) -> Result<(), A2uiError> {
        let call = call
            .as_object()
            .ok_or_else(|| validation("callFunction must be an object".to_owned()))?;
        let catalog = check_call_shape(call)?
            .ok_or_else(|| validation("callFunction needs a catalogId".to_owned()))?;
        let home = match surface_id {
            None => CallHome::Catalog(catalog),
            Some(_) if assumed => CallHome::Unknown,
            Some(id) => match self.surfaces.get(id) {
                Some(surface) => surface
                    .default_catalog
                    .as_deref()
                    .map_or(CallHome::NoDefault(id), CallHome::Catalog),
                None if may_assume => CallHome::Unknown,
                None => return Err(validation(format!("Surface '{id}' does not exist"))),
            },
        };
        self.check_catalog_call(catalog, call)
            .map_err(|e| e.within("/callFunction"))?;
        if let Some(args) = call.get("args") {
            self.check_arguments(args, home)
                .map_err(|e| e.within("/callFunction/args"))?;
        }
        Ok(())
    }

    fn check_catalog_call(
        &self,
        catalog: &str,
        call: &Map<String, Value>,
    ) -> Result<(), A2uiError> {
        self.catalog(catalog)
            .ok_or_else(|| validation(format!("Catalog '{catalog}' is not active for this call")))?
            .check_call_for(call, false, Caller::Agent)
    }

    fn check_arguments(&self, value: &Value, home: CallHome<'_>) -> Result<(), A2uiError> {
        if let Some(array) = value.as_array() {
            return array.iter().enumerate().try_for_each(|(i, item)| {
                self.check_arguments(item, home)
                    .map_err(|e| e.within(&format!("/{i}")))
            });
        }
        let Some(fields) = value.as_object() else {
            return Ok(());
        };
        if let Some(binding) = fields.get("@path") {
            if let Some(other) = fields.keys().find(|key| *key != "@path") {
                return Err(validation(format!("A binding cannot have field '{other}'")));
            }
            if !binding.is_string() {
                return Err(validation(
                    "A binding's '@path' must be a string".to_owned(),
                ));
            }
            return check_binding_paths(value, "");
        }
        if let Some(name) = fields.get("@call").and_then(Value::as_str) {
            self.check_nested_call(fields, name, home)?;
        }
        for (key, item) in fields {
            if key.starts_with('@') && key != "@call" && !key.starts_with("@@") {
                return Err(validation(format!("'{key}' is a reserved key")));
            }
            self.check_arguments(item, home)
                .map_err(|e| e.within(&format!("/{}", pointer_token(key))))?;
        }
        Ok(())
    }

    fn check_nested_call(
        &self,
        call: &Map<String, Value>,
        name: &str,
        home: CallHome<'_>,
    ) -> Result<(), A2uiError> {
        if let Some(other) = call
            .keys()
            .find(|k| !matches!(k.as_str(), "@call" | "catalogId" | "args"))
        {
            return Err(validation(format!(
                "Call to '{name}' has unrecognized field '{other}'"
            )));
        }
        if call.get("args").is_some_and(|args| !args.is_object()) {
            return Err(validation(format!(
                "Call to '{name}' needs 'args' to be an object"
            )));
        }
        let named = check_call_shape(call)?;
        if name.starts_with('@') {
            return Err(validation(format!(
                "'{name}' is unavailable in function arguments outside a list template"
            )));
        }
        if let Some(catalog) = named {
            return self.check_catalog_call(catalog, call);
        }
        match home {
            CallHome::Catalog(catalog) => self.check_catalog_call(catalog, call),
            CallHome::NoDefault(id) => Err(validation(format!(
                "Call to '{name}' needs a catalogId: surface '{id}' has no default catalog"
            ))),
            CallHome::Unknown => {
                let mut first = None;
                for catalog in self
                    .catalogs
                    .values()
                    .filter(|c| c.functions().contains_key(name))
                {
                    match catalog.check_call_for(call, false, Caller::Agent) {
                        Ok(()) => return Ok(()),
                        Err(error) => {
                            first.get_or_insert(error);
                        }
                    }
                }
                Err(first.unwrap_or_else(|| {
                    validation(format!("No active catalog declares function '{name}'"))
                }))
            }
        }
    }
}

#[derive(Clone, Copy)]
enum CallHome<'a> {
    Catalog(&'a str),
    NoDefault(&'a str),
    Unknown,
}

fn target(message: &Message) -> Option<&str> {
    match message {
        Message::CreateSurface { surface_id, .. }
        | Message::UpdateComponents { surface_id, .. }
        | Message::UpdateDataModel { surface_id, .. }
        | Message::DeleteSurface { surface_id } => Some(surface_id),
        Message::CallRendererFunction { surface_id, .. } => surface_id.as_deref(),
        Message::AgentFunctionResponse(_) => None,
    }
}

fn will_create(id: &str, messages: &[Message]) -> bool {
    messages
        .iter()
        .filter(|message| target(message) == Some(id))
        .find(|message| {
            matches!(
                message,
                Message::CreateSurface { .. } | Message::DeleteSurface { .. }
            )
        })
        .is_some_and(|message| matches!(message, Message::CreateSurface { .. }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{CatalogOptions, parse_payload};

    fn catalog(id: &str, extra: &str) -> Catalog {
        Catalog::from_json(
            &json!({
                "catalogId": id, "protocolVersion": "1.0",
                "components": {
                    "Column": {"type": "object", "properties": {"component": {"const": "Column"}, "children": {"$ref": "common_types.json#/$defs/ChildList"}}},
                    "Text": {"type": "object", "properties": {"component": {"const": "Text"}, "text": {"$ref": "common_types.json#/$defs/DynamicString"}}, "required": ["text"]},
                    extra: {"type": "object", "properties": {"component": {"const": extra}}}
                },
                "functions": {
                    "read": {"type": "object", "properties": {"@call": {"const": "read"}}, "allowedCallers": "agentOnly"},
                    "format": {"type": "object", "properties": {"@call": {"const": "format"}}}
                }
            }),
            &CatalogOptions::default(),
        ).unwrap()
    }

    fn check(catalogs: &[Catalog], payload: &Value, mode: SurfaceMode) -> Result<(), A2uiError> {
        validate_agent_payload(catalogs, &parse_payload(payload).unwrap(), mode)
    }

    #[test]
    fn topology_is_checked_after_all_messages() {
        let catalogs = [catalog("c", "Other")];
        let mut messages = vec![
            json!({"version": "1.0", "createSurface": {"surfaceId": "s", "catalogId": "c", "components": [{"id": "root", "component": "Column", "children": ["child"]}]}}),
            json!({"version": "1.0", "updateComponents": {"surfaceId": "s", "components": [{"id": "child", "component": "Text", "text": "hi"}]}}),
        ];
        check(&catalogs, &json!(messages), SurfaceMode::Fresh).unwrap();
        messages.pop();
        let missing = check(&catalogs, &json!(messages), SurfaceMode::Fresh).unwrap_err();
        assert!(missing.message().contains("Dangling reference"));
        assert_eq!(missing.surface_id(), Some("s"));
    }

    #[test]
    fn only_unknown_prior_surfaces_can_be_assumed() {
        let catalogs = [catalog("c", "Other")];
        let update = json!({"version": "1.0", "updateComponents": {"surfaceId": "s", "components": [{"id": "noRoot", "component": "Column", "children": ["unseen"]}]}});
        check(&catalogs, &update, SurfaceMode::AssumeUnknown).unwrap();
        assert!(check(&catalogs, &update, SurfaceMode::Fresh).is_err());
        let create =
            json!({"version": "1.0", "createSurface": {"surfaceId": "s", "catalogId": "c"}});
        let delete = json!({"version": "1.0", "deleteSurface": {"surfaceId": "s"}});
        for invalid in [json!([update, create]), json!([delete, update])] {
            let missing = check(&catalogs, &invalid, SurfaceMode::AssumeUnknown).unwrap_err();
            assert_eq!(missing.kind(), ErrorKind::Integrity);
            assert_eq!(missing.surface_id(), Some("s"));
        }
        check(
            &catalogs,
            &json!([update, delete, create]),
            SurfaceMode::AssumeUnknown,
        )
        .unwrap();
        let recreated = json!({"version": "1.0", "createSurface": {
            "surfaceId": "s", "catalogId": "c", "components": [
                {"id": "root", "component": "Column", "children": ["missing"]}
            ]
        }});
        let error = check(
            &catalogs,
            &json!([update, delete, recreated]),
            SurfaceMode::AssumeUnknown,
        )
        .unwrap_err();
        assert!(error.message().contains("Dangling reference"));
    }

    #[test]
    fn one_possible_catalog_must_accept_all_updates_to_an_assumed_surface() {
        let catalogs = [catalog("a", "First"), catalog("b", "Second")];
        let update = |component| {
            json!({"version": "1.0", "updateComponents": {
                "surfaceId": "s", "components": [component]
            }})
        };
        let first = update(json!({"id": "x", "component": "First"}));
        let second = update(json!({"id": "y", "component": "Second"}));
        let common = update(json!({"id": "x", "component": "Text", "text": "hi"}));
        check(
            &catalogs,
            &json!([common, second]),
            SurfaceMode::AssumeUnknown,
        )
        .unwrap();

        let invalid_write = json!({"version": "1.0", "updateDataModel": {
            "surfaceId": "s", "path": "relative", "value": 1
        }});
        let unknown = update(json!({"id": "x", "component": "Unknown"}));
        let error = check(
            &catalogs,
            &json!([invalid_write, unknown]),
            SurfaceMode::AssumeUnknown,
        )
        .unwrap_err();
        assert!(error.message().contains("Invalid path syntax"));
        assert!(
            check(
                &catalogs,
                &json!([first, second]),
                SurfaceMode::AssumeUnknown
            )
            .is_err()
        );
        let qualified = update(json!({"id": "y", "component": "Second", "@catalogId": "b"}));
        check(
            &catalogs,
            &json!([first, qualified]),
            SurfaceMode::AssumeUnknown,
        )
        .unwrap();
    }

    #[test]
    fn index_is_available_only_through_a_list_template() {
        let catalogs = [catalog("c", "Other")];
        let create = |children| {
            json!({"version": "1.0", "createSurface": {
                "surfaceId": "s", "catalogId": "c", "components": [
                    {"id": "root", "component": "Column", "children": children},
                    {"id": "child", "component": "Text", "text": {"@call": "@index"}}
                ]
            }})
        };
        let error = check(&catalogs, &create(json!(["child"])), SurfaceMode::Fresh).unwrap_err();
        assert!(error.message().contains("outside a list template"));
        check(
            &catalogs,
            &create(json!({"componentId": "child", "path": "/rows"})),
            SurfaceMode::Fresh,
        )
        .unwrap();
    }

    #[test]
    fn an_agent_has_different_call_permissions_from_a_renderer() {
        let catalogs = [catalog("c", "Other")];
        let call = |name| {
            json!({"version": "1.0", "callRendererFunction": {
                "functionCallId": "call", "callFunction": {"@call": name, "catalogId": "c"}
            }})
        };
        check(&catalogs, &call("read"), SurfaceMode::Fresh).unwrap();
        let denied = check(&catalogs, &call("format"), SurfaceMode::Fresh).unwrap_err();
        assert_eq!(denied.code(), "INVALID_FUNCTION_CALL");
        assert_eq!(denied.function_call_id(), Some("call"));
        assert!(denied.message().contains("rendererOnly"));

        let renderer_call = |name| json!({"@call": name});
        catalogs[0]
            .check_call(renderer_call("format").as_object().unwrap(), false)
            .unwrap();
        assert!(
            catalogs[0]
                .check_call(renderer_call("read").as_object().unwrap(), false)
                .is_err()
        );
    }

    #[test]
    fn a_nested_call_uses_the_surface_default_only_when_it_is_known() {
        let b = catalog("b", "Second");
        let mut document = catalog("a", "First").to_json();
        document["functions"]
            .as_object_mut()
            .unwrap()
            .remove("read");
        let a = Catalog::from_json(&document, &CatalogOptions::default()).unwrap();
        let catalogs = [a, b];

        let call = json!({"version": "1.0", "callRendererFunction": {
            "surfaceId": "s", "functionCallId": "call",
            "callFunction": {"@call": "read", "catalogId": "b", "args": {"value": {"@call": "read"}}}
        }});
        let missing = check(&catalogs, &call, SurfaceMode::Fresh).unwrap_err();
        assert!(missing.message().contains("does not exist"));
        check(&catalogs, &call, SurfaceMode::AssumeUnknown).unwrap();
        let unrelated =
            json!({"version": "1.0", "createSurface": {"surfaceId": "other", "catalogId": "a"}});
        check(
            &catalogs,
            &json!([call, unrelated]),
            SurfaceMode::AssumeUnknown,
        )
        .unwrap();
        let create =
            json!({"version": "1.0", "createSurface": {"surfaceId": "s", "catalogId": "a"}});
        let future = check(
            &catalogs,
            &json!([call, create]),
            SurfaceMode::AssumeUnknown,
        )
        .unwrap_err();
        assert!(future.message().contains("does not exist"));
        let wrong_default =
            check(&catalogs, &json!([create, call]), SurfaceMode::Fresh).unwrap_err();
        assert!(
            wrong_default
                .message()
                .contains("Unrecognized function 'read' in catalog 'a'")
        );
        let assumed = json!({"version": "1.0", "updateComponents": {"surfaceId": "s",
            "components": [{"id": "first", "component": "First"}]
        }});
        check(
            &catalogs,
            &json!([assumed, call]),
            SurfaceMode::AssumeUnknown,
        )
        .unwrap();
    }

    #[test]
    fn a_binding_in_call_arguments_can_name_a_path_without_extra_fields() {
        let catalogs = [catalog("c", "Other")];
        let call = |binding| {
            json!({"version": "1.0", "callRendererFunction": {
                "functionCallId": "call", "callFunction": {
                    "@call": "read", "catalogId": "c", "args": {"values": [binding]}
                }
            }})
        };
        check(
            &catalogs,
            &call(json!({"@path": "/mood"})),
            SurfaceMode::Fresh,
        )
        .unwrap();
        check(
            &catalogs,
            &call(json!({"@@literal": "value"})),
            SurfaceMode::Fresh,
        )
        .unwrap();
        let reserved = check(
            &catalogs,
            &call(json!({"@bogus": true})),
            SurfaceMode::Fresh,
        )
        .unwrap_err();
        assert!(reserved.message().contains("@bogus"));
        let extra = check(
            &catalogs,
            &call(json!({"@path": "/mood", "extra": true})),
            SurfaceMode::Fresh,
        )
        .unwrap_err();
        assert!(extra.message().contains("extra"));
    }
    #[test]
    fn a_prior_write_does_not_guess_whether_numeric_keys_are_array_indices() {
        let catalogs = [catalog("c", "Other")];
        let write = |path, value| {
            json!({"version": "1.0", "updateDataModel": {
                "surfaceId": "s", "path": path, "value": value
            }})
        };
        let index = write("/items/0", json!(1));
        let key = write("/items/meta", json!(2));
        check(&catalogs, &json!([index, key]), SurfaceMode::AssumeUnknown).unwrap();
        let replace = write("/", json!({"items": []}));
        assert!(
            check(
                &catalogs,
                &json!([index, replace, key]),
                SurfaceMode::AssumeUnknown,
            )
            .is_err()
        );
    }
}
