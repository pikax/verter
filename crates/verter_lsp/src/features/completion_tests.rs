use super::*;
use crate::documents::carrier_structure::{
    project_carrier_blocks, test_carrier_blocks, test_structure,
};
use verter_language::parse_artifact::carrier_inventory::{MarkupElementKind, MarkupNodeKind};
use verter_session_query::analysis::template::AnalyzedPropDefinition;
use verter_session_query::analysis::template::SnippetDefinition;
use verter_session_query::analysis::template::TemplateAnalysisSnapshot;
use verter_session_query::analysis::template::TemplateComponentUsage;
use verter_session_query::analysis::template::TemplateElement;
use verter_session_query::analysis::types::AnalyzedBinding;
use verter_session_query::analysis::types::AnalyzedBindingKind;
use verter_session_query::analysis::types::AnalyzedImport;
use verter_session_query::analysis::types::AnalyzedImportBinding;
use verter_session_query::analysis::types::AnalyzedMacro;
use verter_session_query::analysis::types::AnalyzedMacroKind;
use verter_session_query::analysis::types::ImportBindingKind;
use verter_session_query::analysis::types::ReactivityKind;
use verter_session_query::analysis::types::TypeResolutionSource;
use verter_session_query::analysis::types::VueApiClassification;

fn svelte_snippet_role() -> verter_type_expr::PropCallableRole {
    verter_type_expr::PropCallableRole::SvelteSnippet {
        symbol: verter_type_expr::ResolvedSymbolIdentity {
            canonical_id: "/node_modules/svelte/index.d.ts".into(),
            owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
            symbol: "Snippet".into(),
        },
        exactness: verter_type_expr::ResolutionExactness::ExactSymbolic,
        provenance: verter_type_expr::ResolutionProvenance::FrameworkSurface,
    }
}

fn make_analysis(
    bindings: Vec<AnalyzedBinding>,
    imports: Vec<AnalyzedImport>,
    macros: Vec<AnalyzedMacro>,
) -> FileAnalysisSnapshot {
    FileAnalysisSnapshot {
        bindings,
        imports,
        macros: macros.into(),
        ..Default::default()
    }
}

#[test]
fn test_template_completions_include_bindings() {
    let source =
        "<template>\n  {{ | }}\n</template>\n\n<script setup>\nconst count = ref(0)\n</script>\n";
    let blocks = test_carrier_blocks(source);
    let structure = test_structure(source, false);
    let line_index = LineIndex::new_utf16(source);

    let analysis = make_analysis(
        vec![AnalyzedBinding {
            name: "count".to_string(),
            kind: AnalyzedBindingKind::Const,
            is_reactive: true,
            reactivity_kind: ReactivityKind::None,
            type_annotation: None,
            initializer: None,
            span: verter_span::Span::new(0, 0),
            used_in_script: false,
            used_in_style: false,
        }],
        vec![],
        vec![],
    );

    // Position inside template
    let position = Position {
        line: 1,
        character: 5,
    };
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &position,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        Some(&structure),
    );
    assert!(result.is_some());
    let items = result.unwrap().items;
    assert!(items.iter().any(|i| i.label == "count"));
}

#[test]
fn test_script_completions_include_imports() {
    let source = "<script setup>\nimport { ref } from 'vue'\n\n</script>\n";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);

    let analysis = make_analysis(
        vec![],
        vec![AnalyzedImport {
            source: "vue".to_string(),
            owner: verter_type_expr::TopLevelOwnerId::instance(0),
            is_type_only: false,
            bindings: vec![AnalyzedImportBinding {
                name: "ref".to_string(),
                kind: ImportBindingKind::Named,
                imported_name: None,
                is_type_only: false,
                vue_api: Some(VueApiClassification::Ref),
                span: verter_span::Span::new(0, 0),
            }],
            span: verter_span::Span::new(0, 0),
            resolved_canonical_id: None,
        }],
        vec![],
    );

    // Position inside script (line 2)
    let position = Position {
        line: 2,
        character: 0,
    };
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &position,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(result.is_some());
    let items = result.unwrap().items;
    assert!(items.iter().any(|i| i.label == "ref"));
}

#[test]
fn test_filters_internal_symbols() {
    // Use a source with actual content so the cursor is inside the block, not on the closing tag
    let source = "<script setup>\n\n</script>\n";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);

    let analysis = make_analysis(
        vec![AnalyzedBinding {
            name: "___VERTER___internal".to_string(),
            kind: AnalyzedBindingKind::Const,
            is_reactive: false,
            reactivity_kind: ReactivityKind::None,
            type_annotation: None,
            initializer: None,
            span: verter_span::Span::new(0, 0),
            used_in_script: false,
            used_in_style: false,
        }],
        vec![],
        vec![],
    );

    // Position on the empty line (line 1) which is block content
    let position = Position {
        line: 1,
        character: 0,
    };
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &position,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(result.is_some());
    assert!(result.unwrap().items.is_empty());
}

#[test]
fn test_style_returns_css_completions() {
    let source = "<style>\n.foo {}\n</style>\n";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);

    let analysis = make_analysis(vec![], vec![], vec![]);

    let position = Position {
        line: 1,
        character: 5,
    };
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &position,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );
    // Style blocks now delegate to CSS completions
    if let Some(cr) = result {
        assert!(cr
            .items
            .iter()
            .any(|i| i.label == "color" || i.label == "display"));
    }
}

#[test]
fn test_template_excludes_type_only_imports() {
    let source = "<template>\n  <div/>\n</template>\n\n<script setup>\nimport type { Props } from './types'\n</script>\n";
    let blocks = test_carrier_blocks(source);
    let structure = test_structure(source, false);
    let line_index = LineIndex::new_utf16(source);

    let analysis = make_analysis(
        vec![],
        vec![AnalyzedImport {
            source: "./types".to_string(),
            owner: verter_type_expr::TopLevelOwnerId::instance(0),
            is_type_only: true,
            bindings: vec![AnalyzedImportBinding {
                name: "Props".to_string(),
                kind: ImportBindingKind::Named,
                imported_name: None,
                is_type_only: true,
                vue_api: None,
                span: verter_span::Span::new(0, 0),
            }],
            span: verter_span::Span::new(0, 0),
            resolved_canonical_id: None,
        }],
        vec![],
    );

    let position = Position {
        line: 1,
        character: 3,
    };
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &position,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        Some(&structure),
    );
    assert!(result.is_some());
    // Type-only imports should not appear in template completions
    assert!(!result.unwrap().items.iter().any(|i| i.label == "Props"));
}

// =========================================================================
// CSS Class Completion Tests (A1)
// =========================================================================

#[test]
fn test_class_completions_in_static_class() {
    let source = "<template><div class=\"fo\"></div></template>\n<style scoped>\n.foo { color: red; }\n.bar { color: blue; }\n</style>";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);
    let css = build_style(source, &blocks);

    let analysis = FileAnalysisSnapshot {
        styles: (vec![css]).into(),
        template: Some(
            (verter_session_query::analysis::template::TemplateAnalysisSnapshot {
                elements: vec![make_element_for_completion("div", &["fo"], None, source)],
                ..Default::default()
            })
            .into(),
        ),
        ..Default::default()
    };

    // Cursor inside class="fo|"
    let cursor = source.find("fo\"").unwrap() + 2; // after "fo"
    let pos = line_index.offset_to_position(cursor as u32).unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(result.is_some());
    let cr = result.unwrap();
    assert!(
        cr.is_incomplete,
        "should set is_incomplete for class completions"
    );
    assert!(
        cr.items.iter().any(|i| i.label == "foo"),
        "should offer .foo"
    );
    assert!(
        cr.items.iter().any(|i| i.label == "bar"),
        "should offer .bar"
    );
    // Verify sort_text prefix
    assert!(cr
        .items
        .iter()
        .all(|i| i.sort_text.as_ref().unwrap().starts_with('z')));
}

#[test]
fn test_no_class_completions_outside_class_attr() {
    let source = "<template><div id=\"app\"></div></template>\n<style scoped>\n.foo {}\n</style>";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);
    let css = build_style(source, &blocks);

    let analysis = FileAnalysisSnapshot {
        styles: (vec![css]).into(),
        template: Some(
            (verter_session_query::analysis::template::TemplateAnalysisSnapshot {
                elements: vec![make_element_for_completion("div", &[], Some("app"), source)],
                ..Default::default()
            })
            .into(),
        ),
        ..Default::default()
    };

    let cursor = source.find("app").unwrap() + 1;
    let pos = line_index.offset_to_position(cursor as u32).unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );
    // Should NOT be class completions (id attribute), so is_incomplete should be false
    if let Some(cr) = result {
        assert!(!cr.is_incomplete || cr.items.is_empty());
    }
}

#[test]
fn test_class_completions_no_style_block() {
    let source = "<template><div class=\"foo\"></div></template>";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);

    let analysis = FileAnalysisSnapshot {
        template: Some(
            (verter_session_query::analysis::template::TemplateAnalysisSnapshot {
                elements: vec![make_element_for_completion("div", &["foo"], None, source)],
                ..Default::default()
            })
            .into(),
        ),
        ..Default::default()
    };

    let cursor = source.find("foo").unwrap() + 1;
    let pos = line_index.offset_to_position(cursor as u32).unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );
    // No styles = no CSS classes to offer. Should still return a result but with empty items.
    if let Some(cr) = result {
        assert!(
            cr.items.is_empty(),
            "no CSS classes to offer without style block"
        );
    }
}

fn make_element_for_completion(
    tag: &str,
    classes: &[&str],
    id: Option<&str>,
    source: &str,
) -> verter_session_query::analysis::template::TemplateElement {
    // Find the element's span in source for accurate positioning
    let tag_pattern = format!("<{}", tag);
    let span_start = source.find(&tag_pattern).unwrap_or(0) as u32;
    // Find the end of the opening tag (the '>')
    let open_tag_end = source[span_start as usize..]
        .find('>')
        .map(|i| span_start + i as u32 + 1)
        .unwrap_or(span_start + 10);
    // Find the closing tag
    let close_pattern = format!("</{}>", tag);
    let close_start = source
        .find(&close_pattern)
        .map(|i| i as u32)
        .unwrap_or(open_tag_end);
    let span_end = source
        .find(&close_pattern)
        .map(|i| i as u32 + close_pattern.len() as u32)
        .unwrap_or(open_tag_end);

    let mut attrs = Vec::new();
    if !classes.is_empty() {
        let class_val = classes.join(" ");
        let class_pattern = format!("class=\"{}\"", class_val);
        let attr_start = source.find(&class_pattern).unwrap_or(0) as u32;
        let attr_end = attr_start + class_pattern.len() as u32;
        // value_span is the content inside the quotes
        let val_start = attr_start + "class=\"".len() as u32;
        let val_end = val_start + class_val.len() as u32;
        attrs.push(
            verter_session_query::analysis::template::TemplateAttribute {
                name: "class".into(),
                value: Some(class_val),
                is_dynamic: false,
                span: verter_span::Span::new(attr_start, attr_end),
                name_end: attr_start + "class".len() as u32,
                value_span: Some(verter_span::Span::new(val_start, val_end)),
            },
        );
    }
    if let Some(id_val) = id {
        let id_pattern = format!("id=\"{}\"", id_val);
        let attr_start = source.find(&id_pattern).unwrap_or(0) as u32;
        let attr_end = attr_start + id_pattern.len() as u32;
        let val_start = attr_start + "id=\"".len() as u32;
        let val_end = val_start + id_val.len() as u32;
        attrs.push(
            verter_session_query::analysis::template::TemplateAttribute {
                name: "id".into(),
                value: Some(id_val.into()),
                is_dynamic: false,
                span: verter_span::Span::new(attr_start, attr_end),
                name_end: attr_start + "id".len() as u32,
                value_span: Some(verter_span::Span::new(val_start, val_end)),
            },
        );
    }
    verter_session_query::analysis::template::TemplateElement {
        tag: tag.into(),
        is_component: false,
        is_self_closing: false,
        namespace: verter_session_query::analysis::template::ElementNamespace::Html,
        attributes: attrs,
        directives: vec![],
        v_for: None,
        v_model: None,
        has_v_if: false,
        has_v_else: false,
        has_v_else_if: false,
        has_v_show: false,
        has_v_html: false,
        has_v_text: false,
        has_text_content: false,
        has_bare_text: false,
        has_element_children: false,
        nesting_depth: 0,
        parent_tag: None,
        parent_index: None,
        dynamic_classes: vec![],
        span: verter_span::Span::new(span_start, span_end),
        tag_span_end: open_tag_end,
        content_end: close_start,
        ..Default::default()
    }
}

#[test]
fn test_class_completions_in_dynamic_class() {
    let source = "<template><div :class=\"{ 'btn': active }\"></div></template>\n<style scoped>\n.btn { color: red; }\n.active { display: block; }\n</style>";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);
    let css = build_style(source, &blocks);

    let mut el = make_element_for_completion("div", &[], None, source);
    // Add the dynamic :class attribute
    let class_pattern = ":class=\"{ 'btn': active }\"";
    let attr_start = source.find(class_pattern).unwrap_or(0) as u32;
    let attr_end = attr_start + class_pattern.len() as u32;
    el.attributes.push(
        verter_session_query::analysis::template::TemplateAttribute {
            name: "class".into(),
            value: Some("{ 'btn': active }".into()),
            is_dynamic: true,
            span: verter_span::Span::new(attr_start, attr_end),
            name_end: attr_start + ":class".len() as u32,
            value_span: Some(verter_span::Span::new(
                attr_start + ":class=\"".len() as u32,
                attr_end - 1, // exclude closing quote
            )),
        },
    );

    let analysis = FileAnalysisSnapshot {
        styles: (vec![css]).into(),
        template: Some(
            (verter_session_query::analysis::template::TemplateAnalysisSnapshot {
                elements: vec![el],
                ..Default::default()
            })
            .into(),
        ),
        ..Default::default()
    };

    // Position cursor inside the 'btn' string in :class="{ 'btn': active }"
    let btn_offset = source.find("'btn'").unwrap() + 2; // inside the string
    let pos = line_index.offset_to_position(btn_offset as u32).unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(
        result.is_some(),
        "should offer completions in dynamic :class"
    );
    let cr = result.unwrap();
    assert!(
        cr.items.iter().any(|i| i.label == "btn"),
        "should include 'btn' class"
    );
    assert!(
        cr.items.iter().any(|i| i.label == "active"),
        "should include 'active' class"
    );
    assert!(
        cr.is_incomplete,
        "should be is_incomplete for live filtering"
    );
}

