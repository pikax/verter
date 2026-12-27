//! Virtual documents, the way between them and their components, and the files
//! a TypeScript program over them needs.

use super::support::{assert_lines, is_generated, original, Files};
use verter_embed::{
    component_of_virtual_file, virtual_document, virtual_project, virtual_projects, AnalyzeError,
    ByteRange, ComponentInput, ConstructKind, FileAccess, Location, NoFiles, Origin,
    RequestOutcome, ScriptKind, StandsFor, VirtualDocument, VirtualProject,
};

const CARD: &str = r#"<script setup lang="ts">
import Row from './Row.vue'
const label = '😀é'
let count = 0
</script>
<template>
  <Row :max-size="count" :label @pick-one="count++" v-slot="{ cell }">😀 {{ label }} {{ cell }}</Row>
  <input v-model="count">
  <p v-if="count > 1">{{ label.length }}</p>
</template>
<style>p { width: v-bind(count) }</style>
"#;

/// A component that declares every part of its surface.
pub(super) const FORM: &str = r#"<script setup lang="ts" generic="Item extends string">
import { ref } from 'vue'
const props = defineProps<{ title: string; pick?: Item }>()
const emit = defineEmits<{ save: [id: number] }>()
const slots = defineSlots<{ footer(props: { total: number }): unknown }>()
const open = defineModel<boolean>('open')
const field = ref<HTMLInputElement>()
const focus = () => field.value?.focus()
defineExpose({ focus })
</script>
<template>
  <input ref="field" @input="emit('save', 1)"><slot name="footer" :total="title.length" />
</template>
"#;

fn document(path: &str, source: &str) -> VirtualDocument {
    virtual_document(&ComponentInput::new(path, source)).expect("a document")
}

/// The range of the first `text` after the first `after`.
fn find(source: &str, after: &str, text: &str) -> ByteRange {
    let from = source.find(after).expect("the text before") + after.len();
    let start = from + source[from..].find(text).expect("the text");
    ByteRange::new(start, start + text.len())
}

#[test]
fn segments_cover_the_document_and_exact_ones_copy_the_source() {
    for source in [CARD.to_owned(), CARD.replace('\n', "\r\n")] {
        let card = document("src/Card.vue", &source);
        assert!(card.complete, "{:?}", card.diagnostics);
        let mut end = 0;
        for segment in &card.segments {
            assert_eq!(segment.generated.start, end, "a gap or an overlap");
            assert!(!segment.generated.is_empty());
            end = segment.generated.end;
            let generated = segment.generated.slice(&card.text);
            match segment.original {
                Some(original) if original.exact => {
                    assert_eq!(generated, original.range.slice(&source));
                }
                Some(original) => assert!(!original.range.is_empty(), "{generated:?}"),
                None => {}
            }
        }
        assert_eq!(end, card.text.len());

        // The script is there word for word.
        for line in ["const label = '😀é'", "let count = 0"] {
            let written = find(&source, "", line);
            let found = card.to_generated(written);
            assert!(!found.is_empty(), "{line} is lost");
            assert!(found
                .iter()
                .all(|found| found.exact && found.range.slice(&card.text) == line));
        }
    }
}

#[test]
fn every_origin_is_told_apart() {
    let card = document("src/Card.vue", CARD);
    let origins = |after: &str, text: &str| {
        let written = find(CARD, after, text);
        let mut origins: Vec<Origin> = card
            .segments
            .iter()
            .filter_map(|segment| segment.original)
            .filter(|original| {
                original.range.start <= written.start && written.end <= original.range.end
            })
            .map(|original| original.origin)
            .collect();
        origins.dedup();
        origins
    };
    for (after, text, origin) in [
        ("let ", "count", Origin::Script),
        ("<template>\n  <", "Row", Origin::ComponentTag),
        ("<Row :", "max-size", Origin::PropBinding),
        ("max-size=\"", "count", Origin::PropBinding),
        ("@", "pick-one", Origin::EventHandler),
        ("@pick-one=\"", "count", Origin::EventHandler),
        ("v-slot=\"", "{ cell }", Origin::Slot),
        ("{{ ", "label", Origin::TemplateExpression),
        ("v-if=\"", "count", Origin::Directive),
        ("v-model=\"", "count", Origin::Directive),
    ] {
        assert_eq!(origins(after, text), [origin], "{after}{text}");
    }
}

#[test]
fn ranges_map_both_ways_and_synthetic_text_maps_nowhere() {
    let card = document("src/Card.vue", CARD);

    // An identifier of a template expression comes back to where it started.
    let label = find(CARD, "😀 {{ ", "label");
    let generated = card.to_generated(label);
    assert!(!generated.is_empty());
    for found in &generated {
        assert_eq!(found.range.slice(&card.text), "label");
        let back = original(card.to_original(found.range));
        assert_eq!((back.range, back.exact), (label, true));
    }

    // So does every other copied piece of the component.
    for segment in &card.segments {
        let Some(copied) = segment.original.filter(|copied| copied.exact) else {
            continue;
        };
        let back = original(card.to_original(segment.generated));
        assert_eq!(back.range, copied.range);
        assert!(card
            .to_generated(copied.range)
            .iter()
            .any(|found| found.range == segment.generated));
    }

    // `v-model` reads and writes what is written once.
    let typed = find(CARD, "v-model=\"", "count");
    assert!(card.to_generated(typed).len() > 1);

    // A rewritten name stands for the whole name, wherever it is asked at.
    let size = find(CARD, "", "max-size");
    let name = card.to_generated(size);
    assert!(!name.is_empty());
    for found in name.iter().filter(|found| !found.exact) {
        let inside = ByteRange::new(found.range.start + 1, found.range.start + 2);
        assert_eq!(original(card.to_original(inside)).range, size);
    }

    for segment in card.segments.iter().filter(|s| s.original.is_none()) {
        assert!(is_generated(card.to_original(segment.generated)));
        let start = segment.generated.start;
        let within = ByteRange::new(start, start + 1);
        assert!(is_generated(card.to_original(within)));
    }
    assert_eq!(card.to_generated(find(CARD, "", "</template>")), []);
    // No code is generated for a style, `v-bind()` included.
    assert_eq!(card.to_generated(find(CARD, "v-bind(", "count")), []);
    let past = card.text.len() + 1;
    assert_eq!(card.to_original(ByteRange::new(past, past + 4)), None);
}

#[test]
fn utf16_offsets_convert_exactly_around_wide_characters() {
    let card = document("src/Card.vue", CARD);
    for (text, offsets) in [
        (CARD, verter_embed::Utf16Offsets::new(CARD)),
        (card.text.as_str(), card.offsets()),
    ] {
        assert!(text.contains('😀'));
        let units = |text: &str| text.encode_utf16().count();
        for (at, character) in text.char_indices() {
            let utf16 = units(&text[..at]);
            assert_eq!(offsets.to_utf16(at), Some(utf16));
            assert_eq!(offsets.to_byte(utf16), Some(at));
            for inside in at + 1..at + character.len_utf8() {
                assert_eq!(offsets.to_utf16(inside), None);
            }
            if character.len_utf16() == 2 {
                assert_eq!(offsets.to_byte(utf16 + 1), None);
            }
        }
        assert_eq!(offsets.to_utf16(text.len()), Some(units(text)));
        assert_eq!(offsets.to_byte(units(text) + 1), None);
    }
}

