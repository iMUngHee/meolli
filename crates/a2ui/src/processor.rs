//! The message processor: applies agent payloads to surfaces after validating them.

mod agent;

pub use agent::{SurfaceMode, validate_agent_payload};

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde_json::{Map, Value, json};

use crate::action::{ActionSource, Timestamp};
use crate::catalog::{check_call_shape, function_calls};
use crate::message::{MAX_DEPTH, Message, PROTOCOL_VERSION, json_depth, parse_payload};
use crate::resolve::{NodeAction, Tree};
use crate::validation::{GraphNode, check_composition, check_topology};
use crate::{A2uiError, Catalog, DataModel, ErrorKind, Pointer, ValidationConfig, is_identifier};

/// Envelope keys a v1.0 component carries at its root with an `@` prefix.
const ENVELOPE_KEYS: [&str; 4] = ["catalogId", "metadata", "accessibility", "checks"];

/// One component stored on a surface.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredComponent {
    instance: Value,
    type_name: String,
    catalog_id: String,
    envelope: Map<String, Value>,
    properties: Map<String, Value>,
    schema_instance: Value,
}

impl StoredComponent {
    /// The component as the agent sent it.
    #[must_use]
    pub fn instance(&self) -> &Value {
        &self.instance
    }

    /// The component type.
    #[must_use]
    pub fn type_name(&self) -> &str {
        &self.type_name
    }

    /// The catalog the component belongs to.
    #[must_use]
    pub fn catalog_id(&self) -> &str {
        &self.catalog_id
    }

    /// The component's `@metadata` envelope, if it carries one.
    #[must_use]
    pub fn metadata(&self) -> Option<&Value> {
        self.envelope.get("metadata")
    }

    /// The component's catalog properties: everything but `id`, `component` and the
    /// envelope keys, with values as sent (bindings unresolved).
    #[must_use]
    pub fn properties(&self) -> &Map<String, Value> {
        &self.properties
    }

    /// The component's `@accessibility` envelope, if it carries one.
    #[must_use]
    pub fn accessibility(&self) -> Option<&Value> {
        self.envelope.get("accessibility")
    }

    /// What the component's schema is checked against: the properties, with `id` and
    /// `component` where the schema takes them. Validation, graph edges and resolution all
    /// read the component through this value.
    #[must_use]
    pub fn schema_instance(&self) -> &Value {
        &self.schema_instance
    }
}

/// One surface: its catalogs, its components and its data model.
#[derive(Debug, Clone, PartialEq)]
pub struct Surface {
    id: String,
    default_catalog: Option<String>,
    send_data_model: bool,
    metadata: Option<Value>,
    components: BTreeMap<String, StoredComponent>,
    data_model: DataModel,
}

impl Surface {
    fn action_source<'a>(&'a self, action: &'a NodeAction) -> ActionSource<'a> {
        ActionSource {
            surface_id: action.surface_id(),
            component_id: action.component_id(),
            catalog_id: self
                .components
                .get(action.component_id())
                .map(|component| component.catalog_id.as_str())
                .filter(|id| self.default_catalog.as_deref() != Some(id)),
            data_path: action.data_path(),
        }
    }

    /// The surface ID.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The default catalog named by `createSurface`, if any.
    #[must_use]
    pub fn default_catalog(&self) -> Option<&str> {
        self.default_catalog.as_deref()
    }

    /// Whether renderer-to-agent messages carry this surface's data model.
    #[must_use]
    pub fn send_data_model(&self) -> bool {
        self.send_data_model
    }

    /// The surface metadata from `createSurface`.
    #[must_use]
    pub fn metadata(&self) -> Option<&Value> {
        self.metadata.as_ref()
    }

    /// The components, by ID.
    #[must_use]
    pub fn components(&self) -> &BTreeMap<String, StoredComponent> {
        &self.components
    }

    /// The data model.
    #[must_use]
    pub fn data_model(&self) -> &DataModel {
        &self.data_model
    }
}

/// What an accepted payload produced.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outcome {
    /// Renderer-to-agent messages to send, such as function-call refusals.
    pub outbound: Vec<Value>,
    /// The surfaces whose components, data model or existence changed.
    pub changed: BTreeSet<String>,
}

/// A refused payload: the error, and every renderer-to-agent message produced before and
/// for it. The messages end with one protocol `error` message per error of the refusal.
#[derive(Debug, Clone, PartialEq)]
pub struct Rejection {
    /// What was refused and why; the first error when a pre-commit check gave several.
    pub error: A2uiError,
    /// Messages to send, ending with the `error` messages.
    pub outbound: Vec<Value>,
    /// The surfaces messages before the refused one changed.
    pub changed: BTreeSet<String>,
}

/// The renderer-to-agent `error` message reporting `error`.
#[must_use]
pub fn error_message(error: &A2uiError) -> Value {
    let mut body = Map::new();
    body.insert("code".to_owned(), json!(error.code()));
    if let Some(id) = error.function_call_id() {
        body.insert("functionCallId".to_owned(), json!(id));
    } else {
        body.insert(
            "surfaceId".to_owned(),
            json!(error.surface_id().unwrap_or_default()),
        );
    }
    if matches!(
        error.code(),
        "VALIDATION_FAILED" | "UNALLOWED_PARENT" | "UNALLOWED_CHILD"
    ) {
        body.insert("path".to_owned(), json!(error.path().unwrap_or("/")));
    }
    body.insert("message".to_owned(), json!(error.message()));
    json!({"version": PROTOCOL_VERSION, "error": body})
}

/// A refusal of a candidate surface state: one or more errors, never none.
#[derive(Debug, Clone, PartialEq)]
pub struct Refusal {
    first: A2uiError,
    rest: Vec<A2uiError>,
}

impl From<A2uiError> for Refusal {
    fn from(error: A2uiError) -> Self {
        Self {
            first: error,
            rest: Vec::new(),
        }
    }
}

impl Refusal {
    /// The same refusal with `error` added.
    #[must_use]
    pub fn with(mut self, error: A2uiError) -> Self {
        self.rest.push(error);
        self
    }

    /// The first error.
    #[must_use]
    pub fn first(&self) -> &A2uiError {
        &self.first
    }

    /// Every error, in order.
    pub fn errors(&self) -> impl Iterator<Item = &A2uiError> {
        std::iter::once(&self.first).chain(&self.rest)
    }

    /// Every error, in order.
    #[must_use]
    pub fn into_errors(self) -> Vec<A2uiError> {
        std::iter::once(self.first).chain(self.rest).collect()
    }

    /// The same refusal with every error about `surface_id` and no function call, so the
    /// protocol `error` messages name the refused surface.
    fn for_surface(self, surface_id: &str) -> Self {
        Self {
            first: self.first.for_surface(surface_id),
            rest: self
                .rest
                .into_iter()
                .map(|e| e.for_surface(surface_id))
                .collect(),
        }
    }
}

