//! A component compiled through the library is what a build compiles it to, and
//! every position of the output leads back to the bytes that were written.

use std::sync::Arc;

use verter_compiler::compile_request::{
    CompileProduct, CompileRequest, FrameworkCompileRequest, RuntimeHmrStrategy,
    RuntimeProductRequest, RuntimeStyleProcessing, SvelteCompileRequest, VueCompileRequest,
};
use verter_embed::{
    compile, edit_targets, ByteRange, CompileError, CompileFailure, CompileFor, CompileOptions,
    CompiledComponent, CompiledText, ComponentInput, HotUpdates, Location, MissingInput, NoFiles,
    Severity, StyleOutput, SvelteFragments, SvelteNamespace, VueBackend,
};
use verter_session::{CompiledProduct, HostConfig, UpsertRequest, VerterHost, VirtualNodeKind};
use verter_workspace::{MemoryOptions, MemoryWorkspace};

use super::support::{original, Files};

const PANEL: &str = r#"<script setup lang="ts">
import type { Row } from './types'
const props = defineProps<{ rows: Row[]; title?: string }>()
const emit = defineEmits<{ pick: [row: Row] }>()
const count = props.rows.length
</script>

<template>
  <h1 class="head">{{ title }} ({{ count }})</h1>
  <button v-for="row in rows" :key="row.id" @click="emit('pick', row)">{{ row.name }}</button>
</template>

<style scoped>
.head { color: v-bind(title); }
</style>

<i18n>{"en": {}}</i18n>
"#;

const TYPES: &str = "export interface Row { id: number; name: string }\n";

fn options(change: impl FnOnce(&mut CompileOptions)) -> CompileOptions {
    let mut options = CompileOptions::default();
    options.source_map = true;
    change(&mut options);
    options
}

fn compiled(path: &str, source: &str, options: &CompileOptions) -> CompiledComponent {
    compile(&ComponentInput::new(path, source), NoFiles, options).expect("compiles")
}

#[track_caller]
fn failure(result: Result<CompiledComponent, CompileError>) -> CompileFailure {
    match result {
        Err(CompileError::Failed(failure)) => failure,
        other => panic!("not a failed compilation: {other:?}"),
    }
}

/// One module, style or custom block: its code, map and language.
type Output = (String, Option<String>, Option<String>);

/// What the compiler entry point of Verter's build integrations gives.
fn from_the_build(
    files: &[(&str, &str)],
    path: &str,
    products: Vec<CompileProduct>,
    framework: FrameworkCompileRequest,
    production: bool,
    hot_updates: RuntimeHmrStrategy,
) -> Vec<Output> {
    let workspace = MemoryWorkspace::new(MemoryOptions {
        roots: vec!["/app".to_owned()],
        ..MemoryOptions::default()
    });
    for (file, text) in files {
        workspace.inject_file((*file).to_owned(), Arc::from(*text));
    }
    let source = files.iter().find(|(file, _)| *file == path);
    let host = VerterHost::new(HostConfig::default(), Arc::new(workspace));
    let _ = host
        .upsert(UpsertRequest {
            canonical_id: Some(path.to_owned()),
            input_id: path.to_owned(),
            source: Arc::from(source.expect("the component").1),
            file_language: host.language_classifier().classify(path),
            aliases: Vec::new(),
        })
        .expect("a readable component");
    let request = CompileRequest::new(
        products,
        framework,
        None,
        Some(path.to_owned()),
        None,
        production,
        false,
    )
    .expect("options that agree")
    .with_host_assembly_axes(Some(path.to_owned()), hot_updates, true);
    let response = host.compile_request(path, request).expect("compiles");
    let CompiledProduct::Runtime { nodes, .. } = &response.products[0] else {
        panic!("not a module");
    };
    nodes
        .iter()
        .filter(|node| {
            !matches!(
                node.node,
                VirtualNodeKind::Script | VirtualNodeKind::Template
            )
        })
        .map(|node| {
            (
                node.code.to_string(),
                node.source_map.as_ref().map(|map| map.to_string()),
                node.lang.clone(),
            )
        })
        .collect()
}

