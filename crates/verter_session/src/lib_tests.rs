use std::collections::BTreeSet;
use std::sync::Arc;
use verter_session_query::analysis::types::Hash16;

use rustc_hash::FxHashMap;

use super::cache;
use super::id::canonicalize_id;
use super::shared::{read_lock, write_lock};

// Test-local wrapper fixing the worker fn's provenance param (the
// worker counts SFC parses on the host's provenance rail; these tests
// exercise parsing only, so a scratch counter suffices).
fn parse_vue_snapshot(
    canonical_id: &str,
    source: &str,
    analysis_scope: verter_semantic::analysis::AnalysisScope,
) -> (
    crate::types::ParseSnapshot,
    verter_compiler::parser::types::ParsedSfc,
) {
    let (snapshot, artifact) = super::parse::parse_vue_snapshot(
        canonical_id,
        source,
        analysis_scope,
        &crate::meta_provenance::MetaProvenance::default(),
    );
    let parsed = crate::typeinfo::adapters::vue::vue_parse(&artifact)
        .expect("a Vue carrier artifact carries a ParsedSfc")
        .as_ref()
        .clone();
    (snapshot, parsed)
}
use super::upsert::{
    build_upsert_result, compute_upsert_changes_from_parse, UpsertChangeResult, UpsertResultData,
};
use super::*;
use verter_semantic::analysis::AnalysisScope;
use verter_workspace::WorkspaceRead;

/// Strip a configured extension from a path, returning the stem.
/// Used by the import-resolution coverage tests below to match
/// extensionless import specifiers (e.g. `./types` → `/src/types`)
/// against canonical IDs that include extensions (e.g. `/src/types.ts`).
///
/// Extensions are tried in the given order. When `script_lang` is set
/// (from the SFC's `<script lang="...">` attribute), matching
/// extensions are tried first. For example, `script_lang = "ts"`
/// prioritises `.ts`/`.tsx` over `.js`/`.jsx`.
fn strip_configured_extension<'a>(
    path: &'a str,
    resolve_extensions: &[String],
    script_lang: Option<&str>,
) -> Option<&'a str> {
    if let Some(lang) = script_lang {
        let prefix = format!(".{}", lang);
        for ext in resolve_extensions {
            if ext.starts_with(&prefix) {
                if let Some(stem) = path.strip_suffix(ext.as_str()) {
                    return Some(stem);
                }
            }
        }
    }
    for ext in resolve_extensions {
        if let Some(stem) = path.strip_suffix(ext.as_str()) {
            return Some(stem);
        }
    }
    None
}

/// Lightweight view of a dependent file's data used by the
/// import-resolution coverage tests below. Some fields mirror the
/// LSP-side `DependentView` shape so the fixtures stay structurally
/// representative even though the import-resolution helper only
/// consumes a subset.
#[allow(dead_code)]
struct DependentView {
    canonical_id: String,
    import_routes: rustc_hash::FxHashMap<String, DependencyResolution>,
    dependencies: BTreeSet<String>,
    script_lang: Option<String>,
    macro_type_deps: Vec<verter_session_query::analysis::types::MacroTypeDep>,
    imports: Vec<verter_session_query::analysis::types::AnalyzedImport>,
    resolved_type_hashes: rustc_hash::FxHashMap<(String, String), Hash16>,
}

/// Check if an import source from `view` resolves to `dependency_id`.
/// Mirrors the LSP-side affected-files heuristic (`import_routes`
/// fast path → relative-path resolution → bare-specifier dependency
/// set) so the coverage tests below pin the heuristic shape.
fn import_resolves_to_dep(
    view: &DependentView,
    import_source: &str,
    dependency_id: &str,
    resolve_extensions: &[String],
) -> bool {
    if let Some(resolution) = view.import_routes.get(import_source) {
        if let Some(target) = resolution.effective_target() {
            return target == dependency_id;
        }
    }

    if import_source.starts_with('.') {
        let resolved = id::resolve_external(&view.canonical_id, import_source);
        if resolved == dependency_id {
            return true;
        }
        if let Some(stem) = strip_configured_extension(
            dependency_id,
            resolve_extensions,
            view.script_lang.as_deref(),
        ) {
            return resolved == stem;
        }
        false
    } else {
        view.dependencies.contains(dependency_id)
    }
}

fn profile_dev() -> CompileProfile {
    CompileProfile {
        is_production: false,
        hmr_strategy: HmrStrategy::Vite,
        ..CompileProfile::default()
    }
}

fn upsert_vue(host: &VerterHost, id: &str, src: &str) -> HostUpdateResult {
    host.upsert(UpsertRequest {
        canonical_id: None,
        input_id: id.to_string(),
        source: Arc::from(src),
        file_language: FileLanguage::vue(),
        aliases: Vec::new(),
    })
    .unwrap()
}

#[test]
fn get_source_returns_source_for_canonical_and_alias() {
    let host = VerterHost::new_standalone(HostConfig::default());
    let source = "<template><div>hello</div></template>";

    let _ = host
        .upsert(UpsertRequest {
            canonical_id: None,
            input_id: "Comp.vue".to_string(),
            source: Arc::from(source),
            file_language: FileLanguage::vue(),
            aliases: vec!["AliasComp.vue".to_string()],
        })
        .unwrap();

    assert_eq!(host.get_source("Comp.vue").as_deref(), Some(source));
    assert_eq!(host.get_source("AliasComp.vue").as_deref(), Some(source));
    assert_eq!(host.get_source("Missing.vue"), None);
}

#[test]
fn host_internal_diagnostic_spans_remain_byte_offsets() {
    let host = VerterHost::new_standalone(HostConfig::default());
    let source = "<template>\n  😀<div>\n</template>\n";

    let result = upsert_vue(&host, "Comp.vue", source);
    let expected_div_start = source.find("<div>").unwrap() as u32;

    let matches_byte_span = result
        .diagnostics
        .diagnostics
        .iter()
        .any(|d| d.code.contains("XMissingEndTag") && d.span.start == expected_div_start);

    assert!(
        matches_byte_span,
        "expected byte span {} in XMissingEndTag diagnostics, got: {:?}",
        expected_div_start,
        result
            .diagnostics
            .diagnostics
            .iter()
            .map(|d| (d.code.clone(), d.span.start, d.span.end))
            .collect::<Vec<_>>()
    );
}

/// @ai-generated - AnalysisLevel::Essential runs script analysis but not style
#[test]
fn analysis_level_essential_runs_script_not_style() {
    let host = VerterHost::new_standalone(HostConfig {
        analysis_level: AnalysisLevel::Essential,
        ..HostConfig::default()
    });
    let src = "<script setup>\nimport { ref } from 'vue'\nconst n = ref(1)\n</script>\n<template><div>{{n}}</div></template>\n<style scoped>.a { color: red }</style>";
    let _ = upsert_vue(&host, "Comp.vue", src);

    #[cfg(not(target_arch = "wasm32"))]
    {
        use crate::host_executor::{HostAnalysisData, HostSourceData};
        let source_snap = host
            .scheduler
            .try_get_source("Comp.vue")
            .expect("scheduler should have Comp.vue");
        let hd = source_snap
            .downcast_data::<HostSourceData>()
            .expect("source data should be HostSourceData");
        assert!(
            !hd.parse.script_analysis.imports.is_empty(),
            "script analysis should be populated at AnalysisLevel::Essential"
        );
        let empty_styles: Vec<verter_session_query::analysis::style::StyleBlockAnalysis> =
            Vec::new();
        let analysis_snap = host.scheduler.try_get_analysis("Comp.vue");
        let style_analyses = analysis_snap
            .as_ref()
            .and_then(|a| a.downcast_data::<HostAnalysisData>())
            .map(|ad| ad.style_analyses.as_ref())
            .unwrap_or(&empty_styles);
        assert!(
            style_analyses.is_empty(),
            "style analyses should not be populated at AnalysisLevel::Essential"
        );
    }
    #[cfg(target_arch = "wasm32")]
    {
        let files = read_lock(&host.files);
        let entry = files.get("Comp.vue").unwrap();
        assert!(
            !entry.script_analysis.imports.is_empty(),
            "script analysis should be populated at AnalysisLevel::Essential"
        );
        assert!(
            entry.style_analyses.is_empty(),
            "style analyses should not be populated at AnalysisLevel::Essential"
        );
    }
}

/// @ai-generated - AnalysisLevel::None skips all analysis during upsert
#[test]
fn analysis_level_none_skips_all_analysis_in_upsert() {
    let host = VerterHost::new_standalone(HostConfig {
        analysis_level: AnalysisLevel::None,
        ..HostConfig::default()
    });
    let src = "<script setup>\nimport { ref } from 'vue'\nconst n = ref(1)\n</script>\n<template><div>{{n}}</div></template>\n<style scoped>.a { color: red }</style>";
    let _ = upsert_vue(&host, "Comp.vue", src);

    #[cfg(not(target_arch = "wasm32"))]
    {
        use crate::host_executor::{HostAnalysisData, HostSourceData};
        let source_snap = host
            .scheduler
            .try_get_source("Comp.vue")
            .expect("scheduler should have Comp.vue");
        let hd = source_snap
            .downcast_data::<HostSourceData>()
            .expect("source data should be HostSourceData");
        assert!(
            hd.parse.script_analysis.imports.is_empty(),
            "script analysis should not be populated at AnalysisLevel::None"
        );
        let empty_styles: Vec<verter_session_query::analysis::style::StyleBlockAnalysis> =
            Vec::new();
        let analysis_snap = host.scheduler.try_get_analysis("Comp.vue");
        assert!(
            analysis_snap.is_none(),
            "AnalysisLevel::None upsert must stop at the committed Source stage"
        );
        let style_analyses = analysis_snap
            .as_ref()
            .and_then(|a| a.downcast_data::<HostAnalysisData>())
            .map(|ad| ad.style_analyses.as_ref())
            .unwrap_or(&empty_styles);
        assert!(
            style_analyses.is_empty(),
            "style analyses should not be populated at AnalysisLevel::None"
        );
    }
    #[cfg(target_arch = "wasm32")]
    {
        let files = read_lock(&host.files);
        let entry = files.get("Comp.vue").unwrap();
        assert!(
            entry.script_analysis.imports.is_empty(),
            "script analysis should not be populated at AnalysisLevel::None"
        );
        assert!(
            entry.style_analyses.is_empty(),
            "style analyses should not be populated at AnalysisLevel::None"
        );
    }
}

/// @ai-generated - Semantic DB queries should read the current stored script and template analysis.
#[test]
fn semantic_queries_use_current_analysis_snapshots() {
    let host = VerterHost::new_standalone(HostConfig::default());
    let src = concat!(
        "<script setup lang=\"ts\">\n",
        "const count = 1\n",
        "defineProps<{ msg: string }>()\n",
        "</script>\n",
        "<template><div>{{ count }}</div></template>\n"
    );

    let _ = upsert_vue(&host, "Comp.vue", src);

    let surface = host.semantic_component_surface("Comp.vue");
    assert!(
        surface.is_complete(),
        "component surface query should complete"
    );
    let declared_surface = surface
        .value
        .as_ref()
        .expect("component surface should exist for a script-setup SFC");
    assert!(
        declared_surface
            .declared
            .props
            .iter()
            .any(|prop| prop.name == "msg"),
        "defineProps should contribute declared props"
    );
    assert!(
        declared_surface
            .declared
            .props
            .iter()
            .all(|prop| prop.name != "missing"),
        "unrelated props must not appear in the declared surface"
    );

    let bindings = host.semantic_bindings("Comp.vue");
    assert!(bindings.is_complete(), "bindings query should complete");
    let bindings = bindings
        .value
        .as_ref()
        .expect("bindings should exist for a script block");
    assert!(
        bindings.iter().any(|(binding, _)| binding.name == "count"),
        "script bindings should include top-level declarations"
    );
    assert!(
        bindings
            .iter()
            .all(|(binding, _)| binding.name != "missing"),
        "bindings query must not synthesize unrelated declarations"
    );

    let snapshot = host.semantic_snapshot("Comp.vue");
    assert!(snapshot.is_complete(), "semantic snapshot should complete");
    assert!(
        snapshot.value.component_surface.is_some(),
        "semantic snapshot should include the component surface"
    );
    assert!(
        snapshot.value.find_binding("count").is_some(),
        "semantic snapshot should include extracted bindings"
    );
    assert!(
        snapshot.value.find_binding("missing").is_none(),
        "semantic snapshot must not report missing bindings as present"
    );
}

/// @ai-generated - build_upsert_result: first insert returns all nodes as changed
#[test]
fn build_upsert_result_first_insert() {
    let src = "<script setup>const n = 1</script><template><div/></template><style>.a{}</style>";
    let (snapshot, _) = parse_vue_snapshot("Comp.vue", src, AnalysisScope::LSP);
    let script_analysis = std::sync::Arc::unwrap_or_clone(snapshot.script_analysis);
    let data = UpsertResultData {
        new_meta: snapshot.meta,
        parse_diagnostics: snapshot.parse_diagnostics,
        imports: script_analysis.imports,
        module_references: script_analysis.module_references,
        external_requests: snapshot.external_requests,
        preprocessor_requests: Vec::new(),
        export_signatures: snapshot.export_signatures,
    };
    let changes = UpsertChangeResult {
        slice_changes: SliceChanges::default(),
        changed: true,
        semantic_changed: true,
    };
    let result = build_upsert_result(
        "Comp.vue".to_string(),
        data,
        &changes,
        &[], // no prev_nodes
        &FileMeta::default(),
        0.0,
    )
    .unwrap();

    assert!(result.changed);
    assert!(result
        .changed_virtual_nodes
        .contains(&VirtualNodeKind::Main));
    assert!(result
        .changed_virtual_nodes
        .contains(&VirtualNodeKind::Script));
    assert!(result
        .changed_virtual_nodes
        .contains(&VirtualNodeKind::Template));
    assert!(result
        .changed_virtual_nodes
        .contains(&VirtualNodeKind::Style { index: 0 }));
    assert!(result.removed_virtual_nodes.is_empty());
    assert_eq!(
        result.changed_virtual_ids.len(),
        result.changed_lsp_ids.len()
    );
}

/// @ai-generated - build_upsert_result: no change returns empty
#[test]
fn build_upsert_result_no_change() {
    let src = "<script setup>const n = 1</script><template><div/></template>";
    let (snapshot, _) = parse_vue_snapshot("Comp.vue", src, AnalysisScope::LSP);
    let script_analysis = std::sync::Arc::unwrap_or_clone(snapshot.script_analysis);
    let data = UpsertResultData {
        new_meta: snapshot.meta,
        parse_diagnostics: snapshot.parse_diagnostics,
        imports: script_analysis.imports,
        module_references: script_analysis.module_references,
        external_requests: snapshot.external_requests,
        preprocessor_requests: Vec::new(),
        export_signatures: snapshot.export_signatures,
    };
    let prev = vec![
        VirtualNodeKind::Main,
        VirtualNodeKind::Script,
        VirtualNodeKind::Template,
    ];
    let changes = UpsertChangeResult {
        slice_changes: SliceChanges::default(),
        changed: false,
        semantic_changed: false,
    };
    let result = build_upsert_result(
        "Comp.vue".to_string(),
        data,
        &changes,
        &prev,
        &FileMeta::default(),
        0.0,
    )
    .unwrap();

    assert!(!result.changed);
    assert!(result.changed_virtual_nodes.is_empty());
    assert!(result.removed_virtual_nodes.is_empty());
}

#[test]
fn canonicalize_id_handles_edge_cases() {
    assert_eq!(
        canonicalize_id("C:\\Users\\foo\\Comp.vue"),
        "c:/Users/foo/Comp.vue"
    );
    assert_eq!(canonicalize_id("Comp.vue?vue&type=script"), "Comp.vue");
    assert_eq!(canonicalize_id("Comp.vue._VERTER_.bundle.ts"), "Comp.vue");
    assert_eq!(canonicalize_id("  Comp.vue  "), "Comp.vue");
    assert_eq!(canonicalize_id(""), "");
    assert_eq!(canonicalize_id("   "), "");
}

// Retired: `compute_changed_exports_*` characterised the legacy
// eager-invalidation cross-file change-detection helper. Under R3
// downstream caches revalidate lazily through their own
// `fact_dep_signature` checks; the `compute_changed_exports` helper
// was retired with this rewrite.

/// @ai-generated - compute_upsert_changes: first insert (no old entry) → changed=true
#[test]
fn compute_upsert_changes_first_insert() {
    let (new, _) = parse_vue_snapshot(
        "Comp.vue",
        "<script setup>const n = 1</script><template><div/></template>",
        AnalysisScope::LSP,
    );
    let result = compute_upsert_changes_from_parse(None, &new);
    assert!(result.changed, "first insert should be changed");
    assert!(
        result.semantic_changed,
        "first insert should be semantic_changed"
    );
    assert!(
        !result.slice_changes.script_changed,
        "no old entry means no diff"
    );
}

/// @ai-generated - compute_upsert_changes: identical content → not changed
#[test]
fn compute_upsert_changes_identical_content() {
    let src = "<script setup>const n = 1</script><template><div/></template>";
    let (old_snap, _) = parse_vue_snapshot("Comp.vue", src, AnalysisScope::LSP);
    let (new_snap, _) = parse_vue_snapshot("Comp.vue", src, AnalysisScope::LSP);
    let _ = src;
    let result = compute_upsert_changes_from_parse(Some(&old_snap), &new_snap);
    assert!(!result.changed, "identical content should not be changed");
    assert!(!result.semantic_changed);
}

/// @ai-generated - compute_upsert_changes: script-only change detected
#[test]
fn compute_upsert_changes_script_change() {
    let src1 = "<script setup>const n = 1</script><template><div/></template>";
    let src2 = "<script setup>const n = 2</script><template><div/></template>";
    let (old_snap, _) = parse_vue_snapshot("Comp.vue", src1, AnalysisScope::LSP);
    let (new_snap, _) = parse_vue_snapshot("Comp.vue", src2, AnalysisScope::LSP);
    let _ = src1;
    let result = compute_upsert_changes_from_parse(Some(&old_snap), &new_snap);
    assert!(result.changed);
    assert!(result.slice_changes.script_changed);
    assert!(!result.slice_changes.template_changed);
}

/// @ai-generated - compute_upsert_changes: structure change (style added)
#[test]
fn compute_upsert_changes_structure_change() {
    let src1 = "<script setup>const n = 1</script><template><div/></template>";
    let src2 = "<script setup>const n = 1</script><template><div/></template><style>.a{}</style>";
    let (old_snap, _) = parse_vue_snapshot("Comp.vue", src1, AnalysisScope::LSP);
    let (new_snap, _) = parse_vue_snapshot("Comp.vue", src2, AnalysisScope::LSP);
    let _ = src1;
    let result = compute_upsert_changes_from_parse(Some(&old_snap), &new_snap);
    assert!(result.changed);
    assert!(result.slice_changes.structure_changed);
}

/// @ai-generated - compute_upsert_changes: template-only change detected
#[test]
fn compute_upsert_changes_template_change() {
    let src1 = "<script setup>const n = 1</script><template><div/></template>";
    let src2 = "<script setup>const n = 1</script><template><section/></template>";
    let (old_snap, _) = parse_vue_snapshot("Comp.vue", src1, AnalysisScope::LSP);
    let (new_snap, _) = parse_vue_snapshot("Comp.vue", src2, AnalysisScope::LSP);
    let _ = src1;
    let result = compute_upsert_changes_from_parse(Some(&old_snap), &new_snap);
    assert!(result.changed);
    assert!(!result.slice_changes.script_changed);
    assert!(result.slice_changes.template_changed);
}

/// @ai-generated — Style-only change is detected by is_style_only()
#[test]
fn compute_upsert_changes_style_only() {
    let src1 = "<script setup>const n = 1</script><template><div/></template><style>.a{}</style>";
    let src2 = "<script setup>const n = 1</script><template><div/></template><style>.b{}</style>";
    let (old_snap, _) = parse_vue_snapshot("Comp.vue", src1, AnalysisScope::LSP);
    let (new_snap, _) = parse_vue_snapshot("Comp.vue", src2, AnalysisScope::LSP);
    let _ = src1;
    let result = compute_upsert_changes_from_parse(Some(&old_snap), &new_snap);
    assert!(result.changed);
    assert!(
        result.slice_changes.is_style_only(),
        "only style content changed"
    );
    assert!(!result.slice_changes.script_changed);
    assert!(!result.slice_changes.template_changed);
    assert!(!result.slice_changes.structure_changed);
    assert_eq!(result.slice_changes.style_indices_changed, vec![0]);
}

/// @ai-generated — Script + style change is NOT style-only
#[test]
fn compute_upsert_changes_script_and_style_not_style_only() {
    let src1 = "<script setup>const n = 1</script><template><div/></template><style>.a{}</style>";
    let src2 = "<script setup>const n = 2</script><template><div/></template><style>.b{}</style>";
    let (old_snap, _) = parse_vue_snapshot("Comp.vue", src1, AnalysisScope::LSP);
    let (new_snap, _) = parse_vue_snapshot("Comp.vue", src2, AnalysisScope::LSP);
    let _ = src1;
    let result = compute_upsert_changes_from_parse(Some(&old_snap), &new_snap);
    assert!(result.changed);
    assert!(!result.slice_changes.is_style_only(), "script also changed");
}

/// @ai-generated - File kind change from VueSfc to NonSfc produces correct node list
#[test]
fn file_kind_change_vue_to_nonsfc() {
    let host = VerterHost::new_standalone(HostConfig::default());

    // First upsert as VueSfc
    let _ = upsert_vue(
        &host,
        "Comp.vue",
        "<script setup>const n = 1</script><template><div/></template>",
    );
    let nodes_before = host.list_virtual_files("Comp.vue");
    assert!(nodes_before.contains(&VirtualNodeKind::Script));
    assert!(nodes_before.contains(&VirtualNodeKind::Template));

    // Re-upsert as NonSfc
    let _ = host
        .upsert(UpsertRequest {
            canonical_id: None,
            input_id: "Comp.vue".to_string(),
            source: Arc::from("export default {}"),
            file_language: FileLanguage::script_ts(),
            aliases: Vec::new(),
        })
        .unwrap();

    let nodes_after = host.list_virtual_files("Comp.vue");
    assert_eq!(nodes_after, vec![VirtualNodeKind::Main]);
}