#[test]
fn test_no_class_completions_outside_dynamic_string() {
    let source = "<template><div :class=\"{ btn: active }\"></div></template>\n<style scoped>\n.btn { color: red; }\n</style>";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);
    let css = build_style(source, &blocks);

    let mut el = make_element_for_completion("div", &[], None, source);
    let class_pattern = ":class=\"{ btn: active }\"";
    let attr_start = source.find(class_pattern).unwrap_or(0) as u32;
    let attr_end = attr_start + class_pattern.len() as u32;
    el.attributes.push(
        verter_session_query::analysis::template::TemplateAttribute {
            name: "class".into(),
            value: Some("{ btn: active }".into()),
            is_dynamic: true,
            span: verter_span::Span::new(attr_start, attr_end),
            name_end: 0,
            value_span: None,
        },
    );

    let analysis = FileAnalysisSnapshot {
        styles: (vec![css]).into(),
        template: Some(
            (verter_session_query::analysis::template::TemplateAnalysisSnapshot {
                elements: vec![el],
                ..Default::default()
            })
            .into(),
        ),
        ..Default::default()
    };

    // Position cursor on the unquoted identifier 'btn' — not inside a string
    let btn_offset = source.find("btn:").unwrap() + 1;
    let pos = line_index.offset_to_position(btn_offset as u32).unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );
    // Should NOT offer CSS class completions when cursor is not inside a string
    if let Some(cr) = result {
        let has_css_class = cr
            .items
            .iter()
            .any(|i| i.kind == Some(CompletionItemKind::VALUE));
        assert!(
            !has_css_class,
            "should not offer CSS class completions outside inner string"
        );
    }
}

// =========================================================================
// Event Modifier Completion Tests (#14)
// =========================================================================

#[test]
fn test_event_modifier_completions_click() {
    let source = "<template><div @click.></div></template>\n<script setup>\n</script>";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);
    let analysis = make_event_directive_analysis("div", "click", "@click.", &[], source);

    // Position after the dot in @click.
    let dot_pos = source.find("@click.").unwrap() + 7;
    let pos = line_index.offset_to_position(dot_pos as u32).unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );

    assert!(result.is_some(), "should return completions after @click.");
    let items = result.unwrap().items;
    assert!(
        items.iter().any(|i| i.label == "stop"),
        "should include 'stop' modifier"
    );
    assert!(
        items.iter().any(|i| i.label == "prevent"),
        "should include 'prevent' modifier"
    );
    assert!(
        items.iter().any(|i| i.label == "once"),
        "should include 'once' modifier"
    );
    assert!(
        items.iter().any(|i| i.label == "capture"),
        "should include 'capture' modifier"
    );
    // Click is not a keyboard event — should NOT include key modifiers
    assert!(
        !items.iter().any(|i| i.label == "enter"),
        "click should not include key modifier 'enter'"
    );
}

#[test]
fn test_event_modifier_completions_keyup() {
    let source = "<template><input @keyup.></template>\n<script setup>\n</script>";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);
    let analysis = make_event_directive_analysis("input", "keyup", "@keyup.", &[], source);

    let dot_pos = source.find("@keyup.").unwrap() + 7;
    let pos = line_index.offset_to_position(dot_pos as u32).unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );

    assert!(result.is_some(), "should return completions after @keyup.");
    let items = result.unwrap().items;
    // Should include runtime modifiers
    assert!(items.iter().any(|i| i.label == "stop"));
    assert!(items.iter().any(|i| i.label == "prevent"));
    // Should also include key modifiers for keyboard events
    assert!(
        items.iter().any(|i| i.label == "enter"),
        "keyup should include 'enter'"
    );
    assert!(
        items.iter().any(|i| i.label == "esc"),
        "keyup should include 'esc'"
    );
    assert!(
        items.iter().any(|i| i.label == "tab"),
        "keyup should include 'tab'"
    );
}

#[test]
fn test_event_modifier_completions_mouse() {
    let source = "<template><div @mousedown.></div></template>\n<script setup>\n</script>";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);
    let analysis = make_event_directive_analysis("div", "mousedown", "@mousedown.", &[], source);

    let dot_pos = source.find("@mousedown.").unwrap() + 11;
    let pos = line_index.offset_to_position(dot_pos as u32).unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );

    assert!(result.is_some());
    let items = result.unwrap().items;
    assert!(
        items.iter().any(|i| i.label == "left"),
        "mouse event should include 'left'"
    );
    assert!(
        items.iter().any(|i| i.label == "right"),
        "mouse event should include 'right'"
    );
    assert!(
        items.iter().any(|i| i.label == "middle"),
        "mouse event should include 'middle'"
    );
}

#[test]
fn test_no_event_modifier_in_text() {
    let source = "<template><div>text.</div></template>\n<script setup>\n</script>";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);
    let analysis = make_analysis(vec![], vec![], vec![]);

    let dot_pos = source.find("text.").unwrap() + 5;
    let pos = line_index.offset_to_position(dot_pos as u32).unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );

    // Should not return event modifier completions for regular text
    if let Some(cr) = result {
        assert!(
            !cr.items.iter().any(|i| i.label == "stop"),
            "should not offer event modifiers in regular text"
        );
    }
}

#[test]
fn test_event_modifier_completions_chained() {
    let source = "<template><div @click.stop.></div></template>\n<script setup>\n</script>";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);
    let analysis = make_event_directive_analysis("div", "click", "@click.stop.", &["stop"], source);

    // Position after the second dot in @click.stop.
    let second_dot = source.find(".stop.").unwrap() + 6;
    let pos = line_index.offset_to_position(second_dot as u32).unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );

    assert!(
        result.is_some(),
        "should return completions for chained modifiers"
    );
    let items = result.unwrap().items;
    assert!(
        items.iter().any(|i| i.label == "prevent"),
        "should offer 'prevent' as chained modifier"
    );
}

/// Build an analysis snapshot with a single element that has an event directive.
/// Used for event modifier completion tests.
fn make_event_directive_analysis(
    tag: &str,
    event_name: &str,
    raw_name: &str,
    modifiers: &[&str],
    source: &str,
) -> FileAnalysisSnapshot {
    let tag_pattern = format!("<{}", tag);
    let span_start = source.find(&tag_pattern).unwrap_or(0) as u32;
    let open_tag_end = source[span_start as usize..]
        .find('>')
        .map(|i| span_start + i as u32 + 1)
        .unwrap_or(span_start + 10);
    let close_pattern = format!("</{}>", tag);
    let close_start = source
        .find(&close_pattern)
        .map(|i| i as u32)
        .unwrap_or(open_tag_end);
    let span_end = source
        .find(&close_pattern)
        .map(|i| i as u32 + close_pattern.len() as u32)
        .unwrap_or(open_tag_end);

    // Find the directive in source
    let dir_start = source.find(raw_name).unwrap_or(0) as u32;
    // Find the end — either next whitespace, >, or end of raw_name text
    let dir_end_in_src = source[dir_start as usize..]
        .find(['>', ' ', '\t', '\n'])
        .map(|i| dir_start + i as u32)
        .unwrap_or(dir_start + raw_name.len() as u32);

    // Build modifier spans
    let mut modifier_spans = Vec::new();
    let mut search_from = dir_start as usize + 1; // skip past '@'
                                                  // Skip past event name
    if let Some(dot_pos) = source[search_from..].find('.') {
        search_from += dot_pos; // at first dot
    }
    for m in modifiers {
        if let Some(pos) = source[search_from..].find(m) {
            let abs_pos = (search_from + pos) as u32;
            modifier_spans.push(verter_span::Span::new(abs_pos, abs_pos + m.len() as u32));
            search_from = search_from + pos + m.len();
        }
    }

    let name_end = dir_start + raw_name.split('.').next().unwrap_or(raw_name).len() as u32;

    let dir = verter_session_query::analysis::template::TemplateDirective {
        name: "on".to_string(),
        raw_name: raw_name.to_string(),
        argument: Some(event_name.to_string()),
        modifiers: modifiers.iter().map(|s| s.to_string()).collect(),
        expression: None,
        span: verter_span::Span::new(dir_start, dir_end_in_src),
        name_end,
        arg_span: None,
        expression_span: None,
        modifier_spans,
    };

    let el = verter_session_query::analysis::template::TemplateElement {
        tag: tag.to_string(),
        is_component: false,
        is_self_closing: false,
        namespace: verter_session_query::analysis::template::ElementNamespace::Html,
        attributes: vec![],
        directives: vec![dir],
        span: verter_span::Span::new(span_start, span_end),
        tag_span_end: open_tag_end,
        content_end: close_start,
        ..Default::default()
    };

    FileAnalysisSnapshot {
        template: Some(
            (verter_session_query::analysis::template::TemplateAnalysisSnapshot {
                elements: vec![el],
                ..Default::default()
            })
            .into(),
        ),
        ..Default::default()
    }
}

/// Build an analysis snapshot for v-model modifier tests.
fn make_vmodel_directive_analysis(
    tag: &str,
    modifiers: &[&str],
    source: &str,
) -> FileAnalysisSnapshot {
    let tag_pattern = format!("<{}", tag);
    let span_start = source.find(&tag_pattern).unwrap_or(0) as u32;
    let open_tag_end = source[span_start as usize..]
        .find('>')
        .map(|i| span_start + i as u32 + 1)
        .unwrap_or(span_start + 10);
    let close_pattern = format!("</{}>", tag);
    let close_start = source
        .find(&close_pattern)
        .map(|i| i as u32)
        .unwrap_or(open_tag_end);
    let span_end = source
        .find(&close_pattern)
        .map(|i| i as u32 + close_pattern.len() as u32)
        .unwrap_or(open_tag_end);

    let raw_name = "v-model";
    let dir_start = source.find(raw_name).unwrap_or(0) as u32;
    let dir_end_in_src = source[dir_start as usize..]
        .find(['>', ' ', '\t', '\n', '='])
        .map(|i| dir_start + i as u32)
        .unwrap_or(dir_start + raw_name.len() as u32);

    let name_end = dir_start + "v-model".len() as u32;

    let mut modifier_spans = Vec::new();
    let mut search_from = name_end as usize;
    for m in modifiers {
        if let Some(pos) = source[search_from..].find(m) {
            let abs_pos = (search_from + pos) as u32;
            modifier_spans.push(verter_span::Span::new(abs_pos, abs_pos + m.len() as u32));
            search_from = search_from + pos + m.len();
        }
    }

    let dir = verter_session_query::analysis::template::TemplateDirective {
        name: "model".to_string(),
        raw_name: raw_name.to_string(),
        argument: None,
        modifiers: modifiers.iter().map(|s| s.to_string()).collect(),
        expression: None,
        span: verter_span::Span::new(dir_start, dir_end_in_src),
        name_end,
        arg_span: None,
        expression_span: None,
        modifier_spans,
    };

    let el = verter_session_query::analysis::template::TemplateElement {
        tag: tag.to_string(),
        is_component: false,
        is_self_closing: false,
        namespace: verter_session_query::analysis::template::ElementNamespace::Html,
        attributes: vec![],
        directives: vec![dir],
        span: verter_span::Span::new(span_start, span_end),
        tag_span_end: open_tag_end,
        content_end: close_start,
        ..Default::default()
    };

    FileAnalysisSnapshot {
        template: Some(
            (verter_session_query::analysis::template::TemplateAnalysisSnapshot {
                elements: vec![el],
                ..Default::default()
            })
            .into(),
        ),
        ..Default::default()
    }
}

fn build_style(
    source: &str,
    blocks: &[CarrierBlockView],
) -> verter_session_query::analysis::style::StyleBlockAnalysis {
    let style_block = blocks.iter().find(|b| b.tag_name == "style").unwrap();
    let (content_start, content_end) = style_block.content_range();
    let css_content = &source[content_start as usize..content_end as usize];
    let scoped = style_block.is_scoped();

    verter_semantic::analysis::style::build_css_style_analysis(
        css_content,
        verter_semantic::analysis::style::VueStyleInput {
            v_binds: vec![],
            special_pseudos: vec![],
        },
        scoped,
        false,
        None,
        content_start,
    )
}

// ========================================================================
// SFC root completions (A3)
// ========================================================================

#[test]
fn test_root_completions_empty_file() {
    let source = "";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);

    let pos = Position {
        line: 0,
        character: 0,
    };
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        None,
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(result.is_some(), "should provide completions at root level");
    let items = result.unwrap().items;

    // Should have scaffold snippets since file is empty
    assert!(
        items.iter().any(|i| i.label == "vue-ts"),
        "should have vue-ts scaffold: {:?}",
        items.iter().map(|i| &i.label).collect::<Vec<_>>()
    );
    assert!(
        items.iter().any(|i| i.label == "vue"),
        "should have vue scaffold"
    );
    assert!(
        items.iter().any(|i| i.label == "template"),
        "should have template snippet"
    );
    assert!(
        items.iter().any(|i| i.label == "script setup"),
        "should have script setup snippet"
    );
}