/// A check a candidate surface state must pass before the processor commits it, such as
/// the Discord renderer's limits (`docs/discord/renderer.md`, "Hook required in the core").
///
/// It runs after the core's own validation, for every `createSurface`, `updateComponents`,
/// `updateDataModel` and [`MessageProcessor::write`] that changes a surface, and not for
/// `deleteSurface`. A refusal leaves the surface as it was.
pub trait PreCommit {
    /// Accepts or refuses `candidate`.
    ///
    /// # Errors
    ///
    /// A [`Refusal`] holding why the candidate may not be committed.
    fn check(&self, candidate: &SurfaceView<'_>) -> Result<(), Refusal>;
}

/// The pre-commit check that accepts every candidate.
#[derive(Debug, Clone, Copy, Default)]
pub struct AcceptAll;

impl PreCommit for AcceptAll {
    fn check(&self, _: &SurfaceView<'_>) -> Result<(), Refusal> {
        Ok(())
    }
}

impl<F> PreCommit for F
where
    F: Fn(&SurfaceView<'_>) -> Result<(), Refusal>,
{
    fn check(&self, candidate: &SurfaceView<'_>) -> Result<(), Refusal> {
        self(candidate)
    }
}

/// A surface together with the catalogs its components resolve in.
#[derive(Debug, Clone, Copy)]
pub struct SurfaceView<'a> {
    surface: &'a Surface,
    catalogs: &'a BTreeMap<String, Arc<Catalog>>,
    cause: Option<Cause<'a>>,
}

/// Person input applied to a copy of a surface that passed every check but is not
/// committed; see [`MessageProcessor::preview`].
#[derive(Debug)]
pub struct Preview<'a> {
    surface: Surface,
    catalogs: &'a BTreeMap<String, Arc<Catalog>>,
}

impl Preview<'_> {
    /// The written surface, to resolve and render.
    #[must_use]
    pub fn view(&self) -> SurfaceView<'_> {
        SurfaceView {
            surface: &self.surface,
            catalogs: self.catalogs,
            cause: None,
        }
    }

    /// As [`MessageProcessor::dispatch`], with the context resolved against the written
    /// data.
    ///
    /// # Errors
    ///
    /// An [`ErrorKind::Integrity`] error for an action of another surface, or what
    /// [`dispatch_action`](crate::dispatch_action) refuses.
    pub fn dispatch(
        &self,
        action: &NodeAction,
        metadata: Option<&Value>,
        at: &Timestamp,
    ) -> Result<Value, A2uiError> {
        if action.surface_id() != self.surface.id {
            return Err(integrity(format!(
                "The action belongs to surface '{}', not '{}'",
                action.surface_id(),
                self.surface.id
            )));
        }
        crate::action::dispatch_action(
            action.action(),
            &self.surface.action_source(action),
            &self.surface.data_model,
            metadata,
            at,
        )
    }
}

/// What produced a candidate surface state, so a pre-commit check can point its errors
/// into the refused message.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cause<'a> {
    /// A `createSurface`, with its components in message order (empty when it has none).
    CreateSurface {
        /// The message's components.
        components: &'a [Value],
    },
    /// An `updateComponents`, with its components in message order.
    UpdateComponents {
        /// The message's components.
        components: &'a [Value],
    },
    /// An `updateDataModel`.
    UpdateDataModel,
    /// A person's input through [`MessageProcessor::write`].
    Write,
}

impl SurfaceView<'_> {
    /// The surface.
    #[must_use]
    pub fn surface(&self) -> &Surface {
        self.surface
    }

    /// What produced this state when it is a candidate a pre-commit check sees; `None` for
    /// a committed surface from [`MessageProcessor::view`].
    #[must_use]
    pub fn cause(&self) -> Option<Cause<'_>> {
        self.cause
    }

    /// The surface resolved into a tree of at most `max_nodes` nodes (F-CORE-45).
    ///
    /// # Errors
    ///
    /// A [`ErrorKind::Validation`] error naming the first position over the node budget, a
    /// [`ErrorKind::Recursion`] error for a tree deeper than 50 levels, or a
    /// [`ErrorKind::Catalog`] error when a schema walk cannot finish.
    pub fn resolve(&self, max_nodes: usize) -> Result<Tree, A2uiError> {
        crate::resolve::resolve(self.surface, self.catalogs, max_nodes)
    }
}

/// Applies A2UI v1.0 payloads to surfaces.
///
/// Each message is validated before it changes anything, so a refused message leaves its
/// surface as it was; the messages of a payload before a refused one stay applied. The
/// processor does no I/O: messages for the agent come back in [`Outcome`] and [`Rejection`].
///
/// Validation follows the blueprint. Without a [`ValidationConfig`], topology checks and
/// rejection of unknown component types and functions are skipped, while duplicate IDs,
/// component schemas, composition constraints and catalog resolution are checked. With
/// one, every check runs except those it relaxes.
#[derive(Debug, Default)]
pub struct MessageProcessor<H = AcceptAll> {
    catalogs: BTreeMap<String, Arc<Catalog>>,
    surfaces: BTreeMap<String, Surface>,
    config: Option<ValidationConfig>,
    pre_commit: H,
}

fn integrity(message: String) -> A2uiError {
    A2uiError::new(ErrorKind::Integrity, message)
}

fn validation(message: String) -> A2uiError {
    A2uiError::new(ErrorKind::Validation, message)
}

fn catalog_error(message: String) -> A2uiError {
    A2uiError::new(ErrorKind::Catalog, message)
}

/// Checks that a catalog targets protocol version 1.0, so it may serve a v1.0 surface. A
/// catalog that declares no version is pre-1.0 and fails.
///
/// # Errors
///
/// A [`ErrorKind::Catalog`] error naming the catalog and its version.
pub fn check_catalog_version(catalog_id: &str, version: Option<&str>) -> Result<(), A2uiError> {
    let normalized = version.map(|v| v.trim_start_matches('v'));
    if normalized.is_some_and(|v| v == PROTOCOL_VERSION || v.starts_with("1.")) {
        return Ok(());
    }
    Err(catalog_error(format!(
        "Protocol version mismatch: cannot mix catalog '{catalog_id}' ({}) with surface version {PROTOCOL_VERSION}.",
        version.unwrap_or("unversioned")
    )))
}

/// Picks the catalog an item belongs to: the one it names, which the processor must hold,
/// else the surface default.
///
/// # Errors
///
/// A [`ErrorKind::Catalog`] error when the processor does not hold the named catalog,
/// or when nothing is named and the surface has no default.
pub fn select_catalog<'a>(
    named: Option<&'a str>,
    default: Option<&'a str>,
    is_held: impl FnOnce(&str) -> bool,
    surface_id: &str,
) -> Result<&'a str, A2uiError> {
    match (named, default) {
        (Some(id), _) if is_held(id) => Ok(id),
        (Some(id), _) => Err(catalog_error(format!(
            "Catalog not found: {id}. Catalog '{id}' is not supported by surface '{surface_id}'."
        ))),
        (None, Some(id)) => Ok(id),
        (None, None) => Err(catalog_error(format!(
            "Surface '{surface_id}' has no default catalogId, and the item names no catalog."
        ))),
    }
}