/// @ai-generated - generation field increments on each upsert
#[test]
fn generation_counter_increments_on_upsert() {
    let host = VerterHost::new_standalone(HostConfig::default());
    let src1 = "<script setup>const n = 1</script><template><div>{{n}}</div></template>";
    let _ = upsert_vue(&host, "Comp.vue", src1);

    #[cfg(not(target_arch = "wasm32"))]
    {
        // generation lives on DependencyState (D48 split).
        let gen1 = host
            .dependency_cache()
            .get("Comp.vue")
            .expect("dependency_cache entry should exist")
            .generation;
        assert_eq!(gen1, 1);

        let src2 = "<script setup>const n = 2</script><template><div>{{n}}</div></template>";
        let _ = upsert_vue(&host, "Comp.vue", src2);

        let gen2 = host
            .dependency_cache()
            .get("Comp.vue")
            .expect("dependency_cache entry should exist")
            .generation;
        assert_eq!(gen2, 2);
    }
    #[cfg(target_arch = "wasm32")]
    {
        let gen1 = {
            let files = read_lock(&host.files);
            files.get("Comp.vue").unwrap().generation
        };
        assert_eq!(gen1, 1);

        let src2 = "<script setup>const n = 2</script><template><div>{{n}}</div></template>";
        let _ = upsert_vue(&host, "Comp.vue", src2);

        let gen2 = {
            let files = read_lock(&host.files);
            files.get("Comp.vue").unwrap().generation
        };
        assert_eq!(gen2, 2);
    }
}

fn make_dependent_view(
    canonical_id: &str,
    dependencies: BTreeSet<String>,
    script_lang: Option<String>,
) -> DependentView {
    DependentView {
        canonical_id: canonical_id.to_string(),
        import_routes: FxHashMap::default(),
        dependencies,
        script_lang,
        macro_type_deps: Vec::new(),
        imports: Vec::new(),
        resolved_type_hashes: FxHashMap::default(),
    }
}

/// @ai-generated - import_resolves_to_dep: non-relative in dependency set
#[test]
fn import_resolves_to_dep_non_relative_in_deps() {
    let mut deps = BTreeSet::new();
    deps.insert("lodash".to_string());
    let view = make_dependent_view("/src/A.vue", deps, None);
    let exts = vec![".ts".to_string()];
    assert!(import_resolves_to_dep(&view, "lodash", "lodash", &exts));
    assert!(!import_resolves_to_dep(
        &view,
        "lodash",
        "underscore",
        &exts
    ));
}

/// @ai-generated - import_resolves_to_dep: non-relative not in deps → false
#[test]
fn import_resolves_to_dep_non_relative_not_in_deps() {
    let view = make_dependent_view("/src/A.vue", BTreeSet::new(), None);
    let exts = vec![".ts".to_string()];
    assert!(!import_resolves_to_dep(&view, "lodash", "lodash", &exts));
}

/// @ai-generated - import_resolves_to_dep: relative import exact match
#[test]
fn import_resolves_to_dep_relative_exact() {
    let view = make_dependent_view("/src/A.vue", BTreeSet::new(), None);
    let exts = vec![".ts".to_string(), ".js".to_string()];
    assert!(import_resolves_to_dep(&view, "./B", "/src/B", &exts));
    assert!(!import_resolves_to_dep(&view, "./B", "/other/B", &exts));
}

/// @ai-generated - import_resolves_to_dep: relative import with extension strip
#[test]
fn import_resolves_to_dep_relative_extension_strip() {
    let view = make_dependent_view("/src/A.vue", BTreeSet::new(), Some("ts".to_string()));
    let exts = vec![".ts".to_string(), ".js".to_string()];
    // ./types resolves to /src/types, dep is /src/types.ts
    // Extension strip on /src/types.ts → /src/types → match
    assert!(import_resolves_to_dep(
        &view,
        "./types",
        "/src/types.ts",
        &exts
    ));
}

// Retired: `should_invalidate_dependent_promotes_workspace_resolution_into_cache`
// characterised the legacy eager-invalidation cross-file path. Under
// R3, downstream caches revalidate lazily through `fact_dep_signature`
// checks on read; the `should_invalidate_dependent_view` helper was
// retired with this rewrite. Affected-file surfacing for LSP still
// reads the reverse-dep graph (R22) but no longer drives invalidation.

/// @ai-generated - invalidate_nodes removes last_good_outputs for targeted nodes
#[test]
fn invalidate_nodes_removes_last_good() {
    use cache::invalidate_nodes;

    let mut slots = FxHashMap::default();
    let mut outputs = FxHashMap::default();
    outputs.insert(
        VirtualNodeKind::Main,
        CachedVirtualFile {
            code: verter_type_expr::OwnedStr::from("main code"),
            source_map: None,
            lang: Some("js".to_string()),
            meta: VirtualMeta::default(),
        },
    );
    outputs.insert(
        VirtualNodeKind::Template,
        CachedVirtualFile {
            code: verter_type_expr::OwnedStr::from("template code"),
            source_map: None,
            lang: Some("tsx".to_string()),
            meta: VirtualMeta::default(),
        },
    );
    let last_good = Some(outputs.clone());
    slots.insert(
        42u64,
        crate::types::CompileSlotFixture {
            semantic_hash: [0; 16],
            content_override_hash: 0,
            css_hash_override: None,
            products: crate::types::CompileProducts::Produced {
                outputs,
                last_good_outputs: last_good,
                tsx: None,
                template_analysis: None,
            },
            diagnostics: DiagnosticsSnapshot::default(),
            last_access_tick: 1,
            fact_dep_signature: verter_session_query::facts::fact_cache::ReadSetSignature::empty(
                verter_session_query::facts::policy::FactPolicy::production(),
            ),
        }
        .into_slot(),
    );

    invalidate_nodes(
        &mut slots,
        &[VirtualNodeKind::Main, VirtualNodeKind::Template],
    );

    let slot = slots.get(&42).unwrap();
    assert!(!slot
        .products
        .outputs()
        .unwrap()
        .contains_key(&VirtualNodeKind::Main));
    assert!(!slot
        .products
        .outputs()
        .unwrap()
        .contains_key(&VirtualNodeKind::Template));
    // last_good_outputs also cleared for these nodes
    let last_good = slot.products.last_good_outputs().unwrap();
    assert!(!last_good.contains_key(&VirtualNodeKind::Main));
    assert!(!last_good.contains_key(&VirtualNodeKind::Template));
}

#[test]
fn profile_cap_evicts_least_recently_served_profile() {
    let host = VerterHost::new_standalone(HostConfig {
        max_profiles_per_file: 2,
        ..HostConfig::default()
    });
    let id = "Comp.vue";
    let _ = upsert_vue(&host, id, "<template><div /></template>");
    let vite = CompileProfile {
        hmr_strategy: HmrStrategy::Vite,
        ..CompileProfile::default()
    };
    let webpack = CompileProfile {
        hmr_strategy: HmrStrategy::Webpack,
        ..CompileProfile::default()
    };
    let production = CompileProfile {
        is_production: true,
        ..CompileProfile::default()
    };
    let cache_hit = |profile: &CompileProfile| {
        host.get_virtual_file(VirtualQuery {
            raw_id: Some(id.to_string()),
            canonical_id: None,
            node_kind: None,
            compile_profile: profile.clone(),
        })
        .unwrap()
        .cache_hit
    };

    assert!(!cache_hit(&vite));
    assert!(!cache_hit(&webpack));
    assert!(cache_hit(&vite));
    assert!(!cache_hit(&production));
    assert!(
        cache_hit(&vite),
        "the recent hit must keep this profile resident"
    );
    assert!(
        host.scheduler_artifact_outputs(id, crate::hash::compile_profile_hash(&webpack))
            .is_none(),
        "the evicted output must also leave the scheduler"
    );
    assert!(
        !cache_hit(&webpack),
        "the least recently served profile must recompile"
    );
}

#[test]
fn zero_profile_cap_keeps_one_output_across_source_edits() {
    let host = VerterHost::new_standalone(HostConfig {
        max_profiles_per_file: 0,
        ..HostConfig::default()
    });
    let id = "/Edited.vue";
    let first = CompileProfile::default();
    let second = CompileProfile {
        is_production: true,
        ..CompileProfile::default()
    };
    let artifact = |profile: &CompileProfile| {
        host.scheduler()
            .try_get_last_known_good(id, crate::hash::compile_profile_hash(profile))
    };

    let _ = upsert_vue(&host, id, "<template><div /></template>");
    host.ensure_compiled(id, &first).unwrap();
    assert!(host.compile_slot_is_warm(id, &first));
    assert!(artifact(&first).is_some());

    let _ = upsert_vue(&host, id, "<template><span /></template>");
    host.ensure_compiled(id, &second).unwrap();
    assert!(host.compile_slot_is_warm(id, &second));
    assert!(artifact(&second).is_some());
    assert!(artifact(&first).is_none());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn profile_cap_counts_cached_refusals_and_preserves_recency_across_edits() {
    let host = VerterHost::new_standalone(HostConfig {
        max_profiles_per_file: 2,
        ..HostConfig::default()
    });
    let id = "/Edited.svelte";
    let upsert = |source: &str| {
        let _ = host
            .upsert(UpsertRequest {
                canonical_id: Some(id.to_string()),
                input_id: id.to_string(),
                source: Arc::from(source),
                file_language: FileLanguage::svelte(),
                aliases: Vec::new(),
            })
            .unwrap();
    };
    let mut profiles =
        [HmrStrategy::Vite, HmrStrategy::Webpack].map(|hmr_strategy| CompileProfile {
            hmr_strategy,
            target: CompileTarget::BUNDLER | CompileTarget::IDE,
            ..CompileProfile::default()
        });
    // Both fallbacks have the same source generation. Touch the lower hash
    // last so ordering tied generations by hash would drop the wrong one.
    profiles.sort_by_key(crate::hash::compile_profile_hash);
    let [recent, oldest] = &profiles;
    let refused = CompileProfile {
        is_production: true,
        ..recent.clone()
    };
    let fallback = |profile: &CompileProfile| {
        host.scheduler()
            .try_get_last_known_good(id, crate::hash::compile_profile_hash(profile))
    };

    upsert("<p>hi</p>");
    host.ensure_compiled(id, recent).unwrap();
    host.ensure_compiled(id, oldest).unwrap();
    host.ensure_compiled(id, recent).unwrap();
    assert!(fallback(recent).is_some());
    assert!(fallback(oldest).is_some());

    upsert("<svelte:fragment>hi</svelte:fragment>");
    assert!(matches!(
        host.ensure_compiled(id, &refused),
        Err(HostError::RuntimeSurfaceRefused { .. })
    ));
    assert!(host.compile_slot_is_warm(id, &refused));
    assert!(
        fallback(recent).is_some(),
        "keep the most recently served fallback"
    );
    assert!(
        fallback(oldest).is_none(),
        "the cached refusal consumes one of the two profile slots"
    );
}

/// @ai-generated - Relative imports auto-register in dependency graph
#[test]
fn relative_imports_auto_register_deps() {
    let host = VerterHost::new_standalone(HostConfig::default());

    let _ = upsert_vue(
        &host,
        "/src/Comp.vue",
        "<script setup lang=\"ts\">\nimport type { MyType } from './types'\n</script>\n<template><div/></template>",
    );

    // Check that ./types was resolved and added to dependencies
    #[cfg(not(target_arch = "wasm32"))]
    {
        let cc = host
            .dependency_cache()
            .get("/src/Comp.vue")
            .expect("dependency_cache entry should exist");
        assert!(
            cc.dependencies.contains("/src/types"),
            "relative import should auto-register as dependency, got: {:?}",
            cc.dependencies
        );
    }
    #[cfg(target_arch = "wasm32")]
    {
        let files = read_lock(&host.files);
        let comp = files.get("/src/Comp.vue").unwrap();
        assert!(
            comp.dependencies.contains("/src/types"),
            "relative import should auto-register as dependency, got: {:?}",
            comp.dependencies
        );
    }
}

/// @ai-generated - set_import_dependencies adds to reverse dep graph
#[test]
fn set_import_dependencies_adds_to_reverse_deps() {
    let host = VerterHost::new_standalone(HostConfig::default());

    let _ = upsert_vue(
        &host,
        "Comp.vue",
        "<script setup lang=\"ts\">\nimport { helper } from '@/utils'\n</script>\n<template><div/></template>",
    );

    // Caller resolves @/utils → /src/utils.ts
    host.set_import_dependencies(
        "Comp.vue",
        vec![DependencyResolution {
            specifier: "@/utils".to_string(),
            resolved_canonical_id: Some("/src/utils.ts".to_string()),
            possible_canonical_ids: Vec::new(),
        }],
    );

    // Check that reverse dependency was added — workspace is the
    // sole authority post-Commit-3.
    let owners = host.workspace().reverse_deps_for("/src/utils.ts");
    assert!(
        owners.contains(&"Comp.vue".to_string()),
        "reverse dep should be registered (got {owners:?})"
    );
}

/// @ai-generated - strip_configured_extension: empty extensions → None
#[test]
fn strip_configured_extension_empty_extensions() {
    assert_eq!(strip_configured_extension("/src/types.ts", &[], None), None);
    assert_eq!(
        strip_configured_extension("/src/types.ts", &[], Some("ts")),
        None
    );
}

/// @ai-generated - strip_configured_extension with script_lang prioritizes matching extensions
#[test]
fn strip_configured_extension_prioritizes_script_lang() {
    let extensions = vec![
        ".ts".to_string(),
        ".tsx".to_string(),
        ".js".to_string(),
        ".jsx".to_string(),
    ];
    // With lang="ts", .ts is tried first (and matches)
    assert_eq!(
        strip_configured_extension("/src/types.ts", &extensions, Some("ts")),
        Some("/src/types")
    );
    // With lang="js", .js would be tried first but .ts is also in the list
    assert_eq!(
        strip_configured_extension("/src/types.ts", &extensions, Some("js")),
        Some("/src/types")
    );
    // No lang — falls through to full list
    assert_eq!(
        strip_configured_extension("/src/types.ts", &extensions, None),
        Some("/src/types")
    );
    // Extension not in config → None
    assert_eq!(
        strip_configured_extension("/src/types.vue", &extensions, None),
        None
    );
}

/// @ai-generated - Tier 3: property added to dep type → invalidation
#[test]
fn tier3_property_added_invalidates() {
    // R3 fact-validation oracle: editing imported `types.ts` to add
    // a member must cause Comp.vue's compile slot to fail the
    // `fact_dep_signature` validation on its next warm-hit read.
    // The slot itself stays in the cache (no eager evict), but
    // `compile_slot_is_warm` returns `false` so the next compile
    // recomputes.
    let host = VerterHost::new_standalone(HostConfig::default());

    let _ = upsert_vue(
        &host,
        "/src/Comp.vue",
        "<script setup lang=\"ts\">\nimport type { MyType } from './types'\nconst props = defineProps<MyType>()\n</script>\n<template><div/></template>",
    );

    let _ = host
        .upsert(UpsertRequest {
            canonical_id: None,
            input_id: "/src/types.ts".to_string(),
            source: Arc::from("export interface MyType { foo: string }"),
            file_language: FileLanguage::script_ts(),
            aliases: Vec::new(),
        })
        .unwrap();

    let _ = host
        .get_virtual_file(VirtualQuery {
            raw_id: Some("/src/Comp.vue".to_string()),
            canonical_id: None,
            node_kind: None,
            compile_profile: profile_dev(),
        })
        .unwrap();

    // Pre-edit: the slot is warm (just compiled).
    #[cfg(not(target_arch = "wasm32"))]
    assert!(
        host.compile_slot_is_warm("/src/Comp.vue", &profile_dev()),
        "compile slot should be warm immediately after compile"
    );

    // Add a property to MyType — adds a new MemberPresence/Member
    // fact pair on `types.ts`. The `fact_dep_signature` recorded
    // by the cold compile traced MemberPresence(MyType) /
    // Member(MyType) at the prior content; the new content's facts
    // differ, so validation must mismatch on the next warm-hit
    // read.
    let _ = host
        .upsert(UpsertRequest {
            canonical_id: None,
            input_id: "/src/types.ts".to_string(),
            source: Arc::from("export interface MyType { foo: string; bar: number }"),
            file_language: FileLanguage::script_ts(),
            aliases: Vec::new(),
        })
        .unwrap();

    // R3 oracle: the slot's `fact_dep_signature` no longer validates
    // against the active `HostStoreView`, so `compile_slot_is_warm`
    // reports `false` and the next compile recomputes.
    #[cfg(not(target_arch = "wasm32"))]
    assert!(
        !host.compile_slot_is_warm("/src/Comp.vue", &profile_dev()),
        "compile slot MUST report not-warm after dep `types.ts` changed (R3 fact-validation)"
    );
}

/// R3 fact-validation oracle: editing the type of a consumed member
/// must invalidate the consumer on read.
#[test]
fn tier3_property_type_changed_invalidates() {
    let host = VerterHost::new_standalone(HostConfig::default());

    let _ = upsert_vue(
        &host,
        "/src/Comp.vue",
        "<script setup lang=\"ts\">\nimport type { MyType } from './types'\nconst props = defineProps<MyType>()\n</script>\n<template><div/></template>",
    );

    let _ = host
        .upsert(UpsertRequest {
            canonical_id: None,
            input_id: "/src/types.ts".to_string(),
            source: Arc::from("export interface MyType { foo: string }"),
            file_language: FileLanguage::script_ts(),
            aliases: Vec::new(),
        })
        .unwrap();

    let _ = host
        .get_virtual_file(VirtualQuery {
            raw_id: Some("/src/Comp.vue".to_string()),
            canonical_id: None,
            node_kind: None,
            compile_profile: profile_dev(),
        })
        .unwrap();

    #[cfg(not(target_arch = "wasm32"))]
    assert!(
        host.compile_slot_is_warm("/src/Comp.vue", &profile_dev()),
        "compile slot should be warm immediately after compile"
    );

    // Change foo's type from string to number — same MemberPresence
    // but different Member body fingerprint. Compile slot's
    // `fact_dep_signature` records the prior Member hash; the next
    // warm-hit read must mismatch and report not-warm.
    let _ = host
        .upsert(UpsertRequest {
            canonical_id: None,
            input_id: "/src/types.ts".to_string(),
            source: Arc::from("export interface MyType { foo: number }"),
            file_language: FileLanguage::script_ts(),
            aliases: Vec::new(),
        })
        .unwrap();

    #[cfg(not(target_arch = "wasm32"))]
    assert!(
        !host.compile_slot_is_warm("/src/Comp.vue", &profile_dev()),
        "compile slot MUST report not-warm after consumed member's type changed (R3 fact-validation)"
    );
}

/// R3 fact-validation control oracle (A1-8): an upsert to an
/// UNRELATED canonical does NOT invalidate the consumer's compile
/// slot. Path-precise dep observation guarantees only the actual
/// consumed members participate in the signature.
#[test]
fn tier3_unrelated_file_upsert_keeps_compile_slot_warm() {
    let host = VerterHost::new_standalone(HostConfig::default());

    let _ = upsert_vue(
        &host,
        "/src/Comp.vue",
        "<script setup lang=\"ts\">\nimport type { MyType } from './types'\nconst props = defineProps<MyType>()\n</script>\n<template><div/></template>",
    );

    let _ = host
        .upsert(UpsertRequest {
            canonical_id: None,
            input_id: "/src/types.ts".to_string(),
            source: Arc::from("export interface MyType { foo: string }"),
            file_language: FileLanguage::script_ts(),
            aliases: Vec::new(),
        })
        .unwrap();

    let _ = host
        .get_virtual_file(VirtualQuery {
            raw_id: Some("/src/Comp.vue".to_string()),
            canonical_id: None,
            node_kind: None,
            compile_profile: profile_dev(),
        })
        .unwrap();

    #[cfg(not(target_arch = "wasm32"))]
    assert!(
        host.compile_slot_is_warm("/src/Comp.vue", &profile_dev()),
        "compile slot should be warm immediately after compile"
    );

    // Unrelated file upsert — Comp.vue doesn't import this file.
    let _ = host
        .upsert(UpsertRequest {
            canonical_id: None,
            input_id: "/src/unrelated.ts".to_string(),
            source: Arc::from("export const x = 1;"),
            file_language: FileLanguage::script_ts(),
            aliases: Vec::new(),
        })
        .unwrap();

    // R3 oracle: unrelated upsert must not affect Comp.vue's slot.
    // The slot's `fact_dep_signature` does not reference
    // `/src/unrelated.ts`, so validation still passes.
    #[cfg(not(target_arch = "wasm32"))]
    assert!(
        host.compile_slot_is_warm("/src/Comp.vue", &profile_dev()),
        "compile slot MUST stay warm after upsert to a file the consumer doesn't import (path-precision)"
    );
}

/// SOUNDNESS: a `Session`-mode compile warm hit must NEVER validate its
/// cross-file `fact_dep_signature` against a known-stale store view.
///
/// `compile_slot_is_warm` (and the `ensure_compiled` / `get_virtual_file`
/// warm-hit consults it mirrors) routes through `compile_slot_facts_validate`,
/// which returns a cached compile output to the caller with NO outer publish
/// / is_stable fence. Before the typed-currentness split reached this
/// surface, it built a RAW `resolver_store_view()` and validated
/// `fact.validates(...)` with no `.current()` gate: under sustained churn the
/// shared chokepoint could hand back a known-stale `StoreViewRead::ReturnOnly`
/// view holding a dependency's OLD whole-hash, so a compile slot referencing
/// the SAME old hash validates `old == old` — a FALSE-POSITIVE that reports a
/// stale slot as warm and serves stale compile output under churn.
///
/// With the fix, `compile_slot_facts_validate` accepts ONLY a proven-
/// `CurrentHostStoreView`; the warm-hit sites obtain it via `.current()` and
/// report "not warm" / miss to cold on a `ReturnOnly` read.
///
/// Discrimination: prime a cross-file Session slot so a quiescent
/// `compile_slot_is_warm` returns `true`, then under sustained token churn
/// the SAME predicate must return `false`. Against a tree whose compile
/// validator uses the raw view, the stale slot validates and the predicate
/// returns `true` — so the `!warm_under_churn` assertion FAILS against such a
/// tree. The bounded supersede loop always terminates; the run happens on a
/// watchdog thread so a regression hang surfaces as a failure, not a hang.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn session_compile_warm_hit_is_suppressed_when_store_view_is_not_current() {
    use std::sync::mpsc;
    use std::time::Duration;

    let host = Arc::new(VerterHost::new_standalone(HostConfig::default()));

    let _ = upsert_vue(
        &host,
        "/src/Comp.vue",
        "<script setup lang=\"ts\">\nimport type { MyType } from './types'\nconst props = defineProps<MyType>()\n</script>\n<template><div/></template>",
    );
    let _ = host
        .upsert(UpsertRequest {
            canonical_id: None,
            input_id: "/src/types.ts".to_string(),
            source: Arc::from("export interface MyType { foo: string }"),
            file_language: FileLanguage::script_ts(),
            aliases: Vec::new(),
        })
        .unwrap();

    // Cold Session compile → publishes a session slot whose
    // `fact_dep_signature` references the dep `/src/types.ts` at its current
    // (old) whole-hash.
    let _ = host
        .get_virtual_file(VirtualQuery {
            raw_id: Some("/src/Comp.vue".to_string()),
            canonical_id: None,
            node_kind: None,
            compile_profile: profile_dev(),
        })
        .unwrap();

    // Sanity arm: a quiescent predicate is warm (the slot is valid and
    // warm-hittable under a current view).
    assert!(
        host.compile_slot_is_warm("/src/Comp.vue", &profile_dev()),
        "the compile slot must be warm immediately after a successful cold \
         compile (precondition: valid under a current view)"
    );

    // Force the store-view read NON-CURRENT for the next predicate: every
    // `build_coherent` attempt churns the token mid-build, so `base_view`
    // exhausts its retry budget and returns `ReturnOnly`. Run on a watchdog
    // thread (the knob is thread-local; the bounded loop always terminates).
    let host_for_watchdog = Arc::clone(&host);
    let (tx, rx) = mpsc::channel::<bool>();
    let watchdog = std::thread::spawn(move || {
        // Bump the store-view epoch so the manager's cached base view
        // false-misses and the next `base_view` must claim a build (where
        // the persistent supersede knob engages → `ReturnOnly`). The epoch
        // is not a fact in the compile signature — the slot still validates
        // against the unchanged file whole-hashes, which is exactly the
        // stale-but-validating window this test closes.
        host_for_watchdog.bump_store_view_epoch();
        crate::resolver_store::HostStoreView::arm_supersede_always_for_tests();
        let warm_under_churn =
            host_for_watchdog.compile_slot_is_warm("/src/Comp.vue", &profile_dev());
        crate::resolver_store::HostStoreView::disarm_supersede_always_for_tests();
        let _ = tx.send(warm_under_churn);
    });

    let warm_under_churn = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("compile_slot_is_warm under sustained churn must return in bounded time");
    watchdog.join().expect("watchdog thread must not panic");

    assert!(
        !warm_under_churn,
        "SOUNDNESS REGRESSION: the Session compile warm-hit predicate \
         reported a stale slot as WARM against a known-stale (ReturnOnly) \
         store view — `compile_slot_facts_validate` validated against a raw, \
         non-current view and false-positived the slot. A non-current read \
         MUST report not-warm and miss to cold."
    );
}

