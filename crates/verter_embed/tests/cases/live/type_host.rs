//! What a type host answers about the files of a project, with each kind of
//! TypeScript compiler.
//!
//! The project's own files are in memory; Vue and the compilers are the ones
//! installed in the workspace.

use verter_embed::{
    edit_targets, Answer, CompilerKind, Declaration, Location, Query, QueryKind, RequestOptions,
    SelectedSignature, TypeHost, Unavailable,
};

use super::super::support::{assert_lines, options, spelled, Overlay};
use super::{compiler, installed};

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
    "strict": true, "target": "es2022", "module": "MODULE", "types": [], "allowJs": true,
    "paths": { "@/*": ["./*"] },
    "plugins": [{ "name": "no-such-plugin" }],
  },
}"#;

/// A function written as the default of a name taken out of an object.
const HOOKS: &str = "export function use({ onDone = () => {}, end: onEnd = () => {} } = {}) \
    { onDone(); onEnd() }\n";

/// Functions without a name of their own, some assigned to a name and some only
/// written after one.
const FUNCTIONS: &str = "\
declare const enabled: true
declare const held: { none: undefined, kept: () => number }
const guarded = enabled && function () { return 1 }
const fallback = held.none || function () { return 2 }
const missing = held.none ?? (enabled, function () { return 3 })
let later: () => number
const assigned = (later = function () { return 4 })
const filled = (held.none ??= function () { return 5 })
const member = (held.kept = function () { return 6 })
const element = (held['kept'] = function () { return 7 })
guarded(); fallback(); missing(); assigned(); filled(); member(); element()
";

/// Names that belong to the language.
const NAMES: &str = "\
function bound(this: { id: number }) { return this.id }
declare global { interface Everywhere { id: number } }
export { nowhere as default }
";

/// Objects whose keys a type expects, beside keys only the literal has.
const KEYS: &str = "\
const checked = { ready: () => 1, inner: { deep: () => 2 } } satisfies { ready: unknown, inner: { deep: unknown } }
const record = { loose: () => 3 } satisfies Record<string, unknown>
declare function same<T extends object>(value: T): T
const kept = same({ inferred: () => 4 })
checked.ready(); checked.inner.deep(); record.loose(); kept.inferred()
";

/// What a module of Node.js exports as a whole, and the names of another.
const WHOLE: &str = "module.exports = function () { return 1 }\nmodule.exports()\n";
const NAMED: &str = "\
exports.run = function () { return 1 }
exports.run()
exports.default = () => 2
exports.default()
exports['quoted'] = () => 3
exports.quoted()
";

/// Members a script defines, those of a class of old among them.
const DEFINED: &str = "\
Object.defineProperty(exports, 'arrow', { value: () => 1 })
Object.defineProperty(exports, 'method', { value() { return 2 } })
Object.defineProperty(exports, 'own', { value: function named() { return 3 } })
exports.arrow(); exports.method(); exports.own()
function Old() {}
Old.prototype = { go() { return 4 } }
Old['quoted'] = () => 5
Old.quoted()
const based = { __proto__: null }
based.__proto__
";

const HIDDEN: &str = "<script setup lang=\"ts\">const own = 1</script>\n";

/// The files asked about and how answers are shown.
struct Project {
    root: String,
    files: Overlay,
}

impl Project {
    fn new(module: &str) -> Self {
        let root = spelled(&installed());
        let files = Overlay::new(
            &format!("{root}/virtual-app"),
            [
                ("tsconfig.json", &CONFIGURATION.replace("MODULE", module)),
                ("App.vue", APP),
                ("Child.vue", CHILD),
                ("models.ts", MODELS),
                ("deep/far.ts", FAR),
                ("hooks.ts", HOOKS),
                (
                    "Hooks.vue",
                    &format!("<script lang=\"ts\">\n{HOOKS}</script>\n"),
                ),
                ("names.ts", &format!("{FUNCTIONS}{NAMES}")),
                (
                    "Names.vue",
                    &format!("<script lang=\"ts\">\n{}</script>\n", FUNCTIONS),
                ),
                ("whole.js", WHOLE),
                ("named.js", NAMED),
                ("defined.js", DEFINED),
                ("keys.ts", KEYS),
                ("Hidden.vue", HIDDEN),
                ("Hidden.vue.ts", "export default {}\n"),
                ("Other.svelte", "<script>let a = 1</script>"),
            ],
        );
        Self { root, files }
    }

