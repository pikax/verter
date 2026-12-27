//! Other files come only from the caller, and calls share nothing.

use super::support::{assert_lines, original, Files, Texts};
use std::sync::{Arc, Mutex};
use verter_embed::{
    analyze, AnalyzeError, ComponentAnalysis, ComponentInput, ComponentTarget, FileAccess, NoFiles,
    RequestOutcome,
};

const APP: &str = r#"<script setup lang="ts">
import type { CardProps } from './types'
import Child from './Child.vue'
import Aliased from '@/widgets/Aliased.vue'
import { Packed } from 'widgets'
import Lost from './Lost.vue'
defineProps<CardProps>()
</script>
<template><Child/><Aliased/><Packed/><Lost/></template>
"#;

/// None of these paths exists on the machine that runs the test.
fn project(root: &'static str) -> Files {
    let at = |path: &str| -> &'static str { format!("{root}{path}").leak() };
    Files::new([
        (
            at("tsconfig.json"),
            r#"{ "extends": "./base.json", "include": ["src/**/*"] }"#,
        ),
        (
            at("base.json"),
            r#"{ "compilerOptions": { "baseUrl": ".", "paths": { "@/*": ["src/*"] } } }"#,
        ),
        (
            at("src/types.ts"),
            "import type { Size } from './size'\nexport interface CardProps { title: string; size?: Size }\n",
        ),
        (at("src/size.ts"), "export type Size = 'small' | 'large'\n"),
        (
            at("src/Child.vue"),
            "<script setup>defineProps(['a'])</script>",
        ),
        (at("src/widgets/Aliased.vue"), "<template><p/></template>"),
        (
            at("node_modules/widgets/package.json"),
            r#"{ "name": "widgets", "types": "./index.d.ts" }"#,
        ),
        (
            at("node_modules/widgets/index.d.ts"),
            "export declare const Packed: import('vue').DefineComponent<{}>\n",
        ),
    ])
}

fn run(path: &str, files: &Files) -> ComponentAnalysis {
    analyze(&ComponentInput::new(path, APP), files.clone()).expect("analysis")
}

#[test]
fn a_project_that_is_nowhere_on_disk_is_analysed_from_supplied_files() {
    for (root, path) in [
        ("", "src/App.vue"),
        ("/no/such/place/", "/no/such/place/src/App.vue"),
        ("c:/no/such/", "C:\\no\\such\\src\\App.vue"),
    ] {
        let files = project(root);
        let analysis = run(path, &files);
        let texts = Texts {
            path: &analysis.path,
            source: APP,
            files: &files,
        };
        assert_eq!(analysis.path, format!("{root}src/App.vue"));
        assert_lines(
            &texts.surface(&analysis),
            "
        name App @ -
        prop title!: string @ title
        prop size?: Size @ size
        ",
        );
        let title = original(analysis.surface.props[0].declaration.clone());
        assert_eq!(title.path, format!("{root}src/types.ts"));
        assert!(analysis.surface.complete);
        assert_lines(
            &texts.usages(&analysis),
            &format!(
                "
        <Child> import Import Child @ Child from ./Child.vue = {root}src/Child.vue
        <Aliased> import Import Aliased @ Aliased from @/widgets/Aliased.vue = {root}src/widgets/Aliased.vue
        <Packed> import Import Packed @ Packed~ from widgets = {root}node_modules/widgets/index.d.ts
        <Lost> import Import Lost @ Lost from ./Lost.vue = -
        "
            ),
        );

        let outcome = |path: &str| {
            analysis
                .requested_files
                .iter()
                .find(|file| file.path == format!("{root}{path}"))
                .map(|file| file.outcome)
        };
        for found in [
            "tsconfig.json",
            "base.json",
            "src/types.ts",
            "src/Child.vue",
        ] {
            assert_eq!(outcome(found), Some(RequestOutcome::Found), "{found}");
        }
        assert_eq!(outcome("src/Lost.vue"), Some(RequestOutcome::NotFound));
        assert!(
            analysis
                .requested_files
                .windows(2)
                .all(|w| w[0].path < w[1].path),
            "each path is listed once, in order"
        );
    }
}

