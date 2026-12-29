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
import './members'; declare module './members' { interface Far { far: 110 } }
export { nowhere as default }
";

/// Objects whose keys a type expects, beside keys only the literal has.
const KEYS: &str = "\
const checked = { ready: () => 1, inner: { deep: () => 2 } } satisfies { ready: unknown, inner: { deep: unknown } }
const record = { loose: () => 3 } satisfies Record<string, unknown>
declare function same<T extends object>(value: T): T
const kept = same({ inferred: () => 4 })
checked.ready(); checked.inner.deep(); record.loose(); kept.inferred()
declare function hold<T>(value: T): { value: T }
const items = hold([{ first: () => 5, more: 1 }, { first: () => 6 }])
const mapped = { needed: () => 7 } satisfies Record<'needed', unknown>
const either = { enter: () => 8 } satisfies { enter: unknown } | { leave: unknown }
declare function need<T extends { list: { one: unknown }[], make: () => { two: unknown }, build: () => { three: unknown } }>(value: T): T
const asked = need({ list: [{ one: () => 9 }], make() { return { two: () => 10, mine: () => 11 } }, build: () => ({ three: () => 12 }) })
declare function named<K extends string>(value: Record<K, unknown>): Record<K, unknown>
named({ given: () => 13 })
items.value[0].first; mapped.needed(); either.enter()
asked.list[0].one(); asked.make().two(); asked.make().mine(); asked.build().three()
hold<Record<'chosen', unknown>>({ chosen: () => 14 })
declare function fill<T, D extends { [K in keyof T]?: unknown }>(value: T, defaults: D): D
const filled = fill({ base: 1 }, { base: () => 15 })
declare function want<T extends { go: unknown } | object[]>(value: T): T
const wanted = want({ ...(items && { go: () => 16, find: () => 17 }) })
const frozen = want({ go: () => 18 } as const)
const before = { next: 1 }
const both = hold([before, { next: 2, more: 1 }])
filled.base(); wanted.go(); wanted.find(); frozen.go(); both.value[0].next
type Leaf<N> = { kind: N, inside?: Tree[] }
type Tree = Leaf<0> | Leaf<1> | Leaf<2> | Leaf<3> | Leaf<4> | Leaf<5> | Leaf<6> | Leaf<7> | Leaf<8> | Leaf<9>
declare function grow<T extends Tree>(value: T): T
grow({ kind: 0, inside: [{ kind: 1, inside: [{ kind: 2, inside: [{ kind: 3, inside: [{ kind: 4, inside: [
  { kind: 5, inside: [{ kind: 6, inside: [{ kind: 7, inside: [{ kind: 8, inside: [{ kind: 9, last: 19 }] }] }] }] }
] }] }] }] }] })
";

