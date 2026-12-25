//! What a type host answers about the files of a project, with each kind of
//! TypeScript compiler.
//!
//! The project's own files are in memory; Vue and the compilers are the ones
//! installed in the workspace. Without them the cases are skipped, unless `CI`
//! or `VERTER_REQUIRE_TYPECHECKER` asks for them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};

use verter_embed::{
    Answer, Compiler, CompilerKind, Declaration, FileAccess, Place, Query, QueryKind,
    RequestOptions, SelectedSignature, TypeHost, TypeHostOptions, Unavailable,
};

use super::support::{assert_lines, installed, required, spelled, Disk};

/// The files of a project, by path, in front of those on disk.
#[derive(Clone, Default)]
pub(crate) struct Overlay(Arc<BTreeMap<String, String>>);

impl Overlay {
    pub(crate) fn new<const N: usize>(root: &str, files: [(&str, &str); N]) -> Self {
        let files = files.map(|(name, text)| (format!("{root}/{name}"), text.to_owned()));
        Self(Arc::new(files.into_iter().collect()))
    }
}

impl FileAccess for Overlay {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        match self.0.get(path) {
            Some(text) => Some(text.clone().into_bytes()),
            None => Disk.read_file(path),
        }
    }

    fn real_path(&self, path: &str) -> Option<String> {
        match self.0.contains_key(path) {
            true => Some(path.to_owned()),
            false => Disk.real_path(path),
        }
    }
}

/// The Node.js binary itself, and not a script that looks for one.
pub(crate) fn node() -> &'static Path {
    static NODE: OnceLock<PathBuf> = OnceLock::new();
    NODE.get_or_init(|| {
        let mut asked = Command::new("node");
        asked.args(["-p", "process.execPath"]);
        let output = asked.output().expect("node starts");
        PathBuf::from(String::from_utf8(output.stdout).expect("a path").trim())
    })
}

/// The compiler of `kind` the workspace has, outside every project tested.
pub(crate) fn compiler(kind: CompilerKind) -> Option<Compiler> {
    match kind {
        CompilerKind::Classic => {
            let package = installed()?.join("node_modules/typescript");
            let package = package.canonicalize().expect("the package exists");
            Some(Compiler::classic(spelled(&package), node()))
        }
        CompilerKind::Native => {
            let modules = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../node_modules");
            let platform = match std::env::consts::OS {
                "macos" => "darwin",
                "windows" => "win32",
                other => other,
            };
            let arch = match std::env::consts::ARCH {
                "x86_64" => "x64",
                "aarch64" => "arm64",
                other => other,
            };
            let binary = modules.join("typescript").canonicalize().ok();
            let binary = binary.map(|package| {
                let name = format!("tsc{}", std::env::consts::EXE_SUFFIX);
                let platform = format!("@typescript/typescript-{platform}-{arch}/lib");
                package.with_file_name(platform).join(name)
            });
            let binary = binary.filter(|binary| binary.is_file());
            assert!(
                binary.is_some() || !required(),
                "run `pnpm install` for this case"
            );
            Some(Compiler::native(spelled(&binary?)))
        }
        other => panic!("the case does not know {other:?}"),
    }
}

/// A host's options, with the least environment its processes need.
pub(crate) fn options(root: &str, compiler: Compiler) -> TypeHostOptions {
    let options = TypeHostOptions::new(root, compiler);
    match std::env::var("SystemRoot") {
        Ok(system) if cfg!(windows) => options.env("SystemRoot", system),
        _ => options,
    }
}

const APP: &str = r#"<script setup lang="ts">
import { ref } from 'vue'
import Child from './Child.vue'
import { User, pick } from './models'
import { far } from '@/deep/far'
const user = new User('😀é')
const count = ref(1)
const picked = pick(2)
const named = pick('two')
const answer = far
defineProps<{ title: string }>()
const emit = defineEmits<{ save: [id: number] }>()
</script>
<template>
  <p :title="title">😀 {{ user.greet('x') }} {{ count }} {{ picked + named }}</p>
  <Child :label="user.name" @picked="(n) => emit('save', n)" />
</template>
"#;

const CHILD: &str = r#"<script setup lang="ts">
defineProps<{ label: string }>()
defineEmits<{ picked: [n: number] }>()
</script>
<template><b>{{ label }}</b></template>
"#;

/// With a byte order mark, and characters every encoding counts differently
/// before what is asked about.
const MODELS: &str = "\u{feff}/** 😀é */\r\nexport class User {\r\n  \
    constructor(readonly name: string) {}\r\n  \
    greet(to: string): string { return to + this.name }\r\n}\r\n\
    export function pick(n: number): number\r\n\
    export function pick(s: string): string\r\n\
    export function pick(value: any): any { return value }\r\n";