impl MessageProcessor {
    /// A processor serving `catalogs`, validating with `config` (see the type's notes).
    ///
    /// # Errors
    ///
    /// A [`ErrorKind::Catalog`] error when two catalogs share an ID.
    pub fn new(
        catalogs: Vec<Catalog>,
        config: Option<ValidationConfig>,
    ) -> Result<Self, A2uiError> {
        let mut processor = Self {
            config,
            ..Self::default()
        };
        for catalog in catalogs {
            processor.add_catalog(catalog)?;
        }
        Ok(processor)
    }
}

impl<H: PreCommit> MessageProcessor<H> {
    /// The same processor with `hook` checking every candidate surface state before it is
    /// committed.
    #[must_use]
    pub fn with_pre_commit<G: PreCommit>(self, hook: G) -> MessageProcessor<G> {
        MessageProcessor {
            catalogs: self.catalogs,
            surfaces: self.surfaces,
            config: self.config,
            pre_commit: hook,
        }
    }

    /// A surface with the catalogs it resolves in, for resolving it into a tree.
    #[must_use]
    pub fn view(&self, surface_id: &str) -> Option<SurfaceView<'_>> {
        self.surfaces.get(surface_id).map(|surface| SurfaceView {
            surface,
            catalogs: &self.catalogs,
            cause: None,
        })
    }

    /// Writes a person's input to a surface's data model at `pointer`, the write target of
    /// a resolved binding (F-CORE-17). Missing containers on the way are created; nothing is
    /// sent to the agent. The pre-commit check sees the written state first.
    ///
    /// # Errors
    ///
    /// A [`Refusal`] for an unknown surface, a pointer the data model refuses, a write
    /// deeper than 50 levels, or a refusal by the pre-commit check; the surface is unchanged.
    pub fn write(&mut self, surface_id: &str, pointer: &str, value: Value) -> Result<(), Refusal> {
        self.write_all(surface_id, &[(pointer.to_owned(), value)])
    }

    /// Writes several inputs to a surface at once, such as a submitted form: all are applied
    /// to one candidate in order and the pre-commit check sees them together, so either
    /// every write is committed or none is.
    ///
    /// # Errors
    ///
    /// As [`write`](Self::write), for any of the writes; the surface is unchanged.
    pub fn write_all(
        &mut self,
        surface_id: &str,
        writes: &[(String, Value)],
    ) -> Result<(), Refusal> {
        let candidate = self.written(surface_id, writes)?;
        self.surfaces.insert(surface_id.to_owned(), candidate);
        Ok(())
    }

    /// The surface as [`write_all`](Self::write_all) would leave it, checked but not
    /// committed, so a caller can answer a person with the result before committing it.
    ///
    /// # Errors
    ///
    /// As [`write_all`](Self::write_all).
    pub fn preview(
        &self,
        surface_id: &str,
        writes: &[(String, Value)],
    ) -> Result<Preview<'_>, Refusal> {
        Ok(Preview {
            surface: self.written(surface_id, writes)?,
            catalogs: &self.catalogs,
        })
    }

    fn written(&self, surface_id: &str, writes: &[(String, Value)]) -> Result<Surface, Refusal> {
        let mut candidate = self.existing(surface_id)?.clone();
        for (pointer, value) in writes {
            check_write_depth(pointer, value).map_err(|e| e.with_surface(surface_id))?;
            candidate
                .data_model
                .set(pointer, value.clone())
                .map_err(|e| e.with_surface(surface_id))?;
        }
        self.check_candidate(&candidate, Cause::Write)?;
        Ok(candidate)
    }

    /// The renderer-to-agent `action` message for a resolved action a person invoked at
    /// `at`, with its context resolved against the surface's data model now (F-CORE-23).
    ///
    /// # Errors
    ///
    /// An [`ErrorKind::Integrity`] error when the action's surface no longer exists, or what
    /// [`dispatch_action`](crate::dispatch_action) refuses.
    pub fn dispatch(
        &self,
        action: &NodeAction,
        metadata: Option<&Value>,
        at: &Timestamp,
    ) -> Result<Value, A2uiError> {
        let surface = self.existing(action.surface_id())?;
        crate::action::dispatch_action(
            action.action(),
            &surface.action_source(action),
            &surface.data_model,
            metadata,
            at,
        )
    }

    fn check_candidate(&self, candidate: &Surface, cause: Cause<'_>) -> Result<(), Refusal> {
        self.pre_commit
            .check(&SurfaceView {
                surface: candidate,
                catalogs: &self.catalogs,
                cause: Some(cause),
            })
            .map_err(|refusal| refusal.for_surface(&candidate.id))
    }

    /// Adds a catalog, for the surfaces the processor already holds and for later ones.
    ///
    /// # Errors
    ///
    /// A [`ErrorKind::Catalog`] error when the processor already holds the catalog's ID.
    pub fn add_catalog(&mut self, catalog: Catalog) -> Result<(), A2uiError> {
        if self.catalogs.contains_key(catalog.id()) {
            return Err(catalog_error(format!(
                "The processor already holds catalog '{}'",
                catalog.id()
            )));
        }
        self.catalogs
            .insert(catalog.id().to_owned(), Arc::new(catalog));
        Ok(())
    }

    /// A catalog the processor holds.
    #[must_use]
    pub fn catalog(&self, id: &str) -> Option<&Catalog> {
        self.catalogs.get(id).map(AsRef::as_ref)
    }

    /// The surfaces, by ID.
    #[must_use]
    pub fn surfaces(&self) -> &BTreeMap<String, Surface> {
        &self.surfaces
    }

    /// The renderer data model: `{version, surfaces}` with the data model of every surface
    /// that has `sendDataModel` on.
    #[must_use]
    pub fn renderer_data_model(&self) -> Value {
        let surfaces: Map<String, Value> = self
            .surfaces
            .values()
            .filter(|s| s.send_data_model)
            .map(|s| (s.id.clone(), s.data_model.root().clone()))
            .collect();
        json!({"version": PROTOCOL_VERSION, "surfaces": surfaces})
    }

    /// Applies a payload with the processor's own configuration.
    ///
    /// # Errors
    ///
    /// A [`Rejection`] carrying the first error and the messages produced.
    pub fn process(&mut self, payload: &Value) -> Result<Outcome, Rejection> {
        self.process_with(payload, self.config)
    }

    /// Applies a payload with `config` for this call only.
    ///
    /// # Errors
    ///
    /// A [`Rejection`] carrying the first error and the messages produced.
    pub fn process_with(
        &mut self,
        payload: &Value,
        config: Option<ValidationConfig>,
    ) -> Result<Outcome, Rejection> {
        let mut outcome = Outcome::default();
        let messages =
            parse_payload(payload).map_err(|error| reject(error.into(), &mut outcome))?;
        for message in messages {
            if let Err(refusal) = self.apply(message, config, &mut outcome) {
                return Err(reject(refusal, &mut outcome));
            }
        }
        Ok(outcome)
    }

    fn apply(
        &mut self,
        message: Message,
        config: Option<ValidationConfig>,
        outcome: &mut Outcome,
    ) -> Result<(), Refusal> {
        match message {
            Message::CreateSurface {
                surface_id,
                catalog_id,
                send_data_model,
                data_model,
                components,
                metadata,
            } => {
                let surface = self
                    .create_surface(
                        &surface_id,
                        catalog_id,
                        send_data_model,
                        data_model,
                        components.as_deref(),
                        metadata,
                        config,
                    )
                    .map_err(|e| e.with_surface(&surface_id))?;
                let components = components.as_deref().unwrap_or_default();
                self.check_candidate(&surface, Cause::CreateSurface { components })?;
                self.surfaces.insert(surface_id.clone(), surface);
                outcome.changed.insert(surface_id);
            }
            Message::UpdateComponents {
                surface_id,
                components,
            } => {
                let mut surface = self.existing(&surface_id)?.clone();
                self.update_components(&mut surface, &components, config)
                    .map_err(|e| e.with_surface(&surface_id))?;
                self.check_candidate(
                    &surface,
                    Cause::UpdateComponents {
                        components: &components,
                    },
                )?;
                self.surfaces.insert(surface_id.clone(), surface);
                outcome.changed.insert(surface_id);
            }
            Message::UpdateDataModel {
                surface_id,
                path,
                value,
            } => {
                let mut surface = self.existing(&surface_id)?.clone();
                update_data_model(&mut surface.data_model, path.as_deref(), value)
                    .map_err(|e| e.with_surface(&surface_id))?;
                self.check_candidate(&surface, Cause::UpdateDataModel)?;
                self.surfaces.insert(surface_id.clone(), surface);
                outcome.changed.insert(surface_id);
            }
            Message::DeleteSurface { surface_id } => {
                if self.surfaces.remove(&surface_id).is_some() {
                    outcome.changed.insert(surface_id);
                }
            }
            Message::CallRendererFunction {
                function_call_id,
                call,
                ..
            } => {
                let name = call
                    .get("@call")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                outcome.outbound.push(json!({
                    "version": PROTOCOL_VERSION,
                    "rendererFunctionResponse": {
                        "functionCallId": function_call_id,
                        "error": {
                            "code": "INVALID_FUNCTION_CALL",
                            "message": format!("The renderer defines no function '{name}' an agent may call")
                        }
                    }
                }));
            }
            Message::AgentFunctionResponse(_) => {}
        }
        Ok(())
    }

    fn existing(&self, surface_id: &str) -> Result<&Surface, A2uiError> {
        self.surfaces
            .get(surface_id)
            .ok_or_else(|| not_found(surface_id))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the fields of one createSurface message, applied together"
    )]
    fn create_surface(
        &self,
        surface_id: &str,
        catalog_id: Option<String>,
        send_data_model: bool,
        data_model: Option<Value>,
        components: Option<&[Value]>,
        metadata: Option<Value>,
        config: Option<ValidationConfig>,
    ) -> Result<Surface, A2uiError> {
        if self.surfaces.contains_key(surface_id) {
            return Err(integrity(format!("Surface '{surface_id}' already exists")));
        }
        if let Some(id) = &catalog_id {
            let catalog = self.catalogs.get(id).ok_or_else(|| {
                catalog_error(format!("Catalog '{id}' is not one this renderer supports"))
            })?;
            check_catalog_version(id, catalog.protocol_version())?;
        }
        let mut surface = Surface {
            id: surface_id.to_owned(),
            default_catalog: catalog_id,
            send_data_model,
            metadata,
            components: BTreeMap::new(),
            data_model: DataModel::default(),
        };
        if let Some(initial) = data_model {
            match initial {
                Value::Object(fields) => {
                    for (key, value) in fields {
                        surface
                            .data_model
                            .set(&format!("/{}", crate::schema::pointer_token(&key)), value)?;
                    }
                }
                other => surface.data_model.set("/", other)?,
            }
        }
        if let Some(components) = components {
            self.update_components(&mut surface, components, config)?;
        }
        Ok(surface)
    }

    fn update_components(
        &self,
        surface: &mut Surface,
        batch: &[Value],
        config: Option<ValidationConfig>,
    ) -> Result<(), A2uiError> {
        let allow_unknown = config.is_none_or(|c| c.allow_unknown_elements);
        let mut seen = BTreeSet::new();
        let mut candidate = surface.components.clone();
        for (index, instance) in batch.iter().enumerate() {
            let id = instance
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if !seen.insert(id) {
                return Err(integrity(format!(
                    "Duplicate component ID '{id}' in one update"
                )));
            }
            let stored = self
                .prepare_component(surface, instance, allow_unknown)
                .map_err(|e| e.within(&format!("/components/{index}")))?;
            candidate.insert(id.to_owned(), stored);
        }
        let graph = self.component_graph(&candidate, batch)?;
        check_composition(&graph, &surface.id)?;
        if let Some(config) = config {
            check_topology(&graph, config)?;
        }
        surface.components = candidate;
        Ok(())
    }

    fn component_graph(
        &self,
        components: &BTreeMap<String, StoredComponent>,
        batch: &[Value],
    ) -> Result<BTreeMap<String, GraphNode>, A2uiError> {
        let batch_ids: BTreeMap<&str, usize> = batch
            .iter()
            .enumerate()
            .filter_map(|(i, c)| c.get("id").and_then(Value::as_str).map(|id| (id, i)))
            .collect();
        components
            .iter()
            .map(|(id, stored)| -> Result<(String, GraphNode), A2uiError> {
                let catalog = self.catalogs.get(&stored.catalog_id);
                let definition = catalog.and_then(|c| c.components().get(&stored.type_name));
                let node = GraphNode {
                    type_name: stored.type_name.clone(),
                    batch_index: batch_ids.get(id.as_str()).copied(),
                    children: match catalog {
                        Some(c) => c.child_refs(&stored.type_name, &stored.schema_instance)?,
                        None => Vec::new(),
                    },
                    allowed_parents: definition.and_then(crate::Component::allowed_parents),
                    allowed_children: definition.and_then(crate::Component::allowed_children),
                };
                Ok((id.clone(), node))
            })
            .collect()
    }

    /// Splits a component into envelope and properties, resolves its catalog and validates
    /// it there. Errors carry pointers relative to the component.
    fn prepare_component(
        &self,
        surface: &Surface,
        instance: &Value,
        allow_unknown: bool,
    ) -> Result<StoredComponent, A2uiError> {
        let Some(fields) = instance.as_object() else {
            return Err(validation("A component must be a JSON object".to_owned()));
        };
        let id = fields.get("id").and_then(Value::as_str).unwrap_or_default();
        if !is_identifier(id) {
            return Err(validation(format!(
                "Component id '{id}' must be a valid UAX #31 identifier"
            ))
            .with_path("/id"));
        }
        let type_name = fields
            .get("component")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if !is_identifier(&type_name) {
            return Err(validation(format!(
                "Component type '{type_name}' is not a UAX #31 identifier"
            ))
            .with_path("/component"));
        }

        let default_catalog = surface
            .default_catalog
            .as_deref()
            .and_then(|c| self.catalogs.get(c));
        let bare_routes = fields.get("@catalogId").is_none()
            && fields.contains_key("catalogId")
            && default_catalog.is_none_or(|c| is_envelope_key(c, &type_name, "catalogId"));
        let named = match (fields.get("@catalogId"), fields.get("catalogId")) {
            (Some(Value::String(id)), _) => Some(id.as_str()),
            (None, Some(Value::String(id))) if bare_routes => Some(id.as_str()),
            (None, Some(other)) if bare_routes => {
                return Err(
                    validation(format!("catalogId must be a string, not {other}"))
                        .with_path("/catalogId"),
                );
            }
            _ => None,
        };
        let catalog_id = select_catalog(
            named,
            surface.default_catalog.as_deref(),
            |id| self.catalogs.contains_key(id),
            &surface.id,
        )?
        .to_owned();
        let catalog = self
            .catalogs
            .get(&catalog_id)
            .ok_or_else(|| catalog_error(format!("Catalog not found: {catalog_id}")))?;
        check_catalog_version(&catalog_id, catalog.protocol_version())?;

        let Split {
            envelope,
            properties,
        } = split_envelope(fields, catalog, &type_name, id, bare_routes)?;
        if let Some(metadata) = envelope.get("metadata") {
            check_metadata(metadata)?;
        }

        let schema_instance = schema_instance(catalog, &type_name, fields, &properties);
        // Before the schema, which reports a broken call or binding only as no matching branch.
        self.check_values(
            surface,
            &Value::Object(properties.clone()),
            "",
            allow_unknown,
        )?;
        check_declared_component(
            catalog,
            &catalog_id,
            &type_name,
            &envelope,
            &properties,
            &schema_instance,
            allow_unknown,
        )?;

        if let Some(accessibility) = envelope.get("accessibility") {
            crate::validate_common_type("AccessibilityAttributes", accessibility)
                .map_err(|e| e.within("/@accessibility"))?;
            self.check_values(surface, accessibility, "/@accessibility", allow_unknown)?;
        }
        check_template_paths(catalog, &type_name, &schema_instance)?;

        Ok(StoredComponent {
            instance: instance.clone(),
            type_name,
            catalog_id,
            envelope,
            properties,
            schema_instance,
        })
    }

    /// The checks every written value of a component gets: binding paths, reserved keys,
    /// and each function call against the catalog it resolves to.
    fn check_values(
        &self,
        surface: &Surface,
        value: &Value,
        prefix: &str,
        allow_unknown: bool,
    ) -> Result<(), A2uiError> {
        check_binding_paths(value, prefix)?;
        check_reserved_keys(value, prefix)?;
        self.check_calls(surface, value, allow_unknown)
            .map_err(|e| {
                if prefix.is_empty() {
                    e
                } else {
                    e.within(prefix)
                }
            })
    }

    /// Resolves the catalog of every function call in a component's properties and checks
    /// the call there.
    fn check_calls(
        &self,
        surface: &Surface,
        value: &Value,
        allow_unknown: bool,
    ) -> Result<(), A2uiError> {
        for (path, call) in function_calls(value) {
            let named_call = check_call_shape(call).map_err(|e| e.within(&path))?;
            if crate::catalog::is_system_call(call) {
                continue;
            }
            let call_catalog = select_catalog(
                named_call,
                surface.default_catalog.as_deref(),
                |id| self.catalogs.contains_key(id),
                &surface.id,
            )
            .map_err(|e| e.within(&path))?;
            let target = self
                .catalogs
                .get(call_catalog)
                .ok_or_else(|| catalog_error(format!("Catalog not found: {call_catalog}")))?;
            check_catalog_version(call_catalog, target.protocol_version())
                .map_err(|e| e.within(&path))?;
            target
                .check_call(call, allow_unknown)
                .map_err(|e| e.within(&path))?;
        }
        Ok(())
    }
}