fn outputs(component: &CompiledComponent) -> Vec<Output> {
    let text = |text: &CompiledText| {
        (
            text.code.clone(),
            text.source_map.clone(),
            text.language.clone(),
        )
    };
    let styles = component.styles.iter().map(|style| text(&style.text));
    let blocks = component.custom_blocks.iter();
    let blocks = blocks.map(|block| (block.content.clone(), None, block.language.clone()));
    std::iter::once(text(&component.script))
        .chain(styles)
        .chain(blocks)
        .collect()
}

#[test]
fn a_component_is_compiled_to_what_a_build_gets() {
    let files = [("/app/src/Panel.vue", PANEL), ("/app/src/types.ts", TYPES)];
    let product = RuntimeProductRequest {
        runtime_source_map: true,
        ..RuntimeProductRequest::default()
    };
    let authored = RuntimeProductRequest {
        style_processing: RuntimeStyleProcessing::AuthoredOnly,
        ..product.clone()
    };
    let vue = |ssr| {
        FrameworkCompileRequest::Vue(VueCompileRequest {
            ssr,
            ..VueCompileRequest::default()
        })
    };
    let client = || vec![CompileProduct::RuntimeClient(product.clone())];
    let cases = [
        (
            "development",
            options(|_| {}),
            client(),
            false,
            RuntimeHmrStrategy::None,
        ),
        (
            "production",
            options(|options| options.production = true),
            client(),
            true,
            RuntimeHmrStrategy::None,
        ),
        (
            "server",
            options(|options| options.target = CompileFor::Server),
            vec![CompileProduct::RuntimeServer(product.clone())],
            false,
            RuntimeHmrStrategy::None,
        ),
        (
            "hot updates",
            options(|options| options.hot_updates = HotUpdates::Vite),
            client(),
            false,
            RuntimeHmrStrategy::Vite,
        ),
        (
            "authored styles",
            options(|options| options.styles = StyleOutput::Authored),
            vec![CompileProduct::RuntimeClient(authored)],
            false,
            RuntimeHmrStrategy::None,
        ),
    ];
    let mut seen = Vec::new();
    for (name, options, products, production, hot_updates) in cases {
        let ssr = matches!(products[0], CompileProduct::RuntimeServer(_));
        let expected = from_the_build(
            &files,
            "/app/src/Panel.vue",
            products,
            vue(ssr),
            production,
            hot_updates,
        );
        let compiled = compile(
            &ComponentInput::new("/app/src/Panel.vue", PANEL).with_root("/app"),
            Files::new(files),
            &options,
        )
        .expect(name);
        let found = outputs(&compiled);
        assert_eq!(found, expected, "{name}");
        assert_eq!(found.len(), 3, "{name}: a module, a style and a block");
        assert!(!seen.contains(&found), "{name} is like another case");
        seen.push(found);
    }

    let counter = "<script>\nlet { n = 0 } = $props()\n</script>\n<p>{n}</p>\n<style>p { margin: 0 }</style>\n";
    let expected = from_the_build(
        &[("/app/src/Counter.svelte", counter)],
        "/app/src/Counter.svelte",
        client(),
        FrameworkCompileRequest::Svelte(SvelteCompileRequest::default()),
        false,
        RuntimeHmrStrategy::None,
    );
    let found = compiled("/app/src/Counter.svelte", counter, &options(|_| {}));
    assert_eq!(outputs(&found), expected);
    assert_eq!(expected.len(), 2);
}

/// The place that the only `text` of `code` between two marks stands for.
#[track_caller]
fn locate(text: &CompiledText, around: &str, name: &str) -> Option<Location> {
    let found: Vec<_> = text.code.match_indices(around).collect();
    assert_eq!(found.len(), 1, "{around:?} in\n{}", text.code);
    let start = found[0].0 + around.find(name).expect("the name");
    text.locate(ByteRange::new(start, start + name.len()))
}

