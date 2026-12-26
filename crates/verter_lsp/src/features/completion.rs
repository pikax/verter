// Completion — template bindings, component names, props from verter_session analysis.
// Enhanced with typed member access, generic inference from TypeProvider.
// AST-based cursor context detection via cursor_context module.

use tower_lsp_server::ls_types::*;
use verter_session_query::analysis::component_contract::name_match_rank;
use verter_session_query::analysis::file_analysis::FileAnalysisSnapshot;

use verter_session::carrier_publication_store::RegisteredFileStructure;

use crate::documents::carrier_structure::{
    authored_component_attribute_name_context, markup_element_at, markup_open_tag_at,
    nearest_component_ancestor_tag, parse_opening_tag, project_markup_open_tags,
    AuthoredComponentAttributeNameContext, CarrierBlockView, MarkupOpenTagFact,
};
use crate::documents::line_index::LineIndex;
use crate::features::cursor_context::{
    classify_cursor_context_for_language, CarrierTemplateLanguage, CursorContext, ExpressionKind,
    StyleCursorContext, TemplateCursorContext,
};

/// Result from completion, including an `is_incomplete` flag for re-query behavior.
pub struct CompletionResult {
    pub items: Vec<CompletionItem>,
    pub is_incomplete: bool,
}

/// A workspace component available for auto-import.
pub struct WorkspaceComponent {
    /// PascalCase component name (derived from filename).
    pub name: String,
    /// Relative or absolute import path (e.g., `./Button.vue`).
    pub import_path: String,
}

/// Provide completions at a given position using AST-based cursor context detection.
///
/// Strategy:
/// 1. Classify cursor context using TemplateAnalysisSnapshot AST data
/// 2. Route to appropriate completion provider based on context
/// 3. For expression contexts, TypeProvider supplements/replaces verter completions
///
/// The optional `resolve_component` callback takes an import source (e.g., `./Button.vue`)
/// and an optional component name (for barrel re-export following), returning that
/// component's analysis snapshot for cross-file prop completions.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn completions_at_position(
    classifier: &verter_session::framework::HostLanguageClassifier,
    position: &Position,
    source: &str,
    blocks: &[CarrierBlockView],
    analysis: Option<&FileAnalysisSnapshot>,
    line_index: &LineIndex,
    resolve_component: Option<&dyn Fn(&str, Option<&str>) -> Option<FileAnalysisSnapshot>>,
    workspace_components: Option<&[WorkspaceComponent]>,
    doc_uri: Option<&str>,
    ssr_context: bool,
    structure: Option<&RegisteredFileStructure>,
) -> Option<CompletionResult> {
    let offset = line_index.position_to_offset(position)?;
    let carrier_language =
        doc_uri.and_then(|uri| CarrierTemplateLanguage::from_uri(classifier, uri));

    // Classify cursor using AST-based context detection
    let context = classify_cursor_context_for_language(
        offset,
        source,
        blocks,
        analysis,
        carrier_language,
        structure,
    );

    // Parser-owned markup open-tag facts — the sole tag-geometry source for
    // component/slot owner recovery below.
    let markup_facts = structure.map(project_markup_open_tags);

    if let Some(AuthoredComponentAttributeNameContext::InexactUnclosedOpening { tag }) =
        structure.and_then(|structure| authored_component_attribute_name_context(structure, offset))
    {
        let items = component_prop_completions(
            offset as usize,
            markup_facts.as_deref(),
            &tag,
            analysis?,
            resolve_component,
            &[],
            carrier_language,
        )?;
        return Some(CompletionResult {
            items,
            is_incomplete: false,
        });
    }

    match context {
        CursorContext::RootLevel => {
            // Vue SFC scaffold snippets are invalid at Svelte's markup root.
            // Until there is a Svelte-native root producer, fail closed and let
            // the provider/editor supply ordinary markup completions.
            if carrier_language == Some(CarrierTemplateLanguage::Svelte) {
                None
            } else {
                Some(CompletionResult {
                    items: sfc_root_completions(source, blocks, offset, line_index),
                    is_incomplete: false,
                })
            }
        }
        CursorContext::BlockOpeningTag { ref tag_name } => {
            let block = blocks
                .iter()
                .find(|block| block.tag_name.as_str() == tag_name.as_str())?;
            let cursor_token = source.get(block.open_tag_start as usize..offset as usize);
            if offset == source.len() as u32
                && cursor_token.is_some_and(|token| !token.contains('>'))
            {
                let completed_blocks = blocks
                    .iter()
                    .filter(|candidate| candidate.block_ref != block.block_ref)
                    .cloned()
                    .collect::<Vec<_>>();
                return Some(CompletionResult {
                    items: sfc_root_completions(source, &completed_blocks, offset, line_index),
                    is_incomplete: false,
                });
            }
            // When cursor is inside a `generic`, `attrs`, or `attributes` attribute
            // value on a <script> tag, return None to let the TypeProvider handle
            // completions via sourcemapped TSX positions.
            if tag_name == "script" {
                if let Some(block) = blocks.iter().find(|b| b.tag_name == "script") {
                    let parsed = parse_opening_tag(source, block);
                    let is_in_ts_attr_value = parsed.attrs.iter().any(|a| {
                        matches!(a.name.as_str(), "generic" | "attrs" | "attributes")
                            && a.value_start.is_some_and(|vs| offset >= vs)
                            && a.value_end.is_some_and(|ve| offset <= ve)
                    });
                    if is_in_ts_attr_value {
                        return None;
                    }
                }
            }
            Some(CompletionResult {
                items: sfc_attribute_completions(source, block),
                is_incomplete: false,
            })
        }
        CursorContext::BlockClosingTag => None,
        CursorContext::Script => {
            let analysis = analysis?;
            let mut items = script_completions(analysis);
            if ssr_context {
                items.extend(ssr_script_completions());
            }
            Some(CompletionResult {
                items,
                is_incomplete: false,
            })
        }
        CursorContext::Style(StyleCursorContext::VBind) => {
            // Inside `v-bind(|)`: the setup-scope bindings by bare name —
            // never property-name or snippet junk.
            crate::css::v_bind_scope_completions(analysis?).map(|items| CompletionResult {
                items,
                is_incomplete: false,
            })
        }
        CursorContext::Style(StyleCursorContext::General) => crate::css::css_completions(
            position, source, blocks, analysis, line_index,
        )
        .map(|items| CompletionResult {
            items,
            is_incomplete: false,
        }),
        CursorContext::CustomBlock { .. } => None,
        CursorContext::Template(tc) => {
            let analysis = analysis?;
            match tc {
                TemplateCursorContext::TagName { .. } => {
                    let mut items = tag_name_completions(analysis, workspace_components, doc_uri);
                    if ssr_context {
                        items.extend(ssr_tag_name_completions());
                    }
                    Some(CompletionResult {
                        items,
                        is_incomplete: false,
                    })
                }
                TemplateCursorContext::ClosingTagName { .. } => None,
                TemplateCursorContext::AttributeName {
                    ref tag_name,
                    is_component,
                    ref existing_attrs,
                } => {
                    // For components, try to offer prop/event completions
                    let exact_component_attribute = structure
                        .and_then(|structure| {
                            authored_component_attribute_name_context(structure, offset)
                        })
                        .is_some_and(|context| {
                            matches!(
                                context,
                                AuthoredComponentAttributeNameContext::ExactAttribute { .. }
                            ) && context.tag() == tag_name
                        });
                    if is_component && exact_component_attribute {
                        let comp_offset = offset as usize;
                        if let Some(items) = component_prop_completions(
                            comp_offset,
                            markup_facts.as_deref(),
                            tag_name,
                            analysis,
                            resolve_component,
                            existing_attrs,
                            carrier_language,
                        ) {
                            return Some(CompletionResult {
                                items,
                                is_incomplete: false,
                            });
                        }
                    }
                    // The generic attribute table below is Vue syntax. Until a
                    // Svelte-native attribute producer exists, unresolved and
                    // zero-public-prop Svelte elements fail closed instead of
                    // leaking `v-*`, `v-model`, and `@click` suggestions.
                    if carrier_language == Some(CarrierTemplateLanguage::Svelte) {
                        return None;
                    }
                    Some(CompletionResult {
                        items: attribute_name_completions(),
                        is_incomplete: false,
                    })
                }
                TemplateCursorContext::EventModifier { ref event_name, .. } => {
                    Some(event_modifier_completions_for(event_name))
                }
                TemplateCursorContext::VModelModifier { .. } => Some(vmodel_modifier_completions()),
                TemplateCursorContext::DirectiveArgument { .. } => None,
                TemplateCursorContext::SlotName {
                    ref tag_name,
                    is_component,
                } => slot_name_completions(
                    offset as usize,
                    analysis,
                    resolve_component,
                    tag_name,
                    is_component,
                    structure,
                )
                .map(|items| CompletionResult {
                    items,
                    is_incomplete: false,
                }),
                TemplateCursorContext::SvelteSnippetName { ref tag_name } => {
                    svelte_snippet_slot_completions(
                        offset as usize,
                        analysis,
                        resolve_component,
                        tag_name,
                        structure,
                    )
                    .map(|items| CompletionResult {
                        items,
                        is_incomplete: false,
                    })
                }
                TemplateCursorContext::SvelteRenderCallee => {
                    svelte_render_callee_completions(analysis).map(|items| CompletionResult {
                        items,
                        is_incomplete: false,
                    })
                }
                TemplateCursorContext::Expression { ref kind } => {
                    // Check if class attribute expression — offer CSS class completions
                    if matches!(
                        kind,
                        ExpressionKind::Prop { ref prop_name } if prop_name == "class"
                    ) {
                        if let Some(result) =
                            class_attribute_completions(offset as usize, source, analysis)
                        {
                            return Some(result);
                        }
                    }
                    Some(CompletionResult {
                        items: template_completions(
                            analysis,
                            workspace_components,
                            doc_uri,
                            Some(offset),
                        ),
                        is_incomplete: false,
                    })
                }
                TemplateCursorContext::Interpolation => Some(CompletionResult {
                    items: template_completions(
                        analysis,
                        workspace_components,
                        doc_uri,
                        Some(offset),
                    ),
                    is_incomplete: false,
                }),
                TemplateCursorContext::StaticValue { ref attr_name } => {
                    if attr_name == "class" {
                        class_attribute_completions(offset as usize, source, analysis)
                    } else {
                        None
                    }
                }
                TemplateCursorContext::TextContent => None,
            }
        }
    }
}