/// DISCRIMINATING regression (compile-output retention across route
/// mutations): a ROUTE-CONSUMING compile
/// slot must go stale after `set_exact_resolutions` retargets a route the
/// compile consumed. The slot's recorded fact set carried only old-target
/// facts (the owner's `ImportRef` shape + the OLD dep's parse facts /
/// whole-hash) — none of which move on a retarget, so the warm validation
/// kept serving the pre-retarget compile output with no route lookup ever
/// replayed.
///
/// The fix records the owner's generation-current `ImportRoute` derived
/// fact on the compile slot (the same rail the base store view snapshots
/// per tracked canonical): the retarget clears the owner's route mirror
/// and bumps `project_generation`, so the live `ImportRoute` hash moves
/// (or collapses to the empty-table hash) and the slot's recorded fact
/// mismatches → not warm → cold re-derive under the new route.
///
/// FAILS pre-fix: the slot stays warm after the retarget. PASSES
/// post-fix: the slot reports not-warm, and a re-compile restores a warm
/// slot rooted on the new route surface.
#[test]
fn route_consuming_compile_slot_goes_stale_after_exact_resolution_retarget() {
    let host = VerterHost::new_standalone(HostConfig::default());

    let _ = upsert_vue(
        &host,
        "/src/Comp.vue",
        "<script setup lang=\"ts\">\nimport type { MyType } from './types'\nconst props = defineProps<MyType>()\n</script>\n<template><div/></template>",
    );
    let _ = host
        .upsert(UpsertRequest {
            canonical_id: None,
            input_id: "/src/types.ts".to_string(),
            source: Arc::from("export interface MyType { foo: string }"),
            file_language: FileLanguage::script_ts(),
            aliases: Vec::new(),
        })
        .unwrap();
    let _ = host
        .upsert(UpsertRequest {
            canonical_id: None,
            input_id: "/src/alt_types.ts".to_string(),
            source: Arc::from("export interface MyType { foo: string; bar: number }"),
            file_language: FileLanguage::script_ts(),
            aliases: Vec::new(),
        })
        .unwrap();

    // Cold compile — consumes the `./types` route and publishes the slot.
    let _ = host
        .get_virtual_file(VirtualQuery {
            raw_id: Some("/src/Comp.vue".to_string()),
            canonical_id: None,
            node_kind: None,
            compile_profile: profile_dev(),
        })
        .unwrap();
    assert!(
        host.compile_slot_is_warm("/src/Comp.vue", &profile_dev()),
        "precondition: the slot is warm immediately after the cold compile"
    );

    // The embedder's resolver retargets `./types` → `/src/alt_types.ts`
    // on every (phase, kind) lane. The owner's content is untouched.
    use verter_session_query::resolution::{ResolvePhase as P, ResolveRequestKind as K};
    let rows = [
        (P::CodegenBlocker, K::EsmImport),
        (P::CodegenBlocker, K::TypeImport),
        (P::ProviderGraph, K::EsmImport),
        (P::ProviderGraph, K::TypeImport),
    ]
    .into_iter()
    .map(|(phase, kind)| verter_workspace::ExactResolution {
        specifier: "./types".to_string(),
        phase,
        kind,
        resolved_canonical_id: Some("/src/alt_types.ts".to_string()),
        possible_canonical_ids: vec!["/src/alt_types.ts".to_string()],
    })
    .collect();
    host.set_exact_resolutions("/src/Comp.vue", rows);

    assert!(
        !host.compile_slot_is_warm("/src/Comp.vue", &profile_dev()),
        "STALE COMPILE SLOT: the route the compile consumed was retargeted by \
         set_exact_resolutions, but the slot still warm-validates — its fact \
         set carries only old-target facts with no route/ImportRoute \
         dimension, so the retention decision is unsound"
    );

    // A re-compile re-derives under the new route and restores warmth —
    // the staleness is a clean re-derive, not a permanent cold state.
    let _ = host
        .get_virtual_file(VirtualQuery {
            raw_id: Some("/src/Comp.vue".to_string()),
            canonical_id: None,
            node_kind: None,
            compile_profile: profile_dev(),
        })
        .unwrap();
    assert!(
        host.compile_slot_is_warm("/src/Comp.vue", &profile_dev()),
        "the re-compiled slot must be warm again under the retargeted route"
    );
}

/// DISCRIMINATING regression (the external `src=` member): a
/// MIXED file — a script import AND an external `src=` route — must record
/// an `ImportRoute` fact covering BOTH route families, so a retarget of the
/// `src=` route alone stales the compile slot.
///
/// The owner's `IndexedReady.import_routes` only ever contains routes for
/// shallow-inventory specifiers (script imports / reexports); the `src=`
/// route is a post-index `DerivedRawState` memo written by the compile
/// prefetch. Selecting the indexed table WHOLE (as soon as it is non-empty)
/// drops the post-index `src=` entry from the recorded fact: after an
/// `SfcSrcAttr` retarget the old external target's facts (whole-hash
/// unchanged, script route unchanged) still validate and the slot survives,
/// serving compile output that embeds the retargeted-away file's content.
///
/// FAILS pre-fix: the slot stays warm after the `src=` retarget. PASSES
/// post-fix: the merged route table (indexed + post-index entries, each
/// gated by the per-entry freshness oracle) folds the `src=` route into the
/// fact; the retarget clears the owner's route mirror, the recomputed hash
/// mismatches, and the slot re-derives under the new external target.
#[test]
#[ignore = "multi-unit carrier lowering is deferred to block 3A"]
fn mixed_src_attr_compile_slot_goes_stale_after_sfc_src_retarget() {
    let ws = Arc::new(verter_workspace::MemoryWorkspace::new(
        verter_workspace::MemoryOptions::default(),
    ));
    ws.inject_file(
        "/workspace/src/partials/panel.html".to_string(),
        Arc::from("<div>PANEL_ONE {{ props.msg }}</div>"),
    );
    ws.inject_file(
        "/workspace/src/partials/panel2.html".to_string(),
        Arc::from("<div>PANEL_TWO {{ props.msg }}</div>"),
    );
    ws.inject_file(
        "/workspace/src/types.ts".to_string(),
        Arc::from("export interface Props { msg: string }\n"),
    );
    let host = VerterHost::new(HostConfig::default(), ws);

    let _ = upsert_vue(
        &host,
        "/workspace/src/App.vue",
        "<template src=\"@/partials/panel.html\"></template>\n<script setup lang=\"ts\">\nimport type { Props } from '@/types'\nconst props = defineProps<Props>()\n</script>",
    );

    let src_row = |target: &str| verter_workspace::ExactResolution {
        specifier: "@/partials/panel.html".to_string(),
        phase: verter_session_query::resolution::ResolvePhase::CodegenBlocker,
        kind: verter_session_query::resolution::ResolveRequestKind::SfcSrcAttr,
        resolved_canonical_id: Some(target.to_string()),
        possible_canonical_ids: vec![target.to_string()],
    };
    let types_row = || verter_workspace::ExactResolution {
        specifier: "@/types".to_string(),
        phase: verter_session_query::resolution::ResolvePhase::CodegenBlocker,
        kind: verter_session_query::resolution::ResolveRequestKind::TypeImport,
        resolved_canonical_id: Some("/workspace/src/types.ts".to_string()),
        possible_canonical_ids: vec!["/workspace/src/types.ts".to_string()],
    };
    host.set_exact_resolutions(
        "/workspace/src/App.vue",
        vec![src_row("/workspace/src/partials/panel.html"), types_row()],
    );

    // Cold compile — consumes the script route AND the external `src=`
    // route, publishes the slot.
    let first = host
        .get_virtual_file(VirtualQuery {
            raw_id: Some("/workspace/src/App.vue".to_string()),
            canonical_id: None,
            node_kind: None,
            compile_profile: profile_dev(),
        })
        .unwrap();
    assert!(
        first.code.contains("PANEL_ONE"),
        "the cold direct get_virtual_file compile must consume the first resolved VFS target"
    );
    assert!(
        host.compile_slot_is_warm("/workspace/src/App.vue", &profile_dev()),
        "precondition: the slot is warm immediately after the cold compile"
    );

    // The embedder retargets ONLY the `SfcSrcAttr` row; the script-import
    // row — and every file's content — is untouched.
    host.set_exact_resolutions(
        "/workspace/src/App.vue",
        vec![src_row("/workspace/src/partials/panel2.html"), types_row()],
    );

    assert!(
        !host.compile_slot_is_warm("/workspace/src/App.vue", &profile_dev()),
        "STALE COMPILE SLOT: the external `src=` route the compile consumed \
         was retargeted, but the slot still warm-validates — the recorded \
         ImportRoute fact covered only the script route (the post-index \
         DerivedRawState `src=` entry was dropped by the indexed-table \
         selection), so the retention decision is unsound"
    );

    // The re-derive compiles under the NEW external target.
    let second = host
        .get_virtual_file(VirtualQuery {
            raw_id: Some("/workspace/src/App.vue".to_string()),
            canonical_id: None,
            node_kind: None,
            compile_profile: profile_dev(),
        })
        .unwrap();
    assert!(
        second.code.contains("PANEL_TWO") && !second.code.contains("PANEL_ONE"),
        "the re-derived output must contain only the retargeted VFS bytes"
    );
    assert!(
        host.compile_slot_is_warm("/workspace/src/App.vue", &profile_dev()),
        "the re-compiled slot must be warm again under the retargeted route"
    );
    assert!(
        host.get_source("/workspace/src/partials/panel2.html")
            .is_some(),
        "the re-derive must hydrate the NEW `src=` target through the \
         retargeted resolution"
    );
}

/// DISCRIMINATING regression (`src=` prefetch stale-memo suppression): the
/// compile prefetch's external-`src=` loop early-outs on ANY existing
/// route — including the stamped host memos it wrote itself on an earlier
/// compile. A memo whose capture-before-resolve stamp is stale against the
/// live `content_generation` must be re-resolved (the dependency file set
/// moved — the `SfcSrcAttr` resolution may now retarget), not served as
/// caller-authoritative.
///
/// The compile's external-source MERGE resolves through the live
/// `SfcSrcAttr` lane (`resolve_dep_source`), so the embedded BYTES follow
/// the live target — but the compile-tier whole-hash OBSERVATION resolves
/// through the memo (`resolve_import_source_to_canonical`). A stale memo
/// therefore MISATTRIBUTES the observation: the slot's recorded
/// `FileWholeHash` fact points at the retargeted-away canonical while the
/// output embeds the new target's content — an edit to the file that is
/// ACTUALLY EMBEDDED no longer invalidates the slot.
///
/// Scenario: an extensionless `<script src="./ext">` resolves to `ext.js`
/// (the only candidate) on the cold compile and is memoized with a
/// generation stamp; `ext.ts` appears (the `SfcSrcAttr` probe order
/// prefers `.ts`) and the recompile embeds `ext.ts`; then `ext.ts` is
/// EDITED.
///
/// FAILS pre-fix: the recompile's prefetch served the stale `ext.js` memo,
/// the whole-hash fact was recorded against `ext.js`, and the `ext.ts`
/// edit leaves the slot warm — the third compile serves the pre-edit
/// embedded content. PASSES post-fix: the prefetch consults the per-entry
/// freshness oracle, re-resolves the stale memo through its recorded
/// `SfcSrcAttr` lane, the observation lands on `ext.ts`, and the edit
/// re-derives the output. Unstamped caller-supplied routes keep their
/// serve-until-replaced contract.
#[test]
#[ignore = "multi-unit carrier lowering is deferred to block 3A"]
fn src_attr_prefetch_reresolves_stale_stamped_memo_after_ts_sibling_appears() {
    let ws = Arc::new(verter_workspace::MemoryWorkspace::new(
        verter_workspace::MemoryOptions::default(),
    ));
    ws.inject_file(
        "/workspace/src/ext.js".to_string(),
        Arc::from("export const marker = 'EXT_JS_IMPL'\n"),
    );
    let host = VerterHost::new(HostConfig::default(), ws.clone());

    let _ = upsert_vue(
        &host,
        "/workspace/src/App.vue",
        "<script src=\"./ext\"></script>\n<template><div/></template>",
    );

    let compile = || {
        host.get_virtual_file(VirtualQuery {
            raw_id: Some("/workspace/src/App.vue".to_string()),
            canonical_id: None,
            node_kind: None,
            compile_profile: profile_dev(),
        })
        .unwrap()
    };

    // Cold compile: the extensionless `src=` probes `.ts` → `.js` and lands
    // on `ext.js`; the prefetch memoizes the route with a generation stamp.
    let first = compile();
    assert!(
        first.code.contains("EXT_JS_IMPL"),
        "precondition: the cold compile embeds the only existing candidate \
         (ext.js)"
    );

    // The TS sibling appears: content_generation advances past the memo's
    // stamp AND the live `SfcSrcAttr` resolution retargets (`.ts` probes
    // before `.js`). The recompile embeds the new target.
    ws.inject_file(
        "/workspace/src/ext.ts".to_string(),
        Arc::from("export const marker = 'EXT_TS_IMPL_V1'\n"),
    );
    let second = compile();
    assert!(
        second.code.contains("EXT_TS_IMPL_V1"),
        "precondition: the recompile's merge follows the live SfcSrcAttr \
         resolution and embeds ext.ts"
    );

    // Edit the file the compile ACTUALLY EMBEDS — through the canonical
    // host edit path (the second compile loaded ext.ts into the
    // scheduler, so a raw workspace inject would be invisible to the
    // scheduler-authoritative whole-hash validation). If the whole-hash
    // observation was misattributed to the stale memo target (ext.js),
    // nothing in the slot's recorded fact set moves and the stale output
    // keeps serving.
    let _ = host
        .upsert(UpsertRequest {
            canonical_id: None,
            input_id: "/workspace/src/ext.ts".to_string(),
            source: Arc::from("export const marker = 'EXT_TS_IMPL_V2'\n"),
            file_language: FileLanguage::script_ts(),
            aliases: Vec::new(),
        })
        .unwrap();
    let third = compile();
    assert!(
        third.code.contains("EXT_TS_IMPL_V2"),
        "MISATTRIBUTED OBSERVATION: the compile embedded ext.ts but its \
         whole-hash fact was recorded against the stale memo target \
         (ext.js), so editing the actually-embedded file left the slot \
         warm and the pre-edit output kept serving"
    );
    assert!(
        !third.code.contains("EXT_TS_IMPL_V1"),
        "the pre-edit embedded content must no longer be served"
    );
}

#[test]
fn transitive_workspace_macro_type_dep_change_invalidates_owner() {
    let ws = Arc::new(verter_workspace::MemoryWorkspace::new(
        verter_workspace::MemoryOptions::default(),
    ));
    ws.inject_file(
        "/src/types.ts".to_string(),
        Arc::from("import type { Nested } from './nested'\nexport interface Props { msg: Nested }"),
    );
    ws.inject_file(
        "/src/nested.ts".to_string(),
        Arc::from("export type Nested = string"),
    );

    let host = VerterHost::new(HostConfig::default(), ws);

    let _ = upsert_vue(
        &host,
        "/src/App.vue",
        "<script setup lang=\"ts\">\nimport type { Props } from './types'\ndefineProps<Props>()\n</script>\n<template><div/></template>",
    );

    let _ = host
        .get_virtual_file(VirtualQuery {
            raw_id: Some("/src/App.vue".to_string()),
            canonical_id: None,
            node_kind: None,
            compile_profile: profile_dev(),
        })
        .expect("initial compile should succeed with workspace-backed type deps");

    let _ = host
        .upsert(UpsertRequest {
            canonical_id: None,
            input_id: "/src/nested.ts".to_string(),
            source: Arc::from("export type Nested = number"),
            file_language: FileLanguage::script_ts(),
            aliases: Vec::new(),
        })
        .unwrap();

    // Transitive dep changes (nested.ts -> types.ts -> App.vue) do NOT
    // propagate invalidation to the ultimate consumer — only direct dependents
    // of the changed file are invalidated.  App.vue depends on types.ts, not
    // nested.ts, so its compile slots remain populated.
    #[cfg(not(target_arch = "wasm32"))]
    {
        let cc = host
            .compile_cache()
            .get("/src/App.vue")
            .expect("compile_cache entry exists");
        assert!(
            !cc.compile_slots.is_empty(),
            "compile slots should still be populated (transitive dep change does not cascade to indirect dependents)"
        );
    }
    #[cfg(target_arch = "wasm32")]
    {
        let files = read_lock(&host.files);
        let comp = files.get("/src/App.vue").unwrap();
        assert!(
            !comp.compile_slots.is_empty(),
            "compile slots should still be populated (transitive dep change does not cascade to indirect dependents)"
        );
    }
}

/// @ai-generated - update_alias_map: removes old aliases, adds new ones
#[test]
fn update_alias_map_removes_old_adds_new() {
    let host = VerterHost::new_standalone(HostConfig::default());

    let old_aliases: BTreeSet<String> = ["old-alias".to_string()].into();
    let new_aliases: BTreeSet<String> = ["new-alias".to_string(), "Comp.vue".to_string()].into();

    // Pre-populate old alias
    {
        let mut map = write_lock(&host.alias_to_canonical);
        map.insert("old-alias".to_string(), "Comp.vue".to_string());
    }

    host.update_alias_map("Comp.vue", &old_aliases, &new_aliases);

    let map = read_lock(&host.alias_to_canonical);
    assert!(
        !map.contains_key("old-alias"),
        "old alias should be removed"
    );
    assert_eq!(map.get("new-alias"), Some(&"Comp.vue".to_string()));
    assert_eq!(map.get("Comp.vue"), Some(&"Comp.vue".to_string()));
}

/// @ai-generated - FileMeta::virtual_nodes: empty meta produces only Main
#[test]
fn virtual_nodes_empty() {
    let meta = FileMeta::default();
    let nodes = meta.virtual_nodes();
    assert_eq!(nodes, vec![VirtualNodeKind::Main]);
}

/// @ai-generated - FileMeta::virtual_nodes: full SFC produces all node kinds
#[test]
fn virtual_nodes_full_sfc() {
    let meta = FileMeta {
        has_script: true,
        has_template: true,
        script_lang: Some("ts".to_string()),
        style_langs: vec![None, Some("scss".to_string())],
        custom_types: vec!["i18n".to_string()],
        ..FileMeta::default()
    };
    let nodes = meta.virtual_nodes();
    assert_eq!(
        nodes,
        vec![
            VirtualNodeKind::Main,
            VirtualNodeKind::Script,
            VirtualNodeKind::Template,
            VirtualNodeKind::Style { index: 0 },
            VirtualNodeKind::Style { index: 1 },
            VirtualNodeKind::Custom { index: 0 },
        ]
    );
}