#[test]
fn test_root_completions_with_existing_blocks() {
    let source = "<template>\n  <div/>\n</template>\n\n";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);

    // Position after </template> — at root level
    let pos = line_index
        .offset_to_position(blocks[0].close_tag_end)
        .unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        None,
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(result.is_some());
    let items = result.unwrap().items;

    // Template already exists — should NOT offer template snippet
    assert!(
        !items.iter().any(|i| i.label == "template"),
        "should not offer template when already exists"
    );
    // Should still offer script
    assert!(
        items.iter().any(|i| i.label == "script setup"),
        "should offer script setup: {:?}",
        items.iter().map(|i| &i.label).collect::<Vec<_>>()
    );
    // Should not have scaffold snippets (file is not empty)
    assert!(
        !items.iter().any(|i| i.label == "vue-ts"),
        "should not have scaffolds when file has content"
    );
}

#[test]
fn svelte_root_whitespace_never_emits_vue_sfc_scaffolds() {
    let source = "<script lang=\"ts\">const value = 1;</script>\n";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);
    let position = line_index
        .offset_to_position(source.len() as u32)
        .expect("root position");

    let labels = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &position,
        source,
        &blocks,
        None,
        &line_index,
        None,
        None,
        Some("file:///workspace/App.svelte"),
        false,
        None,
    )
    .map(|result| {
        result
            .items
            .into_iter()
            .map(|item| item.label)
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();

    for vue_scaffold in ["template", "script setup", "style scoped", "i18n"] {
        assert!(
            !labels.contains(&vue_scaffold.to_string()),
            "Svelte root whitespace must not emit Vue scaffold `{vue_scaffold}`: {labels:?}"
        );
    }
}

#[test]
fn test_attribute_completions_script() {
    let source = "<script >\nconst x = 1;\n</script>";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);

    // Position inside opening tag (on the space after "script")
    let pos = line_index.offset_to_position(8).unwrap(); // after "<script " before ">"
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        None,
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(result.is_some());
    let items = result.unwrap().items;

    assert!(
        items.iter().any(|i| i.label == "setup"),
        "should offer setup: {:?}",
        items.iter().map(|i| &i.label).collect::<Vec<_>>()
    );
    assert!(items.iter().any(|i| i.label == "lang"), "should offer lang");
    assert!(
        items.iter().any(|i| i.label == "attrs"),
        "should offer attrs"
    );
}

#[test]
fn test_attribute_completions_script_existing_attrs_filtered() {
    let source = "<script setup lang=\"ts\">\nconst x = 1;\n</script>";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);

    // Position inside opening tag
    let pos = line_index.offset_to_position(22).unwrap(); // before ">"
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        None,
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(result.is_some());
    let items = result.unwrap().items;

    // setup and lang already exist — should NOT be offered
    assert!(
        !items.iter().any(|i| i.label == "setup"),
        "should not offer setup when already present"
    );
    assert!(
        !items.iter().any(|i| i.label == "lang"),
        "should not offer lang when already present"
    );
    // generic should be offered when setup is present
    assert!(
        items.iter().any(|i| i.label == "generic"),
        "should offer generic when setup is present: {:?}",
        items.iter().map(|i| &i.label).collect::<Vec<_>>()
    );
}

#[test]
fn test_attribute_completions_style() {
    let source = "<style >\n.foo {}\n</style>";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);

    let pos = line_index.offset_to_position(7).unwrap(); // space before ">"
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        None,
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(result.is_some());
    let items = result.unwrap().items;

    assert!(
        items.iter().any(|i| i.label == "scoped"),
        "should offer scoped: {:?}",
        items.iter().map(|i| &i.label).collect::<Vec<_>>()
    );
    assert!(
        items.iter().any(|i| i.label == "module"),
        "should offer module"
    );
    assert!(items.iter().any(|i| i.label == "lang"), "should offer lang");
}

#[test]
fn test_no_completions_on_closing_tag() {
    let source = "<script setup>\nconst x = 1;\n</script>";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);

    let pos = line_index
        .offset_to_position(blocks[0].close_tag_start + 2)
        .unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        None,
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(
        result.is_none(),
        "should not offer completions on closing tag"
    );
}

// =========================================================================
// Template Cursor Context Tests (TDD — completion context filtering)
// =========================================================================

/// Helper to build analysis with a binding and template component list.
fn make_analysis_with_template(
    bindings: Vec<AnalyzedBinding>,
    components: Vec<verter_session_query::analysis::template::TemplateComponentUsage>,
) -> FileAnalysisSnapshot {
    FileAnalysisSnapshot {
        bindings,
        template: Some(
            (verter_session_query::analysis::template::TemplateAnalysisSnapshot {
                components,
                ..Default::default()
            })
            .into(),
        ),
        ..Default::default()
    }
}

#[test]
fn test_tag_name_no_script_bindings() {
    // Cursor after `<` in tag name position — should NOT include script bindings like `count`
    let source = "<template>\n  <\n</template>\n<script setup>\nconst count = ref(0)\n</script>";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);

    let analysis = make_analysis_with_template(
        vec![AnalyzedBinding {
            name: "count".to_string(),
            kind: AnalyzedBindingKind::Const,
            is_reactive: true,
            reactivity_kind: ReactivityKind::Ref,
            type_annotation: None,
            initializer: None,
            span: verter_span::Span::new(0, 0),
            used_in_script: false,
            used_in_style: false,
        }],
        vec![],
    );

    // Position right after `<` on line 1
    let cursor = source.find("  <\n").unwrap() + 3; // right after `<`
    let pos = line_index.offset_to_position(cursor as u32).unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );

    // Should return completions (tag names) but NOT include `count`
    if let Some(cr) = result {
        assert!(
            !cr.items.iter().any(|i| i.label == "count"),
            "tag name position should NOT include script binding 'count', got: {:?}",
            cr.items.iter().map(|i| &i.label).collect::<Vec<_>>()
        );
    }
}

#[test]
fn test_tag_name_includes_html_elements() {
    // Cursor after `<` — should include HTML element names
    let source = "<template>\n  <\n</template>\n<script setup>\n</script>";
    let blocks = test_carrier_blocks(source);
    let structure = test_structure(source, false);
    let line_index = LineIndex::new_utf16(source);

    let analysis = make_analysis_with_template(vec![], vec![]);

    let cursor = source.find("  <\n").unwrap() + 3;
    let pos = line_index.offset_to_position(cursor as u32).unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        Some(&structure),
    );

    assert!(result.is_some(), "should return completions for tag names");
    let items = result.unwrap().items;
    assert!(
        items.iter().any(|i| i.label == "div"),
        "should include 'div': {:?}",
        items.iter().map(|i| &i.label).collect::<Vec<_>>()
    );
    assert!(
        items.iter().any(|i| i.label == "span"),
        "should include 'span'"
    );
    assert!(
        items.iter().any(|i| i.label == "button"),
        "should include 'button'"
    );
}

#[test]
fn test_tag_name_includes_components() {
    // Cursor after `<` — should include imported components
    let source = "<template>\n  <\n</template>\n<script setup>\nimport MyComp from './MyComp.vue'\n</script>";
    let blocks = test_carrier_blocks(source);
    let structure = test_structure(source, false);
    let line_index = LineIndex::new_utf16(source);

    let analysis = make_analysis_with_template(
        vec![],
        vec![
            verter_session_query::analysis::template::TemplateComponentUsage {
                name: "MyComp".to_string(),
                import_source: Some("./MyComp.vue".to_string()),
                is_dynamic: false,
                props: vec![],
                has_spread: false,
                slots_used: vec![],
                static_classes: vec![],
                has_dynamic_class: false,
                dynamic_classes: vec![],
                v_models: vec![],
                bindings: vec![],
                events: vec![],
                span: verter_span::Span::new(0, 0),
            },
        ],
    );

    let cursor = source.find("  <\n").unwrap() + 3;
    let pos = line_index.offset_to_position(cursor as u32).unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        Some(&structure),
    );

    assert!(result.is_some(), "should return completions for tag names");
    let items = result.unwrap().items;
    let my_comp = items
        .iter()
        .find(|i| i.label == "MyComp")
        .unwrap_or_else(|| {
            panic!(
                "should include component 'MyComp': {:?}",
                items.iter().map(|i| &i.label).collect::<Vec<_>>()
            )
        });
    // A component tag must use the CLASS kind (class icon), matching the
    // `ClientOnly` precedent — NOT MODULE (the namespace `{}` icon).
    // Discriminating: pre-fix all component tags used `CompletionItemKind::MODULE`.
    assert_eq!(
        my_comp.kind,
        Some(CompletionItemKind::CLASS),
        "component tag item must use the CLASS completion kind"
    );
    assert_ne!(
        my_comp.kind,
        Some(CompletionItemKind::MODULE),
        "component tag item must NOT use the MODULE completion kind (the `{{}}` icon)"
    );
}

/// Find a completion item by label, panicking with the full label list on miss.
fn find_item<'a>(items: &'a [CompletionItem], label: &str) -> &'a CompletionItem {
    items.iter().find(|i| i.label == label).unwrap_or_else(|| {
        panic!(
            "expected item {label:?}, got: {:?}",
            items.iter().map(|i| &i.label).collect::<Vec<_>>()
        )
    })
}

#[test]
fn tag_name_uppercase_script_binding_stays_module_kind() {
    // KIND POLICY (site `tag_name_completions` ~515): an uppercase script binding
    // is a HEURISTIC component candidate (first-char-uppercase guess), NOT a
    // confirmed component. It must stay MODULE — CLASS is reserved for confirmed
    // component tags, so an arbitrary `const Foo = ...` does not get a misleading
    // component icon.
    let analysis = make_analysis(
        vec![AnalyzedBinding {
            name: "MyWidget".to_string(),
            kind: AnalyzedBindingKind::Const,
            is_reactive: false,
            reactivity_kind: ReactivityKind::None,
            type_annotation: None,
            initializer: None,
            span: verter_span::Span::new(0, 0),
            used_in_script: false,
            used_in_style: false,
        }],
        vec![],
        vec![],
    );
    let items = tag_name_completions(&analysis, None, None);
    let item = find_item(&items, "MyWidget");
    assert_eq!(
        item.kind,
        Some(CompletionItemKind::MODULE),
        "uppercase script binding is a heuristic candidate and must stay MODULE, not CLASS"
    );
    assert_ne!(item.kind, Some(CompletionItemKind::CLASS));
}

#[test]
fn tag_name_uppercase_nontype_import_stays_module_kind() {
    // KIND POLICY (site `tag_name_completions` ~542): an uppercase non-type import
    // is a HEURISTIC component candidate, NOT a confirmed component. It must stay
    // MODULE — the uppercase-first-char guess must not claim the component icon.
    let analysis = make_analysis(
        vec![],
        vec![AnalyzedImport {
            source: "./Foo.vue".to_string(),
            owner: verter_type_expr::TopLevelOwnerId::instance(0),
            is_type_only: false,
            bindings: vec![AnalyzedImportBinding {
                name: "Foo".to_string(),
                kind: ImportBindingKind::Default,
                imported_name: None,
                is_type_only: false,
                vue_api: None,
                span: verter_span::Span::new(0, 0),
            }],
            span: verter_span::Span::new(0, 0),
            resolved_canonical_id: None,
        }],
        vec![],
    );
    let items = tag_name_completions(&analysis, None, None);
    let item = find_item(&items, "Foo");
    assert_eq!(
        item.kind,
        Some(CompletionItemKind::MODULE),
        "uppercase non-type import is a heuristic candidate and must stay MODULE, not CLASS"
    );
    assert_ne!(item.kind, Some(CompletionItemKind::CLASS));
}

#[test]
fn tag_name_workspace_auto_import_uses_class_kind() {
    // GAP (kind coverage, site `tag_name_completions` ~569): a workspace
    // auto-import component tag must use CLASS, not MODULE — and carry the
    // sanitized `data.component_name`.
    let analysis = make_analysis(vec![], vec![], vec![]);
    let ws = [WorkspaceComponent {
        name: "ModelNamed".to_string(),
        import_path: "./Model.Named.vue".to_string(),
    }];
    let items = tag_name_completions(&analysis, Some(&ws), Some("file:///App.vue"));
    let item = find_item(&items, "ModelNamed");
    assert_eq!(
        item.kind,
        Some(CompletionItemKind::CLASS),
        "workspace auto-import tag item must use CLASS"
    );
    assert_ne!(item.kind, Some(CompletionItemKind::MODULE));
    // The resolve envelope carries the sanitized binding name + real path.
    let data = item.data.as_ref().expect("auto-import data envelope");
    assert_eq!(data["component_name"], "ModelNamed");
    assert_eq!(data["import_path"], "./Model.Named.vue");
}

#[test]
fn tag_name_workspace_label_collision_emits_single_first_wins_item() {
    // COLLISION DEDUP (site `tag_name_completions` workspace-component emission):
    // two distinct workspace carriers can sanitize to the SAME identifier — e.g.
    // `Model.Named.vue` and `ModelNamed.vue` BOTH → `ModelNamed`. `build_workspace_components`
    // sorts by canonical path and surfaces BOTH candidates (lex-first FIRST), so the
    // SYNTHESIZER must dedup by label and keep the FIRST (lexicographically-first
    // canonical path). Without dedup the user sees TWO indistinguishable `ModelNamed`
    // tag items with different `import_path`s.
    //
    // DISCRIMINATING: pre-fix the synthesizer emitted both, so the count was 2.
    let analysis = make_analysis(vec![], vec![], vec![]);
    // Mirror `build_workspace_components` output ordering: lex-first canonical path
    // (`/ws/src/Model.Named.vue`) FIRST, the later path (`/ws/src/ModelNamed.vue`) second.
    let ws = [
        WorkspaceComponent {
            name: "ModelNamed".to_string(),
            import_path: "./Model.Named.vue".to_string(),
        },
        WorkspaceComponent {
            name: "ModelNamed".to_string(),
            import_path: "./ModelNamed.vue".to_string(),
        },
    ];
    let items = tag_name_completions(&analysis, Some(&ws), Some("file:///App.vue"));

    // EXACTLY ONE `ModelNamed` tag item — not two indistinguishable collisions.
    let model_named: Vec<&CompletionItem> =
        items.iter().filter(|i| i.label == "ModelNamed").collect();
    assert_eq!(
        model_named.len(),
        1,
        "two colliding workspace carriers must dedup to a SINGLE tag item, got: {:?}",
        model_named
            .iter()
            .map(|i| i.data.as_ref().map(|d| d["import_path"].clone()))
            .collect::<Vec<_>>()
    );

    // The SURVIVING item is the FIRST (lexicographically-first canonical path).
    let item = model_named[0];
    assert_eq!(
        item.kind,
        Some(CompletionItemKind::CLASS),
        "the surviving collision item must keep the CLASS kind"
    );
    let data = item.data.as_ref().expect("auto-import data envelope");
    assert_eq!(
        data["import_path"], "./Model.Named.vue",
        "first-wins: the surviving item must carry the lexicographically-first carrier path"
    );
    assert_eq!(data["component_name"], "ModelNamed");
}

