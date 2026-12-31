# Discord catalog scope

How meolli defines the Discord components reference as one A2UI v1.0 catalog, field by field, against the pinned Discord documentation source (see [the source baseline](../README.md#source-baseline)). Line numbers refer to `developers/components/reference.mdx` in https://github.com/discord/discord-api-docs at commit `5d4d536` (published at https://docs.discord.com/developers/components/reference) unless another file is named; other Discord paths are relative to that repository's `developers/` directory.

## Summary

- **One catalog** with catalog ID `urn:meolli:catalog:discord:v1`. It defines all 24 Discord component types plus components that are not Discord types: `Message`, the root of a surface; `Modal`, a popup opened from a button or a menu item; `WebView`, an app opened in a browser from one; `CollapsibleItem`, one item of a `Collapsible`; and `Show` and `Pages`, which choose what a message shows.
- **One surface is one Discord message.** The surface's `root` is a `Message`; its children are the message's top-level components. A `Modal` sits where its trigger, a button or menu item, appears and is sent as an interaction response when that is clicked.
- **Agents never set Discord plumbing.** `type`, `id` and `custom_id` are assigned by the renderer. Selection and input state lives in the data model through bindings, not in per-option `default` flags.
- **Two layers of validation.** The core checks the A2UI schema and the type-level nesting rules (`allowedParents`, `allowedChildren`). A Discord check run on the resolved candidate tree before commit enforces slot rules and Discord's counts and lengths. Both report A2UI `error` messages, so an agent fixes either kind the same way.
- **Support scope.** Every type and field is decided below. The bytes a `File` shows are uploaded from a copy the session attached ([renderer.md](renderer.md#files)). The display names in select `resolved` data are left out.

## Components

| Catalog component | Discord type | Used in | Allowed parents | Allowed children | Rendering |
|---|---|---|---|---|---|
| `Message` | none (message body) | message | `Surface` | `ActionRow`, `Section`, `TextDisplay`, `MediaGallery`, `File`, `Separator`, `Container`, `Collapsible`, `Show`, `Pages` | Include |
| `Modal` | none (interaction callback type 9, `developers/interactions/receiving-and-responding.mdx:317-323`) | message (trigger) and modal (content) | `ActionRow`, `Section`, `OverflowMenu`, `Show` | `Button`, `MenuActionItem`, `Label`, `TextDisplay` | Include |
| `WebView` | none (meolli's own) | message (trigger) | `ActionRow`, `Section`, `OverflowMenu`, `Show` | `Button`, `MenuActionItem` | Its trigger; the app opens in a browser ([web-view.md](web-view.md)) |
| `ActionRow` | 1 | message | `Message`, `Container`, `CollapsibleItem`, `Show`, `Pages` | `Button`, `OverflowMenu`, `Modal`, `WebView`, `StringSelect`, `UserSelect`, `RoleSelect`, `MentionableSelect`, `ChannelSelect`, `Show` | Include |
| `Button` | 2 | message | `ActionRow`, `Section`, `Modal`, `WebView`, `Show` | none | Include |
| `StringSelect` | 3 | message, modal | `ActionRow`, `Label`, `Show` | none | Include |
| `TextInput` | 4 | modal | `Label` | none | Include |
| `UserSelect` | 5 | message, modal | `ActionRow`, `Label`, `Show` | none | Include |
| `RoleSelect` | 6 | message, modal | `ActionRow`, `Label`, `Show` | none | Include |
| `MentionableSelect` | 7 | message, modal | `ActionRow`, `Label`, `Show` | none | Include |
| `ChannelSelect` | 8 | message, modal | `ActionRow`, `Label`, `Show` | none | Include |
| `Section` | 9 | message | `Message`, `Container`, `CollapsibleItem`, `Show`, `Pages` | `TextDisplay`, `Button`, `Thumbnail`, `Modal`, `WebView`, `OverflowMenu`, `Show` | Include |
| `TextDisplay` | 10 | message, modal | `Message`, `Container`, `CollapsibleItem`, `Section`, `Modal`, `Show`, `Pages` | none | Include |
| `Thumbnail` | 11 | message | `Section` | none | Include |
| `MediaGallery` | 12 | message | `Message`, `Container`, `CollapsibleItem`, `Show`, `Pages` | none | Include |
| `File` | 13 | message | `Message`, `Container`, `CollapsibleItem`, `Show`, `Pages` | none | Include |
| `Separator` | 14 | message | `Message`, `Container`, `CollapsibleItem`, `Show`, `Pages` | none | Include |
| `Container` | 17 | message | `Message`, `Show`, `Pages` | `ActionRow`, `TextDisplay`, `Section`, `MediaGallery`, `Separator`, `File`, `Collapsible`, `Show`, `Pages` | Include |
| `Label` | 18 | modal | `Modal` | `TextInput`, `StringSelect`, `UserSelect`, `RoleSelect`, `MentionableSelect`, `ChannelSelect`, `FileUpload`, `RadioGroup`, `CheckboxGroup`, `Checkbox`, `ColorPicker` | Include |
| `FileUpload` | 19 | modal | `Label` | none | Include |
| `RadioGroup` | 21 | modal | `Label` | none | Include |
| `CheckboxGroup` | 22 | modal | `Label` | none | Include |
| `Checkbox` | 23 | modal | `Label` | none | Include |
| `Collapsible` | 24 | message | `Message`, `Container`, `Show`, `Pages` | `CollapsibleItem`, `Show` | Include |
| `CollapsibleItem` | none (an entry of `items`) | message | `Collapsible`, `Show` | `ActionRow`, `Section`, `TextDisplay`, `MediaGallery`, `File`, `Separator`, `Show`, `Pages` | Include |
| `OverflowMenu` | 25 | message | `ActionRow`, `Section`, `Show` | `MenuActionItem`, `Modal`, `WebView`, `Show` | Include |
| `MenuActionItem` | 26 | message | `OverflowMenu`, `Modal`, `WebView`, `Show` | none | Include |
| `ColorPicker` | 28 | modal | `Label` | none | Include |
| `Show` | none (meolli's own) | message | `Message`, `Container`, `ActionRow`, `Section`, `Collapsible`, `CollapsibleItem`, `OverflowMenu`, `Show`, `Pages` | `ActionRow`, `Section`, `TextDisplay`, `MediaGallery`, `File`, `Separator`, `Container`, `Collapsible`, `CollapsibleItem`, `Button`, `OverflowMenu`, `MenuActionItem`, `Modal`, `WebView`, `StringSelect`, `UserSelect`, `RoleSelect`, `MentionableSelect`, `ChannelSelect`, `Show`, `Pages` | What it shows takes its place |
| `Pages` | none (meolli's own) | message | `Message`, `Container`, `CollapsibleItem`, `Show` | `ActionRow`, `Section`, `TextDisplay`, `MediaGallery`, `File`, `Separator`, `Container`, `Collapsible`, `Show` | What it shows takes its place |

The allowed parent and child lists follow the reference's child-component tables: Action Row (line 115), Section (lines 1522-1536), Container (line 1958), Label (line 2146), and the usage column of the component type table (lines 41-67). Types 15, 16, 20 and 27 do not appear in the pinned reference and are out of scope.

## Input values and actions

Every input binds its current value to the data model through a `value` property that must be a data binding (`{"@path": ...}`). The renderer reads it to set Discord defaults (`default`, `default_values`, prefilled `value`) and writes user input back to it (F-CORE-17 in [core.md](../a2ui/core.md)).

| Component | `value` type | Written when |
|---|---|---|
| `StringSelect`, `UserSelect`, `RoleSelect`, `ChannelSelect` | string array (snowflakes as strings for entity selects) | the select changes in a message, or the modal is submitted |
| `MentionableSelect` | array of `{id, type}` with `type` `user` or `role` | as above |
| `TextInput` | string | modal submit |
| `RadioGroup` | string or null | modal submit |
| `CheckboxGroup` | string array | modal submit |
| `Checkbox` | boolean | modal submit |
| `ColorPicker` | integer from 0 to 16777215, or null | modal submit |
| `FileUpload` | array of `{id, filename, url, contentType, size}` from the submission's `resolved.attachments`; `contentType` is null when Discord omits it, and IDs not present in `resolved.attachments` are rejected | modal submit |

Actions use the A2UI `Action` type (`common_types.json#/$defs/Action`):

- `Button.action` and `MenuActionItem.action`: an `event`, dispatched on click, or a `functionCall` of [`setValue`](#controls-that-need-no-answer). Required unless the button or item is a link or a `Modal.trigger`, which opens its modal instead.
- `Button.pressed` (optional, only with an `event`): a data binding to which a press writes the event's `name`, before the action reads its context.
- Select `action` (optional): dispatched after the new selection is written. A select inside a modal has no action of its own: the submit is one interaction, and `Modal.action`, whose context can read every input, reports it.
- `Modal.action` (required): dispatched after all submitted values are written, so its context can read them.

## Controls that need no answer

A press normally becomes an action the agent answers with an update. Three parts of the catalog let a person change what the message shows without it. They are meolli's own and leave nothing of themselves in the Discord message.

- `setValue`: `Button.action` or `MenuActionItem.action` may be `{"functionCall": {"@call": "setValue", "args": {"path": ..., "value": ...}}}`. A press writes `value` at `path` in the data model and Discord gets the new version of the message as the answer to the press. A relative `path` and a binding in `value` are read in the data scope of the control, so a button in a list item can write its own item. The agent is not told; it finds the values in the `context` of a later action or in the data model it sent with. No other function can be called, and `value` cannot hold a call.
- `Show`: its children take its place while `value` and `matches` have an entry in common. Both are compared as lists, a single value being a list of one, so the bound value of a select works as it is. Only `matches` can be empty: while it resolves to null, an empty text or an empty list, `whenEmpty` decides (`false` and `0` are values): `show` (the default) for a filter with nothing selected, `hide` for the details of a selected item. Without `matches` the children always show.
- `Pages`: the direct children that show something, `pageSize` (5) at a time, from the page that `page` is bound to, counted from 1. A `Show` with several children is one of them. For a page past the end the last one is shown, and the number in the data model stays until a button writes another; anything but a number is refused. While there is more than one page, a row with `◀`, `2 / 3` and `▶` follows them; its buttons write the page number the way `setValue` does.

What they hold must be allowed in the component that shows it: a `TextDisplay` in a `Show` in an `ActionRow` is refused, shown or not. A container, row or other component whose children are all hidden is left out with them, and a `Message` must always show something.

Everything is checked before commit, hidden or not, except for the limits of a whole message, which depend on what is shown together: the 40 components and 4000 characters are checked for the message as it is and for each page of each `Pages` with the rest unchanged. When another press makes a message too big, the person reads that the input could not be applied, the message stays, and the agent receives the error.

A question should show its answer the moment somebody presses. `Button.pressed` does that together with telling the agent: the press writes the name of the button's event at the bound path, Discord gets the new version as the answer to the press, and the action goes out. A `Show` around the buttons whose `matches` is that path hides them once it holds an answer, and one `Show` per answer with `whenEmpty` `hide` says what was chosen. Nobody can press a second time, because the buttons are gone and a press on the old version writes and sends nothing.

These controls work while the session is busy, and after it ended until somebody presses a control that needs it.

## Slot rules and Discord limits

The core's composition check works per component type: `allowedChildren` lists every type allowed in any child slot of a container. The pinned spec and conformance suites define no per-slot constraints (no conformance case places `allowedChildren` or `allowedParents` inside a property schema). Rules that depend on which slot a child sits in, and every count and length limit, are enforced by the Discord check.

The Discord check runs on the resolved candidate tree, after template expansion, inside the same atomic step as the core's validation: a message that would break a rule is rejected whole and the surface keeps its last valid state. This needs a hook in the core that runs before commit (recorded in [renderer.md](renderer.md)).

Slot rules:

- `Section.children`: 1-3 `TextDisplay` (line 1522). `Section.accessory`: exactly one `Button`, `Thumbnail`, `OverflowMenu`, `Modal` or `WebView` (lines 1529-1536).
- `ActionRow.children`: 1-5 `Button`, `OverflowMenu`, `Modal` or `WebView` (the last two render their trigger button), or exactly one select (line 112).
- `Collapsible.children`: 1-10 `CollapsibleItem`s, each with at least one child (lines 2052, 2062).
- `OverflowMenu.children`: 1-8 `MenuActionItem`s, or `Modal`s and `WebView`s whose trigger is one (line 2651).
- `Modal.trigger`: one non-link `Button` with no `action`, or in an `OverflowMenu` one such `MenuActionItem`. `Modal.content`: 1-5 `Label` or `TextDisplay` (`developers/interactions/receiving-and-responding.mdx:323`).
- `WebView.trigger`: as `Modal.trigger`. `WebView.app`: the address of an attached file whose name ends in `.html` ([renderer.md](renderer.md#files)). `WebView.inputs`: each name once, no `min` above its `max`, and an `answered` data path as soon as one input needs no confirmation.
- `Label.child`: exactly one input.
- `Message.children`: at least one emitted component. A Components V2 message may carry only `components` and needs at least one field (`resources/message.mdx:1135`, `1137`), and its first component carries the send marker ([connection.md](connection.md#idempotent-sends)).
- Context rules: `disabled` and `action` are rejected on selects inside a modal; `required` is ignored on selects in a message.
- Minimums: `minValues: 0` on a select, `FileUpload` or `CheckboxGroup` requires `required: false` (reference.mdx:313, 2241, 2457), and `minValues` may not exceed `maxValues`. For entity selects, a non-empty bound selection must have between `minValues` and `maxValues` entries, because Discord's range applies to the `default_values` array (reference.mdx:618); an empty selection sends no `default_values`.
- Forwarding uploads: a `FileUpload`'s bound path must be read by its `Modal.action` context or the surface must set `sendDataModel`; otherwise the uploaded files could never reach the agent.
- Bound values: a value bound to an input must have the type in [Input values and actions](#input-values-and-actions) (or be absent, meaning nothing selected); a default that names an option not in `options`, or a mistyped value, is a `VALIDATION_FAILED` at the property's binding.
- Dynamic values: every dynamic value the renderer reads must resolve to its type. A `DynamicString` takes any value but `null` as text ([core.md](../a2ui/core.md), F-CORE-45), and its length and URL are checked after that; `TextDisplay.content`, `Thumbnail.url`, `Label.label`, `Modal.title` and a link button's `url` must not resolve to `null`; a bound `options` or `items` array must hold objects of the catalog's item shape, with the same fields and types as the literal form. Without this rule the renderer would leave a field out and Discord would refuse the message.

Count and length limits (line numbers in the field table below):

- At most 40 components per message (line 18), counted for what the message shows. Nested components count: the reference counts what is inside a Collapsible and each Menu Action Item (lines 2039, 2638), so meolli counts every Discord component it emits, rows and containers included. `CollapsibleItem`s and the groups of a menu are not Discord components and do not count; the row that `Pages` adds counts 4. A `Modal` or `WebView` counts as its trigger in the message; a modal's content is counted against the modal. Discord took 40 and refused 41 for plain texts, a Collapsible with two items, a menu with two groups, and sections in a container, each counted this way (observed on 2026-12-24).
- Text Display content: at most 4000 characters in total per message and per modal (line 1599).
- Field lengths and item counts as listed per field: button label 80, link URL 512, select placeholder 150, select options 1-25, option label, value and description 100, text input length 0-4000, text input placeholder 100, label 45, label description 100, gallery items 1-10, alt text 1024, radio options 2-10, checkbox options 1-10, collapsible items 1-10 with label and description 100, menu items 1-8 with label and group 80, description 100 and link URL 512, file upload 0-10, file upload file type filters at most 10 (reference.mdx:2239), modal title 45, web view title 80 (meolli's own limit). A required label or title must not be empty.
- `custom_id` (1-100 characters) is generated by the renderer, which keeps it within the limit; it is not an agent-facing rule.

## Error reporting

Both validation layers report through the A2UI `error` message (F-CORE-26 in [core.md](../a2ui/core.md)), with `path` pointing into the message that was rejected, in the form the conformance suites use (`conformance/core/composition_constraints.yaml`):

| Problem | Layer | `code` | `path` |
|---|---|---|---|
| Property does not match the component schema | core | `VALIDATION_FAILED` | the property, e.g. `/components/3/label` |
| Component under a type it does not allow as parent | core | `UNALLOWED_PARENT` | the child entry, e.g. `/components/5` |
| Container holds a type it does not allow as child | core | `UNALLOWED_CHILD` | the slot entry, e.g. `/components/2/children/0` |
| Duplicate surface, missing root, dangling or orphan reference | core | `INTEGRITY_ERROR` or `VALIDATION_FAILED` per [core.md](../a2ui/core.md) | as the core defines |
| Slot rule, count or length limit | Discord check | `VALIDATION_FAILED` | the component or property that introduces the excess, never below a data binding (a bound `items` entry is reported at `items`); a component the message does not hold is named through its nearest ancestor in the message, at the property it is reached through, else `/components`; a message-wide limit at the component that first passes it; for a limit reached through data, the `updateDataModel` value that caused it (`/value`, also for a person's input) |

When a placement breaks both the child's `allowedParents` and the parent's `allowedChildren`, the pinned sources do not say which code comes first. meolli checks the child's `allowedParents` first and reports `UNALLOWED_PARENT`. In this catalog every container lists its children and every child lists its parents, so a misplaced component always breaks both rules and is reported as `UNALLOWED_PARENT`; `UNALLOWED_CHILD` is still produced by the core for catalogs without `allowedParents`, as the conformance suites test.

## Catalog rules this catalog must meet

The catalog document is checked against `specification/v1_0/json/catalog_definition.json` and the spec's catalog rules (SP is `specification/v1_0/docs/a2ui_protocol.md` in the A2UI checkout):

- `catalogId` is required and equals `$id` (SP:545-550); `protocolVersion` is `"1.0"` (F-CORE-08).
- Root keys are limited to the allowed set (SP:649-662).
- Each component's `component` property is a `const` equal to its map key (SP:610-622), and no component is named `Surface` (the `propertyNames` rule in `catalog_definition.json`).
- External `$ref` targets only `common_types.json` definitions (SP:591-609); component-local shapes (emoji, select options, gallery items) are written inline.
- Component definitions do not use top-level `anyOf` or `oneOf` (`ComponentDefinition` in `catalog_definition.json`).
- Names are UAX #31 identifiers (SP:554-565), which is why catalog properties use `minValues`, `accentColor` and similar instead of Discord's snake case.

The machine-checked examples below cover the schema rules. The `const` discriminator and root-key rules are checked by the same command; the `$ref` allow-list and the UAX #31 names are checked by reading the excerpt and are re-checked by the core's catalog loader when it exists.

## Examples

The examples are machine-checked by the command in [Cross-check](#cross-check). Each block is marked with an `example:` comment, and each payload with an `expect:` comment giving the expected result; the command fails when a result differs.

### Catalog excerpt

The catalog definition for the components the payload examples use. The full catalog is [crates/discord-render/catalog/discord.json](../../crates/discord-render/catalog/discord.json); each component here must equal its definition there, apart from `description` and `title`, which the cross-check confirms. As the spec requires (SP:581-591), `anyComponent` and `anyFunction` sit in the root `$defs`; `anyFunction` lists `setValue`, the only function of the catalog; the catalog-less `@index` call shape remains valid in values.

<!-- example: catalog -->
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:meolli:catalog:discord:v1",
  "catalogId": "urn:meolli:catalog:discord:v1",
  "protocolVersion": "1.0",
  "title": "meolli Discord catalog",
  "instructions": "One surface is one Discord message. The root component is a Message.",
  "$defs": {
    "anyComponent": {
      "oneOf": [
        {"$ref": "#/components/Message"},
        {"$ref": "#/components/Container"},
        {"$ref": "#/components/TextDisplay"},
        {"$ref": "#/components/ActionRow"},
        {"$ref": "#/components/Button"},
        {"$ref": "#/components/Modal"},
        {"$ref": "#/components/Label"},
        {"$ref": "#/components/TextInput"}
      ]
    },
    "anyFunction": {"oneOf": [{"$ref": "#/functions/setValue"}]}
  },
  "components": {
    "Message": {
      "type": "object",
      "allowedParents": ["Surface"],
      "allowedChildren": ["ActionRow", "Section", "TextDisplay", "MediaGallery", "File", "Separator", "Container", "Collapsible", "Show", "Pages"],
      "properties": {"component": {"const": "Message"}, "children": {"$ref": "common_types.json#/$defs/ChildList"}},
      "required": ["component", "children"]
    },
    "Container": {
      "type": "object",
      "allowedParents": ["Message", "Show", "Pages"],
      "allowedChildren": ["ActionRow", "TextDisplay", "Section", "MediaGallery", "Separator", "File", "Collapsible", "Show", "Pages"],
      "properties": {
        "component": {"const": "Container"},
        "children": {"$ref": "common_types.json#/$defs/ChildList"},
        "accentColor": {"type": "integer", "minimum": 0, "maximum": 16777215},
        "spoiler": {"type": "boolean"}
      },
      "required": ["component", "children"]
    },
    "TextDisplay": {
      "type": "object",
      "allowedParents": ["Message", "Container", "CollapsibleItem", "Section", "Modal", "Show", "Pages"],
      "properties": {"component": {"const": "TextDisplay"}, "content": {"$ref": "common_types.json#/$defs/DynamicString"}},
      "required": ["component", "content"]
    },
    "ActionRow": {
      "type": "object",
      "allowedParents": ["Message", "Container", "CollapsibleItem", "Show", "Pages"],
      "allowedChildren": ["Button", "OverflowMenu", "Modal", "WebView", "StringSelect", "UserSelect", "RoleSelect", "MentionableSelect", "ChannelSelect", "Show"],
      "properties": {"component": {"const": "ActionRow"}, "children": {"$ref": "common_types.json#/$defs/ChildList"}},
      "required": ["component", "children"]
    },
    "Button": {
      "type": "object",
      "allowedParents": ["ActionRow", "Section", "Modal", "WebView", "Show"],
      "properties": {
        "component": {"const": "Button"},
        "label": {"$ref": "common_types.json#/$defs/DynamicString"},
        "style": {"enum": ["primary", "secondary", "success", "danger", "link"], "default": "secondary"},
        "url": {"$ref": "common_types.json#/$defs/DynamicString"},
        "disabled": {"$ref": "common_types.json#/$defs/DynamicBoolean"},
        "emoji": {
          "type": "object",
          "properties": {"id": {"type": "string"}, "name": {"type": "string"}, "animated": {"type": "boolean"}},
          "additionalProperties": false
        },
        "action": {"allOf": [{"$ref": "common_types.json#/$defs/Action"}, {"properties": {"functionCall": {"properties": {"@call": {"const": "setValue"}}}}}]},
        "pressed": {"$ref": "common_types.json#/$defs/DataBinding"}
      },
      "required": ["component"]
    },
    "Modal": {
      "type": "object",
      "allowedParents": ["ActionRow", "Section", "OverflowMenu", "Show"],
      "allowedChildren": ["Button", "MenuActionItem", "Label", "TextDisplay"],
      "properties": {
        "component": {"const": "Modal"},
        "title": {"$ref": "common_types.json#/$defs/DynamicString"},
        "trigger": {"$ref": "common_types.json#/$defs/Child"},
        "content": {"$ref": "common_types.json#/$defs/ChildList"},
        "action": {"allOf": [{"$ref": "common_types.json#/$defs/Action"}, {"required": ["event"]}]}
      },
      "required": ["component", "title", "trigger", "content", "action"]
    },
    "Label": {
      "type": "object",
      "allowedParents": ["Modal"],
      "allowedChildren": ["TextInput", "StringSelect", "UserSelect", "RoleSelect", "MentionableSelect", "ChannelSelect", "FileUpload", "RadioGroup", "CheckboxGroup", "Checkbox", "ColorPicker"],
      "properties": {
        "component": {"const": "Label"},
        "label": {"$ref": "common_types.json#/$defs/DynamicString"},
        "description": {"$ref": "common_types.json#/$defs/DynamicString"},
        "child": {"$ref": "common_types.json#/$defs/Child"}
      },
      "required": ["component", "label", "child"]
    },
    "TextInput": {
      "type": "object",
      "allowedParents": ["Label"],
      "properties": {
        "component": {"const": "TextInput"},
        "style": {"enum": ["short", "paragraph"], "default": "short"},
        "minLength": {"type": "integer", "minimum": 0, "maximum": 4000},
        "maxLength": {"type": "integer", "minimum": 1, "maximum": 4000},
        "required": {"type": "boolean"},
        "placeholder": {"$ref": "common_types.json#/$defs/DynamicString"},
        "value": {"$ref": "common_types.json#/$defs/DataBinding"}
      },
      "required": ["component", "value"]
    }
  },
  "functions": {
    "setValue": {
      "type": "object",
      "returnType": "void",
      "allowedCallers": "rendererOnly",
      "properties": {
        "@call": {"const": "setValue"},
        "args": {
          "type": "object",
          "properties": {"path": {"type": "string"}, "value": {"$ref": "common_types.json#/$defs/DynamicValue"}},
          "required": ["path", "value"],
          "unevaluatedProperties": false
        }
      },
      "required": ["@call", "args"]
    }
  }
}
```

### Valid message with a modal

A deploy approval: a container with bound text, an approve button, and a reject button that opens a modal asking for a reason. Expected: accepted by the core and the Discord check; renders 5 message components (container, text display, action row, two buttons) and a modal with 2 components.

<!-- example: valid -->
<!-- expect: valid accepted -->
```json
{
  "version": "1.0",
  "createSurface": {
    "surfaceId": "deploy-approval-1",
    "catalogId": "urn:meolli:catalog:discord:v1",
    "sendDataModel": true,
    "dataModel": {"summary": "Deploy **api v2.3** to production?", "reason": ""},
    "components": [
      {"id": "root", "component": "Message", "children": ["card"]},
      {"id": "card", "component": "Container", "accentColor": 5793266, "children": ["summary", "actions"]},
      {"id": "summary", "component": "TextDisplay", "content": {"@path": "/summary"}},
      {"id": "actions", "component": "ActionRow", "children": ["approve", "rejectModal"]},
      {"id": "approve", "component": "Button", "label": "Approve", "style": "success", "action": {"event": {"name": "approve"}}},
      {"id": "rejectModal", "component": "Modal", "title": "Reject deploy", "trigger": "reject", "content": ["reasonLabel"],
       "action": {"event": {"name": "reject", "context": {"reason": {"@path": "/reason"}}}}},
      {"id": "reject", "component": "Button", "label": "Reject", "style": "danger"},
      {"id": "reasonLabel", "component": "Label", "label": "Reason", "child": "reasonInput"},
      {"id": "reasonInput", "component": "TextInput", "style": "paragraph", "required": true, "value": {"@path": "/reason"}}
    ]
  }
}
```

### Invalid parent

A text input placed directly in a message. It breaks both `TextInput.allowedParents` and `Message.allowedChildren`. Expected: schema-valid, rejected by the core with `UNALLOWED_PARENT` at `/components/1` (the child is checked first, see [Error reporting](#error-reporting)); the surface is not created.

<!-- example: invalid-parent -->
<!-- expect: invalid-parent UNALLOWED_PARENT /components/1 -->
```json
{
  "version": "1.0",
  "createSurface": {
    "surfaceId": "bad-parent-1",
    "catalogId": "urn:meolli:catalog:discord:v1",
    "components": [
      {"id": "root", "component": "Message", "children": ["name"]},
      {"id": "name", "component": "TextInput", "value": {"@path": "/name"}}
    ]
  }
}
```

### Over the action row limit

Six buttons in one action row. Expected: schema-valid and composition-valid, rejected by the Discord check with `VALIDATION_FAILED` at `/components/1/children` because an action row holds at most 5 buttons (line 112); the surface is not created.

<!-- example: over-limit -->
<!-- expect: over-limit VALIDATION_FAILED /components/1/children -->
```json
{
  "version": "1.0",
  "createSurface": {
    "surfaceId": "too-many-buttons-1",
    "catalogId": "urn:meolli:catalog:discord:v1",
    "components": [
      {"id": "root", "component": "Message", "children": ["row"]},
      {"id": "row", "component": "ActionRow", "children": ["b1", "b2", "b3", "b4", "b5", "b6"]},
      {"id": "b1", "component": "Button", "label": "1", "action": {"event": {"name": "pick", "context": {"n": 1}}}},
      {"id": "b2", "component": "Button", "label": "2", "action": {"event": {"name": "pick", "context": {"n": 2}}}},
      {"id": "b3", "component": "Button", "label": "3", "action": {"event": {"name": "pick", "context": {"n": 3}}}},
      {"id": "b4", "component": "Button", "label": "4", "action": {"event": {"name": "pick", "context": {"n": 4}}}},
      {"id": "b5", "component": "Button", "label": "5", "action": {"event": {"name": "pick", "context": {"n": 5}}}},
      {"id": "b6", "component": "Button", "label": "6", "action": {"event": {"name": "pick", "context": {"n": 6}}}}
    ]
  }
}
```

### Every rendered component

A message that uses each rendered component type once or more while keeping every slot rule: a container with a section and thumbnail, a gallery, a separator, a collapsible and a row holding a button, two modals and an overflow menu, and one row per select. Expected: accepted by the core and the Discord check.

<!-- example: every-component -->
<!-- expect: every-component accepted -->
```json
{
  "version": "1.0",
  "createSurface": {
    "surfaceId": "every-component-1",
    "catalogId": "urn:meolli:catalog:discord:v1",
    "dataModel": {"page": 1, "name": "", "kind": null, "tags": [], "agree": false, "color": null, "files": [], "pick": [], "users": [], "roles": [], "mentions": [], "channels": []},
    "components": [
      {"id": "root", "component": "Message", "children": ["card", "pickRow", "userRow", "roleRow", "mentionRow", "channelRow"]},
      {"id": "card", "component": "Container", "accentColor": 3447003, "children": ["intro", "about", "gallery", "report", "changes", "details", "actions"]},
      {"id": "intro", "component": "TextDisplay", "content": "## Release checklist"},
      {"id": "about", "component": "Section", "children": ["aboutText"], "accessory": "logo"},
      {"id": "aboutText", "component": "TextDisplay", "content": "Build 412 passed all checks."},
      {"id": "logo", "component": "Thumbnail", "url": "https://example.com/logo.png", "description": "Project logo", "size": "small"},
      {"id": "gallery", "component": "MediaGallery", "items": [{"url": "https://example.com/before.png", "description": "Before"}, {"url": "https://example.com/after.png", "description": "After", "spoiler": true}]},
      {"id": "report", "component": "File", "url": "meolli-file:0123456789abcdef01234567/report.pdf"},
      {"id": "changes", "component": "Pages", "page": {"@path": "/page"}, "children": ["rule"]},
      {"id": "rule", "component": "Separator", "spacing": "small"},
      {"id": "details", "component": "Show", "value": "staging", "matches": {"@path": "/pick"}, "children": ["notes"]},
      {"id": "notes", "component": "Collapsible", "children": ["fixes"]},
      {"id": "fixes", "component": "CollapsibleItem", "label": "Fixes", "description": "2 changes", "children": ["fixesText"]},
      {"id": "fixesText", "component": "TextDisplay", "content": "- Faster start\n- Fewer retries"},
      {"id": "actions", "component": "ActionRow", "children": ["ship", "detailsForm", "extrasForm", "largeView", "more"]},
      {"id": "more", "component": "OverflowMenu", "children": ["logs", "abort"]},
      {"id": "logs", "component": "MenuActionItem", "label": "Open the logs", "style": "link", "url": "https://example.com/logs"},
      {"id": "abort", "component": "MenuActionItem", "label": "Abort", "group": "Careful", "style": "danger", "action": {"event": {"name": "abort"}}},
      {"id": "ship", "component": "Button", "label": "Ship", "style": "primary", "action": {"event": {"name": "ship"}}},
      {"id": "detailsForm", "component": "Modal", "title": "Details", "trigger": "openDetails", "content": ["nameLabel", "kindLabel", "detailsNote"],
       "action": {"event": {"name": "details", "context": {"name": {"@path": "/name"}, "kind": {"@path": "/kind"}}}}},
      {"id": "openDetails", "component": "Button", "label": "Details"},
      {"id": "nameLabel", "component": "Label", "label": "Name", "child": "nameInput"},
      {"id": "nameInput", "component": "TextInput", "value": {"@path": "/name"}},
      {"id": "kindLabel", "component": "Label", "label": "Kind", "child": "kindChoice"},
      {"id": "kindChoice", "component": "RadioGroup", "options": [{"value": "patch", "label": "Patch"}, {"value": "minor", "label": "Minor"}], "value": {"@path": "/kind"}},
      {"id": "detailsNote", "component": "TextDisplay", "content": "Both fields are optional."},
      {"id": "extrasForm", "component": "Modal", "title": "Extras", "trigger": "openExtras", "content": ["tagsLabel", "agreeLabel", "filesLabel", "colorLabel"],
       "action": {"event": {"name": "extras", "context": {"tags": {"@path": "/tags"}, "agree": {"@path": "/agree"}, "files": {"@path": "/files"}, "color": {"@path": "/color"}}}}},
      {"id": "openExtras", "component": "Button", "label": "Extras", "style": "secondary"},
      {"id": "tagsLabel", "component": "Label", "label": "Tags", "child": "tagChoice"},
      {"id": "tagChoice", "component": "CheckboxGroup", "options": [{"value": "docs", "label": "Docs"}, {"value": "ops", "label": "Ops"}], "value": {"@path": "/tags"}},
      {"id": "agreeLabel", "component": "Label", "label": "Notes reviewed", "child": "agreeBox"},
      {"id": "agreeBox", "component": "Checkbox", "value": {"@path": "/agree"}},
      {"id": "filesLabel", "component": "Label", "label": "Screenshots", "child": "fileInput"},
      {"id": "fileInput", "component": "FileUpload", "fileTypes": ["image"], "value": {"@path": "/files"}},
      {"id": "colorLabel", "component": "Label", "label": "Badge color", "child": "colorInput"},
      {"id": "colorInput", "component": "ColorPicker", "required": false, "value": {"@path": "/color"}},
      {"id": "largeView", "component": "WebView", "title": "Test run", "trigger": "openView", "app": "meolli-file:0123456789abcdef01234567/run.html", "data": {"@path": "/agree"}},
      {"id": "openView", "component": "Button", "label": "Open large"},
      {"id": "pickRow", "component": "ActionRow", "children": ["envPick"]},
      {"id": "envPick", "component": "StringSelect", "options": [{"label": "Staging", "value": "staging"}, {"label": "Production", "value": "production"}], "value": {"@path": "/pick"}},
      {"id": "userRow", "component": "ActionRow", "children": ["userPick"]},
      {"id": "userPick", "component": "UserSelect", "value": {"@path": "/users"}},
      {"id": "roleRow", "component": "ActionRow", "children": ["rolePick"]},
      {"id": "rolePick", "component": "RoleSelect", "value": {"@path": "/roles"}},
      {"id": "mentionRow", "component": "ActionRow", "children": ["mentionPick"]},
      {"id": "mentionPick", "component": "MentionableSelect", "value": {"@path": "/mentions"}},
      {"id": "channelRow", "component": "ActionRow", "children": ["channelPick"]},
      {"id": "channelPick", "component": "ChannelSelect", "channelTypes": [0], "value": {"@path": "/channels"}}
    ]
  }
}
```

### File from an address

A file named by its web address. Expected: schema-valid and composition-valid, rejected by the Discord check with `VALIDATION_FAILED` at `/components/2/url` because meolli uploads only files that a session attached ([renderer.md](renderer.md#files)); the surface is not created.

<!-- example: file-from-web -->
<!-- expect: file-from-web VALIDATION_FAILED /components/2/url -->
```json
{
  "version": "1.0",
  "createSurface": {
    "surfaceId": "file-1",
    "catalogId": "urn:meolli:catalog:discord:v1",
    "components": [
      {"id": "root", "component": "Message", "children": ["box"]},
      {"id": "box", "component": "Container", "children": ["report"]},
      {"id": "report", "component": "File", "url": "https://example.com/report.pdf"}
    ]
  }
}
```

Paths are written from inside the message, as the conformance suites do (`/components/1` means the second entry of `createSurface.components`).

## Field decisions

Every field of every structure in the pinned reference, including interaction response structures and shared objects. Decision values:

- **Represent**: an agent-facing catalog property (name given when it differs from Discord's).
- **Renderer**: filled in by the renderer, never by the agent.
- **Inbound**: read by the renderer from an interaction and applied to the data model or used for routing.
- **Exclude**: not supported, with the reason.

The `Source` column cites the field's row in `developers/components/reference.mdx`.

| Field | Decision | Representation or reason | Source |
|---|---|---|---|
| Action Row.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:110 |
| Action Row.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:111 |
| Action Row.components | Represent | `children` (`ChildList`). Up to 5 buttons, overflow menus and `Modal` triggers, or one select; counted after template expansion by the Discord check. | reference.mdx:112 |
| Button.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:177 |
| Button.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:178 |
| Button.style | Represent | `style` enum `primary`, `secondary`, `success`, `danger`, `link` (Discord 1-5). Style 6 (premium) is excluded with `sku_id`. | reference.mdx:179 |
| Button.label | Represent | `label` (`DynamicString`), max 80 characters, checked after resolution. | reference.mdx:180 |
| Button.emoji | Represent | `emoji` object (`id`, `name`, `animated`), literal only. | reference.mdx:181 |
| Button.custom_id | Renderer | The renderer generates `custom_id` (1-100 characters) to encode surface, node and template instance; agents never set it. | reference.mdx:182 |
| Button.sku_id | Exclude | Premium buttons need app monetization; meolli has none. | reference.mdx:183 |
| Button.url | Represent | `url` (`DynamicString`), max 512 characters, required for and only for `style: link`. A link button carries no `action`. | reference.mdx:184 |
| Button.disabled | Represent | `disabled` (`DynamicBoolean`). Message only. | reference.mdx:185 |
| String Select.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:303 |
| String Select.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:304 |
| String Select.custom_id | Renderer | The renderer generates `custom_id` (1-100 characters) to encode surface, node and template instance; agents never set it. | reference.mdx:305 |
| String Select.options | Represent | `options`: a literal array or a data binding to an array of `{label, value, description?, emoji?}`, 1-25 items. Selected values are the `value` binding below, not per-option flags. | reference.mdx:306 |
| String Select.placeholder | Represent | `placeholder` (`DynamicString`), max 150 characters. | reference.mdx:307 |
| String Select.min_values | Represent | `minValues` (integer 0-25). `0` is only valid when `required` is false. | reference.mdx:308 |
| String Select.max_values | Represent | `maxValues` (integer 1-25). | reference.mdx:309 |
| String Select.required | Represent | `required` (boolean). Meaningful only inside a `Label` in a modal; ignored in messages. | reference.mdx:310 |
| String Select.disabled | Represent | `disabled` (`DynamicBoolean`). Message only; Discord rejects it in modals. | reference.mdx:311 |
| Select Option.label | Represent | Option `label`, max 100 characters. | reference.mdx:324 |
| Select Option.value | Represent | Option `value`, max 100 characters. | reference.mdx:325 |
| Select Option.description | Represent | Option `description`, max 100 characters. | reference.mdx:326 |
| Select Option.emoji | Represent | Option `emoji`, same shape as `Button.emoji`. | reference.mdx:327 |
| Select Option.default | Renderer | Set by the renderer for options whose `value` is in the bound selection. | reference.mdx:328 |
| String Select Interaction Response.type | Inbound | Read by the renderer to identify the submitted component. | reference.mdx:335 |
| String Select Interaction Response.component_type | Inbound | Read by the renderer to identify the clicked component. | reference.mdx:336 |
| String Select Interaction Response.id | Inbound | Read by the renderer to find the node. | reference.mdx:337 |
| String Select Interaction Response.custom_id | Inbound | Decoded by the renderer to find surface, node and instance. | reference.mdx:338 |
| String Select Interaction Response.values | Inbound | Written to the bound `value` path (F-CORE-17), then the select `action` runs if declared. | reference.mdx:339 |
| Text Input.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:504 |
| Text Input.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:505 |
| Text Input.custom_id | Renderer | The renderer generates `custom_id` (1-100 characters) to encode surface, node and template instance; agents never set it. | reference.mdx:506 |
| Text Input.style | Represent | `style` enum `short`, `paragraph`. | reference.mdx:507 |
| Text Input.min_length | Represent | `minLength` (0-4000). | reference.mdx:508 |
| Text Input.max_length | Represent | `maxLength` (1-4000). | reference.mdx:509 |
| Text Input.required | Represent | `required` (boolean). | reference.mdx:510 |
| Text Input.value | Renderer | Prefilled from the bound `value`, which must be a data binding to a string; at most 4000 characters. | reference.mdx:511 |
| Text Input.placeholder | Represent | `placeholder` (`DynamicString`), max 100 characters. | reference.mdx:512 |
| Text Input Interaction Response.type | Inbound | Read by the renderer to identify the submitted component. | reference.mdx:531 |
| Text Input Interaction Response.id | Inbound | Read by the renderer to find the node. | reference.mdx:532 |
| Text Input Interaction Response.custom_id | Inbound | Decoded by the renderer to find surface, node and instance. | reference.mdx:533 |
| Text Input Interaction Response.value | Inbound | Written to the bound `value` path on modal submit. | reference.mdx:534 |
| User Select.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:614 |
| User Select.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:615 |
| User Select.custom_id | Renderer | The renderer generates `custom_id` (1-100 characters) to encode surface, node and template instance; agents never set it. | reference.mdx:616 |
| User Select.placeholder | Represent | `placeholder` (`DynamicString`), max 150 characters. | reference.mdx:617 |
| User Select.default_values | Renderer | Derived from the bound `value` (snowflake strings) when rendering. | reference.mdx:618 |
| User Select.min_values | Represent | `minValues` (integer 0-25). `0` is only valid when `required` is false. | reference.mdx:619 |
| User Select.max_values | Represent | `maxValues` (integer 1-25). | reference.mdx:620 |
| User Select.required | Represent | `required` (boolean). Meaningful only inside a `Label` in a modal; ignored in messages. | reference.mdx:621 |
| User Select.disabled | Represent | `disabled` (`DynamicBoolean`). Message only; Discord rejects it in modals. | reference.mdx:622 |
| Select Default Value.id | Renderer | Snowflake taken from the bound selection. | reference.mdx:635 |
| Select Default Value.type | Renderer | `user`, `role` or `channel`: fixed by the select kind for user, role and channel selects; taken from each bound entry for `MentionableSelect`. | reference.mdx:636 |
| User Select Interaction Response.type | Inbound | Read by the renderer to identify the submitted component. | reference.mdx:643 |
| User Select Interaction Response.component_type | Inbound | Read by the renderer to identify the clicked component. | reference.mdx:644 |
| User Select Interaction Response.id | Inbound | Read by the renderer to find the node. | reference.mdx:645 |
| User Select Interaction Response.custom_id | Inbound | Decoded by the renderer to find surface, node and instance. | reference.mdx:646 |
| User Select Interaction Response.resolved | Inbound | Not written to the data model in the first version; ids only. Display names are a later option. | reference.mdx:647 |
| User Select Interaction Response.values | Inbound | Written to the bound `value` path (F-CORE-17), then the select `action` runs if declared. | reference.mdx:648 |
| Role Select.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:863 |
| Role Select.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:864 |
| Role Select.custom_id | Renderer | The renderer generates `custom_id` (1-100 characters) to encode surface, node and template instance; agents never set it. | reference.mdx:865 |
| Role Select.placeholder | Represent | `placeholder` (`DynamicString`), max 150 characters. | reference.mdx:866 |
| Role Select.default_values | Renderer | Derived from the bound `value` (snowflake strings) when rendering. | reference.mdx:867 |
| Role Select.min_values | Represent | `minValues` (integer 0-25). `0` is only valid when `required` is false. | reference.mdx:868 |
| Role Select.max_values | Represent | `maxValues` (integer 1-25). | reference.mdx:869 |
| Role Select.required | Represent | `required` (boolean). Meaningful only inside a `Label` in a modal; ignored in messages. | reference.mdx:870 |
| Role Select.disabled | Represent | `disabled` (`DynamicBoolean`). Message only; Discord rejects it in modals. | reference.mdx:871 |
| Role Select Interaction Response.type | Inbound | Read by the renderer to identify the submitted component. | reference.mdx:884 |
| Role Select Interaction Response.component_type | Inbound | Read by the renderer to identify the clicked component. | reference.mdx:885 |
| Role Select Interaction Response.id | Inbound | Read by the renderer to find the node. | reference.mdx:886 |
| Role Select Interaction Response.custom_id | Inbound | Decoded by the renderer to find surface, node and instance. | reference.mdx:887 |
| Role Select Interaction Response.resolved | Inbound | Not written to the data model in the first version; ids only. Display names are a later option. | reference.mdx:888 |
| Role Select Interaction Response.values | Inbound | Written to the bound `value` path (F-CORE-17), then the select `action` runs if declared. | reference.mdx:889 |
| Mentionable Select.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:1083 |
| Mentionable Select.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:1084 |
| Mentionable Select.custom_id | Renderer | The renderer generates `custom_id` (1-100 characters) to encode surface, node and template instance; agents never set it. | reference.mdx:1085 |
| Mentionable Select.placeholder | Represent | `placeholder` (`DynamicString`), max 150 characters. | reference.mdx:1086 |
| Mentionable Select.default_values | Renderer | Derived from the bound `value`, an array of `{id, type}` objects with `type` `user` or `role`. | reference.mdx:1087 |
| Mentionable Select.min_values | Represent | `minValues` (integer 0-25). `0` is only valid when `required` is false. | reference.mdx:1088 |
| Mentionable Select.max_values | Represent | `maxValues` (integer 1-25). | reference.mdx:1089 |
| Mentionable Select.required | Represent | `required` (boolean). Meaningful only inside a `Label` in a modal; ignored in messages. | reference.mdx:1090 |
| Mentionable Select.disabled | Represent | `disabled` (`DynamicBoolean`). Message only; Discord rejects it in modals. | reference.mdx:1091 |
| Mentionable Select Interaction Response.type | Inbound | Read by the renderer to identify the submitted component. | reference.mdx:1104 |
| Mentionable Select Interaction Response.component_type | Inbound | Read by the renderer to identify the clicked component. | reference.mdx:1105 |
| Mentionable Select Interaction Response.id | Inbound | Read by the renderer to find the node. | reference.mdx:1106 |
| Mentionable Select Interaction Response.custom_id | Inbound | Decoded by the renderer to find surface, node and instance. | reference.mdx:1107 |
| Mentionable Select Interaction Response.resolved | Inbound | Used to type each selected ID: IDs found in `resolved.users` are written as `{id, type: "user"}`, IDs in `resolved.roles` as `{id, type: "role"}`. | reference.mdx:1108 |
| Mentionable Select Interaction Response.values | Inbound | Written to the bound `value` path (F-CORE-17), then the select `action` runs if declared. | reference.mdx:1109 |
| Channel Select.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:1319 |
| Channel Select.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:1320 |
| Channel Select.custom_id | Renderer | The renderer generates `custom_id` (1-100 characters) to encode surface, node and template instance; agents never set it. | reference.mdx:1321 |
| Channel Select.channel_types | Represent | `channelTypes`: literal array of Discord channel type integers, each one of the ids in `developers/resources/channel.mdx` ("Channel Types"). | reference.mdx:1322 |
| Channel Select.placeholder | Represent | `placeholder` (`DynamicString`), max 150 characters. | reference.mdx:1323 |
| Channel Select.default_values | Renderer | Derived from the bound `value` (snowflake strings) when rendering. | reference.mdx:1324 |
| Channel Select.min_values | Represent | `minValues` (integer 0-25). `0` is only valid when `required` is false. | reference.mdx:1325 |
| Channel Select.max_values | Represent | `maxValues` (integer 1-25). | reference.mdx:1326 |
| Channel Select.required | Represent | `required` (boolean). Meaningful only inside a `Label` in a modal; ignored in messages. | reference.mdx:1327 |
| Channel Select.disabled | Represent | `disabled` (`DynamicBoolean`). Message only; Discord rejects it in modals. | reference.mdx:1328 |
| Channel Select Interaction Response.type | Inbound | Read by the renderer to identify the submitted component. | reference.mdx:1341 |
| Channel Select Interaction Response.component_type | Inbound | Read by the renderer to identify the clicked component. | reference.mdx:1342 |
| Channel Select Interaction Response.id | Inbound | Read by the renderer to find the node. | reference.mdx:1343 |
| Channel Select Interaction Response.custom_id | Inbound | Decoded by the renderer to find surface, node and instance. | reference.mdx:1344 |
| Channel Select Interaction Response.resolved | Inbound | Not written to the data model in the first version; ids only. Display names are a later option. | reference.mdx:1345 |
| Channel Select Interaction Response.values | Inbound | Written to the bound `value` path (F-CORE-17), then the select `action` runs if declared. | reference.mdx:1346 |
| Section.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:1512 |
| Section.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:1513 |
| Section.components | Represent | `children` (`ChildList`) of `TextDisplay`, 1-3 after expansion (Discord check). | reference.mdx:1514 |
| Section.accessory | Represent | `accessory` (`Child`): `Button`, `Thumbnail`, `OverflowMenu` or `Modal` (rendered as its trigger button). Slot rule enforced by the Discord check. | reference.mdx:1515 |
| Text Display.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:1597 |
| Text Display.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:1598 |
| Text Display.content | Represent | `content` (`DynamicString`), Discord markdown. Counts toward the 4000-character total per message or modal. | reference.mdx:1599 |
| Text Display Interaction Response.type | Inbound | Read by the renderer to identify the submitted component. | reference.mdx:1606 |
| Text Display Interaction Response.id | Inbound | Read by the renderer to find the node. | reference.mdx:1607 |
| Thumbnail.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:1689 |
| Thumbnail.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:1690 |
| Thumbnail.media | Represent | `url` (`DynamicString`) becomes `media.url`; an `https:` URL or the address of an [attached file](renderer.md#files). | reference.mdx:1691 |
| Thumbnail.description | Represent | `description` (`DynamicString`), alt text, max 1024 characters. | reference.mdx:1692 |
| Thumbnail.spoiler | Represent | `spoiler` (boolean). | reference.mdx:1693 |
| Thumbnail.size | Represent | `size` enum `largeResponsive`, `large`, `mediumResponsive`, `medium`, `small` (Discord 0-4). | reference.mdx:1694 |
| Media Gallery.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:1769 |
| Media Gallery.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:1770 |
| Media Gallery.items | Represent | `items`: a literal array or a data binding to an array of `{url, description?, spoiler?}`, 1-10 items. | reference.mdx:1771 |
| Media Gallery Item.media | Represent | Item `url` becomes `media.url`; an `https:` URL or the address of an [attached file](renderer.md#files). | reference.mdx:1778 |
| Media Gallery Item.description | Represent | Item `description`, alt text, max 1024 characters. | reference.mdx:1779 |
| Media Gallery Item.spoiler | Represent | Item `spoiler` (boolean). | reference.mdx:1780 |
| File.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:1840 |
| File.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:1841 |
| File.file | Represent | `url` (`DynamicString`), the address of an attached file ([renderer.md](renderer.md#files)). Discord accepts only `attachment://` here, which the sender fills in. | reference.mdx:1842 |
| File.spoiler | Represent | `spoiler` (boolean). | reference.mdx:1843 |
| File.name | Exclude | Response-only; Discord ignores it in requests. | reference.mdx:1844 |
| File.size | Exclude | Response-only; Discord ignores it in requests. | reference.mdx:1845 |
| Separator.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:1902 |
| Separator.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:1903 |
| Separator.divider | Represent | `divider` (boolean, default true). | reference.mdx:1904 |
| Separator.spacing | Represent | `spacing` enum `small`, `large` (Discord 1, 2). | reference.mdx:1905 |
| Container.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:1951 |
| Container.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:1952 |
| Container.components | Represent | `children` (`ChildList`) of `ActionRow`, `TextDisplay`, `Section`, `MediaGallery`, `Separator`, `File`, `Collapsible`. | reference.mdx:1953 |
| Container.accent_color | Represent | `accentColor` (integer `0x000000`-`0xFFFFFF`), literal only. | reference.mdx:1954 |
| Container.spoiler | Represent | `spoiler` (boolean). | reference.mdx:1955 |
| Collapsible.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:2050 |
| Collapsible.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:2051 |
| Collapsible.items | Represent | `children` (`ChildList`): 1-10 `CollapsibleItem`s, so items can come from a template. | reference.mdx:2052 |
| Collapsible Item.label | Represent | `label` (`DynamicString`), 1-100 characters, plain text. | reference.mdx:2059 |
| Collapsible Item.description | Represent | `description` (`DynamicString`), 1-100 characters, plain text; an empty one is left out. | reference.mdx:2060 |
| Collapsible Item.expanded | Represent | `expanded` (`DynamicBoolean`). Only the first display follows it; what a person opens stays on their client. | reference.mdx:2061 |
| Collapsible Item.components | Represent | `children` (`ChildList`) of `ActionRow`, `Section`, `TextDisplay`, `MediaGallery`, `File`, `Separator`; at least 1. | reference.mdx:2062 |
| Label.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:2139 |
| Label.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:2140 |
| Label.label | Represent | `label` (`DynamicString`), max 45 characters. | reference.mdx:2141 |
| Label.description | Represent | `description` (`DynamicString`), max 100 characters. | reference.mdx:2142 |
| Label.component | Represent | `child` (`Child`): one modal input (`TextInput`, a select, `FileUpload`, `RadioGroup`, `CheckboxGroup`, `Checkbox`, `ColorPicker`). | reference.mdx:2143 |
| Label Interaction Response.type | Inbound | Read by the renderer to identify the submitted component. | reference.mdx:2167 |
| Label Interaction Response.id | Inbound | Read by the renderer to find the node. | reference.mdx:2168 |
| Label Interaction Response.component | Inbound | The renderer descends into the wrapped input response. | reference.mdx:2169 |
| File Upload.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:2233 |
| File Upload.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:2234 |
| File Upload.custom_id | Renderer | The renderer generates `custom_id` (1-100 characters) to encode surface, node and template instance; agents never set it. | reference.mdx:2235 |
| File Upload.min_values | Represent | `minValues` (0-10). | reference.mdx:2236 |
| File Upload.max_values | Represent | `maxValues` (1-10). | reference.mdx:2237 |
| File Upload.required | Represent | `required` (boolean). | reference.mdx:2238 |
| File Upload.file_types | Represent | `fileTypes`: literal array of `image`, `video`, `audio` or dot-prefixed extensions in any letter case (`developers/reference.mdx`, "File Type Filtering"). | reference.mdx:2239 |
| File Upload Interaction Response.type | Inbound | Read by the renderer to identify the submitted component. | reference.mdx:2250 |
| File Upload Interaction Response.id | Inbound | Read by the renderer to find the node. | reference.mdx:2251 |
| File Upload Interaction Response.custom_id | Inbound | Decoded by the renderer to find surface, node and instance. | reference.mdx:2252 |
| File Upload Interaction Response.values | Inbound | Attachment ids; the renderer writes attachment metadata (id, filename, url, content type, size) from `resolved` to the bound `value` path. | reference.mdx:2253 |
| Radio Group.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:2350 |
| Radio Group.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:2351 |
| Radio Group.custom_id | Renderer | The renderer generates `custom_id` (1-100 characters) to encode surface, node and template instance; agents never set it. | reference.mdx:2352 |
| Radio Group.options | Represent | `options`: literal array or data binding, 2-10 items. | reference.mdx:2353 |
| Radio Group.required | Represent | `required` (boolean). | reference.mdx:2354 |
| Radio Group Option.value | Represent | Option `value`, max 100 characters. | reference.mdx:2361 |
| Radio Group Option.label | Represent | Option `label`, max 100 characters. | reference.mdx:2362 |
| Radio Group Option.description | Represent | Option `description`, max 100 characters. | reference.mdx:2363 |
| Radio Group Option.default | Renderer | Set for the option whose `value` equals the bound `value` (a data binding to a string or null). | reference.mdx:2364 |
| Radio Group Interaction Response.type | Inbound | Read by the renderer to identify the submitted component. | reference.mdx:2371 |
| Radio Group Interaction Response.id | Inbound | Read by the renderer to find the node. | reference.mdx:2372 |
| Radio Group Interaction Response.custom_id | Inbound | Decoded by the renderer to find surface, node and instance. | reference.mdx:2373 |
| Radio Group Interaction Response.value | Inbound | Written to the bound `value` path (string or null). | reference.mdx:2374 |
| Checkbox Group.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:2449 |
| Checkbox Group.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:2450 |
| Checkbox Group.custom_id | Renderer | The renderer generates `custom_id` (1-100 characters) to encode surface, node and template instance; agents never set it. | reference.mdx:2451 |
| Checkbox Group.options | Represent | `options`: literal array or data binding, 1-10 items. | reference.mdx:2452 |
| Checkbox Group.min_values | Represent | `minValues` (0-10). | reference.mdx:2453 |
| Checkbox Group.max_values | Represent | `maxValues` (1-10). | reference.mdx:2454 |
| Checkbox Group.required | Represent | `required` (boolean). | reference.mdx:2455 |
| Checkbox Group Option.value | Represent | Option `value`, max 100 characters. | reference.mdx:2464 |
| Checkbox Group Option.label | Represent | Option `label`, max 100 characters. | reference.mdx:2465 |
| Checkbox Group Option.description | Represent | Option `description`, max 100 characters. | reference.mdx:2466 |
| Checkbox Group Option.default | Renderer | Set for options whose `value` is in the bound `value` (a data binding to a string array). | reference.mdx:2467 |
| Checkbox Group Interaction Response.type | Inbound | Read by the renderer to identify the submitted component. | reference.mdx:2474 |
| Checkbox Group Interaction Response.id | Inbound | Read by the renderer to find the node. | reference.mdx:2475 |
| Checkbox Group Interaction Response.custom_id | Inbound | Decoded by the renderer to find surface, node and instance. | reference.mdx:2476 |
| Checkbox Group Interaction Response.values | Inbound | Written to the bound `value` path. | reference.mdx:2477 |
| Checkbox.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:2556 |
| Checkbox.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:2557 |
| Checkbox.custom_id | Renderer | The renderer generates `custom_id` (1-100 characters) to encode surface, node and template instance; agents never set it. | reference.mdx:2558 |
| Checkbox.default | Renderer | Set from the bound `value` (a data binding to a boolean). | reference.mdx:2559 |
| Checkbox Interaction Response.type | Inbound | Read by the renderer to identify the submitted component. | reference.mdx:2570 |
| Checkbox Interaction Response.id | Inbound | Read by the renderer to find the node. | reference.mdx:2571 |
| Checkbox Interaction Response.custom_id | Inbound | Decoded by the renderer to find surface, node and instance. | reference.mdx:2572 |
| Checkbox Interaction Response.value | Inbound | Written to the bound `value` path. | reference.mdx:2573 |
| Overflow Menu.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:2649 |
| Overflow Menu.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:2650 |
| Overflow Menu.groups | Represent | `children` (`ChildList`): 1-8 `MenuActionItem`s or `Modal`s with such a trigger. Neighbours with the same `group` form one Discord group, so an agent writes no group nodes. | reference.mdx:2651 |
| Overflow Menu Group.label | Represent | `group` (`DynamicString`) of the items in it, 1-80 characters; an empty one is left out. | reference.mdx:2658 |
| Overflow Menu Group.components | Renderer | The neighbouring items with the same `group`. | reference.mdx:2659 |
| Menu Action Item.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:2741 |
| Menu Action Item.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:2742 |
| Menu Action Item.custom_id | Renderer | The renderer generates `custom_id` (1-100 characters) to encode surface, node and template instance; agents never set it. | reference.mdx:2743 |
| Menu Action Item.label | Represent | `label` (`DynamicString`), 1-80 characters. | reference.mdx:2744 |
| Menu Action Item.style | Represent | `style` enum `default`, `danger`, `link` (Discord 1-3). | reference.mdx:2745 |
| Menu Action Item.description | Represent | `description` (`DynamicString`), 1-100 characters; an empty one is left out. | reference.mdx:2746 |
| Menu Action Item.url | Represent | `url` (`DynamicString`), max 512 characters, required for and only for `style: link`. A link item carries no `action`. | reference.mdx:2747 |
| Menu Action Item.emoji | Represent | `emoji`, same shape as `Button.emoji`. | reference.mdx:2748 |
| Menu Action Item.disabled | Represent | `disabled` (`DynamicBoolean`). | reference.mdx:2749 |
| Color Picker.type | Renderer | The catalog `component` discriminator selects the Discord `type`. | reference.mdx:2796 |
| Color Picker.id | Renderer | The renderer assigns `id` and uses it to map interactions back to the resolved node. | reference.mdx:2797 |
| Color Picker.custom_id | Renderer | The renderer generates `custom_id` (1-100 characters) to encode surface, node and template instance; agents never set it. | reference.mdx:2798 |
| Color Picker.required | Represent | `required` (boolean). | reference.mdx:2799 |
| Color Picker.default | Renderer | Set from the bound `value` (a data binding to an integer). | reference.mdx:2800 |
| Color Picker Interaction Response.type | Inbound | Read by the renderer to identify the submitted component. | reference.mdx:2807 |
| Color Picker Interaction Response.id | Inbound | Read by the renderer to find the node. | reference.mdx:2808 |
| Color Picker Interaction Response.custom_id | Inbound | Decoded by the renderer to find surface, node and instance. | reference.mdx:2809 |
| Color Picker Interaction Response.value | Inbound | Written to the bound `value` path (integer or null). | reference.mdx:2810 |
| Unfurled Media Item.url | Represent | The `url` property of `Thumbnail`, gallery items and `File`; the only settable field. | reference.mdx:2913 |
| Unfurled Media Item.proxy_url | Exclude | Response-only; Discord ignores it in requests (reference.mdx:2903, 2924). | reference.mdx:2914 |
| Unfurled Media Item.height | Exclude | Response-only; Discord ignores it in requests (reference.mdx:2903, 2924). | reference.mdx:2915 |
| Unfurled Media Item.width | Exclude | Response-only; Discord ignores it in requests (reference.mdx:2903, 2924). | reference.mdx:2916 |
| Unfurled Media Item.placeholder | Exclude | Response-only; Discord ignores it in requests (reference.mdx:2903, 2924). | reference.mdx:2917 |
| Unfurled Media Item.placeholder_version | Exclude | Response-only; Discord ignores it in requests (reference.mdx:2903, 2924). | reference.mdx:2918 |
| Unfurled Media Item.content_type | Exclude | Response-only; Discord ignores it in requests (reference.mdx:2903, 2924). | reference.mdx:2919 |
| Unfurled Media Item.flags | Exclude | Response-only; Discord ignores it in requests (reference.mdx:2903, 2924). | reference.mdx:2920 |
| Unfurled Media Item.content_scan_metadata | Exclude | Response-only; Discord ignores it in requests (reference.mdx:2903, 2924). | reference.mdx:2921 |
| Unfurled Media Item.attachment_id | Exclude | Response-only; Discord ignores it in requests (reference.mdx:2903, 2924). | reference.mdx:2922 |
| Content Scan Metadata.flags | Exclude | Response-only. | reference.mdx:2940 |

## Hypotheses

### H1: one surface is one Discord message, rooted at a `Message` component

**Adopted.** A surface has exactly one root reached from the reserved `Surface` (SP:184, SP:824-827), while a Components V2 message body is a list of top-level components (lines 12-18). A root component whose `children` are that list bridges the two, and `allowedParents: ["Surface"]` keeps `Message` at the root.

Alternatives considered: a surface per Discord top-level component would split one message into several surfaces and lose atomic updates; letting `Container` be the root would force every message into a single container, which Discord does not require.

Affected: the `Message` row in [Components](#components), F-CORE-11, F-CORE-12 in [core.md](../a2ui/core.md). Affected cases: no upstream case (the Discord catalog is meolli's own); covered by the examples above and the stage 2 golden render tests ([roadmap.md](../roadmap.md)).

### H2: a modal is a `Modal` component holding its trigger button and its content

**Modified.** The pattern holds, but the v1 basic catalog's `Modal` uses `trigger` and `content` (`catalogs/basic/v1/catalog.json:358-370` in the A2UI checkout); `entryPointChild` is the v0.8 name. meolli's `Modal` uses the same names and adds `title` and a required `action`, because a Discord modal has a title (`developers/interactions/receiving-and-responding.mdx:322`) and its submission must reach the agent.

Counter-evidence considered: a Discord modal can only be opened as the first response to an interaction (callback type 9, `developers/interactions/receiving-and-responding.mdx:277-281`), so the content must already be on the surface when the button is clicked; a design where the agent sends the modal after the click cannot meet the deadline. A button property pointing at a separate modal component was also considered; it is not an A2UI pattern and would need a new reference kind.

Affected: `Modal`, `Button`, `ActionRow`, `Section` rows; F-CORE-23 and F-CORE-32 in [core.md](../a2ui/core.md). Affected cases: no upstream case; covered by the valid example above and the stage 2 and stage 4 tests ([roadmap.md](../roadmap.md)).

### H3: nesting rules go into `allowedChildren` and `allowedParents`; counts and lengths go to a Discord check that reports `VALIDATION_FAILED`

**Modified.** Type-level nesting is expressed with `allowedChildren` and `allowedParents` as planned. Two refinements:

- Slot-dependent rules (`Section.accessory` versus `Section.children`, `Modal.trigger` versus `Modal.content`, a single input per `Label`, buttons versus a select in an `ActionRow`) cannot be expressed per slot in the pinned sources, so the Discord check enforces them too.
- The Discord check runs inside the atomic validation step, on the candidate tree, so a rejected message leaves the surface unchanged. This requires a pre-commit hook in the core.

Counter-evidence considered: the phrase "inside this container or slot" in the spec's description of `allowedChildren` (SP:823) suggests per-slot constraints, but no example, schema rule or conformance case uses them, so relying on them would be untestable against the official suites.

Affected: [Slot rules and Discord limits](#slot-rules-and-discord-limits), [Error reporting](#error-reporting), F-CORE-12 in [core.md](../a2ui/core.md), the pre-commit hook in [renderer.md](renderer.md). Affected cases: `core/composition_constraints.yaml` runs for the type-level rules; slot rules have no upstream case and are covered by the invalid examples above and the stage 2 rejection tests.

## Cross-check

One read-only command checks that every component type in the pinned reference has a row in [Components](#components), that every structure field has exactly one row in [Field decisions](#field-decisions) with a decision and a reason, and runs the examples:

- the catalog excerpt against `catalog_definition.json`, plus the `catalogId` and `$id` match, allowed root keys, `const` discriminators, and an `anyComponent` that lists every component;
- the full catalog document against the same rules, with `component` required in every component and each component listed once in `anyComponent`, and against this document: the component names and their `allowedParents` and `allowedChildren` equal [Components](#components), every Represent row in [Field decisions](#field-decisions) has its property, every input in [Input values and actions](#input-values-and-actions) binds `value` as a `DataBinding`, and the excerpt's components equal the full catalog's apart from `description` and `title`;
- each payload against `agent_to_renderer.json`, and each of its components against the full catalog (SP:150-157);
- the composition rules (child `allowedParents` first, then the parent's `allowedChildren`, then the root against `Surface`);
- two rules of the Discord check: the action row slot rule and the address a `File` must have;
- each result against its `expect:` comment, exiting 1 on any difference.

Run from the repository root with the pinned A2UI and Discord documentation checkouts and the full catalog document as arguments; without the catalog it exits 1. It needs `jsonschema` 4.x (for example `uv run --no-project --with 'jsonschema==4.*' python ...`).

```sh
python3 docs/checks/catalog.py /path/to/a2ui /path/to/discord-api-docs docs/discord/catalog.md crates/discord-render/catalog/discord.json
```

Output at the pinned commits:

```text
types=24 doc_types=24 missing_types=[] unknown_types=[] duplicate_types=[]
fields=239 rows=239 missing=[] duplicate=[] unknown=[] incomplete=[]
marker_problems=[]
catalog: schema_errors=0 id_matches=True extra_root_keys=[] bad_discriminators=[] not_in_anyComponent=[]
full catalog: components=30 schema_errors=0 id_matches=True protocol=1.0 extra_root_keys=[] bad_discriminators=[] component_not_required=[] any_component_exact=True
full catalog vs scope: table=30 missing=[] unknown=[] parent_mismatch=[] child_mismatch=[] represent=94 missing_properties=[] unmapped=[] inputs=11 bad_value=[] excerpt_drift=[]
payload_examples=5 missing_expect=[] unknown_expect=[]
every-component: schema_errors=0 result=accepted expected=accepted ok
file-from-web: schema_errors=0 result=VALIDATION_FAILED /components/2/url expected=VALIDATION_FAILED /components/2/url ok
invalid-parent: schema_errors=0 result=UNALLOWED_PARENT /components/1 expected=UNALLOWED_PARENT /components/1 ok
over-limit: schema_errors=0 result=VALIDATION_FAILED /components/1/children expected=VALIDATION_FAILED /components/1/children ok
valid: schema_errors=0 result=accepted expected=accepted ok
```