#[test]
fn a_position_of_the_output_leads_to_the_bytes_that_were_written() {
    let source = "<script setup>\r\nconst größe = '🎉', count = 1\r\n</script>\r\n<template>\r\n  <p title=\"é🎉\">{{ größe }} {{ count }}</p>\r\n</template>\r\n<style>\r\n.é { color: red }\r\n</style>\r\n";
    let nth = |text: &str, nth: usize| {
        let start = source.match_indices(text).nth(nth).expect("written").0;
        ByteRange::new(start, start + text.len())
    };
    for production in [false, true] {
        let options = options(|options| options.production = production);
        let compiled = compiled("src/Panel.vue", source, &options);
        let script = &compiled.script;

        let count = original(locate(script, "count = 1", "count"));
        assert_eq!(count.path, "src/Panel.vue");
        assert_eq!((count.range, count.exact), (nth("count", 0), true));
        let size = original(locate(script, "größe = '🎉'", "größe"));
        assert_eq!((size.range, size.exact), (nth("größe", 0), true));

        // The template reads them as `$setup.count`, or by the bare name.
        let place = script
            .code
            .match_indices("count")
            .filter_map(|(at, text)| script.locate(ByteRange::new(at, at + text.len())))
            .filter_map(|place| place.original().cloned())
            .find(|place| place.range == nth("count", 1));
        assert!(place.is_some_and(|place| place.exact), "{}", script.code);

        // Nobody wrote the import of Vue's functions.
        let import = script.code.find("from \"vue\"").expect("an import");
        let import = script.locate(ByteRange::new(import, import + 4));
        assert!(matches!(import, Some(Location::Generated(_))), "{import:?}");

        let style = &compiled.styles[0].text;
        let color = original(locate(style, "color", "color"));
        assert_eq!((color.range, color.exact), (nth("color", 0), true));

        let end = script.code.len();
        assert_eq!(script.locate(ByteRange::new(end, end + 1)), None);
        let inside = script.code.find('🎉').expect("the text") + 1;
        assert_eq!(script.locate(ByteRange::new(inside, inside + 1)), None);
    }
}

#[test]
fn a_name_written_for_two_things_is_no_edit_target_in_the_output() {
    let source = "<script setup>\nconst count = 1\nconst all = { count }\n</script>\n<template>{{ all }}</template>\n";
    let compiled = compiled("Panel.vue", source, &options(|_| {}));
    let shorthand = locate(&compiled.script, "{ count }", "count").expect("written");
    let declared = locate(&compiled.script, "count = 1", "count").expect("written");
    let edits = edit_targets([&shorthand, &declared]);
    assert_eq!(edits.targets.len(), 1);
    assert_eq!(edits.targets[0].range.start, source.find("count").unwrap());
    assert_eq!(edits.refused.len(), 1);
}

#[test]
fn part_of_a_name_is_no_edit_target_in_the_output() {
    let source = "<script setup>\nconst count = 1, all = ['the.count']\n</script>\n<template>{{ count + all }}</template>\n<style>\n/* a dark tone */\np { background-color: red; content: \"no blue\" }\n</style>\n";
    let compiled = compiled("Panel.vue", source, &options(|_| {}));
    let style = &compiled.styles[0].text;
    for (location, whole) in [
        (locate(&compiled.script, "count = 1", "count"), true),
        (locate(&compiled.script, "count = 1", "ou"), false),
        (locate(&compiled.script, "count = 1", "count = 1"), false),
        (locate(style, "background-color", "background-color"), true),
        (locate(style, "background-color", "color"), false),
        (locate(&compiled.script, "'the.count'", "count"), false),
        (locate(style, "a dark tone", "dark"), false),
        (locate(style, "no blue", "blue"), false),
    ] {
        let found = original(location.clone());
        assert_eq!(found.exact, whole, "{}", found.range.slice(source));
        assert_eq!(edit_targets(&location).targets.len(), usize::from(whole));
    }
}

/// The declared key would keep its name.
#[test]
fn a_key_its_type_asks_for_is_no_edit_target_in_the_output() {
    let source = "<script setup lang=\"ts\">\nconst state: { ready: boolean } = { ready: true }\nconst own = { free: 1 }\n</script>\n<template>{{ state }}{{ own }}</template>\n";
    let compiled = compiled("Panel.vue", source, &options(|_| {}));
    for (around, name, whole) in [
        ("{ ready: true", "ready", false),
        ("{ free: 1", "free", true),
    ] {
        let location = locate(&compiled.script, around, name);
        let at = source.find(around).expect(around) + "{ ".len();
        let found = original(location.clone());
        assert_eq!(found.range, ByteRange::new(at, at + name.len()));
        assert_eq!(edit_targets(&location).targets.len(), usize::from(whole));
    }
}