#[test]
fn workspace_auto_import_kind_is_class_in_tag_position_but_module_in_expression_scope() {
    // KIND POLICY discriminator across the TWO call sites for the SAME workspace
    // component:
    // - `tag_name_completions` (tag position, site ~569): the item is inserted as
    //   a `<Tag>` and earns the component icon → CLASS.
    // - `template_completions` (EXPRESSION / INTERPOLATION scope, site ~990): the
    //   SAME component is referenced as a value binding, not a tag, so it stays
    //   MODULE. The kind is context-dependent, NOT a property of the component.
    //
    // Also pins the NEGATIVE: a plain value import (NOT a component) stays MODULE
    // in expression scope — the policy must not bleed onto ordinary imports.
    let analysis = make_analysis(
        vec![],
        vec![AnalyzedImport {
            // A plain value import (NOT a component) — stays MODULE everywhere.
            source: "./utils".to_string(),
            owner: verter_type_expr::TopLevelOwnerId::instance(0),
            is_type_only: false,
            bindings: vec![AnalyzedImportBinding {
                name: "formatDate".to_string(),
                kind: ImportBindingKind::Named,
                imported_name: None,
                is_type_only: false,
                vue_api: None,
                span: verter_span::Span::new(0, 0),
            }],
            span: verter_span::Span::new(0, 0),
            resolved_canonical_id: None,
        }],
        vec![],
    );
    let ws = [WorkspaceComponent {
        name: "ModelNamed".to_string(),
        import_path: "./Model.Named.vue".to_string(),
    }];

    // TAG position: CLASS.
    let tag_items = tag_name_completions(&analysis, Some(&ws), Some("file:///App.vue"));
    let tag_comp = find_item(&tag_items, "ModelNamed");
    assert_eq!(
        tag_comp.kind,
        Some(CompletionItemKind::CLASS),
        "in tag position a confirmed workspace component must use CLASS"
    );

    // EXPRESSION / INTERPOLATION scope: the SAME component is MODULE.
    let expr_items = template_completions(&analysis, Some(&ws), Some("file:///App.vue"), None);
    let expr_comp = find_item(&expr_items, "ModelNamed");
    assert_eq!(
        expr_comp.kind,
        Some(CompletionItemKind::MODULE),
        "in expression/interpolation scope the workspace item is a value ref → MODULE, not CLASS"
    );
    assert_ne!(expr_comp.kind, Some(CompletionItemKind::CLASS));

    // NEGATIVE: a genuine non-component import binding stays MODULE in expression
    // scope — the policy must NOT relabel ordinary value imports.
    let util = find_item(&expr_items, "formatDate");
    assert_eq!(
        util.kind,
        Some(CompletionItemKind::MODULE),
        "a non-component import binding must remain MODULE, not be relabeled CLASS"
    );
}

#[test]
fn test_tag_name_includes_vue_builtins() {
    let source = "<template>\n  <\n</template>\n<script setup>\n</script>";
    let blocks = test_carrier_blocks(source);
    let structure = test_structure(source, false);
    let line_index = LineIndex::new_utf16(source);

    let analysis = make_analysis_with_template(vec![], vec![]);

    let cursor = source.find("  <\n").unwrap() + 3;
    let pos = line_index.offset_to_position(cursor as u32).unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        Some(&structure),
    );

    assert!(result.is_some());
    let items = result.unwrap().items;
    assert!(
        items.iter().any(|i| i.label == "Transition"),
        "should include Vue built-in 'Transition': {:?}",
        items.iter().map(|i| &i.label).collect::<Vec<_>>()
    );
    assert!(
        items.iter().any(|i| i.label == "KeepAlive"),
        "should include 'KeepAlive'"
    );
    assert!(
        items.iter().any(|i| i.label == "Teleport"),
        "should include 'Teleport'"
    );
    assert!(
        items.iter().any(|i| i.label == "Suspense"),
        "should include 'Suspense'"
    );
    assert!(
        items.iter().any(|i| i.label == "slot"),
        "should include 'slot'"
    );
    assert!(
        items.iter().any(|i| i.label == "template"),
        "should include 'template'"
    );
}

#[test]
fn test_attr_name_no_script_bindings() {
    // Cursor in attribute position `<div |>` — should NOT include `count`
    let source =
        "<template>\n  <div >\n</template>\n<script setup>\nconst count = ref(0)\n</script>";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);

    let analysis = make_analysis_with_template(
        vec![AnalyzedBinding {
            name: "count".to_string(),
            kind: AnalyzedBindingKind::Const,
            is_reactive: true,
            reactivity_kind: ReactivityKind::Ref,
            type_annotation: None,
            initializer: None,
            span: verter_span::Span::new(0, 0),
            used_in_script: false,
            used_in_style: false,
        }],
        vec![],
    );

    // Position on the space between `div` and `>`
    let cursor = source.find("<div >").unwrap() + 5; // space before >
    let pos = line_index.offset_to_position(cursor as u32).unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );

    if let Some(cr) = result {
        assert!(
            !cr.items.iter().any(|i| i.label == "count"),
            "attribute name position should NOT include script binding 'count', got: {:?}",
            cr.items.iter().map(|i| &i.label).collect::<Vec<_>>()
        );
    }
}

#[test]
fn test_attr_name_includes_directives() {
    // Cursor in attribute position `<div |>` — should include Vue directives
    let source = "<template>\n  <div >\n</template>\n<script setup>\n</script>";
    let blocks = test_carrier_blocks(source);
    let structure = test_structure(source, false);
    let line_index = LineIndex::new_utf16(source);

    let analysis = make_analysis_with_template(vec![], vec![]);

    let cursor = source.find("<div >").unwrap() + 5;
    let pos = line_index.offset_to_position(cursor as u32).unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        Some(&structure),
    );

    assert!(
        result.is_some(),
        "should return completions for attribute names"
    );
    let items = result.unwrap().items;
    assert!(
        items.iter().any(|i| i.label == "v-if"),
        "should include 'v-if': {:?}",
        items.iter().map(|i| &i.label).collect::<Vec<_>>()
    );
    assert!(
        items.iter().any(|i| i.label == "v-for"),
        "should include 'v-for'"
    );
    assert!(
        items.iter().any(|i| i.label == "v-model"),
        "should include 'v-model'"
    );
    assert!(
        items.iter().any(|i| i.label == "@click"),
        "should include '@click'"
    );
    // Negative: should NOT include tag names
    assert!(
        !items.iter().any(|i| i.label == "div"),
        "should NOT include HTML element 'div' in attribute position"
    );
}

#[test]
fn test_text_content_no_bindings() {
    // Cursor in text content `<div>text|</div>` — should NOT offer bindings as completions
    let source =
        "<template>\n  <div>some text</div>\n</template>\n<script setup>\nconst count = ref(0)\n</script>";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);

    let analysis = make_analysis_with_template(
        vec![AnalyzedBinding {
            name: "count".to_string(),
            kind: AnalyzedBindingKind::Const,
            is_reactive: true,
            reactivity_kind: ReactivityKind::Ref,
            type_annotation: None,
            initializer: None,
            span: verter_span::Span::new(0, 0),
            used_in_script: false,
            used_in_style: false,
        }],
        vec![],
    );

    let cursor = source.find("some text").unwrap() + 4; // inside text
    let pos = line_index.offset_to_position(cursor as u32).unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );

    // Text content should return None (no completions)
    if let Some(cr) = result {
        assert!(
            !cr.items.iter().any(|i| i.label == "count"),
            "text content position should NOT include 'count', got: {:?}",
            cr.items.iter().map(|i| &i.label).collect::<Vec<_>>()
        );
    }
}

#[test]
fn test_mustache_shows_bindings() {
    // Cursor inside mustache `{{ | }}` — should include `count` (already works, regression guard)
    let source =
        "<template>\n  {{ }}\n</template>\n<script setup>\nconst count = ref(0)\n</script>";
    let blocks = test_carrier_blocks(source);
    let structure = test_structure(source, false);
    let line_index = LineIndex::new_utf16(source);

    let analysis = make_analysis_with_template(
        vec![AnalyzedBinding {
            name: "count".to_string(),
            kind: AnalyzedBindingKind::Const,
            is_reactive: true,
            reactivity_kind: ReactivityKind::Ref,
            type_annotation: None,
            initializer: None,
            span: verter_span::Span::new(0, 0),
            used_in_script: false,
            used_in_style: false,
        }],
        vec![],
    );

    let cursor = source.find("{{ }}").unwrap() + 3; // inside {{ }}
    let pos = line_index.offset_to_position(cursor as u32).unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        Some(&structure),
    );

    assert!(result.is_some(), "should return completions in mustache");
    let items = result.unwrap().items;
    assert!(
        items.iter().any(|i| i.label == "count"),
        "mustache should include 'count'"
    );
}

#[test]
fn test_attr_value_shows_bindings() {
    // Cursor inside attribute value `:prop="|"` — should include `count`
    let source = "<template>\n  <div :foo=\"\"></div>\n</template>\n<script setup>\nconst count = ref(0)\n</script>";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);

    // Build proper element with directive data
    let dir_start = source.find(":foo").unwrap() as u32;
    let dir_end = source.find(":foo=\"\"").unwrap() as u32 + ":foo=\"\"".len() as u32;
    let expr_start = dir_start + ":foo=\"".len() as u32; // empty expression between quotes
    let expr_end = expr_start; // empty

    let el_start = source.find("<div").unwrap() as u32;
    let el_open_end = source[el_start as usize..]
        .find('>')
        .map(|i| el_start + i as u32 + 1)
        .unwrap();
    let close_start = source.find("</div>").unwrap() as u32;
    let el_end = close_start + "</div>".len() as u32;

    let analysis = FileAnalysisSnapshot {
        bindings: vec![AnalyzedBinding {
            name: "count".to_string(),
            kind: AnalyzedBindingKind::Const,
            is_reactive: true,
            reactivity_kind: ReactivityKind::Ref,
            type_annotation: None,
            initializer: None,
            span: verter_span::Span::new(0, 0),
            used_in_script: false,
            used_in_style: false,
        }],
        template: Some(
            (verter_session_query::analysis::template::TemplateAnalysisSnapshot {
                elements: vec![verter_session_query::analysis::template::TemplateElement {
                    tag: "div".to_string(),
                    is_component: false,
                    is_self_closing: false,
                    namespace: verter_session_query::analysis::template::ElementNamespace::Html,
                    attributes: vec![],
                    directives: vec![
                        verter_session_query::analysis::template::TemplateDirective {
                            name: "bind".to_string(),
                            raw_name: ":foo".to_string(),
                            argument: Some("foo".to_string()),
                            modifiers: vec![],
                            expression: Some(String::new()),
                            span: verter_span::Span::new(dir_start, dir_end),
                            name_end: dir_start + ":foo".len() as u32,
                            arg_span: None,
                            expression_span: Some(verter_span::Span::new(expr_start, expr_end)),
                            modifier_spans: vec![],
                        },
                    ],
                    span: verter_span::Span::new(el_start, el_end),
                    tag_span_end: el_open_end,
                    content_end: close_start,
                    ..Default::default()
                }],
                ..Default::default()
            })
            .into(),
        ),
        ..Default::default()
    };

    let cursor = source.find(":foo=\"\"").unwrap() + 6; // between the quotes
    let pos = line_index.offset_to_position(cursor as u32).unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );

    assert!(result.is_some(), "should return completions in attr value");
    let items = result.unwrap().items;
    assert!(
        items.iter().any(|i| i.label == "count"),
        "attribute value should include 'count'"
    );
}

// =========================================================================
// v-model modifier completions
// =========================================================================

#[test]
fn test_vmodel_modifier_completions() {
    let source = "<template><input v-model.></template>\n<script setup>\n</script>";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);
    let analysis = make_vmodel_directive_analysis("input", &[], source);

    let dot_pos = source.find("v-model.").unwrap() + 8;
    let pos = line_index.offset_to_position(dot_pos as u32).unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );

    assert!(result.is_some(), "should return completions after v-model.");
    let items = result.unwrap().items;
    assert!(
        items.iter().any(|i| i.label == "lazy"),
        "v-model should include 'lazy': {:?}",
        items.iter().map(|i| &i.label).collect::<Vec<_>>()
    );
    assert!(
        items.iter().any(|i| i.label == "number"),
        "v-model should include 'number'"
    );
    assert!(
        items.iter().any(|i| i.label == "trim"),
        "v-model should include 'trim'"
    );
    // Negative: should NOT include event modifiers
    assert!(
        !items.iter().any(|i| i.label == "stop"),
        "v-model should NOT include 'stop'"
    );
}

// ── Suppress completions inside generic/attrs attribute values ───────────────

