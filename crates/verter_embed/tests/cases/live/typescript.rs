//! Virtual documents checked by a plain TypeScript program, which is given only
//! what the library supplies.
//!
//! The workspace's installed TypeScript and Vue are used.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{json, Value};
use verter_embed::{
    virtual_project, Answer, CompilerKind, ComponentInput, OptionValue, Query, RequestOptions,
    TypeHost, VirtualProject, REQUIRED_COMPILER_OPTIONS,
};
use verter_session::CompileProfile;

use super::super::aliases::{assert_leads, programs, IMPORTER};
use super::super::combined;
use super::super::companion::{companion, reserved_word_shorthands};
use super::super::support::{options, original, spelled, Disk, Overlay};
use super::{compiler, installed};

const APP: &str = r#"<script setup lang="ts" generic="T extends string">
import { ref, computed } from 'vue'
import Child from './Child.vue'
import Legacy from './Legacy.vue'
import { double } from './math'
defineProps<{ title: string; kind?: T }>()
const emit = defineEmits<{ save: [id: number] }>()
const count = ref(1)
const note = ref('')
const twice = computed(() => double(count.value))
const items = [{ id: 1, name: '😀é' }]
</script>
<template>
  <section :title="title" @click="count++">
    <Child v-for="item in items" :key="item.id" :label="item.name" @picked="(n) => emit('save', n)">
      <template #default="{ text }">{{ text.toUpperCase() }} {{ twice.toFixed(1) }}</template>
    </Child>
    <Legacy v-if="count > 1" v-model="count" msg="hi" />
    <slot name="footer" :total="twice" />
    <input v-model="note" />
  </section>
</template>
<style scoped>
section { width: v-bind(count) }
</style>
"#;

const CHILD: &str = r#"<script setup lang="ts">
defineProps<{ label: string; class?: string }>()
const emit = defineEmits<{ picked: [n: number] }>()
defineSlots<{ default(props: { text: string }): unknown }>()
</script>
<template><button :class @click="emit('picked', 1)"><slot :text="label" /></button></template>
"#;

const LEGACY: &str = r#"<script>
export default {
  props: { msg: String, modelValue: Number },
  emits: ['update:modelValue'],
  data() { return { n: 1 } },
}
</script>
<template><p>{{ msg }} {{ n + 1 }}</p></template>
"#;

/// Each mistake stands after characters that UTF-8 and UTF-16 count
/// differently.
const BROKEN: &str = r#"<script setup lang="ts">
import Child from './Child.vue'
const user = { name: '😀é' }
const wrong: number = 'text'
</script>
<template>
  <p>😀 {{ user.name }} {{ user.nmae }}</p>
  <Child :label="user" @picked="(n) => n.trim()" />
</template>
"#;

const MATH: &str = "export const double = (n: number): number => n * 2\n";

/// What `typescript_host.cjs` reads: `project`, and the options it needs.
pub(super) fn program(project: &VirtualProject) -> Value {
    let mut options = json!({ "strict": true, "module": "esnext", "checkJs": true });
    for option in REQUIRED_COMPILER_OPTIONS {
        options[option.name] = match option.value {
            OptionValue::Bool(value) => json!(value),
            OptionValue::Includes(values) => json!(values),
            other => panic!("the host does not know {other:?}"),
        };
    }
    let documents = project.documents.iter().map(|d| (&d.file_name, &d.text));
    let files = project.files.iter().map(|f| (&f.path, &*f.text));
    let imports = project.imports.iter().map(|import| {
        let target = import.target.as_ref();
        json!([
            import.importer,
            format!("{:?}", import.kind),
            import.specifier,
            target.map(|target| &target.file_name),
            target.is_some_and(|target| target.package),
        ])
    });
    json!({
        "options": options,
        "roots": project.roots,
        "documents": documents.collect::<Vec<_>>(),
        "files": files.collect::<Vec<_>>(),
        "imports": imports.collect::<Vec<_>>(),
    })
}

pub(super) fn check(package: &Path, program: &Value) -> Value {
    run(package, "typescript_host.cjs", program)
}

/// What the script `name` of the fixtures prints for `input`, with the
/// TypeScript of `package`.
fn run(package: &Path, name: &str, input: &Value) -> Value {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut node = Command::new("node")
        .arg(fixtures.join(name))
        // Node does not take the way Windows spells a canonical path.
        .arg(spelled(package) + "/node_modules/typescript/lib/typescript.js")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("node starts");
    let mut stdin = node.stdin.take().expect("piped");
    stdin
        .write_all(input.to_string().as_bytes())
        .expect("the host reads its input");
    drop(stdin);
    let output = node.wait_with_output().expect("the host ends");
    assert!(output.status.success(), "the host failed");
    serde_json::from_slice(&output.stdout).expect("the host prints JSON")
}

