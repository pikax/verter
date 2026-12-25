//! Virtual documents checked by a plain TypeScript program, which is given only
//! what the library supplies.
//!
//! The workspace's installed TypeScript and Vue are used. Without them the case
//! is skipped, unless `CI` or `VERTER_REQUIRE_TYPECHECKER` asks for it.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Value};
use verter_embed::{
    virtual_project, ComponentInput, FileAccess, OptionValue, VirtualProject,
    REQUIRED_COMPILER_OPTIONS,
};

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
defineProps<{ label: string }>()
const emit = defineEmits<{ picked: [n: number] }>()
defineSlots<{ default(props: { text: string }): unknown }>()
</script>
<template><button @click="emit('picked', 1)"><slot :text="label" /></button></template>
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

struct Disk;

impl FileAccess for Disk {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        std::fs::read(path).ok()
    }

    fn real_path(&self, path: &str) -> Option<String> {
        Some(spelled(&std::fs::canonicalize(path).ok()?))
    }
}

/// With forward slashes, and without the prefix Windows puts on real paths.
fn spelled(path: &Path) -> String {
    let path = path.to_str().expect("a UTF-8 path").replace('\\', "/");
    path.strip_prefix("//?/").unwrap_or(&path).to_owned()
}

fn required() -> bool {
    ["CI", "VERTER_REQUIRE_TYPECHECKER"].iter().any(|name| {
        std::env::var(name).is_ok_and(|value| !matches!(value.trim(), "" | "0" | "false"))
    })
}

/// The workspace package that declares both Vue and a TypeScript with a
/// JavaScript interface.
fn installed() -> Option<PathBuf> {
    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/example");
    let modules = package.join("node_modules");
    let found = modules.join("typescript/lib/typescript.js").is_file()
        && modules.join("vue/package.json").is_file();
    assert!(found || !required(), "run `pnpm install` for this case");
    found.then(|| package.canonicalize().expect("the package exists"))
}

fn check(typescript: &Path, project: &VirtualProject) -> Value {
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
    let payload = json!({
        "options": options,
        "documents": documents.collect::<Vec<_>>(),
        "files": files.collect::<Vec<_>>(),
        "imports": imports.collect::<Vec<_>>(),
    });

    let mut node = Command::new("node")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/typescript_host.cjs"))
        .arg(typescript)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("node starts");
    let mut stdin = node.stdin.take().expect("piped");
    stdin
        .write_all(payload.to_string().as_bytes())
        .expect("the host reads its input");
    drop(stdin);
    let output = node.wait_with_output().expect("the host ends");
    assert!(output.status.success(), "the host failed");
    serde_json::from_slice(&output.stdout).expect("the host prints JSON")
}

#[test]
fn a_plain_typescript_program_checks_components_and_its_errors_map_back() {
    let Some(package) = installed() else {
        eprintln!("skipped: TypeScript and Vue are not installed");
        return;
    };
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

    let answer = check(
        &package.join("node_modules/typescript/lib/typescript.js"),
        &project,
    );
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
            let original = document
                .to_original(generated)
                .unwrap_or_else(|| panic!("written nowhere: {diagnostic}"));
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