// =============================================================================
// SFC Root & Attribute Completions
// =============================================================================

/// Completions at root level (outside all blocks): tag snippets + scaffold snippets.
///
/// Every snippet emitted here begins with `<`. To avoid a doubled `<` when the
/// user has already typed a leading `<` (e.g. `<script|`), each snippet carries an
/// explicit `<`-anchored `text_edit` computed from the cursor `offset`. See
/// [`snippet_item`] for the replace-range walk-back rule.
fn sfc_root_completions(
    source: &str,
    blocks: &[CarrierBlockView],
    offset: u32,
    line_index: &LineIndex,
) -> Vec<CompletionItem> {
    let mut items = Vec::new();
    let is_current_unclosed = |block: &CarrierBlockView| {
        offset == source.len() as u32
            && source
                .get(block.open_tag_start as usize..offset as usize)
                .is_some_and(|token| !token.contains('>'))
    };
    let has_template = blocks
        .iter()
        .any(|block| block.tag_name == "template" && !is_current_unclosed(block));
    let has_script = blocks
        .iter()
        .any(|block| block.tag_name == "script" && !is_current_unclosed(block));
    let has_style = blocks
        .iter()
        .any(|block| block.tag_name == "style" && !is_current_unclosed(block));
    let is_empty = source.trim().is_empty();

    // Tag snippets (filtered by existing blocks)
    if !has_template {
        items.push(snippet_item(
            "template",
            "<template>\n\t$0\n</template>",
            "Add <template> block",
            1,
            source,
            offset,
            line_index,
        ));
    }
    if !has_script {
        items.push(snippet_item(
            "script setup",
            "<script setup lang=\"ts\">\n$0\n</script>",
            "Add <script setup> block",
            2,
            source,
            offset,
            line_index,
        ));
        items.push(snippet_item(
            "script",
            "<script lang=\"ts\">\n$0\n</script>",
            "Add <script> block",
            3,
            source,
            offset,
            line_index,
        ));
    }
    if !has_style {
        items.push(snippet_item(
            "style scoped",
            "<style scoped>\n$0\n</style>",
            "Add <style scoped> block",
            4,
            source,
            offset,
            line_index,
        ));
        items.push(snippet_item(
            "style",
            "<style>\n$0\n</style>",
            "Add <style> block",
            5,
            source,
            offset,
            line_index,
        ));
    }

    // Scaffold snippets (only when file is mostly empty)
    if is_empty {
        items.push(snippet_item(
            "vue-ts",
            "<script setup lang=\"ts\">\n$0\n</script>\n\n<template>\n\t\n</template>",
            "Vue SFC scaffold (TypeScript)",
            0,
            source,
            offset,
            line_index,
        ));
        items.push(snippet_item(
            "vue",
            "<script setup>\n$0\n</script>\n\n<template>\n\t\n</template>",
            "Vue SFC scaffold (JavaScript)",
            0,
            source,
            offset,
            line_index,
        ));
        items.push(snippet_item(
            "vue-options",
            "<script lang=\"ts\">\nimport { defineComponent } from 'vue'\n\nexport default defineComponent({\n\t$0\n})\n</script>\n\n<template>\n\t\n</template>",
            "Vue SFC scaffold (Options API)",
            0,
            source,
            offset,
            line_index,
        ));
    }

    // Custom block snippets
    items.push(snippet_item(
        "i18n",
        "<i18n lang=\"${1:json}\">\n$0\n</i18n>",
        "Add <i18n> block",
        6,
        source,
        offset,
        line_index,
    ));

    items
}

/// Completions inside an SFC opening tag: context-sensitive attributes.
fn sfc_attribute_completions(source: &str, block: &CarrierBlockView) -> Vec<CompletionItem> {
    let ctx = parse_opening_tag(source, block);
    let existing: Vec<&str> = ctx.attrs.iter().map(|a| a.name.as_str()).collect();
    let mut items = Vec::new();

    match ctx.tag_name.as_str() {
        "script" => {
            if !existing.contains(&"setup") {
                items.push(attr_item("setup", None, "Enable <script setup> syntax"));
            }
            if !existing.contains(&"lang") {
                items.push(attr_item(
                    "lang",
                    Some("\"${1:ts}\""),
                    "Script language (ts, tsx, jsx)",
                ));
            }
            if !existing.contains(&"generic") && existing.contains(&"setup") {
                items.push(attr_item(
                    "generic",
                    Some("\"$1\""),
                    "Generic type parameters",
                ));
            }
            if !existing.contains(&"attrs") && !existing.contains(&"attributes") {
                items.push(attr_item(
                    "attrs",
                    Some("\"$1\""),
                    "Typed $attrs declaration",
                ));
            }
            if !existing.contains(&"src") {
                items.push(attr_item("src", Some("\"$1\""), "External script source"));
            }
        }
        "template" => {
            if !existing.contains(&"lang") {
                items.push(attr_item("lang", Some("\"${1:pug}\""), "Template language"));
            }
        }
        "style" => {
            if !existing.contains(&"scoped") {
                items.push(attr_item("scoped", None, "Component-scoped CSS"));
            }
            if !existing.contains(&"module") {
                items.push(attr_item("module", None, "CSS Modules"));
            }
            if !existing.contains(&"lang") {
                items.push(attr_item(
                    "lang",
                    Some("\"${1:scss}\""),
                    "Style language (scss, less, stylus)",
                ));
            }
        }
        _ => {
            if !existing.contains(&"lang") {
                items.push(attr_item("lang", Some("\"$1\""), "Block language"));
            }
        }
    }

    items
}

/// Build a root-level SFC snippet completion item.
///
/// Root SFC snippets all begin with `<` (e.g. `<script setup lang="ts">…`), so each
/// carries a `<`-anchored `text_edit` whose replace range absorbs an already-typed
/// `<` (see [`sfc_snippet_text_edit`] for the walk-back contract) — the
/// leading-`<` accounting is explicit and provider-neutral rather than left to a
/// client word heuristic. `insert_text` stays set as a fallback for clients that
/// ignore `text_edit`, and the item stays a SNIPPET with tab-stops preserved.
#[allow(clippy::too_many_arguments)]
fn snippet_item(
    label: &str,
    insert_text: &str,
    detail: &str,
    sort_priority: u32,
    source: &str,
    offset: u32,
    line_index: &LineIndex,
) -> CompletionItem {
    let text_edit = sfc_snippet_text_edit(insert_text, source, offset, line_index);
    CompletionItem {
        label: label.to_string(),
        kind: Some(CompletionItemKind::SNIPPET),
        detail: Some(detail.to_string()),
        insert_text: Some(insert_text.to_string()),
        insert_text_format: Some(InsertTextFormat::SNIPPET),
        sort_text: Some(format!("{:04}", sort_priority)),
        text_edit,
        ..Default::default()
    }
}

/// Compute the `<`-anchored replace edit for a root SFC tag snippet.
///
/// Root tag snippets (`insert_text` beginning with `<`) must supply an explicit
/// replace range that includes an immediately-preceding typed `<`, so accepting
/// the item yields a single `<`. The range walks back from the cursor over the
/// partial tag-name word (a pure cursor-range computation over ASCII tag bytes,
/// not source-text semantic inspection) and absorbs a leading `<` when present;
/// with no typed `<` the range starts at the word boundary so the snippet's own
/// `<` is the only one. Returns `None` for non-`<` snippets and `None`
/// (fail-closed) when a byte offset cannot be mapped to a `Position`.
fn sfc_snippet_text_edit(
    insert_text: &str,
    source: &str,
    offset: u32,
    line_index: &LineIndex,
) -> Option<CompletionTextEdit> {
    if !insert_text.starts_with('<') {
        return None;
    }

    let bytes = source.as_bytes();
    let cursor = offset as usize;
    if cursor > bytes.len() {
        return None;
    }

    // Walk back over the partial tag-name word (ASCII alphanumeric / `-` / `_`).
    let mut i = cursor;
    while i > 0 {
        let b = bytes[i - 1];
        if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' {
            i -= 1;
        } else {
            break;
        }
    }

    // If a typed `<` immediately precedes the partial word, absorb it; otherwise
    // start at the word start so the snippet's own `<` is the only one.
    let start_byte = if i > 0 && bytes[i - 1] == b'<' {
        i - 1
    } else {
        i
    };

    let start = line_index.offset_to_position(start_byte as u32)?;
    let end = line_index.offset_to_position(cursor as u32)?;
    Some(CompletionTextEdit::Edit(TextEdit {
        range: Range { start, end },
        new_text: insert_text.to_string(),
    }))
}