#[test]
fn a_document_is_named_and_typed_after_the_script() {
    for (script, kind, name) in [
        ("<script lang=\"ts\">", ScriptKind::Ts, "src/Card.vue.ts"),
        ("<script lang=\"tsx\">", ScriptKind::Tsx, "src/Card.vue.tsx"),
        ("<script>", ScriptKind::Js, "src/Card.vue.js"),
        ("<script lang=\"jsx\">", ScriptKind::Jsx, "src/Card.vue.jsx"),
    ] {
        let card = document(
            "src/Card.vue",
            &format!("{script}export default {{}}</script>"),
        );
        assert_eq!((card.script_kind, card.file_name.as_str()), (kind, name));
        assert_eq!(
            component_of_virtual_file(name).as_deref(),
            Some("src/Card.vue")
        );
    }
    for name in ["src/Card.vue", "src/card.ts", "src/Card.vue.css"] {
        assert_eq!(component_of_virtual_file(name), None, "{name}");
    }
}

#[test]
fn a_component_that_cannot_be_read_whole_says_so() {
    let source = "<script setup lang=\"ts\">\nconst = 1\n</script>\n<template>{{ a }}</template>";
    let broken = document("src/Broken.vue", source);
    assert!(!broken.complete);
    assert!(!broken.diagnostics.is_empty());
    let covered: usize = broken
        .segments
        .iter()
        .map(|s| s.generated.slice(&broken.text).len())
        .sum();
    assert_eq!(covered, broken.text.len());

    let refused = virtual_document(&ComponentInput::new("src/a.ts", "let a"));
    assert!(matches!(refused, Err(AnalyzeError::UnsupportedFile { .. })));
}

/// A project whose packages are links into a store, as pnpm installs them, and
/// that has a link to a directory of its own.
struct Store(Files);

impl Store {
    fn new() -> Self {
        Self::configured("{}", "{}")
    }

