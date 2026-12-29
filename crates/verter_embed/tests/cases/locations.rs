//! Which locations are exactly the name they are for, and what an edit of the
//! name may touch.

use super::support::{is_generated, original, slice, Files, Texts};
use verter_embed::{
    analyze, edit_targets, virtual_document, ByteRange, ComponentAnalysis, ComponentInput,
    ComponentTarget, ConstructKind, FileAccess, Location, NoFiles, NotEditable, ReferenceTarget,
};

const TYPES: &str = "export interface CardProps { size: number }\nexport interface Slots { row(props: {}): void }\n";

const PANEL: &str = r#"<script setup lang="ts" generic="Item">
import { ref } from 'vue'
import Card, { helper as help } from './Card.vue'
import type { CardProps, Slots } from './types'
const props = defineProps<CardProps & { 'item-id': string; title: string }>()
const { title } = props
const emit = defineEmits<{ close: []; 'pick-one': [] }>()
const model = defineModel<string>('query')
defineSlots<Slots>()
const count = ref(0)
const { a: renamed, ...rest } = { a: 1, b: 2 }
defineExpose({ count, help })
</script>
<template>
  <Card :count :max="count" max-size="1" title="x" plain :[count]="1" @close="help" @pick-one="help" v-model="count" v-model:open="renamed">
    <template #head="{ title: head, rest: { deep } }">{{ head }} {{ deep }}</template>
    <template #[count]>{{ { count }.count }} {{ rest }} {{ title }}</template>
  </Card>
  <card />
  <slot name="foot" />
</template>
"#;

fn panel(files: impl FileAccess + 'static) -> ComponentAnalysis {
    analyze(&ComponentInput::new("src/Panel.vue", PANEL), files).expect("an analysis")
}

fn files() -> Files {
    Files::new([("src/types.ts", TYPES)])
}

/// `what: text`, with a `~` behind it when the text is not exactly the name.
fn line(what: &str, location: &Location) -> String {
    let at = location.original().expect("an original place");
    let text = if at.path == "src/types.ts" {
        TYPES
    } else {
        PANEL
    };
    let mark = if at.exact { "" } else { "~" };
    format!("{what}: {}{mark}", slice(text, at.range))
}

#[track_caller]
fn assert_all(actual: &[String], expected: &[&str]) {
    assert_eq!(actual, expected, "\n{}\n", actual.join("\n"));
}

#[test]
fn a_declaration_is_exact_when_it_is_the_name_alone() {
    let analysis = panel(files());
    let surface = &analysis.surface;
    let mut found = Vec::new();
    let mut add = |what: &str, location: Option<&Location>| {
        found.push(line(what, location.unwrap_or_else(|| panic!("{what}"))));
    };
    for prop in &surface.props {
        add("prop", prop.declaration.as_ref());
    }
    for event in &surface.events {
        add("event", event.declaration.as_ref());
    }
    for slot in &surface.slots {
        add("slot", slot.declaration.as_ref());
    }
    for exposed in &surface.exposed {
        add("exposed", exposed.declaration.as_ref());
    }
    for generic in &surface.generics {
        add("generic", Some(&generic.declaration));
    }
    found.sort();
    assert_all(
        &found,
        &[
            "event: 'pick-one'~",
            "event: close",
            "event: defineModel<string>('query')~",
            "exposed: count~",
            "exposed: help~",
            "generic: Item",
            "prop: 'item-id'~",
            "prop: defineModel<string>('query')~",
            "prop: size",
            "prop: title~",
            r#"slot: <slot name="foot" />~"#,
            "slot: row",
        ],
    );
}

#[test]
fn a_use_is_exact_when_it_is_the_name_alone() {
    let analysis = panel(files());
    let mut found = Vec::new();
    for reference in &analysis.references {
        found.push(line("name", &reference.location));
        let declaration = match &reference.target {
            ReferenceTarget::Script(binding) => binding.declaration.as_ref(),
            ReferenceTarget::Template(binding) => Some(&binding.declaration),
            _ => None,
        };
        found.extend(declaration.map(|at| line("  of", at)));
    }
    for usage in &analysis.usages {
        found.push(line("tag", &usage.name_location));
        let closing = usage.closing_name_location.as_ref();
        found.extend(closing.map(|at| line("closing", at)));
        if let ComponentTarget::Import { binding, .. } = &usage.target {
            found.extend(binding.declaration.as_ref().map(|at| line("  of", at)));
        }
        let props = usage.props.iter();
        found.extend(props.map(|prop| line("prop", &prop.name_location)));
        let events = usage.events.iter();
        found.extend(events.map(|event| line("event", &event.name_location)));
        let slots = usage.slots.iter();
        found.extend(slots.filter_map(|slot| Some(line("slot", slot.name_location.as_ref()?))));
    }
    assert_all(
        &found,
        &[
            "name: count~",
            "  of: count",
            "name: count",
            "  of: count",
            "name: count",
            "  of: count",
            "name: help",
            "  of: help",
            "name: help",
            "  of: help",
            "name: count",
            "  of: count",
            "name: renamed",
            "  of: renamed",
            "name: head",
            "  of: head",
            "name: deep",
            "  of: deep~",
            "name: count",
            "  of: count",
            "name: count~",
            "  of: count",
            "name: rest",
            "  of: rest",
            "name: title",
            "  of: title~",
            "tag: Card",
            "closing: Card",
            "  of: Card",
            "prop: count~",
            "prop: max",
            "prop: max-size~",
            "prop: title",
            "prop: plain",
            "prop: [count]~",
            "prop: v-model~",
            "prop: open~",
            "event: close",
            "event: pick-one~",
            "event: v-model~",
            "event: open~",
            "slot: head",
            "slot: [count]~",
            "tag: card~",
            "  of: Card",
        ],
    );
}