fn attr_item(name: &str, value_snippet: Option<&str>, detail: &str) -> CompletionItem {
    let (insert_text, format) = if let Some(val) = value_snippet {
        (format!("{}={}", name, val), InsertTextFormat::SNIPPET)
    } else {
        (name.to_string(), InsertTextFormat::PLAIN_TEXT)
    };
    CompletionItem {
        label: name.to_string(),
        kind: Some(CompletionItemKind::PROPERTY),
        detail: Some(detail.to_string()),
        insert_text: Some(insert_text),
        insert_text_format: Some(format),
        ..Default::default()
    }
}

// =============================================================================
// Tag Name Completions
// =============================================================================

/// Common HTML element names for tag completion.
const HTML_ELEMENTS: &[&str] = &[
    "div",
    "span",
    "p",
    "a",
    "button",
    "input",
    "form",
    "label",
    "select",
    "option",
    "textarea",
    "ul",
    "ol",
    "li",
    "table",
    "tr",
    "td",
    "th",
    "thead",
    "tbody",
    "tfoot",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "img",
    "video",
    "audio",
    "canvas",
    "svg",
    "section",
    "nav",
    "header",
    "footer",
    "main",
    "article",
    "aside",
    "details",
    "summary",
    "dialog",
    "pre",
    "code",
    "blockquote",
    "br",
    "hr",
    "strong",
    "em",
    "b",
    "i",
    "small",
    "sub",
    "sup",
];

/// Vue built-in component names for tag completion.
const VUE_BUILTINS: &[&str] = &[
    "Transition",
    "TransitionGroup",
    "KeepAlive",
    "Teleport",
    "Suspense",
    "component",
    "slot",
    "template",
];

/// Build tag name completions: HTML elements + Vue built-ins + imported components + workspace components.
pub(crate) fn tag_name_completions(
    analysis: &FileAnalysisSnapshot,
    workspace_components: Option<&[WorkspaceComponent]>,
    doc_uri: Option<&str>,
) -> Vec<CompletionItem> {
    let mut items = Vec::new();

    // HTML elements
    for &tag in HTML_ELEMENTS {
        items.push(CompletionItem {
            label: tag.to_string(),
            kind: Some(CompletionItemKind::PROPERTY),
            detail: Some("HTML element".to_string()),
            sort_text: Some(format!("2{}", tag)),
            ..Default::default()
        });
    }

    // Vue built-ins
    for &tag in VUE_BUILTINS {
        items.push(CompletionItem {
            label: tag.to_string(),
            kind: Some(CompletionItemKind::KEYWORD),
            detail: Some("Vue built-in".to_string()),
            sort_text: Some(format!("1{}", tag)),
            ..Default::default()
        });
    }

    // Imported components from template analysis
    if let Some(template) = &analysis.template {
        for comp in &template.components {
            items.push(CompletionItem {
                // Confirmed component used in the template, offered in tag position:
                // CLASS (component icon).
                label: comp.name.clone(),
                kind: Some(CompletionItemKind::CLASS),
                detail: comp.import_source.as_ref().map(|s| format!("from '{}'", s)),
                sort_text: Some(format!("0{}", comp.name)),
                ..Default::default()
            });
        }
    }

    // Uppercase bindings (component-like: PascalCase names from script)
    for binding in &analysis.bindings {
        if binding
            .name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_uppercase())
        {
            // Avoid duplicates with components already added
            if !items.iter().any(|i| i.label == binding.name) {
                items.push(CompletionItem {
                    label: binding.name.clone(),
                    // Heuristic uppercase-name binding (may NOT be a component): keep
                    // MODULE, not CLASS — only confirmed component tags earn the
                    // component (CLASS) icon, so an arbitrary `const Foo = ...` does
                    // not get a misleading component glyph.
                    kind: Some(CompletionItemKind::MODULE),
                    detail: Some("component binding".to_string()),
                    sort_text: Some(format!("0{}", binding.name)),
                    ..Default::default()
                });
            }
        }
    }

    // Non-type uppercase imports (component-like)
    for import in &analysis.imports {
        if import.is_type_only {
            continue;
        }
        for binding in &import.bindings {
            if binding.is_type_only {
                continue;
            }
            if binding
                .name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_uppercase())
                && !items.iter().any(|i| i.label == binding.name)
            {
                items.push(CompletionItem {
                    label: binding.name.clone(),
                    // Heuristic uppercase-name import (may NOT be a component): keep
                    // MODULE, not CLASS — the uppercase-first-char guess is not a
                    // confirmed component, so it must not claim the component icon.
                    kind: Some(CompletionItemKind::MODULE),
                    detail: Some(format!("from '{}'", import.source)),
                    sort_text: Some(format!("0{}", binding.name)),
                    ..Default::default()
                });
            }
        }
    }

    // Workspace components (auto-import)
    if let Some(ws_components) = workspace_components {
        let mut existing: std::collections::HashSet<String> =
            items.iter().map(|i| i.label.clone()).collect();
        for comp in ws_components {
            // Skip names already declared/imported in this file AND dedup
            // workspace-vs-workspace label collisions: two carriers can sanitize
            // to the same identifier (e.g. `Model.Named.vue` and `ModelNamed.vue`
            // both → `ModelNamed`). `build_workspace_components` sorts candidates
            // by canonical path, so the first-inserted label wins (the
            // lexicographically-first carrier); later collisions are dropped so the
            // user never sees two indistinguishable items.
            if !existing.insert(comp.name.clone()) {
                continue;
            }
            let mut data = serde_json::json!({
                "auto_import": true,
                "import_path": comp.import_path,
                "component_name": comp.name,
            });
            if let Some(uri) = doc_uri {
                data["uri"] = serde_json::Value::String(uri.to_string());
            }
            items.push(CompletionItem {
                label: comp.name.clone(),
                // Confirmed workspace component file, offered in tag position
                // (auto-import on accept): CLASS (component icon).
                kind: Some(CompletionItemKind::CLASS),
                detail: Some(format!("Auto import from '{}'", comp.import_path)),
                sort_text: Some(format!("3{}", comp.name)),
                data: Some(data),
                ..Default::default()
            });
        }
    }

    items
}

// =============================================================================
// Attribute Name Completions
// =============================================================================

/// Build attribute name completions: Vue directives + common HTML attributes + event shorthands.
fn attribute_name_completions() -> Vec<CompletionItem> {
    let mut items = Vec::new();

    // Vue directives
    let directives = [
        ("v-if", "Conditional rendering"),
        ("v-else", "Else branch for v-if"),
        ("v-else-if", "Else-if branch for v-if"),
        ("v-for", "List rendering"),
        ("v-show", "Toggle element visibility"),
        ("v-model", "Two-way data binding"),
        ("v-on", "Event listener"),
        ("v-bind", "Dynamic attribute binding"),
        ("v-slot", "Named slot"),
        ("v-html", "Set innerHTML"),
        ("v-text", "Set textContent"),
        ("v-pre", "Skip compilation for this element"),
        ("v-once", "Render only once"),
        ("v-memo", "Memoize sub-tree"),
        ("v-cloak", "Hide until compiled"),
    ];
    for (name, desc) in directives {
        items.push(CompletionItem {
            label: name.to_string(),
            kind: Some(CompletionItemKind::KEYWORD),
            detail: Some(desc.to_string()),
            sort_text: Some(format!("0{}", name)),
            ..Default::default()
        });
    }

    // Common HTML attributes
    let html_attrs = [
        ("class", "CSS class"),
        ("id", "Element ID"),
        ("style", "Inline styles"),
        ("ref", "Template ref"),
        ("key", "v-for key"),
    ];
    for (name, desc) in html_attrs {
        items.push(CompletionItem {
            label: name.to_string(),
            kind: Some(CompletionItemKind::PROPERTY),
            detail: Some(desc.to_string()),
            sort_text: Some(format!("1{}", name)),
            ..Default::default()
        });
    }

    // Event shorthands
    let events = [
        ("@click", "Click event"),
        ("@input", "Input event"),
        ("@change", "Change event"),
        ("@submit", "Submit event"),
        ("@keydown", "Keydown event"),
        ("@keyup", "Keyup event"),
        ("@mousedown", "Mousedown event"),
        ("@focus", "Focus event"),
        ("@blur", "Blur event"),
    ];
    for (name, desc) in events {
        items.push(CompletionItem {
            label: name.to_string(),
            kind: Some(CompletionItemKind::EVENT),
            detail: Some(desc.to_string()),
            insert_text: Some(format!("{}=\"$1\"", name)),
            insert_text_format: Some(InsertTextFormat::SNIPPET),
            sort_text: Some(format!("2{}", name)),
            ..Default::default()
        });
    }

    items
}