/// A component's fields, split into envelope keys (without their `@`) and properties.
struct Split {
    envelope: Map<String, Value>,
    properties: Map<String, Value>,
}

/// Splits a component's fields into envelope and properties. A bare envelope key is a
/// property when the component's schema declares it, and the legacy spelling of the
/// envelope key otherwise; carrying both spellings of an undeclared key is an error.
fn split_envelope(
    fields: &Map<String, Value>,
    catalog: &Catalog,
    type_name: &str,
    id: &str,
    bare_catalog_routes: bool,
) -> Result<Split, A2uiError> {
    let mut envelope = Map::new();
    let mut properties = Map::new();
    for (key, value) in fields {
        if key == "id" || key == "component" {
            continue;
        }
        let bare_is_envelope = |name: &str| {
            (name == "catalogId" && bare_catalog_routes)
                || is_envelope_key(catalog, type_name, name)
        };
        if let Some(name) = key.strip_prefix('@').filter(|n| ENVELOPE_KEYS.contains(n)) {
            if fields.contains_key(name) && bare_is_envelope(name) {
                return Err(validation(format!(
                    "Component '{id}' carries both '@{name}' and '{name}'; send only '@{name}'"
                ))
                .with_path(format!("/{name}")));
            }
            envelope.insert(name.to_owned(), value.clone());
        } else if ENVELOPE_KEYS.contains(&key.as_str()) && bare_is_envelope(key) {
            if !fields.contains_key(&format!("@{key}")) {
                envelope.insert(key.clone(), value.clone());
            }
        } else {
            properties.insert(key.clone(), value.clone());
        }
    }
    Ok(Split {
        envelope,
        properties,
    })
}