#[test]
fn test_no_completions_inside_generic_attr_value() {
    let source = r#"<script setup lang="ts" generic="T extends string">
const msg = ref('hello')
</script>
<template><div>{{ msg }}</div></template>"#;
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);

    // Position inside generic="T extends |string" (line 0, character 43)
    let generic_value_pos = source.find("T extends string").unwrap();
    let col = generic_value_pos; // All on line 0
    let position = Position {
        line: 0,
        character: col as u32 + 10, // Inside the value
    };
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &position,
        source,
        &blocks,
        None,
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );

    // Positive: should return None (delegate to TypeProvider)
    assert!(
        result.is_none(),
        "should return None for cursor inside generic attribute value, got: {:?}",
        result.map(|r| r.items.len())
    );
}

#[test]
fn test_no_completions_inside_attrs_attr_value() {
    let source = r#"<script setup lang="ts" attrs="{ class: string }">
const msg = ref('hello')
</script>
<template><div>{{ msg }}</div></template>"#;
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);

    // Position inside attrs="{ class: |string }" (line 0)
    let attrs_value_pos = source.find("{ class: string }").unwrap();
    let col = attrs_value_pos;
    let position = Position {
        line: 0,
        character: col as u32 + 5, // Inside the value
    };
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &position,
        source,
        &blocks,
        None,
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );

    // Positive: should return None (delegate to TypeProvider)
    assert!(
        result.is_none(),
        "should return None for cursor inside attrs attribute value, got: {:?}",
        result.map(|r| r.items.len())
    );
}

#[test]
fn test_normal_script_attr_completions_outside_ts_values() {
    let source = r#"<script setup lang="ts" generic="T" >
const msg = ref('hello')
</script>
<template><div>{{ msg }}</div></template>"#;
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);

    // Position on the opening tag but outside any attribute value (after generic="T" )
    // The space before > at line 0
    let pos = source.find(" >").unwrap();
    let position = Position {
        line: 0,
        character: pos as u32,
    };
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &position,
        source,
        &blocks,
        None,
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );

    // Positive: should return completions (not suppressed)
    assert!(
        result.is_some(),
        "should return attribute completions outside TS attr values"
    );
}

#[test]
fn test_script_completions_have_sort_text() {
    let source = "<script setup>\nlet ddd = 1\n\n</script>\n";
    let blocks = test_carrier_blocks(source);
    let line_index = LineIndex::new_utf16(source);

    let analysis = make_analysis(
        vec![AnalyzedBinding {
            name: "ddd".to_string(),
            kind: AnalyzedBindingKind::Let,
            is_reactive: false,
            reactivity_kind: ReactivityKind::None,
            type_annotation: None,
            initializer: None,
            span: verter_span::Span::new(0, 0),
            used_in_script: false,
            used_in_style: false,
        }],
        vec![AnalyzedImport {
            source: "vue".to_string(),
            owner: verter_type_expr::TopLevelOwnerId::instance(0),
            is_type_only: false,
            bindings: vec![AnalyzedImportBinding {
                name: "ref".to_string(),
                kind: ImportBindingKind::Named,
                imported_name: None,
                is_type_only: false,
                vue_api: Some(VueApiClassification::Ref),
                span: verter_span::Span::new(0, 0),
            }],
            span: verter_span::Span::new(0, 0),
            resolved_canonical_id: None,
        }],
        vec![],
    );

    // Position on empty line inside script
    let position = Position {
        line: 2,
        character: 0,
    };
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &position,
        source,
        &blocks,
        Some(&analysis),
        &line_index,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(result.is_some());
    let items = result.unwrap().items;

    // Local binding should have sort_text starting with "0" (highest priority)
    let ddd_item = items
        .iter()
        .find(|i| i.label == "ddd")
        .expect("ddd should be in completions");
    assert!(
        ddd_item
            .sort_text
            .as_ref()
            .is_some_and(|s| s.starts_with('0')),
        "local binding 'ddd' should have sort_text starting with '0', got {:?}",
        ddd_item.sort_text
    );

    // Import should have sort_text starting with "1" (below locals, above globals)
    let ref_item = items
        .iter()
        .find(|i| i.label == "ref")
        .expect("ref should be in completions");
    assert!(
        ref_item
            .sort_text
            .as_ref()
            .is_some_and(|s| s.starts_with('1')),
        "import 'ref' should have sort_text starting with '1', got {:?}",
        ref_item.sort_text
    );

    // Negative: no items should have None sort_text
    for item in &items {
        assert!(
            item.sort_text.is_some(),
            "all script completion items should have sort_text, but '{}' has None",
            item.label
        );
    }
}

// ── is_member_access_in_tsx tests ──────────────────────────────────────

#[test]
fn test_member_access_regular_dot() {
    // `action.` — cursor right after the dot
    let tsx = "action.";
    assert!(
        is_member_access_in_tsx(tsx, tsx.len() as u32),
        "should detect member access after 'action.'"
    );
}

#[test]
fn test_member_access_optional_chaining() {
    // `action?.` — optional chaining
    let tsx = "action?.";
    assert!(
        is_member_access_in_tsx(tsx, tsx.len() as u32),
        "should detect optional chaining after 'action?.'"
    );
}

#[test]
fn test_member_access_after_paren() {
    // `foo().` — member access after call expression
    let tsx = "foo().";
    assert!(
        is_member_access_in_tsx(tsx, tsx.len() as u32),
        "should detect member access after 'foo().'"
    );
}

#[test]
fn test_member_access_after_bracket() {
    // `arr[0].` — member access after index
    let tsx = "arr[0].";
    assert!(
        is_member_access_in_tsx(tsx, tsx.len() as u32),
        "should detect member access after 'arr[0].'"
    );
}

#[test]
fn test_member_access_with_trailing_whitespace() {
    // `foo.  ` — cursor after whitespace following dot
    let tsx = "foo.  ";
    assert!(
        is_member_access_in_tsx(tsx, tsx.len() as u32),
        "should detect member access even with trailing whitespace after dot"
    );
}

#[test]
fn test_member_access_in_mustache_context() {
    // Simulates TSX output like `{action.}` in template
    let tsx = "const __r = <div>{action.}</div>";
    let dot_pos = tsx.find("action.").unwrap() + "action.".len();
    assert!(
        is_member_access_in_tsx(tsx, dot_pos as u32),
        "should detect member access inside JSX expression"
    );
}

#[test]
fn test_member_access_dollar_prefix() {
    // `$route.` — dollar-prefixed identifier
    let tsx = "$route.";
    assert!(
        is_member_access_in_tsx(tsx, tsx.len() as u32),
        "should detect member access after '$route.'"
    );
}

#[test]
fn test_no_member_access_empty_mustache() {
    // `{{ }}` — no dot, no member access
    let tsx = "const __r = <div>{}</div>";
    let cursor = tsx.find("{}").unwrap() + 1; // inside braces
    assert!(
        !is_member_access_in_tsx(tsx, cursor as u32),
        "should NOT detect member access in empty expression"
    );
}

#[test]
fn test_no_member_access_identifier_only() {
    // `count` — just a bare identifier
    let tsx = "count";
    assert!(
        !is_member_access_in_tsx(tsx, tsx.len() as u32),
        "should NOT detect member access for bare identifier"
    );
}

#[test]
fn test_no_member_access_at_start() {
    // offset 0
    let tsx = ".foo";
    assert!(
        !is_member_access_in_tsx(tsx, 0),
        "should NOT detect member access at offset 0"
    );
}

#[test]
fn test_no_member_access_spread() {
    // `...foo` — spread operator, not member access
    // cursor at position 3 (right after `..`) — spread, not member access
    let tsx = "{..}";
    assert!(
        !is_member_access_in_tsx(tsx, 3),
        "should NOT detect member access for spread-like '..'"
    );
}

#[test]
fn test_no_member_access_leading_dot() {
    // `.5` — numeric literal starting with dot
    let tsx = " .5";
    assert!(
        !is_member_access_in_tsx(tsx, 2),
        "should NOT detect member access for leading dot (space before dot)"
    );
}

#[test]
fn test_member_access_underscore_identifier() {
    let tsx = "_private.";
    assert!(
        is_member_access_in_tsx(tsx, tsx.len() as u32),
        "should detect member access after '_private.'"
    );
}

#[test]
fn test_member_access_chained() {
    // `a.b.` — chained member access, cursor at end
    let tsx = "a.b.";
    assert!(
        is_member_access_in_tsx(tsx, tsx.len() as u32),
        "should detect member access in chained 'a.b.'"
    );
}

#[test]
fn test_member_access_partial_identifier_after_dot() {
    // `foo.te` — cursor at end, user typed partial member name
    let tsx = "foo.te";
    assert!(
        is_member_access_in_tsx(tsx, tsx.len() as u32),
        "should detect member access in 'foo.te' (partial identifier after dot)"
    );
}

#[test]
fn test_member_access_cursor_mid_identifier() {
    // `foo.teff` — cursor at position 6 (after 'te', before 'ff')
    let tsx = "foo.teff";
    assert!(
        is_member_access_in_tsx(tsx, 6),
        "should detect member access at cursor mid-identifier 'foo.te|ff'"
    );
}

#[test]
fn test_member_access_partial_after_optional_chain() {
    // `foo?.va` — cursor at end
    let tsx = "foo?.va";
    assert!(
        is_member_access_in_tsx(tsx, tsx.len() as u32),
        "should detect member access in 'foo?.va' (partial after optional chain)"
    );
}

#[test]
fn test_member_access_single_char_after_dot() {
    // `obj.t` — just one char typed after dot
    let tsx = "obj.t";
    assert!(
        is_member_access_in_tsx(tsx, tsx.len() as u32),
        "should detect member access in 'obj.t' (single char after dot)"
    );
}

#[test]
fn test_member_access_in_jsx_partial() {
    // Simulates `{action.tex}` in JSX with cursor after 'tex'
    let tsx = "const __r = <div>{action.tex}</div>";
    let cursor = tsx.find("action.tex").unwrap() + "action.tex".len();
    assert!(
        is_member_access_in_tsx(tsx, cursor as u32),
        "should detect member access inside JSX expression with partial identifier"
    );
}

#[test]
fn test_no_member_access_standalone_identifier_not_dot() {
    // `foobar` — no dot at all, just identifier chars
    let tsx = "foobar";
    assert!(
        !is_member_access_in_tsx(tsx, tsx.len() as u32),
        "should NOT detect member access for standalone identifier 'foobar'"
    );
}

#[test]
fn test_template_completions_include_vfor_variables() {
    use verter_session_query::analysis::template::{
        TemplateAnalysisSnapshot, TemplateElement, VForDirective,
    };

    let analysis = FileAnalysisSnapshot {
        bindings: vec![AnalyzedBinding {
            name: "items".to_string(),
            kind: AnalyzedBindingKind::Const,
            is_reactive: false,
            reactivity_kind: ReactivityKind::None,
            type_annotation: None,
            initializer: None,
            span: verter_span::Span::new(0, 0),
            used_in_script: false,
            used_in_style: false,
        }],
        template: Some(
            (TemplateAnalysisSnapshot {
                elements: vec![TemplateElement {
                    tag: "div".to_string(),
                    span: verter_span::Span::new(100, 200),
                    v_for: Some(VForDirective {
                        variable: "item".to_string(),
                        index: Some("idx".to_string()),
                        iterable: "items".to_string(),
                        has_key: false,
                        key_expression: None,
                        key_uses_index: false,
                        span: verter_span::Span::new(105, 130),
                    }),
                    ..Default::default()
                }],
                ..Default::default()
            })
            .into(),
        ),
        ..Default::default()
    };

    // Cursor inside the v-for element (offset 150 is within span 100..200)
    let items = template_completions(&analysis, None, None, Some(150));
    let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();

    // Positive: v-for variables are included
    assert!(
        labels.contains(&"item"),
        "v-for variable 'item' should be in completions"
    );
    assert!(
        labels.contains(&"idx"),
        "v-for index 'idx' should be in completions"
    );
    // Also includes script bindings
    assert!(
        labels.contains(&"items"),
        "script binding 'items' should be in completions"
    );
}

#[test]
fn test_template_completions_vfor_not_included_outside_scope() {
    use verter_session_query::analysis::template::{
        TemplateAnalysisSnapshot, TemplateElement, VForDirective,
    };

    let analysis = FileAnalysisSnapshot {
        template: Some(
            (TemplateAnalysisSnapshot {
                elements: vec![TemplateElement {
                    tag: "div".to_string(),
                    span: verter_span::Span::new(100, 200),
                    v_for: Some(VForDirective {
                        variable: "item".to_string(),
                        index: None,
                        iterable: "items".to_string(),
                        has_key: false,
                        key_expression: None,
                        key_uses_index: false,
                        span: verter_span::Span::new(105, 130),
                    }),
                    ..Default::default()
                }],
                ..Default::default()
            })
            .into(),
        ),
        ..Default::default()
    };

    // Cursor outside the v-for element (offset 50 is before span 100..200)
    let items = template_completions(&analysis, None, None, Some(50));
    let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();

    // Negative: v-for variables must NOT be included outside their scope
    assert!(
        !labels.contains(&"item"),
        "v-for variable 'item' must not appear outside scope"
    );
}

#[test]
fn test_template_completions_vfor_destructured_pattern() {
    use verter_session_query::analysis::template::{
        TemplateAnalysisSnapshot, TemplateElement, VForDirective,
    };

    let analysis = FileAnalysisSnapshot {
        template: Some(
            (TemplateAnalysisSnapshot {
                elements: vec![TemplateElement {
                    tag: "li".to_string(),
                    span: verter_span::Span::new(100, 300),
                    v_for: Some(VForDirective {
                        variable: "{ name, email }".to_string(),
                        index: None,
                        iterable: "users".to_string(),
                        has_key: false,
                        key_expression: None,
                        key_uses_index: false,
                        span: verter_span::Span::new(105, 140),
                    }),
                    ..Default::default()
                }],
                ..Default::default()
            })
            .into(),
        ),
        ..Default::default()
    };

    let items = template_completions(&analysis, None, None, Some(150));
    let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();

    // Positive: destructured names should appear individually
    assert!(
        labels.contains(&"name"),
        "destructured 'name' should be in completions"
    );
    assert!(
        labels.contains(&"email"),
        "destructured 'email' should be in completions"
    );
    // Negative: the raw pattern should NOT appear as-is
    assert!(
        !labels.contains(&"{ name, email }"),
        "raw pattern must not appear as completion"
    );
}