const FAR: &str = "export const far = { deep: true }\n";

/// The plugin does not exist: naming it must not matter.
const CONFIGURATION: &str = r#"{
  // As a project has it.
  "compilerOptions": {
    "strict": true, "target": "es2022", "module": "MODULE", "types": [],
    "paths": { "@/*": ["./*"] },
    "plugins": [{ "name": "no-such-plugin" }],
  },
}"#;

const HIDDEN: &str = "<script setup lang=\"ts\">const own = 1</script>\n";

/// The files asked about and how answers are shown.
struct Project {
    root: String,
    files: Overlay,
}

impl Project {
    fn new(module: &str) -> Option<Self> {
        let root = spelled(&installed()?);
        let files = Overlay::new(
            &format!("{root}/virtual-app"),
            [
                ("tsconfig.json", &CONFIGURATION.replace("MODULE", module)),
                ("App.vue", APP),
                ("Child.vue", CHILD),
                ("models.ts", MODELS),
                ("deep/far.ts", FAR),
                ("Hidden.vue", HIDDEN),
                ("Hidden.vue.ts", "export default {}\n"),
                ("Other.svelte", "<script>let a = 1</script>"),
            ],
        );
        Some(Self { root, files })
    }

    fn start(&self, kind: CompilerKind) -> Option<TypeHost> {
        let options = options(&self.root, compiler(kind)?);
        Some(TypeHost::start(options, self.files.clone()).expect("the host starts"))
    }

    fn text(&self, path: &str) -> &str {
        &self.files.0[path]
    }

    /// The query about the character after `|` in `spot`, a piece of the file
    /// that occurs once.
    fn at(&self, kind: QueryKind, name: &str, spot: &str) -> Query {
        let path = format!("{}/virtual-app/{name}", self.root);
        let (before, after) = spot.split_once('|').expect("a mark");
        let piece = format!("{before}{after}");
        let mut found = self.text(&path).match_indices(&piece);
        let (start, _) = found.next().unwrap_or_else(|| panic!("no {piece:?}"));
        assert_eq!(found.next(), None, "{piece:?} occurs more than once");
        Query::new(path, start + before.len(), kind)
    }

    /// `file:line name in whole declaration`.
    fn declaration(&self, declaration: &Declaration) -> String {
        match &declaration.name {
            Place::Original {
                path, range, exact, ..
            } => {
                let name = path.rsplit('/').next().expect("a name");
                let Some(text) = self.files.0.get(path) else {
                    return format!("installed {name}");
                };
                let line = text[..range.start].matches('\n').count() + 1;
                let whole = declaration.range.map(|range| range.slice(text));
                let whole = whole.map_or("-", |whole| whole.lines().next().unwrap_or(""));
                let mark = if *exact { "" } else { " (not exact)" };
                format!("{name}:{line} {}{mark} in {whole}", range.slice(text))
            }
            Place::Generated { component, .. } => format!("generated for {component}"),
            other => format!("{other:?}"),
        }
    }

    fn shown(&self, answer: &Answer) -> String {
        match answer {
            Answer::Definition(found) => {
                let found: Vec<_> = found.iter().map(|one| self.declaration(one)).collect();
                found.join("; ")
            }
            Answer::Type(text) => text.clone().unwrap_or_else(|| "no type".to_owned()),
            Answer::Signature(None) => "no signature".to_owned(),
            Answer::Signature(Some(SelectedSignature {
                text, declaration, ..
            })) => {
                let declaration = declaration.as_ref().map(|one| self.declaration(one));
                format!(
                    "{} @ {}",
                    text.as_deref().unwrap_or("-"),
                    declaration.as_deref().unwrap_or("-")
                )
            }
            other => format!("{other:?}"),
        }
    }
}

const SPOTS: &[(QueryKind, &str, &str)] = {
    use QueryKind::{Definition, Signature, Type};
    &[
        // A member of a typed object in a template expression.
        (Definition, "App.vue", "user.|greet"),
        (Definition, "App.vue", "user.gree|t"),
        (Signature, "App.vue", "user.|greet"),
        (Type, "App.vue", "user.|greet"),
        // An overloaded function.
        (Signature, "App.vue", "|pick(2)"),
        (Signature, "App.vue", "|pick('two')"),
        (Definition, "App.vue", "|pick(2)"),
        // An imported component: its tag, a prop and an event.
        (Definition, "App.vue", "<|Child"),
        (Signature, "App.vue", "<|Child"),
        (Definition, "App.vue", ":|label"),
        (Definition, "App.vue", "@|picked"),
        (Type, "App.vue", "(|n) =>"),
        // Names of the script, seen from the template.
        (Definition, "App.vue", "{{ |count"),
        (Type, "App.vue", "{{ |count"),
        (Definition, "App.vue", "=\"|title"),
        (Type, "App.vue", "=\"|title"),
        (Definition, "App.vue", "|picked + named"),
        (Type, "App.vue", "+ |named"),
        // Through an alias of the configuration, and from Vue.
        (Definition, "App.vue", "answer = |far"),
        (Type, "App.vue", "answer = |far"),
        (Definition, "App.vue", "count = |ref"),
        // Plain modules.
        (Definition, "models.ts", "this.|name"),
        (Type, "models.ts", "this.|name"),
        (Type, "deep/far.ts", "|deep"),
        // Nothing is there.
        (Definition, "App.vue", "|<p"),
        (Type, "App.vue", "|<p"),
        (Signature, "App.vue", "{{ |count"),
        // Not answered.
        (Definition, "Other.svelte", "let |a"),
        (Definition, "Hidden.vue", "const |own"),
    ]
};