/// Whether a bare envelope key (`catalogId`, `metadata`, `accessibility`, `checks`) on a
/// component of `type_name` is the envelope rather than a catalog property. Undeclared, it is
/// the legacy spelling of the envelope key. Declared, it is a property, unless the schema
/// also declares `id` inline and declares the key with the envelope's own shape, which is
/// how a schema inlines the standard mixins.
fn is_envelope_key(catalog: &Catalog, type_name: &str, key: &str) -> bool {
    let Some(schema) = catalog.property_schema(type_name, key) else {
        return true;
    };
    if !catalog.declares_property(type_name, "id") {
        return false;
    }
    let kind = schema.get("type").and_then(Value::as_str);
    match key {
        "catalogId" => kind == Some("string"),
        "metadata" => kind == Some("object") && schema.pointer("/properties/extensions").is_some(),
        "accessibility" => kind == Some("object") || schema.get("$ref").is_some(),
        "checks" => kind == Some("array"),
        _ => false,
    }
}

/// Whether the component type's schema closes its properties.
fn is_closed(catalog: &Catalog, type_name: &str) -> bool {
    catalog.components().get(type_name).is_some_and(|c| {
        let d = c.definition();
        d.get("additionalProperties") == Some(&Value::Bool(false))
            || d.get("unevaluatedProperties") == Some(&Value::Bool(false))
    })
}