/// Keys of objects in calls that something else in the call has a say in.
const CALLS: &str = "\
type Go = { go: unknown }
declare function part<T, D extends { opts: Partial<T> }>(value: T, rest: D): D
const parted = part({ half: () => 1 }, { opts: { half: () => 20 } })
declare function pick<T extends { o: unknown }, D extends { o: T['o'] }>(value: T, rest: D): D
const picked = pick({ o: { base: () => 1 } }, { o: { base: () => 21 } })
declare function codes<T extends Record<number, Go>>(value: T): T
const coded = codes({ 200: { go: () => 22 } })
declare function use<T>(make: () => T, take: (value: T) => void): T
const used = use(() => ({ go: () => 23 }), (_: Go) => {})
declare function each<T extends Go>(make: () => Iterable<T>): T
const yielded = each(function* () { yield { go: () => 24 } })
declare function tag<T extends Go>(text: TemplateStringsArray, value: T): T
const tagged = tag`${{ go: (): number => 25 }}`
declare function load<T>(make: () => T | Promise<T>): T
const typed: Go = load(() => ({ go: () => 26 }))
const loaded = load(async () => ({ mine: () => 27 }))
const some = load(() => { if (typed) { return { text: 1, more: () => 28 } } return { text: 2 } })
parted.opts.half(); picked.o.base(); coded[200].go(); yielded.go(); tagged.go(); used.go(); loaded.mine(); some.more?.()
declare function run<T extends Go>(value: T): T
declare function box<T>(value: T): { held: T }
declare function keep<T extends object>(value: T): T
declare function shape<T extends new () => { opts: Go }>(made: T): T
declare function back<T extends () => Go>(make: T): T
const called = run((() => ({ go: () => 29 }))())
const indexed = run([{ go: () => 30 }][0])
const inner = run({ inner: { go: () => 31 } }.inner)
const held = run(box({ go: () => 32 }).held)
const shaped = shape(class { opts = { go: () => 33 } })
const backed = back((made = { go: () => 34 }) => made)
const noted: Go = [{ go: () => 35 }][0]
const alone = (() => ({ own: () => 36 }))()
const boxed = box((() => ({ own: () => 37 }))()).held
const kept = keep([{ own: () => 38 }][0])
const rows = box([1].map((id) => ({ own: () => id })).filter(Boolean))
const given = run(((it) => it)({ go: () => 39 }))
called.go(); given.go(); indexed.go(); inner.go(); held.go(); new shaped().opts.go(); backed().go()
alone.own(); boxed.own(); kept.own(); rows.held[0].own()
";
/// Keys of objects that something the compiler does not name asks for, and of
/// ones that stand in the same places and are nobody else's.
const HELD: &str = "\
export type Go = { go: unknown }
declare function need(value: Go): void
declare const ids: number[], list: Go[]
let one: Go
list.push(...ids.map((id) => ({ go: () => id + 17 })))
export const all: Go[] = [...list, ...ids.map((id) => ({ go: () => id + 2 }))]
ids.map((id) => ({ go: () => id + 3 })).forEach(need)
Promise.resolve({ go: () => 4 }).then((value: Go) => need(value))
export const joined = [{ go: 5 as unknown }].concat(...[list])
export class Holder implements Record<'opts' | 'make', unknown> { opts = { go: () => 6 }; make() { return { go: () => 7 } } }
for (one of [{ go: () => 8 }]) need(one)
export function made(): Go
export function made() { return { go: () => 9 } }
export const copied = [...ids.map((id) => ({ own: () => id + 10 }))]
export const kept = ids.map((id) => ({ own: () => id + 11 })).filter(Boolean).filter((it) => it.own)
export class Plain { opts = { own: () => 12 }; constructor(readonly none = 0) {} }
for (const it of [{ own: () => 13 }]) it.own()
declare function other(): Go
export function plain() { return { own: () => 14 } }
export class Late extends Plain { constructor(own = { own: () => 15 }) { super(own.own()) } }
for (one of list) void { own: () => 16 }
";
/// Keys of objects that something else in the same argument, or what is called,
/// has a say in, and of ones that stand beside what has none.
const BESIDE: &str = "\
type Go = { go: unknown }
declare function need(value: Go): void
declare const one: Go, sure: boolean, view: (state: Go) => void
declare function store<S>(of: { state: S; view: (state: S) => void }): S
declare function made<S, G>(of: { state: () => S; view?: (state: S) => string; more?: G }): S
declare function rows<S>(of: { rows: S[]; view: (state: S) => void }): S
declare function pair<S>(of: [S, (state: S) => void]): S
declare function fed<S>(of: (state: S) => S): S
declare function same<S>(of: S): S
store({ state: { go: 41 }, view: need })
store({ state: { go: 42 }, view: (state: Go) => {} })
store({ state: { go: 43 }, view(state: Go) {} })
store({ state: { go: 44 }, view })
store({ ...{ state: { go: 45 } }, ...{ view } })
made({ state() { return { go: 46 } }, get view() { return need as () => string } })
rows({ rows: [{ go: 47 }], view: need })
pair([{ go: 48 }, need])
fed((state: Go) => ({ go: 49 }))
function on(this: Go) {}
on.call({ go: 50 })
declare const holder: { view: (state: Go) => void; put<T>(this: { view: (state: T) => void }, of: T): T }
holder.put({ go: 51 })
store({ state: { own: 52 }, view: (state) => {} })
store({ state: { own: 53 }, view(state) { need({ go: state }) } })
made({ state: () => ({ own: 54 }), view: () => String(sure), more: { need, one } })
rows({ rows: [{ own: 55 }, ({ own: 55.5 })], view: () => {} })
pair([{ own: 56 }, (state) => {}])
fed((state) => ({ own: 57 }))
same({ a: { own: 58 }, b: need, c: one })
declare const plain: { size: number; put<T>(this: { size: number }, of: T): T }
plain.put({ own: 59 })
declare function both<S, V extends (state: S) => void>(state: S, view: V): S
both({ go: 60 }, need)
declare function each<T, U>(of: T[], make: (one: T) => U): U
each([one], (of: Go) => ({ own: 61 }))
declare function turn<S>(of: { state: S; next?: (state: S) => S; all?: () => Iterable<S>; see?: (state: S) => void }): S
turn({ state: { go: 62 }, next: (state) => ({ go: state.go }) })
turn({ state: { go: 63 }, next: (state): { go: number } => state })
turn({ state: { go: 64 }, see: (state = one) => {} })
turn({ state: { go: 65 }, see(this: void, state: Go) {} })
turn({ state: { go: 66 }, *all() { yield { go: 6 } } })
declare function step<S>(of: [S, (state: S) => S]): S
step([{ go: 67 }, (state) => ({ go: state.go })])
declare function guard<T>(value: T, is: (value: unknown) => value is T): T
guard({ go: 68 }, (value): value is { go: number } => sure)
declare function tie<T>(value: T, by: (this: T) => void): T
tie({ go: 69 }, on)
declare function list<T>(of: { rows: T[]; key?: keyof T; empty?: Partial<T> }): T
list({ rows: [{ go: 70 }], key: 'go' })
list({ rows: [{ go: 71 }], empty: { go: 1 } })
declare function spread<T extends unknown[]>(of: [...T], view: (...all: T) => void): T
spread([{ go: 72 }], need)
declare function slice<S>(of: { state: S; on: Record<string, (state: S) => S | void> }): S
slice({ state: { own: 73, count: 1 }, on: { more: (state) => { state.count++ } } })
declare function inject<T>(key: { of?: T } | string, value: T): T
inject('own', { own: 74 })
declare function define<S, A>(of: { state: () => S; on: A & ThisType<S & A> }): S
define({ state: () => ({ own: 75 }), on: { more() {} } })
same({ ...one, a: { own: 76 } })
same({ a: { go: 77 }, ...one })
declare function hold<T>(of: T | { value: T; held: true }): T
hold({ ...{ value: { a: { go: 1 } } }, a: { go: 78 } })
";
/// The same where the types are in comments.
const NOTED: &str = "\
/** @typedef {{ go: number }} Go */
/** @template S @param {{ state: S, view: (state: S) => void }} of @returns {S} */
function store(of) { return of.state }
store({ state: { go: 79 }, view: /** @type {(state: Go) => void} */ ((state) => {}) })
store({ state: { go: 80 }, view: /** @this {Go} */ function () {} })
store({ state: { go: 81 }, view: /** @param {Go} state */ (state) => {} })
store({ state: { own: 82 }, view: ((state) => {}) })
/** @implements {Go} */
export class Noted { go = 83; own = 83.5 }
/** @typedef {{ state: Go }} Holder */
/** @implements {Holder} */
export class Held { state = { go: 83.6 }; make() { return { go: 83.7 } } }
";
/// Members that a class or an interface has from another type, beside its own.
const MEMBERS: &str = "\
interface Row { part: number; run(): void }
export interface Long extends Row { part: 84; length: number }
export class Entry implements Row { part = 85; run() { return 86 } own = 87; static part = 88 }
export class Late extends Entry { own = 89; static part = 90; static own = 91; late = 92; name = 93; #hidden = 94 }
export class Named implements Record<'given' | 'part', unknown> { given = 95; part = 96; more = 97 }
declare const base: any
export class Loose extends base { loose = 98 }
export class Open implements Record<string, unknown> { [key: string]: unknown; open = 99 }
export class Plain { part = 100 }
export interface Panel extends Row {}
export class Panel { run() { return 101 } }
export interface Once { part: 102 }
export interface Once { own: 103 }
export type Both = Row & { part: 104; more: 105 }
export type Arms = (({ part: 106 }) | { more: 107 }) & Row
export class Far { part = 108 }
export type Loosely = typeof base & { part: 109 }
export type Choice = { part: 111 } & ({ part: 112 } | { more: 113 })
export type Frozen = Row & Readonly<{ part: 114; more: 115 }>
export type With<T, U extends Row> = [T & { more: 116 }, U & { more: 117 }, Row & { more: 118 }]
export type Within<T> = [Partial<T> & { more: 119 }, (T | Row) & { more: 120 }, Partial<Row> & { more: 121 }]
";
/// Members that a value has from one of several types, and names that are declared
/// more than once.
const UNITED: &str = "\
interface Left { value: 122; run(): 1; only: 123 }
interface Right { value: 124; run(): 2 }
interface Box<T> { held: T }
type Flags<T, K extends keyof T> = Readonly<T> & { [P in K]-?: unknown }
type Renamed<T, K extends keyof T> = Readonly<T> & { [P in K as 'only']: 123 }
interface Twice { go(by: 1): 1; go(by: 2): 2; get tone(): 1; set tone(to: 1) }
export declare const row: Left | Right
declare const loose: Left | Record<string, unknown>, mapped: Left & { [K in 'only']: 123 }
declare const boxes: Box<1> | Box<'1'>, maybe: Left | undefined, beside: Left & { more: 1 }, twice: Twice
declare const indexed: Left & Record<string, unknown>, frozen: Readonly<Left>
declare const flags: Flags<Left, 'only'>, renamed: Renamed<Left, 'run'>
declare const less: Left & Partial<Record<'value', 122>>, some: Left & Pick<Record<'value' | 'more', 122>, 'value'>
void row.value; row.run(); row['value']; loose.value; mapped.only; loose['only']
boxes.held; maybe?.value; beside.only; indexed.value; frozen.value; flags.only; renamed.only; less.value; some.value
export const { value: shown } = row, { only: sole } = mapped, { only: apart } = beside
export const both: Left | Right = { value: 122, run: () => 1, only: 123 }
export const given: Left | Record<string, unknown> = { value: 125 }
export type Of = [(Left | Right)['value'], typeof mapped['only'], typeof beside['only'], typeof loose.value]
export function part<T>(of: T & Left, own: Left) { return [of.value, own.value] }
const taken = twice.go
taken(1); twice.tone; beside.run()
const invoke = row.run, { run: pulled } = row, alone = beside.run
invoke(); pulled(); alone()
";
const ROWS: &str = "\
<script setup lang=\"ts\">
import { row } from './united'
const props = defineProps<{ ready?: boolean; size: 1 }>()
</script>
<template>{{ row.value }} {{ row.run() }} {{ props.ready }} {{ props.size }}</template>
";
const DEFAULTS: &str = "\
<script setup lang=\"ts\">
const props = withDefaults(defineProps<{ ready?: boolean; busy: boolean; size?: 1 }>(), { size: 1 })
props.ready; props.busy
</script>
";
const GENERIC: &str = "\
<script setup lang=\"ts\" generic=\"T extends string\">
const props = defineProps<{ item: T; title: string; ready?: boolean }>()
props.item; props.title; props.ready
</script>
";

const VIEW: &str = "\
declare function View<T extends { go: unknown }>(props: { value: T }): null
export const view = <View value={{ go: () => 1 }} />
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
                ("calls.ts", CALLS),
                ("held.ts", HELD),
                ("beside.ts", BESIDE),
                ("noted.js", NOTED),
                ("members.ts", MEMBERS),
                ("view.tsx", VIEW),
                ("united.ts", UNITED),
                ("Rows.vue", ROWS),
                ("Defaults.vue", DEFAULTS),
                ("Generic.vue", GENERIC),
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
        (Definition, "keys.ts", "items.value[0].|first"),
        (Signature, "keys.ts", "|needed()"),
        (Signature, "keys.ts", "|enter()"),
        (Signature, "keys.ts", "|one()"),
        (Signature, "keys.ts", "|two()"),
        (Signature, "keys.ts", "|mine()"),
        (Signature, "keys.ts", "|three()"),
        (Definition, "keys.ts", "named({ |given"),
        (Definition, "keys.ts", "({ |chosen"),
        (Signature, "keys.ts", "filled.|base()"),
        (Signature, "keys.ts", "wanted.|go()"),
        (Signature, "keys.ts", "wanted.|find()"),
        (Signature, "keys.ts", "frozen.|go()"),
        (Definition, "keys.ts", "both.value[0].|next"),
        (Definition, "keys.ts", "kind: 9, |last"),
        (Signature, "calls.ts", "opts.|half()"),
        (Signature, "calls.ts", "o.|base()"),
        (Signature, "calls.ts", "coded[200].|go()"),
        (Signature, "calls.ts", "used.|go()"),
        (Signature, "calls.ts", "yielded.|go()"),
        (Signature, "calls.ts", "tagged.|go()"),
        (Definition, "calls.ts", "load(() => ({ |go"),
        (Signature, "calls.ts", "loaded.|mine()"),
        (Definition, "calls.ts", "some.|more"),
        (Signature, "calls.ts", "called.|go()"),
        (Signature, "calls.ts", "given.|go()"),
        (Signature, "calls.ts", "indexed.|go()"),
        (Signature, "calls.ts", "inner.|go()"),
        (Signature, "calls.ts", "held.|go()"),
        (Signature, "calls.ts", "opts.|go()"),
        (Signature, "calls.ts", "backed().|go()"),
        (Definition, "calls.ts", "|go: () => 35"),
        (Signature, "calls.ts", "alone.|own()"),
        (Signature, "calls.ts", "boxed.|own()"),
        (Signature, "calls.ts", "kept.|own()"),
        (Signature, "calls.ts", "rows.held[0].|own()"),
        (Definition, "held.ts", "|go: () => id + 17"),
        (Definition, "held.ts", "|go: () => id + 2"),
        (Definition, "held.ts", "|go: () => id + 3"),
        (Definition, "held.ts", "|go: () => 4"),
        (Definition, "held.ts", "|go: 5 as unknown"),
        (Definition, "held.ts", "|go: () => 6"),
        (Definition, "held.ts", "|go: () => 7"),
        (Definition, "held.ts", "|go: () => 8"),
        (Definition, "held.ts", "|go: () => 9"),
        (Definition, "held.ts", "|own: () => id + 10"),
        (Definition, "held.ts", "|own: () => id + 11"),
        (Definition, "held.ts", "|own: () => 12"),
        (Definition, "held.ts", "|own: () => 13"),
        (Definition, "held.ts", "|own: () => 14"),
        (Definition, "held.ts", "|own: () => 15"),
        (Definition, "held.ts", "|own: () => 16"),
        (Definition, "beside.ts", "|go: 41"),
        (Definition, "beside.ts", "|go: 42"),
        (Definition, "beside.ts", "|go: 43"),
        (Definition, "beside.ts", "|go: 44"),
        (Definition, "beside.ts", "|go: 45"),
        (Definition, "beside.ts", "|go: 46"),
        (Definition, "beside.ts", "|go: 47"),
        (Definition, "beside.ts", "|go: 48"),
        (Definition, "beside.ts", "|go: 49"),
        (Definition, "beside.ts", "|go: 50"),
        (Definition, "beside.ts", "|go: 51"),
        (Definition, "beside.ts", "|own: 52"),
        (Definition, "beside.ts", "|own: 53"),
        (Definition, "beside.ts", "|own: 54"),
        (Definition, "beside.ts", "|own: 55 }, ("),
        (Definition, "beside.ts", "|own: 56"),
        (Definition, "beside.ts", "|own: 57"),
        (Definition, "beside.ts", "|own: 58"),
        (Definition, "beside.ts", "|own: 59"),
        (Definition, "beside.ts", "|go: 60"),
        (Definition, "beside.ts", "|own: 61"),
        (Definition, "beside.ts", "|go: 62"),
        (Definition, "beside.ts", "|go: 63"),
        (Definition, "beside.ts", "|go: 64"),
        (Definition, "beside.ts", "|go: 65"),
        (Definition, "beside.ts", "|go: 66"),
        (Definition, "beside.ts", "|go: 67"),
        (Definition, "beside.ts", "|go: 68"),
        (Definition, "beside.ts", "|go: 69"),
        (Definition, "beside.ts", "|go: 70"),
        (Definition, "beside.ts", "|go: 71"),
        (Definition, "beside.ts", "|go: 72"),
        (Definition, "beside.ts", "|own: 73"),
        (Definition, "beside.ts", "|own: 74"),
        (Definition, "beside.ts", "|own: 75"),
        (Definition, "beside.ts", "|own: 76"),
        (Definition, "beside.ts", "|go: 77"),
        (Definition, "beside.ts", "|go: 78"),
        (Definition, "noted.js", "|go: 79"),
        (Definition, "noted.js", "|go: 80"),
        (Definition, "noted.js", "|go: 81"),
        (Definition, "noted.js", "|own: 82"),
        (Definition, "noted.js", "|go = 83"),
        (Definition, "noted.js", "|own = 83.5"),
        (Definition, "noted.js", "|go: 83.6"),
        (Definition, "noted.js", "|go: 83.7"),
        (Definition, "members.ts", "|part: 84"),
        (Definition, "members.ts", "|length: number"),
        (Definition, "members.ts", "|part = 85"),
        (Definition, "members.ts", "|run() { return 86"),
        (Definition, "members.ts", "|own = 87"),
        (Definition, "members.ts", "|part = 88"),
        (Definition, "members.ts", "|own = 89"),
        (Definition, "members.ts", "|part = 90"),
        (Definition, "members.ts", "|own = 91"),
        (Definition, "members.ts", "|late = 92"),
        (Definition, "members.ts", "|name = 93"),
        (Definition, "members.ts", "|#hidden = 94"),
        (Definition, "members.ts", "|given = 95"),
        (Definition, "members.ts", "|part = 96"),
        (Definition, "members.ts", "|more = 97"),
        (Definition, "members.ts", "|loose = 98"),
        (Definition, "members.ts", "|open = 99"),
        (Definition, "members.ts", "|part = 100"),
        (Definition, "members.ts", "|run() { return 101"),
        (Definition, "members.ts", "|part: 102"),
        (Definition, "members.ts", "|own: 103"),
        (Definition, "members.ts", "|part: 104"),
        (Definition, "members.ts", "|more: 105"),
        (Definition, "members.ts", "|part: 106"),
        (Definition, "members.ts", "|more: 107"),
        (Definition, "members.ts", "|part: 109"),
        (Definition, "names.ts", "|far: 110"),
        (Definition, "members.ts", "|part: 111"),
        (Definition, "members.ts", "|part: 112"),
        (Definition, "members.ts", "|more: 113"),
        (Definition, "members.ts", "|part: 114"),
        (Definition, "members.ts", "|more: 115"),
        (Definition, "members.ts", "|more: 116"),
        (Definition, "members.ts", "|more: 117"),
        (Definition, "members.ts", "|more: 118"),
        (Definition, "members.ts", "|more: 119"),
        (Definition, "members.ts", "|more: 120"),
        (Definition, "members.ts", "|more: 121"),
        (Definition, "view.tsx", "value={{ |go"),
        // One place alone does not say what such a member is called.
        (Definition, "united.ts", "void row.|value"),
        (Definition, "united.ts", "row.|run()"),
        (Signature, "united.ts", "row.|run()"),
        (Definition, "united.ts", "row['|value']"),
        (Definition, "united.ts", "loose.|value;"),
        (Definition, "united.ts", "mapped.|only"),
        (Definition, "united.ts", "loose['|only']"),
        (Definition, "united.ts", "{ |value: shown"),
        (Definition, "united.ts", "{ |only: sole"),
        (Definition, "united.ts", "= { |value: 122"),
        (Definition, "united.ts", "= { |value: 125"),
        (Definition, "united.ts", "Right)['|value"),
        (Definition, "united.ts", "typeof mapped['|only"),
        (Definition, "united.ts", "typeof loose.|value"),
        (Definition, "united.ts", "[of.|value"),
        (Definition, "united.ts", "renamed.|only"),
        (Definition, "united.ts", "less.|value"),
        (Definition, "united.ts", "some.|value"),
        (Signature, "united.ts", "|taken(1)"),
        (Signature, "united.ts", "|invoke()"),
        (Signature, "united.ts", "|pulled()"),
        (Signature, "united.ts", "|alone()"),
        (Definition, "united.ts", "|go(by: 2)"),
        (Definition, "united.ts", "twice.|tone"),
        (Definition, "Rows.vue", "row.|value"),
        (Signature, "Rows.vue", "row.|run()"),
        // It does of these.
        (Definition, "united.ts", "boxes.|held"),
        (Definition, "united.ts", "maybe?.|value"),
        (Definition, "united.ts", "beside.|only"),
        (Definition, "united.ts", "indexed.|value"),
        (Definition, "united.ts", "frozen.|value"),
        (Definition, "united.ts", "flags.|only"),
        (Definition, "Rows.vue", "props.|ready"),
        (Definition, "Rows.vue", "props.|size"),
        (Definition, "Defaults.vue", "props.|ready"),
        (Definition, "Defaults.vue", "props.|busy"),
        (Definition, "Generic.vue", "props.|item"),
        (Definition, "Generic.vue", "props.|title"),
        (Definition, "Generic.vue", "props.|ready"),
        (Definition, "united.ts", "{ |only: apart"),
        (Definition, "united.ts", "typeof beside['|only"),
        (Definition, "united.ts", ", own.|value"),
        (Signature, "united.ts", "beside.|run()"),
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
        Signature |pick(2) -> (n: number): number @ models.ts:6 pick (not exact) in export function pick(n: number): number
        Signature |pick('two') -> (s: string): string @ models.ts:7 pick (not exact) in export function pick(s: string): string
        Definition |pick(2) -> models.ts:6 pick (not exact) in export function pick(n: number): number; models.ts:7 pick (not exact) in export function pick(s: string): string; models.ts:8 pick (not exact) in export function pick(value: any): any { return value }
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
        Signature |assigned() -> (): number @ names.ts:7 later (not exact) in function () { return 4 }
        Signature |filled() -> (): number @ names.ts:8 none (not exact) in function () { return 5 }
        Signature |member() -> (): number @ names.ts:9 kept (not exact) in function () { return 6 }
        Signature |element() -> (): number @ names.ts:10 'kept' (not exact) in function () { return 7 }
        Signature |guarded() -> (): number @ Names.vue:4 function () { return 1 } (not exact) in function () { return 1 }
        Signature |assigned() -> (): number @ Names.vue:8 later (not exact) in function () { return 4 }
        Definition return |this -> names.ts:12 this (not exact) in this: { id: number }
        Definition declare |global -> names.ts:13 global (not exact) in declare global { interface Everywhere { id: number } }
        Definition as |default -> names.ts:15 default (not exact) in nowhere as default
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
        Signature |own() -> (): number @ defined.js:3 named (not exact) in function named() { return 3 }
        Signature |ready() -> (): number @ keys.ts:1 ready (not exact) in () => 1
        Definition checked.|ready -> keys.ts:1 ready (not exact) in ready: () => 1
        Signature |deep() -> (): number @ keys.ts:1 deep (not exact) in () => 2
        Signature |loose() -> (): number @ keys.ts:2 loose in () => 3
        Signature |inferred() -> (): 4 @ keys.ts:4 inferred in () => 4
        Definition items.value[0].|first -> keys.ts:7 first (not exact) in first: () => 5; keys.ts:7 first (not exact) in first: () => 6
        Signature |needed() -> (): number @ keys.ts:8 needed (not exact) in () => 7
        Signature |enter() -> (): number @ keys.ts:9 enter (not exact) in () => 8
        Signature |one() -> (): 9 @ keys.ts:11 one (not exact) in () => 9
        Signature |two() -> (): 10 @ keys.ts:11 two (not exact) in () => 10
        Signature |mine() -> (): 11 @ keys.ts:11 mine in () => 11
        Signature |three() -> (): 12 @ keys.ts:11 three (not exact) in () => 12
        Definition named({ |given -> keys.ts:13 given (not exact) in given: () => 13
        Definition ({ |chosen -> keys.ts:16 chosen (not exact) in chosen: () => 14
        Signature filled.|base() -> (): 15 @ keys.ts:18 base (not exact) in () => 15
        Signature wanted.|go() -> (): 16 @ keys.ts:20 go (not exact) in () => 16
        Signature wanted.|find() -> (): 17 @ keys.ts:20 find in () => 17
        Signature frozen.|go() -> (): 18 @ keys.ts:21 go (not exact) in () => 18
        Definition both.value[0].|next -> keys.ts:22 next (not exact) in next: 1; keys.ts:23 next (not exact) in next: 2
        Definition kind: 9, |last -> keys.ts:29 last in last: 19
        Signature opts.|half() -> (): number @ calls.ts:3 half (not exact) in () => 20
        Signature o.|base() -> (): number @ calls.ts:5 base (not exact) in () => 21
        Signature coded[200].|go() -> (): 22 @ calls.ts:7 go (not exact) in () => 22
        Signature used.|go() -> (): 23 @ calls.ts:9 go (not exact) in () => 23
        Signature yielded.|go() -> (): 24 @ calls.ts:11 go (not exact) in () => 24
        Signature tagged.|go() -> (): number @ calls.ts:13 go (not exact) in (): number => 25
        Definition load(() => ({ |go -> calls.ts:15 go (not exact) in go: () => 26
        Signature loaded.|mine() -> (): 27 @ calls.ts:16 mine in () => 27
        Definition some.|more -> calls.ts:17 more in more: () => 28
        Signature called.|go() -> (): 29 @ calls.ts:24 go (not exact) in () => 29
        Signature given.|go() -> (): 39 @ calls.ts:35 go (not exact) in () => 39
        Signature indexed.|go() -> (): number @ calls.ts:25 go (not exact) in () => 30
        Signature inner.|go() -> (): number @ calls.ts:26 go (not exact) in () => 31
        Signature held.|go() -> (): 32 @ calls.ts:27 go (not exact) in () => 32
        Signature opts.|go() -> (): number @ calls.ts:28 go (not exact) in () => 33
        Signature backed().|go() -> (): 34 @ calls.ts:29 go (not exact) in () => 34
        Definition |go: () => 35 -> calls.ts:30 go (not exact) in go: () => 35
        Signature alone.|own() -> (): number @ calls.ts:31 own in () => 36
        Signature boxed.|own() -> (): 37 @ calls.ts:32 own in () => 37
        Signature kept.|own() -> (): number @ calls.ts:33 own in () => 38
        Signature rows.held[0].|own() -> (): number @ calls.ts:34 own in () => id
        Definition |go: () => id + 17 -> held.ts:5 go (not exact) in go: () => id + 17
        Definition |go: () => id + 2 -> held.ts:6 go (not exact) in go: () => id + 2
        Definition |go: () => id + 3 -> held.ts:7 go (not exact) in go: () => id + 3
        Definition |go: () => 4 -> held.ts:8 go (not exact) in go: () => 4
        Definition |go: 5 as unknown -> held.ts:9 go (not exact) in go: 5 as unknown
        Definition |go: () => 6 -> held.ts:10 go (not exact) in go: () => 6
        Definition |go: () => 7 -> held.ts:10 go (not exact) in go: () => 7
        Definition |go: () => 8 -> held.ts:11 go (not exact) in go: () => 8
        Definition |go: () => 9 -> held.ts:13 go (not exact) in go: () => 9
        Definition |own: () => id + 10 -> held.ts:14 own in own: () => id + 10
        Definition |own: () => id + 11 -> held.ts:15 own in own: () => id + 11
        Definition |own: () => 12 -> held.ts:16 own in own: () => 12
        Definition |own: () => 13 -> held.ts:17 own in own: () => 13
        Definition |own: () => 14 -> held.ts:19 own in own: () => 14
        Definition |own: () => 15 -> held.ts:20 own in own: () => 15
        Definition |own: () => 16 -> held.ts:21 own in own: () => 16
        Definition |go: 41 -> beside.ts:10 go (not exact) in go: 41
        Definition |go: 42 -> beside.ts:11 go (not exact) in go: 42
        Definition |go: 43 -> beside.ts:12 go (not exact) in go: 43
        Definition |go: 44 -> beside.ts:13 go (not exact) in go: 44
        Definition |go: 45 -> beside.ts:14 go (not exact) in go: 45
        Definition |go: 46 -> beside.ts:15 go (not exact) in go: 46
        Definition |go: 47 -> beside.ts:16 go (not exact) in go: 47
        Definition |go: 48 -> beside.ts:17 go (not exact) in go: 48
        Definition |go: 49 -> beside.ts:18 go (not exact) in go: 49
        Definition |go: 50 -> beside.ts:20 go (not exact) in go: 50
        Definition |go: 51 -> beside.ts:22 go (not exact) in go: 51
        Definition |own: 52 -> beside.ts:23 own in own: 52
        Definition |own: 53 -> beside.ts:24 own in own: 53
        Definition |own: 54 -> beside.ts:25 own in own: 54
        Definition |own: 55 }, ( -> beside.ts:26 own in own: 55
        Definition |own: 56 -> beside.ts:27 own in own: 56
        Definition |own: 57 -> beside.ts:28 own in own: 57
        Definition |own: 58 -> beside.ts:29 own in own: 58
        Definition |own: 59 -> beside.ts:31 own in own: 59
        Definition |go: 60 -> beside.ts:33 go (not exact) in go: 60
        Definition |own: 61 -> beside.ts:35 own in own: 61
        Definition |go: 62 -> beside.ts:37 go (not exact) in go: 62
        Definition |go: 63 -> beside.ts:38 go (not exact) in go: 63
        Definition |go: 64 -> beside.ts:39 go (not exact) in go: 64
        Definition |go: 65 -> beside.ts:40 go (not exact) in go: 65
        Definition |go: 66 -> beside.ts:41 go (not exact) in go: 66
        Definition |go: 67 -> beside.ts:43 go (not exact) in go: 67
        Definition |go: 68 -> beside.ts:45 go (not exact) in go: 68
        Definition |go: 69 -> beside.ts:47 go (not exact) in go: 69
        Definition |go: 70 -> beside.ts:49 go (not exact) in go: 70
        Definition |go: 71 -> beside.ts:50 go (not exact) in go: 71
        Definition |go: 72 -> beside.ts:52 go (not exact) in go: 72
        Definition |own: 73 -> beside.ts:54 own in own: 73
        Definition |own: 74 -> beside.ts:56 own in own: 74
        Definition |own: 75 -> beside.ts:58 own in own: 75
        Definition |own: 76 -> beside.ts:59 own in own: 76
        Definition |go: 77 -> beside.ts:60 go (not exact) in go: 77
        Definition |go: 78 -> beside.ts:62 go (not exact) in go: 78
        Definition |go: 79 -> noted.js:4 go (not exact) in go: 79
        Definition |go: 80 -> noted.js:5 go (not exact) in go: 80
        Definition |go: 81 -> noted.js:6 go (not exact) in go: 81
        Definition |own: 82 -> noted.js:7 own in own: 82
        Definition |go = 83 -> noted.js:9 go (not exact) in go = 83;
        Definition |own = 83.5 -> noted.js:9 own in own = 83.5
        Definition |go: 83.6 -> noted.js:12 go (not exact) in go: 83.6
        Definition |go: 83.7 -> noted.js:12 go (not exact) in go: 83.7
        Definition |part: 84 -> members.ts:2 part (not exact) in part: 84;
        Definition |length: number -> members.ts:2 length in length: number
        Definition |part = 85 -> members.ts:3 part (not exact) in part = 85;
        Definition |run() { return 86 -> members.ts:3 run (not exact) in run() { return 86 }
        Definition |own = 87 -> members.ts:3 own in own = 87;
        Definition |part = 88 -> members.ts:3 part in static part = 88
        Definition |own = 89 -> members.ts:4 own (not exact) in own = 89;
        Definition |part = 90 -> members.ts:4 part (not exact) in static part = 90;
        Definition |own = 91 -> members.ts:4 own in static own = 91;
        Definition |late = 92 -> members.ts:4 late in late = 92;
        Definition |name = 93 -> members.ts:4 name in name = 93;
        Definition |#hidden = 94 -> members.ts:4 #hidden in #hidden = 94
        Definition |given = 95 -> members.ts:5 given (not exact) in given = 95;
        Definition |part = 96 -> members.ts:5 part (not exact) in part = 96;
        Definition |more = 97 -> members.ts:5 more in more = 97
        Definition |loose = 98 -> members.ts:7 loose (not exact) in loose = 98
        Definition |open = 99 -> members.ts:8 open in open = 99
        Definition |part = 100 -> members.ts:9 part in part = 100
        Definition |run() { return 101 -> members.ts:11 run (not exact) in run() { return 101 }
        Definition |part: 102 -> members.ts:12 part (not exact) in part: 102
        Definition |own: 103 -> members.ts:13 own (not exact) in own: 103
        Definition |part: 104 -> members.ts:14 part (not exact) in part: 104;
        Definition |more: 105 -> members.ts:14 more in more: 105
        Definition |part: 106 -> members.ts:15 part (not exact) in part: 106
        Definition |more: 107 -> members.ts:15 more in more: 107
        Definition |part: 109 -> members.ts:17 part (not exact) in part: 109
        Definition |far: 110 -> names.ts:14 far (not exact) in far: 110
        Definition |part: 111 -> members.ts:18 part (not exact) in part: 111
        Definition |part: 112 -> members.ts:18 part (not exact) in part: 112
        Definition |more: 113 -> members.ts:18 more in more: 113
        Definition |part: 114 -> members.ts:19 part (not exact) in part: 114;
        Definition |more: 115 -> members.ts:19 more in more: 115
        Definition |more: 116 -> members.ts:20 more (not exact) in more: 116
        Definition |more: 117 -> members.ts:20 more (not exact) in more: 117
        Definition |more: 118 -> members.ts:20 more in more: 118
        Definition |more: 119 -> members.ts:21 more (not exact) in more: 119
        Definition |more: 120 -> members.ts:21 more (not exact) in more: 120
        Definition |more: 121 -> members.ts:21 more in more: 121
        Definition value={{ |go -> view.tsx:2 go (not exact) in go: () => 1
        Definition void row.|value -> united.ts:1 value (not exact) in value: 122;; united.ts:2 value (not exact) in value: 124;
        Definition row.|run() -> united.ts:1 run (not exact) in run(): 1;; united.ts:2 run (not exact) in run(): 2
        Signature row.|run() -> (): 1 | 2 @ united.ts:1 run (not exact) in run(): 1;
        Definition row['|value'] -> united.ts:1 value (not exact) in value: 122;; united.ts:2 value (not exact) in value: 124;
        Definition loose.|value; -> united.ts:1 value (not exact) in value: 122;
        Definition mapped.|only -> united.ts:1 only (not exact) in only: 123
        Definition loose['|only'] -> united.ts:1 only (not exact) in only: 123
        Definition { |value: shown -> united.ts:1 value (not exact) in value: 122;; united.ts:2 value (not exact) in value: 124;
        Definition { |only: sole -> united.ts:1 only (not exact) in only: 123
        Definition = { |value: 122 -> united.ts:1 value (not exact) in value: 122;; united.ts:2 value (not exact) in value: 124;
        Definition = { |value: 125 -> united.ts:1 value (not exact) in value: 122;
        Definition Right)['|value -> united.ts:1 value (not exact) in value: 122;; united.ts:2 value (not exact) in value: 124;
        Definition typeof mapped['|only -> united.ts:1 only (not exact) in only: 123
        Definition typeof loose.|value -> united.ts:1 value (not exact) in value: 122;
        Definition [of.|value -> united.ts:1 value (not exact) in value: 122;
        Definition renamed.|only -> united.ts:1 only (not exact) in only: 123
        Definition less.|value -> united.ts:1 value (not exact) in value: 122;
        Definition some.|value -> united.ts:1 value (not exact) in value: 122;
        Signature |taken(1) -> (by: 1): 1 @ united.ts:6 go (not exact) in go(by: 1): 1;
        Signature |invoke() -> (): 1 | 2 @ united.ts:1 run (not exact) in run(): 1;
        Signature |pulled() -> (): 1 | 2 @ united.ts:1 run (not exact) in run(): 1;
        Signature |alone() -> (): 1 @ united.ts:1 run (not exact) in run(): 1;
        Definition |go(by: 2) -> united.ts:6 go (not exact) in go(by: 1): 1;; united.ts:6 go (not exact) in go(by: 2): 2;
        Definition twice.|tone -> united.ts:6 tone (not exact) in get tone(): 1;; united.ts:6 tone (not exact) in set tone(to: 1)
        Definition row.|value -> united.ts:1 value (not exact) in value: 122;; united.ts:2 value (not exact) in value: 124;
        Signature row.|run() -> (): 1 | 2 @ united.ts:1 run (not exact) in run(): 1;
        Definition boxes.|held -> united.ts:3 held in held: T
        Definition maybe?.|value -> united.ts:1 value in value: 122;
        Definition beside.|only -> united.ts:1 only in only: 123
        Definition indexed.|value -> united.ts:1 value in value: 122;
        Definition frozen.|value -> united.ts:1 value in value: 122;
        Definition flags.|only -> united.ts:1 only in only: 123
        Definition props.|ready -> Rows.vue:3 ready in ready?: boolean;
        Definition props.|size -> Rows.vue:3 size in size: 1
        Definition props.|ready -> Defaults.vue:2 ready in ready?: boolean;
        Definition props.|busy -> Defaults.vue:2 busy in busy: boolean;
        Definition props.|item -> Generic.vue:2 item in item: T;
        Definition props.|title -> Generic.vue:2 title in title: string;
        Definition props.|ready -> Generic.vue:2 ready in ready?: boolean
        Definition { |only: apart -> united.ts:1 only in only: 123
        Definition typeof beside['|only -> united.ts:1 only in only: 123
        Definition , own.|value -> united.ts:1 value in value: 122;
        Signature beside.|run() -> (): 1 @ united.ts:1 run in run(): 1;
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