/// The project a component belongs to is the one an editor chooses: the first
/// that covers it, looking through the references of the nearest configuration
/// and then in the directories above, unless a configuration ends the search.
/// Each configuration here gives `@` a directory of its own.
#[test]
fn the_configuration_that_owns_a_component_is_the_one_an_editor_chooses() {
    let app = "<script setup lang=\"ts\">\nimport Child from '@/Child.vue'\n</script>\n<template><Child/></template>";
    let child = "<template><p/></template>";
    let config = |members: &str, directory: &str, more: &str| {
        format!(
            r#"{{ {members}, "compilerOptions": {{ "paths": {{ "@/*": ["./{directory}/*"] }}{more} }} }}"#
        )
        .leak() as &'static str
    };
    let ends = r#", "disableSolutionSearching": true"#;
    let (nearest, script) = ("/app/src/tsconfig.json", "/app/src/jsconfig.json");
    let covers = config(r#""include": ["*"]"#, "near", "");
    let covers_other = config(r#""include": ["*"]"#, "referenced", "");
    // It refers back to the one that refers to it.
    let refers_back = config(
        r#""include": ["*"], "references": [{ "path": "./tsconfig.json" }]"#,
        "referenced",
        "",
    );
    for (beside, expected) in [
        (vec![(nearest, covers)], "src/near"),
        (
            vec![(nearest, config(r#""files": ["a.ts"]"#, "near", ""))],
            "above",
        ),
        (
            vec![(nearest, config(r#""files": ["a.ts"]"#, "near", ends))],
            "src/near",
        ),
        (
            vec![
                (
                    nearest,
                    r#"{ "files": [], "references": [{ "path": "./tsconfig.app.json" }] }"#,
                ),
                ("/app/src/tsconfig.app.json", refers_back),
            ],
            "src/referenced",
        ),
        (vec![(script, covers)], "src/near"),
        (vec![(nearest, covers), (script, covers_other)], "src/near"),
    ] {
        let mut files = vec![
            (
                "/app/tsconfig.json",
                config(r#""include": ["src"]"#, "above", ""),
            ),
            ("/app/above/Child.vue", child),
            ("/app/src/near/Child.vue", child),
            ("/app/src/referenced/Child.vue", child),
        ];
        files.extend(&beside);
        let input = ComponentInput::new("/app/src/App.vue", app);
        let analysis = analyze(&input, Files::new(files)).expect("analysis");
        let found = match &analysis.usages[0].target {
            ComponentTarget::Import { path, .. } => path.as_deref(),
            other => panic!("{other:?}"),
        };
        let expected = format!("/app/{expected}/Child.vue");
        assert_eq!(found, Some(&*expected), "{beside:?}");
    }
}

#[test]
fn nothing_above_the_root_is_asked_for() {
    let files = project("/no/such/place/");
    let input = ComponentInput::new("/no/such/place/src/App.vue", APP).with_root("/no/such/place");
    let analysis = analyze(&input, files).expect("analysis");
    assert!(analysis.surface.complete);
    for file in &analysis.requested_files {
        assert!(file.path.starts_with("/no/such/place/"), "{}", file.path);
    }
}

#[test]
fn a_type_that_cannot_be_found_leaves_the_surface_incomplete() {
    let missing = analyze(&ComponentInput::new("src/App.vue", APP), NoFiles).expect("analysis");
    assert!(!missing.surface.complete);
    assert_eq!(missing.usages.len(), 4);

    let files = project("").with_bytes("src/types.ts", b"export interface CardProps { \xff }");
    let unreadable = run("src/App.vue", &files);
    assert!(!unreadable.surface.complete);
    let types = unreadable
        .requested_files
        .iter()
        .find(|file| file.path == "src/types.ts")
        .expect("requested");
    assert_eq!(types.outcome, RequestOutcome::NotUtf8);
}

/// Keeps the path of every read, in order.
struct Recorded(Files, Mutex<Vec<String>>);

impl FileAccess for Recorded {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        self.1.lock().expect("lock").push(path.to_owned());
        self.0.read_file(path)
    }
}

#[test]
fn every_read_is_listed_and_no_path_is_read_twice() {
    let files = Arc::new(Recorded(project(""), Mutex::default()));
    let input = ComponentInput::new("src/App.vue", APP);
    let analysis = analyze(&input, Arc::clone(&files)).expect("analysis");
    let mut reads = files.1.lock().expect("lock").clone();
    reads.sort();
    let listed: Vec<_> = analysis
        .requested_files
        .into_iter()
        .map(|f| f.path)
        .collect();
    assert_eq!(reads, listed);
}

/// Two versions of one path, analysed at the same time from several threads,
/// give exactly what each gives alone.
#[test]
fn concurrent_analyses_of_one_path_do_not_affect_each_other() {
    let files = project("");
    let other = APP
        .replace("Lost", "Gone")
        .replace("<CardProps>", "<{ only: 1 }>");
    let sources = [APP, other.as_str()];
    let analysis = |source: &str| {
        analyze(&ComponentInput::new("src/App.vue", source), files.clone()).expect("analysis")
    };
    let expected = sources.map(analysis);
    assert_ne!(expected[0], expected[1]);

    std::thread::scope(|scope| {
        for turn in 0..4 {
            let (analysis, expected) = (&analysis, &expected);
            scope.spawn(move || {
                let which = turn % 2;
                assert_eq!(analysis(sources[which]), expected[which]);
            });
        }
    });
}

#[test]
fn an_input_that_is_no_component_is_refused() {
    let refuse = |path: &str, source: &[u8]| {
        analyze(&ComponentInput::new(path, source), NoFiles).expect_err("refused")
    };
    assert_eq!(
        refuse("a.vue", b"<p>\xff"),
        AnalyzeError::NotUtf8 { offset: 3 }
    );
    assert!(matches!(
        refuse("a.ts", b""),
        AnalyzeError::UnsupportedFile { .. }
    ));
    assert!(matches!(
        refuse("../../..", b""),
        AnalyzeError::InvalidPath { .. } | AnalyzeError::UnsupportedFile { .. }
    ));
}