/// The table the library is held to in the gate says what TypeScript does.
#[test]
fn the_table_of_aliases_is_what_typescript_answers() {
    let programs = programs();
    let input = programs.iter().map(|program| {
        let specifiers = program.expected.iter().map(|(specifier, _)| specifier);
        json!({
            "options": program.options,
            "files": program.files,
            "importer": IMPORTER,
            "specifiers": specifiers.collect::<Vec<_>>(),
        })
    });
    let answer = run(&installed(), "resolve_modules.cjs", &input.collect());
    let answer: Vec<Vec<String>> = serde_json::from_value(answer).expect("lists of files");
    assert_eq!(answer.len(), programs.len());
    for (program, targets) in programs.iter().zip(answer) {
        let specifiers = program
            .expected
            .iter()
            .map(|(specifier, _)| specifier.clone());
        assert_leads(program, &specifiers.zip(targets).collect::<Vec<_>>());
    }
}

/// So do the tables of the programs that share files. TypeScript walks each
/// program from its roots, and is told neither the tables nor what the library
/// found.
#[test]
fn the_tables_of_programs_that_share_files_are_what_typescript_answers() {
    let texts: serde_json::Map<_, _> = combined::typescript_files()
        .into_iter()
        .map(|(path, text)| (path, json!(text)))
        .collect();
    let programs = combined::programs();
    let input = programs.iter().map(|program| {
        json!({
            "configuration": program.configuration,
            "roots": program.roots(),
            "files": texts,
        })
    });
    let answer = run(&installed(), "walk_programs.cjs", &input.collect());
    let answer: Vec<Vec<String>> = serde_json::from_value(answer).expect("lists of imports");
    assert_eq!(answer.len(), programs.len());
    for (program, found) in programs.iter().zip(&answer) {
        program.assert_imports(found);
    }
}

#[test]
fn a_plain_typescript_program_checks_components_and_its_errors_map_back() {
    let package = installed();
    let root = spelled(&package);
    let at = |name: &str| format!("{root}/virtual-app/{name}");
    // None of these is on disk; Vue is.
    let sources = [
        (at("App.vue"), APP),
        (at("Broken.vue"), BROKEN),
        (at("Child.vue"), CHILD),
        (at("Legacy.vue"), LEGACY),
        (at("math.ts"), MATH),
    ];
    let inputs = sources
        .each_ref()
        .map(|(path, text)| ComponentInput::new(path, text).with_root(&root));
    let project = virtual_project(&inputs, Disk).expect("the project");
    assert!(project.documents.iter().all(|document| document.complete));

    let answer = check(&package, &program(&project));
    assert_eq!(answer["unknown"], json!([]), "imports nobody resolved");

    let broken = at("Broken.vue");
    let document = project
        .documents
        .iter()
        .find(|document| document.path == broken)
        .expect("the document");
    let offsets = document.offsets();
    let reported: Vec<_> = answer["diagnostics"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|diagnostic| {
            assert_eq!(
                diagnostic["file"], document.file_name,
                "only the broken component has errors: {diagnostic}"
            );
            let number = |name: &str| diagnostic[name].as_u64().expect("a number") as usize;
            let (start, length) = (number("start"), number("length"));
            let generated = offsets
                .range_to_bytes(start..start + length)
                .expect("a range of the document");
            let original = original(document.to_original(generated));
            let before = &BROKEN[..original.range.start];
            let line = before.rsplit('\n').next().expect("a line");
            (number("code"), line, original.range.slice(BROKEN))
        })
        .collect();
    assert_eq!(
        reported,
        [
            (2322, "const ", "wrong"),
            (2339, "  <p>😀 {{ user.name }} {{ user.", "nmae"),
            (2322, "  <Child :", "label"),
            (2339, "  <Child :label=\"user\" @picked=\"(n) => n.", "trim"),
        ]
    );
}