/// Without TypeScript in the output, an import nothing uses is left out, but
/// not one that is written for what its module does.
#[test]
fn an_import_without_names_is_kept_where_types_are_removed() {
    let source = r#"<script setup lang="ts">
import './first'
import { used, unused } from './names'
import './second.css'
import type { Row } from './types'
import data from './data'
import './last' with { type: 'css' }
const row: Row = used(data)
</script>
<template>{{ row }}</template>
"#;
    for force_js in [false, true] {
        let options = options(|options| options.force_js = force_js);
        let code = compiled("src/Panel.vue", source, &options).script.code;
        let order: Vec<_> = ["./first", "./names", "./second.css", "./data", "./last"]
            .iter()
            .map(|module| {
                code.find(module)
                    .unwrap_or_else(|| panic!("{module}: {code}"))
            })
            .collect();
        assert!(order.is_sorted(), "{code}");
        assert!(
            code.contains("import './last' with { type: 'css' }"),
            "{code}"
        );
        assert_eq!(code.contains("./types"), !force_js, "{code}");
        assert_eq!(code.contains("unused"), !force_js, "{code}");

        let plain = "<script lang=\"ts\">\nimport './plain'\nexport default {}\n</script>\n";
        let setup = "<script setup lang=\"ts\">\nimport './setup'\n</script>\n";
        for (source, module) in [
            (plain.to_owned(), "./plain"),
            (format!("{plain}{setup}"), "./plain"),
            (format!("{plain}{setup}"), "./setup"),
        ] {
            let code = compiled("src/Panel.vue", &source, &options).script.code;
            assert_eq!(code.matches(module).count(), 1, "{module}: {code}");
        }
    }
}

/// A macro is the same macro inside parentheses or a type assertion.
#[test]
fn a_wrapped_macro_compiles_like_a_plain_one() {
    let source = |props: &str, emits: &str| {
        format!(
            "<script setup lang=\"ts\">\n{props}\n{emits}\nconst shown = () => title\n</script>\n<template><p @click=\"shown\">{{{{ title }}}}</p></template>\n"
        )
    };
    let read = |code: &str| {
        code.chars()
            .filter(|c| !c.is_whitespace() && !matches!(c, '(' | ')' | ';'))
            .collect::<String>()
    };
    let props = [
        (
            "const { title } = defineProps(['title'])",
            "const { title } = defineProps(['title']) as { title: string }",
        ),
        (
            "const { title } = defineProps<{ title: string }>()",
            "const { title } = (defineProps<{ title: string }>() satisfies object)!",
        ),
        (
            "const { title } = defineProps<{ title: string }>()",
            "const { title } = <{ title: string }>(defineProps<{ title: string }>())",
        ),
    ];
    let emits = [
        (
            "defineEmits(['save'])",
            ";(defineEmits(['save']) as unknown)",
        ),
        (
            "const emit = defineEmits<{ save: [] }>()",
            "const emit = (defineEmits<{ save: [] }>()) as () => void",
        ),
    ];
    let options = options(|options| options.force_js = true);
    for (plain_props, wrapped_props) in props {
        for (plain_emits, wrapped_emits) in emits {
            let plain = compiled("Panel.vue", &source(plain_props, plain_emits), &options);
            let wrapped = source(wrapped_props, wrapped_emits);
            let wrapped = compiled("Panel.vue", &wrapped, &options);
            let (plain, wrapped) = (plain.script.code, wrapped.script.code);
            assert_eq!(read(&plain), read(&wrapped), "{plain}\n{wrapped}");
            let left = ["defineProps", "defineEmits"].map(|name| wrapped.contains(name));
            assert_eq!(left, [false; 2], "{wrapped}");
        }
    }

    let with_defaults = |inner: &str, outer: (&str, &str)| {
        let (before, after) = outer;
        let source = format!(
            "<script setup lang=\"ts\">\nconst props = {before}withDefaults({inner}, {{ title: 'a' }}){after}\n</script>\n<template>{{{{ props.title }}}}</template>\n"
        );
        read(&compiled("Panel.vue", &source, &options).script.code)
    };
    let call = "defineProps<{ title?: string }>()";
    let plain = with_defaults(call, ("", ""));
    assert!(plain.contains("default:'a'"), "{plain}");
    let wrapped = with_defaults(&format!("({call} as object)"), ("(", ") as object"));
    assert_eq!(plain, wrapped);
}