    fn start(&self, kind: CompilerKind) -> TypeHost {
        let options = options(&self.root, compiler(kind));
        TypeHost::start(options, self.files.clone()).expect("the host starts")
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
            Location::Original(at) => {
                let (path, range) = (&at.path, at.range);
                let name = path.rsplit('/').next().expect("a name");
                let Some(text) = self.files.0.get(path) else {
                    return format!("installed {name}");
                };
                let line = text[..range.start].matches('\n').count() + 1;
                let whole = declaration.range.map(|range| range.slice(text));
                let whole = whole.map_or("-", |whole| whole.lines().next().unwrap_or(""));
                let editable = edit_targets([&declaration.name]).refused.is_empty();
                assert_eq!(editable, at.exact, "{at:?}");
                let mark = if editable { "" } else { " (not exact)" };
                format!("{name}:{line} {}{mark} in {whole}", range.slice(text))
            }
            Location::Generated(at) => format!("generated for {}", at.component),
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
        (Definition, "models.ts", "return |to"),
        (Type, "models.ts", "this.|name"),
        (Type, "deep/far.ts", "|deep"),
        // `onDone` also names the property that is read, `onEnd` does not.
        (Signature, "hooks.ts", "|onDone()"),
        (Signature, "hooks.ts", "|onEnd()"),
        (Signature, "Hooks.vue", "|onDone()"),
        (Signature, "Hooks.vue", "|onEnd()"),
        // Only an assignment gives a function the name on its left.
        (Signature, "names.ts", "|guarded()"),
        (Signature, "names.ts", "|fallback()"),
        (Signature, "names.ts", "|missing()"),
        (Signature, "names.ts", "|assigned()"),
        (Signature, "names.ts", "|filled()"),
        (Signature, "names.ts", "|member()"),
        (Signature, "names.ts", "|element()"),
        (Signature, "Names.vue", "|guarded()"),
        (Signature, "Names.vue", "|assigned()"),
        // Names of the language, which nothing else can be called.
        (Definition, "names.ts", "return |this"),
        (Definition, "names.ts", "declare |global"),
        (Definition, "names.ts", "as |default"),
        (Signature, "whole.js", "|exports()"),
        (Definition, "whole.js", "|module.exports()"),
        (Signature, "named.js", "|run()"),
        (Signature, "named.js", "|default()"),
        (Definition, "named.js", ".|default ="),
        (Definition, "named.js", "exports.|quoted()"),
        (Definition, "defined.js", "Old.|prototype"),
        (Definition, "defined.js", "Old.|quoted"),
        (Definition, "defined.js", "based.|__proto__"),
        // An object is not called what its member is.
        (Definition, "named.js", "|exports.run ="),
        // The type expected of an object gives its keys, unless that type is
        // made from the object.
        (Signature, "defined.js", "|arrow()"),
        (Signature, "defined.js", "|method()"),
        (Signature, "defined.js", "|own()"),
        (Signature, "keys.ts", "|ready()"),
        (Definition, "keys.ts", "checked.|ready"),
        (Signature, "keys.ts", "|deep()"),
        (Signature, "keys.ts", "|loose()"),
        (Signature, "keys.ts", "|inferred()"),
        // Nothing is there.
        (Definition, "App.vue", "|<p"),
        (Type, "App.vue", "|<p"),
        (Signature, "App.vue", "{{ |count"),
        // Not answered.
        (Definition, "Other.svelte", "let |a"),
        (Definition, "Hidden.vue", "const |own"),
    ]
};