/// The names a template uses without importing them are declared by files the
/// configuration names, and nothing imports those. What TypeScript itself makes
/// of the configuration decides which of them there are.
#[test]
fn a_plain_typescript_program_knows_the_globals_the_configuration_declares() {
    let package = installed();
    let package_root = spelled(&package);
    let root = format!("{package_root}/virtual-globals");
    let uses = "<script setup lang=\"ts\">\nconst total: number = fromFiles + fromInclude + fromReference + fromTypeRoot\nconst outside = fromPackage\nconst wrong: string = fromFiles\n</script>\n<template>{{ total }} {{ wrong }} {{ outside }}</template>";
    let reads =
        "/// <reference types=\"referred\" />\nconst a = fromTypeRoot, b = fromReference, c = fromPackage\n";
    let files = Overlay::new(
        &root,
        [
            (
                "tsconfig.json",
                r#"{ "extends": "./shared/base.json", "files": ["App.vue", "globals.d.ts"], "include": ["env.d.ts"], "compilerOptions": { "types": ["ambient", "app-env"] } }"#,
            ),
            (
                "shared/base.json",
                r#"{ "compilerOptions": { "typeRoots": ["./typings"] } }"#,
            ),
            (
                "shared/typings/app-env/index.d.ts",
                "declare const fromTypeRoot: number\n",
            ),
            // Installed under the same name, and not what is meant.
            (
                "node_modules/app-env/index.d.ts",
                "declare const fromTypeRoot: { unrelated: true }\n",
            ),
            ("globals.d.ts", "declare const fromFiles: number\n"),
            (
                "env.d.ts",
                "/// <reference types=\"referred\" />\ndeclare const fromInclude: number\n",
            ),
            (
                "node_modules/referred/index.d.ts",
                "declare const fromReference: number\n",
            ),
            ("reads.ts", reads),
            // Installed, and in no configured type root.
            (
                "node_modules/ambient/package.json",
                r#"{ "types": "index.d.ts" }"#,
            ),
            (
                "node_modules/ambient/index.d.ts",
                "declare const fromPackage: number\n",
            ),
        ],
    );
    let app = format!("{root}/App.vue");
    let input = ComponentInput::new(&app, uses).with_root(&package_root);
    let project = virtual_project(&[input], files.clone()).expect("the project");
    let answer = check(&package, &program(&project));
    assert_eq!(answer["unknown"], json!([]), "imports nobody resolved");
    let reported: Vec<_> = answer["diagnostics"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|diagnostic| (&diagnostic["code"], &diagnostic["message"]))
        .collect();
    assert_eq!(
        reported,
        [
            // An entry of `types` the program itself is not told of.
            (
                &json!(2688),
                &json!("Cannot find type definition file for 'ambient'.")
            ),
            (&json!(2304), &json!("Cannot find name 'fromPackage'.")),
            (
                &json!(2322),
                &json!("Type 'number' is not assignable to type 'string'.")
            )
        ]
    );

    let file = format!("{root}/reads.ts");
    let queries = ["a =", "b =", "c ="]
        .map(|name| Query::type_at(&file, reads.find(name).expect("it is declared")));
    for kind in [CompilerKind::Classic, CompilerKind::Native] {
        let host = TypeHost::start(options(&package_root, compiler(kind)), files.clone());
        let answers = host
            .expect("it starts")
            .query(&queries, &RequestOptions::new());
        let expected = ["number", "number", "any"].map(|ty| Answer::Type(Some(ty.to_owned())));
        assert_eq!(answers.as_deref(), Ok(&expected[..]), "{kind:?}");
    }
}

/// The IDE document of a component re-exports the component from its companion
/// module. A module that uses the component sees its type only when that
/// re-export leads somewhere; otherwise the component is `any` and is assigned
/// to anything.
#[test]
fn the_re_export_of_an_ide_document_leads_to_the_companion_module() {
    let package = installed();
    let directory = format!("{}/virtual-companions", spelled(&package));
    let uses = format!("{directory}/uses.ts");
    let vue = [ComponentInput::new(&uses, "import 'vue'\n")];
    let project = virtual_project(&vue, Disk).expect("the project");
    let vue = project
        .imports
        .iter()
        .find(|import| import.importer == uses && import.specifier == "vue")
        .and_then(|import| import.target.as_ref())
        .expect("Vue has types");

    let mut program = program(&project);
    program["options"]["jsx"] = json!("preserve");
    let mut documents = Vec::new();
    let mut imports = program["imports"].as_array().expect("a list").clone();
    let mut text = String::new();
    let mut expected = Vec::new();
    let profile = CompileProfile::default();
    let (host, ids) = reserved_word_shorthands();
    for id in &ids {
        assert!(
            host.ensure_ide_compiled(id, &profile).expect("compiles"),
            "{id} has no IDE document"
        );
        let ide = host.get_ide(id, &profile).expect("the IDE document");
        let extension = if ide.is_jsx { "jsx" } else { "tsx" };
        let document = format!("{directory}{id}.{extension}");
        let module = format!("{directory}{id}.verter.ts");
        let code = companion(&host, id, &profile).expect("the companion module");

        for importer in [&document, &module] {
            imports.push(json!([importer, "Module", "vue", vue.file_name, true]));
        }
        let re_exported = format!(".{id}.verter.js");
        imports.push(json!([document, "Module", re_exported, module, false]));
        imports.push(json!([uses, "Module", format!(".{id}"), document, false]));
        documents.push(json!([document, ide.code.to_string()]));
        documents.push(json!([module, code]));

        let name = id.trim_start_matches('/').trim_end_matches(".vue");
        text.push_str(&format!("import {name} from '.{id}'\n"));
        text.push_str("export const ");
        expected.push((2322, text.len() as u64));
        text.push_str(&format!("wrong{name}: string = {name}\n"));
    }
    documents.push(json!([uses, text]));
    program["roots"] = documents
        .iter()
        .map(|document| document[0].clone())
        .collect();
    program["documents"] = json!(documents);
    program["imports"] = json!(imports);
    // The module that names Vue above gives way to the one using components.
    let files = program["files"].as_array_mut().expect("a list");
    files.retain(|file| file[0] != uses.as_str());

    let answer = check(&package, &program);
    let reported: Vec<_> = answer["diagnostics"]
        .as_array()
        .expect("a list")
        .iter()
        .filter(|diagnostic| diagnostic["file"] == uses.as_str())
        .map(|diagnostic| {
            let number = |name: &str| diagnostic[name].as_u64().expect("a number");
            (number("code"), number("start"))
        })
        .collect();
    assert_eq!(reported, expected, "{answer:#}");
}