// =========================================================================
// Component Prop/Event Completions via Macro Fallback
// =========================================================================

#[test]
fn test_component_prop_completions_from_macros() {
    // Parent SFC: <template><MyChild |></template>
    // The cursor `|` is after `<MyChild ` in attribute position
    let source = "<template>\n  <MyChild >\n</template>\n<script setup>\nimport MyChild from './MyChild.vue'\n</script>";
    let blocks = test_carrier_blocks(source);
    let structure = test_structure(source, false);
    let line_index = LineIndex::new_utf16(source);

    // Parent analysis: has a component usage for MyChild
    let parent_analysis = FileAnalysisSnapshot {
        bindings: vec![AnalyzedBinding {
            name: "count".to_string(),
            kind: AnalyzedBindingKind::Const,
            is_reactive: true,
            reactivity_kind: ReactivityKind::Ref,
            type_annotation: None,
            initializer: None,
            span: verter_span::Span::new(0, 0),
            used_in_script: false,
            used_in_style: false,
        }],
        template: Some(
            (verter_session_query::analysis::template::TemplateAnalysisSnapshot {
                components: vec![
                    verter_session_query::analysis::template::TemplateComponentUsage {
                        name: "MyChild".to_string(),
                        import_source: Some("./MyChild.vue".to_string()),
                        is_dynamic: false,
                        props: vec![],
                        has_spread: false,
                        slots_used: vec![],
                        static_classes: vec![],
                        has_dynamic_class: false,
                        dynamic_classes: vec![],
                        v_models: vec![],
                        bindings: vec![],
                        events: vec![],
                        span: verter_span::Span::new(0, 0),
                    },
                ],
                ..Default::default()
            })
            .into(),
        ),
        ..Default::default()
    };

    // Child analysis: has defineProps with prop_fields and defineEmits with emit_fields
    // but empty template.prop_definitions / emit_definitions (the normal state)
    let child_analysis = FileAnalysisSnapshot {
        macros: verter_session_query::analysis::file_analysis::SharedList::new(vec![
            AnalyzedMacro {
                edit_anchors: Default::default(),
                kind: AnalyzedMacroKind::DefineProps,
                owner: verter_type_expr::TopLevelOwnerId::instance(0),
                is_type_based: true,
                type_references: vec![],
                binding_name: None,
                model_name: None,
                has_inherit_attrs_false: false,
                component_name: None,
                prop_fields: vec![
                    verter_session_query::analysis::types::AnalyzedPropField {
                        name: "foo".to_string(),
                        span: verter_span::Span::new(0, 3),
                        type_annotation: None,
                        is_optional: false,
                        description: None,
                        tags: vec![],
                        resolution_source: TypeResolutionSource::Rust,
                        resolution_error: None,
                        payload: None,
                        type_expr_scope: None,
                        declared_in_macro_type_arg: false,
                        constructor_bindings: Vec::new(),
                    },
                    verter_session_query::analysis::types::AnalyzedPropField {
                        name: "barBaz".to_string(),
                        span: verter_span::Span::new(10, 16),
                        type_annotation: None,
                        is_optional: false,
                        description: None,
                        tags: vec![],
                        resolution_source: TypeResolutionSource::Rust,
                        resolution_error: None,
                        payload: None,
                        type_expr_scope: None,
                        declared_in_macro_type_arg: false,
                        constructor_bindings: Vec::new(),
                    },
                ],
                emit_fields: vec![],
                slot_fields: vec![],
                default_keys: vec![],
                runtime_members_fully_enumerated: false,
                expose_fields: vec![],
                default_values: Vec::new(),
                resolved_local_types: Vec::new(),
                parsed_type_argument: None,
                parsed_type_argument_scope: None,
                span: verter_span::Span::new(0, 0),
            },
            AnalyzedMacro {
                edit_anchors: Default::default(),
                kind: AnalyzedMacroKind::DefineEmits,
                owner: verter_type_expr::TopLevelOwnerId::instance(0),
                is_type_based: true,
                type_references: vec![],
                binding_name: None,
                model_name: None,
                has_inherit_attrs_false: false,
                component_name: None,
                prop_fields: vec![],
                emit_fields: vec![verter_session_query::analysis::types::AnalyzedEmitField {
                    name: "custom".to_string(),
                    span: verter_span::Span::new(0, 6),
                    call_signature_span: None,
                    payload_type: None,
                    description: None,
                    tags: vec![],
                    payload: None,
                    payload_expr_scope: None,
                }],
                slot_fields: vec![],
                default_keys: vec![],
                runtime_members_fully_enumerated: false,
                expose_fields: vec![],
                default_values: Vec::new(),
                resolved_local_types: Vec::new(),
                parsed_type_argument: None,
                parsed_type_argument_scope: None,
                span: verter_span::Span::new(0, 0),
            },
        ]),
        template: Some(
            (verter_session_query::analysis::template::TemplateAnalysisSnapshot::default()).into(),
        ),
        ..Default::default()
    };

    // Cursor at `<MyChild |>` — right before `>`
    let cursor_pos = source.find("<MyChild >").unwrap() + "<MyChild ".len();
    let pos = line_index.offset_to_position(cursor_pos as u32).unwrap();

    let resolve: Box<dyn Fn(&str, Option<&str>) -> Option<FileAnalysisSnapshot>> =
        Box::new(move |source_path: &str, _component_name: Option<&str>| {
            if source_path == "./MyChild.vue" {
                Some(child_analysis.clone())
            } else {
                None
            }
        });

    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&parent_analysis),
        &line_index,
        Some(&*resolve),
        None,
        None,
        false,
        Some(&structure),
    );

    assert!(result.is_some(), "should return component prop completions");
    let items = result.unwrap().items;
    let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();

    // Positive: child's props should be offered as kebab-case
    assert!(
        labels.contains(&"foo"),
        "should contain prop 'foo', got: {:?}",
        labels
    );
    assert!(
        labels.contains(&"bar-baz"),
        "should contain prop 'bar-baz' (kebab-case), got: {:?}",
        labels
    );

    // Positive: child's emits should be offered with @ prefix
    assert!(
        labels.contains(&"@custom"),
        "should contain event '@custom', got: {:?}",
        labels
    );

    // Negative: parent's script bindings must NOT leak
    assert!(
        !labels.contains(&"count"),
        "parent binding 'count' must not appear in component prop completions"
    );

    // Negative: no internal symbols
    assert!(
        !labels
            .iter()
            .any(|l| l.contains("___VERTER___") || l.contains("$V_") || l.contains("__props")),
        "internal symbols must not leak: {:?}",
        labels
    );

    // Verify kind is PROPERTY for props
    let foo_item = items.iter().find(|i| i.label == "foo").unwrap();
    assert_eq!(foo_item.kind, Some(CompletionItemKind::PROPERTY));
}

/// An in-progress opening tag is a parser/context fact before it is a
/// committed semantic component usage.  The parent import plus the child's
/// already-committed analysis must still provide the prop surface without
/// synchronously loading the child.
#[test]
fn incomplete_component_opening_uses_import_and_committed_child_analysis() {
    for (source, uri, is_svelte, expected_label) in [
        (
            "<script setup lang=\"ts\">import IdeSurfaceChild from './IdeSurfaceChild.vue'</script><template><IdeSurfaceChild ",
            "file:///ws/Parent.vue",
            false,
            "carrier-unused-only",
        ),
        (
            "<script setup>import IdeSurfaceChild from './IdeSurfaceChild.vue'</script><template><IdeSurfaceChild ",
            "file:///ws/ParentJs.vue",
            false,
            "carrier-unused-only",
        ),
    ] {
        let structure = test_structure(source, is_svelte);
        let blocks = project_carrier_blocks(&structure);
        let line_index = LineIndex::new_utf16(source);
        let position = line_index
            .offset_to_position(source.len() as u32)
            .expect("EOF position");
        let parent = FileAnalysisSnapshot {
            // Deliberately absent: the in-progress opening has not reached the
            // semantic component inventory yet.
            template: None,
            imports: vec![AnalyzedImport {
                source: if is_svelte {
                    "./IdeSurfaceChild.svelte".to_string()
                } else {
                    "./IdeSurfaceChild.vue".to_string()
                },
                owner: verter_type_expr::TopLevelOwnerId::instance(0),
                is_type_only: false,
                bindings: vec![AnalyzedImportBinding {
                    name: "IdeSurfaceChild".to_string(),
                    kind: ImportBindingKind::Default,
                    imported_name: None,
                    is_type_only: false,
                    vue_api: None,
                    span: verter_span::Span::new(0, 0),
                }],
                span: verter_span::Span::new(0, 0),
                resolved_canonical_id: None,
            }],
            ..Default::default()
        };
        let child = FileAnalysisSnapshot {
            template: Some(
                TemplateAnalysisSnapshot {
                    prop_definitions: vec![AnalyzedPropDefinition {
                        name: "carrierUnusedOnly".to_string(),
                        callable_role: verter_type_expr::PropCallableRole::Other,
                        type_annotation: Some("string".to_string()),
                        has_default: false,
                        is_required: true,
                        is_boolean: false,
                        used_in_template: false,
                        used_in_script: false,
                        span: verter_span::Span::new(0, 0),
                    }],
                    ..Default::default()
                }
                .into(),
            ),
            ..Default::default()
        };
        let resolve = |_: &str, _: Option<&str>| Some(child.clone());

        let result = completions_at_position(
            &verter_session::framework::HostLanguageClassifier::default(),
            &position,
            source,
            &blocks,
            Some(&parent),
            &line_index,
            Some(&resolve),
            None,
            Some(uri),
            false,
            Some(&structure),
        );
        let labels: Vec<String> = result
            .unwrap_or_else(|| panic!("{uri}: incomplete opening must retain component props"))
            .items
            .into_iter()
            .map(|item| item.label)
            .collect();
        assert!(
            labels.iter().any(|label| label == expected_label),
            "{uri}: committed child prop missing from {labels:?}"
        );

        let cold = |_: &str, _: Option<&str>| None;
        let cold_labels: Vec<String> = completions_at_position(
            &verter_session::framework::HostLanguageClassifier::default(),
            &position,
            source,
            &blocks,
            Some(&parent),
            &line_index,
            Some(&cold),
            None,
            Some(uri),
            false,
            Some(&structure),
        )
        .map(|result| result.items.into_iter().map(|item| item.label).collect())
        .unwrap_or_default();
        assert!(
            !cold_labels.iter().any(|label| label == expected_label),
            "{uri}: a cold child must not fabricate {expected_label}: {cold_labels:?}"
        );
    }
}

#[test]
fn svelte_unclosed_text_does_not_fabricate_component_attribute_authority() {
    for (source, uri) in [
        (
            "<script lang=\"ts\">import IdeSurfaceChild from './IdeSurfaceChild.svelte'</script>\n<IdeSurfaceChild un",
            "file:///ws/Parent.svelte",
        ),
        (
            "<script>import IdeSurfaceChild from './IdeSurfaceChild.svelte'</script>\n<IdeSurfaceChild un",
            "file:///ws/ParentJs.svelte",
        ),
    ] {
        let structure = test_structure(source, true);
        assert_eq!(
            authored_component_attribute_name_context(&structure, source.len() as u32),
            None,
            "{uri}: parser text recovery must not mint a component attribute identity"
        );
        assert!(
            !structure.inventory().markup().nodes().iter().any(|node| {
                matches!(
                    node.kind(),
                    MarkupNodeKind::Element(element)
                        if element.kind == MarkupElementKind::Component
                )
            }),
            "{uri}: the parser did not retain a component element"
        );

        let line_index = LineIndex::new_utf16(source);
        let position = line_index
            .offset_to_position(source.len() as u32)
            .expect("EOF position");
        let resolver = |_: &str, _: Option<&str>| -> Option<FileAnalysisSnapshot> {
            panic!("{uri}: a parser-unproven opening must not query the child resolver")
        };
        assert!(
            completions_at_position(
                &verter_session::framework::HostLanguageClassifier::default(),
                &position,
                source,
                &project_carrier_blocks(&structure),
                Some(&FileAnalysisSnapshot::default()),
                &line_index,
                Some(&resolver),
                None,
                Some(uri),
                false,
                Some(&structure),
            )
            .is_none(),
            "{uri}: parser-unproven Svelte EOF syntax must fail closed"
        );
    }
}