const EXPECTED: &str = r#"
        Definition user.|greet -> models.ts:4 greet in greet(to: string): string { return to + this.name }
        Definition user.gree|t -> models.ts:4 greet in greet(to: string): string { return to + this.name }
        Signature user.|greet -> (to: string): string @ models.ts:4 greet in greet(to: string): string { return to + this.name }
        Type user.|greet -> (to: string) => string
        Signature |pick(2) -> (n: number): number @ models.ts:6 pick in export function pick(n: number): number
        Signature |pick('two') -> (s: string): string @ models.ts:7 pick in export function pick(s: string): string
        Definition |pick(2) -> models.ts:6 pick in export function pick(n: number): number; models.ts:7 pick in export function pick(s: string): string; models.ts:8 pick in export function pick(value: any): any { return value }
        Definition <|Child -> Child.vue:1  (not exact) in <script setup lang="ts">
        Signature <|Child -> - @ Child.vue:1  (not exact) in <script setup lang="ts">
        Definition :|label -> Child.vue:2 label in label: string
        Definition @|picked -> Unsupported
        Type (|n) => -> number
        Definition {{ |count -> App.vue:7 count in count = ref(1)
        Type {{ |count -> number
        Definition ="|title -> App.vue:11 title in title: string
        Type ="|title -> string
        Definition |picked + named -> App.vue:8 picked in picked = pick(2)
        Type + |named -> string
        Definition answer = |far -> far.ts:1 far in far = { deep: true }
        Type answer = |far -> { deep: boolean; }
        Definition count = |ref -> installed reactivity.d.ts; installed reactivity.d.ts
        Definition this.|name -> models.ts:3 name in readonly name: string
        Type this.|name -> string
        Type |deep -> boolean
        Definition |<p -> 
        Type |<p -> no type
        Signature {{ |count -> no signature
        Definition let |a -> Unsupported
        Definition const |own -> Unavailable(HiddenBy { path: "/virtual-app/Hidden.vue.ts" })
        Type - -> User
        Type - -> Unavailable(InvalidOffset)
        Type - -> Unavailable(InvalidOffset)
        Type - -> Unavailable(FileNotFound)
        Type - -> Unavailable(OutsideRoot)
        Type - -> Unsupported
"#;

fn answers_are_in_the_files_as_written(kind: CompilerKind, module: &str) {
    let Some(project) = Project::new(module) else {
        eprintln!("skipped: TypeScript and Vue are not installed");
        return;
    };
    let Some(host) = project.start(kind) else {
        eprintln!("skipped: this TypeScript is not installed");
        return;
    };
    let mut queries: Vec<Query> = SPOTS
        .iter()
        .map(|&(kind, name, spot)| project.at(kind, name, spot))
        .collect();
    let app = &format!("{}/virtual-app/App.vue", project.root);
    let emoji = APP.find('😀').expect("one is there");
    queries.extend([
        Query::type_at(
            "virtual-app/models.ts",
            MODELS.find("User").expect("a class"),
        ),
        Query::type_at(app, emoji + 1),
        Query::type_at(app, APP.len()),
        Query::type_at("virtual-app/Missing.vue", 0),
        Query::type_at("../elsewhere.ts", 0),
        Query::type_at("notes.md", 0),
    ]);
    let answers = host
        .query(&queries, &RequestOptions::new())
        .expect("every query is answered");
    let lines: Vec<String> = queries
        .iter()
        .zip(&answers)
        .enumerate()
        .map(|(index, (query, answer))| {
            let spot = SPOTS.get(index).map_or("-", |(_, _, spot)| spot);
            let answer = project.shown(answer).replace(&project.root, "");
            format!("{:?} {spot} -> {answer}", query.kind)
        })
        .collect();
    assert_lines(&lines, EXPECTED);

    // One at a time and in another order, the answers are the same.
    for (query, answer) in queries.iter().zip(&answers).rev() {
        let alone = host.query_one(query, &RequestOptions::new());
        assert_eq!(alone.as_ref(), Ok(answer), "{query:?}");
    }
}

#[test]
fn a_classic_compiler_answers_in_the_files_as_written() {
    answers_are_in_the_files_as_written(CompilerKind::Classic, "esnext");
}

#[test]
fn a_native_compiler_answers_in_the_files_as_written() {
    answers_are_in_the_files_as_written(CompilerKind::Native, "esnext");
}

/// A script that declares a name for every file of its program is seen from the
/// files whose program holds it, and never because it was asked about too.
#[test]
fn what_a_file_sees_does_not_depend_on_what_else_is_asked() {
    let root = if cfg!(windows) { "c:/none" } else { "/none" };
    let files = Overlay::new(
        root,
        [
            ("globals.d.ts", "declare const everywhere: number\n"),
            ("uses.ts", "export const seen = everywhere\n"),
        ],
    );
    let globals = Query::type_at("globals.d.ts", 14);
    let uses = Query::type_at("uses.ts", 13);
    let text = |answer: &str| Answer::Type(Some(answer.to_owned()));
    for kind in [CompilerKind::Classic, CompilerKind::Native] {
        let Some(compiler) = compiler(kind) else {
            eprintln!("skipped: a {kind:?} TypeScript is not installed");
            continue;
        };
        let options = options(root, compiler);
        let none = RequestOptions::new();

        let host = TypeHost::start(options.clone(), files.clone()).expect("the host starts");
        let queries = [uses.clone(), globals.clone(), uses.clone()];
        let together = host.query(&queries, &none);
        let expected = vec![text("any"), text("number"), text("any")];
        assert_eq!(together, Ok(expected), "{kind:?}: together");
        let alone = host.query_one(&uses, &none);
        assert_eq!(alone, Ok(text("any")), "{kind:?}: afterwards");

        let options = options.program_files(["globals.d.ts"]);
        let host = TypeHost::start(options, files.clone()).expect("the host starts");
        let alone = host.query_one(&uses, &none);
        assert_eq!(alone, Ok(text("number")), "{kind:?}: in its program");
    }
}

/// Where imports are found the way Node.js does, which needs the extensions
/// this project leaves out, a document's own imports still resolve.
#[test]
fn a_configuration_with_node_resolution_is_answered() {
    let Some(project) = Project::new("nodenext") else {
        eprintln!("skipped: TypeScript and Vue are not installed");
        return;
    };
    for kind in [CompilerKind::Classic, CompilerKind::Native] {
        let Some(host) = project.start(kind) else {
            continue;
        };
        let queries = [
            project.at(QueryKind::Definition, "App.vue", ":|label"),
            project.at(QueryKind::Signature, "App.vue", "count = |ref"),
        ];
        let answers = host
            .query(&queries, &RequestOptions::new())
            .expect("every query is answered");
        let lines: Vec<String> = answers.iter().map(|answer| project.shown(answer)).collect();
        assert_eq!(lines[0], "Child.vue:2 label in label: string", "{kind:?}");
        assert!(lines[1].contains("@ installed"), "{kind:?}: {}", lines[1]);
    }
}

#[test]
fn capabilities_tell_what_runs_and_what_is_answered() {
    let Some(project) = Project::new("esnext") else {
        eprintln!("skipped: TypeScript and Vue are not installed");
        return;
    };
    for (kind, major) in [(CompilerKind::Classic, "6."), (CompilerKind::Native, "7.")] {
        let Some(host) = project.start(kind) else {
            continue;
        };
        let capabilities = host.capabilities();
        assert_eq!(capabilities.compiler, kind);
        assert!(
            capabilities.version.starts_with(major),
            "{}",
            capabilities.version
        );
        assert_eq!(capabilities.allowed, Default::default());
        let queries = |extension: &str| {
            let mut files = capabilities.files.iter();
            let file = files.find(|file| file.extension == extension);
            file.expect("the extension is listed").queries
        };
        let every = [QueryKind::Definition, QueryKind::Type, QueryKind::Signature];
        assert_eq!(queries(".vue"), every);
        assert_eq!(queries(".ts"), every);
        // What is not listed is answered as unsupported.
        assert_eq!(queries(".svelte"), []);
        let svelte = project.at(QueryKind::Type, "Other.svelte", "let |a");
        let answer = host.query_one(&svelte, &RequestOptions::new());
        assert_eq!(answer, Ok(Answer::Unsupported));
        let outside = Query::type_at("../elsewhere.ts", 0);
        let answer = host.query_one(&outside, &RequestOptions::new());
        assert_eq!(answer, Ok(Answer::Unavailable(Unavailable::OutsideRoot)));
    }
}