// =============================================================================
// v-model / v-bind Modifier Completions
// =============================================================================

/// v-model modifiers: lazy, number, trim
const VMODEL_MODIFIERS: &[(&str, &str)] = &[
    ("lazy", "Sync after change instead of input"),
    ("number", "Typecast input value to number"),
    ("trim", "Trim whitespace from input"),
];

/// Provide v-model modifier completions.
fn vmodel_modifier_completions() -> CompletionResult {
    let items = VMODEL_MODIFIERS
        .iter()
        .map(|(name, desc)| CompletionItem {
            label: name.to_string(),
            kind: Some(CompletionItemKind::KEYWORD),
            detail: Some(desc.to_string()),
            sort_text: Some(format!("0{}", name)),
            ..Default::default()
        })
        .collect();
    CompletionResult {
        items,
        is_incomplete: false,
    }
}

// =============================================================================
// CSS Class Attribute Completions
// =============================================================================

/// Offer CSS class completions when cursor is inside a `class="..."` or `:class` attribute.
///
/// Returns `is_incomplete: true` so VS Code re-queries on every keystroke for live filtering.
fn class_attribute_completions(
    offset: usize,
    source: &str,
    analysis: &FileAnalysisSnapshot,
) -> Option<CompletionResult> {
    let template = analysis.template.as_deref()?;

    // Check if cursor is inside a class attribute value
    for element in &template.elements {
        for attr in &element.attributes {
            if (offset as u32) < attr.span.start || (offset as u32) >= attr.span.end {
                continue;
            }
            if attr.name != "class" {
                continue;
            }

            let attr_text = &source[attr.span.start as usize..attr.span.end as usize];

            if attr.is_dynamic {
                // Dynamic :class — check if cursor is inside a quoted string within the expression
                if let Some(eq_pos) = attr_text.find('=') {
                    let after_eq = &attr_text[eq_pos + 1..];
                    // Find outer quote
                    if let Some(q_pos) = after_eq.find(['"', '\'']) {
                        let outer_quote = after_eq.as_bytes()[q_pos];
                        let val_start = attr.span.start as usize + eq_pos + 1 + q_pos + 1;
                        let cursor_in_expr = offset.saturating_sub(val_start);
                        let value = attr.value.as_deref().unwrap_or("");

                        // Walk expression to find if cursor is inside an inner quoted string
                        if is_cursor_in_inner_string(value, cursor_in_expr, outer_quote) {
                            return Some(build_class_completions(analysis, source, offset));
                        }
                    }
                }
            } else {
                // Static class="..." — check if cursor is in the value portion
                let value = match attr.value.as_ref() {
                    Some(v) => v,
                    None => continue,
                };
                if let Some(val_offset) = attr_text.find(value.as_str()) {
                    let val_start = attr.span.start as usize + val_offset;
                    let val_end = val_start + value.len();
                    if offset >= val_start && offset <= val_end {
                        return Some(build_class_completions(analysis, source, offset));
                    }
                }
            }
        }
    }

    None
}