/// Checks a component's metadata envelope: an object holding only `extensions`, whose keys
/// are identifiers.
pub(crate) fn check_metadata(metadata: &Value) -> Result<(), A2uiError> {
    let Some(fields) = metadata.as_object() else {
        return Err(
            validation(format!("metadata must be an object, not {metadata}"))
                .with_path("/@metadata"),
        );
    };
    if let Some(unknown) = fields.keys().find(|k| *k != "extensions") {
        return Err(validation(format!(
            "metadata may hold only extensions, not '{unknown}'"
        ))
        .with_path("/@metadata"));
    }
    match fields.get("extensions") {
        Some(extensions) => crate::validate_common_type("Extensions", extensions)
            .map_err(|e| e.with_path("/@metadata/extensions")),
        None => Ok(()),
    }
}

/// Fails on a `{"@path": ...}` binding whose path is not a JSON Pointer, absolute or
/// relative to the binding's scope.
fn check_binding_paths(value: &Value, path: &str) -> Result<(), A2uiError> {
    match value {
        Value::Object(fields) => {
            if let (Some(Value::String(pointer)), 1) = (fields.get("@path"), fields.len()) {
                // A relative path reads as a pointer from its scope; "." names the scope itself.
                let absolute = if pointer.starts_with('/') {
                    pointer.clone()
                } else {
                    format!("/{pointer}")
                };
                if let Err(e) = Pointer::parse(&absolute) {
                    return Err(validation(format!(
                        "Invalid path syntax '{pointer}': {}",
                        e.message()
                    ))
                    .with_path(format!("{path}/@path")));
                }
                return Ok(());
            }
            fields.iter().try_for_each(|(k, v)| {
                check_binding_paths(v, &format!("{path}/{}", crate::schema::pointer_token(k)))
            })
        }
        Value::Array(items) => items
            .iter()
            .enumerate()
            .try_for_each(|(i, v)| check_binding_paths(v, &format!("{path}/{i}"))),
        _ => Ok(()),
    }
}

/// The checks of a component against its catalog's declaration of its type: checks only on
/// checkable types, the type's schema (given `id` and `component` only where the schema
/// takes them), and, unless `allow_unknown`, no undeclared properties and no unknown type.
fn check_declared_component(
    catalog: &Catalog,
    catalog_id: &str,
    type_name: &str,
    envelope: &Map<String, Value>,
    properties: &Map<String, Value>,
    schema_instance: &Value,
    allow_unknown: bool,
) -> Result<(), A2uiError> {
    if !catalog.has_component(type_name) {
        if allow_unknown {
            return Ok(());
        }
        return Err(crate::catalog::unknown_component(type_name, catalog_id));
    }
    if envelope.contains_key("checks") && !catalog.is_checkable(type_name) {
        return Err(validation(format!(
            "Component type '{type_name}' does not accept checks"
        ))
        .with_path("/@checks"));
    }
    catalog.check_component_schema(type_name, schema_instance)?;
    if !allow_unknown
        && let Some(extra) = properties
            .keys()
            .find(|k| !catalog.declares_property(type_name, k))
    {
        return Err(validation(format!(
            "Component type '{type_name}' declares no property '{extra}' ({type_name})"
        ))
        .with_path(format!("/{extra}")));
    }
    Ok(())
}

/// The value a component's schema is checked against: its properties, with `id` and
/// `component` added where the schema declares them or leaves its properties open. A
/// component root may not be a union in v1.0 (`a2ui_protocol.md`, "Component schemas"), so
/// only the root decides.
fn schema_instance(
    catalog: &Catalog,
    type_name: &str,
    fields: &Map<String, Value>,
    properties: &Map<String, Value>,
) -> Value {
    let mut instance = properties.clone();
    if catalog.has_component(type_name) {
        for key in ["id", "component"] {
            if let Some(v) = fields.get(key)
                && (catalog.declares_property(type_name, key) || !is_closed(catalog, type_name))
            {
                instance.insert(key.to_owned(), v.clone());
            }
        }
    }
    Value::Object(instance)
}

/// Checks the data path of every `ChildList` template in a component: a JSON Pointer,
/// absolute or relative to the component's scope, without forbidden segments.
fn check_template_paths(
    catalog: &Catalog,
    type_name: &str,
    schema_instance: &Value,
) -> Result<(), A2uiError> {
    for found in catalog.slots(type_name, schema_instance)? {
        let Some(Value::String(path)) = schema_instance
            .pointer(&found.path)
            .filter(|_| found.slot == crate::slots::Slot::ChildList)
            .and_then(|template| template.get("path"))
        else {
            continue;
        };
        let absolute = if path.starts_with('/') {
            path.clone()
        } else {
            format!("/{path}")
        };
        if let Err(e) = Pointer::parse(&absolute) {
            let at = format!("{}/path", found.path);
            return Err(if e.message().contains("Forbidden path segment") {
                e.with_path(at)
            } else {
                validation(format!("Invalid path syntax '{path}': {}", e.message())).with_path(at)
            });
        }
    }
    Ok(())
}

fn not_found(surface_id: &str) -> A2uiError {
    integrity(format!("Surface not found for message: {surface_id}")).with_surface(surface_id)
}

fn reject(refusal: Refusal, outcome: &mut Outcome) -> Rejection {
    let mut outbound = std::mem::take(&mut outcome.outbound);
    outbound.extend(refusal.errors().map(error_message));
    Rejection {
        error: refusal.first,
        outbound,
        changed: std::mem::take(&mut outcome.changed),
    }
}

/// Fails on a single-`@` key inside a property value that is not a binding (`@path`) or a
/// function call (`@call` with `args` and `catalogId`); `@@` escapes such a key.
fn check_reserved_keys(value: &Value, path: &str) -> Result<(), A2uiError> {
    match value {
        Value::Object(fields) => {
            let is_call = fields.contains_key("@call");
            for (key, child) in fields {
                let child_path = format!("{path}/{}", crate::schema::pointer_token(key));
                let reserved = key.starts_with('@') && !key.starts_with("@@");
                let allowed = (key == "@path" && fields.len() == 1) || (is_call && key == "@call");
                if reserved && !allowed {
                    return Err(validation(format!(
                        "'{key}' is a reserved key; escape a literal key as '@{key}'"
                    ))
                    .with_code("INVALID_RESERVED_KEY")
                    .with_path(child_path));
                }
                check_reserved_keys(child, &child_path)?;
            }
            Ok(())
        }
        Value::Array(items) => items
            .iter()
            .enumerate()
            .try_for_each(|(i, item)| check_reserved_keys(item, &format!("{path}/{i}"))),
        _ => Ok(()),
    }
}

