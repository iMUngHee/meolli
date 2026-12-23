# A2UI core scope

What meolli's Rust A2UI core implements, feature by feature, against the pinned A2UI sources (see [the source baseline](../README.md#source-baseline)).

meolli's core is the renderer side of A2UI v1.0 for one Discord catalog, plus the agent-side validation entry point that the [agent tooling](agent.md) reuses. It is verified with the official conformance suites (see [conformance.md](conformance.md)).

## Summary

- **Protocol versions:** v1.0 only. Payloads that declare any other version are rejected at the envelope.
- **Catalogs:** loaded from JSON catalog documents at startup, never compiled into Rust types. The Discord catalog is one such document; the published basic catalog is loaded only by the conformance harness.
- **State:** surfaces, flat component maps and a JSON data model, mutated atomically per message.
- **Resolution:** a pure function from (surface, data model) to a resolved tree, run after each accepted update. There is no live node tree, subscription or disposal machinery; the renderer re-renders the whole Discord message.
- **Functions and RPC:** function calls are validated, never evaluated: under strict validation the core checks that a call names a declared function in the catalog it resolves to (with `allowUnknownElements` set, as the relaxed preset does, an undeclared function is accepted, as the spec's relaxed mode requires), that its arguments match the function's schema, that `@index` and other system calls have a valid shape, and that renderer-side calls do not target `agentOnly` functions (F-CORE-10, F-CORE-12, F-CORE-34). Evaluating them (`formatString`, `@index`, basic functions, checks) is deferred and re-decided when the Discord catalog is defined. Inbound `callRendererFunction` is answered with a refusal; meolli never calls agent functions.
- **Errors:** the canonical error codes and exception categories, reported to the agent as `error` messages.

## Citation keys

- BP: `blueprints/modules/a2ui_core.blueprint.md`
- NR: `blueprints/features/node_resolution.blueprint.md`
- SP: `specification/v1_0/docs/a2ui_protocol.md`
- EG: `specification/v1_0/docs/evolution_guide.md`
- FY: `conformance/features.yaml`

`BP:1056` means line 1056 of that file at the pinned commit.

## Decisions

Decision values: **Include** (implemented in the core stage), **Later** (deferred; the row says what triggers reconsideration), **Exclude** (not implemented; the row says what happens to inputs that would need it).

| ID | Decision | Rationale | Related |
|---|---|---|---|
| F-CORE-01 | Include | Surface creation with the v1.0 field set, a `surfaceId` that is already active as `INTEGRITY_ERROR` (it may be used again after the surface is deleted), `dataModel` applied before `components`, and the v1.0 `theme` rejection under strict validation (SP:182-195; BP:638-645, BP:847). Every agent UI starts here. | F-CORE-03, F-CORE-12 |
| F-CORE-02 | Include | Incremental add and replace, type or catalog change recreating the component, and validation of the merged candidate graph before mutation so a rejected batch changes nothing (BP:639, BP:980-991, BP:1026). Agents update a live Discord message this way. | F-CORE-11, F-CORE-12 |
| F-CORE-03 | Include | `path` defaulting to `/`, upsert, `null` deletes, forbidden keys, deep copy (SP:264-270, SP:1044-1050; BP:1540-1550). Data-only updates are the main reason to use A2UI over raw Discord JSON. Notification parts follow F-CORE-40. | F-CORE-14, F-CORE-18 |
| F-CORE-04 | Include | Removing a surface and its state; an unknown surface is no error (SP:287; BP:1294-1298). The RPC cancellation part (BP:1200) has nothing to cancel because F-CORE-24 is excluded. | F-CORE-24 |
| F-CORE-05 | Include | Refusal only. The Discord catalog defines no function an agent may call (`setValue` is `rendererOnly`), so every well-formed `callRendererFunction` gets a `rendererFunctionResponse` with `INVALID_FUNCTION_CALL`, and a call without `catalogId` is rejected as a validation error with no response (SP:306-331; BP:1165-1174). No function executes. | F-CORE-25, F-CORE-22 |
| F-CORE-06 | Include | Ignore only. meolli never sends `callAgentFunction`, so any `agentFunctionResponse` is unknown and is ignored without output, which is the specified handling of an unknown response (conformance_harness_implementation_guide.md:197). | F-CORE-24 |
| F-CORE-07 | Include | v1.0 envelope only: exactly one action key, `version: "1.0"` required, single, array and `{messages: [...]}` wrapper payloads, wrapper depth bound 50 (BP:492-520, BP:840-844, BP:1081-1083). The multi-version adapter registry (BP:803-836) is reduced to one v1.0 path; other versions are rejected. | F-CORE-16, F-CORE-34 |
| F-CORE-08 | Include | Catalog document parsing and load-time rules: required `catalogId`, allowed root keys, component discriminator equal to the map key, external `$ref` limited to the common-types allow-list, required `protocolVersion`, immutability (SP:545-662; BP:244-263). `derive()` and `copyWith` (BP:246, BP:470-480) are not implemented: catalog pruning uses the transformers in [agent.md](agent.md) (F-AGT-02), and `copyWith` exists for agent functions, which meolli does not have. Schema forms the core does not support are refused at load, so that validation and child discovery always agree: a `$ref` must be a `#/` JSON Pointer without percent-encoding or a common-types reference (`common_types.json#/$defs/N` or its absolute URI); anchors, `#` alone, `$anchor`, `$dynamicAnchor`, `$dynamicRef`, `$recursiveRef`, a `$id` below the document root, the reserved `$defs` names the core generates (`a2uiCommonType_*`), and a protocol slot reference (`ComponentId`, `Child`, `ChildList`, `Action`, `DataBinding`, `FunctionCall`) under a keyword the core does not traverse (`patternProperties`, `not`, `if`, `contains`, `propertyNames`, `unevaluatedProperties`, `unevaluatedItems`) are catalog errors. | F-CORE-09, F-CORE-37, F-CORE-44 |
| F-CORE-09 | Include | UAX #31 identifier check for component, function, argument and property names, component IDs and extension keys, and the reserved name `Surface` (SP:554-565; BP:961-978). A pure predicate. | F-CORE-08 |
| F-CORE-10 | Include | The catalog resolution function: item override, else surface default, else error; overrides must name a loaded catalog (SP:519-526; BP:1011-1014, BP:1361-1409). meolli deploys one catalog, but the same resolver is the path every component goes through and the conformance suites exercise it with several catalogs. | F-CORE-02, F-CORE-12 |
| F-CORE-11 | Include | Flat component list keyed by ID, exactly one `root`, the implicit unmodifiable `Surface` container, child links found only through `ComponentId` and `ChildList` schema references (SP:163-184, SP:786-827; BP:1433-1434). | F-CORE-12, F-CORE-41 |
| F-CORE-12 | Include | Candidate-graph validation in order: duplicate IDs, per-catalog schema, `allowedParents`/`allowedChildren` (`UNALLOWED_PARENT`, `UNALLOWED_CHILD`), then root, dangling, cycle and depth, reachability, expanded size (BP:984-1000, BP:1067-1075; SP:863-865). Composition constraints carry the Discord nesting rules. The two-phase streaming split (BP:995-998) is used only by the agent-side validator. | F-CORE-38, F-CORE-42 |
| F-CORE-13 | Include | `ChildList` templates over arrays: `{componentId, path}`, one child per item at `<path>/<index>` (SP:133-135, SP:931-936; NR:32, NR:48). Templates let an agent update a list by changing data only. Map iteration is unspecified in the spec and is not supported. | F-CORE-15, F-CORE-45 |
| F-CORE-14 | Include | RFC 6901 absolute pointers, normalized so that `//user//name/` is `/user/name` (SP:927), forbidden keys, syntax validation, missing data reading as null (SP:918-926; BP:1077, BP:1545). | F-CORE-03, F-CORE-15 |
| F-CORE-15 | Include | Relative paths resolved against the template item scope; absolute paths still reach the root; writes land at the scope-resolved path (SP:935-938; BP:1542, BP:1575-1582; NR:35, NR:40). | F-CORE-13, F-CORE-17 |
| F-CORE-16 | Include | v1.0 binding forms only: `{"@path": ...}`, `@call` recognition, `@@` unescaping, the single-`@` reserved-key rule (`INVALID_RESERVED_KEY`), envelope `@` keys only at the component root (SP:1273-1275; BP:1035-1044). v0.9 `path` normalization is dropped with F-CORE-07. | F-CORE-07, F-CORE-34 |
| F-CORE-17 | Include | Input values written to the local data model at the bound path, creating it if missing, and reaching the agent only through action context or `sendDataModel` (SP:1000-1015; NR:39-41). Select and modal input arrive this way. | F-CORE-18, F-CORE-32 |
| F-CORE-18 | Include | Missing reads give null; writes auto-vivify (`[]` before a numeric segment, otherwise `{}`); traversing a primitive is a data error; a null write to an absent value is a no-op (SP:920, SP:1046-1048; BP:1543-1548). Pure data-model logic. | F-CORE-03, F-CORE-14 |
| F-CORE-19 | Later | `formatString` interpolation (SP:1301-1349; BP:422-426). It would let an agent mix fixed text and bound values in one Text Display, but it needs the function-evaluation path (F-CORE-28) and a parser. Reconsidered when [the Discord catalog](../discord/catalog.md) decides which functions it declares. Until then agents put formatted strings in the data model. | F-CORE-22, F-CORE-28 |
| F-CORE-20 | Later | Regex dialect and ReDoS guard (SP:1357-1380; BP:434-451). Only needed if the catalog adopts the `regex` function or checks. Follows F-CORE-22 and F-CORE-27. | F-CORE-22, F-CORE-27 |
| F-CORE-21 | Later | `@index` (SP:1393-1401; BP:1597). Useful for numbering template items, but it is a system function on the function-evaluation path. v1.0 defines only `offset`; the `step` in the feature title is not part of v1.0 (`conformance/core/common_types.yaml:147`). Follows F-CORE-19. Validating the shape of an `@index` call is not deferred: it is part of F-CORE-34 and its conformance cases run. | F-CORE-13, F-CORE-19 |
| F-CORE-22 | Later | Basic catalog functions (SP:1277-1293). The Discord catalog is not the basic catalog; which functions it declares is decided in [catalog.md](../discord/catalog.md). It declares `setValue`, which is not one of them and which the renderer performs itself (F-RND-07 in [renderer.md](../discord/renderer.md)). A component that names an undeclared function fails catalog validation. | F-CORE-19, F-CORE-27 |
| F-CORE-23 | Include | Action messages with `name`, `surfaceId`, `sourceComponentId`, timestamp, `context`, `userMessage`, `metadata`; context resolved at click time in the node's scope; the first resolution failure stops dispatch (SP:1465-1474; NR:52-53; BP:1193, BP:1319). Button clicks reach the agent this way. The async agent-call ordering part does not apply (F-CORE-24 excluded). | F-CORE-17, F-CORE-32 |
| F-CORE-24 | Exclude | Outbound `callAgentFunction` (SP:1500-1515; BP:1177-1192). meolli's catalog declares no agent functions and the pager transport carries actions, not RPC. A component that would need one fails catalog validation. | F-CORE-06, F-CORE-29 |
| F-CORE-25 | Include | Serializing `rendererFunctionResponse` for the F-CORE-05 refusals (SP:306, SP:1542-1547). | F-CORE-05 |
| F-CORE-26 | Include | Outbound `error` messages: `VALIDATION_FAILED`, `UNALLOWED_PARENT` and `UNALLOWED_CHILD` with `surfaceId`, `path` and `message`; other codes with exactly one of `surfaceId` or `functionCallId` (SP:1439-1442, SP:1582-1598; `renderer_to_agent.json:99-161`). Agents self-correct from these. | F-CORE-12, F-CORE-42 |
| F-CORE-27 | Later | CheckRule evaluation and the coercion of a check condition's result to a `ValidationResult` (SP:1122-1148; NR:57-61). The coercion of any resolved value to a boolean where a `DynamicBoolean` is resolved (SP:1150-1162) is part of F-CORE-45. Discord modal inputs carry their own `required`, `min_length` and `max_length`. Reconsidered with F-CORE-22 if the catalog wants checks such as disabling a button until input is valid. | F-CORE-22, F-CORE-30 |
| F-CORE-28 | Later | Function calls in bindings, checks and actions (SP:1619-1625; BP:1587-1593). The recursive resolution of nested objects and arrays with path bindings (BP:1593) is part of F-CORE-45 now; the function-call part follows F-CORE-19. | F-CORE-19, F-CORE-45 |
| F-CORE-29 | Exclude | Async function evaluation, pending states, sharing cache (SP:1629-1633; BP:1190-1200). Only exists for agent function calls (F-CORE-24). | F-CORE-24 |
| F-CORE-30 | Later | Failure propagation for function bindings, checks and actions (SP:1639-1641; BP:1190-1194). Path bindings to missing data resolve to null without an error (F-CORE-18), so this matters only once functions exist. Follows F-CORE-28. | F-CORE-27, F-CORE-28 |
| F-CORE-31 | Exclude | Renderer capabilities (SP:1647-1669; BP:653-683). Negotiation is optional when one owner controls both sides, and the pager transport has no metadata channel for it. Agents learn the catalog from the generated skill document ([agent.md](agent.md)). | F-CORE-36 |
| F-CORE-32 | Include | `sendDataModel` tracking and the `{version, surfaces}` data-model envelope attached to renderer-to-agent messages (SP:1103-1108, SP:1677-1678; BP:631-636). Lets an agent receive modal and select values with an action. | F-CORE-17, F-CORE-23 |
| F-CORE-33 | Include | Parsing `@accessibility` (`label`, `description`, `live`, `hidden`) as an envelope key separate from a schema property of the same name, and resolving its bindings (SP:138; NR:73; BP:1037-1041). Payloads that use it must not fail. How Discord uses it (alt text for media) is a renderer decision. | F-CORE-16, F-CORE-45 |
| F-CORE-34 | Include | The v1.0 `{"@call", args?, catalogId?}` form and the reserved-key rule (SP:132, SP:1270-1273). Recognition is needed even to refuse calls, and call shapes (including `@index` with its `offset` argument) are validated against the common types. The `@fn: value` shorthand in the feature title does not exist in the pinned spec, blueprint or schemas. | F-CORE-16 |
| F-CORE-35 | Include | Loading the published v1 basic catalog (`catalogs/basic/v1/catalog.json`) and parsing `allowedParents`, `allowedChildren`, `allowedCallers` and `requiresUserActivation` (`conformance/core/catalog.yaml:73-130`; EG:58-70). Needed so the conformance harness can run basic-catalog cases; meolli itself never renders the basic catalog. The v1 basic `Modal` uses `trigger` and `content`; the `entryPointChild` in the feature title is v0.8. | F-CORE-08, F-CORE-37 |
| F-CORE-36 | Include | No transport code in the core; outbound messages leave through a listener (SP:89-98; BP:36-40, BP:1124-1126). The pager relay and Discord live outside the core. | F-CORE-32 |
| F-CORE-37 | Include | Catalog API types (`ComponentApi`, `FunctionApi`) separate from implementations, a catalog document parsing into a catalog API (BP:286-369). Maps onto Rust traits; the function implementation set is empty for now. | F-CORE-08, F-CORE-22 |
| F-CORE-38 | Include | The limits that exist: graph `maxDepth` (default 50), at most 10,000 nodes once every path to a component is counted (the `test_expanded_node_limit_*` cases; a fixed limit in meolli), per-message JSON depth 50, the four allow flags, and the strict, relaxed and phase-1 presets (BP:905-947, BP:1075-1081). The limit names in the feature title (`maxComponentsPerSurface`, `maxComponentDepth`, `maxDataModelDepth`, `maxDataModelBytes`) are not defined anywhere in the pinned sources. Discord's own limits are checked by the renderer, not here. A data-model write that creates a value (from `updateDataModel` or a person's input) is refused as a recursion error before any container is created when the pointer's token count plus the value's JSON depth exceeds 50; a `null` write creates nothing and is not limited (F-CORE-18). | F-CORE-12, F-CORE-42 |
| F-CORE-39 | Exclude | RPC timeouts, disposal codes and user-activation gating (BP:1162-1209). No RPC and no functions that require activation. `maxPendingCalls` in the title is not defined in the pinned sources. | F-CORE-05, F-CORE-24 |
| F-CORE-40 | Exclude | Granular observers per surface, component and data path (BP:1243-1259, BP:1546; NR:63-67). The renderer rebuilds the whole Discord message after any accepted change, so it only needs to know which surfaces changed. meolli keeps a per-surface changed flag instead; suites that assert notification order or counts are skipped (see [conformance.md](conformance.md)). | F-CORE-03, F-CORE-45 |
| F-CORE-41 | Include | Schema-driven property classification only: dynamic, action, structural, checkable, decided from the catalog schema and never from names or values (BP:1603-1607). Resolution needs it. The binder's subscription lifecycle and disposal are excluded with F-CORE-40. The slot kind always comes from the catalog schema; the written value only selects among the alternatives the schema declares (`oneOf`, `anyOf`, `if`/`then`/`else`). | F-CORE-11, F-CORE-45 |
| F-CORE-42 | Include | Canonical error codes and the exception categories (validation, integrity, recursion, catalog, data, state, parse, expression), with integrity and recursion as kinds of validation error (SP:1439-1442; BP:1618-1697). Becomes one Rust error enum. | F-CORE-26 |
| F-CORE-43 | Include | One `process_messages` entry point used both by the renderer (all loaded catalogs) and by agent-side validation (one catalog, explicit validation config) (BP:850-891). The [agent tooling](agent.md) validates output with the same core. | F-CORE-12, F-CORE-38 |
| F-CORE-44 | Include | Embedded common-types and catalog schemas, `$ref` resolved in memory, no file or network access at runtime, JSON Schema 2020-12 (BP:901, BP:955-957; SP:150-157, SP:609). Bundling keeps an explicitly qualified common-types reference on the standard type even when the catalog defines the same name, under a generated name; an unqualified local reference names the catalog's own definition if it has one (SP:586-607). | F-CORE-08 |
| F-CORE-45 | Include | Snapshot resolution: the tree from `root`, one node per referencing position with sibling-distinct instance IDs, resolved bindings with write targets for path bindings, actions, template expansion, and placeholders for pending, unknown-type and cyclic references (NR:26-80). The resolver takes a node budget and stops when it is spent, so a surface cannot make resolution unbounded ([renderer.md](../discord/renderer.md#size-budgets)). Reactive maintenance (root signal, emission coalescing, disposal) is excluded with F-CORE-40. A `DynamicBoolean` value is coerced to a boolean by the table in SP:1150-1162. A `DynamicString` value other than `null` becomes text (SP:132): booleans as `true` and `false`, numbers as ECMAScript writes them, objects and arrays as compact JSON. A 64-bit integer keeps every digit, as in the Python reference SDK, so an ID is not rounded; a `userMessage` that is not a string stays an error, as `test_agent_routing_event_user_message_must_be_a_string` requires. A function call in a dynamic value is not evaluated: its value is `null` and the resolver reports an `EXPRESSION_ERROR`; propagating failures of evaluated functions stays with F-CORE-30. | F-CORE-13, F-CORE-17, F-CORE-40 |
| F-CORE-46 | Exclude | Validation rules given for one call, and the ordered list of a processor's catalogs that the same upstream feature reads (BP:604-617). A processor of meolli always serves one purpose with one set of rules: the service checks strictly, the agent-side check assumes surfaces it did not see. | F-CORE-38, F-CORE-43 |
| F-CORE-47 | Exclude | The URL security policy. It is a proposal (`specification/proposals/url_security_policy.md`) that no official SDK claims in `features.yaml`. The Discord renderer has its own rule: every URL is `https`, or a file the session attached ([renderer.md](../discord/renderer.md#content-policy)), and Discord, not meolli, fetches it. | - |

## Resolution model

After each accepted message the core marks the affected surfaces as changed. The renderer then calls the resolver for each changed surface and gets a resolved tree: each node carries its component type, resolved property values, write targets for path-bound inputs, actions, and resolved children. The renderer turns that tree into one Discord message and replaces the previous one.

Clicks and input go the other way. The renderer maps the Discord interaction to a node, writes input values to the data model through the node's write target (F-CORE-17), and, for an action, asks the core to build the action message with context resolved at that moment (F-CORE-23).

This keeps the specified resolution rules (NR sections 2-5) while dropping the reactive machinery the specification attaches to long-lived widgets.

## Catalog handling

Catalogs are JSON documents loaded and checked at startup (F-CORE-08, F-CORE-09, F-CORE-44). Property classification (F-CORE-41) and child-link discovery (F-CORE-11) read the catalog schema, so the core has no knowledge of any particular component. The same code path serves the Discord catalog in production and the basic catalog in the conformance harness.

## Hypotheses

### H4: the core reads JSON catalog documents instead of compiling the catalog into Rust types

**Adopted.** The conformance suites load catalogs from files and compare the loaded result with the published document (`conformance/core/catalog.yaml:73-81`), and most processor cases use the basic catalog. A compiled Discord catalog could not run them.

Counter-evidence considered: compiled types would catch catalog mistakes at build time and remove the schema walk. That benefit is kept by validating the Discord catalog document in CI with the same loader, and the agent tooling needs the document anyway to generate its skill document.

Affected: F-CORE-08, F-CORE-11, F-CORE-35, F-CORE-37, F-CORE-41, F-CORE-44. Affected cases: the `from_json` and `round_trip` cases of `core/catalog.yaml` and every `process_messages` case that loads a catalog through `catalogPaths` run because of this decision; the built-in-catalog comparisons are skipped (rules in [conformance.md](conformance.md#rules)).

### H5: resolution is a pure function per update; live trees and subscriptions are dropped

**Adopted, with one boundary made explicit.** Dropped: observers, emission coalescing, disposal (F-CORE-40, the lifecycle part of F-CORE-41, the reactive part of F-CORE-45). Kept: every resolution rule (tree shape, instance identity, binding values and write targets, template scopes, placeholders, action resolution at invoke time) and a per-surface changed flag.

Counter-evidence considered: the blueprint's resolver contract is reactive (NR:26-27), and most `node_resolution` steps assert notification counts or node identity alongside the resulting tree. A Discord message cannot be patched per property and every edit replaces the whole component list, so per-path notifications have no consumer. Cases that assert notifications are skipped and listed in [conformance.md](conformance.md); the resolution rules they also exercise are covered by meolli's snapshot tests, which reuse the upstream scenarios and their expected trees.

Affected: F-CORE-03, F-CORE-40, F-CORE-41, F-CORE-45. Affected cases: `core/data_model.yaml` cases with notification assertions are skipped, and so is all of `core/node_resolution.yaml`, because most steps there assert callback counts or node identity; meolli's snapshot resolver replays run its scenarios and check the node tree after every step instead (rules in [conformance.md](conformance.md#rules)).

### H6: RPC, version branching, catalog mixing, capability negotiation, basic functions, `formatString` and checks are dropped

**Modified.**

- RPC: dropped as execution, kept as refusal. Inbound `callRendererFunction` gets an `INVALID_FUNCTION_CALL` response (F-CORE-05, F-CORE-25) because the spec requires a response to every well-formed call; unknown `agentFunctionResponse` is ignored (F-CORE-06).
- Version branching: dropped (F-CORE-07 keeps only the v1.0 envelope).
- Catalog mixing: the catalog resolver is kept (F-CORE-10). It is small, single-catalog surfaces go through it anyway, and the suites exercise it.
- Capability negotiation: dropped (F-CORE-31).
- Basic functions, `formatString`, `@index`, checks: **Later** instead of dropped (F-CORE-19 to F-CORE-22, F-CORE-27, F-CORE-28, F-CORE-30). `formatString` in particular would let data-only updates drive mixed text, so the Discord catalog decides whether to declare it.

Counter-evidence considered: dropping the resolver entirely would save little code and fail every multi-catalog case; keeping full RPC would add timeouts, caches and cancellation with no consumer on the pager transport.

Affected: F-CORE-05, F-CORE-06, F-CORE-07, F-CORE-10, F-CORE-19 to F-CORE-22, F-CORE-24, F-CORE-25, F-CORE-27 to F-CORE-31, F-CORE-39. Affected cases: `core/rpc_functions.yaml`, `core/agent_function_routing.yaml`, `core/functions.yaml`, `core/expressions.yaml`, `core/index_function.yaml`, `core/validation_result.yaml`, the pre-1.0 processor and validator suites, and the three cases that assert evaluated function output are skipped; the function-call validation cases in `message_processor_v1_0`, `validator_v1_0`, `multi_catalog` and `reserved_keys` run (rules in [conformance.md](conformance.md#rules)).

## Notes on feature titles

Some feature titles in `features.yaml` name things the pinned sources do not define. The decisions above follow the spec and blueprints, not the titles.

- F-CORE-21: only `offset` exists in v1.0; `step` is a validation error.
- F-CORE-34: the `@fn: value` shorthand does not exist.
- F-CORE-35: `entryPointChild` is v0.8; the v1 `Modal` uses `trigger` and `content`.
- F-CORE-38, F-CORE-39: `maxComponentsPerSurface`, `maxComponentDepth`, `maxDataModelDepth`, `maxDataModelBytes`, `maxPendingCalls` are not defined.

## Cross-check

Checks that every F-CORE ID in the pinned `features.yaml` has exactly one decision row here, that no row names an unknown ID, and that no row has an empty decision or rationale. Run from the repository root with the pinned A2UI checkout as the argument (read-only; needs PyYAML).

```sh
python3 docs/checks/features.py /path/to/a2ui docs/a2ui/core.md F-CORE
```

Output at the pinned commit:

```text
F-CORE: ids=47 rows=47 missing=[] duplicate=[] unknown=[] incomplete=[]
```