/// Without TypeScript in the output, an import loses the names that are types
/// or that nothing uses, and nothing else of what was written.
#[test]
fn an_import_keeps_all_but_the_names_left_out_where_types_are_removed() {
    let imports = [
        (
            "import main, * as helpers from './both'",
            Some("import main, * as helpers from './both'"),
        ),
        (
            "import gone, * as kept from './one'",
            Some("import * as kept from './one'"),
        ),
        (
            "import data from './data.json' with { type: 'json' }",
            Some("import data from './data.json' with { type: 'json' }"),
        ),
        (
            "import sheet, { type Rule } from \"./sheet.css\" with { type: 'css' }",
            Some("import sheet from \"./sheet.css\" with { type: 'css' }"),
        ),
        (
            "import { part as piece, type Row, other } from './parts' with { type: 'x' }",
            Some("import { part as piece } from './parts' with { type: 'x' }"),
        ),
        (
            "import { 'a \"b' as quoted } from './quoted'",
            Some("import { 'a \"b' as quoted } from './quoted'"),
        ),
        ("import { type Only } from './types'", None),
    ];
    let written = imports.map(|(written, _)| written).join("\n");
    let uses = "main, helpers, kept, data, sheet, piece, quoted";
    let source = format!(
        "<script setup lang=\"ts\">\n{written}\nconst rows: [Row, Rule, Only] = [{uses}]\n\
         </script>\n<template>{{{{ rows }}}}</template>\n"
    );
    let options = options(|options| options.force_js = true);
    let code = compiled("src/Panel.vue", &source, &options).script.code;
    assert_imports(&code, &imports);
}

/// Outside `<script setup>` an import loses the names marked as types only.
#[test]
fn an_import_of_a_plain_script_keeps_all_but_the_names_marked_as_types() {
    let imports = [
        (
            "import main, * as helpers from './both'",
            Some("import main, * as helpers from './both'"),
        ),
        (
            "import sheet, { type Rule } from \"./sheet.css\" with { type: 'css' }",
            Some("import sheet from \"./sheet.css\" with { type: 'css' }"),
        ),
        (
            "import data, { type Row, type Cell, } from './data'",
            Some("import data from './data'"),
        ),
        (
            "import view, { part, type Side, type Edge } from './parts'",
            Some("import view, { part,  } from './parts'"),
        ),
        ("import { type Only } from './types'", None),
    ];
    let written = imports.map(|(written, _)| written).join("\n");
    let source = format!(
        "<script lang=\"ts\">\n{written}\n\
         const rows: [Rule, Row, Cell, Side, Edge, Only] = [main, helpers, sheet, data, view, part]\n\
         export default {{ data: () => ({{ rows }}) }}\n\
         </script>\n<template>{{{{ rows }}}}</template>\n"
    );
    let options = options(|options| options.force_js = true);
    let code = compiled("src/Panel.vue", &source, &options).script.code;
    assert_imports(&code, &imports);
}

/// Each import as written, beside the line expected of it in `code`.
fn assert_imports(code: &str, imports: &[(&str, Option<&str>)]) {
    for (written, expected) in imports {
        let module = written.split(" from ").nth(1).expect("a module");
        let module = module.split(" with ").next().expect("a module");
        let line = code.lines().find(|line| line.contains(module));
        assert_eq!(line, *expected, "{written}\n{code}");
    }
}

#[test]
fn without_a_map_nothing_is_located() {
    let source = "<template><p/></template>";
    let compiled = compiled("Panel.vue", source, &CompileOptions::default());
    assert_eq!(compiled.script.source_map, None);
    assert_eq!(compiled.script.locate(ByteRange::new(0, 1)), None);
}