#[test]
fn svelte_uses_are_exact_when_they_are_the_name_alone() {
    let source = r#"<script lang="ts">
  import Card from './Card.svelte'
  let { size, title: label = '' }: { size: number; title?: string } = $props()
  let open = $state(false)
</script>
<Card {size} title={label} bind:open bind:shown={open} on:close={size} plain>
  {#snippet head(row)}{row}{/snippet}
  <b slot="foot">x</b>
</Card>
"#;
    let input = ComponentInput::new("src/Panel.svelte", source);
    let analysis = analyze(&input, NoFiles).expect("an analysis");
    let mut found = Vec::new();
    let mut add = |what: &str, location: &Location| {
        let at = location.original().expect("an original place");
        let mark = if at.exact { "" } else { "~" };
        found.push(format!("{what} {}{mark}", slice(source, at.range)));
    };
    for prop in &analysis.surface.props {
        add("declared", prop.declaration.as_ref().expect("a place"));
    }
    let card = &analysis.usages[0];
    add("tag", &card.name_location);
    add("closing", card.closing_name_location.as_ref().expect("one"));
    for prop in &card.props {
        add("prop", &prop.name_location);
    }
    for event in &card.events {
        add("event", &event.name_location);
    }
    for slot in &card.slots {
        if let Some(name) = &slot.name_location {
            add("slot", name);
        }
    }
    assert_all(
        &found,
        &[
            "declared size",
            "declared title",
            "tag Card",
            "closing Card",
            "prop size~",
            "prop title",
            "prop open~",
            "prop shown",
            "prop plain",
            "event close",
            "slot head~",
            "slot foot",
        ],
    );
}

/// A cursor leads to its place, where a replacement would insert text and
/// leave the name as it is.
#[test]
fn a_position_is_no_edit_target() {
    let document = virtual_document(&ComponentInput::new("src/Panel.vue", PANEL));
    let document = document.expect("a document");
    let written = PANEL.find("count = ref").expect("a declaration");
    let whole = ByteRange::new(written, written + "count".len());
    let copies = document.to_generated(whole);
    let copy = copies.first().expect("the script is copied").range;
    let inside = ByteRange::new(copy.start + 2, copy.start + 2);
    for location in [
        document.to_original(inside),
        document.to_declaration(inside),
    ] {
        let found = original(location.clone());
        assert_eq!(found.range, ByteRange::new(written + 2, written + 2));
        let sorted = edit_targets(&location);
        assert_eq!(sorted.targets, []);
        assert_eq!(sorted.refused[0].reason, NotEditable::Inexact);
    }
    // The name itself is one.
    let name = document.to_original(copy);
    assert_eq!(edit_targets(&name).targets[0].range, whole);
}

/// Part of a name is not the name: replacing it would leave the rest.
#[test]
fn part_of_a_name_or_more_than_one_is_no_edit_target() {
    let source = r#"<script setup lang="ts">
import Card from './Card.vue'
const count = 1
const all = { 'pick-one': count-count }
class Entry { constructor(readonly title: string, plain: number) { all[title] = plain } }
const both = "left" + "right", less = 'low'-'high'
</script>
<template>
  <Card :max-size="count-1" :label="all" @pick-one="count" />{{ count }}
  <Card :label="count-count" :max-size="count + 1" />{{ all.count }}{{ both.at(count, 2) }}
  <Card :label="'up'-'down'" :max-size="'one-two'" />{{ "top" + "end" }}
</template>
"#;
    // What stands between the bars, and whether it is one whole name.
    let names = [
        ("const |count| = 1", true),
        ("const c|ou|nt = 1", false),
        ("const |cou|nt = 1", false),
        ("const c|ount| = 1", false),
        ("const |count = 1|", false),
        ("'|pick-one|': count", true),
        ("'|pick|-one': count", false),
        ("'pick-|one|': count", false),
        ("|'pick-one'|: count", false),
        (": |count|-count", true),
        ("count-|count| }", true),
        ("all[|title|] = plain", true),
        ("readonly |title|: string", false),
        ("|plain|: number", true),
        ("=\"|count|-1\"", true),
        ("=\"c|ou|nt-1\"", false),
        ("{{ |count| }}", true),
        ("{{ |cou|nt }}", false),
        ("= \"|left|\" +", true),
        ("= \"|left\" + \"right|\"", false),
        ("'low'|-|'high'", false),
        ("=\"|count-1|\"", false),
        ("=\"count-|count|\"", true),
        ("=\"|count + 1|\"", false),
        ("{{ |all.count| }}", false),
        ("{{ all.|count| }}", true),
        ("at(|count, 2|)", false),
        ("'up'|-|'down'", false),
        ("'|up'-'down|'", false),
        ("'|one-two|'", true),
        ("{{ \"|top\" + \"end|\" }}", false),
        ("{{ \"|top|\" +", true),
    ];
    assert_names("src/Panel.vue", source, &names);

    // Between the expressions of these scripts are tags with attributes.
    let source = r#"<script setup lang="tsx">
const count = 1, text = 'one-two', both = "left" + "right"
const less = count-count, more = count + 1
const view = () => <my-part max-size={count} label="three-four">{text.length-count}</my-part>
</script>
<template><p>{{ less }}</p></template>
"#;
    let names = [
        ("const |count| = 1", true),
        ("const |count = 1|,", false),
        ("'|one-two|'", true),
        ("\"|left\" + \"right|\"", false),
        ("= |count-count|,", false),
        ("= |count + 1|", false),
        ("{|text.length|-", false),
        ("{text.|length-count|}", false),
        ("|max-size|=", true),
        ("max-|size|=", false),
        ("|label|=", true),
        ("\"|three-four|\"", true),
        ("<|my-part max-size|=", false),
        ("|view| =", true),
    ];
    assert_names("src/Panel.vue", source, &names);
}

/// A word in a comment, in text or in a longer string is part of something
/// that is no name.
#[test]
fn a_word_that_is_no_name_is_no_edit_target() {
    let source = r#"<script setup lang="ts">
const row = { 'billing.total': 1, total: 2 } // the total of it
const said = `see total ${row['billing.total']}`, short = `total`
</script>
<template>
  <p :title="row['billing.total']" :lang="'no total' + short">{{ row["net.total"] }}{{ row.total }}</p>
  <p :title="row['total']">{{ /* a total */ said }}</p>
</template>
"#;
    let names = [
        ("'|billing|.total': 1", false),
        ("'billing.|total|': 1", false),
        ("|total|: 2", true),
        ("the |total| of", false),
        ("see |total| $", false),
        ("${row['billing.|total|']}", false),
        ("${|row|[", true),
        ("`|total|`", true),
        ("|const| row", false),
        ("=\"row['billing.|total|']", false),
        ("'no |total|'", false),
        ("[\"net.|total|\"]", false),
        ("{{ row.|total| }}", true),
        ("=\"row['|total|']", true),
    ];
    assert_names("src/Panel.vue", source, &names);
}

/// A type that asks for a key declares it as well. No types are known here, so a
/// key is one name only where the syntax shows that nothing asks for it.
#[test]
fn a_key_that_a_type_may_ask_for_is_no_edit_target() {
    let source = r#"<script setup lang="ts">
const state: { ready: boolean } = { ready: true }
const deep: Row[] = [{ inner: { 'low-key': 1 } }]
const cast = { cast: 1 } as Row, checked = { checked: 1 } satisfies Row
const fixed = { fixed: [({ nested: 1 })], ['quoted']: { more: 2 } } as const
need({ given: 1 }), (state.later = { later: 1 })
const made = ref({ made: 1 }), { taken } = { taken: 1 }
const run = () => ({ result: 1 }), picked = fixed ? { picked: 1 } : null
class Entry { part = { part: 1 } }
const linked = { __proto__: null, [fixed.length]: 1, plain() { return { local: 1 } } }
</script>
<template>
  <Card :value="{ shown: 1 }" @pick="need({ sent: 1 })" />{{ { text: 1 } }}
</template>
"#;
    let names = [
        ("const state: { |ready|: boolean", true),
        ("= { |ready|: true", false),
        ("[{ |inner|: {", false),
        ("'|low-key|': 1", false),
        ("{ |cast|: 1 }", false),
        ("{ |checked|: 1 }", false),
        ("{ |fixed|: [(", true),
        ("({ |nested|: 1 })", true),
        ("['|quoted|']: {", true),
        ("{ |more|: 2 }", true),
        ("{ |given|: 1 }", false),
        ("state.|later| =", true),
        ("{ |later|: 1 }", false),
        ("{ |made|: 1 }", false),
        ("{ |taken|: 1 }", false),
        ("{ |result|: 1 }", false),
        ("{ |picked|: 1 }", false),
        ("Entry { |part| =", true),
        ("{ |part|: 1 }", false),
        ("{ |__proto__|: null", false),
        ("[|fixed|.length]: 1", true),
        ("|plain|() {", true),
        ("{ |local|: 1 }", false),
        ("{ |shown|: 1 }", false),
        ("{ |sent|: 1 }", false),
        ("{ |text|: 1 }", false),
    ];
    assert_names("src/Panel.vue", source, &names);

    // In JavaScript a comment can give the type.
    let source = r#"<script setup>
/** @type {{ first: number }} */
const above = { first: 1 }
const /** @type {Row} */ between = { second: 1 }
const inside = /** @type {Row} */ ({ third: 1 })
const part = { fourth: /** @satisfies {Row} */ ({ fifth: 1 }) }
/** @typedef {{ sixth: number }} Row is no @typed note */
const plain = { sixth: 1 }
/** What it is. */
const said = { seventh: 1 }
</script>
<template><p>{{ said }}</p></template>
"#;
    let names = [
        ("above = { |first|: 1", false),
        ("{ |second|: 1", false),
        ("{ |third|: 1", false),
        ("{ |fifth|: 1", false),
        ("{ |sixth|: 1", true),
        ("{ |seventh|: 1", true),
    ];
    assert_names("src/Panel.vue", source, &names);
}

/// A member of a class or an interface can be the one that the class implements
/// or that either of them overrides, and then both have the name. The same goes
/// for the types written in them.
#[test]
fn a_member_that_another_type_may_declare_is_no_edit_target() {
    let source = r#"<script lang="ts">
interface Row { part: number; size: { wide: number }; run(by: { times: number }): void }
interface Long extends Row { length: number; stretch(by: { amount: number }): void }
const kept = 'kept'
class Entry<T extends { id: number }> implements Row {
  part = 1; #own = 2; ['quoted'] = 3; [kept] = 4
  size = { wide: 5 } as { wide: number }
  get total() { return this.part + this.#own }
  run(by: { times: number }) { const local: { inner: number } = { inner: by.times }; return local }
}
abstract class Late extends Entry<Row & { id: 1 }> {
  abstract open: { deep: number }; accessor late = 1; static made = 2
  constructor(readonly given: number) { super(); class Free { free = given } }
  nested = class { below = 1 }
  static { const bit: { tiny: number } = { tiny: 1 } }
}
class Plain { alone = 1; act(by: { count: number }) {} }
export const written = class { fresh = 1 }, listed = [class { second = 2 }]
export const typed: new () => Row = class { third = 3 }, handed = need(class { fourth = 4 })
</script>
<template><p>{{ kept }}</p></template>
"#;
    let names = [
        ("Row { |part|: number", false),
        ("|size|: { wide: number }; run", false),
        ("size: { |wide|: number }; run", false),
        ("|run|(by: { times: number }): void", false),
        ("run(by: { |times|: number }): void", false),
        ("Row { |length|: number", false),
        ("|stretch|(by", false),
        ("stretch(|by|", true),
        ("{ |amount|: number }", false),
        ("extends { |id|: number }", true),
        ("  |part| = 1", false),
        ("|#own| = 2", true),
        ("['|quoted|'] =", false),
        ("[|kept|] =", true),
        ("|size| = { wide", false),
        ("as { |wide|: number }", false),
        ("get |total|()", false),
        ("this.|part| +", true),
        ("|run|(by: { times: number }) {", false),
        ("run(by: { |times|: number }) {", false),
        ("const local: { |inner|: number }", true),
        ("abstract |open|:", false),
        ("open: { |deep|:", false),
        ("accessor |late| =", false),
        ("static |made| =", false),
        ("Free { |free| =", true),
        ("|nested| = class", false),
        ("class { |below| = 1", false),
        ("bit: { |tiny|: number }", true),
        ("Plain { |alone| =", true),
        ("|act|(by", true),
        ("{ |count|: number }", true),
        ("class { |fresh| =", true),
        ("[class { |second| =", true),
        ("class { |third| =", false),
        ("class { |fourth| =", false),
    ];
    assert_names("src/Panel.vue", source, &names);

    // In JavaScript a comment can say what a class implements.
    let source = r#"<script>
/** @implements {Row} */
class First { first = 1 }
/** @implements {Row} */
export class Second { second = 1 }
/** A plain one, unlike what @implementsRow says. */
export class Third { /** @type {number} */ third = 1 }
export const made = /** @implements {Row} */ (class { fourth = 1 })
/** @implements {Row} */
export default class { fifth = 1 }
</script>
<template><p>{{ 1 }}</p></template>
"#;
    let names = [
        ("First { |first| =", false),
        ("Second { |second| =", false),
        ("*/ |third| =", true),
        ("class { |fourth| =", false),
        ("class { |fifth| =", false),
    ];
    assert_names("src/Panel.vue", source, &names);
}

/// Declarations of one name are one type, whose members any of them can have
/// from elsewhere, and so are the parts of an intersection. What a type is made
/// of keeps the members that are declared there alone.
#[test]
fn a_member_of_a_type_that_is_declared_in_parts_is_no_edit_target() {
    let source = r#"<script lang="ts">
interface Ready { ready(): void; calm: 1 }
interface Other { ready: 2 }
interface Panel extends Ready {}
class Panel { ready() { return 1 } own = { inner: 2 }; #part = 3 }
interface Twice { once: { deep: number } }
interface Twice { more: number }
interface Apart { first: number }
interface Lone { single: number }
type Both = Ready & { joined: number }
type Arms = Ready & ({ left: number } | { right: number })
type Alone = { alone: number }
type Base = { value: string }
type Renamed = Base
interface Props extends Renamed { value: 'a' }
type Step = { kind: 'a'; one: 1 } | { kind: 'b' }
let near: { id: 1 } | null, far: { id: 2 } | null
declare global { interface Window { opened: number } }
declare module 'vue' { interface Extra { extra: number } }
</script>
<script setup lang="ts">
interface Apart { second: number }
const row = 1
</script>
<template><p>{{ row }}</p></template>
"#;
    let names = [
        ("Ready { |ready|(): void", false),
        ("|calm|: 1", true),
        ("Other { |ready|:", true),
        ("Panel { |ready|() {", false),
        ("|own| = {", false),
        ("|#part| =", true),
        ("Twice { |once|:", false),
        ("{ |deep|: number }", false),
        ("Twice { |more|:", false),
        ("Apart { |first|:", false),
        ("Lone { |single|:", true),
        ("& { |joined|:", false),
        ("({ |left|:", false),
        ("{ |right|:", false),
        ("{ |alone|:", true),
        ("Base = { |value|:", false),
        ("Renamed { |value|:", false),
        ("Step = { |kind|:", false),
        ("|one|: 1", true),
        ("{ |kind|: 'b'", false),
        ("near: { |id|:", true),
        ("far: { |id|:", true),
        ("Window { |opened|:", false),
        ("Extra { |extra|:", false),
        ("Apart { |second|:", false),
    ];
    assert_names("src/Panel.vue", source, &names);
}

/// Two types of other files can declare one member of the surface. The place
/// that is named is only one of them, so an edit there leaves the other behind.
#[test]
fn a_member_that_two_imported_types_declare_is_no_edit_target() {
    let one = "export interface One { value: string; first: 1 }\nexport type Same = { value: string }\nexport class Parent { value = '' }\nexport const one = { value: '', first: 1 }\nexport interface OneCalls { value: []; first: [] }\nexport interface OneSlots { value(props: {}): void; first(props: {}): void }\n";
    let two = "export interface Two { value: string; second?: 2 }\nexport type Same = { value: string }\nexport const two = { value: '', second: 2 }\nexport interface TwoCalls { value: []; second: [] }\nexport interface TwoSlots { value(props: {}): void; second(props: {}): void }\nexport interface Nested extends Two { third: 3 }\n";
    let both = "import { one, Parent } from './one'\nimport { two } from './two'\nimport type { One, Same } from './one'\nimport type { Nested, Same as Again, Two } from './two'\nexport type Alias = One & Two\nexport interface Heir extends One, Two {}\nexport interface Late extends Nested, One {}\nexport interface Over extends One { value: 'a' }\nexport type Twins = Same & Again\nexport interface Single extends Two { first: 1 }\nexport interface Left extends One { left: 1 }\nexport interface Right extends One { right: 1 }\nexport class Kid extends Parent { value = 'a' }\nexport class Heiress extends Parent { more = 'a' }\nexport interface Changed { countModifiers: object; modelModifiers: object }\nexport const spread = { ...one, ...two }\nexport const longer = { ...one, more: 1 }\n";
    let imports = "import type { One, OneCalls, OneSlots } from './one'\nimport type { Two, TwoCalls, TwoSlots } from './two'\nimport type { Alias, Changed, Heir, Heiress, Kid, Late, Left, longer, Over, Right, Single, spread, Twins } from './both'\n";
    let mut wrong = Vec::new();
    for (declared, expected) in [
        ("defineProps<One>()", "first value"),
        ("defineProps<Single>()", "first~ second value"),
        ("defineProps<One & Two>()", "first second value~"),
        ("defineProps<Two & One>()", "first second value~"),
        ("defineProps<Alias>()", "first second value~"),
        ("defineProps<Heir>()", "first second value~"),
        ("defineProps<Late>()", "first second third~ value~"),
        ("defineProps<Over>()", "first value~"),
        // Both lead to the one declaration there is.
        ("defineProps<Left & Right>()", "first left~ right~ value"),
        ("defineProps<One & One>()", "first value"),
        ("defineProps<Kid>()", "value~"),
        ("defineProps<Heiress>()", "more~ value"),
        ("defineProps<typeof spread>()", "first second value~"),
        ("defineProps<typeof longer>()", "first more value"),
        ("defineProps<{ value: 'a' } & One>()", "first value~"),
        ("defineProps<One & { value: 'a' }>()", "first value~"),
        ("defineProps<Twins>()", "value~"),
        ("defineProps<Partial<One & Two>>()", "first second value~"),
        (
            "defineProps<Pick<Heir, 'value' | 'first'>>()",
            "first value~",
        ),
        (
            "defineProps<Omit<One, 'value'> & Two>()",
            "first second value",
        ),
        (
            "withDefaults(defineProps<One & Two>(), { second: 2 })",
            "first second value~",
        ),
        (
            "interface Own extends One { value: 'a' }\ndefineProps<Own>()",
            "first value~",
        ),
        (
            "interface Own extends One, Two { own: 1 }\ndefineProps<Own>()",
            "first own~ second value~",
        ),
        ("defineEmits<OneCalls>()", "first value"),
        ("defineEmits<OneCalls & TwoCalls>()", "first second value~"),
        ("defineSlots<OneSlots>()", "first value"),
        ("defineSlots<OneSlots & TwoSlots>()", "first second value~"),
        ("let {}: One = $props()", "first value"),
        ("let {}: One & Two = $props()", "first second value~"),
        ("let {}: Heir = $props()", "first second value~"),
        // The pattern repeats a name that the type declares.
        ("let { value: v }: One = $props()", "first value"),
        (
            "let { value: v }: One & Two = $props()",
            "first second value~",
        ),
        ("let { value: v }: One | Two = $props()", "value~"),
        ("let { value: v } = $props()", "value"),
        // A model declares its prop beside the one of the props.
        (
            "defineProps<One>()\ndefineModel<string>('value')",
            "first value~",
        ),
        (
            "defineProps<{ value: string }>()\ndefineModel<string>('value')",
            "value~",
        ),
        (
            "defineProps<One>()\ndefineModel<string>('second')",
            "defineModel<string>('second')~ first value",
        ),
        // Vue adds a prop for the modifiers of a model.
        (
            "defineProps<Changed>()\ndefineModel('count')",
            "countModifiers~ defineModel('count')~ modelModifiers",
        ),
        (
            "defineProps<Changed>()\ndefineModel()",
            "countModifiers defineModel()~ modelModifiers~",
        ),
        (
            "defineProps<Changed>()\ndefineModel('model')",
            "countModifiers defineModel('model')~ modelModifiers~",
        ),
    ] {
        let svelte = declared.contains("$props");
        let (path, script) = if svelte {
            ("src/Panel.svelte", "<script lang=\"ts\">")
        } else {
            ("src/Panel.vue", "<script setup lang=\"ts\">")
        };
        let source = format!("{script}\n{imports}{declared}\n</script>\n");
        let files = Files::new([
            ("src/one.ts", one),
            ("src/two.ts", two),
            ("src/both.ts", both),
        ]);
        let input = ComponentInput::new(path, &*source);
        let surface = analyze(&input, files.clone()).expect(declared).surface;
        let props = surface.props.iter().map(|prop| prop.declaration.as_ref());
        let events = surface
            .events
            .iter()
            .filter(|event| !event.name.starts_with("update:"))
            .map(|event| event.declaration.as_ref());
        let slots = surface.slots.iter().map(|slot| slot.declaration.as_ref());
        let texts = Texts {
            path,
            source: &source,
            files: &files,
        };
        let mut found: Vec<_> = props
            .chain(events)
            .chain(slots)
            .map(|place| texts.at(place.expect(declared)))
            .collect();
        found.sort();
        let found = found.join(" ");
        if found != expected {
            wrong.push(format!("{declared}: {found}, not {expected}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Two that one type is made of can both declare a member, wherever that type
/// is put together: in a union, with type arguments, from a variable that holds
/// a class, or by a comment. What is only named beside another is not one type
/// with it.
#[test]
fn a_member_that_two_parts_of_one_type_declare_is_no_edit_target() {
    let source = r#"<script lang="ts">
type Nested = { data: { kind: 'a' } } | { data: { kind: 'b' } }
interface Text { shown: 1; bold: true }
interface Mark { shown: 2 }
type Named = { of: Text } | { of: Partial<Mark> }
interface Base { value: string; plain: number }
type With<T> = T & { value: 'a' }
type Filled = With<Base>
interface Deep { deep: string }
type Drafts<T> = Partial<T & { deep: 'a' }>
type Draft = Readonly<Drafts<Deep>>
type Keyed = { [K in keyof Keys]: string } & { key: 1 }
interface Keys { key: 0 }
interface Loads { load(by: 1): void; load(by: 2): void; get size(): number; set size(to: number) }
interface Row { id: 1 }
interface Group { id: 2 }
type Lists = { rows: Row[]; groups: Group[]; map: Map<Row, Group> }
type Ids = Row['id'] | Group['id']
type Keyof = keyof Row | keyof Group
type Copy = { [K in keyof Row]: Group[K] }
type Picked<T> = T extends Row ? T : Group
interface Table<R, G> { left: R; right: G }
interface Index extends Table<Row, Group> { index: 1 }
interface Column<R> { id: string; cell(row: R): void }
type Columns = Column<Row> | Column<Group>
let row: Row | null, group: Group | null
const First = class { turn = 1 }
class Second extends First { turn = 2 }
class Mixed { mix = 1 }
const Mixin = mixed(Mixed)
class Third extends Mixin { mix = 2 }
interface Called { named: string }
class Person implements Called { constructor(readonly named: string) {} }
class Shown { show() {} }
/** @implements {Shown} */
class Shows { show() {} }
function link(from: { at: 1 }, to: { at: 2 }) {}
interface Bound { bound: 1; free: 1 }
interface Prints { print(on: { paper: 1 }): void; get ink(): { tone: 1 } }
interface Printer extends Prints { print: (on: { paper: 2 }) => void; ink: { tone: 2 } }
interface Old { old: 1; aged: 1 }
type Overwrite<T, U> = { [K in Exclude<keyof T, keyof U>]: T[K] } & U
type Renewed = Overwrite<Old, { old: 2 }>
interface Whole { piece: 1; rest: 1 }
type Only<T, K extends keyof T> = { [P in K]: T[P] }
type Slice = Only<Whole, 'piece'> & { piece: 2 }
type Listed = { items: Array<{ entry: 1 }> } | { items: Array<{ entry: 2 }> }
interface Cells { cells: { cell: 1 }[]; draft: Partial<{ tip: 1 }>; pair: Map<{ side: 1 }, { edge: 1 }> }
interface Spelled extends Cells { cells: Array<{ cell: 2 }>; draft: { tip: 2 }; pair: Map<{ edge: 2 }, { side: 2 }> }
interface Kept { by: Record<string, { mark: 1 }> }
type Records = Kept & { by: { [name: string]: { mark: 2 } } }
interface Paint { get tint(): { hue: 1 }; set tint(to: { hue: 2 }) }
interface Shop { id: 5 }
interface Form { id: 6 }
export default interface Merged { merged: 1 }
export default class { joined = 2 }
</script>
<script setup lang="ts" generic="T extends Bound & { bound: 2 }">
const props = defineProps<{ id: number; row: Row; group: Group }>()
const near = ref<{ id: 3 }>(), far = ref<{ id: 4 }>()
const kept = props.row
const stop = watch([near, far], ([now]) => kept)
const shop = props.row as Shop
const form = useForm<Form>()
const saved = form.save(props)
class Cell { part = kept ?? near; whole = [near, far] }
</script>
<template><p>{{ kept }}</p></template>
"#;
    let names = [
        ("Nested = { |data|:", false),
        ("Nested = { data: { |kind|:", false),
        ("{ |data|: { kind: 'b'", false),
        ("Text { |shown|:", false),
        ("Mark { |shown|:", false),
        ("|bold|: true", true),
        ("Base { |value|:", false),
        ("|plain|: number", true),
        ("|load|(by: 1)", false),
        ("|load|(by: 2)", false),
        ("Deep { |deep|:", false),
        ("T & { |deep|:", false),
        ("Keys { |key|:", false),
        ("string } & { |key|:", false),
        ("|left|: R", true),
        ("|index|: 1", false),
        ("Column<R> { |id|:", true),
        ("|cell|(row", true),
        ("defineProps<{ |id|:", true),
        ("near = ref<{ |id|:", true),
        ("far = ref<{ |id|:", true),
        ("|part| = kept", true),
        ("get |size|()", false),
        ("set |size|(", false),
        ("Row { |id|:", true),
        ("Group { |id|:", true),
        ("|rows|: Row", true),
        ("class { |turn| = 1", false),
        ("First { |turn| = 2", false),
        ("Mixed { |mix| = 1", false),
        ("Mixin { |mix| = 2", false),
        ("Called { |named|:", false),
        ("Shown { |show|()", false),
        ("Shows { |show|()", false),
        ("from: { |at|:", true),
        ("to: { |at|:", true),
        ("Bound { |bound|:", false),
        ("|free|: 1", true),
        ("on: { |paper|: 1", false),
        ("on: { |paper|: 2", false),
        ("|tone|: 1", false),
        ("|tone|: 2", false),
        ("Old { |old|:", false),
        ("|aged|: 1", true),
        ("Old, { |old|:", false),
        ("Whole { |piece|:", false),
        ("|rest|: 1", true),
        ("& { |piece|: 2", false),
        ("|entry|: 1", false),
        ("|entry|: 2", false),
        ("|cell|: 1", false),
        ("|cell|: 2", false),
        ("|tip|: 1", false),
        ("|tip|: 2", false),
        ("|mark|: 1", false),
        ("|mark|: 2", false),
        ("|side|: 1", true),
        ("|side|: 2", false),
        ("|edge|: 1", true),
        ("|edge|: 2", false),
        ("|hue|: 1", false),
        ("|hue|: 2", false),
        ("Shop { |id|:", true),
        ("Form { |id|:", true),
        ("Merged { |merged|:", false),
        ("class { |joined| =", false),
    ];
    assert_names("src/Panel.vue", source, &names);
}

/// Nobody can call what the language names otherwise.
#[test]
fn a_name_the_language_gives_is_no_edit_target() {
    let source = r#"<script lang="ts">
import { default as Card, own as other } from './Card.vue'
import rows from './rows.json' with { type: 'json' }
export class Entry { constructor(plain: number) { this.own = new.target ?? undefined } }
export const all = [Entry.prototype, import.meta.env, module.exports, rows.default, Card, other]
export const more = [exports.total, module['exports'], rows.constructor]
export const kept = { default: 1, exports: 2 }
</script>
<template><Card>{{ more }}{{ all }}</Card></template>
"#;
    let names = [
        ("{ |default| as", false),
        ("as |Card|,", true),
        (", |own| as", true),
        ("{ |type|: 'json'", false),
        ("'|json|' }", false),
        ("|constructor|(", false),
        ("this.|own| =", true),
        ("new.|target| ", false),
        ("?? |undefined|", false),
        ("[|Entry|.prototype", true),
        ("Entry.|prototype|", false),
        ("import.|meta|.env", false),
        ("meta.|env|,", true),
        ("|module|.exports", false),
        ("module.|exports|", false),
        ("rows.|default|", false),
        ("|exports|.total", false),
        ("exports.|total|", true),
        ("module['|exports|']", false),
        ("rows.|constructor|", false),
        ("{ |default|: 1", false),
        (", |exports|: 2", true),
    ];
    assert_names("src/Panel.vue", source, &names);
}

/// `v-model:open` names the prop `open` and the event `update:open`; `:open`
/// names the prop only, and `default` is a name that the language gives.
#[test]
fn the_argument_of_a_directive_is_an_edit_target_if_it_is_one_name() {
    let source = r#"<script setup lang="ts">
import Card from './Card.vue'
const shown = 1, size = 2
</script>
<template><Card v-model:open="shown" :wide="size" :default="size" /></template>
"#;
    let document = virtual_document(&ComponentInput::new("src/Panel.vue", source));
    let document = document.expect("a document");
    for (name, whole) in [("open", false), ("wide", true), ("default", false)] {
        let start = source.find(&format!(":{name}=")).expect(name) + 1;
        let argument = ByteRange::new(start, start + name.len());
        let repeats = document.text.match_indices(name);
        let copies = repeats.map(|(at, _)| ByteRange::new(at, at + name.len()));
        let mut found = 0;
        for location in copies.filter_map(|copy| document.to_original(copy)) {
            if location.original().is_some_and(|at| at.range == argument) {
                found += 1;
                let targets = edit_targets([&location]).targets;
                assert_eq!(targets.len(), usize::from(whole), "{name}");
            }
        }
        assert!(found > 0, "{name} has no copy");
    }
}

/// `{title}` names the property and the variable, with spaces as without.
#[test]
fn a_svelte_shorthand_is_no_edit_target() {
    let source = r#"<script lang="ts">
  import Child from './Child.svelte'
  let title = 'a', label = 'b', hint = 'c', plain = 'd'
</script>
<Child { title } {label} {
  hint
} text={ plain } />
"#;
    let names = [
        ("let |title| =", true),
        ("{ |title| }", false),
        ("{|label|}", false),
        ("{\n  |hint|\n}", false),
        ("text={ |plain| }", true),
    ];
    assert_names("src/Page.svelte", source, &names);
}

/// Checks each text of `source` between bars, given with the text around it:
/// whether it is reported as one whole name and offered for an edit.
fn assert_names(path: &str, source: &str, names: &[(&str, bool)]) {
    let input = ComponentInput::new(path, source);
    let document = virtual_document(&input).expect("a document");
    for &(marked, whole) in names {
        let parts: Vec<_> = marked.split('|').collect();
        let [before, text, after] = parts[..] else {
            panic!("{marked}");
        };
        let line = source.find(&parts.concat()).expect(marked) + before.len();
        let written = ByteRange::new(line, line + text.len());
        assert!(source[written.end..].starts_with(after));
        // The text of a range may be copied without the range being a name.
        let mut copies = document.to_generated(written);
        copies.retain(|copy| copy.range.slice(&document.text) == text);
        assert!(!copies.is_empty(), "{marked} has no copy");
        for copy in copies {
            for location in [
                document.to_original(copy.range),
                document.to_declaration(copy.range),
            ] {
                let found = original(location.clone());
                assert_eq!((found.range, found.exact), (written, whole), "{marked}");
                let sorted = edit_targets(&location);
                assert_eq!(sorted.targets.len(), usize::from(whole), "{marked}");
                let reasons = sorted.refused.iter().map(|refused| refused.reason);
                assert!(reasons.eq((!whole).then_some(NotEditable::Inexact)));
            }
        }
    }
}

/// A name of the script is found whatever state the styles are in, as they are
/// while they are being typed.
#[test]
fn an_unfinished_style_takes_no_name_of_the_script_away() {
    for (lang, style) in [
        ("css", ".a { content: \"é"),
        ("css", "@import \"é"),
        ("css", "@import url(\"é"),
        ("css", ".a[title=\"é"),
        ("scss", "@use \"é"),
        ("less", ".a { content: 'é"),
    ] {
        let source = format!(
            "<script setup>\nconst count = 1\n</script>\n<template>{{{{ count }}}}</template>\n<style lang=\"{lang}\">{style}</style>\n"
        );
        assert_names("src/Panel.vue", &source, &[("const |count| =", true)]);
        analyze(&ComponentInput::new("src/Panel.vue", &source), NoFiles).expect("an analysis");
    }
}

#[test]
fn what_is_generated_or_not_exact_is_no_edit_target() {
    let analysis = panel(files());
    let input = ComponentInput::new("src/Panel.vue", PANEL);
    let document = virtual_document(&input).expect("a document");

    // The name TypeScript finds a component's props by is written nowhere.
    let name = "__VerterPublicProps";
    let start = document.text.find(&format!("type {name}")).expect(name) + "type ".len();
    let props = document.to_original(ByteRange::new(start, start + name.len()));
    assert!(is_generated(props.clone()));
    let generated = props.expect("generated");
    assert_eq!(generated.original(), None);
    let Location::Generated(at) = &generated else {
        panic!("{generated:?}");
    };
    assert_eq!(at.document, document.file_name);
    assert_eq!(at.component, "src/Panel.vue");
    assert!(at
        .construct
        .is_some_and(|kind| kind != ConstructKind::TemplateRef));

    let uses: Vec<Location> = analysis
        .references
        .iter()
        .filter(|reference| reference.name == "count")
        .map(|reference| reference.location.clone())
        .collect();
    let locations = uses.iter().chain([&generated]).chain(&uses);
    let sorted = edit_targets(locations);
    let exact: Vec<_> = uses
        .iter()
        .map(|location| original(Some(location.clone())))
        .filter(|location| location.exact)
        .collect();
    assert!(exact.len() > 1 && exact.len() < uses.len());
    let targets = sorted.targets.iter();
    assert!(targets.map(|target| (&target.path, target.range)).eq(exact
        .iter()
        .map(|location| (&location.path, location.range))));
    let refused: Vec<_> = sorted
        .refused
        .iter()
        .map(|refused| match (&refused.location, refused.reason) {
            (Location::Original(at), NotEditable::Inexact) => slice(PANEL, at.range),
            (Location::Generated(_), NotEditable::Generated) => "generated",
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(refused, ["count", "count", "generated"]);
}

#[test]
fn a_member_of_an_unknown_name_is_no_edit_target() {
    let tags = "<Gone /><Gone.Icon></Gone.Icon><Gone.Icon />";
    for (path, source) in [
        ("src/Page.svelte", format!("{tags}\n")),
        ("src/Page.vue", format!("<template>{tags}</template>\n")),
    ] {
        let input = ComponentInput::new(path, &source);
        let analysis = analyze(&input, NoFiles).expect("an analysis");
        let usages = &analysis.usages;
        assert!(usages
            .iter()
            .all(|usage| matches!(usage.target, ComponentTarget::Unresolved)));
        let names = usages.iter().flat_map(|usage| {
            std::iter::once(&usage.name_location).chain(&usage.closing_name_location)
        });
        let edits = edit_targets(names);
        let targets = edits.targets.iter();
        let exact: Vec<_> = targets.map(|at| slice(&source, at.range)).collect();
        assert_eq!(exact, ["Gone"], "{path}");
        let refused = edits.refused.iter();
        let refused: Vec<_> = refused
            .map(|refused| match (&refused.location, refused.reason) {
                (Location::Original(at), NotEditable::Inexact) => slice(&source, at.range),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(refused, ["Gone.Icon"; 3], "{path}");
    }
}