#[test]
fn unclosed_post_attribute_gaps_do_not_capture_the_component_resolver() {
    for suffix in ["foo=", "foo= ", "foo "] {
        let source = format!(
            "<script setup lang=\"ts\">\nimport DirectComp from './DirectComp.vue'\n</script>\n<template>\n<DirectComp {suffix}"
        );
        let structure = test_structure(&source, false);
        assert_eq!(
            authored_component_attribute_name_context(&structure, source.len() as u32),
            None,
            "{suffix:?}: the parser cannot prove this post-attribute EOF is a name context"
        );
        let line_index = LineIndex::new_utf16(&source);
        let position = line_index
            .offset_to_position(source.len() as u32)
            .expect("EOF position");
        let resolver_calls = std::cell::Cell::new(0usize);
        let resolver = |_: &str, _: Option<&str>| -> Option<FileAnalysisSnapshot> {
            resolver_calls.set(resolver_calls.get() + 1);
            Some(FileAnalysisSnapshot::default())
        };
        let parent = FileAnalysisSnapshot {
            imports: vec![AnalyzedImport {
                source: "./DirectComp.vue".to_string(),
                owner: verter_type_expr::TopLevelOwnerId::instance(0),
                is_type_only: false,
                bindings: vec![AnalyzedImportBinding {
                    name: "DirectComp".to_string(),
                    kind: ImportBindingKind::Default,
                    imported_name: None,
                    is_type_only: false,
                    vue_api: None,
                    span: verter_span::Span::new(0, 0),
                }],
                span: verter_span::Span::new(0, 0),
                resolved_canonical_id: None,
            }],
            ..Default::default()
        };

        let _ = completions_at_position(
            &verter_session::framework::HostLanguageClassifier::default(),
            &position,
            &source,
            &project_carrier_blocks(&structure),
            Some(&parent),
            &line_index,
            Some(&resolver),
            None,
            Some("file:///ws/Parent.vue"),
            false,
            Some(&structure),
        );
        assert_eq!(
            resolver_calls.get(),
            0,
            "{suffix:?}: fail-closed geometry must leave resolution/provider ownership untouched"
        );
    }
}

fn assert_svelte_parent_prop_syntax_for_resolved_import(import_source: &str) {
    let source = "<Child ></Child>";
    let blocks = test_carrier_blocks(source);
    let structure = test_structure(source, true);
    let line_index = LineIndex::new_utf16(source);
    let parent_analysis = FileAnalysisSnapshot {
        template: Some(
            (verter_session_query::analysis::template::TemplateAnalysisSnapshot {
                components: vec![
                    verter_session_query::analysis::template::TemplateComponentUsage {
                        name: "Child".to_string(),
                        import_source: Some(import_source.to_string()),
                        is_dynamic: false,
                        props: vec![],
                        has_spread: false,
                        slots_used: vec![],
                        static_classes: vec![],
                        has_dynamic_class: false,
                        dynamic_classes: vec![],
                        v_models: vec![],
                        bindings: vec![],
                        events: vec![],
                        span: verter_span::Span::new(0, source.len() as u32),
                    },
                ],
                ..Default::default()
            })
            .into(),
        ),
        ..Default::default()
    };
    let child_analysis = FileAnalysisSnapshot {
        template: Some(
            (verter_session_query::analysis::template::TemplateAnalysisSnapshot {
                prop_definitions: vec![
                    verter_session_query::analysis::template::AnalyzedPropDefinition {
                        name: "camelCaseProp".to_string(),
                        callable_role: verter_type_expr::PropCallableRole::Other,
                        type_annotation: Some("string".to_string()),
                        has_default: false,
                        is_required: true,
                        is_boolean: false,
                        used_in_template: false,
                        used_in_script: false,
                        span: verter_span::Span::new(0, 0),
                    },
                ],
                ..Default::default()
            })
            .into(),
        ),
        ..Default::default()
    };
    let cursor = source.find("<Child ").unwrap() + "<Child ".len();
    let position = line_index.offset_to_position(cursor as u32).unwrap();
    let expected_import = import_source.to_string();
    let resolve = move |candidate: &str, _component_name: Option<&str>| {
        (candidate == expected_import).then(|| child_analysis.clone())
    };

    let items = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &position,
        source,
        &blocks,
        Some(&parent_analysis),
        &line_index,
        Some(&resolve),
        None,
        Some("file:///workspace/App.svelte"),
        false,
        Some(&structure),
    )
    .expect("resolved child props")
    .items;
    let item = items
        .iter()
        .find(|item| item.label == "camelCaseProp")
        .unwrap_or_else(|| panic!("Svelte parent must preserve the authored prop key: {items:?}"));
    assert_eq!(
        item.insert_text.as_deref(),
        Some("camelCaseProp={$1}"),
        "Svelte parent owns prop insertion syntax regardless of import spelling"
    );
    assert!(
        !items.iter().any(|item| {
            item.label == "camel-case-prop"
                || item
                    .insert_text
                    .as_deref()
                    .is_some_and(|text| text.starts_with(":camel-case-prop="))
        }),
        "resolved Svelte children must never inherit Vue prop syntax: {items:?}"
    );
}

#[test]
fn svelte_extensionless_component_import_uses_parent_prop_syntax() {
    assert_svelte_parent_prop_syntax_for_resolved_import("./Child");
}

#[test]
fn svelte_barrel_component_import_uses_parent_prop_syntax() {
    assert_svelte_parent_prop_syntax_for_resolved_import("./components");
}

// ── binding_completion_kind unit tests ──────────────────────────────

#[test]
fn test_binding_completion_kind_const_is_variable() {
    // JS `const` declarations should map to Variable, not Constant.
    // Constant is for enum members and compile-time constants.
    assert_eq!(
        binding_completion_kind(&AnalyzedBindingKind::Const),
        CompletionItemKind::VARIABLE,
        "const bindings should be VARIABLE (6), not CONSTANT (21)"
    );
}

#[test]
fn test_binding_completion_kind_all_variants() {
    assert_eq!(
        binding_completion_kind(&AnalyzedBindingKind::Const),
        CompletionItemKind::VARIABLE
    );
    assert_eq!(
        binding_completion_kind(&AnalyzedBindingKind::Let),
        CompletionItemKind::VARIABLE
    );
    assert_eq!(
        binding_completion_kind(&AnalyzedBindingKind::Var),
        CompletionItemKind::VARIABLE
    );
    assert_eq!(
        binding_completion_kind(&AnalyzedBindingKind::Function),
        CompletionItemKind::FUNCTION
    );
    assert_eq!(
        binding_completion_kind(&AnalyzedBindingKind::AsyncFunction),
        CompletionItemKind::FUNCTION
    );
    assert_eq!(
        binding_completion_kind(&AnalyzedBindingKind::Class),
        CompletionItemKind::CLASS
    );
}

// =============================================================================
// D5 — slot-name completion (Vue v-slot/#, Svelte {#snippet}/{@render})
// =============================================================================

fn d5_element(tag: &str, span: (u32, u32), tag_span_end: u32) -> TemplateElement {
    TemplateElement {
        tag: tag.to_string(),
        span: verter_span::Span::new(span.0, span.1),
        tag_span_end,
        is_component: tag.starts_with(|c: char| c.is_ascii_uppercase()),
        ..Default::default()
    }
}

fn d5_component(
    name: &str,
    import_source: &str,
    slots_used: Vec<String>,
) -> TemplateComponentUsage {
    TemplateComponentUsage {
        name: name.to_string(),
        import_source: Some(import_source.to_string()),
        is_dynamic: false,
        props: vec![],
        has_spread: false,
        slots_used,
        static_classes: vec![],
        has_dynamic_class: false,
        dynamic_classes: vec![],
        v_models: vec![],
        bindings: vec![],
        events: vec![],
        span: verter_span::Span::new(0, 0),
    }
}

fn d5_slot_field(
    name: &str,
    bindings: Vec<(&str, &str)>,
) -> verter_session_query::analysis::types::AnalyzedSlotField {
    verter_session_query::analysis::types::AnalyzedSlotField {
        props_anchor: Default::default(),
        name: name.to_string(),
        is_required: false,
        span: verter_span::Span::new(0, 0),
        bindings: bindings
            .into_iter()
            .map(
                |(name, ty)| verter_session_query::analysis::types::AnalyzedSlotFieldBinding {
                    name: name.to_string(),
                    type_annotation: Some(ty.to_string()),
                    payload: None,
                    binding_expr_scope: None,
                    span: verter_span::Span::new(0, 0),
                },
            )
            .collect(),
        return_type: Some("any".to_string()),
        payload: None,
        return_expr_scope: None,
        description: None,
        tags: vec![],
    }
}

fn d5_child_with_slots(
    fields: Vec<verter_session_query::analysis::types::AnalyzedSlotField>,
) -> FileAnalysisSnapshot {
    let mac = AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineSlots,
        owner: verter_type_expr::TopLevelOwnerId::instance(0),
        is_type_based: true,
        type_references: vec![],
        binding_name: None,
        model_name: None,
        has_inherit_attrs_false: false,
        component_name: None,
        prop_fields: vec![],
        emit_fields: vec![],
        slot_fields: fields,
        default_keys: vec![],
        runtime_members_fully_enumerated: false,
        expose_fields: vec![],
        default_values: vec![],
        resolved_local_types: vec![],
        parsed_type_argument: None,
        parsed_type_argument_scope: None,
        span: verter_span::Span::new(0, 0),
    };
    make_analysis(vec![], vec![], vec![mac])
}

fn d5_slot_completions(
    source: &str,
    cursor_offset: usize,
    parent_analysis: &FileAnalysisSnapshot,
    child: Option<&FileAnalysisSnapshot>,
) -> Option<Vec<CompletionItem>> {
    let structure = test_structure(source, false);
    let blocks = project_carrier_blocks(&structure);
    let line_index = LineIndex::new_utf16(source);
    let pos = line_index.offset_to_position(cursor_offset as u32).unwrap();
    let child = child.cloned();
    let resolve: Box<dyn Fn(&str, Option<&str>) -> Option<FileAnalysisSnapshot>> =
        Box::new(move |_, _| child.clone());
    completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(parent_analysis),
        &line_index,
        Some(&*resolve),
        None,
        None,
        false,
        Some(&structure),
    )
    .map(|result| result.items)
}

fn d5_vue_parent(source_has_used_header: bool) -> (FileAnalysisSnapshot, String) {
    let source: String = if source_has_used_header {
        // The used slot sits on the COMPONENT element (`<MyChild #header>`) —
        // recorded in the usage's `slots_used`.
        "<template>\n  <MyChild #header=\"{}\">\n    <template #\n  </MyChild>\n</template>\n<script setup>\nimport MyChild from './MyChild.vue'\n</script>".to_string()
    } else {
        "<template>\n  <MyChild>\n    <template #\n  </MyChild>\n</template>\n<script setup>\nimport MyChild from './MyChild.vue'\n</script>".to_string()
    };
    let mut parent = FileAnalysisSnapshot::default();
    let mut template = TemplateAnalysisSnapshot::default();
    template.components.push(d5_component(
        "MyChild",
        "./MyChild.vue",
        if source_has_used_header {
            vec!["header".to_string()]
        } else {
            vec![]
        },
    ));
    let mut child_el = d5_element("MyChild", (12, source.len() as u32), 33);
    child_el.is_component = true;
    template.elements.push(child_el);
    let tpl_open = source.rfind("<template #").unwrap() as u32;
    let mut tpl_el = d5_element("template", (tpl_open, tpl_open + 14), tpl_open + 14);
    tpl_el.parent_index = Some(0);
    template.elements.push(tpl_el);
    parent.template = Some(template.into());
    (parent, source)
}

#[test]
fn test_slot_name_completions_from_child_define_slots() {
    let (parent, source) = d5_vue_parent(false);
    let source = source.as_str();
    let cursor = source.find("<template #").unwrap() + "<template #".len();
    let child = d5_child_with_slots(vec![
        d5_slot_field("header", vec![("title", "string"), ("count", "number")]),
        d5_slot_field("default", vec![("body", "string")]),
        d5_slot_field("mySlot", vec![("note", "string")]),
    ]);

    let items = d5_slot_completions(source, cursor, &parent, Some(&child))
        .expect("slot-name completion must produce items");
    let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
    for expected in ["header", "default", "mySlot"] {
        assert!(
            labels.contains(&expected),
            "must offer declared slot {expected}, got: {labels:?}"
        );
    }
    let header = items.iter().find(|i| i.label == "header").unwrap();
    let detail = header.detail.as_deref().unwrap_or("");
    assert!(
        detail.contains("title: string") && detail.contains("count: number"),
        "header detail must carry the slot-props signature, got: {detail}"
    );
    assert_eq!(header.kind, Some(CompletionItemKind::FIELD));
}

#[test]
fn test_slot_name_completions_filter_already_used_slots() {
    let (parent, source) = d5_vue_parent(true);
    let source = source.as_str();
    let cursor = source.rfind("<template #").unwrap() + "<template #".len();
    let child = d5_child_with_slots(vec![
        d5_slot_field("header", vec![("title", "string")]),
        d5_slot_field("default", vec![("body", "string")]),
    ]);

    let items = d5_slot_completions(source, cursor, &parent, Some(&child))
        .expect("slot-name completion must produce items");
    let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
    assert!(
        !labels.contains(&"header"),
        "already-used slot must be filtered, got: {labels:?}"
    );
    assert!(
        labels.contains(&"default"),
        "unused default must remain, got: {labels:?}"
    );
}

#[test]
fn test_slot_name_completions_offers_default_without_declaration() {
    let (parent, source) = d5_vue_parent(false);
    let source = source.as_str();
    let cursor = source.find("<template #").unwrap() + "<template #".len();
    let child = d5_child_with_slots(vec![d5_slot_field("header", vec![])]);

    let items = d5_slot_completions(source, cursor, &parent, Some(&child))
        .expect("slot-name completion must produce items");
    let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
    assert!(
        labels.contains(&"default"),
        "the implicit default slot must be offered, got: {labels:?}"
    );
}

#[test]
fn test_slot_name_completions_fail_closed_unresolved_child() {
    let (parent, source) = d5_vue_parent(false);
    let source = source.as_str();
    let cursor = source.find("<template #").unwrap() + "<template #".len();

    let result = d5_slot_completions(source, cursor, &parent, None);
    assert!(
        result.is_none(),
        "an unresolved child must fail closed (no word fallback), got: {:?}",
        result.map(|items| items.iter().map(|i| i.label.clone()).collect::<Vec<_>>())
    );
}