/// The answer to each of [`SPOTS`], and which compiler gives it where that is
/// not both.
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
        Definition this.|name -> models.ts:3 name (not exact) in readonly name: string
        Definition return |to -> models.ts:4 to in to: string
        Type this.|name -> string
        Type |deep -> boolean
        Signature |onDone() -> (): void @ hooks.ts:1 onDone (not exact) in () => {}
        Signature |onEnd() -> (): void @ hooks.ts:1 onEnd in () => {}
        Signature |onDone() -> (): void @ Hooks.vue:2 onDone (not exact) in () => {}
        Signature |onEnd() -> (): void @ Hooks.vue:2 onEnd in () => {}
        Signature |guarded() -> (): number @ names.ts:3 function () { return 1 } (not exact) in function () { return 1 }
        Signature |fallback() -> (): number @ names.ts:4 function () { return 2 } (not exact) in function () { return 2 }
        Signature |missing() -> (): number @ names.ts:5 function () { return 3 } (not exact) in function () { return 3 }
        Signature |assigned() -> (): number @ names.ts:7 later in function () { return 4 }
        Signature |filled() -> (): number @ names.ts:8 none in function () { return 5 }
        Signature |member() -> (): number @ names.ts:9 kept in function () { return 6 }
        Signature |element() -> (): number @ names.ts:10 'kept' (not exact) in function () { return 7 }
        Signature |guarded() -> (): number @ Names.vue:4 function () { return 1 } (not exact) in function () { return 1 }
        Signature |assigned() -> (): number @ Names.vue:8 later in function () { return 4 }
        Definition return |this -> names.ts:12 this (not exact) in this: { id: number }
        Definition declare |global -> names.ts:13 global (not exact) in declare global { interface Everywhere { id: number } }
        Definition as |default -> names.ts:14 default (not exact) in nowhere as default
        Signature |exports() -> (): number @ whole.js:1 exports (not exact) in function () { return 1 }
        native: Definition |module.exports() -> whole.js:1  (not exact) in module.exports = function () { return 1 }
        classic: Definition |module.exports() -> whole.js:1 module (not exact) in module
        Signature |run() -> (): number @ named.js:1 run in function () { return 1 }
        Signature |default() -> (): number @ named.js:3 default (not exact) in () => 2
        native: Definition .|default = -> named.js:3 default (not exact) in exports.default = () => 2
        classic: Definition .|default = -> named.js:3 default (not exact) in exports.default
        native: Definition exports.|quoted() -> named.js:5 'quoted' (not exact) in exports['quoted'] = () => 3
        classic: Definition exports.|quoted() -> named.js:5 'quoted' (not exact) in exports['quoted']
        native: Definition Old.|prototype -> defined.js:6 prototype (not exact) in Old.prototype = { go() { return 4 } }
        classic: Definition Old.|prototype -> defined.js:6 prototype (not exact) in Old.prototype
        native: Definition Old.|quoted -> defined.js:7 'quoted' (not exact) in Old['quoted'] = () => 5
        classic: Definition Old.|quoted -> defined.js:7 'quoted' (not exact) in Old['quoted']
        Definition based.|__proto__ -> defined.js:9 __proto__ (not exact) in __proto__: null
        native: Definition |exports.run = -> named.js:1  (not exact) in exports.run = function () { return 1 }
        classic: Definition |exports.run = -> named.js:1 run (not exact) in exports.run
        Signature |arrow() -> (): number @ defined.js:1 value (not exact) in () => 1
        Signature |method() -> (): number @ defined.js:2 value (not exact) in value() { return 2 }
        Signature |own() -> (): number @ defined.js:3 named in function named() { return 3 }
        Signature |ready() -> (): number @ keys.ts:1 ready (not exact) in () => 1
        Definition checked.|ready -> keys.ts:1 ready (not exact) in ready: () => 1
        Signature |deep() -> (): number @ keys.ts:1 deep (not exact) in () => 2
        Signature |loose() -> (): number @ keys.ts:2 loose in () => 3
        Signature |inferred() -> (): 4 @ keys.ts:4 inferred in () => 4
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
    let project = Project::new(module);
    let host = project.start(kind);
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
    // The two do not take the same piece of a script for a declaration.
    let marks = ["classic: ", "native: "];
    let own = usize::from(kind == CompilerKind::Native);
    let (this, other) = (marks[own], marks[1 - own]);
    let expected = EXPECTED.lines().map(str::trim_start);
    let expected = expected
        .filter(|line| !line.starts_with(other))
        .map(|line| line.strip_prefix(this).unwrap_or(line));
    assert_lines(&lines, &expected.collect::<Vec<_>>().join("\n"));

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
        let compiler = compiler(kind);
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
    let project = Project::new("nodenext");
    for kind in [CompilerKind::Classic, CompilerKind::Native] {
        let host = project.start(kind);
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
    let project = Project::new("esnext");
    for (kind, major) in [(CompilerKind::Classic, "6."), (CompilerKind::Native, "7.")] {
        let host = project.start(kind);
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