    /// With the configuration `config` for the project, which may extend `base`.
    fn configured(config: &str, base: &str) -> Self {
        Self(Files::new([
            ("/app/Row.vue", "<script setup lang=\"ts\">import type { Size } from 'sizes'\ndefineProps<{ size: Size }>()</script>"),
            ("/app/util.ts", "export * from 'sizes'\n"),
            ("/app/tsconfig.json", config),
            ("/app/base.json", base),
            ("/store/sizes@1/node_modules/sizes/package.json", r#"{ "name": "sizes", "types": "./index.d.ts" }"#),
            ("/store/sizes@1/node_modules/sizes/index.d.ts", "import { Unit } from 'units'\nexport type Size = [number, Unit]\n"),
            ("/store/sizes@1/node_modules/units/package.json", r#"{ "name": "units", "types": "./index.d.ts" }"#),
            ("/store/sizes@1/node_modules/units/index.d.ts", "export type Unit = 'px' | 'em'\n"),
            ("/shared/x.ts", "import 'sizes'\n"),
        ]))
    }
}

impl FileAccess for Store {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        let real = self.real_path(path);
        self.0.read_file(real.as_deref().unwrap_or(path))
    }

    fn real_path(&self, path: &str) -> Option<String> {
        [
            (
                "/app/node_modules/sizes/",
                "/store/sizes@1/node_modules/sizes/",
            ),
            ("/app/linked/", "/shared/"),
        ]
        .iter()
        .find_map(|(link, stored)| Some(format!("{stored}{}", path.strip_prefix(link)?)))
    }
}

fn imports(project: &VirtualProject) -> Vec<String> {
    let mut lines = Vec::new();
    for import in &project.imports {
        // What a component's document imports from Vue is the compiler's affair.
        if import.specifier.starts_with("vue") {
            continue;
        }
        let target = import.target.as_ref().map_or("-".to_owned(), |target| {
            let package = if target.package { " (package)" } else { "" };
            format!("{}{package}", target.file_name)
        });
        lines.push(format!(
            "{} {} -> {target}",
            import.importer, import.specifier
        ));
    }
    lines
}

#[test]
fn a_project_holds_every_file_its_imports_reach_under_the_name_they_find() {
    let card = "<script setup lang=\"ts\">\nimport Row from './Row.vue'\nimport { type Size } from './util'\nimport Lost from './Lost.vue'\ndefineProps<{ size: Size }>()\n</script>\n<template><Row :size :class /><Lost /></template>";
    let input = ComponentInput::new("/app/Card.vue", card);
    let project = virtual_project(&[input], Store::new()).expect("a project");
    let names: Vec<_> = project
        .documents
        .iter()
        .map(|d| d.file_name.as_str())
        .collect();
    assert_eq!(names, ["/app/Card.vue.ts", "/app/Row.vue.ts"]);
    let files: Vec<_> = project
        .files
        .iter()
        .map(|file| file.path.as_str())
        .collect();
    assert_eq!(
        files,
        [
            "/app/util.ts",
            "/store/sizes@1/node_modules/sizes/index.d.ts",
            "/store/sizes@1/node_modules/units/index.d.ts",
        ]
    );
    assert_lines(
        &imports(&project),
        "
        /app/Card.vue.ts ./Row.vue -> /app/Row.vue.ts
        /app/Card.vue.ts ./util -> /app/util.ts
        /app/Card.vue.ts ./Lost.vue -> -
        /app/Row.vue.ts sizes -> /store/sizes@1/node_modules/sizes/index.d.ts (package)
        /app/util.ts sizes -> /store/sizes@1/node_modules/sizes/index.d.ts (package)
        /store/sizes@1/node_modules/sizes/index.d.ts units -> /store/sizes@1/node_modules/units/index.d.ts (package)
        ",
    );
    let missing = |path: &str| {
        project
            .requested_files
            .iter()
            .any(|file| file.path == path && file.outcome == RequestOutcome::NotFound)
    };
    assert!(missing("/app/Lost.vue"));
    assert!(!project
        .requested_files
        .iter()
        .any(|f| f.path == "/app/Card.vue"));

    let again = virtual_project(&[input], Store::new()).expect("a project");
    assert_eq!(project, again);
}

/// A linked package has its own dependencies beside its stored copy, whether an
/// import, a type reference or `paths` lead to it. Only where the project keeps
/// the names of links does a file in it keep the name it was found by. A link
/// outside the installed packages always keeps its name.
#[test]
fn a_linked_package_is_taken_from_where_it_is_stored() {
    let (import, refer) = ("import 'sizes'\n", "/// <reference types=\"sizes\" />\n");
    let stored = "
        /app/main.ts sizes -> /store/sizes@1/node_modules/sizes/index.d.ts (package)
        /store/sizes@1/node_modules/sizes/index.d.ts units -> /store/sizes@1/node_modules/units/index.d.ts (package)
        ";
    let linked = "
        /app/main.ts sizes -> /app/node_modules/sizes/index.d.ts (package)
        /app/node_modules/sizes/index.d.ts units -> -
        ";
    let beside = "
        /app/linked/x.ts sizes -> /store/sizes@1/node_modules/sizes/index.d.ts (package)
        /app/main.ts ./linked/x -> /app/linked/x.ts
        /store/sizes@1/node_modules/sizes/index.d.ts units -> /store/sizes@1/node_modules/units/index.d.ts (package)
        ";
    let on = r#""preserveSymlinks": true, "#;
    let off = r#""preserveSymlinks": false, "#;
    // An input keeps the name it was given by, whatever leads to it.
    let inputs = [
        ComponentInput::new("/app/main.ts", "import './linked/x'\n"),
        ComponentInput::new("/app/linked/x.ts", ""),
    ];
    let project = virtual_project(&inputs, Store::new()).expect("a project");
    assert_lines(
        &imports(&project),
        "
        /app/main.ts ./linked/x -> /app/linked/x.ts
        ",
    );
    for (text, target, inherited, own, expected) in [
        (import, "index", "", "", stored),
        (import, "index.d.ts", "", "", stored),
        (import, "index.d.ts", "", off, stored),
        (import, "index.d.ts", "", on, linked),
        (import, "index.d.ts", on, "", linked),
        (import, "index.d.ts", on, off, stored),
        (refer, "", "", "", stored),
        (import, "index", "", on, linked),
        (import, "", "", on, linked),
        (refer, "", "", on, linked),
        ("import './linked/x'\n", "", "", "", beside),
    ] {
        let paths = match target {
            "" => "{}".to_owned(),
            target => format!(r#"{{ "sizes": ["./node_modules/sizes/{target}"] }}"#),
        };
        let config = format!(
            r#"{{ "extends": "./base.json", "compilerOptions": {{ {own}"paths": {paths} }} }}"#
        );
        let base = format!(r#"{{ "compilerOptions": {{ {inherited}"strict": true }} }}"#);
        let main = ComponentInput::new("/app/main.ts", text);
        let project =
            virtual_project(&[main], Store::configured(&config, &base)).expect("a project");
        println!("{text}{target}, inherited: {inherited}, own: {own}");
        assert_lines(&imports(&project), expected);
    }
}

/// Global declarations are imported by nobody: the configuration of an input
/// brings them in. What a pattern matches cannot be listed.
#[test]
fn a_project_starts_from_its_inputs_and_the_declarations_configured_for_them() {
    let files = Files::new([
        (
            "/app/tsconfig.json",
            r#"{
                "extends": "./base.json",
                "files": ["globals.d.ts", "main.ts", "gone.d.ts"],
                "include": ["env.d.ts", "src", "types/**/*.d.ts", "left.d.ts"],
                "exclude": ["left.d.ts"]
            }"#,
        ),
        (
            "/app/base.json",
            r#"{ "files": ["base.d.ts"], "compilerOptions": { "types": ["ambient", "lost", "*"] } }"#,
        ),
        (
            "/app/globals.d.ts",
            "/// <reference path=\"./more.d.ts\" />\n/// <reference path=\"./extra\" />\n/// <reference path=\"./plain\" />\ndeclare const a: 1\n",
        ),
        ("/app/more.d.ts", "declare const b: 1\n"),
        // Referred to without their extensions.
        ("/app/extra.d.ts", "declare const h: 1\n"),
        ("/app/extra.js", "const no = 1\n"),
        ("/app/plain.js", "const i = 1\n"),
        ("/app/base.d.ts", "declare const c: 1\n"),
        ("/app/env.d.ts", "declare const d: 1\n"),
        ("/app/left.d.ts", "declare const e: 1\n"),
        ("/app/types/f.d.ts", "declare const f: 1\n"),
        ("/app/main.ts", "export {}\n"),
        (
            "/app/node_modules/@types/ambient/index.d.ts",
            "declare const g: 1\n",
        ),
    ]);
    let use_ts = ComponentInput::new("/app/src/use.ts", "export {}\n");
    let app = ComponentInput::new("/app/src/App.vue", "<template>{{ a }}</template>");
    // The configuration names it too, and it is still one root.
    let env = ComponentInput::new("/app/env.d.ts", "declare const d: 1\n");
    let project = virtual_project(&[use_ts, app, env], files).expect("a project");
    assert_eq!(
        project.roots,
        [
            "/app/src/use.ts",
            "/app/src/App.vue.ts",
            "/app/env.d.ts",
            "/app/globals.d.ts",
            "/app/node_modules/@types/ambient/index.d.ts",
        ]
    );
    let held: Vec<_> = project.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        held,
        [
            "/app/env.d.ts",
            "/app/extra.d.ts",
            "/app/globals.d.ts",
            "/app/more.d.ts",
            "/app/node_modules/@types/ambient/index.d.ts",
            "/app/plain.js",
            "/app/src/use.ts",
        ]
    );
    assert_lines(
        &imports(&project),
        "
        /app/tsconfig.json ambient -> /app/node_modules/@types/ambient/index.d.ts (package)
        /app/tsconfig.json lost -> -
        ",
    );
}

/// What a configuration names in `types` is looked up in its type roots alone,
/// and what a file refers to among the installed packages after them.
#[test]
fn type_references_are_found_in_the_configured_type_roots() {
    let files = Files::new([
        (
            "/app/tsconfig.json",
            r#"{ "extends": "./shared/base.json", "compilerOptions": { "types": ["app-env", "installed", "excluded"] } }"#,
        ),
        (
            "/app/shared/base.json",
            r#"{ "compilerOptions": { "typeRoots": ["./typings"] } }"#,
        ),
        (
            "/app/shared/typings/app-env/index.d.ts",
            "/// <reference types=\"more\" />\n/// <reference types=\"installed\" />\n",
        ),
        ("/app/shared/typings/more.d.ts", "declare const more: 1\n"),
        (
            "/app/node_modules/app-env/index.d.ts",
            "declare const no: 1\n",
        ),
        (
            "/app/node_modules/@types/more/index.d.ts",
            "declare const no: 1\n",
        ),
        (
            "/app/node_modules/installed/index.d.ts",
            "declare const yes: 1\n",
        ),
        (
            "/app/node_modules/excluded/index.d.ts",
            "declare const no: 1\n",
        ),
    ]);
    let app = ComponentInput::new("/app/App.vue", "<template><p/></template>");
    let project = virtual_project(&[app], files).expect("a project");
    assert_eq!(
        project.roots,
        ["/app/App.vue.ts", "/app/shared/typings/app-env/index.d.ts"]
    );
    assert_lines(
        &imports(&project),
        "
        /app/shared/typings/app-env/index.d.ts more -> /app/shared/typings/more.d.ts
        /app/shared/typings/app-env/index.d.ts installed -> /app/node_modules/installed/index.d.ts (package)
        /app/tsconfig.json app-env -> /app/shared/typings/app-env/index.d.ts
        /app/tsconfig.json installed -> -
        /app/tsconfig.json excluded -> -
        ",
    );
}

/// TypeScript looks everywhere for declarations before it takes code, so those
/// another package has for this one count, and code is never part of a program.
/// Neither is a file of another kind, one that is only augmented, or what is
/// installed for a name that has a scheme.
#[test]
fn an_import_of_a_package_leads_to_its_declarations_before_its_code() {
    let main = r#"{ "main": "main.js" }"#;
    let files = Files::new([
        ("/w/app/own.js", "export {}\n"),
        (
            "/w/app/package.json",
            r##"{ "imports": { "#own": "./own.js" } }"##,
        ),
        ("/w/app/data.json", "{}"),
        ("/w/app/style.css", ""),
        ("/w/app/extra.ts", "export {}\n"),
        ("/w/app/node_modules/@types/node/fs.d.ts", "export {}\n"),
        ("/w/app/node_modules/declared/package.json", main),
        ("/w/app/node_modules/declared/main.js", "export {}\n"),
        (
            "/w/app/node_modules/@types/declared/index.d.ts",
            "export {}\n",
        ),
        (
            "/w/app/node_modules/@types/declared/sub.d.ts",
            "export {}\n",
        ),
        (
            "/w/app/node_modules/@types/scope__name/index.d.ts",
            "export {}\n",
        ),
        ("/w/app/node_modules/above/package.json", main),
        ("/w/app/node_modules/above/main.js", "export {}\n"),
        ("/w/node_modules/above/index.d.ts", "export {}\n"),
        ("/w/app/node_modules/code/package.json", main),
        ("/w/app/node_modules/code/main.js", "export {}\n"),
    ]);
    let text = "import 'declared'\nimport 'declared/sub'\nimport '@scope/name'\nimport 'above'\nimport 'code'\nimport './own.js'\nimport 'code'\nimport './data.json'\nimport './style.css'\nimport 'node:fs'\nimport '#own'\ndeclare module './extra' {}\n";
    let main = ComponentInput::new("/w/app/main.ts", text).with_root("/w");
    let project = virtual_project(&[main], files).expect("a project");
    assert_lines(
        &imports(&project),
        "
        /w/app/main.ts declared -> /w/app/node_modules/@types/declared/index.d.ts (package)
        /w/app/main.ts declared/sub -> /w/app/node_modules/@types/declared/sub.d.ts (package)
        /w/app/main.ts @scope/name -> /w/app/node_modules/@types/scope__name/index.d.ts (package)
        /w/app/main.ts above -> /w/node_modules/above/index.d.ts (package)
        /w/app/main.ts code -> /w/app/node_modules/code/main.js (package)
        /w/app/main.ts ./own.js -> /w/app/own.js
        /w/app/main.ts ./data.json -> /w/app/data.json
        /w/app/main.ts ./style.css -> -
        /w/app/main.ts node:fs -> -
        /w/app/main.ts #own -> /w/app/own.js
        /w/app/main.ts ./extra -> /w/app/extra.ts
        ",
    );
    let held: Vec<_> = project.files.iter().map(|file| &*file.path).collect();
    assert_eq!(
        held,
        [
            "/w/app/data.json",
            "/w/app/main.ts",
            "/w/app/node_modules/@types/declared/index.d.ts",
            "/w/app/node_modules/@types/declared/sub.d.ts",
            "/w/app/node_modules/@types/scope__name/index.d.ts",
            "/w/app/own.js",
            "/w/node_modules/above/index.d.ts",
        ]
    );
}

/// A program has one set of options, and TypeScript resolves everything in it
/// with those. So which configuration lies nearest to a file, and which input
/// leads to it, decide nothing: here each configuration in the way gives `@` a
/// directory of its own.
#[test]
fn every_import_of_a_program_is_resolved_with_the_configuration_of_the_program() {
    let maps_to = |directory: &str, more: &str| -> &'static str {
        format!(
            r#"{{ {more} "compilerOptions": {{ "paths": {{ "@/*": ["./{directory}/*"] }} }} }}"#
        )
        .leak()
    };
    let program = maps_to(
        "right",
        r#""files": ["A.vue", "deep/B.vue"], "references": [{ "path": "../ref" }],"#,
    );
    let elsewhere = maps_to("wrong", r#""files": ["other.ts"],"#);
    let covers_all = maps_to("wrong", "");
    let helper = "/// <reference types=\"@/ambient\" />\nimport '@/leaf'\nexport * from './Part.vue'\nexport const helper = 1\n";
    let part = "<script setup lang=\"ts\">\nimport '@/leaf'\n</script>\n<template><p/></template>";
    let files = Files::new([
        ("/w/app/tsconfig.json", program),
        // Between the second input and its configuration.
        ("/w/app/deep/tsconfig.json", elsewhere),
        // Of a project the program refers to, which is another program.
        (
            "/w/ref/tsconfig.json",
            r#"{ "compilerOptions": { "composite": true, "paths": { "@ref/*": ["./src/*"] } } }"#,
        ),
        ("/w/ref/src/leaf.ts", "export {}\n"),
        // Around the helper alone, which it covers.
        ("/w/lib/tsconfig.json", covers_all),
        ("/w/app/node_modules/dep/tsconfig.json", covers_all),
        ("/w/tsconfig.json", covers_all),
        ("/w/lib/helper.ts", helper),
        ("/w/lib/Part.vue", part),
        ("/w/app/deep/helper.ts", helper),
        ("/w/app/deep/Part.vue", part),
        (
            "/w/app/node_modules/dep/index.d.ts",
            "import '@/leaf'\nexport declare const dep: 1\n",
        ),
        (
            "/w/app/right/leaf.ts",
            "import '@/next'\nimport '@ref/leaf'\nexport {}\n",
        ),
        ("/w/app/right/next.ts", "export {}\n"),
        ("/w/app/right/ambient.d.ts", "declare const right: 1\n"),
        ("/w/app/deep/wrong/leaf.ts", "export {}\n"),
        ("/w/app/deep/wrong/ambient.d.ts", "declare const wrong: 1\n"),
        ("/w/lib/wrong/leaf.ts", "export {}\n"),
        ("/w/lib/wrong/ambient.d.ts", "declare const wrong: 1\n"),
        ("/w/wrong/leaf.ts", "export {}\n"),
        ("/w/app/node_modules/dep/wrong/leaf.ts", "export {}\n"),
    ]);
    let uses = |outer: &str, inner: &str| {
        format!("<script setup lang=\"ts\">\nimport '{outer}'\nimport '{inner}'\nimport 'dep'\nimport '@/leaf'\n</script>\n<template><p/></template>")
    };
    let (a, b) = (
        uses("../lib/helper", "./deep/helper"),
        uses("../../lib/helper", "./helper"),
    );
    // The roots differ, and the options are the same below both.
    let a = ComponentInput::new("/w/app/A.vue", &a).with_root("/w/app");
    let b = ComponentInput::new("/w/app/deep/B.vue", &b).with_root("/w");
    let in_order = |inputs: &[ComponentInput<'_>]| {
        let mut project = virtual_project(inputs, files.clone()).expect("a project");
        project.roots.sort();
        project
    };
    let project = in_order(&[a, b]);
    assert_eq!(project, in_order(&[b, a]));
    assert_eq!(
        project.configuration.as_deref(),
        Some("/w/app/tsconfig.json")
    );
    let mapped: Vec<_> = project
        .imports
        .iter()
        .filter(|import| import.specifier.starts_with('@'))
        .map(|import| {
            let target = import.target.as_ref().map(|target| &*target.file_name);
            format!(
                "{} {} -> {}",
                import.importer,
                import.specifier,
                target.unwrap_or("-")
            )
        })
        .collect();
    assert_lines(
        &mapped,
        "
        /w/app/A.vue.ts @/leaf -> /w/app/right/leaf.ts
        /w/app/deep/B.vue.ts @/leaf -> /w/app/right/leaf.ts
        /w/app/deep/Part.vue.ts @/leaf -> /w/app/right/leaf.ts
        /w/app/deep/helper.ts @/ambient -> -
        /w/app/deep/helper.ts @/leaf -> /w/app/right/leaf.ts
        /w/app/node_modules/dep/index.d.ts @/leaf -> /w/app/right/leaf.ts
        /w/app/right/leaf.ts @/next -> /w/app/right/next.ts
        /w/app/right/leaf.ts @ref/leaf -> -
        /w/lib/Part.vue.ts @/leaf -> /w/app/right/leaf.ts
        /w/lib/helper.ts @/ambient -> -
        /w/lib/helper.ts @/leaf -> /w/app/right/leaf.ts
        ",
    );
}

/// Which inputs lead to a file decides how far up its own imports are looked
/// up, and an input that does not lead there decides nothing.
#[test]
fn a_file_is_looked_up_with_the_widest_root_of_the_inputs_that_lead_to_it() {
    let configured = Files::new([
        (
            "/w/app/tsconfig.json",
            r#"{ "files": ["A.vue", "B.vue", "ambient.d.ts"] }"#,
        ),
        ("/w/app/ambient.d.ts", "/// <reference types=\"dep\" />\n"),
        // These two import each other.
        ("/w/app/near.ts", "import './next'\n"),
        ("/w/app/next.ts", "import 'dep'\nimport './near'\n"),
        ("/w/node_modules/dep/index.d.ts", "export {}\n"),
    ]);
    // No root of these inputs holds what the other one has.
    let apart = Files::new([
        ("/w/lib/next.ts", "import 'dep'\nexport {}\n"),
        ("/w/node_modules/dep/index.d.ts", "export {}\n"),
    ]);
    // Each of these leads to a file below another root over a package that only
    // a lookup without a bound finds.
    let over_packages = Files::new([
        ("/w/a/file.d.ts", "import 'dep'\nimport 'to-c'\nexport {}\n"),
        ("/w/b/file.d.ts", "import 'dep'\nimport 'to-a'\nexport {}\n"),
        ("/w/c/file.d.ts", "import 'dep'\nimport 'to-b'\nexport {}\n"),
        (
            "/w/node_modules/to-a/index.d.ts",
            "/// <reference path=\"../../a/file.d.ts\" />\nexport {}\n",
        ),
        (
            "/w/node_modules/to-b/index.d.ts",
            "/// <reference path=\"../../b/file.d.ts\" />\nexport {}\n",
        ),
        (
            "/w/node_modules/to-c/index.d.ts",
            "/// <reference path=\"../../c/file.d.ts\" />\nexport {}\n",
        ),
        ("/w/node_modules/dep/index.d.ts", "export {}\n"),
    ]);
    // The same of three files, the first of which leads to one more.
    let beside_a_circle = Files::new([
        ("/w/a/file.d.ts", "import 'dep'\nexport {}\n"),
        ("/w/b/file.d.ts", "import 'dep'\nimport 'to-a-and-d'\nexport {}\n"),
        ("/w/c/file.d.ts", "import 'dep'\nimport 'to-b'\nexport {}\n"),
        ("/w/d/file.d.ts", "import 'dep'\nimport 'to-c'\nexport {}\n"),
        (
            "/w/node_modules/to-a-and-d/index.d.ts",
            "/// <reference path=\"../../a/file.d.ts\" />\n/// <reference path=\"../../d/file.d.ts\" />\nexport {}\n",
        ),
        (
            "/w/node_modules/to-b/index.d.ts",
            "/// <reference path=\"../../b/file.d.ts\" />\nexport {}\n",
        ),
        (
            "/w/node_modules/to-c/index.d.ts",
            "/// <reference path=\"../../c/file.d.ts\" />\nexport {}\n",
        ),
        ("/w/node_modules/dep/index.d.ts", "export {}\n"),
    ]);
    // The configuration lies outside the root.
    let configured_outside = Files::new([
        (
            "/w/app/tsconfig.json",
            r#"{ "files": [], "references": [{ "path": "../ref" }] }"#,
        ),
        (
            "/w/ref/tsconfig.json",
            r#"{ "include": ["../app"], "compilerOptions": { "composite": true, "types": ["dep"] } }"#,
        ),
        ("/w/node_modules/dep/index.d.ts", "export {}\n"),
    ]);
    // The wider of the two roots around the first file leads there only while the
    // second has no bound, and that has none only while the narrower one does.
    let nested = Files::new([
        ("/w/a/in/file.d.ts", "import 'dep'\nexport {}\n"),
        ("/w/b/file.d.ts", "import 'dep'\nexport {}\n"),
        (
            "/w/a/node_modules/dep/index.d.ts",
            "/// <reference path=\"../../../b/file.d.ts\" />\nexport {}\n",
        ),
        (
            "/w/node_modules/dep/index.d.ts",
            "/// <reference path=\"../../a/in/file.d.ts\" />\nexport {}\n",
        ),
    ]);
    let vue = |import: &str| {
        format!("<script setup lang=\"ts\">\n{import}\n</script>\n<template><p/></template>")
    };
    let (own, to_a) = (vue("import './file'"), vue("import '../a/file'"));
    let (to_b, to_c) = (vue("import '../b/file'"), vue("import '../c/file'"));
    let own_and_a = vue("import './file'\nimport '../a/file'");
    let to_d = vue("import '../d/file'");
    let (in_a, in_b, in_c) = ("/w/a/A.vue", "/w/b/B.vue", "/w/c/C.vue");
    let in_d = "/w/d/D.vue";
    let (none, near, dep) = (vue(""), vue("import './near'"), vue("import 'dep'"));
    let (outside, beside) = (vue("import '../lib/next'"), vue("import './next'"));
    let (a, b, c) = ("/w/app/A.vue", "/w/app/B.vue", "/w/lib/C.vue");
    let (wide, narrow) = ("/w", "/w/app");
    type Inputs<'a> = &'a [(&'a str, &'a str, &'a str)];
    type Found<'a> = &'a [(&'a str, bool)];
    type Case<'a> = (&'a Files, Inputs<'a>, Found<'a>);
    // The program's inputs with their roots, and who finds the package.
    let cases: [Case<'_>; 16] = [
        (
            &configured,
            &[(a, &near, wide)],
            &[("/w/app/ambient.d.ts", true), ("/w/app/next.ts", true)],
        ),
        // It leads nowhere, and takes nothing away.
        (
            &configured,
            &[(a, &near, wide), (b, &none, narrow)],
            &[("/w/app/ambient.d.ts", true), ("/w/app/next.ts", true)],
        ),
        (
            &configured,
            &[(a, &near, narrow)],
            &[("/w/app/ambient.d.ts", false), ("/w/app/next.ts", false)],
        ),
        // It leads nowhere, and adds nothing but to what belongs to all.
        (
            &configured,
            &[(a, &near, narrow), (b, &none, wide)],
            &[("/w/app/ambient.d.ts", true), ("/w/app/next.ts", false)],
        ),
        // Only the input with the wider root leads there.
        (
            &configured,
            &[(a, &dep, narrow), (b, &near, wide)],
            &[
                ("/w/app/A.vue.ts", false),
                ("/w/app/ambient.d.ts", true),
                ("/w/app/next.ts", true),
            ],
        ),
        // Both do.
        (
            &configured,
            &[(a, &near, narrow), (b, &near, wide)],
            &[("/w/app/ambient.d.ts", true), ("/w/app/next.ts", true)],
        ),
        // One leads there over the other, which keeps its own root.
        (
            &configured,
            &[
                (a, &vue("import './near'\nimport 'dep'"), narrow),
                (b, &vue("import './A.vue'"), wide),
            ],
            &[
                ("/w/app/A.vue.ts", false),
                ("/w/app/ambient.d.ts", true),
                ("/w/app/next.ts", true),
            ],
        ),
        // Outside its root, an input's files are looked up without one.
        (
            &apart,
            &[(a, &outside, narrow)],
            &[("/w/lib/next.ts", true)],
        ),
        (
            &apart,
            &[(a, &outside, narrow), (c, &none, "/w/lib")],
            &[("/w/lib/next.ts", true)],
        ),
        (
            &apart,
            &[(a, &outside, narrow), (c, &beside, "/w/lib")],
            &[("/w/lib/next.ts", false)],
        ),
        // The first input leads to the file below its root only as long as
        // nobody has bounded the lookups of the one below the other root.
        (
            &over_packages,
            &[(in_a, &to_b, "/w/a"), (in_b, &own_and_a, "/w/b")],
            &[
                ("/w/a/file.d.ts", true),
                ("/w/b/file.d.ts", false),
                ("/w/c/file.d.ts", true),
            ],
        ),
        // That takes several steps: what the last file is bounded by depends on
        // the one before it, and so on.
        (
            &over_packages,
            &[
                (in_a, &to_b, "/w/a"),
                (in_b, &own, "/w/b"),
                (in_c, &to_a, "/w/c"),
            ],
            &[
                ("/w/a/file.d.ts", true),
                ("/w/b/file.d.ts", false),
                ("/w/c/file.d.ts", false),
            ],
        ),
        // Each bounds the next one's lookups only if its own have no bound, so
        // that no answer fits all three. The first by path then has none.
        (
            &over_packages,
            &[
                (in_a, &to_b, "/w/a"),
                (in_b, &to_c, "/w/b"),
                (in_c, &to_a, "/w/c"),
            ],
            &[
                ("/w/a/file.d.ts", true),
                ("/w/b/file.d.ts", true),
                ("/w/c/file.d.ts", false),
            ],
        ),
        // Such a circle leads to a file beside it, which has an answer.
        (
            &beside_a_circle,
            &[
                (in_a, &to_b, "/w/a"),
                (in_b, &to_c, "/w/b"),
                (in_c, &to_d, "/w/c"),
                (in_d, &to_b, "/w/d"),
            ],
            &[
                ("/w/a/file.d.ts", false),
                ("/w/b/file.d.ts", true),
                ("/w/c/file.d.ts", true),
                ("/w/d/file.d.ts", false),
            ],
        ),
        // What a configuration outside the root names is looked up without one.
        (
            &configured_outside,
            &[(a, &dep, narrow)],
            &[("/w/app/A.vue.ts", false), ("/w/ref/tsconfig.json", true)],
        ),
        // The file in the circle moves between two roots that are around it.
        (
            &nested,
            &[
                (in_a, &to_b, "/w/a"),
                ("/w/a/in/N.vue", &own, "/w/a/in"),
                (in_b, &vue("import '../a/in/file'"), "/w/b"),
            ],
            &[("/w/a/in/file.d.ts", true), ("/w/b/file.d.ts", false)],
        ),
    ];
    for (at, (files, inputs, expected)) in cases.into_iter().enumerate() {
        let mut inputs: Vec<_> = inputs
            .iter()
            .map(|(path, text, root)| ComponentInput::new(path, text).with_root(root))
            .collect();
        for _ in 0..2 {
            let project = virtual_project(&inputs, files.clone()).expect("a project");
            let imports = project.imports.iter();
            let found: Vec<_> = imports
                .filter(|import| import.specifier == "dep")
                .map(|import| (&*import.importer, import.target.is_some()))
                .collect();
            assert_eq!(found, expected, "case {at}");
            let held = project.files.iter();
            let holds = held
                .filter(|file| file.path.contains("node_modules"))
                .count();
            assert_eq!(
                holds > 0,
                expected.iter().any(|(_, found)| *found),
                "case {at}"
            );
            inputs.reverse();
        }
    }
}

/// What an input is given a root for is that nothing above it is asked for, so
/// the wider root of another input opens nothing to the files only it reaches.
#[test]
fn a_wider_root_of_another_input_opens_nothing_above_a_root() {
    let files = Files::new([
        ("/w/app/near.ts", "import './next'\n"),
        ("/w/app/next.ts", "import 'dep'\nexport {}\n"),
        ("/w/lib/next.ts", "import 'dep'\nexport {}\n"),
        ("/w/node_modules/dep/index.d.ts", "export {}\n"),
    ]);
    let vue = |import: &str| format!("<script setup lang=\"ts\">\n{import}\n</script>");
    let (none, near) = (vue(""), vue("import './near'"));
    let (outside, beside) = (vue("import '../lib/next'"), vue("import './next'"));
    let a = |text| ComponentInput::new("/w/app/A.vue", text).with_root("/w/app");
    let wide = ComponentInput::new("/w/B.vue", &none).with_root("/w");
    let lib = ComponentInput::new("/w/lib/C.vue", &beside).with_root("/w/lib");
    for (mut inputs, importer) in [
        ([a(&near), wide], "/w/app/next.ts"),
        // Of these, one is told of the file before the root around it is.
        ([a(&outside), lib], "/w/lib/next.ts"),
    ] {
        for _ in 0..2 {
            let project = virtual_project(&inputs, files.clone()).expect("a project");
            let mut imports = project.imports.iter();
            let import = imports.find(|import| import.specifier == "dep");
            let import = import.expect("the import of the package");
            assert_eq!((&*import.importer, &import.target), (importer, &None));
            let asked = project.requested_files.iter().map(|file| &*file.path);
            let above: Vec<_> = asked
                .filter(|path| path.starts_with("/w/node_modules/dep"))
                .collect();
            assert!(above.is_empty(), "{importer}: {above:?}");
            inputs.reverse();
        }
    }
}

/// Without a root of its own an input is looked up to the root of the file
/// system, and packages may be installed there too.
#[test]
fn packages_are_looked_up_in_the_root_of_the_file_system() {
    let files = Files::new([
        (
            "/app/tsconfig.json",
            r#"{ "files": ["main.ts"], "compilerOptions": { "types": ["ambient"] } }"#,
        ),
        (
            "/node_modules/@types/ambient/index.d.ts",
            "declare const ambient: 1\n",
        ),
        // Not a type root's: an installed package with declarations of its own.
        (
            "/node_modules/installed/index.d.ts",
            "declare const installed: 1\n",
        ),
    ]);
    let text = "/// <reference types=\"installed\" />\nimport 'ambient'\n";
    let main = ComponentInput::new("/app/main.ts", text);
    let project = virtual_project(&[main], files.clone()).expect("a project");
    assert_eq!(
        project.roots,
        ["/app/main.ts", "/node_modules/@types/ambient/index.d.ts"]
    );
    assert_lines(
        &imports(&project),
        "
        /app/main.ts installed -> /node_modules/installed/index.d.ts (package)
        /app/main.ts ambient -> /node_modules/@types/ambient/index.d.ts (package)
        /app/tsconfig.json ambient -> /node_modules/@types/ambient/index.d.ts (package)
        ",
    );
    let bounded = virtual_project(&[main.with_root("/app")], files).expect("a project");
    assert_lines(
        &imports(&bounded),
        "
        /app/main.ts installed -> -
        /app/main.ts ambient -> -
        /app/tsconfig.json ambient -> -
        ",
    );
    // A drive has a root of its own, and what has no drive is not on it.
    let files = Files::new([
        ("c:/node_modules/here/index.d.ts", "export {}\n"),
        ("/node_modules/elsewhere/index.d.ts", "export {}\n"),
    ]);
    let text = "/// <reference types=\"here\" />\n/// <reference types=\"elsewhere\" />\n";
    let main = ComponentInput::new("c:/app/main.ts", text);
    let project = virtual_project(&[main], files).expect("a project");
    assert_lines(
        &imports(&project),
        "
        c:/app/main.ts here -> c:/node_modules/here/index.d.ts (package)
        c:/app/main.ts elsewhere -> -
        ",
    );
}

/// The globals of one configuration are not those of another, so files that
/// follow different ones are never in one program.
#[test]
fn files_of_different_configurations_make_a_project_each() {
    let files = Files::new([
        (
            "/w/a/tsconfig.json",
            r#"{ "files": ["App.vue", "env.d.ts"] }"#,
        ),
        ("/w/a/env.d.ts", "declare const mode: 'a'\n"),
        (
            "/w/b/tsconfig.json",
            r#"{ "files": ["App.vue", "env.d.ts"] }"#,
        ),
        ("/w/b/env.d.ts", "declare const mode: 'b'\n"),
        ("/w/shared.ts", "export const shared = mode\n"),
    ]);
    let uses = "<script setup lang=\"ts\">\nimport { shared } from '../shared'\n</script>\n<template>{{ shared }}</template>";
    let input = |path| ComponentInput::new(path, uses);
    let inputs = [
        input("/w/a/App.vue"),
        input("/w/b/App.vue"),
        input("/w/a/Other.vue"),
        input("/w/c/Loose.vue"),
    ];

    let refused = virtual_project(&inputs, files.clone()).expect_err("three projects");
    let AnalyzeError::MixedConfigurations {
        path,
        configuration,
        expected,
    } = &refused
    else {
        panic!("{refused:?}");
    };
    assert_eq!(path, "/w/b/App.vue");
    assert_eq!(configuration.as_deref(), Some("/w/b/tsconfig.json"));
    assert_eq!(expected.as_deref(), Some("/w/a/tsconfig.json"));

    let projects = virtual_projects(&inputs, files.clone()).expect("the projects");
    let told: Vec<_> = projects
        .iter()
        .map(|project| {
            let held: Vec<_> = project.files.iter().map(|f| f.path.as_str()).collect();
            let roots: Vec<_> = project.roots.iter().map(String::as_str).collect();
            (project.configuration.as_deref(), roots, held)
        })
        .collect();
    assert_eq!(
        told,
        [
            (
                Some("/w/a/tsconfig.json"),
                vec!["/w/a/App.vue.ts", "/w/a/Other.vue.ts", "/w/a/env.d.ts"],
                vec!["/w/a/env.d.ts", "/w/shared.ts"],
            ),
            (
                Some("/w/b/tsconfig.json"),
                vec!["/w/b/App.vue.ts", "/w/b/env.d.ts"],
                vec!["/w/b/env.d.ts", "/w/shared.ts"],
            ),
            (None, vec!["/w/c/Loose.vue.ts"], vec!["/w/shared.ts"]),
        ]
    );
    let asked = &projects[0].requested_files;
    assert!(asked.iter().any(|file| file.path == "/w/b/env.d.ts"));
    assert!(projects.iter().all(|it| it.requested_files == *asked));
    // One project of these is what its own inputs alone give, but for the
    // paths the others asked for.
    let mut alone = virtual_project(&inputs[1..2], files).expect("a project");
    alone
        .requested_files
        .clone_from(&projects[1].requested_files);
    assert_eq!(alone, projects[1]);
    assert_eq!(virtual_projects(&[], NoFiles), Ok(Vec::new()));
    assert_eq!(virtual_project(&[], NoFiles), Ok(VirtualProject::default()));
}

#[test]
fn inputs_that_make_no_project_are_refused() {
    let row = |path| ComponentInput::new(path, "<template><p/></template>");
    for inputs in [
        [row("src/Row.vue"), row("./src/Row.vue")],
        [row("src/Row.vue"), row("/src/Card.vue")],
    ] {
        let refused = virtual_project(&inputs, NoFiles);
        assert!(
            matches!(refused, Err(AnalyzeError::InvalidPath { .. })),
            "{refused:?}"
        );
    }
    let refused = virtual_project(&[row("src/row.css")], NoFiles);
    assert!(matches!(refused, Err(AnalyzeError::UnsupportedFile { .. })));
    let unreadable = ComponentInput::new("src/Row.vue", b"<p>\xff");
    let refused = virtual_project(&[unreadable], NoFiles);
    assert_eq!(refused, Err(AnalyzeError::NotUtf8 { offset: 3 }));
}

#[test]
fn a_value_of_the_template_is_not_the_type_that_shares_its_name() {
    for source in [
        "<script lang=\"ts\">\nexport const item = 1\n</script>\n<script setup lang=\"ts\">\ntype item = string\n</script>\n<template>{{ item }}</template>\n",
        "<script setup lang=\"ts\">\ntype item = string\nconst item = 1\n</script>\n<template>{{ item }}</template>\n",
        "<script setup lang=\"ts\">\nconst item = 1\ntype item = string\n</script>\n<template>{{ item }}</template>\n",
    ] {
        let made = document("src/Item.vue", source);
        let member = find(&made.text, "__VerterTemplateContext({ ", "item");
        let told = made.stands_for(member);
        let Some(StandsFor::Construct { kind, range, .. }) = told else {
            panic!("{source}: {told:?}");
        };
        let value = find(source, "const ", "item");
        assert_eq!((kind, range), (ConstructKind::ScriptBinding, value), "{source}");
    }
}

#[test]
fn a_synthesized_declaration_says_what_it_stands_for() {
    let form = document("src/Form.vue", FORM);
    assert!(form.complete, "{:?}", form.diagnostics);
    let text = &form.text;
    for (after, name, kind, written) in [
        (
            "declare const ",
            "__VerterPublicComponent",
            ConstructKind::Component,
            FORM,
        ),
        (
            "type __VerterPublicProps",
            "Item",
            ConstructKind::GenericParameter,
            "Item extends string",
        ),
        (
            "type __VerterPublicProps",
            "title",
            ConstructKind::Props,
            "title",
        ),
        (
            "type __VerterPublicProps",
            "\"open\"",
            ConstructKind::Model,
            "defineModel<boolean>('open')",
        ),
        (
            "type __VerterPublicInstance",
            "$props:",
            ConstructKind::Props,
            "defineProps<{ title: string; pick?: Item }>()",
        ),
        (
            "type __VerterPublicInstance",
            "$emit:",
            ConstructKind::Emits,
            "defineEmits<{ save: [id: number] }>()",
        ),
        (
            "type __VerterPublicInstance",
            "$slots:",
            ConstructKind::Slots,
            "defineSlots<{ footer(props: { total: number }): unknown }>()",
        ),
        (
            "const ",
            "__VerterExposedValue",
            ConstructKind::Exposed,
            "defineExpose({ focus })",
        ),
        (
            "const ",
            "__VerterRef_0",
            ConstructKind::TemplateRef,
            "field",
        ),
    ] {
        let declared = find(text, after, name);
        let Some(Location::Generated(generated)) = form.to_original(declared) else {
            panic!("{name}: {:?}", form.to_original(declared));
        };
        assert_eq!(generated.construct, Some(kind), "{name}");
        assert_eq!(generated.document, form.file_name);
        assert_eq!(generated.component, "src/Form.vue");
        let Some(StandsFor::Construct {
            kind: told, range, ..
        }) = form.stands_for(declared)
        else {
            panic!("{name}: {:?}", form.stands_for(declared));
        };
        assert_eq!((told, range.slice(FORM)), (kind, written), "{name}");
    }

    let helper = find(text, "declare function ", "__VerterExposed");
    assert_eq!(form.stands_for(helper), Some(StandsFor::Helper));
    // Two declarations together stand for nothing known.
    let props = find(text, "type ", "__VerterPublicProps");
    let instance = find(text, "type ", "type __VerterPublicInstance");
    let both = ByteRange::new(props.start, instance.end);
    let Some(Location::Generated(generated)) = form.to_original(both) else {
        panic!("{:?}", form.to_original(both));
    };
    assert_eq!(generated.construct, None);
    assert_eq!(form.stands_for(both), Some(StandsFor::Unknown));
    // The author's own text stands for itself, also with synthetic text around.
    let authored = find(text, "", "const focus = ");
    for written in [authored, ByteRange::new(0, text.len())] {
        original(form.to_original(written));
        assert_eq!(form.stands_for(written), None);
    }
    let outside = ByteRange::new(0, text.len() + 1);
    assert_eq!(form.stands_for(outside), None);
}

/// The declared props and events also stand in the attributes a component
/// passes on and in its public props, each time as what declares them.
#[test]
fn every_copy_of_a_declaration_stands_for_the_same() {
    let events = "defineEmits<{ save: [id: number] }>()";
    for (props, root, copies) in [
        ("defineProps<{ title: string }>()", "<p />", 3),
        ("defineProps<{ title: string }>()", "<p /><p />", 2),
        ("", "<p />", 3),
    ] {
        let source = format!("<script setup lang=\"ts\">\n{props}\n{events}\n</script>\n<template>{root}</template>\n");
        let made = document("src/Panel.vue", &source);
        let public = find(&made.text, "", "type __VerterPublicProps").start;
        let told = |name: &str| -> Vec<_> {
            let found = made.text[public..].match_indices(name);
            let ranges = found.map(|(at, _)| ByteRange::new(public + at, public + at + name.len()));
            ranges
                .filter_map(|declared| match made.stands_for(declared)? {
                    StandsFor::Construct { kind, range, .. } => Some((kind, range.slice(&source))),
                    other => panic!("{source}: {name}: {other:?}"),
                })
                .collect()
        };
        assert_eq!(
            told("save"),
            vec![(ConstructKind::Emits, "save"); copies + 1],
            "{source}"
        );
        let title = if props.is_empty() { 0 } else { copies };
        assert_eq!(
            told("title"),
            vec![(ConstructKind::Props, "title"); title],
            "{source}"
        );
    }
}

/// A surface no macro declares is the component's own, and a JavaScript
/// document says the same as a TypeScript one. The rows after these are the
/// forms of a declaration that take a source of their own.
#[test]
fn what_no_macro_declares_stands_for_the_component() {
    let options = "<script>\nexport default { props: { msg: String } }\n</script>\n<template><p>{{ msg }}</p></template>\n";
    let setup = "<script setup>\nconst { size } = defineProps({ size: Number })\n</script>\n<template><p>{{ size }}</p></template>\n";
    let instance = "import(\"vue\").ComponentPublicInstance, ";
    let script_only =
        "<script lang=\"ts\">\nexport default { props: { msg: String } }\n</script>\n";
    let namespace = "<script lang=\"ts\">\nexport * as default from './parts'\n</script>\n<template><p>x</p></template>\n";
    let overloads = "<script lang=\"ts\">\nexport default function (a: string): void\nexport default function (a: unknown) {}\n</script>\n<template><p>x</p></template>\n";
    let shorthand = "<script setup lang=\"ts\">\nconst size = 1\n</script>\n<template><p :title=\"String({ size })\" /></template>\n";
    let generic = "<script setup lang=\"ts\" generic=\"Item\">\nimport type { PropType } from 'vue'\ndefineProps({ item: Object as PropType<Item> })\n</script>\n<template><p>{{ item }}</p></template>\n";
    let required = "<script setup lang=\"ts\">\nconst open = defineModel<string>('open', { required: true })\n</script>\n<template><p>{{ open }}</p></template>\n";
    for (source, after, name, kind, written) in [
        (
            setup,
            instance,
            "$props:",
            ConstructKind::Props,
            "defineProps({ size: Number })",
        ),
        (setup, instance, "$emit:", ConstructKind::Component, setup),
        (
            options,
            "",
            "__VerterPublicComponent",
            ConstructKind::Component,
            "export default { props: { msg: String } }",
        ),
        (
            script_only,
            "",
            "__VerterPublicInstance = InstanceType<",
            ConstructKind::Component,
            "export default { props: { msg: String } }",
        ),
        (
            namespace,
            "",
            "import * as __VerterAuthoredDefault",
            ConstructKind::Component,
            "export * as default from './parts'",
        ),
        (
            overloads,
            "",
            "__VerterAuthoredDefault",
            ConstructKind::Component,
            "export default function (a: string): void\nexport default function (a: unknown) {}",
        ),
        (
            shorthand,
            "",
            "size: __VerterCtx.",
            ConstructKind::TemplateExpression,
            "size",
        ),
        (
            generic,
            "const __VerterRuntimeProps = <",
            "Item",
            ConstructKind::GenericParameter,
            "Item",
        ),
        (
            required,
            "type __VerterPublicProps",
            "\"open\": ",
            ConstructKind::Model,
            "defineModel<string>('open', { required: true })",
        ),
    ] {
        let made = document("src/Item.vue", source);
        let declared = find(&made.text, after, name);
        let Some(StandsFor::Construct {
            kind: told, range, ..
        }) = made.stands_for(declared)
        else {
            panic!("{name}: {:?} in {}", made.stands_for(declared), made.text);
        };
        assert_eq!((told, range.slice(source)), (kind, written), "{name}");
    }
}