// ═══════════════════════════════════════════════════════════
// apply_block_overrides
// ═══════════════════════════════════════════════════════════

/// @ai-generated - apply_block_overrides: template override produces compile-ready source
#[test]
fn apply_block_overrides_template() {
    let host = VerterHost::new_standalone(HostConfig::default());
    let sfc =
        "<template lang=\"pug\">\ndiv hello\n</template>\n<script setup>\nconst x = 1\n</script>";
    let update = upsert_vue(&host, "test.vue", sfc);
    let request = &update.preprocessor_requests[0];

    let result = host.apply_block_overrides(BlockOverrideRequest {
        canonical_id: "test.vue".to_string(),
        compile_profile: CompileProfile::default(),
        overrides: vec![BlockOverrideEntry::supplied_for_test(
            request,
            "<div>hello</div>",
        )],
    });
    assert!(result.is_ok());
    let admitted = host
        .get_block_content(BlockContentQuery {
            canonical_id: "test.vue".to_string(),
            block_token: request.block_token.to_string(),
            compile_profile: CompileProfile::default(),
            expected_basis_token: Some(request.basis_token.to_string()),
        })
        .unwrap();
    assert_eq!(
        admitted.availability,
        BlockContentAvailability::SuppliedAvailable
    );
    assert_eq!(admitted.content.as_deref(), Some("<div>hello</div>"));
}

/// @ai-generated - apply_block_overrides accepts the caller's raw id spelling
///
/// The wire echo carries the caller's own spelling of the owner id (the
/// binding fills it from the request's top-level `canonicalId`), which on
/// Windows differs from the host's canonical form by the drive-letter
/// case. The echo comparison normalizes exactly that field: an
/// uppercase-drive spelling is admitted, while an echo minted for a
/// DIFFERENT file still refuses.
#[test]
fn apply_block_overrides_normalizes_the_echo_canonical_spelling() {
    let host = VerterHost::new_standalone(HostConfig::default());
    let sfc =
        "<template lang=\"pug\">\ndiv hello\n</template>\n<script setup>\nconst x = 1\n</script>";
    let raw_spelling = "C:/Users/dev/project/Owner.vue";
    let update = upsert_vue(&host, raw_spelling, sfc);
    assert_ne!(
        update.canonical_id, raw_spelling,
        "canonicalization must lowercase the drive letter"
    );
    let request = &update.preprocessor_requests[0];

    let mut entry = BlockOverrideEntry::supplied_for_test(request, "<div>hello</div>");
    // Mirror the napi wire: the echo's canonical id is the caller's raw
    // spelling, not the host's canonical one.
    entry.captured_echo.request.canonical_id = raw_spelling.to_string();

    let _ = host
        .apply_block_overrides(BlockOverrideRequest {
            canonical_id: raw_spelling.to_string(),
            compile_profile: CompileProfile::default(),
            overrides: vec![entry],
        })
        .expect("a raw drive-letter spelling of the owner id is admitted");
    let admitted = host
        .get_block_content(BlockContentQuery {
            canonical_id: update.canonical_id.clone(),
            block_token: request.block_token.to_string(),
            compile_profile: CompileProfile::default(),
            expected_basis_token: Some(request.basis_token.to_string()),
        })
        .expect("the override was admitted to the profile-less bucket");
    assert_eq!(
        admitted.availability,
        BlockContentAvailability::SuppliedAvailable
    );

    let other = upsert_vue(&host, "C:/Users/dev/project/Other.vue", sfc);
    let other_request = &other.preprocessor_requests[0];
    let mut cross = BlockOverrideEntry::supplied_for_test(other_request, "<div>hello</div>");
    cross.captured_echo.request.canonical_id = raw_spelling.to_string();
    let failure = host
        .apply_block_overrides(BlockOverrideRequest {
            canonical_id: raw_spelling.to_string(),
            compile_profile: CompileProfile::default(),
            overrides: vec![cross],
        })
        .expect_err("an echo captured for another owner must refuse");
    assert!(matches!(
        failure,
        HostError::BlockContentRefused(BlockContentRefusal::CorrelationMismatch)
    ));
}

/// @ai-generated - apply_block_overrides: no change if same override applied twice
#[test]
fn apply_block_overrides_no_change_if_same_hash() {
    let host = VerterHost::new_standalone(HostConfig::default());
    let sfc =
        "<template lang=\"pug\">\ndiv hello\n</template>\n<script setup>\nconst x = 1\n</script>";
    let update = upsert_vue(&host, "test.vue", sfc);

    let profile = CompileProfile::default();
    let overrides = vec![BlockOverrideEntry::supplied_for_test(
        &update.preprocessor_requests[0],
        "<div>hello</div>",
    )];

    // First apply
    let r1 = host
        .apply_block_overrides(BlockOverrideRequest {
            canonical_id: "test.vue".to_string(),
            compile_profile: profile.clone(),
            overrides: overrides.clone(),
        })
        .unwrap();
    assert!(r1.changed, "first apply should report changed");

    // Second apply with same content — should report no change
    let r2 = host
        .apply_block_overrides(BlockOverrideRequest {
            canonical_id: "test.vue".to_string(),
            compile_profile: profile,
            overrides,
        })
        .expect_err("a correlation token cannot be replayed");
    assert!(matches!(
        r2,
        HostError::BlockContentRefused(BlockContentRefusal::CorrelationTerminal)
    ));
}

/// @ai-generated - apply_block_overrides: style content uses the sealed handoff
#[test]
fn apply_block_overrides_admits_style_content() {
    let host = VerterHost::new_standalone(HostConfig::default());
    let sfc = "<template><div>hello</div></template>\n<script setup>const x = 1</script>\n<style lang=\"customcss\">.a { .b { color: red } }</style>";
    let update = upsert_vue(&host, "test.vue", sfc);

    let profile = CompileProfile {
        source_map: true,
        ..CompileProfile::default()
    };
    let result = host.apply_block_overrides(BlockOverrideRequest {
        canonical_id: "test.vue".to_string(),
        compile_profile: profile.clone(),
        overrides: vec![BlockOverrideEntry::supplied_for_test(
            &update.preprocessor_requests[0],
            ".a .b { color: red }",
        )],
    });
    assert!(
        result.is_ok(),
        "apply_block_overrides with style should succeed"
    );

    let supplied = host
        .get_block_content(BlockContentQuery {
            canonical_id: "test.vue".to_string(),
            block_token: update.preprocessor_requests[0].block_token.to_string(),
            compile_profile: profile,
            expected_basis_token: None,
        })
        .unwrap();
    assert_eq!(supplied.content.as_deref(), Some(".a .b { color: red }"));
}

/// Supplied style bytes remain addressable only by their sealed block token.
#[test]
fn supplied_style_content_is_retrievable_by_block_token() {
    let host = VerterHost::new_standalone(HostConfig::default());
    let sfc =
        "<template><div>hello</div></template>\n<style lang=\"customcss\">.a\n  color: red\n</style>";
    let upsert = upsert_vue(&host, "test.vue", sfc);
    // Before override, the URL should have the original lang.
    assert!(
        upsert
            .changed_virtual_ids
            .iter()
            .any(|id| id.contains("lang.customcss")),
        "before override, should have lang.customcss in virtual IDs: {:?}",
        upsert.changed_virtual_ids
    );

    let profile = CompileProfile::default();
    let _ = host
        .apply_block_overrides(BlockOverrideRequest {
            canonical_id: "test.vue".to_string(),
            compile_profile: profile.clone(),
            overrides: vec![BlockOverrideEntry::supplied_for_test(
                &upsert.preprocessor_requests[0],
                ".a { color: red; }",
            )],
        })
        .expect("apply_block_overrides should succeed");

    let supplied = host
        .get_block_content(BlockContentQuery {
            canonical_id: "test.vue".to_string(),
            block_token: upsert.preprocessor_requests[0].block_token.to_string(),
            compile_profile: profile,
            expected_basis_token: None,
        })
        .unwrap();
    assert_eq!(
        supplied.availability,
        BlockContentAvailability::SuppliedAvailable
    );
}

// ═══════════════════════════════════════════════════════════
// Sealed preprocessor block-content handoff
// ═══════════════════════════════════════════════════════════

/// Host-issued handoffs admit processed template and script content without
/// exposing parser-local positions as content identity.
#[test]
fn sealed_handoff_admits_template_and_script_content() {
    let host = VerterHost::new_standalone(HostConfig::default());
    let sfc = concat!(
        "<template lang=\"pug\">\ndiv hi\n</template>\n",
        "<script setup lang=\"coffee\">\nx = 1\n</script>\n",
        "<style>.a { color: red; }</style>\n",
    );
    let update = upsert_vue(&host, "torn.vue", sfc);

    for request in &update.preprocessor_requests {
        let result = host
            .apply_block_overrides(BlockOverrideRequest {
                canonical_id: "torn.vue".to_string(),
                compile_profile: CompileProfile::default(),
                overrides: vec![BlockOverrideEntry::supplied_for_test(
                    request,
                    "const compiled = 1",
                )],
            })
            .expect("validated supplied content must be admitted");
        assert!(result.changed);
        let snapshot = host
            .get_block_content(BlockContentQuery {
                canonical_id: "torn.vue".to_string(),
                block_token: request.block_token.to_string(),
                compile_profile: CompileProfile::default(),
                expected_basis_token: Some(request.basis_token.to_string()),
            })
            .unwrap();
        assert_eq!(
            snapshot.availability,
            BlockContentAvailability::SuppliedAvailable
        );
    }
}

/// The same sealed surface admits different block classes by host-issued token.
#[test]
fn sealed_handoff_accepts_style_and_template_content() {
    let host = VerterHost::new_standalone(HostConfig::default());
    let sfc = concat!(
        "<template lang=\"pug\">\ndiv hi\n</template>\n",
        "<style lang=\"customcss\">.a\n  color: red\n</style>\n",
    );
    let update = upsert_vue(&host, "surface.vue", sfc);

    // Style entry through the sealed surface.
    let style_result = host.apply_block_overrides(BlockOverrideRequest {
        canonical_id: "surface.vue".to_string(),
        compile_profile: CompileProfile::default(),
        overrides: vec![BlockOverrideEntry::supplied_for_test(
            update
                .preprocessor_requests
                .iter()
                .find(|request| request.content_class == BlockContentClass::Style)
                .unwrap(),
            ".a { color: red; }",
        )],
    });
    assert!(
        style_result.is_ok(),
        "style routing through the surface stays live: {style_result:?}"
    );

    // Template entry through the same sealed surface.
    let content_result = host
        .apply_block_overrides(BlockOverrideRequest {
            canonical_id: "surface.vue".to_string(),
            compile_profile: CompileProfile::default(),
            overrides: vec![BlockOverrideEntry::supplied_for_test(
                update
                    .preprocessor_requests
                    .iter()
                    .find(|request| request.content_class == BlockContentClass::Template)
                    .unwrap(),
                "<div>hi</div>",
            )],
        })
        .expect("content routing admits validated bytes");
    assert!(content_result.changed);
}

/// @ai-generated - upsert returns preprocessor_requests for pug template
#[test]
fn upsert_returns_preprocessor_requests() {
    let host = VerterHost::new_standalone(HostConfig::default());
    let sfc =
        "<template lang=\"pug\">\ndiv hello\n</template>\n<script setup>\nconst x = 1\n</script>";
    let result = upsert_vue(&host, "test.vue", sfc);
    assert!(
        !result.preprocessor_requests.is_empty(),
        "should have preprocessor requests for pug template"
    );
    let req = &result.preprocessor_requests[0];
    assert_eq!(req.content_class, BlockContentClass::Template);
    assert_eq!(req.lang, "pug");
    assert!(req.content.contains("div hello"));
}

/// Verify that the host's `Shared<T>` RwLock has writer-preferring semantics.
///
/// When a writer is waiting, new readers should queue behind it. This prevents
/// writer starvation where continuous readers indefinitely delay write operations.
///
/// Holding an initial reader keeps the writer pending. A writer-preferring
/// lock then refuses new read admissions; a reader-preferring lock continues
/// admitting them. Competing readers must observe the writer's update once
/// the initial reader releases the lock.
#[test]
fn writer_starvation_under_continuous_read_pressure() {
    use std::time::{Duration, Instant};

    let data = default_shared(0u64);
    std::thread::scope(|scope| {
        // Keep the writer pending until its admission barrier is observed.
        // Declaring this guard inside the scope releases it before joining
        // the writer if the barrier assertion fails.
        let initial_reader = read_lock(&data);
        let writer = scope.spawn(|| {
            *write_lock(&data) = 42;
        });
        let queued_deadline = Instant::now() + Duration::from_secs(5);
        loop {
            #[cfg(not(target_arch = "wasm32"))]
            let reader_admitted = data.try_read().is_some();
            #[cfg(target_arch = "wasm32")]
            let reader_admitted = data.try_read().is_ok();
            if !reader_admitted {
                break;
            }
            assert!(
                Instant::now() < queued_deadline,
                "a queued writer must block admission of new readers"
            );
            std::thread::yield_now();
        }

        // Every competing reader must queue behind the pending writer and
        // observe its update, rather than extending the original read epoch.
        for _ in 0..16 {
            scope.spawn(|| {
                assert_eq!(*read_lock(&data), 42);
            });
        }
        drop(initial_reader);
        writer
            .join()
            .expect("writer completes ahead of new readers");
    });
}

#[test]
fn close_clears_all_caches() {
    let host = VerterHost::new_standalone(HostConfig::default());

    // Upsert a file to populate caches
    let _ = upsert_vue(&host, "test.vue", "<template><div>hello</div></template>");

    // Verify the host has data
    #[cfg(not(target_arch = "wasm32"))]
    {
        assert!(
            !host.scheduler.node_ids().is_empty(),
            "host should have files before close"
        );
    }
    #[cfg(target_arch = "wasm32")]
    {
        assert!(
            !read_lock(&host.files).is_empty(),
            "host should have files before close"
        );
    }

    // Close and verify everything is cleared
    host.close();

    #[cfg(not(target_arch = "wasm32"))]
    {
        assert!(
            host.scheduler.node_ids().is_empty(),
            "scheduler nodes should be empty after close"
        );
        assert!(
            host.compile_cache().is_empty(),
            "compile_cache should be empty after close"
        );
    }
    #[cfg(target_arch = "wasm32")]
    {
        assert!(
            read_lock(&host.files).is_empty(),
            "files should be empty after close"
        );
    }
    assert!(
        read_lock(&host.alias_to_canonical).is_empty(),
        "alias_to_canonical should be empty after close"
    );
    // Workspace-authoritative reverse-dep graph: close()
    // calls `notify_delete` for every tracked file, which fires
    // `EdgeStore::remove_file` and clears the per-owner state and
    // reverse-axis entries. Verify there are no lingering reverse-dep
    // edges for the previously-tracked files.
    let resource = host.workspace().resource_snapshot();
    assert_eq!(
        resource.edge_file_count, 0,
        "workspace edge store should be empty after close (got {})",
        resource.edge_file_count
    );
    assert_eq!(
        resource.reverse_dep_bucket_count, 0,
        "workspace reverse-dep buckets should be empty after close (got {})",
        resource.reverse_dep_bucket_count
    );
    assert!(
        read_lock(&host.last_const_prop_overrides).is_empty(),
        "last_const_prop_overrides should be empty after close"
    );
}

#[test]
fn close_allows_reuse() {
    let host = VerterHost::new_standalone(HostConfig::default());
    let _ = upsert_vue(&host, "test.vue", "<template><div>hello</div></template>");
    host.close();

    // Host should still be usable after close
    let _ = upsert_vue(
        &host,
        "test2.vue",
        "<template><span>world</span></template>",
    );
    #[cfg(not(target_arch = "wasm32"))]
    {
        assert!(
            host.scheduler.try_get_source("test2.vue").is_some(),
            "host should accept new files after close"
        );
        assert!(
            host.scheduler.try_get_source("test.vue").is_none(),
            "previously closed files should not reappear"
        );
    }
    #[cfg(target_arch = "wasm32")]
    {
        assert!(
            read_lock(&host.files).contains_key("test2.vue"),
            "host should accept new files after close"
        );
        assert!(
            !read_lock(&host.files).contains_key("test.vue"),
            "previously closed files should not reappear"
        );
    }
}

// ── Project resolver tests ───────────────────────────────────────

fn make_project_config(
    root: &str,
    paths: Vec<(&str, Vec<&str>)>,
) -> verter_session_query::resolution::IdeProjectConfig {
    let mut config = verter_workspace::ide_project_config(root.to_string(), root.to_string(), None);
    config.compiler_options.paths = paths
        .into_iter()
        .map(|(pat, targets)| {
            (
                pat.to_string(),
                targets.iter().map(|t| t.to_string()).collect(),
            )
        })
        .collect();
    config
}

fn upsert_non_sfc(host: &VerterHost, id: &str, src: &str) {
    let _ = host
        .upsert(UpsertRequest {
            canonical_id: None,
            input_id: id.to_string(),
            source: Arc::from(src),
            file_language: FileLanguage::script_ts(),
            aliases: Vec::new(),
        })
        .unwrap();
}

#[test]
fn configure_projects_exact_alias() {
    let host = VerterHost::new_standalone(HostConfig::default());

    // Configure project with exact path mapping
    host.configure_projects(vec![make_project_config(
        "/project",
        vec![("#imports", vec!["./types/imports.d.ts"])],
    )]);

    // Upsert target file
    upsert_non_sfc(
        &host,
        "/project/types/imports.d.ts",
        "export type Foo = string;",
    );

    // Upsert parent file that imports via the alias
    let _ = upsert_vue(
        &host,
        "/project/src/App.vue",
        "<script setup>\nimport type { Foo } from '#imports'\n</script>\n<template><div/></template>",
    );

    // Resolve the aliased import
    let resolved = host.resolve_import("/project/src/App.vue", "#imports");
    assert_eq!(
        resolved.as_deref(),
        Some("/project/types/imports.d.ts"),
        "exact alias #imports should resolve via project resolver"
    );
}

#[test]
fn configure_projects_wildcard_alias() {
    let host = VerterHost::new_standalone(HostConfig::default());

    host.configure_projects(vec![make_project_config(
        "/project",
        vec![("@/*", vec!["./src/*"])],
    )]);

    let _ = upsert_vue(
        &host,
        "/project/src/components/Child.vue",
        "<script setup>\ndefineProps({ msg: String })\n</script>\n<template><div>{{ msg }}</div></template>",
    );

    let _ = upsert_vue(
        &host,
        "/project/src/App.vue",
        "<script setup>\nimport Child from '@/components/Child.vue'\n</script>\n<template><Child msg=\"hi\" /></template>",
    );

    let resolved = host.resolve_import("/project/src/App.vue", "@/components/Child.vue");
    assert_eq!(
        resolved.as_deref(),
        Some("/project/src/components/Child.vue"),
        "wildcard alias @/* should resolve via project resolver"
    );
}

#[test]
fn configure_projects_multi_project() {
    let host = VerterHost::new_standalone(HostConfig::default());

    host.configure_projects(vec![
        make_project_config("/workspace/app", vec![("@app/*", vec!["./src/*"])]),
        make_project_config("/workspace/lib", vec![("@lib/*", vec!["./src/*"])]),
    ]);

    upsert_non_sfc(
        &host,
        "/workspace/app/src/utils.ts",
        "export const foo = 1;",
    );
    upsert_non_sfc(
        &host,
        "/workspace/lib/src/utils.ts",
        "export const bar = 2;",
    );
    let _ = upsert_vue(
        &host,
        "/workspace/app/src/App.vue",
        "<script setup>\nimport { foo } from '@app/utils'\n</script>\n<template><div/></template>",
    );
    let _ = upsert_vue(
        &host,
        "/workspace/lib/src/Lib.vue",
        "<script setup>\nimport { bar } from '@lib/utils'\n</script>\n<template><div/></template>",
    );

    let app_resolved = host.resolve_import("/workspace/app/src/App.vue", "@app/utils");
    assert_eq!(
        app_resolved.as_deref(),
        Some("/workspace/app/src/utils.ts"),
        "@app/* should resolve to app project"
    );

    let lib_resolved = host.resolve_import("/workspace/lib/src/Lib.vue", "@lib/utils");
    assert_eq!(
        lib_resolved.as_deref(),
        Some("/workspace/lib/src/utils.ts"),
        "@lib/* should resolve to lib project"
    );
}

#[test]
fn set_import_dependencies_overrides_project_resolver() {
    let host = VerterHost::new_standalone(HostConfig::default());

    host.configure_projects(vec![make_project_config(
        "/project",
        vec![("@/*", vec!["./src/*"])],
    )]);

    // Two possible targets
    upsert_non_sfc(&host, "/project/src/utils.ts", "export const a = 1;");
    upsert_non_sfc(&host, "/project/custom/utils.ts", "export const b = 2;");

    let _ = upsert_vue(
        &host,
        "/project/src/App.vue",
        "<script setup>\nimport { b } from '@/utils'\n</script>\n<template><div/></template>",
    );

    // Project resolver would map @/utils → /project/src/utils.ts
    // But structured deps should override to custom/utils.ts
    host.set_import_dependencies(
        "/project/src/App.vue",
        vec![DependencyResolution {
            specifier: "@/utils".to_string(),
            resolved_canonical_id: Some("/project/custom/utils.ts".to_string()),
            possible_canonical_ids: Vec::new(),
        }],
    );

    let resolved = host.resolve_import("/project/src/App.vue", "@/utils");
    assert_eq!(
        resolved.as_deref(),
        Some("/project/custom/utils.ts"),
        "structured deps should override project resolver"
    );
}