#[test]
fn a_relative_path_is_all_the_output_knows() {
    let files = || Files::new([("src/types.ts", TYPES)]);
    let input = ComponentInput::new("src/Panel.vue", PANEL);
    let options = options(|options| options.hot_updates = HotUpdates::Vite);
    let first = compile(&input, files(), &options).expect("compiles");
    let text = format!("{first:?}");
    assert!(!text.contains("/project"), "{text}");
    let style = first.styles[0].specifier.as_deref().expect("imported");
    assert!(style.starts_with("src/Panel.vue?vue&type=style"), "{style}");
    assert!(first.script.code.contains(&format!("\"{style}\"")));
    let block = first.custom_blocks[0].specifier.as_deref();
    assert!(first.script.code.contains(block.expect("imported")));
    assert!(first.scope_id.is_some());

    assert_eq!(compile(&input, files(), &options), Ok(first));
}

#[test]
fn a_type_that_cannot_be_read_is_named() {
    let source = "<script setup lang=\"ts\">\nimport type { Row } from './types'\ndefineProps<Row>()\n</script>\n<template><p/></template>\n";
    let input = ComponentInput::new("src/Panel.vue", source);
    let failure = failure(compile(&input, NoFiles, &options(|_| {})));
    assert_eq!(
        failure.missing,
        [MissingInput::Import {
            importer: "src/Panel.vue".to_owned(),
            specifier: "./types".to_owned(),
        }]
    );
    let asked = failure.requested_files.iter();
    assert!(asked.clone().any(|file| file.path == "src/types.ts"));
    let text = format!("{failure:?}");
    assert!(!text.contains("/project"), "{text}");
}

#[test]
fn what_does_not_compile_is_reported_where_it_is_written() {
    let pug =
        "<script setup>\nconst a = 1\n</script>\n<template lang=\"pug\">\np= a\n</template>\n";
    let yaml = "<template><p/></template>\n<i18n lang=\"yaml\">\na: b\n</i18n>\n";
    let scss = "<template><p/></template>\n<style scoped lang=\"scss\">\np { a { color: red } }\n</style>\n";
    let syntax = "<script setup>\nconst = 1\n</script>\n<template><p/></template>\n";
    for (source, at) in [
        (pug, "<template lang=\"pug\">"),
        (yaml, "<i18n lang=\"yaml\">"),
        (scss, "\np { a { color: red } }\n"),
        (syntax, "="),
    ] {
        let input = ComponentInput::new("Panel.vue", source);
        let failure = failure(compile(&input, NoFiles, &options(|_| {})));
        let mut errors = failure.diagnostics.iter();
        let error = errors.find(|problem| problem.severity == Severity::Error);
        let error = error.unwrap_or_else(|| panic!("no error for {source}: {failure:?}"));
        assert!(!error.message.is_empty());
        assert_eq!(error.range.slice(source), at, "{error:?}");
    }
    // A bundler that runs the preprocessor itself gets the style as written.
    let authored = options(|options| options.styles = StyleOutput::Authored);
    let style = &compiled("Panel.vue", scss, &authored).styles[0];
    assert_eq!(style.text.language.as_deref(), Some("scss"));
    assert!(style.text.code.contains("p { a { color: red } }"));
}

#[test]
fn options_that_contradict_each_other_are_refused() {
    let vue = "<script setup>\nconst a = 1\n</script>\n<template>{{ a }}</template>\n";
    for (path, options) in [
        (
            "Panel.vue",
            options(|options| {
                options.target = CompileFor::Server;
                options.vue.inline = Some(true);
            }),
        ),
        (
            "Panel.vue",
            options(|options| {
                options.target = CompileFor::Server;
                options.vue.backend = VueBackend::Vapor;
            }),
        ),
        (
            "Panel.svelte",
            options(|options| options.styles = StyleOutput::Authored),
        ),
    ] {
        let source = if path == "Panel.vue" { vue } else { "<p>a</p>" };
        let result = compile(&ComponentInput::new(path, source), NoFiles, &options);
        let Err(CompileError::Options { message }) = result else {
            panic!("{options:?} gave {result:?}");
        };
        assert!(!message.is_empty());
    }
}