#[test]
fn test_svelte_snippet_slot_name_completions_from_child_snippet_props() {
    let source = "<script>\n  import IdeSurfaceChild from './IdeSurfaceChild.svelte';\n</script>\n<IdeSurfaceChild>\n  {#snippet \n</IdeSurfaceChild>";
    let cursor = source.find("{#snippet ").unwrap() + "{#snippet ".len();

    let mut parent = FileAnalysisSnapshot::default();
    let mut template = TemplateAnalysisSnapshot::default();
    template.components.push(d5_component(
        "IdeSurfaceChild",
        "./IdeSurfaceChild.svelte",
        vec![],
    ));
    parent.template = Some(template.into());

    let mut child_template = TemplateAnalysisSnapshot::default();
    let d5_prop = |name: &str, ty: &str, callable_role| AnalyzedPropDefinition {
        name: name.to_string(),
        callable_role,
        type_annotation: Some(ty.to_string()),
        has_default: false,
        is_required: false,
        is_boolean: false,
        used_in_template: false,
        used_in_script: false,
        span: verter_span::Span::new(0, 0),
    };
    child_template.prop_definitions = vec![
        d5_prop(
            "header",
            "import(\"svelte\").Snippet<[{ title: string }]>",
            svelte_snippet_role(),
        ),
        d5_prop(
            "children",
            "import(\"svelte\").Snippet<[{ body: string }]>",
            svelte_snippet_role(),
        ),
        d5_prop("label", "string", verter_type_expr::PropCallableRole::Other),
    ];
    let child = FileAnalysisSnapshot {
        template: Some(child_template.into()),
        ..Default::default()
    };

    let structure = crate::documents::carrier_structure::test_structure(source, true);
    let blocks = project_carrier_blocks(&structure);
    let line_index = LineIndex::new_utf16(source);
    let pos = line_index.offset_to_position(cursor as u32).unwrap();
    let resolve: Box<dyn Fn(&str, Option<&str>) -> Option<FileAnalysisSnapshot>> =
        Box::new(move |_, _| Some(child.clone()));
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&parent),
        &line_index,
        Some(&*resolve),
        None,
        Some("file:///ws/src/Parent.svelte"),
        false,
        Some(&structure),
    );
    let items = result
        .expect("snippet-slot completion must produce items")
        .items;
    let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
    assert!(
        labels.contains(&"header"),
        "must offer header, got: {labels:?}"
    );
    assert!(
        labels.contains(&"children"),
        "must offer children, got: {labels:?}"
    );
    assert!(
        !labels.contains(&"label"),
        "non-snippet props must not be offered, got: {labels:?}"
    );
}

#[test]
fn test_svelte_render_callee_completions_in_scope_snippets() {
    let source = "<ul>\n  {@render \n</ul>";

    let parent = FileAnalysisSnapshot {
        template: Some(
            TemplateAnalysisSnapshot {
                snippet_definitions: vec![
                    SnippetDefinition {
                        name: "row".to_string(),
                        span: verter_span::Span::new(0, 3),
                        params_text: Some("item: number".to_string()),
                    },
                    SnippetDefinition {
                        name: "cell".to_string(),
                        span: verter_span::Span::new(10, 14),
                        params_text: None,
                    },
                ],
                prop_definitions: vec![
                    AnalyzedPropDefinition {
                        name: "actions".to_string(),
                        callable_role: svelte_snippet_role(),
                        type_annotation: Some("DisplayWasPerturbed".to_string()),
                        has_default: false,
                        is_required: false,
                        is_boolean: false,
                        used_in_template: false,
                        used_in_script: false,
                        span: verter_span::Span::new(0, 0),
                    },
                    AnalyzedPropDefinition {
                        name: "impostor".to_string(),
                        callable_role: verter_type_expr::PropCallableRole::Other,
                        type_annotation: Some("import(\"svelte\").Snippet".to_string()),
                        has_default: false,
                        is_required: false,
                        is_boolean: false,
                        used_in_template: false,
                        used_in_script: false,
                        span: verter_span::Span::new(0, 0),
                    },
                    AnalyzedPropDefinition {
                        name: "pending".to_string(),
                        callable_role: verter_type_expr::PropCallableRole::Unresolved {
                            reason: verter_type_expr::PropCallableRoleUnresolvedReason::MissingDependency,
                        },
                        type_annotation: Some("Snippet".to_string()),
                        has_default: false,
                        is_required: false,
                        is_boolean: false,
                        used_in_template: false,
                        used_in_script: false,
                        span: verter_span::Span::new(0, 0),
                    },
                ],
                ..Default::default()
            }
            .into(),
        ),
        ..Default::default()
    };

    let structure = crate::documents::carrier_structure::test_structure(source, true);
    let blocks = project_carrier_blocks(&structure);
    let line_index = LineIndex::new_utf16(source);
    let cursor = source.find("{@render ").unwrap() + "{@render ".len();
    let pos = line_index.offset_to_position(cursor as u32).unwrap();
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&parent),
        &line_index,
        None,
        None,
        Some("file:///ws/src/List.svelte"),
        false,
        Some(&structure),
    );
    let items = result
        .expect("render-callee completion must produce items")
        .items;
    let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
    for expected in ["row", "cell", "actions"] {
        assert!(
            labels.contains(&expected),
            "must offer in-scope snippet {expected}, got: {labels:?}"
        );
    }
    for rejected in ["impostor", "pending"] {
        assert!(
            !labels.contains(&rejected),
            "display text or partial role must not enable {rejected}, got: {labels:?}"
        );
    }
    let row = items.iter().find(|i| i.label == "row").unwrap();
    assert!(
        row.detail.as_deref().unwrap_or("").contains("item: number"),
        "local snippet detail must carry its params, got: {:?}",
        row.detail
    );
}

#[test]
fn test_svelte_snippet_slot_completions_ignore_display_text_for_eligibility() {
    let source = "<script>\n  import IdeSurfaceChild from './IdeSurfaceChild.svelte';\n</script>\n<IdeSurfaceChild>\n  {#snippet \n</IdeSurfaceChild>";
    let cursor = source.find("{#snippet ").unwrap() + "{#snippet ".len();

    let mut parent = FileAnalysisSnapshot::default();
    let mut template = TemplateAnalysisSnapshot::default();
    template.components.push(d5_component(
        "IdeSurfaceChild",
        "./IdeSurfaceChild.svelte",
        vec!["usedPublic".to_string()],
    ));
    parent.template = Some(template.into());

    let d5_prop = |name: &str, ty: &str, callable_role| AnalyzedPropDefinition {
        name: name.to_string(),
        callable_role,
        type_annotation: Some(ty.to_string()),
        has_default: false,
        is_required: false,
        is_boolean: false,
        used_in_template: false,
        used_in_script: false,
        span: verter_span::Span::new(0, 0),
    };
    let child_template = TemplateAnalysisSnapshot {
        prop_definitions: vec![
            d5_prop("header", "DisplayWasPerturbed", svelte_snippet_role()),
            d5_prop(
                "notHeader",
                "import(\"svelte\").Snippet",
                verter_type_expr::PropCallableRole::Other,
            ),
            d5_prop(
                "extras",
                "SnippetExtra",
                verter_type_expr::PropCallableRole::Other,
            ),
            d5_prop(
                "pending",
                "import(\"svelte\").Snippet",
                verter_type_expr::PropCallableRole::Unresolved {
                    reason: verter_type_expr::PropCallableRoleUnresolvedReason::MissingDependency,
                },
            ),
        ],
        defined_slots: vec![
            verter_session_query::analysis::template::DefinedSlot {
                name: "header".to_string(),
                has_bindings: false,
                binding_names: Vec::new(),
                binding_expressions: Vec::new(),
                binding_value_spans: Vec::new(),
                has_fallback_content: false,
                span: verter_span::Span::new(0, 0),
            },
            verter_session_query::analysis::template::DefinedSlot {
                name: "footer".to_string(),
                has_bindings: false,
                binding_names: Vec::new(),
                binding_expressions: Vec::new(),
                binding_value_spans: Vec::new(),
                has_fallback_content: false,
                span: verter_span::Span::new(0, 0),
            },
            verter_session_query::analysis::template::DefinedSlot {
                name: "usedPublic".to_string(),
                has_bindings: false,
                binding_names: Vec::new(),
                binding_expressions: Vec::new(),
                binding_value_spans: Vec::new(),
                has_fallback_content: false,
                span: verter_span::Span::new(0, 0),
            },
        ],
        ..Default::default()
    };
    let child = FileAnalysisSnapshot {
        template: Some(child_template.into()),
        ..Default::default()
    };

    let structure = crate::documents::carrier_structure::test_structure(source, true);
    let blocks = project_carrier_blocks(&structure);
    let line_index = LineIndex::new_utf16(source);
    let pos = line_index.offset_to_position(cursor as u32).unwrap();
    let resolve: Box<dyn Fn(&str, Option<&str>) -> Option<FileAnalysisSnapshot>> =
        Box::new(move |_, _| Some(child.clone()));
    let result = completions_at_position(
        &verter_session::framework::HostLanguageClassifier::default(),
        &pos,
        source,
        &blocks,
        Some(&parent),
        &line_index,
        Some(&*resolve),
        None,
        Some("file:///ws/src/Parent.svelte"),
        false,
        Some(&structure),
    );
    let items = result
        .expect("snippet-slot completion must produce items")
        .items;
    let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
    assert!(
        labels.contains(&"header"),
        "typed-role snippet prop must be offered despite perturbed display, got: {labels:?}"
    );
    assert!(
        labels.contains(&"footer"),
        "the committed public slot surface must supplement callable-role props: {labels:?}"
    );
    let header = items.iter().find(|item| item.label == "header").unwrap();
    assert_eq!(header.detail.as_deref(), Some("DisplayWasPerturbed"));
    let footer = items.iter().find(|item| item.label == "footer").unwrap();
    assert_eq!(footer.kind, Some(CompletionItemKind::FIELD));
    assert_eq!(footer.detail.as_deref(), Some("slot"));
    assert!(
        !labels.contains(&"usedPublic"),
        "used public slots must stay filtered: {labels:?}"
    );
    for rejected in ["notHeader", "extras", "pending"] {
        assert!(
            !labels.contains(&rejected),
            "display text must not mint a snippet role, got: {labels:?}"
        );
    }
}

// =============================================================================
// D5 slot-owner geometry (scanner replacement) — discriminating fixtures where
// a raw backward tag scan and registered-inventory facts diverge.
// =============================================================================

#[test]
fn slot_owner_resolves_through_non_component_ancestors_from_markup_facts() {
    // `<MyComp><div><template #|` — the owner walk must step over the
    // non-component `<div>` ancestor via the markup arena parent chain. A raw
    // backward scan stops at `<div` and loses the owner.
    let source = "<template>\n  <MyComp>\n    <div>\n      <template #\n    </div>\n  </MyComp>\n</template>\n<script setup>\nimport MyComp from './MyComp.vue'\n</script>";
    let cursor = source.find("<template #").unwrap() + "<template #".len();
    let mut parent = FileAnalysisSnapshot::default();
    let mut template = TemplateAnalysisSnapshot::default();
    template
        .components
        .push(d5_component("MyComp", "./MyComp.vue", vec![]));
    parent.template = Some(template.into());
    let child = d5_child_with_slots(vec![d5_slot_field("header", vec![("title", "string")])]);
    let items = d5_slot_completions(source, cursor, &parent, Some(&child));
    let labels: Vec<String> = items
        .iter()
        .flatten()
        .map(|item| item.label.clone())
        .collect();
    assert!(
        labels.iter().any(|label| label == "header"),
        "owner must resolve through the arena parent chain, got: {labels:?}"
    );
}

#[test]
fn slot_owner_ignores_decoy_component_tag_inside_attribute_value() {
    // `<div title="<FakeComp>">` — the decoy `<FakeComp` inside a STRING
    // attribute value is not markup. A raw backward byte scan finds it and
    // fabricates an owner; inventory facts know the enclosing chain has no
    // component, so the completion must return no slot items.
    let source = "<template>\n  <div title=\"<FakeComp>\">\n    <template #\n  </div>\n</template>\n<script setup>\nimport FakeComp from './FakeComp.vue'\n</script>";
    let cursor = source.find("<template #").unwrap() + "<template #".len();
    let mut parent = FileAnalysisSnapshot::default();
    let mut template = TemplateAnalysisSnapshot::default();
    template
        .components
        .push(d5_component("FakeComp", "./FakeComp.vue", vec![]));
    parent.template = Some(template.into());
    let child = d5_child_with_slots(vec![d5_slot_field("header", vec![("title", "string")])]);
    let items = d5_slot_completions(source, cursor, &parent, Some(&child));
    let labels: Vec<String> = items
        .iter()
        .flatten()
        .map(|item| item.label.clone())
        .collect();
    assert!(
        !labels.iter().any(|label| label == "header"),
        "a decoy tag inside an attribute string must not fabricate a slot owner, got: {labels:?}"
    );
}

#[test]
fn component_at_cursor_ignores_decoy_tag_inside_attribute_string() {
    // `title="<Fake"` contains a decoy component tag inside a STRING attribute
    // value. A raw backward `<` scan anchors on the decoy and fabricates the
    // `Fake` component; the registered opening span owns the cursor and yields
    // the real `Widget` tag.
    let source = "<template><Widget title=\"<Fake\" ></Widget></template>";
    let cursor = source.find("\" >").unwrap() + 2;
    let mut template = TemplateAnalysisSnapshot::default();
    template
        .components
        .push(d5_component("Fake", "./Fake.vue", vec![]));
    let structure = test_structure(source, false);
    let facts = crate::documents::carrier_structure::project_markup_open_tags(&structure);
    let analysis = FileAnalysisSnapshot {
        template: Some(template.into()),
        ..Default::default()
    };
    let result = find_component_at_cursor(cursor, Some(&facts), "Widget", &analysis);
    assert_ne!(
        result,
        Some("Fake".to_string()),
        "a decoy tag inside an attribute string must not fabricate a component"
    );
}