#[test]
fn configure_projects_empty_clears() {
    let host = VerterHost::new_standalone(HostConfig::default());

    host.configure_projects(vec![make_project_config(
        "/project",
        vec![("#imports", vec!["./types/imports.d.ts"])],
    )]);

    upsert_non_sfc(
        &host,
        "/project/types/imports.d.ts",
        "export type Foo = string;",
    );
    let _ = upsert_vue(
        &host,
        "/project/src/App.vue",
        "<script setup>\nimport type { Foo } from '#imports'\n</script>\n<template><div/></template>",
    );

    // Should resolve before clearing
    assert!(
        host.resolve_import("/project/src/App.vue", "#imports")
            .is_some(),
        "should resolve before clearing"
    );

    // Clear resolver
    host.configure_projects(vec![]);

    // Should no longer resolve via project resolver
    let resolved = host.resolve_import("/project/src/App.vue", "#imports");
    assert!(
        resolved.is_none(),
        "should not resolve after clearing projects, got: {:?}",
        resolved
    );
}

#[test]
fn configure_projects_fallthrough_unloaded() {
    let host = VerterHost::new_standalone(HostConfig::default());

    host.configure_projects(vec![make_project_config(
        "/project",
        vec![("@/*", vec!["./src/*"])],
    )]);

    // DON'T upsert the target file — it's not loaded
    let _ = upsert_vue(
        &host,
        "/project/src/App.vue",
        "<script setup>\nimport Child from '@/components/Child.vue'\n</script>\n<template><div/></template>",
    );

    // Should gracefully return None (no panic)
    let resolved = host.resolve_import("/project/src/App.vue", "@/components/Child.vue");
    assert!(
        resolved.is_none(),
        "should fall through when resolved file not in host"
    );
}

#[test]
fn cross_file_optimization_with_project_resolver() {
    let host = VerterHost::new_standalone(HostConfig::default());

    host.configure_projects(vec![make_project_config(
        "/project",
        vec![("@/*", vec!["./src/*"])],
    )]);

    let _ = upsert_vue(
        &host,
        "/project/src/components/Child.vue",
        "<script setup>\ndefineProps({ msg: String })\n</script>\n<template><div>{{ msg }}</div></template>",
    );

    let _ = upsert_vue(
        &host,
        "/project/src/App.vue",
        "<script setup>\nimport Child from '@/components/Child.vue'\n</script>\n<template><Child msg=\"hello\" /></template>",
    );

    // Compile both to generate template analysis
    let _ = host
        .get_virtual_file(VirtualQuery {
            raw_id: Some("/project/src/components/Child.vue?vue&type=template".to_string()),
            canonical_id: None,
            node_kind: None,
            compile_profile: CompileProfile::default(),
        })
        .unwrap();
    let _ = host
        .get_virtual_file(VirtualQuery {
            raw_id: Some("/project/src/App.vue?vue&type=template".to_string()),
            canonical_id: None,
            node_kind: None,
            compile_profile: CompileProfile::default(),
        })
        .unwrap();

    let result = host.compute_cross_file_optimizations();
    let child_consts = result
        .const_prop_overrides
        .get("/project/src/components/Child.vue");
    assert!(
        child_consts.is_some(),
        "cross-file optimization should resolve aliased import via project resolver. Overrides: {:?}",
        result.const_prop_overrides
    );
    assert!(child_consts.unwrap().contains("msg"), "msg should be const");
}

// ── Workspace integration tests ──

#[test]
fn new_with_workspace_stores_workspace_ref() {
    let ws = Arc::new(verter_workspace::MemoryWorkspace::new(
        verter_workspace::MemoryOptions::default(),
    ));
    let host = VerterHost::new(HostConfig::default(), ws.clone());

    // Positive: workspace reference is accessible
    let ws_ref = host.workspace();
    assert!(!ws_ref.file_exists("nonexistent.vue"));

    // Inject a file via workspace and verify it's visible
    ws.inject_file("test.vue".to_string(), Arc::from("<template></template>"));
    assert!(ws_ref.file_exists("test.vue"));
}

#[test]
fn new_standalone_creates_host_with_memory_workspace() {
    let host = VerterHost::new_standalone(HostConfig::default());

    // Positive: host is functional
    let ws = host.workspace();
    assert!(!ws.file_exists("anything.vue"));

    // Positive: host can still upsert and compile normally
    let _ = upsert_vue(&host, "App.vue", "<template><div>hi</div></template>");
    let source = host.get_source("App.vue");
    assert!(source.is_some(), "upsert should work on standalone host");
}

#[test]
fn workspace_accessor_returns_same_arc() {
    let ws: Arc<dyn verter_workspace::WorkspaceAccess> = Arc::new(
        verter_workspace::MemoryWorkspace::new(verter_workspace::MemoryOptions::default()),
    );
    let host = VerterHost::new(HostConfig::default(), ws.clone());

    // Positive: workspace() returns the same Arc we passed in
    let ws_ref = host.workspace();
    // Compare trait object pointer identity via data pointer
    let ptr1 = Arc::as_ptr(&ws) as *const () as usize;
    let ptr2 = Arc::as_ptr(&ws_ref) as *const () as usize;
    assert_eq!(ptr1, ptr2, "workspace() should return the same Arc");
}

#[test]
fn resolve_import_transient_uses_exact_resolutions() {
    let ws = Arc::new(verter_workspace::MemoryWorkspace::new(
        verter_workspace::MemoryOptions::default(),
    ));

    // Set up exact resolutions on the workspace
    ws.set_exact_resolutions(
        "/src/App.vue",
        vec![verter_workspace::ExactResolution {
            specifier: "./Child.vue".to_string(),
            phase: verter_session_query::resolution::ResolvePhase::CodegenBlocker,
            kind: verter_session_query::resolution::ResolveRequestKind::EsmImport,
            resolved_canonical_id: Some("/src/Child.vue".to_string()),
            possible_canonical_ids: vec!["/src/Child.vue".to_string()],
        }],
    );

    let host = VerterHost::new(HostConfig::default(), ws);

    // Positive: exact resolution works
    let resolved = host.resolve_import_transient("/src/App.vue", "./Child.vue");
    assert_eq!(
        resolved.as_deref(),
        Some("/src/Child.vue"),
        "should resolve through workspace exact resolutions"
    );

    // Negative: non-existent specifier returns None
    let not_found = host.resolve_import_transient("/src/App.vue", "./Missing.vue");
    assert!(
        not_found.is_none(),
        "should return None for unresolved imports"
    );
}

#[test]
fn ensure_compiled_hydrates_vue_compile_blockers_via_workspace_resolution() {
    let ws = Arc::new(verter_workspace::MemoryWorkspace::new(
        verter_workspace::MemoryOptions::default(),
    ));
    ws.inject_file(
        "/workspace/src/partials/panel.html".to_string(),
        Arc::from("<div>{{ props.msg }}</div>"),
    );
    ws.inject_file(
        "/workspace/src/types.ts".to_string(),
        Arc::from("export interface Props { msg: string }\n"),
    );

    let host = VerterHost::new(HostConfig::default(), ws);
    let _ = upsert_vue(
        &host,
        "/workspace/src/App.vue",
        "<template src=\"@/partials/panel.html\"></template>\n<script setup lang=\"ts\">\nimport type { Props } from '@/types'\nconst props = defineProps<Props>()\n</script>",
    );
    // Host wrapper runs the route-resolution invalidation cascade
    // (ws().set_exact_resolutions, then bump_project_generation_and_evict
    // + the per-canonical route-mutation eviction).
    host.set_exact_resolutions(
        "/workspace/src/App.vue",
        vec![
            verter_workspace::ExactResolution {
                specifier: "@/partials/panel.html".to_string(),
                phase: verter_session_query::resolution::ResolvePhase::CodegenBlocker,
                kind: verter_session_query::resolution::ResolveRequestKind::SfcSrcAttr,
                resolved_canonical_id: Some("/workspace/src/partials/panel.html".to_string()),
                possible_canonical_ids: vec!["/workspace/src/partials/panel.html".to_string()],
            },
            verter_workspace::ExactResolution {
                specifier: "@/types".to_string(),
                phase: verter_session_query::resolution::ResolvePhase::CodegenBlocker,
                kind: verter_session_query::resolution::ResolveRequestKind::TypeImport,
                resolved_canonical_id: Some("/workspace/src/types.ts".to_string()),
                possible_canonical_ids: vec!["/workspace/src/types.ts".to_string()],
            },
        ],
    );

    assert!(
        host.get_source("/workspace/src/partials/panel.html")
            .is_none(),
        "blockers should not be preloaded before compilation",
    );
    assert!(
        host.get_source("/workspace/src/types.ts").is_none(),
        "macro type blockers should not be preloaded before compilation",
    );

    host.ensure_compiled("/workspace/src/App.vue", &CompileProfile::default())
        .expect("external template and macro blockers lower after hydration");
    assert!(
        host.compile_slot_is_warm("/workspace/src/App.vue", &CompileProfile::default()),
        "successful lowering publishes a compile slot",
    );

    assert!(
        host.get_source("/workspace/src/partials/panel.html")
            .is_some(),
        "compile should load external src blockers through workspace resolution",
    );
    assert!(
        host.get_source("/workspace/src/types.ts").is_some(),
        "compile should load macro type blockers through workspace resolution",
    );
}

#[test]
fn resolve_import_transient_returns_none_for_no_resolution() {
    let host = VerterHost::new_standalone(HostConfig::default());

    // Negative: standalone workspace has no resolutions
    let result = host.resolve_import_transient("/src/App.vue", "./anything");
    assert!(
        result.is_none(),
        "standalone workspace should not resolve arbitrary imports"
    );
}

#[test]
fn host_debug_impl_works_with_workspace() {
    let host = VerterHost::new_standalone(HostConfig::default());
    let debug_str = format!("{:?}", host);
    assert!(
        debug_str.contains("VerterHost"),
        "Debug should produce VerterHost output"
    );
    assert!(
        !debug_str.contains("workspace"),
        "Debug should not expose workspace internals"
    );
}

// ── VFS authoritative host runtime tests ──

#[test]
fn set_workspace_swaps_resolution_source() {
    // Start with a standalone host (MemoryWorkspace).
    let host = VerterHost::new_standalone(HostConfig::default());

    // Upsert two files: a parent and a dependency.
    let _ = upsert_vue(
        &host,
        "/src/App.vue",
        "<script setup>\nimport Btn from './Btn.vue'\n</script>\n<template><Btn/></template>",
    );
    let _ = upsert_vue(
        &host,
        "/src/Btn.vue",
        "<template><button>click</button></template>",
    );

    // Build a NEW workspace that has exact resolution wired.
    let new_ws = Arc::new(verter_workspace::MemoryWorkspace::new(
        verter_workspace::MemoryOptions::default(),
    ));
    new_ws.inject_file(
        "/src/App.vue".to_string(),
        Arc::from(
            "<script setup>\nimport Btn from './Btn.vue'\n</script>\n<template><Btn/></template>",
        ),
    );
    new_ws.inject_file(
        "/src/Btn.vue".to_string(),
        Arc::from("<template><button>click</button></template>"),
    );
    // Set exact resolution: ./Btn.vue -> /src/Btn.vue
    new_ws.set_exact_resolutions(
        "/src/App.vue",
        vec![verter_workspace::ExactResolution {
            specifier: "./Btn.vue".to_string(),
            phase: verter_session_query::resolution::ResolvePhase::CodegenBlocker,
            kind: verter_session_query::resolution::ResolveRequestKind::EsmImport,
            resolved_canonical_id: Some("/src/Btn.vue".to_string()),
            possible_canonical_ids: vec![],
        }],
    );

    // Swap the workspace.
    host.set_workspace(new_ws.clone() as Arc<dyn verter_workspace::WorkspaceAccess>);

    // Positive: resolve_import_transient should use the new workspace.
    let result = host.resolve_import_transient("/src/App.vue", "./Btn.vue");
    assert_eq!(
        result.as_deref(),
        Some("/src/Btn.vue"),
        "set_workspace should make the new workspace's exact resolutions available"
    );

    // Negative: the old standalone workspace should no longer be used.
    // (The new workspace doesn't have an arbitrary specifier.)
    let no_result = host.resolve_import_transient("/src/App.vue", "./NotExist.vue");
    assert!(
        no_result.is_none(),
        "specifiers not in the new workspace should not resolve"
    );
}

/// A request snapshot is captured ONCE at request admission and every hot
/// read goes through it, so its handles must be live: a workspace
/// replacement that lands mid-request (which also advances the project
/// generation) has to be visible to the request's NEXT read, or a stale
/// basis would be published as if it were current. This drives the
/// production capture path — a real request-bound host context's snapshot —
/// rather than hand-built atomics.
#[test]
fn request_snapshot_captured_at_admission_observes_a_mid_request_workspace_replacement() {
    use verter_type_engine::resolver_core::fact_validation_port::LiveFactValidation;

    let host = VerterHost::new_standalone(HostConfig::default());
    let store_view = host.resolver_store_view_read().into_owned_view();
    let overlay = Arc::new(crate::resolver_core::CanonicalCompletionOverlay::new());
    let ctx =
        crate::resolver_core::HostResolverContext::<'_, verter_audit::observe::Uncaptured>::new(
            &host,
            &store_view,
            overlay,
        );
    let snapshot = ctx.request_snapshot();
    let generation_before = snapshot.current_project_generation();
    let content_before = snapshot.clocks().live().content;

    // One mid-request mutation of the outside world: a replacement
    // workspace carrying one file, installed through the host's own
    // lifecycle (which also advances the project generation).
    let replacement = Arc::new(verter_workspace::MemoryWorkspace::new(
        verter_workspace::MemoryOptions::default(),
    ));
    replacement.inject_file(
        "/mid/request.ts".to_string(),
        Arc::from("export type Mid = 1;"),
    );
    host.set_workspace(replacement);

    assert!(
        snapshot.current_project_generation() > generation_before,
        "the captured snapshot must observe the project-generation bump the          replacement caused: before {generation_before}, after {}",
        snapshot.current_project_generation(),
    );
    let live = snapshot.clocks().live();
    assert_ne!(
        live.content, content_before,
        "the captured snapshot must read the replacement workspace's content          generation, not the value captured at admission"
    );
    assert_eq!(
        live.workspace_shape,
        snapshot.current_project_generation(),
        "the aggregate clocks' workspace-shape read and the snapshot's own          project-generation read must agree, both being live handles"
    );
}

#[test]
fn configure_projects_syncs_to_workspace() {
    let ws = Arc::new(verter_workspace::MemoryWorkspace::new(
        verter_workspace::MemoryOptions::default(),
    ));
    let host = VerterHost::new(HostConfig::default(), ws.clone());

    // Inject files into the workspace.
    ws.inject_file(
        "/my-project/src/App.vue".to_string(),
        Arc::from(
            "<script setup>\nimport Foo from '@/Foo.vue'\n</script>\n<template><Foo/></template>",
        ),
    );
    ws.inject_file(
        "/my-project/src/Foo.vue".to_string(),
        Arc::from("<template><div>Foo</div></template>"),
    );

    // Configure project with a path alias: @ -> /my-project/src
    let mut project = verter_workspace::ide_project_config(
        "/my-project".to_string(),
        "/my-project".to_string(),
        Some("/my-project/tsconfig.json".to_string()),
    );
    project.compiler_options.paths =
        vec![("@/*".to_string(), vec!["/my-project/src/*".to_string()])];
    host.configure_projects(vec![project]);

    // Positive: workspace should now resolve @/Foo.vue via the synced resolver.
    let result = ws.resolve_import(
        "/my-project/src/App.vue",
        "@/Foo.vue",
        verter_session_query::resolution::ResolutionContext {
            phase: verter_session_query::resolution::ResolvePhase::CodegenBlocker,
            kind: verter_session_query::resolution::ResolveRequestKind::EsmImport,
        },
    );
    assert!(
        result.is_some(),
        "configure_projects should sync resolver to workspace"
    );
    assert_eq!(
        result.unwrap().source_id,
        "/my-project/src/Foo.vue",
        "workspace resolver should resolve @/Foo.vue"
    );

    // Negative: non-matching alias should not resolve.
    let no_result = ws.resolve_import(
        "/my-project/src/App.vue",
        "~/Bar.vue",
        verter_session_query::resolution::ResolutionContext {
            phase: verter_session_query::resolution::ResolvePhase::CodegenBlocker,
            kind: verter_session_query::resolution::ResolveRequestKind::EsmImport,
        },
    );
    assert!(
        no_result.is_none(),
        "non-matching alias should not resolve via workspace"
    );
}

#[test]
fn set_import_dependencies_syncs_exact_resolutions_to_workspace() {
    let ws = Arc::new(verter_workspace::MemoryWorkspace::new(
        verter_workspace::MemoryOptions::default(),
    ));
    let host = VerterHost::new(HostConfig::default(), ws.clone());

    // Upsert the parent file.
    let _ = upsert_vue(
        &host,
        "/src/App.vue",
        "<script setup>\nimport Btn from '@comp/Btn.vue'\n</script>\n<template><Btn/></template>",
    );
    // Upsert the dependency.
    let _ = upsert_vue(
        &host,
        "/src/components/Btn.vue",
        "<template><button/></template>",
    );

    // Set import dependencies (simulating bundler/LSP resolution).
    host.set_import_dependencies(
        "/src/App.vue",
        vec![DependencyResolution {
            specifier: "@comp/Btn.vue".to_string(),
            resolved_canonical_id: Some("/src/components/Btn.vue".to_string()),
            possible_canonical_ids: vec![],
        }],
    );

    // Positive: workspace should now have exact resolution for this specifier.
    let result = ws.resolve_import(
        "/src/App.vue",
        "@comp/Btn.vue",
        verter_session_query::resolution::ResolutionContext {
            phase: verter_session_query::resolution::ResolvePhase::CodegenBlocker,
            kind: verter_session_query::resolution::ResolveRequestKind::EsmImport,
        },
    );
    assert!(
        result.is_some(),
        "set_import_dependencies should sync exact resolutions to workspace"
    );
    assert_eq!(
        result.unwrap().source_id,
        "/src/components/Btn.vue",
        "workspace exact resolution should match the provided dependency"
    );

    // Negative: other specifiers should not resolve.
    let no_result = ws.resolve_import(
        "/src/App.vue",
        "@comp/Other.vue",
        verter_session_query::resolution::ResolutionContext {
            phase: verter_session_query::resolution::ResolvePhase::CodegenBlocker,
            kind: verter_session_query::resolution::ResolveRequestKind::EsmImport,
        },
    );
    assert!(
        no_result.is_none(),
        "specifiers not in set_import_dependencies should not resolve"
    );
}

#[test]
fn workspace_resolution_is_phase_0_primary() {
    let ws = Arc::new(verter_workspace::MemoryWorkspace::new(
        verter_workspace::MemoryOptions::default(),
    ));
    let host = VerterHost::new(HostConfig::default(), ws.clone());

    // Inject files.
    ws.inject_file(
        "/src/App.vue".to_string(),
        Arc::from(
            "<script setup>\nimport T from './types'\n</script>\n<template><div/></template>",
        ),
    );
    ws.inject_file(
        "/src/types.ts".to_string(),
        Arc::from("export type Foo = string;"),
    );

    // Upsert both into the host.
    let _ = upsert_vue(
        &host,
        "/src/App.vue",
        "<script setup>\nimport T from './types'\n</script>\n<template><div/></template>",
    );
    let _ = host
        .upsert(UpsertRequest {
            canonical_id: None,
            input_id: "/src/types.ts".to_string(),
            source: Arc::from("export type Foo = string;"),
            file_language: FileLanguage::script_ts(),
            aliases: Vec::new(),
        })
        .unwrap();

    // Set exact resolution on workspace ONLY (not on host's import_routes).
    ws.set_exact_resolutions(
        "/src/App.vue",
        vec![verter_workspace::ExactResolution {
            specifier: "./types".to_string(),
            phase: verter_session_query::resolution::ResolvePhase::CodegenBlocker,
            kind: verter_session_query::resolution::ResolveRequestKind::EsmImport,
            resolved_canonical_id: Some("/src/types.ts".to_string()),
            possible_canonical_ids: vec![],
        }],
    );

    // Positive: workspace-backed resolution should resolve ./types ->
    // /src/types.ts even though the host's `import_routes` fast path
    // has no entry for it.
    let result = host.resolve_import_transient("/src/App.vue", "./types");
    assert_eq!(
        result.as_deref(),
        Some("/src/types.ts"),
        "workspace-backed resolution should be primary resolution source"
    );

    // Negative: random specifiers still don't resolve.
    let no_result = host.resolve_import_transient("/src/App.vue", "./nonexistent");
    assert!(
        no_result.is_none(),
        "unresolvable specifiers should still return None"
    );
}

#[test]
fn smart_invalidation_reads_workspace_reverse_deps() {
    let ws = Arc::new(verter_workspace::MemoryWorkspace::new(
        verter_workspace::MemoryOptions::default(),
    ));

    // Inject files into the workspace.
    ws.inject_file(
        "/src/types.ts".to_string(),
        Arc::from("export interface Props { name: string }"),
    );
    ws.inject_file(
        "/src/App.vue".to_string(),
        Arc::from("<script setup lang=\"ts\">\nimport type { Props } from './types'\ndefineProps<Props>()\n</script>\n<template><div/></template>"),
    );

    let host = VerterHost::new(HostConfig::default(), ws.clone());

    // Upsert both files.
    let _ = host
        .upsert(UpsertRequest {
            canonical_id: None,
            input_id: "/src/types.ts".to_string(),
            source: Arc::from("export interface Props { name: string }"),
            file_language: FileLanguage::script_ts(),
            aliases: Vec::new(),
        })
        .unwrap();
    let _ = upsert_vue(
        &host,
        "/src/App.vue",
        "<script setup lang=\"ts\">\nimport type { Props } from './types'\ndefineProps<Props>()\n</script>\n<template><div/></template>",
    );

    // Simulate the bundler/LSP resolution flow: after upsert, the caller
    // provides resolved import dependencies. set_import_dependencies now
    // syncs exact resolutions to the workspace.
    host.set_import_dependencies(
        "/src/App.vue",
        vec![DependencyResolution {
            specifier: "./types".to_string(),
            resolved_canonical_id: Some("/src/types.ts".to_string()),
            possible_canonical_ids: vec![],
        }],
    );

    // Positive: workspace should now have /src/App.vue as a reverse dep
    // of /src/types.ts via exact_resolved_deps.
    let rev_deps = ws.reverse_deps_for("/src/types.ts");
    assert!(
        rev_deps.contains(&"/src/App.vue".to_string()),
        "workspace reverse deps should include App.vue after set_import_dependencies (got: {:?})",
        rev_deps,
    );

    // Negative: non-imported files should NOT appear as reverse deps.
    let other_rev = ws.reverse_deps_for("/src/something-else.ts");
    assert!(
        !other_rev.contains(&"/src/App.vue".to_string()),
        "unrelated files should not appear in reverse deps"
    );
}