/// What each option of a build does to a component: it changes the output, or
/// the compiler says that it cannot do it yet.
#[test]
fn every_option_changes_the_output_or_is_refused_by_name() {
    let vue = "<script setup>\nconst a = 1\n</script>\n<template><!-- note --><p>{{ a }}</p></template>\n<style scoped>p { margin: 0 }</style>\n";
    let svelte =
        "<script>\nlet { n = 0 } = $props()\n</script>\n<!-- note -->\n<div>  <p>{n}</p>  </div>\n";
    type Change = (&'static str, fn(&mut CompileOptions));
    let of_vue: [Change; 11] = [
        ("server", |it| it.target = CompileFor::Server),
        ("production", |it| it.production = true),
        ("component id", |it| {
            it.component_id = Some("panel".to_owned())
        }),
        ("vite", |it| it.hot_updates = HotUpdates::Vite),
        ("webpack", |it| it.hot_updates = HotUpdates::Webpack),
        ("authored", |it| it.styles = StyleOutput::Authored),
        ("vapor", |it| it.vue.backend = VueBackend::Vapor),
        ("inline", |it| it.vue.inline = Some(true)),
        ("comments", |it| it.vue.comments = Some(false)),
        ("runtime", |it| {
            it.vue.runtime_module = Some("my-vue".to_owned())
        }),
        ("server id", |it| {
            it.target = CompileFor::Server;
            it.ssr_module_id = Some("id-of-panel".to_owned());
        }),
    ];
    let of_svelte: [Change; 10] = [
        ("server", |it| it.target = CompileFor::Server),
        ("custom element", |it| it.custom_element = true),
        ("dev", |it| it.svelte.dev = true),
        ("runes", |it| it.svelte.runes = Some(true)),
        ("svg", |it| it.svelte.namespace = Some(SvelteNamespace::Svg)),
        ("mathml", |it| {
            it.svelte.namespace = Some(SvelteNamespace::MathMl)
        }),
        ("fragments", |it| {
            it.svelte.fragments = Some(SvelteFragments::Tree)
        }),
        ("comments", |it| it.svelte.preserve_comments = Some(true)),
        ("whitespace", |it| {
            it.svelte.preserve_whitespace = Some(true)
        }),
        ("version", |it| it.svelte.disclose_version = Some(false)),
    ];
    let effects = |path: &str, source: &str, changes: &[Change]| {
        let usual = outputs(&compiled(path, source, &CompileOptions::default()));
        let effect = |(name, change): &Change| {
            let mut options = CompileOptions::default();
            change(&mut options);
            let result = compile(&ComponentInput::new(path, source), NoFiles, &options);
            let effect = match result {
                Ok(found) if outputs(&found) == usual => "none".to_owned(),
                Ok(_) => "another output".to_owned(),
                Err(CompileError::Failed(failure)) => failure.diagnostics[0].code.clone(),
                Err(error) => panic!("{path} {name}: {error:?}"),
            };
            format!("{name}: {effect}")
        };
        changes.iter().map(effect).collect::<Vec<_>>()
    };
    let of_vue: Vec<_> = effects("Panel.vue", vue, &of_vue);
    let unlike = of_vue.iter().filter(|it| !it.ends_with(": another output"));
    assert_eq!(unlike.collect::<Vec<_>>(), Vec::<&String>::new());
    // A custom element reads its props from attributes, so it needs their types
    // in production as well.
    let typed = "<script setup lang=\"ts\">\ndefineProps<{ a: number }>()\n</script>\n<template>{{ a }}</template>\n";
    let has_types = |custom_element| {
        let options = options(|options| {
            options.production = true;
            options.custom_element = custom_element;
        });
        let compiled = compiled("Panel.vue", typed, &options);
        compiled.script.code.contains("type: Number")
    };
    assert_eq!([has_types(false), has_types(true)], [false, true]);
    assert_eq!(
        effects("Panel.svelte", svelte, &of_svelte),
        [
            "server: svelte-runtime-unsupported-server-generate",
            "custom element: another output",
            "dev: svelte-runtime-unsupported-dev-mode",
            // The component uses `$props()`, so it has runes already.
            "runes: none",
            "svg: svelte-runtime-unsupported-namespace",
            "mathml: svelte-runtime-unsupported-namespace",
            "fragments: another output",
            "comments: another output",
            "whitespace: another output",
            "version: another output",
        ]
    );
}