/// Check if the cursor is inside a quoted string within a `:class` expression.
fn is_cursor_in_inner_string(expr: &str, cursor_pos: usize, outer_quote: u8) -> bool {
    let bytes = expr.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        let b = bytes[i];
        if b == outer_quote {
            // End of expression, not inside a string
            return false;
        }
        if b == b'\'' || b == b'"' {
            let quote = b;
            let start = i + 1;
            i += 1;
            while i < len && bytes[i] != quote {
                if bytes[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
            // Cursor is between start and i (the closing quote)?
            if cursor_pos >= start && cursor_pos <= i {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// Build CSS class completion items from all style blocks.
fn build_class_completions(
    analysis: &FileAnalysisSnapshot,
    _source: &str,
    _offset: usize,
) -> CompletionResult {
    let mut seen = std::collections::HashSet::new();
    let mut items = Vec::new();

    for style in analysis.styles.iter() {
        if let Some(css) = &style.css {
            for cls in &css.classes {
                if seen.insert(cls.name.clone()) {
                    items.push(CompletionItem {
                        label: cls.name.clone(),
                        kind: Some(CompletionItemKind::VALUE),
                        detail: Some("scoped CSS".into()),
                        sort_text: Some(format!("z{}", cls.name)),
                        ..Default::default()
                    });
                }
            }
        }
    }

    CompletionResult {
        items,
        is_incomplete: true,
    }
}

/// Completions available in `<script setup>` context.
fn script_completions(analysis: &FileAnalysisSnapshot) -> Vec<CompletionItem> {
    let mut items = Vec::new();

    // Offer existing bindings (sort prefix "0" = highest priority)
    for binding in &analysis.bindings {
        items.push(CompletionItem {
            label: binding.name.clone(),
            kind: Some(binding_completion_kind(&binding.kind)),
            detail: Some(binding_detail(binding)),
            sort_text: Some(format!("0{}", binding.name)),
            ..Default::default()
        });
    }

    // Offer imports (sort prefix "1" = below locals, above globals)
    for import in &analysis.imports {
        for binding in &import.bindings {
            items.push(CompletionItem {
                label: binding.name.clone(),
                kind: Some(if binding.is_type_only || import.is_type_only {
                    CompletionItemKind::TYPE_PARAMETER
                } else {
                    CompletionItemKind::MODULE
                }),
                detail: Some(format!("from '{}'", import.source)),
                sort_text: Some(format!("1{}", binding.name)),
                ..Default::default()
            });
        }
    }

    // Filter out generated carrier identifiers
    items.retain(|item| !verter_compiler::framework_common::is_generated_identifier(&item.label));

    items
}

/// Extra completions for script context in SSR projects.
///
/// Boosts `onServerPrefetch` and `import.meta.server/client` patterns.
fn ssr_script_completions() -> Vec<CompletionItem> {
    vec![
        CompletionItem {
            label: "onServerPrefetch".to_string(),
            kind: Some(CompletionItemKind::FUNCTION),
            detail: Some("SSR data-fetching hook (from 'vue')".to_string()),
            sort_text: Some("0onServerPrefetch".to_string()),
            insert_text: Some("onServerPrefetch(async () => {\n\t$0\n})".to_string()),
            insert_text_format: Some(InsertTextFormat::SNIPPET),
            ..Default::default()
        },
        CompletionItem {
            label: "import.meta.server".to_string(),
            kind: Some(CompletionItemKind::KEYWORD),
            detail: Some("true during SSR, false on client".to_string()),
            sort_text: Some("0import.meta.server".to_string()),
            ..Default::default()
        },
        CompletionItem {
            label: "import.meta.client".to_string(),
            kind: Some(CompletionItemKind::KEYWORD),
            detail: Some("true on client, false during SSR".to_string()),
            sort_text: Some("0import.meta.client".to_string()),
            ..Default::default()
        },
    ]
}

/// Extra tag name completions for template context in SSR projects.
fn ssr_tag_name_completions() -> Vec<CompletionItem> {
    vec![CompletionItem {
        label: "ClientOnly".to_string(),
        kind: Some(CompletionItemKind::CLASS),
        detail: Some("Render children only on client side".to_string()),
        sort_text: Some("0ClientOnly".to_string()),
        insert_text: Some("ClientOnly>\n\t$0\n</ClientOnly>".to_string()),
        insert_text_format: Some(InsertTextFormat::SNIPPET),
        ..Default::default()
    }]
}

/// Completions available in `<template>` context.
///
/// Offers all script-setup bindings that are available in the template scope.
fn template_completions(
    analysis: &FileAnalysisSnapshot,
    workspace_components: Option<&[WorkspaceComponent]>,
    doc_uri: Option<&str>,
    offset: Option<u32>,
) -> Vec<CompletionItem> {
    let mut items = Vec::new();

    // All bindings from script setup are available in template
    for binding in &analysis.bindings {
        let mut item = CompletionItem {
            label: binding.name.clone(),
            kind: Some(binding_completion_kind(&binding.kind)),
            detail: Some(binding_detail(binding)),
            ..Default::default()
        };

        // Add reactivity indicator
        let reactivity_tag = match binding.reactivity_kind {
            verter_session_query::analysis::types::ReactivityKind::Ref => Some("ref"),
            verter_session_query::analysis::types::ReactivityKind::Computed => Some("computed"),
            verter_session_query::analysis::types::ReactivityKind::Reactive => Some("reactive"),
            verter_session_query::analysis::types::ReactivityKind::MaybeRef => Some("maybe-ref"),
            verter_session_query::analysis::types::ReactivityKind::Mutable => Some("mutable"),
            verter_session_query::analysis::types::ReactivityKind::None => {
                if binding.is_reactive {
                    Some("reactive")
                } else {
                    None
                }
            }
        };
        if let Some(tag) = reactivity_tag {
            item.detail = Some(format!("{} ({tag})", item.detail.unwrap_or_default()));
        }

        items.push(item);
    }

    // Non-type imports are also available in template
    for import in &analysis.imports {
        if import.is_type_only {
            continue;
        }
        for binding in &import.bindings {
            if binding.is_type_only {
                continue;
            }
            items.push(CompletionItem {
                label: binding.name.clone(),
                kind: Some(CompletionItemKind::MODULE),
                detail: Some(format!("from '{}'", import.source)),
                ..Default::default()
            });
        }
    }

    // Macro result bindings are available too
    for mac in analysis.macros.iter() {
        if let Some(ref name) = mac.binding_name {
            items.push(CompletionItem {
                label: name.clone(),
                kind: Some(CompletionItemKind::VARIABLE),
                detail: Some(format!("{}()", macro_kind_label(&mac.kind))),
                ..Default::default()
            });
        }
    }

    // Workspace components available for auto-import.
    // Only add components not already imported/declared in this file.
    if let Some(ws_components) = workspace_components {
        let mut existing_labels: std::collections::HashSet<String> =
            items.iter().map(|i| i.label.clone()).collect();
        for comp in ws_components {
            // Skip names already in scope AND dedup workspace-vs-workspace label
            // collisions first-wins (lex-first carrier, since
            // `build_workspace_components` sorts by canonical path) — same contract
            // as `tag_name_completions`.
            if !existing_labels.insert(comp.name.clone()) {
                continue;
            }
            let mut data = serde_json::json!({
                "auto_import": true,
                "import_path": comp.import_path,
                "component_name": comp.name,
            });
            if let Some(uri) = doc_uri {
                data["uri"] = serde_json::Value::String(uri.to_string());
            }
            items.push(CompletionItem {
                label: comp.name.clone(),
                // This auto-import item is offered in EXPRESSION / INTERPOLATION
                // scope ({{ }} / bound attr value), NOT a component-tag position, so
                // it is referenced as a value binding, not inserted as a `<Tag>`.
                // Keep MODULE — CLASS is reserved for genuine tag-position component
                // completions (see `tag_name_completions`).
                kind: Some(CompletionItemKind::MODULE),
                detail: Some(format!("Auto import from '{}'", comp.import_path)),
                sort_text: Some(format!("z{}", comp.name)), // Sort after local items
                data: Some(data),
                ..Default::default()
            });
        }
    }

    // V-for scoped variables available at cursor position
    if let (Some(offset), Some(template)) = (offset, &analysis.template) {
        for el in &template.elements {
            if let Some(ref vf) = el.v_for {
                if offset >= el.span.start && offset < el.span.end {
                    for name in extract_vfor_variable_names(&vf.variable) {
                        items.push(CompletionItem {
                            label: name.to_string(),
                            kind: Some(CompletionItemKind::VARIABLE),
                            detail: Some("v-for variable".to_string()),
                            ..Default::default()
                        });
                    }
                    if let Some(ref idx) = vf.index {
                        items.push(CompletionItem {
                            label: idx.clone(),
                            kind: Some(CompletionItemKind::VARIABLE),
                            detail: Some("v-for index".to_string()),
                            ..Default::default()
                        });
                    }
                }
            }
        }
    }

    // Filter out generated carrier identifiers
    items.retain(|item| !verter_compiler::framework_common::is_generated_identifier(&item.label));

    // Deduplicate by label
    items.sort_by(|a, b| a.label.cmp(&b.label));
    items.dedup_by(|a, b| a.label == b.label);

    items
}

/// Extract identifier names from a v-for variable pattern.
/// Handles simple names (`item`), destructured objects (`{ name, email }`),
/// and destructured arrays (`[first, second]`).
fn extract_vfor_variable_names(pattern: &str) -> Vec<&str> {
    let trimmed = pattern.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        trimmed
            .trim_matches(|c| c == '{' || c == '}' || c == '[' || c == ']')
            .split(',')
            .map(|s| s.trim())
            .filter(|s| {
                !s.is_empty()
                    && s.chars()
                        .next()
                        .is_some_and(|c| c.is_alphabetic() || c == '_')
            })
            .collect()
    } else {
        vec![trimmed]
    }
}

fn binding_completion_kind(
    kind: &verter_session_query::analysis::types::AnalyzedBindingKind,
) -> CompletionItemKind {
    match kind {
        verter_session_query::analysis::types::AnalyzedBindingKind::Const => {
            CompletionItemKind::VARIABLE
        }
        verter_session_query::analysis::types::AnalyzedBindingKind::Let
        | verter_session_query::analysis::types::AnalyzedBindingKind::Var => {
            CompletionItemKind::VARIABLE
        }
        verter_session_query::analysis::types::AnalyzedBindingKind::Function
        | verter_session_query::analysis::types::AnalyzedBindingKind::AsyncFunction => {
            CompletionItemKind::FUNCTION
        }
        verter_session_query::analysis::types::AnalyzedBindingKind::Class => {
            CompletionItemKind::CLASS
        }
    }
}

fn binding_detail(binding: &verter_session_query::analysis::types::AnalyzedBinding) -> String {
    let kind = match binding.kind {
        verter_session_query::analysis::types::AnalyzedBindingKind::Const => "const",
        verter_session_query::analysis::types::AnalyzedBindingKind::Let => "let",
        verter_session_query::analysis::types::AnalyzedBindingKind::Var => "var",
        verter_session_query::analysis::types::AnalyzedBindingKind::Function => "function",
        verter_session_query::analysis::types::AnalyzedBindingKind::AsyncFunction => {
            "async function"
        }
        verter_session_query::analysis::types::AnalyzedBindingKind::Class => "class",
    };
    kind.to_string()
}

// =============================================================================
// Event Modifier Completions
// =============================================================================

use crate::features::event_modifiers::{
    is_keyboard_event, is_mouse_button_event, KEY_MODIFIERS, MOUSE_BUTTON_MODIFIERS,
    RUNTIME_MODIFIERS, SYSTEM_MODIFIERS,
};

/// Provide event modifier completions for a given event name.
/// The event name is determined by the cursor context module.
fn event_modifier_completions_for(event_name: &str) -> CompletionResult {
    // Event-family classification is shared with hover (see `event_modifiers`) so the
    // two surfaces never disagree on which modifiers apply to which events.
    let is_keyboard = is_keyboard_event(event_name);
    let is_mouse_button = is_mouse_button_event(event_name);

    let mut items = Vec::new();

    // Runtime modifiers (all events)
    for (name, desc) in RUNTIME_MODIFIERS {
        items.push(CompletionItem {
            label: name.to_string(),
            kind: Some(CompletionItemKind::KEYWORD),
            detail: Some(desc.to_string()),
            sort_text: Some(format!("0{}", name)),
            ..Default::default()
        });
    }

    // System modifiers (all events)
    for (name, desc) in SYSTEM_MODIFIERS {
        items.push(CompletionItem {
            label: name.to_string(),
            kind: Some(CompletionItemKind::KEYWORD),
            detail: Some(desc.to_string()),
            sort_text: Some(format!("1{}", name)),
            ..Default::default()
        });
    }

    // Key modifiers (keyboard events only)
    if is_keyboard {
        for (name, desc) in KEY_MODIFIERS {
            items.push(CompletionItem {
                label: name.to_string(),
                kind: Some(CompletionItemKind::KEYWORD),
                detail: Some(desc.to_string()),
                sort_text: Some(format!("2{}", name)),
                ..Default::default()
            });
        }
    }

    // Mouse button modifiers (click/mouse button events)
    if is_mouse_button {
        for (name, desc) in MOUSE_BUTTON_MODIFIERS {
            items.push(CompletionItem {
                label: name.to_string(),
                kind: Some(CompletionItemKind::KEYWORD),
                detail: Some(desc.to_string()),
                sort_text: Some(format!("2{}", name)),
                ..Default::default()
            });
        }
    }

    CompletionResult {
        items,
        is_incomplete: false,
    }
}

// =============================================================================
// Component Prop Completions
// =============================================================================

/// Detect if cursor is inside a component's opening tag and offer prop/event completions.
///
/// Scans backward from cursor to find `<ComponentName`, verifies we're still in the
/// opening tag (not past `>`), then looks up the component's prop/emit definitions.
#[allow(clippy::type_complexity)]
fn component_prop_completions(
    offset: usize,
    markup_facts: Option<&[MarkupOpenTagFact]>,
    context_tag_name: &str,
    analysis: &FileAnalysisSnapshot,
    resolve_component: Option<&dyn Fn(&str, Option<&str>) -> Option<FileAnalysisSnapshot>>,
    existing_attrs: &[String],
    carrier_language: Option<CarrierTemplateLanguage>,
) -> Option<Vec<CompletionItem>> {
    // Find which component's opening tag contains the cursor
    let component_name =
        find_component_at_cursor(offset, markup_facts, context_tag_name, analysis)?;

    // Prefer the analyzed component usage. During an incomplete opening tag the
    // template parser may not retain that usage yet, so fall back to the script
    // import whose local binding matches the structurally scanned tag name.
    let comp_usage = analysis
        .template
        .as_deref()
        .into_iter()
        .flat_map(|template| template.components.iter())
        .find(|c| c.name == component_name || to_kebab_case(&c.name) == component_name);
    let imported_binding = analysis.imports.iter().find_map(|import| {
        import
            .bindings
            .iter()
            .find(|binding| {
                binding.name == component_name || to_kebab_case(&binding.name) == component_name
            })
            .map(|binding| (import.source.as_str(), binding.name.as_str()))
    });
    let (import_source, resolved_component_name) = if let Some(usage) = comp_usage {
        (usage.import_source.as_deref()?, usage.name.as_str())
    } else {
        imported_binding?
    };

    // Resolve the component's analysis (pass component name for barrel re-export following)
    let resolve_fn = resolve_component?;
    let child_analysis = resolve_fn(import_source, Some(resolved_component_name))?;
    // Attribute syntax is owned by the PARENT template language. Import
    // spelling is not a framework discriminator: extensionless resolution and
    // barrel re-exports can both terminate at a Svelte child.
    let uses_svelte_syntax = carrier_language == Some(CarrierTemplateLanguage::Svelte);

    let mut items = Vec::new();

    // Collect already-used prop/event names on THIS element (not all usages of the component)
    // to avoid offering duplicates. existing_attrs comes from cursor_context and contains
    // only the attributes on the specific element at the cursor position.
    let used_props: std::collections::HashSet<&str> =
        existing_attrs.iter().map(|s| s.as_str()).collect();

    // --- Props ---
    // Try template.prop_definitions first (future type-provider enrichment),
    // fall back to macro prop_fields from defineProps.
    let child_template = child_analysis.template.as_deref();
    let has_prop_defs = child_template.is_some_and(|t| !t.prop_definitions.is_empty());

    if let (true, Some(child_template)) = (has_prop_defs, child_template) {
        for prop_def in &child_template.prop_definitions {
            let label = if uses_svelte_syntax {
                prop_def.name.clone()
            } else {
                to_kebab_case(&prop_def.name)
            };
            if used_props.contains(prop_def.name.as_str()) || used_props.contains(label.as_str()) {
                continue;
            }
            let mut detail_parts = Vec::new();
            if let Some(ref ty) = prop_def.type_annotation {
                detail_parts.push(ty.clone());
            }
            if prop_def.is_required {
                detail_parts.push("required".to_string());
            }
            if prop_def.has_default {
                detail_parts.push("has default".to_string());
            }

            let insert_text = if prop_def.is_boolean {
                Some(label.clone())
            } else if uses_svelte_syntax {
                Some(format!("{}={{$1}}", label))
            } else {
                Some(format!(":{}=\"$1\"", label))
            };

            items.push(CompletionItem {
                label: label.clone(),
                kind: Some(CompletionItemKind::PROPERTY),
                detail: if detail_parts.is_empty() {
                    Some("prop".to_string())
                } else {
                    Some(detail_parts.join(", "))
                },
                insert_text,
                insert_text_format: Some(InsertTextFormat::SNIPPET),
                sort_text: Some(format!("0{}", label)),
                ..Default::default()
            });
        }
    } else {
        // Fall back to macro prop_fields
        for m in child_analysis.macros.iter() {
            if m.kind == verter_session_query::analysis::types::AnalyzedMacroKind::DefineProps {
                for field in &m.prop_fields {
                    let label = if uses_svelte_syntax {
                        field.name.clone()
                    } else {
                        to_kebab_case(&field.name)
                    };
                    if used_props.contains(field.name.as_str())
                        || used_props.contains(label.as_str())
                    {
                        continue;
                    }
                    items.push(CompletionItem {
                        label: label.clone(),
                        kind: Some(CompletionItemKind::PROPERTY),
                        detail: Some("prop".to_string()),
                        insert_text: Some(if uses_svelte_syntax {
                            format!("{}={{$1}}", label)
                        } else {
                            format!(":{}=\"$1\"", label)
                        }),
                        insert_text_format: Some(InsertTextFormat::SNIPPET),
                        sort_text: Some(format!("0{}", label)),
                        ..Default::default()
                    });
                }
            }
        }
    }

    // --- Events ---
    // Try template.emit_definitions first, fall back to macro emit_fields.
    let has_emit_defs = child_template.is_some_and(|t| !t.emit_definitions.is_empty());

    if let (true, Some(child_template)) = (has_emit_defs, child_template) {
        for emit_def in &child_template.emit_definitions {
            let event_name = &emit_def.event_name;
            let label = format!("@{}", to_kebab_case(event_name));
            let insert_text = Some(format!("@{}=\"$1\"", to_kebab_case(event_name)));

            items.push(CompletionItem {
                label,
                kind: Some(CompletionItemKind::EVENT),
                detail: Some("event".to_string()),
                insert_text,
                insert_text_format: Some(InsertTextFormat::SNIPPET),
                sort_text: Some(format!("1{}", event_name)),
                ..Default::default()
            });
        }
    } else {
        // Fall back to macro emit_fields
        for m in child_analysis.macros.iter() {
            if m.kind == verter_session_query::analysis::types::AnalyzedMacroKind::DefineEmits {
                for field in &m.emit_fields {
                    let label = format!("@{}", to_kebab_case(&field.name));
                    let insert_text = Some(format!("@{}=\"$1\"", to_kebab_case(&field.name)));

                    items.push(CompletionItem {
                        label,
                        kind: Some(CompletionItemKind::PROPERTY),
                        detail: Some("event".to_string()),
                        insert_text,
                        insert_text_format: Some(InsertTextFormat::SNIPPET),
                        sort_text: Some(format!("1{}", field.name)),
                        ..Default::default()
                    });
                }
            }
        }
    }

    if items.is_empty() {
        return None;
    }

    Some(items)
}

// =============================================================================
// D5 — slot-name completion (Vue `v-slot`/`#`, Svelte `{#snippet}`/`{@render}`)
// =============================================================================

/// Resolve the component usage that owns the slot attribute at `offset`:
/// the component element itself for `<MyComp #|>`, or the parent component
/// element for `<template #|>`. Returns the usage plus the used slot names
/// recorded on it.
fn slot_owner_component<'a>(
    offset: usize,
    markup_facts: Option<&[MarkupOpenTagFact]>,
    template: &'a verter_session_query::analysis::template::TemplateAnalysisSnapshot,
    tag_name: &str,
    is_component: bool,
) -> Option<&'a verter_session_query::analysis::template::TemplateComponentUsage> {
    if is_component && tag_name != "template" {
        return template.components.iter().find(|component| {
            component.name == tag_name
                || to_kebab_case(&component.name) == tag_name
                || component.name == to_pascal_case(tag_name)
        });
    }
    // `<template #…>`: typed parent walk — the template element whose open-tag
    // region contains the offset, then its parent component element.
    let offset32 = offset as u32;
    let owner_element = template.elements.iter().find(|el| {
        el.tag == "template"
            && offset32 >= el.span.start
            && offset32 < el.tag_span_end.max(el.span.start + 1)
    });
    if let Some(el) = owner_element {
        let parent = el
            .parent_index
            .and_then(|idx| template.elements.get(idx as usize));
        if let Some(parent) = parent {
            if parent.is_component {
                if let Some(component) = template.components.iter().find(|component| {
                    component.name == parent.tag || component.name == to_pascal_case(&parent.tag)
                }) {
                    return Some(component);
                }
            }
        }
    }
    // Incomplete-parse recovery: the registered markup arena (re-parsed on
    // every document change) still owns the slot tag's opening span. Walk its
    // parent chain — stepping over non-component ancestors — for the nearest
    // element whose name matches a recorded component usage. Raw source is
    // never scanned for tag delimiters.
    let facts = markup_facts?;
    let own = if is_component {
        markup_open_tag_at(facts, offset as u32)
    } else {
        markup_element_at(facts, offset as u32)
    }?;
    let own_fact = &facts[own];
    if own_fact.name.as_deref() != Some("template") {
        let name = own_fact.name.as_deref()?;
        return template.components.iter().find(|component| {
            component.name == name
                || to_kebab_case(&component.name) == name
                || component.name == to_pascal_case(name)
        });
    }
    let mut ancestor = own_fact.parent;
    while let Some(index) = ancestor {
        let fact = &facts[index];
        ancestor = fact.parent;
        let Some(name) = fact.name.as_deref() else {
            continue;
        };
        let matched = template.components.iter().find(|component| {
            component.name == name
                || to_kebab_case(&component.name) == name
                || component.name == to_pascal_case(name)
        });
        if matched.is_some() {
            return matched;
        }
    }
    None
}

/// The tag OWNING the slot attribute being typed, recovered from the
/// registered markup arena while the semantic parse has not retained the
/// usage: the component tag itself for `<MyComp #|>`, or the nearest enclosing
/// component element for `<template #|>`. Non-component ancestors (lowercase
/// elements like `<span>`) are never slot owners and are stepped over. Raw
/// source is never scanned for tag delimiters — decoy `<Tag` literals inside
/// attribute strings cannot fabricate an owner.
fn slot_owner_tag_name(
    offset: usize,
    markup_facts: Option<&[MarkupOpenTagFact]>,
    is_component: bool,
    analysis: &FileAnalysisSnapshot,
) -> Option<String> {
    let facts = markup_facts?;
    let is_component_tag = |name: &str| {
        name.bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_uppercase())
            || analysis.imports.iter().any(|import| {
                import
                    .bindings
                    .iter()
                    .any(|binding| binding.name == name || to_kebab_case(&binding.name) == name)
            })
    };
    let own = markup_open_tag_at(facts, offset as u32)?;
    let own_fact = &facts[own];
    if is_component {
        let name = own_fact.name.as_deref()?;
        return is_component_tag(name).then(|| name.to_string());
    }
    let mut ancestor = own_fact.parent;
    while let Some(index) = ancestor {
        let fact = &facts[index];
        ancestor = fact.parent;
        let Some(name) = fact.name.as_deref() else {
            continue;
        };
        if is_component_tag(name) {
            return Some(name.to_string());
        }
    }
    None
}

/// D5: slot-name completion for `<template #|>` / `<template v-slot:|>` /
/// `<MyComp #|>` — server-owned items from the CHILD's declared slots surface
/// (defineSlots fields, template defined-slots fallback), never a document
/// word fallback. Already-used slot names are filtered with Vue's kebab↔camel
/// equivalence; `default` is offered while unused and undeclared.
#[allow(clippy::type_complexity)]
fn slot_name_completions(
    offset: usize,
    analysis: &FileAnalysisSnapshot,
    resolve_component: Option<&dyn Fn(&str, Option<&str>) -> Option<FileAnalysisSnapshot>>,
    tag_name: &str,
    is_component: bool,
    structure: Option<&RegisteredFileStructure>,
) -> Option<Vec<CompletionItem>> {
    let markup_facts = structure.map(project_markup_open_tags);
    let template = analysis.template.as_deref();
    let component = template.and_then(|template| {
        slot_owner_component(
            offset,
            markup_facts.as_deref(),
            template,
            tag_name,
            is_component,
        )
    });
    // While the slot tag is still being typed the error-tolerant parse may
    // drop the component usage entirely; recover the owner through the script
    // import whose local binding matches the arena-recovered tag (the same
    // recovery component prop completion uses for incomplete tags).
    let owner_tag = component
        .map(|usage| usage.name.clone())
        .or_else(|| slot_owner_tag_name(offset, markup_facts.as_deref(), is_component, analysis))?;
    let (import_source, resolved_name) = if let Some(usage) = component {
        (usage.import_source.as_deref()?, usage.name.as_str())
    } else {
        analysis.imports.iter().find_map(|import| {
            import
                .bindings
                .iter()
                .find(|binding| {
                    binding.name == owner_tag || to_kebab_case(&binding.name) == owner_tag
                })
                .map(|binding| (import.source.as_str(), binding.name.as_str()))
        })?
    };
    let resolve_fn = resolve_component?;
    let child_analysis = resolve_fn(import_source, Some(resolved_name))?;

    // Already-used slot names: the usage's recorded slots plus sibling
    // `<template #x>` slot directives under the same parent element. Both are
    // typed facts that exist only while the parse retains the usage; in a
    // mid-typing broken-parse window the filter degrades to "all declared
    // slots offered" rather than guessing from source text.
    let mut used: Vec<String> = component
        .map(|usage| usage.slots_used.clone())
        .unwrap_or_default();
    if let Some(template) = template {
        let offset32 = offset as u32;
        let owner_parent_idx = template
            .elements
            .iter()
            .position(|el| {
                el.tag == "template"
                    && offset32 >= el.span.start
                    && offset32 < el.tag_span_end.max(el.span.start + 1)
            })
            .and_then(|idx| template.elements[idx].parent_index)
            .map(|idx| idx as usize);
        if let Some(parent_idx) = owner_parent_idx {
            for el in &template.elements {
                if el.parent_index.map(|idx| idx as usize) != Some(parent_idx) {
                    continue;
                }
                for dir in &el.directives {
                    if dir.name == "slot" {
                        used.push(
                            dir.argument
                                .clone()
                                .unwrap_or_else(|| "default".to_string()),
                        );
                    }
                }
            }
        }
    }
    let is_used = |name: &str| {
        used.iter()
            .any(|used_name| name_match_rank(name, used_name).is_some())
    };

    let mut items = Vec::new();
    let mut declared_default = false;
    for mac in child_analysis.macros.iter() {
        if mac.kind != verter_session_query::analysis::types::AnalyzedMacroKind::DefineSlots {
            continue;
        }
        for field in &mac.slot_fields {
            if field.name == "default" {
                declared_default = true;
            }
            if is_used(&field.name) {
                continue;
            }
            let props = if field.bindings.is_empty() {
                String::new()
            } else {
                format!(
                    "(props: {{ {} }})",
                    field
                        .bindings
                        .iter()
                        .map(|binding| {
                            format!(
                                "{}: {}",
                                binding.name,
                                binding.type_annotation.as_deref().unwrap_or("unknown")
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("; ")
                )
            };
            let return_type = field.return_type.as_deref().unwrap_or("any");
            let name = field.name.clone();
            items.push(CompletionItem {
                label: name.clone(),
                kind: Some(CompletionItemKind::FIELD),
                detail: Some(format!("(slot) {name}{props}: {return_type}")),
                documentation: field
                    .description
                    .clone()
                    .map(tower_lsp_server::ls_types::Documentation::String),
                insert_text: Some(name.clone()),
                sort_text: Some(format!("0{name}")),
                ..Default::default()
            });
        }
    }
    if items.is_empty() {
        // Fallback: the child's template-defined slots (untyped names).
        if let Some(child_template) = child_analysis.template.as_deref() {
            for slot in &child_template.defined_slots {
                if slot.name == "default" {
                    declared_default = true;
                }
                if is_used(&slot.name) {
                    continue;
                }
                items.push(CompletionItem {
                    label: slot.name.clone(),
                    kind: Some(CompletionItemKind::FIELD),
                    detail: Some("slot".to_string()),
                    insert_text: Some(slot.name.clone()),
                    sort_text: Some(format!("0{}", slot.name)),
                    ..Default::default()
                });
            }
        }
    }
    if !declared_default && !is_used("default") {
        items.push(CompletionItem {
            label: "default".to_string(),
            kind: Some(CompletionItemKind::FIELD),
            detail: Some("default slot".to_string()),
            insert_text: Some("default".to_string()),
            sort_text: Some("0default".to_string()),
            ..Default::default()
        });
    }
    if items.is_empty() {
        return None;
    }
    Some(items)
}

/// D5 Svelte: `{#snippet |` inside a component completes the snippet-slot
/// names the CHILD accepts — its snippet-typed props (e.g.
/// `header?: import("svelte").Snippet<…>`) — with used slots filtered.
#[allow(clippy::type_complexity)]
fn svelte_snippet_slot_completions(
    offset: usize,
    analysis: &FileAnalysisSnapshot,
    resolve_component: Option<&dyn Fn(&str, Option<&str>) -> Option<FileAnalysisSnapshot>>,
    tag_name: &str,
    structure: Option<&RegisteredFileStructure>,
) -> Option<Vec<CompletionItem>> {
    let template = analysis.template.as_deref();
    let component = template.and_then(|template| {
        template.components.iter().find(|component| {
            component.name == tag_name
                || to_kebab_case(&component.name) == tag_name
                || component.name == to_pascal_case(tag_name)
        })
    });
    let markup_facts = structure.map(project_markup_open_tags);
    let component = component.or_else(|| {
        template.and_then(|template| {
            slot_owner_component(offset, markup_facts.as_deref(), template, tag_name, true)
        })
    });
    let owner_tag = component
        .map(|component| component.name.clone())
        .or_else(|| {
            structure.and_then(|structure| nearest_component_ancestor_tag(structure, offset as u32))
        })?;
    let (import_source, resolved_name) = if let Some(component) = component {
        (component.import_source.as_deref()?, component.name.as_str())
    } else {
        analysis.imports.iter().find_map(|import| {
            import
                .bindings
                .iter()
                .find(|binding| {
                    binding.name == owner_tag || to_kebab_case(&binding.name) == owner_tag
                })
                .map(|binding| (import.source.as_str(), binding.name.as_str()))
        })?
    };
    let resolve_fn = resolve_component?;
    let child_analysis = resolve_fn(import_source, Some(resolved_name))?;

    let is_used = |name: &str| {
        component.is_some_and(|component| component.slots_used.iter().any(|used| used == name))
    };
    let mut items = Vec::new();
    let mut seen = std::collections::HashSet::new();
    if let Some(child_template) = child_analysis.template.as_deref() {
        for prop_def in &child_template.prop_definitions {
            let verter_type_expr::PropCallableRole::SvelteSnippet { .. } = &prop_def.callable_role
            else {
                continue;
            };
            if is_used(&prop_def.name) {
                continue;
            }
            seen.insert(prop_def.name.clone());
            items.push(CompletionItem {
                label: prop_def.name.clone(),
                kind: Some(CompletionItemKind::FIELD),
                detail: prop_def
                    .type_annotation
                    .clone()
                    .or_else(|| Some("snippet".to_string())),
                insert_text: Some(prop_def.name.clone()),
                sort_text: Some(format!("0{}", prop_def.name)),
                ..Default::default()
            });
        }
        for slot in &child_template.defined_slots {
            if is_used(&slot.name) || !seen.insert(slot.name.clone()) {
                continue;
            }
            items.push(CompletionItem {
                label: slot.name.clone(),
                kind: Some(CompletionItemKind::FIELD),
                detail: Some("slot".to_string()),
                insert_text: Some(slot.name.clone()),
                sort_text: Some(format!("0{}", slot.name)),
                ..Default::default()
            });
        }
    }
    if items.is_empty() {
        return None;
    }
    Some(items)
}

/// D5 Svelte: `{@render |}` completes the in-scope snippet names — local
/// `{#snippet}` declarations (typed template IR) plus the component's own
/// snippet-typed props.
fn svelte_render_callee_completions(
    analysis: &FileAnalysisSnapshot,
) -> Option<Vec<CompletionItem>> {
    let template = analysis.template.as_deref()?;
    let mut items = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for snippet in &template.snippet_definitions {
        if !seen.insert(snippet.name.clone()) {
            continue;
        }
        let detail = snippet
            .params_text
            .as_deref()
            .map(|params| format!("({params})"))
            .unwrap_or_else(|| "()".to_string());
        items.push(CompletionItem {
            label: snippet.name.clone(),
            kind: Some(CompletionItemKind::FUNCTION),
            detail: Some(format!("snippet {}{detail}", snippet.name)),
            insert_text: Some(snippet.name.clone()),
            sort_text: Some(format!("0{}", snippet.name)),
            ..Default::default()
        });
    }
    for prop_def in &template.prop_definitions {
        let verter_type_expr::PropCallableRole::SvelteSnippet { .. } = &prop_def.callable_role
        else {
            continue;
        };
        if !seen.insert(prop_def.name.clone()) {
            continue;
        }
        items.push(CompletionItem {
            label: prop_def.name.clone(),
            kind: Some(CompletionItemKind::FUNCTION),
            detail: prop_def
                .type_annotation
                .clone()
                .or_else(|| Some("snippet prop".to_string())),
            insert_text: Some(prop_def.name.clone()),
            sort_text: Some(format!("1{}", prop_def.name)),
            ..Default::default()
        });
    }
    if items.is_empty() {
        return None;
    }
    Some(items)
}

/// Find the component whose OPENING tag owns the cursor. The registered
/// markup arena is the primary authority: the innermost parser-identified
/// opening span containing the offset supplies the tag anchor and name. When
/// the parser has not retained the mid-typed tag (an unterminated opening at
/// the edit point), the CLASSIFIER-supplied context tag name is the recovery
/// — this function never scans raw source for `<`, so a decoy tag inside an
/// attribute string cannot fabricate a component.
fn find_component_at_cursor(
    offset: usize,
    markup_facts: Option<&[MarkupOpenTagFact]>,
    context_tag_name: &str,
    analysis: &FileAnalysisSnapshot,
) -> Option<String> {
    let arena_name = markup_facts.and_then(|facts| {
        let fact = &facts[markup_open_tag_at(facts, offset as u32)?];
        // Only an attribute-position cursor (past the tag name) owns props.
        if offset as u32 <= fact.name_end {
            return None;
        }
        fact.name.clone()
    });
    let tag_name = match arena_name.as_deref() {
        Some(name) => name,
        None if !context_tag_name.is_empty() => context_tag_name,
        None => return None,
    };

    let semantic_name = analysis
        .template
        .as_deref()
        .into_iter()
        .flat_map(|template| template.components.iter())
        .find(|component| component.name == tag_name || to_kebab_case(&component.name) == tag_name)
        .map(|component| component.name.as_str());
    let imported_name = analysis.imports.iter().find_map(|import| {
        import.bindings.iter().find_map(|binding| {
            (binding.name == tag_name || to_kebab_case(&binding.name) == tag_name)
                .then_some(binding.name.as_str())
        })
    });

    // Parser/context establishes that this is an opening tag. Semantic
    // component inventory is enrichment, not admission: while an opening is
    // incomplete the committed script import is the durable component fact.
    let is_component = tag_name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_uppercase())
        || semantic_name.is_some()
        || imported_name.is_some();

    if !is_component {
        return None;
    }

    // Convert kebab-case to PascalCase for matching
    if let Some(name) = semantic_name.or(imported_name) {
        return Some(name.to_string());
    }

    // An incomplete opening tag can be absent from the semantic component
    // inventory. Preserve the structurally recognized name so the caller can
    // resolve it through the matching script import.
    Some(tag_name.to_string())
}

/// Convert PascalCase to kebab-case.
pub(crate) fn to_kebab_case(s: &str) -> String {
    let mut result = String::with_capacity(s.len() + 4);
    for (i, ch) in s.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if i > 0 {
                result.push('-');
            }
            result.push(ch.to_ascii_lowercase());
        } else {
            result.push(ch);
        }
    }
    result
}

/// Convert kebab-case to PascalCase for tag-name MATCHING (`my-comp` ↔ `MyComp`).
///
/// Intentionally narrower than `server_utils::to_pascal_case`: it splits ONLY on
/// `-`/`_` and applies no identifier sanitization (no `.`/non-ident separator,
/// no leading-digit guard). This is a kebab↔name casing normalizer for matching
/// an existing tag against a binding name, NOT a filename→import-binding
/// synthesizer, so it must not rewrite `.` or guard digits (that would change
/// match keys).
//
// TODO(follow-up): consolidating the three `to_pascal_case` copies
// (server_utils.rs — the sanitizing import-binding synthesizer; here and
// definition.rs — the narrower kebab↔name matchers) onto one shared helper is a
// nice cleanup but NOT low-risk: the matchers deliberately have different
// separator/digit semantics, so a naive merge would alter match keys. Defer
// until a shared helper can express both modes (e.g. a `sanitize: bool` axis)
// without entangling matching with import synthesis.
fn to_pascal_case(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let mut capitalize_next = true;
    for ch in s.chars() {
        if ch == '-' || ch == '_' {
            capitalize_next = true;
        } else if capitalize_next {
            result.extend(ch.to_uppercase());
            capitalize_next = false;
        } else {
            result.push(ch);
        }
    }
    result
}

fn macro_kind_label(
    kind: &verter_session_query::analysis::types::AnalyzedMacroKind,
) -> &'static str {
    match kind {
        verter_session_query::analysis::types::AnalyzedMacroKind::DefineProps => "defineProps",
        verter_session_query::analysis::types::AnalyzedMacroKind::DefineEmits => "defineEmits",
        verter_session_query::analysis::types::AnalyzedMacroKind::DefineModel => "defineModel",
        verter_session_query::analysis::types::AnalyzedMacroKind::DefineExpose => "defineExpose",
        verter_session_query::analysis::types::AnalyzedMacroKind::DefineOptions => "defineOptions",
        verter_session_query::analysis::types::AnalyzedMacroKind::DefineSlots => "defineSlots",
        verter_session_query::analysis::types::AnalyzedMacroKind::WithDefaults => "withDefaults",
    }
}