// ── Scheduler integration tests ──

#[cfg(not(target_arch = "wasm32"))]
mod scheduler_tests {
    use super::*;
    use crate::host_executor::HostSourceData;

    /// Submit to the scheduler and wait for completion (blocks until the
    /// driver thread processes Source→Analysis).
    fn sched_submit_wait(host: &VerterHost, id: &str, src: &str) {
        let handle = host
            .scheduler()
            .submit_request(verter_scheduler::scheduler::Request {
                file_id: id.to_string(),
                target: verter_scheduler::stage::TargetStage::Analysis,
                priority: verter_scheduler::stage::Priority::Interactive,
                source: Some(Arc::from(src)),
                file_language: None,
                request_context: None,
            });
        handle.wait();
    }

    #[test]
    fn scheduler_populated_on_upsert() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let src = r#"<script setup lang="ts">
const count = ref(0)
</script>
<template><div>{{ count }}</div></template>"#;

        let _ = upsert_vue(&host, "/src/App.vue", src);
        sched_submit_wait(&host, "/src/App.vue", src);

        let snap = host.scheduler_source("/src/App.vue");
        assert!(snap.is_some(), "scheduler should have source after upsert");
        let snap = snap.unwrap();
        assert_eq!(&*snap.source, src);
        assert_ne!(snap.whole_hash, [0; 16], "whole_hash should be computed");
    }

    #[test]
    fn scheduler_source_has_parse_data() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let src = "<script setup>\nconst x = 1\n</script>\n<template><div/></template>";
        let _ = upsert_vue(&host, "/src/App.vue", src);
        sched_submit_wait(&host, "/src/App.vue", src);

        let snap = host.scheduler_source("/src/App.vue").unwrap();
        let host_data = snap.downcast_data::<HostSourceData>();
        assert!(
            host_data.is_some(),
            "source snapshot should contain HostSourceData"
        );
        let host_data = host_data.unwrap();
        assert!(
            !host_data.parse.script_analysis.bindings.is_empty(),
            "parse snapshot should have bindings for 'const x = 1'"
        );
    }

    #[test]
    fn scheduler_analysis_populated_on_upsert() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let src = "<script setup>\nconst x = 1\n</script>\n<template><div/></template>";
        let _ = upsert_vue(&host, "/src/App.vue", src);
        sched_submit_wait(&host, "/src/App.vue", src);

        let snap = host.scheduler_analysis("/src/App.vue");
        assert!(
            snap.is_some(),
            "scheduler should have analysis after upsert"
        );
    }

    #[test]
    fn scheduler_source_updates_on_re_upsert() {
        let host = VerterHost::new_standalone(HostConfig::default());

        let src1 = "<template><div>v1</div></template>";
        let _ = upsert_vue(&host, "/src/App.vue", src1);
        sched_submit_wait(&host, "/src/App.vue", src1);
        let snap1 = host.scheduler_source("/src/App.vue").unwrap();
        assert!(snap1.source.contains("v1"));

        let src2 = "<template><div>v2</div></template>";
        let _ = upsert_vue(&host, "/src/App.vue", src2);
        sched_submit_wait(&host, "/src/App.vue", src2);
        let snap2 = host.scheduler_source("/src/App.vue").unwrap();
        assert!(snap2.source.contains("v2"));
        assert!(
            !snap2.source.contains("v1"),
            "old content should be replaced"
        );
    }

    #[test]
    fn scheduler_non_sfc_upsert() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let src = "export interface Props { count: number }";
        let _ = host
            .upsert(UpsertRequest {
                canonical_id: None,
                input_id: "/src/types.ts".to_string(),
                source: Arc::from(src),
                file_language: FileLanguage::script_ts(),
                aliases: Vec::new(),
            })
            .unwrap();
        sched_submit_wait(&host, "/src/types.ts", src);

        let snap = host.scheduler_source("/src/types.ts");
        assert!(snap.is_some(), "non-SFC files should be in scheduler");
    }

    #[test]
    fn scheduler_accessor_returns_scheduler() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let sched = host.scheduler();
        assert!(
            !sched.has_node("/nonexistent"),
            "empty scheduler should have no nodes"
        );
    }

    #[test]
    fn scheduler_analysis_has_real_data() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let src = "<script setup>\nimport { ref } from 'vue'\nconst x = ref(0)\n</script>\n<template><div>{{ x }}</div></template>";
        let _ = upsert_vue(&host, "/src/App.vue", src);
        sched_submit_wait(&host, "/src/App.vue", src);

        // Typed accessor should return real script analysis
        let analysis = host.scheduler_script_analysis("/src/App.vue");
        assert!(analysis.is_some(), "scheduler should have script analysis");
        let analysis = analysis.unwrap();
        assert!(
            !analysis.imports.is_empty(),
            "should have imports (import {{ ref }} from 'vue')"
        );
        assert!(
            analysis.imports[0].source == "vue",
            "first import should be from 'vue'"
        );

        // Export signatures accessor
        let sigs = host.scheduler_export_signatures("/src/App.vue");
        assert!(sigs.is_some(), "scheduler should have export signatures");
    }

    #[test]
    fn scheduler_artifact_has_real_compile_output() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let src = "<script setup>\nconst x = 1\n</script>\n<template><div>{{ x }}</div></template>";
        let _ = upsert_vue(&host, "/src/App.vue", src);
        // Wait for the scheduler driver to process the upsert so the node
        // exists with the correct generation before we compile.
        sched_submit_wait(&host, "/src/App.vue", src);

        // Compile a virtual file — this populates the scheduler artifact.
        let profile = profile_dev();
        let profile_hash = crate::hash::compile_profile_hash(&profile);
        let _ = host.get_virtual_file(crate::VirtualQuery {
            canonical_id: Some("/src/App.vue".to_string()),
            raw_id: None,
            node_kind: Some(crate::VirtualNodeKind::Main),
            compile_profile: profile,
        });

        // The scheduler should now have artifact data with compiled outputs.
        let outputs = host.scheduler_artifact_outputs("/src/App.vue", profile_hash);
        assert!(
            outputs.is_some(),
            "scheduler should have artifact outputs after compile"
        );
        let outputs = outputs.unwrap();
        assert!(
            outputs.contains_key(&crate::VirtualNodeKind::Main),
            "outputs should contain Main virtual node"
        );

        // Diagnostics should also be available.
        let diags = host.scheduler_artifact_diagnostics("/src/App.vue", profile_hash);
        assert!(
            diags.is_some(),
            "scheduler should have artifact diagnostics"
        );
    }

    #[test]
    fn scheduler_shutdown_on_host_drop() {
        // Verify the driver thread exits cleanly when the host is dropped.
        // This tests the Weak lifecycle fix — the driver holds Weak<Scheduler>,
        // so dropping the host (which drops its Arc) allows Drop to run.
        let host = VerterHost::new_standalone(HostConfig::default());
        let src = "<template><div>hello</div></template>";
        let _ = upsert_vue(&host, "/src/App.vue", src);
        sched_submit_wait(&host, "/src/App.vue", src);
        drop(host);
        // If the driver thread leaked, this test would hang or the process
        // would not exit cleanly.
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn immediate_reupsert_then_compile_never_publishes_artifact_for_the_wrong_generation() {
        let host = VerterHost::new_standalone(HostConfig::default());

        // With scheduler as sole parser, upsert waits for scheduler to commit.
        // After upsert returns, scheduler always has the latest version.
        let v1 = "<template><div>v1</div></template>";
        let v2 = "<template><div>v2</div></template>";

        let _ = upsert_vue(&host, "/src/App.vue", v1);

        let _ = upsert_vue(&host, "/src/App.vue", v2);

        let profile = profile_dev();
        let response = host
            .get_virtual_file(crate::VirtualQuery {
                canonical_id: Some("/src/App.vue".to_string()),
                raw_id: None,
                node_kind: Some(crate::VirtualNodeKind::Main),
                compile_profile: profile,
            })
            .unwrap();

        // Host compile should succeed with v2 content
        assert!(response.code.contains("v2"), "host compile should use v2");

        // Scheduler must also have v2 — no split-brain possible with scheduler as sole parser
        let source = host.scheduler_source("/src/App.vue").unwrap();
        assert!(
            source.source.contains("v2"),
            "scheduler must have v2 after upsert returns"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn same_semantic_hash_different_whole_hash_is_handled_by_upsert_fast_path() {
        use verter_semantic::analysis::AnalysisScope;

        // When two sources have the same semantic hash but different whole hash
        // (e.g., inter-block whitespace changes), the host's upsert fast-path
        // returns early without updating the entry.
        let host = VerterHost::new_standalone(HostConfig::default());

        let v1 = "<script setup>\nconst x = 1\n</script>\n<template><div>same</div></template>";
        let v2 = "<script setup>\nconst x = 1\n</script>\n\n\n<template><div>same</div></template>";

        let (p1, _) = crate::parse::parse_vue_snapshot(
            "/src/App.vue",
            v1,
            AnalysisScope::LSP,
            &crate::meta_provenance::MetaProvenance::default(),
        );
        let (p2, _) = crate::parse::parse_vue_snapshot(
            "/src/App.vue",
            v2,
            AnalysisScope::LSP,
            &crate::meta_provenance::MetaProvenance::default(),
        );
        assert_eq!(
            p1.semantic_hash, p2.semantic_hash,
            "precondition: semantic hashes must match"
        );
        assert_ne!(
            p1.whole_hash, p2.whole_hash,
            "precondition: whole hashes must differ"
        );

        let _ = upsert_vue(&host, "/src/App.vue", v1);

        // v2 upsert is a no-op (same semantic hash → fast path returns changed=false)
        let result = upsert_vue(&host, "/src/App.vue", v2);
        assert!(
            !result.changed,
            "upsert should be a no-op for same-semantic-hash sources"
        );
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// Structural types: HostSourceData, HostAnalysisData, scheduler-backed
// per-canonical compile cache (D48: ProfileState / DerivedRawState /
// DependencyState).
// ═══════════════════════════════════════════════════════════════════════════

#[cfg(not(target_arch = "wasm32"))]
mod phase1_structural_tests {
    use super::*;
    use crate::host_executor::{AnalysisArcs, HostAnalysisData, HostSourceData};
    use crate::types::{DependencyState, DerivedRawState, ProfileState};

    #[test]
    fn test_source_data_has_framework_parse() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let _ = upsert_vue(
            &host,
            "/src/App.vue",
            "<template><div>hello</div></template>",
        );

        // Drive the scheduler so it commits SourceSnapshot
        host.scheduler().drive_all();

        let snap = host
            .scheduler_source("/src/App.vue")
            .expect("source should exist");
        let hd = snap
            .downcast_data::<HostSourceData>()
            .expect("should be HostSourceData");
        assert!(
            hd.framework_parse.is_some(),
            "Vue SFC should carry the framework parse artifact"
        );
    }

    #[test]
    fn test_source_data_non_sfc_no_framework_parse() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let _ = host
            .upsert(UpsertRequest {
                canonical_id: None,
                input_id: "/src/types.ts".to_string(),
                source: Arc::from("export interface Foo { bar: string }"),
                file_language: FileLanguage::script_ts(),
                aliases: Vec::new(),
            })
            .unwrap();

        host.scheduler().drive_all();

        let snap = host
            .scheduler_source("/src/types.ts")
            .expect("source should exist");
        let hd = snap
            .downcast_data::<HostSourceData>()
            .expect("should be HostSourceData");
        assert!(
            hd.framework_parse.is_none(),
            "Non-SFC should NOT carry a framework parse artifact"
        );
    }

    #[test]
    fn test_source_data_has_file_kind() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let _ = upsert_vue(&host, "/src/App.vue", "<template><div/></template>");
        let _ = host
            .upsert(UpsertRequest {
                canonical_id: None,
                input_id: "/src/types.ts".to_string(),
                source: Arc::from("export type A = string"),
                file_language: FileLanguage::script_ts(),
                aliases: Vec::new(),
            })
            .unwrap();

        host.scheduler().drive_all();

        let vue_snap = host.scheduler_source("/src/App.vue").unwrap();
        let vue_hd = vue_snap.downcast_data::<HostSourceData>().unwrap();
        assert_eq!(vue_hd.file_language, FileLanguage::vue());

        let ts_snap = host.scheduler_source("/src/types.ts").unwrap();
        let ts_hd = ts_snap.downcast_data::<HostSourceData>().unwrap();
        assert_eq!(ts_hd.file_language, FileLanguage::script_ts());
    }

    #[test]
    fn test_source_data_has_parse_duration() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let _ = upsert_vue(
            &host,
            "/src/App.vue",
            "<template><div>hello</div></template>",
        );
        host.scheduler().drive_all();

        let snap = host.scheduler_source("/src/App.vue").unwrap();
        let hd = snap.downcast_data::<HostSourceData>().unwrap();
        assert!(
            hd.parse_duration_ms >= 0.0,
            "parse_duration_ms should be non-negative"
        );
    }

    #[test]
    fn test_analysis_data_has_arcs() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let _ = upsert_vue(
            &host,
            "/src/App.vue",
            "<template><div>hello</div></template>\n<script setup lang=\"ts\">\nimport { ref } from 'vue'\nconst count = ref(0)\n</script>",
        );
        host.scheduler().drive_all();

        let snap = host
            .scheduler_analysis("/src/App.vue")
            .expect("analysis should exist");
        let hd = snap
            .downcast_data::<HostAnalysisData>()
            .expect("should be HostAnalysisData");

        // Verify arcs are populated
        assert!(
            !hd.arcs.module_references.is_empty(),
            "should have module references for 'vue' import"
        );

        // Verify Arc sharing: clone and check pointer equality
        let arcs_clone = hd.arcs.clone();
        assert!(
            verter_session_query::retention::heap_size::OwnedValue::ptr_eq(
                &hd.arcs.module_references,
                &arcs_clone.module_references
            ),
            "Arc::clone should be pointer-eq (no deep copy)"
        );
        assert!(
            verter_session_query::retention::heap_size::OwnedValue::ptr_eq(
                &hd.arcs.macros,
                &arcs_clone.macros
            ),
            "macros Arc should be pointer-eq"
        );
    }

    #[test]
    fn test_compile_cache_entry_default() {
        let profile = ProfileState::default();
        assert!(profile.compile_slots.is_empty());
        assert!(profile.latest_diagnostics.is_empty());
        assert_eq!(profile.diagnostics_generation, 0);

        let derived = DerivedRawState::default();
        assert!(derived.cached_tsc_extract.is_none());
        assert!(derived.raw_template_analysis().is_none());
        assert!(derived.import_routes.is_empty());
        assert!(!derived.evicted, "new entry should not be evicted");

        let dep = DependencyState::default();
        assert!(dep.dependencies.is_empty());
        assert!(dep.resolved_type_hashes.is_empty());
        assert!(dep.aliases.is_empty());
        assert_eq!(dep.generation, 0);
    }

    #[test]
    fn test_analysis_arcs_from_analysis() {
        // Build a ScriptAnalysisSnapshot with some data
        let sa =
            verter_session_query::analysis::script_snapshot::ScriptAnalysisSnapshot {
                module_references:
                    vec![verter_session_query::analysis::types::AnalyzedModuleReference {
                syntax: verter_session_query::analysis::types::ModuleReferenceSyntax::StaticImport,
                semantics: verter_session_query::analysis::types::ModuleReferenceSemantics::Import,
                is_type_only: false,
                span: verter_span::Span::new(0, 30),
                expr_span: verter_span::Span::new(20, 25),
                raw_text: "'vue'".to_string(),
                literal_specifier: Some("vue".to_string()),
                finite_specifiers: vec![],
                static_prefix: None,
                analyzability:
                    verter_session_query::analysis::types::ModuleReferenceAnalyzability::Exact,
            }],
                ..Default::default()
            };

        let arcs = AnalysisArcs::from_analysis(&sa);
        assert_eq!(arcs.module_references.len(), 1);
        assert_eq!(
            arcs.module_references[0].literal_specifier.as_deref(),
            Some("vue")
        );
        assert!(arcs.macros.is_empty());
        assert!(arcs.macro_type_deps.is_empty());
    }

    #[test]
    fn test_compile_cache_on_host() {
        let host = VerterHost::new_standalone(HostConfig::default());

        // compile_cache (profile-domain) should be accessible and empty
        assert!(
            host.compile_cache().is_empty(),
            "compile_cache should start empty"
        );

        // Insert and verify
        host.compile_cache()
            .insert("/src/App.vue".to_string(), ProfileState::default());
        assert_eq!(host.compile_cache().len(), 1);

        // Verify it's accessible
        let entry = host.compile_cache().get("/src/App.vue");
        assert!(entry.is_some());

        // DerivedRawState (source-content domain) — `evicted` flag lives here.
        host.derived_raw_cache()
            .insert("/src/App.vue".to_string(), DerivedRawState::default());
        let derived = host.derived_raw_cache().get("/src/App.vue");
        assert!(derived.is_some());
        assert!(!derived.unwrap().evicted, "new entry should not be evicted");
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// Upsert populates compile_cache; scheduler is the sole parser
// ═══════════════════════════════════════════════════════════════════════════

#[cfg(not(target_arch = "wasm32"))]
mod upsert_compile_cache_tests {
    use super::*;
    use crate::host_executor::HostSourceData;

    #[test]
    fn test_upsert_single_parse() {
        // Verify scheduler is sole parser — scheduler has committed data after upsert
        let host = VerterHost::new_standalone(HostConfig::default());
        let src = "<template><div>hello</div></template>";
        let _ = upsert_vue(&host, "/src/App.vue", src);

        // Scheduler must have the source
        let snap = host
            .scheduler_source("/src/App.vue")
            .expect("scheduler must have source");
        assert_eq!(snap.source.as_ref(), src);

        // HostSourceData must be populated
        let hd = snap.downcast_data::<HostSourceData>().unwrap();
        assert!(hd.framework_parse.is_some());
        assert_eq!(hd.file_language, FileLanguage::vue());
    }

    #[test]
    fn test_upsert_populates_compile_cache() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let _ = upsert_vue(
            &host,
            "/src/App.vue",
            "<template><div>hello</div></template>",
        );

        // compile_cache must have an entry (D48 split: profile-domain).
        let cc = host.compile_cache().get("/src/App.vue");
        assert!(cc.is_some(), "compile_cache should have entry after upsert");
        // evicted flag lives on DerivedRawState (D48 split).
        assert!(!host.is_canonical_evicted("/src/App.vue"));
        // generation + aliases live on DependencyState (D48 split).
        let dep = host.dependency_cache().get("/src/App.vue").unwrap();
        assert_eq!(dep.generation, 1);
        assert!(dep.aliases.contains("/src/App.vue"));
    }

    #[test]
    fn test_upsert_invalidation_on_semantic_change() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let _ = upsert_vue(&host, "/src/App.vue", "<template><div>v1</div></template>");

        // Manually add a compile slot to verify it gets cleared
        {
            let mut cc = host.compile_cache().get_mut("/src/App.vue").unwrap();
            cc.compile_slots.insert(
                42,
                crate::types::CompileSlotFixture {
                    semantic_hash: [0; 16],
                    content_override_hash: 0,
                    css_hash_override: None,
                    products: crate::types::CompileProducts::Produced {
                        outputs: Default::default(),
                        last_good_outputs: None,
                        tsx: None,
                        template_analysis: None,
                    },
                    diagnostics: Default::default(),
                    last_access_tick: 0,
                    fact_dep_signature:
                        verter_session_query::facts::fact_cache::ReadSetSignature::empty(
                            verter_session_query::facts::policy::FactPolicy::production(),
                        ),
                }
                .into_slot(),
            );
        }

        // Semantic change
        let _ = upsert_vue(&host, "/src/App.vue", "<template><div>v2</div></template>");

        let cc = host.compile_cache().get("/src/App.vue").unwrap();
        assert!(
            cc.compile_slots.is_empty(),
            "compile_slots should be cleared on semantic change"
        );
        // generation lives on DependencyState (D48 split).
        let dep = host.dependency_cache().get("/src/App.vue").unwrap();
        assert_eq!(dep.generation, 2);
    }

    #[test]
    fn test_whitespace_only_change_clears_overrides() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let v1 = "<template lang=\"pug\">div hello</template>";
        let v2 = "<template lang=\"pug\">div hello</template>  \n";
        let first = upsert_vue(&host, "/src/App.vue", v1);
        let request = first.preprocessor_requests[0].clone();
        let _ = host
            .apply_block_overrides(BlockOverrideRequest {
                canonical_id: "/src/App.vue".to_string(),
                compile_profile: CompileProfile::default(),
                overrides: vec![BlockOverrideEntry::supplied_for_test(
                    &request,
                    "<div>hello</div>",
                )],
            })
            .unwrap();

        // Manually add content override
        let _ = upsert_vue(&host, "/src/App.vue", v2);

        // Per plan: whole_hash changed → overrides cleared (byte offsets shifted)
        let stale = host.get_block_content(BlockContentQuery {
            canonical_id: "/src/App.vue".to_string(),
            block_token: request.block_token.to_string(),
            compile_profile: CompileProfile::default(),
            expected_basis_token: Some(request.basis_token.to_string()),
        });
        assert!(matches!(
            stale,
            Err(HostError::BlockContentRefused(BlockContentRefusal::Missing))
        ));
    }

    #[test]
    fn test_upsert_fast_path_no_change() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let src = "<template><div>hello</div></template>";

        let r1 = upsert_vue(&host, "/src/App.vue", src);
        assert!(r1.changed);

        // Same content again — fast path
        let r2 = upsert_vue(&host, "/src/App.vue", src);
        assert!(!r2.changed, "identical content should trigger fast path");
    }

    #[test]
    fn test_upsert_compile_cache_deps_populated() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let src =
            "<script setup>\nimport Foo from './Foo.vue'\n</script>\n<template><Foo/></template>";
        let _ = upsert_vue(&host, "/src/App.vue", src);

        // dependencies live on DependencyState (D48 split).
        let dep = host.dependency_cache().get("/src/App.vue").unwrap();
        assert!(
            !dep.dependencies.is_empty(),
            "dependencies should be populated from parse"
        );
    }

    #[test]
    fn test_evict_is_cheap_flag_flip() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let _ = upsert_vue(
            &host,
            "/src/App.vue",
            "<template><div>hello</div></template>",
        );

        // Verify entry exists and is not evicted (evicted flag on
        // DerivedRawState, D48 split).
        assert!(!host.is_canonical_evicted("/src/App.vue"));

        // Evict
        host.evict("/src/App.vue");

        // ProfileState entry: compile_slots should be cleared.
        let cc = host.compile_cache().get("/src/App.vue").unwrap();
        assert!(
            cc.compile_slots.is_empty(),
            "profile state should be cleared"
        );
        // DerivedRawState entry: evicted flag is set.
        assert!(
            host.is_canonical_evicted("/src/App.vue"),
            "evict should set evicted flag"
        );
        // DependencyState entry: aliases are preserved for reload diffing.
        let dep = host.dependency_cache().get("/src/App.vue").unwrap();
        assert!(
            !dep.aliases.is_empty(),
            "aliases should be preserved for reload"
        );
    }

    #[test]
    fn test_ensure_loaded_cold_load_creates_compile_cache_without_extra_generation() {
        let ws = Arc::new(verter_workspace::MemoryWorkspace::new(
            verter_workspace::MemoryOptions::default(),
        ));
        ws.inject_file(
            "/src/App.vue".to_string(),
            Arc::from("<template><div>hello</div></template>"),
        );
        let host = VerterHost::new(HostConfig::default(), ws);

        assert!(
            host.compile_cache().get("/src/App.vue").is_none(),
            "cold file should start without compile_cache state"
        );

        let loaded = host.ensure_loaded("/src/App.vue");
        assert!(
            loaded,
            "ensure_loaded should succeed for a cold workspace file"
        );

        let snap = host
            .scheduler_source("/src/App.vue")
            .expect("scheduler should have the loaded source");
        assert_eq!(
            snap.generation, 1,
            "cold ensure_loaded should not re-submit identical source and bump generation twice"
        );

        // ProfileState entry materialized; evicted flag lives on
        // DerivedRawState; generation lives on DependencyState (D48 split).
        let _profile = host
            .compile_cache()
            .get("/src/App.vue")
            .expect("ensure_loaded should materialize ProfileState entry");
        assert!(
            !host.is_canonical_evicted("/src/App.vue"),
            "cold ensure_loaded should leave the entry visible"
        );
        let dep = host
            .dependency_cache()
            .get("/src/App.vue")
            .expect("ensure_loaded should materialize DependencyState entry");
        assert_eq!(
            dep.generation, snap.generation,
            "DependencyState generation should track the committed scheduler generation"
        );
    }

    #[test]
    fn test_upsert_fast_path_is_a_true_no_op_after_scheduler_only_load() {
        // R1 / R2 — byte-identical re-upsert after a scheduler-only cold
        // load is a true cache-state no-op. A regression that
        // materialised `DependencyState` on the fast path (writing
        // `generation = snap.generation`) would break this invariant.
        //
        // The new contract: scheduler-only loads do not create
        // `DependencyState`; byte-identical re-upserts do not create it
        // either. Callers that need `DependencyState` must use the full
        // upsert flow (a structural change) or call `ensure_loaded`,
        // which goes through `integrate_scheduler_snapshot`.
        use verter_scheduler::job::CompletionState;

        let ws = Arc::new(verter_workspace::MemoryWorkspace::new(
            verter_workspace::MemoryOptions::default(),
        ));
        let src = "<template><div>hello</div></template>";
        ws.inject_file("/src/App.vue".to_string(), Arc::from(src));
        let host = VerterHost::new(HostConfig::default(), ws);

        let handle = host
            .scheduler()
            .submit_request(verter_scheduler::scheduler::Request {
                file_id: "/src/App.vue".to_string(),
                target: verter_scheduler::stage::TargetStage::Analysis,
                priority: verter_scheduler::stage::Priority::Interactive,
                source: None,
                file_language: None,
                request_context: None,
            });

        assert!(
            matches!(handle.wait(), CompletionState::Ready(_)),
            "scheduler-only cold load should succeed"
        );
        assert!(
            host.compile_cache().get("/src/App.vue").is_none(),
            "scheduler-only load does not create compile_cache state"
        );
        assert!(
            host.dependency_cache().get("/src/App.vue").is_none(),
            "scheduler-only load does not create dependency_cache state"
        );

        let epoch_before = host.store_view_epoch();
        let result = host
            .upsert(UpsertRequest {
                canonical_id: Some("/src/App.vue".to_string()),
                input_id: "/src/App.vue".to_string(),
                source: Arc::from(src),
                file_language: FileLanguage::vue(),
                aliases: Vec::new(),
            })
            .expect("byte-identical upsert should succeed");
        assert!(
            !result.changed,
            "byte-identical upsert after scheduler-only load remains a no-op"
        );

        // R1: byte-identical re-upsert MUST NOT bump store_view_epoch.
        assert_eq!(
            host.store_view_epoch(),
            epoch_before,
            "R1: byte-identical re-upsert must not bump store_view_epoch"
        );
        // R1: byte-identical re-upsert MUST NOT materialise
        // DependencyState when none existed pre-call. A regression that
        // created the entry with `dep.generation = snap.generation` on
        // the fast path would fail this assertion — the final-state
        // contract leaves the entry absent.
        assert!(
            host.dependency_cache().get("/src/App.vue").is_none(),
            "R1: byte-identical re-upsert MUST NOT materialise DependencyState"
        );
    }

    #[test]
    fn test_ensure_loaded_after_evict_reloads_workspace_source() {
        let ws = Arc::new(verter_workspace::MemoryWorkspace::new(
            verter_workspace::MemoryOptions::default(),
        ));
        let host = VerterHost::new(HostConfig::default(), ws.clone());
        let v1 = "<template><div>v1</div></template>";
        let v2 = "<template><div>v2</div></template>";

        ws.inject_file("/src/App.vue".to_string(), Arc::from(v1));
        assert!(host.ensure_loaded("/src/App.vue"));
        assert!(
            host.get_source("/src/App.vue").unwrap().contains("v1"),
            "initial load should reflect workspace v1"
        );

        host.evict("/src/App.vue");
        ws.inject_file("/src/App.vue".to_string(), Arc::from(v2));

        let loaded = host.ensure_loaded("/src/App.vue");
        assert!(loaded, "ensure_loaded should succeed after evict");
        assert!(
            host.get_source("/src/App.vue").unwrap().contains("v2"),
            "ensure_loaded after evict must reload the latest workspace content"
        );

        // evicted flag lives on DerivedRawState (D48 split).
        assert!(
            !host.is_canonical_evicted("/src/App.vue"),
            "ensure_loaded should clear evicted flag"
        );
    }

    /// Callers that race to reload one evicted file share one reload: each
    /// sees the file loaded as soon as its call returns `true`, every call
    /// returns `true`, and the scheduler is moved off the pre-eviction
    /// snapshot once, so no caller's reset supersedes another caller's load
    /// in flight or discards a load another caller already integrated.
    #[test]
    fn racing_ensure_loaded_after_evict_share_one_reload() {
        const CALLERS: usize = 8;
        const ROUNDS: usize = 4;
        let ws = Arc::new(verter_workspace::MemoryWorkspace::new(
            verter_workspace::MemoryOptions::default(),
        ));
        let host = VerterHost::new(HostConfig::default(), ws.clone());
        let canonical = "/src/App.vue";
        ws.inject_file(
            canonical.to_string(),
            Arc::from("<template><div>v1</div></template>"),
        );
        assert!(host.ensure_loaded(canonical));
        let generation = || {
            host.registered_source_revision_token(canonical)
                .expect("a loaded file has a registered revision")
                .source_version
                .generation
        };

        // One caller's reload is the baseline a racing reload must match.
        let before = generation();
        host.evict(canonical);
        assert!(host.ensure_loaded(canonical));
        let single_caller_advance = generation() - before;

        for round in 0..ROUNDS {
            let before = generation();
            host.evict(canonical);
            let barrier = std::sync::Barrier::new(CALLERS);
            let outcomes: Vec<(bool, bool)> = std::thread::scope(|scope| {
                let callers: Vec<_> = (0..CALLERS)
                    .map(|_| {
                        scope.spawn(|| {
                            barrier.wait();
                            let loaded = host.ensure_loaded(canonical);
                            (
                                loaded,
                                host.registered_source_whole_hash(canonical).is_some(),
                            )
                        })
                    })
                    .collect();
                callers
                    .into_iter()
                    .map(|caller| caller.join().expect("a reloading caller must not panic"))
                    .collect()
            });
            assert!(
                outcomes.iter().all(|(loaded, _)| *loaded),
                "round {round}: every racing caller reloads the evicted file: {outcomes:?}"
            );
            assert!(
                outcomes.iter().all(|(_, registered)| *registered),
                "round {round}: a caller that returned loaded sees the file registered: \
                 {outcomes:?}"
            );
            assert_eq!(
                generation() - before,
                single_caller_advance,
                "round {round}: racing callers reload one eviction as one caller does"
            );
        }
    }

    /// An eviction that lands while a reload is in flight wins: the reload
    /// it interrupts never leaves the pre-eviction content behind, and the
    /// next reload serves the content current after that eviction.
    #[test]
    fn an_eviction_during_a_reload_leaves_no_stale_content() {
        /// Runs its action once, at the first yield point a drive offers:
        /// between a reload's submission and its wait.
        #[derive(Default)]
        struct AtFirstYield(parking_lot::Mutex<Option<Box<dyn FnOnce() + Send>>>);
        impl std::fmt::Debug for AtFirstYield {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("AtFirstYield")
            }
        }
        impl crate::cooperative_scheduler::CooperativeYield for AtFirstYield {
            fn yield_to_runtime(&self) -> crate::cooperative_scheduler::YieldDecision {
                if let Some(action) = self.0.lock().take() {
                    action();
                }
                crate::cooperative_scheduler::YieldDecision::Continue
            }
        }

        let ws = Arc::new(verter_workspace::MemoryWorkspace::new(
            verter_workspace::MemoryOptions::default(),
        ));
        let at_yield = Arc::new(AtFirstYield::default());
        let host = Arc::new(VerterHost::new(
            HostConfig {
                cooperative_yield: Some(at_yield.clone()),
                ..HostConfig::default()
            },
            ws.clone(),
        ));
        let canonical = "/src/App.vue";
        ws.inject_file(
            canonical.to_string(),
            Arc::from("<template><div>v1</div></template>"),
        );
        assert!(host.ensure_loaded(canonical));
        host.evict(canonical);
        ws.inject_file(
            canonical.to_string(),
            Arc::from("<template><div>v2</div></template>"),
        );

        // The reload submits and its load commits the v2 content; then,
        // before the reload integrates that load, the second eviction lands.
        {
            let host = Arc::downgrade(&host);
            let ws = ws.clone();
            *at_yield.0.lock() = Some(Box::new(move || {
                let host = host.upgrade().expect("the host outlives its reload");
                let committed = std::time::Instant::now();
                while !host.scheduler.try_get_analysis(canonical).is_some()
                    || !host
                        .scheduler
                        .try_get_source(canonical)
                        .is_some_and(|snapshot| snapshot.source.contains("v2"))
                {
                    assert!(
                        committed.elapsed() < std::time::Duration::from_secs(30),
                        "the reload's load never committed"
                    );
                    std::thread::yield_now();
                }
                ws.inject_file(
                    canonical.to_string(),
                    Arc::from("<template><div>v3</div></template>"),
                );
                host.evict(canonical);
            }));
        }
        let interrupted = host.ensure_loaded(canonical);
        assert!(
            at_yield.0.lock().is_none(),
            "the eviction landed during the reload"
        );
        if interrupted {
            assert!(
                host.get_source(canonical)
                    .is_none_or(|source| !source.contains("v2")),
                "a reload interrupted by an eviction never serves the pre-eviction content"
            );
        }

        assert!(
            host.ensure_loaded(canonical),
            "the file reloads after the eviction"
        );
        let source = host
            .get_source(canonical)
            .expect("the reloaded file has a source");
        assert!(
            source.contains("v3"),
            "the reload after an eviction serves the content current after it: {source}"
        );
    }

    /// A reload whose file is evicted again after its load commits, but
    /// before it integrates, writes nothing of that load: the file keeps the
    /// dependencies it had, and the next reload integrates the content
    /// current after the eviction.
    #[test]
    fn a_reload_evicted_before_it_integrates_writes_nothing() {
        let ws = Arc::new(verter_workspace::MemoryWorkspace::new(
            verter_workspace::MemoryOptions::default(),
        ));
        let host = Arc::new(VerterHost::new(HostConfig::default(), ws.clone()));
        let canonical = "/src/App.ts";
        ws.inject_file(
            canonical.to_string(),
            Arc::from(
                "import { a } from './a'
export const x = a
",
            ),
        );
        assert!(host.ensure_loaded(canonical));
        let depends_on = |stem: &str| {
            host.dependency_cache()
                .get(canonical)
                .is_some_and(|state| state.dependencies.iter().any(|dep| dep.contains(stem)))
        };
        assert!(
            depends_on("/src/a"),
            "precondition: the first load records its import"
        );

        host.evict(canonical);
        ws.inject_file(
            canonical.to_string(),
            Arc::from(
                "import { b } from './b'
export const x = b
",
            ),
        );
        {
            let host = Arc::clone(&host);
            crate::host_lifecycle::integrate_test_hooks::arm_after_snapshot_capture(move || {
                host.evict(canonical)
            });
        }
        assert!(
            !host.ensure_loaded(canonical),
            "a reload evicted again before it integrates is not loaded"
        );
        assert!(
            !depends_on("/src/b"),
            "a reload evicted again before it integrates records nothing of its load"
        );

        assert!(
            host.ensure_loaded(canonical),
            "the next reload loads the file"
        );
        assert!(
            depends_on("/src/b"),
            "the next reload integrates the content current after the eviction"
        );
    }

    /// A reload that fails leaves the file reloadable: once its content is
    /// back, a retry loads it.
    #[test]
    fn a_retry_after_a_failed_reload_loads_the_current_content() {
        let ws = Arc::new(verter_workspace::MemoryWorkspace::new(
            verter_workspace::MemoryOptions::default(),
        ));
        let host = VerterHost::new(HostConfig::default(), ws.clone());
        let canonical = "/src/App.vue";
        ws.inject_file(
            canonical.to_string(),
            Arc::from("<template><div>v1</div></template>"),
        );
        assert!(host.ensure_loaded(canonical));
        host.evict(canonical);
        ws.remove_file(canonical);
        assert!(
            !host.ensure_loaded(canonical),
            "a file the workspace no longer holds does not reload"
        );

        ws.inject_file(
            canonical.to_string(),
            Arc::from("<template><div>v2</div></template>"),
        );
        assert!(host.ensure_loaded(canonical), "the retry reloads the file");
        let source = host
            .get_source(canonical)
            .expect("the reloaded file has a source");
        assert!(
            source.contains("v2"),
            "the retry serves the current content: {source}"
        );
    }

    #[test]
    fn test_resolve_import_returns_none_for_evicted_parent() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let _ = upsert_vue(&host, "/src/Child.vue", "<template><div/></template>");
        let _ = upsert_vue(
            &host,
            "/src/App.vue",
            "<script setup>\nimport Child from './Child.vue'\n</script>\n<template><Child/></template>",
        );

        assert_eq!(
            host.resolve_import("/src/App.vue", "./Child.vue")
                .as_deref(),
            Some("/src/Child.vue")
        );

        host.evict("/src/App.vue");

        assert!(
            host.resolve_import("/src/App.vue", "./Child.vue").is_none(),
            "evicted files should be invisible to resolve_import"
        );
    }

    #[test]
    fn test_close_full_cleanup() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let _ = upsert_vue(&host, "/src/A.vue", "<template><div>a</div></template>");
        let _ = upsert_vue(&host, "/src/B.vue", "<template><div>b</div></template>");

        assert_eq!(host.compile_cache().len(), 2);

        host.close();

        assert!(
            host.compile_cache().is_empty(),
            "compile_cache should be empty after close"
        );
        assert!(crate::shared::read_lock(&host.alias_to_canonical).is_empty());
        // Workspace-authoritative reverse-dep graph (Commit-3): close()
        // fires notify_delete for every tracked file, clearing EdgeStore.
        let resource = host.workspace().resource_snapshot();
        assert_eq!(resource.edge_file_count, 0);
        assert_eq!(resource.reverse_dep_bucket_count, 0);
    }

    #[test]
    fn test_block_override_does_not_leak_into_raw_source() {
        // P1 invariant: applying a block override for profile A must NOT change
        // what get_source() returns (raw, profileless).
        let host = VerterHost::new_standalone(HostConfig::default());
        let sfc = "<template lang=\"pug\">\ndiv hello\n</template>\n<script setup>\nconst x = 1\n</script>";
        let update = upsert_vue(&host, "/src/App.vue", sfc);

        let raw_before = host.get_source("/src/App.vue").unwrap();

        let _ = host
            .apply_block_overrides(BlockOverrideRequest {
                canonical_id: "/src/App.vue".to_string(),
                compile_profile: CompileProfile::default(),
                overrides: vec![BlockOverrideEntry::supplied_for_test(
                    &update.preprocessor_requests[0],
                    "<div>hello</div>",
                )],
            })
            .unwrap();

        let raw_after = host.get_source("/src/App.vue").unwrap();
        assert_eq!(
            raw_before.as_ref(),
            raw_after.as_ref(),
            "get_source must return raw (unchanged) source after block override"
        );
        assert!(
            raw_after.contains("lang=\"pug\""),
            "raw source must still contain pug lang"
        );
    }

    // ── §4.3 Commit-2 host-level tests (sub-a) ──

    /// §4.3 #1 (F1.2): After Comp.vue upsert importing `./types`, the
    /// workspace's reverse-dep graph reports Comp.vue for the unresolved
    /// stem `/src/types.ts` (via .ts strip).
    #[test]
    fn host_workspace_records_stem_for_unresolved_relative_import() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let _ = upsert_vue(
            &host,
            "/src/Comp.vue",
            "<script setup lang=\"ts\">import { Foo } from './types'</script>\n<template /></template>",
        );
        let owners = host.workspace().reverse_deps_for("/src/types.ts");
        assert!(
            owners.contains(&"/src/Comp.vue".to_string()),
            "workspace reverse-dep graph must include Comp.vue for /src/types.ts (got {owners:?})"
        );
    }

    /// §4.3 #3 (F6): Trigger a load through `ensure_loaded`. Workspace
    /// reflects deps after integrate_scheduler_snapshot.
    #[test]
    fn host_ensure_loaded_records_workspace_reverse_dep_via_scheduler_snapshot() {
        let host = VerterHost::new_standalone(HostConfig::default());
        // Prime an ambient ScriptModuleReference style upsert so the file
        // actually has an unresolved relative.
        let _ = upsert_vue(
            &host,
            "/src/A.vue",
            "<script setup lang=\"ts\">import { Foo } from './types'</script>\n<template /></template>",
        );
        // ensure_loaded shouldn't change the result; it's the same file.
        let _ = host.ensure_loaded("/src/A.vue");
        let owners = host.workspace().reverse_deps_for("/src/types.ts");
        assert!(
            owners.contains(&"/src/A.vue".to_string()),
            "ensure_loaded path must populate workspace reverse-dep graph (got {owners:?})"
        );
    }

    /// R1 / R2 — byte-identical re-upsert is a true no-op. It does NOT
    /// re-write workspace edges. A workspace swap that drops edges is
    /// recovered via a STRUCTURAL re-upsert (`source` differs from
    /// cached), not via a byte-identical one.
    ///
    /// A regression that called `record_parsed_edges` on the fast path
    /// would let a byte-identical re-upsert re-populate a fresh
    /// workspace; that would violate R1 (cache mutation as a side
    /// effect of "source unchanged") and R2 ("`upsert` means the
    /// source changed").
    ///
    /// Final-state contract (this test): a structural re-upsert
    /// repopulates the fresh workspace; a byte-identical re-upsert
    /// does NOT. The fresh workspace stays empty until the source
    /// actually changes.
    #[test]
    fn structural_re_upsert_repopulates_fresh_workspace_edges() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let src_a = "<script setup lang=\"ts\">import { Foo } from './types'</script>\n<template /></template>";
        let _ = upsert_vue(&host, "/src/Comp.vue", src_a);
        // Confirm initial workspace has the edge.
        assert!(host
            .workspace()
            .reverse_deps_for("/src/types.ts")
            .contains(&"/src/Comp.vue".to_string()));

        // Swap to a FRESH workspace (clears workspace edges; compile cache
        // and scheduler state preserved).
        let fresh = Arc::new(verter_workspace::MemoryWorkspace::new(
            verter_workspace::MemoryOptions::default(),
        ));
        crate::host_construction::configure_workspace_test_projects(fresh.as_ref());
        host.set_workspace(fresh.clone());
        assert!(
            fresh.reverse_deps_for("/src/types.ts").is_empty(),
            "fresh workspace must start with no edges"
        );
        // R1 discrimination: byte-identical re-upsert is a no-op. The
        // fresh workspace must STAY empty.
        let _ = upsert_vue(&host, "/src/Comp.vue", src_a);
        assert!(
            fresh.reverse_deps_for("/src/types.ts").is_empty(),
            "R1: byte-identical re-upsert MUST NOT re-write workspace edges. \
             A fast path that called record_parsed_edges would fail this \
             assertion."
        );

        // A STRUCTURAL re-upsert (different source) flows through the
        // full upsert path, which re-applies workspace edges.
        let src_b = "<script setup lang=\"ts\">import { Foo, Bar } from './types'</script>\n<template /></template>";
        let _ = upsert_vue(&host, "/src/Comp.vue", src_b);
        assert!(
            fresh
                .reverse_deps_for("/src/types.ts")
                .contains(&"/src/Comp.vue".to_string()),
            "Structural re-upsert MUST re-write workspace edges via the \
             full upsert path (R2 — the source actually changed)."
        );
    }

    /// `set_workspace` re-applies `HostConfig::resolve_extensions` to
    /// the new workspace so a truly-unknown extension `.custom` (not in
    /// `probe_extensions()`) still strips to its stem for edge-resolution.
    ///
    /// **Discriminating contract**: if `set_workspace` doesn't re-apply
    /// `HostConfig::resolve_extensions`, the fresh workspace uses default
    /// probe extensions only; `.custom` is not stripped;
    /// `reverse_deps_for("/src/x.custom")` returns empty.
    ///
    /// The trigger is a STRUCTURAL re-upsert (different source),
    /// because R1 makes byte-identical re-upsert a no-op that does not
    /// flow edges into the new workspace.
    #[test]
    fn host_set_workspace_swap_preserves_configured_extensions() {
        let mut config = HostConfig::default();
        // Add `.custom` to the host's extension list.
        config.resolve_extensions.push(".custom".to_string());

        let ws_a = Arc::new(verter_workspace::MemoryWorkspace::new(
            verter_workspace::MemoryOptions::default(),
        ));
        let host = VerterHost::new(config, ws_a);

        let src_a =
            "<script setup lang=\"ts\">import { Foo } from './x'</script>\n<template /></template>";
        let _ = upsert_vue(&host, "/src/Comp.vue", src_a);

        // Swap to a fresh workspace.
        let ws_b = Arc::new(verter_workspace::MemoryWorkspace::new(
            verter_workspace::MemoryOptions::default(),
        ));
        crate::host_construction::configure_workspace_test_projects(ws_b.as_ref());
        host.set_workspace(ws_b.clone());

        // Structural re-upsert (different source) — runs the full
        // upsert path which re-writes edges into ws_b.
        let src_b = "<script setup lang=\"ts\">import { Foo, Bar } from './x'</script>\n<template /></template>";
        let _ = upsert_vue(&host, "/src/Comp.vue", src_b);

        // `.custom` extension stripping requires set_workspace to re-apply
        // HostConfig::resolve_extensions to ws_b.
        let owners = ws_b.reverse_deps_for("/src/x.custom");
        assert!(
            owners.contains(&"/src/Comp.vue".to_string()),
            "set_workspace must re-apply HostConfig::resolve_extensions so .custom strips to stem; got {owners:?}",
        );
    }

    /// §4.3 #15a (R5 / F14): SFC with both `import { foo } from './x'`
    /// AND `import type { Bar } from './x'`. Calling
    /// `build_parsed_edges_from_analysis` directly produces TWO
    /// `ParsedEdge::Relative` entries with the same specifier `./x` but
    /// different kinds (EsmImport, TypeImport).
    /// **Pre-R5 producer dedupe (specifier-only) fails** because the
    /// second occurrence is silently dropped.
    #[test]
    fn build_parsed_edges_emits_distinct_kinds_for_same_specifier() {
        use verter_session_query::resolution::ResolveRequestKind;
        use verter_workspace::ParsedEdge;

        let imports = vec![
            verter_session_query::analysis::types::AnalyzedImport {
                owner: verter_type_expr::TopLevelOwnerId::instance(0),
                source: "./x".to_string(),
                is_type_only: false,
                bindings: Vec::new(),
                span: verter_span::Span::default(),
                resolved_canonical_id: None,
            },
            verter_session_query::analysis::types::AnalyzedImport {
                owner: verter_type_expr::TopLevelOwnerId::instance(0),
                source: "./x".to_string(),
                is_type_only: true,
                bindings: Vec::new(),
                span: verter_span::Span::default(),
                resolved_canonical_id: None,
            },
        ];
        let edges =
            VerterHost::build_parsed_edges_from_analysis("/src/Comp.vue", &[], &imports, &[]);
        // Filter to relative edges only.
        let relatives: Vec<&ParsedEdge> = edges
            .iter()
            .filter(|e| matches!(e, ParsedEdge::Relative { .. }))
            .collect();
        assert_eq!(
            relatives.len(),
            2,
            "must emit TWO ParsedEdge::Relative for ./x with distinct kinds; got {relatives:?}"
        );
        let mut kinds: Vec<ResolveRequestKind> = relatives
            .iter()
            .map(|e| match e {
                ParsedEdge::Relative { kind, .. } => *kind,
                _ => unreachable!(),
            })
            .collect();
        kinds.sort_by_key(|k| format!("{:?}", k));
        assert!(kinds.contains(&ResolveRequestKind::EsmImport));
        assert!(kinds.contains(&ResolveRequestKind::TypeImport));
    }

    /// Pre-load route flow invariant.
    /// (a) `set_import_dependencies` populates `cc.import_routes` BEFORE
    /// the file is upserted (creates cc stub).
    /// (b) Trigger `ensure_loaded` via type resolution — this loads the
    /// source through the scheduler and calls `integrate_scheduler_snapshot`.
    /// (c) Workspace reverse-dep graph reports the bundler-resolved target.
    /// (d) `cc.import_routes` is preserved (host source-of-truth).
    /// Regression guard: a prior implementation cleared `cc.import_routes`
    /// inside `integrate_scheduler_snapshot`, destroying bundler pre-load
    /// state. The host remains the source-of-truth for import routes.
    #[test]
    fn ensure_loaded_preserves_preloaded_import_routes_and_workspace_exact_edges() {
        let host = VerterHost::new_standalone(HostConfig::default());

        // Inject the source into the workspace BEFORE the bundler "pre-loads"
        // the route. The bundler's flow is: (a) bundler resolves the import,
        // (b) bundler calls set_import_dependencies *before* the source is
        // loaded into the host, (c) host loads source and integrates.
        //
        // For a bundler hand-off to work, the source has to actually be
        // accessible to the scheduler when ensure_loaded runs. We register a
        // MemoryWorkspace overlay so the WorkspaceSourceLoader can read the
        // file content during the load.
        // Host wrapper runs the artifact-only canonical eviction alongside
        // the workspace overlay write.
        host.notify_upsert(
            "/lib/types.ts",
            std::sync::Arc::from("export interface Foo {}"),
        );
        // Also inject the resolved target.
        host.notify_upsert("/lib/aliased.ts", std::sync::Arc::from("export {}"));

        // (a) Pre-load: bundler informs the host about a route resolution
        // BEFORE the source has been seen.
        host.set_import_dependencies(
            "/lib/types.ts",
            vec![DependencyResolution {
                specifier: "./alias".to_string(),
                resolved_canonical_id: Some("/lib/aliased.ts".to_string()),
                possible_canonical_ids: Vec::new(),
            }],
        );

        // (b) ensure_loaded triggers integrate_scheduler_snapshot.
        let loaded = host.ensure_loaded("/lib/types.ts");
        assert!(loaded, "ensure_loaded must succeed");

        // (c) Workspace reflects bundler-injected exact resolution.
        let owners = host.workspace().reverse_deps_for("/lib/aliased.ts");
        assert!(
            owners.contains(&"/lib/types.ts".to_string()),
            "workspace exact-resolution edge must survive integrate (R7 fix); got {owners:?}"
        );

        // (d) import_routes is preserved (host source-of-truth).
        // import_routes lives on DerivedRawState (D48 split).
        let cc = host
            .derived_raw_cache()
            .get("/lib/types.ts")
            .expect("derived_raw_cache entry");
        assert!(
            cc.import_routes.contains_key("./alias"),
            "DerivedRawState.import_routes must be preserved across integrate; got: {:?}",
            cc.import_routes.keys().collect::<Vec<_>>()
        );
    }

    // ── §4.3 Commit-3 host-level tests (sub-a) ──

    /// §4.3 #2 (F5/F18): Comp.vue parses with `./types` (stem present).
    /// Then `set_import_dependencies` resolves it. Stem axis no longer
    /// reports Comp.vue for the previous stem; canonical axis now
    /// reports for the resolved target.
    #[test]
    fn host_set_import_dependencies_dampens_stale_unresolved_stems() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let _ = upsert_vue(
            &host,
            "/src/Comp.vue",
            "<script setup lang=\"ts\">import { Foo } from './types'</script>\n<template /></template>",
        );
        // Stem present (matches via .ts strip).
        assert!(host
            .workspace()
            .reverse_deps_for("/src/types.ts")
            .contains(&"/src/Comp.vue".to_string()));

        // Bundler resolves the import.
        host.set_import_dependencies(
            "/src/Comp.vue",
            vec![DependencyResolution {
                specifier: "./types".to_string(),
                resolved_canonical_id: Some("/lib/types.ts".to_string()),
                possible_canonical_ids: Vec::new(),
            }],
        );

        // Stem dampened.
        assert!(
            !host
                .workspace()
                .reverse_deps_for("/src/types.ts")
                .contains(&"/src/Comp.vue".to_string()),
            "stem must be dampened after bundler resolution"
        );
        // Canonical axis populated.
        assert!(host
            .workspace()
            .reverse_deps_for("/lib/types.ts")
            .contains(&"/src/Comp.vue".to_string()));
    }

    /// §4.3 #5 (F1.6, F9): Transitive macro chain
    /// `Comp.vue → ./types → ./shared`. After compile,
    /// `reverse_deps_for("/src/shared.ts")` returns Comp.vue.
    /// Mutating shared.ts increments Comp.vue's diagnostics generation.
    /// **Pre-§2.14 fails** — sync_transitive_macro_type_dependencies was
    /// gated on `cc.dependencies` union equality and did not always
    /// publish the semantic-axis edge.
    #[test]
    fn host_transitive_macro_chain_invalidates_via_semantic_axis() {
        let host = VerterHost::new_standalone(HostConfig::default());

        // Set up chain: Comp.vue → ./types → ./shared
        let comp_src = "<script setup lang=\"ts\">import type { Foo } from './types'\ndefineProps<Foo>()</script>\n<template /></template>";
        let types_src =
            "import type { Shared } from './shared'\nexport interface Foo { x: Shared }";
        let shared_src = "export interface Shared { v: number }";

        // Host wrapper notify_upsert path.
        host.notify_upsert("/src/types.ts", std::sync::Arc::from(types_src));
        host.notify_upsert("/src/shared.ts", std::sync::Arc::from(shared_src));

        let _ = upsert_vue(&host, "/src/Comp.vue", comp_src);

        // Drive a compile-path query so transitive deps are populated.
        let _ = host.list_virtual_nodes("/src/Comp.vue");

        // Manually exercise sync_transitive_macro_type_dependencies via
        // a compile request, then check the workspace semantic-axis.
        let transitive: std::collections::BTreeSet<String> =
            std::iter::once("/src/shared.ts".to_string()).collect();
        host.sync_transitive_macro_type_dependencies("/src/Comp.vue", &transitive);

        let owners = host.workspace().reverse_deps_for("/src/shared.ts");
        assert!(
            owners.contains(&"/src/Comp.vue".to_string()),
            "workspace semantic-axis must report Comp.vue for /src/shared.ts (got {owners:?})"
        );
    }

    /// §4.3 #6 (F15): After test #5's setup, mutate types.ts to no longer
    /// reference shared.ts. Recompile Comp.vue (re-fire transitive walk
    /// with empty set). Assert workspace no longer reports Comp.vue for
    /// /src/shared.ts. **Pre-fix the semantic axis is stale because the
    /// legacy mirror gated on cc.dependencies union.**
    #[test]
    fn host_transitive_dep_removal_clears_stale_semantic_axis() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let _ = upsert_vue(&host, "/src/Comp.vue", "<template><div /></template>");

        // Initial transitive set.
        let initial: std::collections::BTreeSet<String> =
            std::iter::once("/src/shared.ts".to_string()).collect();
        host.sync_transitive_macro_type_dependencies("/src/Comp.vue", &initial);
        assert!(host
            .workspace()
            .reverse_deps_for("/src/shared.ts")
            .contains(&"/src/Comp.vue".to_string()));

        // Empty transitive set (mutation removed shared.ts reference).
        let empty: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        host.sync_transitive_macro_type_dependencies("/src/Comp.vue", &empty);

        let owners = host.workspace().reverse_deps_for("/src/shared.ts");
        assert!(
            !owners.contains(&"/src/Comp.vue".to_string()),
            "stale semantic-axis edge must be cleared (got {owners:?})"
        );
    }

    /// §4.3 #7 (F15): After #5, mutate Comp.vue to import shared directly.
    /// Recompile. Assert reverse-dep still reports Comp.vue (now via
    /// parsed_resolved instead of semantic_transitive). The owner stays
    /// in the canonical bucket via the dep-class union.
    #[test]
    fn host_transitive_to_direct_promotion_keeps_owner_in_axis() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let _ = upsert_vue(&host, "/src/Comp.vue", "<template><div /></template>");

        // Transitive first.
        let transitive: std::collections::BTreeSet<String> =
            std::iter::once("/src/shared.ts".to_string()).collect();
        host.sync_transitive_macro_type_dependencies("/src/Comp.vue", &transitive);
        assert!(host
            .workspace()
            .reverse_deps_for("/src/shared.ts")
            .contains(&"/src/Comp.vue".to_string()));

        // Promote to direct: re-upsert Comp.vue with a direct import.
        let _ = upsert_vue(
            &host,
            "/src/Comp.vue",
            "<script setup lang=\"ts\">import { Shared } from './shared'</script>\n<template /></template>",
        );

        // Owner still in axis (via parsed_resolved/parsed_unresolved stem).
        let owners = host.workspace().reverse_deps_for("/src/shared.ts");
        assert!(
            owners.contains(&"/src/Comp.vue".to_string()),
            "owner must stay in canonical axis after promotion to direct (got {owners:?})"
        );
    }

    /// §4.3 #8 (F1, surgical removal): Three files A, B import X; C imports
    /// Y. Remove A. Workspace reverse-dep graph still reports B for X and
    /// C for Y; only A's edges are cleared.
    #[test]
    fn host_remove_file_clears_dependents_without_touching_unrelated_buckets() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let _ = upsert_vue(
            &host,
            "/src/A.vue",
            "<script setup lang=\"ts\">import { X } from './x'</script>\n<template /></template>",
        );
        let _ = upsert_vue(
            &host,
            "/src/B.vue",
            "<script setup lang=\"ts\">import { X } from './x'</script>\n<template /></template>",
        );
        let _ = upsert_vue(
            &host,
            "/src/C.vue",
            "<script setup lang=\"ts\">import { Y } from './y'</script>\n<template /></template>",
        );
        // /src/x.ts strips to /src/x → stem axis hit.
        assert_eq!(
            host.workspace()
                .reverse_deps_for("/src/x.ts")
                .into_iter()
                .filter(|o| o == "/src/A.vue" || o == "/src/B.vue")
                .count(),
            2
        );
        host.remove("/src/A.vue");
        let x_owners = host.workspace().reverse_deps_for("/src/x.ts");
        assert!(
            !x_owners.contains(&"/src/A.vue".to_string()),
            "A removed; X bucket must not report A (got {x_owners:?})"
        );
        assert!(
            x_owners.contains(&"/src/B.vue".to_string()),
            "B still depends on X (got {x_owners:?})"
        );
        let y_owners = host.workspace().reverse_deps_for("/src/y.ts");
        assert!(
            y_owners.contains(&"/src/C.vue".to_string()),
            "C's dependency on Y must be untouched (got {y_owners:?})"
        );
    }

    /// §4.3 #9 (F4): `import type { X } from './lib'` records stem
    /// `/src/lib`. `lib.d.mts` arrives. `reverse_deps_for("/src/lib.d.mts")`
    /// strips `.d.mts` → `/src/lib` → finds the importer.
    #[test]
    fn host_d_mts_dep_arrival_invalidates_importer() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let _ = upsert_vue(
            &host,
            "/src/Comp.vue",
            "<script setup lang=\"ts\">import type { X } from './lib'</script>\n<template /></template>",
        );
        // .d.mts is in probe_extensions; stem strip succeeds.
        let owners = host.workspace().reverse_deps_for("/src/lib.d.mts");
        assert!(
            owners.contains(&"/src/Comp.vue".to_string()),
            ".d.mts dep arrival must invalidate importer via stem strip (got {owners:?})"
        );
    }

    /// §4.3 #10 (F3): `import './Child'` (Vue importer) records stem
    /// `/src/Child`. `Child.vue` arrives. `reverse_deps_for("/src/Child.vue")`
    /// strips `.vue` → `/src/Child` → finds the importer.
    #[test]
    fn host_vue_dep_arrival_invalidates_importer() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let _ = upsert_vue(
            &host,
            "/src/Comp.vue",
            "<script setup lang=\"ts\">import './Child'</script>\n<template /></template>",
        );
        let owners = host.workspace().reverse_deps_for("/src/Child.vue");
        assert!(
            owners.contains(&"/src/Comp.vue".to_string()),
            ".vue dep arrival must invalidate importer via stem strip (got {owners:?})"
        );
    }

    /// §4.3 #11 (regression guard for F12): SFC `<script src="./logic.ts"
    /// lang="ts">`. Workspace records canonical via syntactic resolution
    /// (parser pre-resolves `./logic.ts` to `/src/logic.ts`).
    #[test]
    fn host_workspace_records_canonical_for_external_src() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let _ = upsert_vue(
            &host,
            "/src/Comp.vue",
            "<script src=\"./logic.ts\" lang=\"ts\"></script>\n<template><div /></template>",
        );
        let owners = host.workspace().reverse_deps_for("/src/logic.ts");
        assert!(
            owners.contains(&"/src/Comp.vue".to_string()),
            "ExternalSrc must populate canonical axis via syntactic pre-resolution (got {owners:?})"
        );
    }

    /// §4.3 #12 (F1.5): Register ambient lib. Bare-name resolver fires for
    /// Comp.vue, recording ambient dep. Re-upsert Comp.vue. Assert
    /// `reverse_deps_for(virtual_id)` STILL returns Comp.vue.
    /// **Pre-fix this FAILS on main** because ambient deps lived in
    /// lazily_resolved_deps (cleared by record_parsed_edges).
    #[test]
    fn host_ambient_dep_survives_parse_reupsert() {
        let host = VerterHost::new_standalone(HostConfig::default());
        // Directly invoke the workspace's record_ambient_dependency to
        // simulate the bare-name resolver hit.
        let virtual_id = "ambient:/Cabc/lib.es5.d.ts";
        host.workspace()
            .record_ambient_dependency("/src/Comp.vue", virtual_id);
        // Confirm initial edge.
        assert!(host
            .workspace()
            .reverse_deps_for(virtual_id)
            .contains(&"/src/Comp.vue".to_string()));
        // Re-upsert Comp.vue (parse re-record fires).
        let _ = upsert_vue(&host, "/src/Comp.vue", "<template><div>v2</div></template>");
        // Ambient edge must SURVIVE.
        let owners = host.workspace().reverse_deps_for(virtual_id);
        assert!(
            owners.contains(&"/src/Comp.vue".to_string()),
            "F1.5: ambient dep must survive parse re-record (got {owners:?})"
        );
    }

    /// §4.3 #14 (F16): Comp.vue parsed with specifier `./types`. Then
    /// `set_import_dependencies` passes specifier `./types/` (trailing
    /// slash). Stem dampened identically to no-trailing-slash variant.
    #[test]
    fn host_specifier_normalization_for_stem_dampening() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let _ = upsert_vue(
            &host,
            "/src/Comp.vue",
            "<script setup lang=\"ts\">import { Foo } from './types'</script>\n<template /></template>",
        );
        assert!(host
            .workspace()
            .reverse_deps_for("/src/types.ts")
            .contains(&"/src/Comp.vue".to_string()));
        // Bundler passes trailing-slash variant.
        host.set_import_dependencies(
            "/src/Comp.vue",
            vec![DependencyResolution {
                specifier: "./types/".to_string(),
                resolved_canonical_id: Some("/lib/types.ts".to_string()),
                possible_canonical_ids: Vec::new(),
            }],
        );
        // Stem dampened (F16: normalize_relative_specifier trims trailing /).
        assert!(
            !host
                .workspace()
                .reverse_deps_for("/src/types.ts")
                .contains(&"/src/Comp.vue".to_string()),
            "trailing-slash specifier must dampen stem (F16 fix)"
        );
    }

    /// §4.3 #15 (F18): Comp.vue parsed with `./types` (stem present) →
    /// bundler `set_import_dependencies` resolves it (stem dampened,
    /// canonical present) → bundler called WITHOUT `./types` → assert
    /// stem RESTORED to active.
    /// **Pre-R4 active-stem model fails** because R3 destroyed
    /// parsed-unresolved on first bundler resolution.
    #[test]
    fn host_bundler_resolution_removal_restores_stem() {
        let host = VerterHost::new_standalone(HostConfig::default());
        let _ = upsert_vue(
            &host,
            "/src/Comp.vue",
            "<script setup lang=\"ts\">import { Foo } from './types'</script>\n<template /></template>",
        );
        // Stem present.
        assert!(host
            .workspace()
            .reverse_deps_for("/src/types.ts")
            .contains(&"/src/Comp.vue".to_string()));

        // Bundler resolves it.
        host.set_import_dependencies(
            "/src/Comp.vue",
            vec![DependencyResolution {
                specifier: "./types".to_string(),
                resolved_canonical_id: Some("/lib/types.ts".to_string()),
                possible_canonical_ids: Vec::new(),
            }],
        );
        assert!(!host
            .workspace()
            .reverse_deps_for("/src/types.ts")
            .contains(&"/src/Comp.vue".to_string()));

        // Bundler called with empty resolutions (config change).
        host.set_import_dependencies("/src/Comp.vue", vec![]);

        // Stem RESTORED to active (F18 active-stem model).
        let owners = host.workspace().reverse_deps_for("/src/types.ts");
        assert!(
            owners.contains(&"/src/Comp.vue".to_string()),
            "F18: stem must be RESTORED after bundler removes resolution (got {owners:?})"
        );
    }
}
