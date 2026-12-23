# Conformance scope

Which official A2UI conformance cases meolli runs, which it skips and why, and what covers a skipped case's behaviour when meolli still implements it. Decisions are made against the pinned A2UI sources (see [the source baseline](../README.md#source-baseline)) and are kept consistent with the feature decisions in [core.md](core.md), [agent.md](agent.md) and [renderer.md](../discord/renderer.md).

## Summary

- **Scope:** every suite that `conformance/manifest_corpora.json` includes: 73 suites, 2155 cases. A suite listed in two corpora (`core/accessibility.yaml`, `core/adapter_conformance.yaml` are in both `core` and `adapter`) is decided once.
- **Result at the pinned commit:** 437 cases run, 1718 skipped. Every case matches a rule; no run case tags a feature meolli defers or excludes unless its rule names the tag and says why; every run case that contains a function call or template is matched by a rule marked validation-only; every skipped case that tags a feature meolli implements names how that behaviour is covered instead.
- **Why so many skips:** the skipped cases are mostly in pre-1.0, streaming, Express, A2A, ADK, legacy, function and RPC suites, and in renderer suites for web and native frameworks. The v1.0 core and direct JSON suites, which carry meolli's behaviour, mostly run.
- **Case identity:** `suite path + upstream case ID`, using the same rule as upstream `conformance/scripts/check_executed_cases.py` (lines 146-158): list-form suites use `name`; `tests:`-form suites use `id`, or `name` when `id` is absent.

## How decisions are recorded

Most cases carry no feature tags (1613 of 2155), so tags alone cannot decide them. Decisions are rules, applied in order; the first rule that matches a case decides it. A rule matches on:

- `suite`: a path pattern under `conformance/` (`**` matches any depth);
- `versions`: the case's declared protocol version, read from the case, its `args`, its inline `catalog`, or the suite header, with a leading `v` dropped; `?` when none is declared;
- `actions`: the harness action;
- `features_any`: at least one of the listed feature tags;
- `cases`: exact case IDs;
- `has`: any of the listed strings in the case's JSON text (used where cases differ only in content, such as Express versus direct JSON, or notification assertions).

Each rule gives a `decision` (`run` or `skip`) and a `reason`. A run rule may add `allow_tags` (feature tags it may run despite a Later or Exclude decision, with the reason saying why) `calls: validation-only` (its cases contain function calls or `formatString` templates that are validated but never evaluated), and `pre10_ok` (a case that references a pre-1.0 catalog or message but only expects it to be rejected). Declared versions alone do not reveal every mixed-version case, so the check also flags run cases that load a pre-1.0 catalog or send a pre-1.0 message. A skip rule that can skip a case tagging a feature meolli includes also gives a `followup`: the conformance cases or meolli tests that cover that behaviour.

meolli's skips are its own. Upstream `allowed_skips.yaml` records, per official harness (`dart-core`, `python-core` and others), cases that implementation may skip; it does not apply to meolli and is not edited. When meolli's harness exists, its own skip list is generated from these rules.

## Rules

The rules live in [conformance-rules.yaml](conformance-rules.yaml), in the order they are applied. The table summarizes them; the cross-check confirms it matches the file.