/// Refuses a write that creates a value nested deeper than [`MAX_DEPTH`]: the pointer's
/// tokens plus the value's own depth. A message's depth limit sees only its JSON, so a
/// short message with a long pointer would otherwise create deep containers. A `null` write
/// creates nothing and is not limited (F-CORE-18).
fn check_write_depth(pointer: &str, value: &Value) -> Result<(), A2uiError> {
    if value.is_null() {
        return Ok(());
    }
    let Ok(parsed) = Pointer::parse(pointer) else {
        return Ok(());
    };
    let depth = parsed.segments().len() + json_depth(value);
    if depth > MAX_DEPTH {
        return Err(A2uiError::new(
            ErrorKind::Recursion,
            format!(
                "The write at '{pointer}' would nest {depth} levels deep; the limit is {MAX_DEPTH}"
            ),
        ));
    }
    Ok(())
}

/// Applies an `updateDataModel`: a path that is not a valid absolute JSON Pointer is a
/// validation error of the message; a write the data model refuses is a data error.
fn update_data_model(
    data: &mut DataModel,
    path: Option<&str>,
    value: Value,
) -> Result<(), A2uiError> {
    let path = path.unwrap_or("/");
    check_update_input(path, &value)?;
    data.set(path, value)
}

/// Checks what an update proves on its own, without reading the target's data.
fn check_update_input(path: &str, value: &Value) -> Result<(), A2uiError> {
    check_write_depth(path, value).map_err(|e| e.with_path("/path"))?;
    if let Err(e) = Pointer::parse(path) {
        if e.message().contains("Forbidden path segment") {
            return Err(e);
        }
        return Err(A2uiError::new(
            ErrorKind::Validation,
            format!("Invalid path syntax '{path}': {}", e.message()),
        )
        .with_path("/path"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CatalogOptions;

    fn catalog() -> Catalog {
        Catalog::from_json(
            &json!({
                "protocolVersion": "1.0",
                "catalogId": "c",
                "components": {
                    "Column": {"type": "object", "properties": {"component": {"const": "Column"}, "children": {"$ref": "common_types.json#/$defs/ChildList"}}},
                    "Text": {"type": "object", "properties": {"component": {"const": "Text"}, "text": {"$ref": "common_types.json#/$defs/DynamicString"}}, "required": ["text"]}
                }
            }),
            &CatalogOptions::default(),
        )
        .unwrap()
    }

    fn processor() -> MessageProcessor {
        let mut p = MessageProcessor::new(vec![catalog()], Some(ValidationConfig::STRICT)).unwrap();
        p.process(&json!({"version": "1.0", "createSurface": {"surfaceId": "s", "catalogId": "c", "components": [{"id": "root", "component": "Text", "text": "hi"}]}}))
            .unwrap();
        p
    }

    #[test]
    fn a_refused_batch_leaves_the_surface_unchanged() {
        let mut p = processor();
        let before = p.surfaces()["s"].clone();
        let bad = json!({"version": "1.0", "updateComponents": {"surfaceId": "s", "components": [{"id": "root", "component": "Column", "children": ["gone"]}]}});
        let rejection = p.process(&bad).unwrap_err();
        assert_eq!(rejection.error.kind(), ErrorKind::Integrity);
        assert_eq!(p.surfaces()["s"], before);
        let last = rejection.outbound.last().unwrap();
        crate::validate_outbound(last).unwrap();
        assert_eq!(last["error"]["code"], "INTEGRITY_ERROR");
        assert_eq!(last["error"]["surfaceId"], "s");
    }

    #[test]
    fn an_action_names_a_catalog_other_than_the_default() {
        let button = |id: &str| {
            let action = json!({"$ref": "common_types.json#/$defs/Action"});
            Catalog::from_json(
                &json!({"protocolVersion": "1.0", "catalogId": id, "components": {
                    "Go": {"type": "object", "properties": {"component": {"const": "Go"}, "action": action}}
                }}),
                &CatalogOptions::default(),
            )
            .unwrap()
        };
        let mut p = MessageProcessor::new(vec![button("a")], None).unwrap();
        p.process(
            &json!({"version": "1.0", "createSurface": {"surfaceId": "s", "catalogId": "a"}}),
        )
        .unwrap();
        p.add_catalog(button("b")).unwrap();
        let at = Timestamp::parse("2026-12-06T10:15:30Z").unwrap();
        for (named, expected) in [("a", None), ("b", Some("b"))] {
            p.process(&json!({"version": "1.0", "updateComponents": {"surfaceId": "s", "components": [
                {"id": "root", "component": "Go", "@catalogId": named, "action": {"event": {"name": "go"}}}
            ]}}))
            .unwrap();
            let root = p.view("s").unwrap().resolve(10).unwrap().root.unwrap();
            let Some(crate::Prop::Action(action)) = root.props.get("action") else {
                panic!("no action")
            };
            let sent = p.dispatch(action, None, &at).unwrap();
            crate::validate_outbound(&sent).unwrap();
            let catalog = sent["action"].get("catalogId").and_then(Value::as_str);
            assert_eq!(catalog, expected);
        }
    }

    #[test]
    fn a_refused_inline_create_creates_nothing() {
        let mut p = MessageProcessor::new(vec![catalog()], Some(ValidationConfig::STRICT)).unwrap();
        let bad = json!({"version": "1.0", "createSurface": {"surfaceId": "t", "catalogId": "c", "dataModel": {"a": 1}, "components": [{"id": "root", "component": "Text"}]}});
        p.process(&bad).unwrap_err();
        assert!(p.surfaces().is_empty());
    }

    #[test]
    fn data_model_updates_and_errors() {
        let mut p = processor();
        p.process(&json!({"version": "1.0", "updateDataModel": {"surfaceId": "s", "path": "/a/b", "value": 1}})).unwrap();
        assert_eq!(
            p.surfaces()["s"].data_model().root(),
            &json!({"a": {"b": 1}})
        );
        let e = p.process(&json!({"version": "1.0", "updateDataModel": {"surfaceId": "s", "path": "nope", "value": 1}})).unwrap_err().error;
        assert_eq!((e.kind(), e.path()), (ErrorKind::Validation, Some("/path")));
        let e = p.process(&json!({"version": "1.0", "updateDataModel": {"surfaceId": "s", "path": "/__proto__/x", "value": 1}})).unwrap_err().error;
        assert_eq!(e.kind(), ErrorKind::Data);
    }

    #[test]
    fn refuses_renderer_function_calls() {
        let mut p = processor();
        let outcome = p
            .process(&json!({"version": "1.0", "callRendererFunction": {"functionCallId": "f1", "callFunction": {"@call": "x", "catalogId": "c"}}}))
            .unwrap();
        assert_eq!(
            outcome.outbound[0]["rendererFunctionResponse"]["error"]["code"],
            "INVALID_FUNCTION_CALL"
        );
        assert_eq!(
            outcome.outbound[0]["rendererFunctionResponse"]["functionCallId"],
            "f1"
        );
    }

    #[test]
    fn reserved_keys_need_escaping() {
        check_reserved_keys(&json!({"ctx": {"@path": "/a"}}), "").unwrap();
        check_reserved_keys(&json!({"ctx": {"@@metadata": 1}}), "").unwrap();
        check_reserved_keys(&json!({"ctx": {"@call": "f", "args": {}}}), "").unwrap();
        check_reserved_keys(&json!({"ctx": {"@call": "f", "@bad": 1}}), "").unwrap_err();
        check_reserved_keys(&json!({"list": [{"@bad": 1}]}), "").unwrap_err();
        let e = check_reserved_keys(&json!({"ctx": {"@metadata": 1}}), "").unwrap_err();
        assert_eq!(
            (e.code(), e.path()),
            ("INVALID_RESERVED_KEY", Some("/ctx/@metadata"))
        );
    }

    fn other_catalog(id: &str, version: &str) -> Catalog {
        Catalog::from_json(
            &json!({
                "protocolVersion": version,
                "catalogId": id,
                "components": {"Badge": {"type": "object", "properties": {"component": {"const": "Badge"}, "label": {"type": "string"}}}}
            }),
            &CatalogOptions::default(),
        )
        .unwrap()
    }

    #[test]
    fn accessors_report_the_stored_state() {
        let p = processor();
        let surface = &p.surfaces()["s"];
        assert_eq!(
            (
                surface.id(),
                surface.default_catalog(),
                surface.send_data_model()
            ),
            ("s", Some("c"), false)
        );
        let root = &surface.components()["root"];
        assert_eq!((root.type_name(), root.catalog_id()), ("Text", "c"));
        assert_eq!(root.instance()["text"], "hi");
        assert!(p.catalog("c").is_some());
        assert!(p.catalog("nope").is_none());
    }

    #[test]
    fn components_route_by_at_catalog_id_and_check_its_version() {
        let mut p = MessageProcessor::new(
            vec![
                catalog(),
                other_catalog("d", "1.0"),
                other_catalog("old", "0.9"),
            ],
            None,
        )
        .unwrap();
        p.process(&json!({"version": "1.0", "createSurface": {"surfaceId": "s", "catalogId": "c",
            "components": [{"id": "root", "component": "Badge", "@catalogId": "d", "label": "x"}]}}))
            .unwrap();
        assert_eq!(p.surfaces()["s"].components()["root"].catalog_id(), "d");
        let e = p
            .process(
                &json!({"version": "1.0", "updateComponents": {"surfaceId": "s",
                "components": [{"id": "root", "component": "Badge", "@catalogId": "old"}]}}),
            )
            .unwrap_err()
            .error;
        assert_eq!(e.kind(), ErrorKind::Catalog);
    }

    #[test]
    fn undeclared_properties_fail_only_strict_validation() {
        let extra = json!({"version": "1.0", "createSurface": {"surfaceId": "s", "catalogId": "c",
            "components": [{"id": "root", "component": "Text", "text": "hi", "extra": 1}]}});
        for lenient in [None, Some(ValidationConfig::RELAXED)] {
            MessageProcessor::new(vec![catalog()], lenient)
                .unwrap()
                .process(&extra)
                .unwrap();
        }
        let e = MessageProcessor::new(vec![catalog()], Some(ValidationConfig::STRICT))
            .unwrap()
            .process(&extra)
            .unwrap_err()
            .error;
        assert_eq!(e.path(), Some("/components/0/extra"));
    }

    #[test]
    fn catalog_versions_must_be_one_point_x() {
        for ok in ["1.0", "v1.0", "1.1"] {
            check_catalog_version("c", Some(ok)).unwrap();
        }
        for bad in [Some("0.9"), Some("v0.9"), None] {
            check_catalog_version("c", bad).unwrap_err();
        }
    }

    #[test]
    fn envelope_keys_follow_the_schema() {
        let c = Catalog::from_json(
            &json!({"protocolVersion": "1.0", "catalogId": "c", "components": {
                "Inline": {"properties": {"id": {"type": "string"}, "catalogId": {"type": "string"},
                    "metadata": {"type": "object", "properties": {"extensions": {}}},
                    "accessibility": {"type": "object"}, "checks": {"type": "array"}}},
                "Custom": {"properties": {"id": {"type": "string"}, "catalogId": {"type": "integer"},
                    "metadata": {"type": "string"}, "accessibility": {"type": "string"}, "checks": {"type": "string"}}},
                "NoId": {"properties": {"catalogId": {"type": "string"}}},
                "BareObject": {"properties": {"id": {"type": "string"}, "metadata": {"type": "object"}}},
                "Plain": {"properties": {}}
            }}),
            &CatalogOptions::default(),
        )
        .unwrap();
        for key in ["catalogId", "metadata", "accessibility", "checks"] {
            assert!(is_envelope_key(&c, "Inline", key), "{key}");
            assert!(!is_envelope_key(&c, "Custom", key), "{key}");
            assert!(is_envelope_key(&c, "Plain", key), "{key}");
        }
        assert!(!is_envelope_key(&c, "NoId", "catalogId"));
        assert!(!is_envelope_key(&c, "BareObject", "metadata"));
    }

    #[test]
    fn binding_paths_must_parse() {
        for ok in [
            json!({"@path": "name"}),
            json!({"@path": "."}),
            json!({"@path": ""}),
            json!({"@path": "/a/b"}),
        ] {
            check_binding_paths(&json!({"text": ok}), "").unwrap();
        }
        let e = check_binding_paths(&json!({"items": [{"@path": "/a/~2"}]}), "").unwrap_err();
        assert_eq!(e.path(), Some("/items/0/@path"));
    }

    #[test]
    fn selects_named_then_default_catalogs() {
        let is_held = |id: &str| ["a", "b"].contains(&id);
        assert_eq!(
            select_catalog(Some("b"), Some("a"), is_held, "s").unwrap(),
            "b"
        );
        assert_eq!(select_catalog(None, Some("a"), is_held, "s").unwrap(), "a");
        let e = select_catalog(Some("x"), Some("a"), is_held, "s").unwrap_err();
        assert!(
            e.message()
                .contains("Catalog 'x' is not supported by surface 's'."),
            "{e}"
        );
        select_catalog(None, None, is_held, "s").unwrap_err();
    }
}