/// Returns `true` when the cursor in compiled TSX is in a member access context —
/// either right after a `.`/`?.` or partway through typing an identifier after one
/// (e.g. `foo.`, `foo.te`, `foo?.va`). When true, only the TypeProvider should
/// supply completions (property/method members), not Verter's global bindings.
///
/// `tsx_offset` is the byte offset in `tsx_content` where the cursor maps to.
#[cfg(test)]
pub(crate) fn is_member_access_in_tsx(tsx_content: &str, tsx_offset: u32) -> bool {
    if tsx_offset == 0 {
        return false;
    }
    let bytes = tsx_content.as_bytes();
    let len = bytes.len();
    let mut i = tsx_offset as usize;
    if i > len {
        return false;
    }
    // Skip backward past any partial identifier the user is typing (e.g. `foo.te|`)
    while i > 0
        && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_' || bytes[i - 1] == b'$')
    {
        i -= 1;
    }
    // Skip whitespace between dot and identifier (rare but possible)
    while i > 0 && bytes[i - 1].is_ascii_whitespace() {
        i -= 1;
    }
    if i == 0 || bytes[i - 1] != b'.' {
        return false;
    }
    // We found a '.'. Check for `..` (spread) — not member access.
    if i >= 2 && bytes[i - 2] == b'.' {
        return false;
    }
    i -= 1; // now pointing at the '.'
            // Check for optional chaining `?.`
    if i > 0 && bytes[i - 1] == b'?' {
        return true;
    }
    // The char before `.` must be an identifier char, `)`, or `]`
    if i > 0 {
        let c = bytes[i - 1];
        c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c == b')' || c == b']'
    } else {
        false
    }
}

#[cfg(test)]
#[allow(clippy::type_complexity)]
#[path = "completion_tests.rs"]
mod completion_tests;