| Rule | Match | Decision | Reason | Covered by (skips of included features) |
|---|---|---|---|---|
| R1 | `e2e/**` | skip | End-to-end scenarios drive the official agents and web or native renderers named in manifest_corpora.json; meolli's end-to-end checks are defined in roadmap.md. | - |
| R2 | `extensions/**` | skip | A2A and ADK integrations (F-AGT-27 to F-AGT-36, F-AGT-62, F-AGT-64 excluded). | - |
| R3 | `adapter/**` | skip | Adapter suites assert native or web view output (F-BP-16 excluded) and basic-catalog markdown rendering (F-RND-16 adapted to Discord markdown passthrough). | Tree order, single-message surfaces, progressive arrival, two-way binding, actions, fallbacks and the Discord markdown passthrough are covered by meolli's golden render tests (roadmap.md). |
| R4 | `core/adapter_conformance.yaml` | skip | Asserts native view hierarchies for the basic catalog (F-BP-16 excluded). | Tree order, single-message surfaces, progressive arrival, two-way binding and actions are covered by meolli's golden render tests (roadmap.md). |
| R5 | `core/accessibility.yaml` | skip | Asserts platform accessibility APIs; Discord has none (F-RND-15 partial). | The alt-text mapping of F-RND-15 is covered by meolli's golden render tests (roadmap.md). |
| R6 | `agent/legacy/**` | skip | New SDKs must not implement legacy runners (HG:25; F-AGT-25 excluded). | The v1.0 behaviours these cases also touch are covered by the v1.0 direct JSON suites. |
| R7 | `agent/atom/**` | skip | Experimental Python-only inference format. | - |
| R8 | `agent/elemental/**` | skip | Experimental Python-only inference format. | - |
| R9 | `agent/express/**` | skip | Express is deferred (F-AGT-21 later). | Prompt generation, parsing, examples and output validation for the chosen format are covered by agent/direct_json/*.yaml. |
| R10 | `agent/builder/**` | skip | Typesafe builder (F-AGT-26 excluded). | Component graph rules are covered by validator_v1_0 and message_processor_v1_0. |
| R11 | `agent/macros/**` | skip | Builder macros (F-AGT-26 excluded). | Catalog transformation is covered by agent/catalog_transformer.yaml. |
| R12 | `agent/direct_json/response_streaming.yaml` | skip | Streaming parsing (F-AGT-20 excluded). | Whole-response parsing is covered by agent/direct_json/response_parser.yaml and compiler.yaml. |
| R13 | `agent/direct_json/scaling.yaml` | skip | Timing cases for parsing (F-AGT-48 later). | Parsing behaviour is covered by agent/direct_json/compiler.yaml and response_parser.yaml. |
| R14 | `core/message_processor_scaling.yaml` | skip | Timing cases run as separate performance jobs upstream; meolli surfaces are bounded at 40 components. | Processing cost is measured once with meolli's own benchmark if a slow path is suspected; the behaviours these cases tag are covered by message_processor_v1_0 and validator_v1_0. |
| R15 | `agent/catalog_resolution.yaml` | skip | Capability-based catalog resolution (F-AGT-17 excluded). | Catalog loading and transformation are covered by agent/catalog_provider.yaml and catalog_transformer.yaml. |
| R16 | `agent/renderer_capabilities.yaml` | skip | Reading renderer capabilities (F-AGT-18 excluded). | - |
| R17 | `agent/renderer_function_calls.yaml` | skip | Outbound renderer function calls (F-AGT-61 excluded). | - |
| R18 | `agent/agent_functions.yaml` | skip | Agent functions, RPC dispatch and the callback-based renderer-message processor (F-AGT-41, F-AGT-42, F-AGT-60 excluded; F-AGT-57 and F-AGT-58 use meolli's text formats instead of callbacks). | The reject-all form of F-AGT-11, output validation (F-AGT-63) and the action and error text formats (F-AGT-57, F-AGT-58) are covered by meolli's own check tests. |
| R19 | `agent/renderer_state.yaml` | skip | Agent-side renderer state (F-AGT-37 excluded). | Cross-message surface state is checked by the renderer's processor (message_processor_v1_0) and reported back as errors. |
| R20 | `agent/streamed_answer.yaml` | skip | Streamed answers (F-AGT-40 excluded). | Whole-response parsing is covered by agent/direct_json/response_parser.yaml. |
| R21 | `agent/multi_catalog_formats.yaml` | skip | Multi-catalog inference formats (F-AGT-05 excluded) across direct JSON and Express. | Single-catalog compile and decompile are covered by agent/direct_json/compiler.yaml and decompiler.yaml. |
| R22 | `agent/request_processor.yaml`; actions `create_processor` | skip | The per-request processor and generator facades (F-AGT-15, F-AGT-16 excluded). | Validation of examples at skill generation (F-AGT-49) and of responses against the catalog (F-AGT-09, F-AGT-63) are covered by meolli's skill and check tests, and by agent/direct_json/compiler.yaml. |
| R23 | `agent/request_processor.yaml`; text contains `express` | skip | Express format (F-AGT-21 later). | Direct JSON format creation is covered by the remaining request_processor cases. |
| R24 | `agent/request_processor.yaml`; cases `test_direct_json_create_format_accepts_several_v0_9_catalogs` | skip | Pre-1.0 catalogs. | - |
| R25 | `agent/skill.yaml`; text contains `express` | skip | Express format (F-AGT-21 later). | Skill generation is covered by the direct JSON skill cases. |
| R26 | `agent/skill.yaml`; features `F-AGT-05` | skip | Several catalogs in one skill (F-AGT-05 excluded). | Single-catalog skill generation, including the monolithic skill matching the prompt snippet, is covered by the remaining direct JSON skill cases. |
| R27 | `core/data_model.yaml`; text contains `expect_notified`, `"op": "subscribe"`, `"op": "dispose"`, `"watch":` | skip | Asserts per-path observer notifications, including values delivered to a watched path (F-CORE-40 excluded). | The value semantics these cases also exercise (root replacement, deletion, defensive copies) are asserted by the other data_model cases and by meolli's data model tests; path normalization, by meolli's pointer tests. |
| R28 | `core/data_model.yaml` | run | Data model reads and writes (F-CORE-03, F-CORE-14, F-CORE-18). The suite is labelled v0.9 but the data model API does not depend on the protocol version. | - |
| R29 | `core/data_context.yaml` | run | Relative path resolution (F-CORE-15). Labelled v0.9; path resolution does not depend on the protocol version. | - |
| R30 | `core/multi_catalog.yaml`; cases `test_multi_catalog_function_call_catalog_id_override`, `test_multi_catalog_format_string_index_and_catalog_call_without_default` | skip | Assert the evaluated output of formatDate, formatString, pluralize and @index (F-CORE-19, F-CORE-21, F-CORE-22 later). | Catalog resolution for function calls is asserted by the remaining multi_catalog cases and the message_processor_v1_0 function-call cases. |
| R31 | `core/message_processor_v1_0.yaml`; cases `test_v10_get_renderer_data_model_filters_by_surface_protocol_version`, `test_v10_get_renderer_data_model_excludes_surface_without_default_from_v09` | skip | Declare v1.0 but create a v0.9 surface or request a v0.9 data model; meolli is v1.0 only (F-CORE-07). | Rejection of messages in other versions is asserted by test_unsupported_protocol_version_error in the same suite. |
| R32 | `core/node_resolution.yaml` | skip | Most steps assert exact node callback counts (`emissions`) or node identity (`same_nodes`, `replaced_nodes`, `destroyed`), which only a reactive resolver produces (core/node_resolution.md:61-64; F-CORE-40 and the reactive part of F-CORE-45 excluded). | meolli's snapshot resolver replays (`replay::` tests in crates/a2ui/tests/conformance) run every scenario except the two that need a function action or checks, compare `nodes`, `data`, `events` and `errors` after every step and ignore the reactive assertions; v0.9.1 fixtures and step messages are replayed in their v1.0 form (the v1 basic catalog, `{"@path": p}` for a one-key `{path: p}` at a component property value or an action context value). |
| R33 | `core/error_responses.yaml`; cases `test_error_response_create_surface_incompatible_catalog_version`; pre-1.0 references allowed | run | Expects CATALOG_NOT_FOUND when a v1.0 surface names a v0.9 catalog; meolli never loads pre-1.0 catalogs, which yields the same result. | - |
| R34 | `core/actions.yaml`; text contains `functionCall`, `formatString` | skip | Local function actions or function calls inside action context (F-RND-07, F-CORE-19, F-CORE-28 later). | Event actions are covered by the remaining actions cases; function actions are re-enabled with F-RND-07. |
| R35 | `core/actions.yaml`; cases `test_action_event_with_data_binding`, `test_action_event_with_relative_scope`, `test_action_direct_name_shorthand` | skip | Written in v0.9 forms, the `{path: ...}` binding and the action shorthand without `event`; the reference harness runs cases without a protocolVersion against its v0.9 catalog, and meolli keeps the v1.0 forms only (F-CORE-07, F-CORE-16). | The v1.0 forms, `@path` context bindings in the root scope and in a template scope, are covered by meolli's action dispatch tests in crates/a2ui and the dispatch_time_event_context replay. |
| R36 | `core/actions.yaml` | run | Action dispatch and context resolution (F-CORE-23). | - |
| R37 | `core/functions.yaml` | skip | Basic catalog functions (F-CORE-22 later). | Re-enabled when F-CORE-22 is taken up. |
| R38 | `core/expressions.yaml` | skip | formatString expressions (F-CORE-19 later). | Re-enabled when F-CORE-19 is taken up. |
| R39 | `core/index_function.yaml` | skip | @index (F-CORE-21 later). | Re-enabled when F-CORE-21 is taken up. |
| R40 | `core/validation_result.yaml` | skip | CheckRule results (F-CORE-27 later). | Re-enabled when F-CORE-27 is taken up. |
| R41 | `core/rpc_functions.yaml` | skip | Renderer function execution and RPC safeguards (F-CORE-05 refusal only; F-CORE-39 excluded). | The refusal form of F-CORE-05 and F-CORE-25 (every well-formed call answered with INVALID_FUNCTION_CALL; a call without catalogId rejected with no response) is covered by meolli's processor tests. |
| R42 | `core/agent_function_routing.yaml` | skip | Routing function calls to agent functions (F-CORE-24, F-CORE-29 excluded). | Nothing to cover: meolli never routes calls to the agent. |
| R43 | `core/agent_to_renderer.yaml` | skip | Compares a schema generated from SDK models with the published one; meolli embeds the published schemas (F-CORE-44) instead of generating them. | Envelope validation against the published schema is asserted by validator_v1_0 and message_processor_v1_0. |
| R44 | `core/common_types.yaml`; actions `common_types_schema` | skip | Schema generated from SDK models; meolli embeds the published schemas (F-CORE-44). | The rules these types enforce are asserted by the validate_common_type cases. |
| R45 | `core/catalog.yaml`; text contains `matchesBuiltinCatalog`, `builtinCatalog` | skip | Compares with an SDK-built-in basic catalog; meolli has none and loads the published document (F-CORE-35). | Loading the published basic catalog is asserted by the remaining from_json and round_trip cases. |
| R46 | `core/catalog.yaml`; actions `validation_schema` | skip | Compares a bundled validation schema with golden files whose shape upstream allows to diverge per SDK. | Validation behaviour is asserted by validator_v1_0 and message_processor_v1_0. |
| R47 | `core/catalog.yaml`; actions `derive` | skip | Catalog derivation is not in scope; meolli prunes with catalog transformers (F-AGT-02). | Pruning is asserted by agent/catalog_transformer.yaml. |
| R48 | `core/message_processor_v1_0.yaml`; actions `get_renderer_capabilities` | skip | Renderer capabilities (F-CORE-31 excluded). | Nothing to cover: capabilities are not produced. |
| R49 | `core/message_processor_v0_8.yaml` | skip | Pre-1.0 protocol. | The v1.0 counterparts (message_processor_v1_0, validator_v1_0) cover the same behaviours for v1.0. |
| R50 | `core/message_processor_v0_9.yaml` | skip | Pre-1.0 protocol. | The v1.0 counterparts (message_processor_v1_0, validator_v1_0) cover the same behaviours for v1.0. |
| R51 | `core/validator_v0_8.yaml` | skip | Pre-1.0 protocol. | The v1.0 counterparts (message_processor_v1_0, validator_v1_0) cover the same behaviours for v1.0. |
| R52 | `core/validator_v0_9.yaml` | skip | Pre-1.0 protocol. | The v1.0 counterparts (message_processor_v1_0, validator_v1_0) cover the same behaviours for v1.0. |
| R53 | `agent/**`; features `F-AGT-05` | skip | Several catalogs in one prompt (F-AGT-05 excluded). | Single-catalog prompt generation is covered by the remaining agent/direct_json/prompt_generator.yaml cases. |
| R54 | `agent/experimental/**` | skip | The catalog inspector is an experimental API for listing a catalog's properties by kind; meolli's prompts carry the catalog schema itself. | - |
| R55 | `core/url_security_policy.yaml` | skip | A proposal no official SDK claims yet (F-CORE-47 excluded). | - |
| R56 | `core/**`; features `F-CORE-46` | skip | Validation rules for one call (F-CORE-46 excluded). | The strict and relaxed rules themselves are covered by the remaining validator_v1_0 and message_processor_v1_0 cases, which set them per processor. |
| R57 | `core/**`; features `F-CORE-21`; calls validation-only; allowed tags `F-CORE-21` | run | Validates the shape of an @index call; evaluating @index stays later (F-CORE-21). | - |
| R58 | `**`; versions `0.8`, `0.9`, `0.9.1` | skip | Pre-1.0 protocol (F-CORE-07 keeps v1.0 only). | v1.0 cases in the same suites cover the behaviour for v1.0. |
| R59 | `core/*.yaml`; calls validation-only | run | v1.0 core behaviour in scope (composition, data deletion, pointers, error responses, reserved keys, validation, processing, catalogs, common types, multi-catalog resolution). | - |
| R60 | `agent/catalog_provider.yaml`; calls validation-only; intended absence `test_file_system_provider_missing_file` | run | Catalog providers (F-AGT-13), including the intended-absence case. | - |
| R61 | `agent/catalog_transformer.yaml`; calls validation-only | run | Catalog transformers (F-AGT-01 to F-AGT-03). | - |
| R62 | `agent/direct_json/*.yaml`; calls validation-only | run | Direct JSON format (F-AGT-19, F-AGT-07, F-AGT-44, F-AGT-50). | - |
| R63 | `agent/skill.yaml` | run | Skill documents with the direct JSON format and export (F-AGT-06). | - |
| R64 | `agent/request_processor.yaml`; calls validation-only | run | Direct JSON format creation (F-AGT-12, F-AGT-14). | - |

## What the run cases need from the harness

The harness implements these actions, with the run-case count for each (from the cross-check output below): `process_messages`, `validate`, `data_model`, `resolve_path`, `dispatch_action`, `from_json`, `round_trip`, `select_catalog`, `get_renderer_data_model` and `validate_common_type` on the core side; `compile`, `decompile`, `unwrap`, `wrap`, `has_format_content`, `parse_response`, `generate_prompt_snippet`, `create_format`, `provide_catalog`, `transform_catalog`, `skill_set`, `export_to_directory` and `monolithic_skill_equals_prompt_snippet` on the agent side. The case formats are defined in the suite headers and `conformance/conformance_harness_implementation_guide.md`.

No `resolve_nodes` case runs: most steps of the `node_resolution` suite assert callback counts or node identity, which a snapshot resolver does not produce. meolli's snapshot resolver replays instead run 32 of its 34 scenarios and check the node tree, the data, the events and the reported errors after every step. `function_action_without_event` (a function action, F-RND-07) and `reactive_check_props_on_node` (checks, F-CORE-27) are left out; in `direct_data_binding_and_function_call_schemas` the `@index` property is expected to be an unevaluated read-only binding with value `null` (F-CORE-21).

## Tests meolli owns because of skips

The follow-ups above name these meolli test sets. They are planned in [roadmap.md](../roadmap.md):

- golden render tests (Discord JSON for each component and for the adapter scenarios: tree order, single-message surface, progressive arrival, two-way binding, actions, fallbacks, alt text, markdown passthrough);
- snapshot resolver replays of the `node_resolution` scenarios (all but the two that need a function action or checks, v0.9.1 fixtures in their v1.0 form) that check the node tree after every step;
- action dispatch tests for `@path` context bindings in the root and in a template scope, which the v0.9-form action cases skipped by R35 cover upstream;
- data model tests for value semantics in cases skipped for notification assertions;
- processor tests for the refusal form of `callRendererFunction`;
- check tests for the reject-all form of agent-callable functions, output validation, and the action and error text formats;
- skill generation tests for example validation.

## Fixtures

Run cases use fixtures as follows (from the cross-check output): 148 reference files that exist in the pinned checkout (including catalogs listed under `catalogPaths`), 1 relies on an intended absence (`agent/catalog_provider.yaml::test_file_system_provider_missing_file`), and 288 need no external file.

Whether the harness reads the pinned checkout in place or vendors the needed files into the repository is a project setup decision. Vendoring copies Apache-2.0 material, which brings the license's notice and attribution conditions; the setup plan records how they are met. If files are vendored, the intended-absence path must stay absent.

## Cross-check

One read-only command loads the rules from [conformance-rules.yaml](conformance-rules.yaml), checks that the table in [Rules](#rules) matches them, reads the decision rows from [core.md](core.md), [agent.md](agent.md) and [renderer.md](../discord/renderer.md), applies the rules to every case in the corpora, and reports unmatched cases, duplicate case keys, unused rules, listed case IDs that do not exist, run cases that tag a deferred or excluded feature, skipped cases that tag an included feature without a follow-up, fixture status of run cases, and the harness actions they need. Run from the repository root with the pinned A2UI checkout and the `docs` directory as arguments (needs PyYAML).

```sh
python3 docs/checks/conformance.py /path/to/a2ui docs
```

Output at the pinned commit:

```text
suites=73 cases=2155 run=437 skip=1718 unmatched=0 duplicate_keys=0
rules=64 table_rows=64 table_mismatch=[]
unused_rules=[] unknown_listed_cases=[]
run_cases_with_function_calls=155 (validation only, per rule)
run_case_conflicts=0 skipped_include_without_followup=0
run_case_fixtures={'file': 148, 'intended_absence': 1, 'none': 288} intended_absence=['agent/catalog_provider.yaml::test_file_system_provider_missing_file']
harness_actions_for_run_cases={"agent:compile": 39, "agent:create_format": 5, "agent:decompile": 11, "agent:export_to_directory": 4, "agent:generate_prompt_snippet": 12, "agent:has_format_content": 4, "agent:monolithic_skill_equals_prompt_snippet": 1, "agent:parse_response": 6, "agent:provide_catalog": 9, "agent:skill_set": 1, "agent:transform_catalog": 15, "agent:unwrap": 22, "agent:wrap": 4, "core:data_model": 31, "core:dispatch_action": 10, "core:from_json": 38, "core:get_renderer_data_model": 1, "core:process_messages": 92, "core:resolve_path": 11, "core:round_trip": 5, "core:select_catalog": 6, "core:validate": 97, "core:validate_common_type": 13}
```
