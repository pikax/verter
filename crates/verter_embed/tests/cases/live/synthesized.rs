//! What the synthesized declarations of a virtual document stand for, asked of
//! those a plain TypeScript program finds behind the names in it.
//!
//! The workspace's installed TypeScript and Vue are used.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use verter_embed::{
    virtual_document, virtual_project, ByteRange, ComponentInput, FileAccess, Location, StandsFor,
    VirtualDocument, VirtualProject,
};

use super::super::companion::sources;
use super::super::support::{assert_lines, original, spelled, Disk};
use super::super::virtual_code::FORM;
use super::installed;
use super::typescript::{check, program};

/// Each statement of the script reads one part of `Form.vue`.
const USES: &str = r#"<script setup lang="ts">
import Form from './Form.vue'
const form = new Form({ title: '' })
form.$props.title
form.$props.open
form.$props.openModifiers
form.$emit
form.$slots.footer
form.focus
</script>
<template><p /></template>
"#;

/// A declaration in a document, and the first name that led there.
struct Led<'p> {
    from: &'p VirtualDocument,
    name: &'p str,
    to: &'p VirtualDocument,
    declared: ByteRange,
}

/// Where the names in the documents of `follow` lead.
fn led<'p>(package: &Path, project: &'p VirtualProject, follow: &[&str]) -> Vec<Led<'p>> {
    let documents: BTreeMap<&str, _> = project
        .documents
        .iter()
        .map(|document| (&*document.file_name, (document, document.offsets())))
        .collect();
    let mut program = program(project);
    program["options"]["jsx"] = json!("preserve");
    program["follow"] = json!(follow);
    let answer = check(package, &program);
    let rows = answer["led"].as_array().expect("a list");
    rows.iter()
        .map(|row| {
            let place = |at: usize| {
                let number = |at: usize| row[at].as_u64().expect("a number") as usize;
                let (document, offsets) = &documents[row[at].as_str().expect("a name")];
                let range = offsets.range_to_bytes(number(at + 1)..number(at + 2));
                (*document, range.expect("a range of the document"))
            };
            let (from, name) = place(0);
            let (to, declared) = place(3);
            Led {
                from,
                name: name.slice(&from.text),
                to,
                declared,
            }
        })
        .collect()
}

/// What `declared` is, with the text it stands for in `source`.
fn told(document: &VirtualDocument, source: &str, declared: ByteRange) -> String {
    let Some(stands_for) = document.stands_for(declared) else {
        let written = original(document.to_original(declared));
        return format!("written {}", written.range.slice(source));
    };
    match stands_for {
        StandsFor::Construct { kind, range, .. } if range == ByteRange::new(0, source.len()) => {
            format!("{kind:?}, the whole file")
        }
        StandsFor::Construct { kind, range, .. } => format!("{kind:?} {}", range.slice(source)),
        other => format!("{other:?}"),
    }
}

#[test]
fn a_use_of_each_part_of_a_component_leads_to_what_declares_it() {
    let package = installed();
    let root = spelled(&package);
    let paths = ["Form.vue", "Uses.vue"].map(|name| format!("{root}/virtual-form/{name}"));
    let inputs = [(&paths[0], FORM), (&paths[1], USES)]
        .map(|(path, text)| ComponentInput::new(path, text).with_root(&root));
    let project = virtual_project(&inputs, Disk).expect("the project");
    let [form, uses] = &project.documents[..] else {
        panic!("two documents");
    };
    assert!(form.complete && uses.complete);

    let (outside, inside): (Vec<_>, Vec<_>) =
        led(&package, &project, &[&uses.file_name, &form.file_name])
            .into_iter()
            .filter(|led| led.to == form)
            .partition(|led| led.from == uses);
    let line = |led: &Led<'_>| format!("{}: {}", led.name, told(form, FORM, led.declared));
    assert_lines(
        &outside.iter().map(line).collect::<Vec<_>>(),
        r"
        Form: Component, the whole file
        $props: Props defineProps<{ title: string; pick?: Item }>()
        title: Props title
        open: Model defineModel<boolean>('open')
        openModifiers: Model defineModel<boolean>('open')
        $emit: Emits defineEmits<{ save: [id: number] }>()
        $slots: Slots defineSlots<{ footer(props: { total: number }): unknown }>()
        footer: Slots footer
        focus: written focus
        ",
    );
    // What the generator calls these is its own affair.
    let told = |led: &Led<'_>| told(form, FORM, led.declared);
    let inside: BTreeSet<String> = inside.iter().map(told).collect();
    for expected in [
        "GenericParameter Item extends string",
        "Exposed defineExpose({ focus })",
        "Helper",
        "TemplateRef field",
        "ScriptBinding emit",
    ] {
        assert!(
            inside.contains(expected),
            "{expected} is not in {inside:#?}"
        );
    }
}

/// Every name each of `documents` declares, as TypeScript binds it. The one
/// program over them visits each of them once, and nothing else.
fn declared(documents: &[&VirtualDocument]) -> Vec<Vec<ByteRange>> {
    let program = json!({
        "options": { "allowJs": true, "jsx": "preserve", "noLib": true, "noResolve": true },
        "roots": documents.iter().map(|d| &d.file_name).collect::<Vec<_>>(),
        "documents": documents.iter().map(|d| (&d.file_name, &d.text)).collect::<Vec<_>>(),
        "files": [],
        "imports": [],
        "declared": true,
    });
    let answer = check(&installed(), &program);
    let visited = answer["declared"].as_array().expect("a list");
    let mut visited: Vec<(&str, &Value)> = visited
        .iter()
        .map(|file| (file[0].as_str().expect("a name"), &file[1]))
        .collect();
    visited.sort_by_key(|(name, _)| *name);
    let mut expected: Vec<&str> = documents.iter().map(|d| &*d.file_name).collect();
    expected.sort_unstable();
    let names: Vec<&str> = visited.iter().map(|(name, _)| *name).collect();
    assert_eq!(names, expected, "each document is visited once");

    let ranges = documents.iter().map(|document| {
        let offsets = document.offsets();
        let at = names.binary_search(&&*document.file_name);
        let (_, names) = visited[at.expect("it was visited")];
        let names = names.as_array().expect("a list").iter();
        names
            .map(|name| {
                let number = |at: usize| name[at].as_u64().expect("a number") as usize;
                let range = offsets.range_to_bytes(number(0)..number(1));
                range.expect("a range of the document")
            })
            .collect()
    });
    ranges.collect()
}

/// Components that between them take the generator to every place where it
/// writes a declaration. After each: what is told of the declarations beside
/// the author's own text and the helpers that are the same in every document.
/// A line has how many are told the same, the kind, and where in the source the
/// construct starts, with its text.
///
/// A document that leaves a part of the template out is `not complete`.
///
/// A place that says nothing answers `Unknown`, and one that says something
/// else than it should changes two numbers. What the generator calls its
/// declarations is its own affair, and only a failure shows it.
const DECLARING: &[(&str, &str, &str)] = &[
    (
        "Form.vue",
        FORM,
        "
        3 at 0: Component, the whole file
        4 at 33: GenericParameter Item extends string
        3 at 95: Props defineProps<{ title: string; pick?: Item }>()
        2 at 109: Props title
        2 at 124: Props pick
        1 at 147: ScriptBinding emit
        1 at 154: Emits defineEmits<{ save: [id: number] }>()
        3 at 168: Emits save
        1 at 206: Slots defineSlots<{ footer(props: { total: number }): unknown }>()
        1 at 220: Slots footer
        1 at 227: Slots props
        1 at 236: Slots total
        10 at 280: Model defineModel<boolean>('open')
        1 at 315: TemplateRef field
        1 at 388: Exposed defineExpose({ focus })
        2 at 436: Element input
        1 at 462: EventHandler emit('save', 1)
        ",
    ),
    (
        "Runtime.vue",
        r#"<script setup lang="ts">
defineProps({ size: Number, 'data-mark': String })
const emit = defineEmits({ save: (id: number) => id > 0 })
</script>
<template><p :id="String(size)" @click="emit('save', 1)">{{ dataMark }}</p></template>
"#,
        "
        4 at 0: Component, the whole file
        4 at 25: Props defineProps({ size: Number, 'data-mark': String })
        1 at 39: Props size
        1 at 53: Props 'data-mark'
        1 at 82: ScriptBinding emit
        2 at 89: Emits defineEmits({ save: (id: number) => id > 0 })
        1 at 103: Emits save
        1 at 110: Emits id
        2 at 156: Element p
        1 at 185: EventHandler emit('save', 1)
        ",
    ),
    (
        "Names.vue",
        r#"<script setup>
const props = defineProps(['size'])
const emit = defineEmits(['save'])
const local = 1
</script>
<template><p @click="emit('save')">{{ size }}{{ local }}</p></template>
"#,
        "
        4 at 0: Component, the whole file
        3 at 29: Props defineProps(['size'])
        3 at 42: Props 'size'
        1 at 57: ScriptBinding emit
        1 at 64: Emits defineEmits(['save'])
        1 at 92: ScriptBinding local
        2 at 123: Element p
        1 at 133: EventHandler emit('save')
        ",
    ),
    (
        "Events.vue",
        r#"<script setup lang="ts">
defineEmits<{ (event: 'save', id: number): void; (event: 'close'): void }>()
</script>
<template><a href="/">x</a></template>
"#,
        "
        7 at 0: Component, the whole file
        1 at 25: Emits defineEmits<{ (event: 'save', id: number): void; (event: 'close'): void }>()
        4 at 40: Emits event
        4 at 55: Emits id
        4 at 75: Emits event
        1 at 123: Element a
        ",
    ),
    (
        "Defaults.vue",
        r#"<script setup lang="ts">
const { size, kind = 'a' } = withDefaults(defineProps<{ size?: number; kind?: string }>(), { size: 1 })
defineEmits<{ save: [id: number] }>()
</script>
<template><p v-if="size">{{ kind }}</p><a v-else>x</a></template>
"#,
        "
        4 at 0: Component, the whole file
        1 at 33: ScriptBinding size
        1 at 39: ScriptBinding kind
        3 at 67: Props defineProps<{ size?: number; kind?: string }>()
        3 at 81: Props size
        3 at 96: Props kind
        1 at 129: Emits defineEmits<{ save: [id: number] }>()
        4 at 143: Emits save
        ",
    ),
    (
        "Models.vue",
        r#"<script setup lang="ts">
const name = 'late'
const value = defineModel<string, 'trim'>()
const [open, marks] = defineModel('open', { type: Boolean })
const late = defineModel(name)
defineExpose()
</script>
<template><input v-model.trim="value"><i>{{ open }}{{ marks }}{{ late }}</i></template>
"#,
        "
        10 at 0: Component, the whole file
        1 at 31: ScriptBinding name
        1 at 51: ScriptBinding value
        10 at 59: Model defineModel<string, 'trim'>()
        1 at 96: ScriptBinding open
        1 at 102: ScriptBinding marks
        10 at 111: Model defineModel('open', { type: Boolean })
        1 at 156: ScriptBinding late
        13 at 163: Model defineModel(name)
        6 at 217: Element input
        ",
    ),
    (
        "Waits.vue",
        r#"<script setup lang="ts">
import { useAttrs, useTemplateRef } from 'vue'
defineOptions({ name: 'Waits', inheritAttrs: false })
const attrs = useAttrs()
const box = useTemplateRef('box')
const data = await Promise.resolve(1)
defineExpose({ data })
</script>
<template><p ref="box" v-bind="attrs">{{ data }}</p></template>
"#,
        "
        10 at 0: Component, the whole file
        1 at 132: ScriptBinding attrs
        1 at 157: TemplateRef box
        1 at 191: ScriptBinding data
        1 at 223: Exposed defineExpose({ data })
        1 at 267: Element p
        ",
    ),
    (
        "Options.vue",
        r#"<script lang="ts">
import { defineComponent } from 'vue'
export default defineComponent({ props: { size: Number }, emits: ['save'], data: () => ({ count: 1 }) })
</script>
<template><p @click="count++">{{ size }}</p></template>
"#,
        "
        10 at 57: Component export default defineComponent({ props: { size: Number }, emits: ['save'], data: () => ({ count: 1 }) })
        2 at 183: Element p
        1 at 193: EventHandler count++
        ",
    ),
    (
        "Object.vue",
        r#"<script>
export const shared = 1
export default { props: { size: Number } }
</script>
<template><p>{{ size }}</p></template>
"#,
        "
        9 at 33: Component export default { props: { size: Number } }
        ",
    ),
    (
        "Named.vue",
        r#"<script lang="ts">
const Named = { props: { size: Number } }
export { Named as default }
</script>
<template><p>{{ size }}</p></template>
"#,
        "
        10 at 70: Component Named
        ",
    ),
    (
        "Classed.vue",
        r#"<script lang="ts">
export default class Classed { size = 1 }
</script>
<template><p>{{ size }}</p></template>
"#,
        "
        10 at 19: Component export default class Classed { size = 1 }
        ",
    ),
    (
        "Passed.vue",
        r#"<script lang="ts">
export { default } from './Object.vue'
</script>
<template><p>x</p></template>
"#,
        "
        9 at 28: Component default
        ",
    ),
    (
        "Both.vue",
        r#"<script lang="ts">
export interface Row { id: number }
export default { inheritAttrs: true, props: { legacy: String } }
</script>
<script setup lang="ts">
defineProps<{ row: Row }>()
</script>
<template><p>{{ row.id }}</p></template>
"#,
        "
        6 at 0: Component, the whole file
        2 at 55: Component export default { inheritAttrs: true, props: { legacy: String } }
        3 at 155: Props defineProps<{ row: Row }>()
        3 at 169: Props row
        ",
    ),
    (
        "Bare.vue",
        "<template><p>x</p></template>
",
        "
        8 at 0: Component, the whole file
        ",
    ),
    (
        "Uses.vue",
        r#"<script setup lang="ts">
import { ref } from 'vue'
import Child from './Child.vue'
const rows = [{ id: 1 }]
const shown = ref(true)
const slot = 'late'
const items = ref([])
const child = ref()
const vFocus = { mounted(el: HTMLElement) { el.focus() } }
</script>
<template>
  <Child ref="child" v-model="shown" v-model:size.lazy="shown" :label="'a'" v-bind="{ id: 'b' }" @picked="(n) => n">
    <template #default="{ text }">{{ text }}</template>
    <template #[slot]="late">{{ late }}</template>
  </Child>
  <Child v-slot="alone">{{ alone }}</Child>
  <component :is="shown ? Child : 'p'" @click="shown = !shown" />
  <Missing :size="1" @done="shown = false" />
  <Transition name="a" @enter="(el) => el"><p v-if="shown">x</p></Transition>
  <ul><li v-for="(row, at) in rows" :key="row.id" ref="items" v-focus v-tip:top.now="row">{{ at }}</li></ul>
  <input v-model="slot" @input="(event) => event" @keyup.enter="shown = $event.repeat">
  <slot name="head" :rows /><slot :name="slot" v-bind="{ id: 1 }"><b>{{ shown }}</b></slot>
</template>
"#,
        "
        8 at 0: Component, the whole file
        1 at 58: ScriptBinding Child
        1 at 89: ScriptBinding rows
        1 at 114: ScriptBinding shown
        1 at 138: ScriptBinding slot
        1 at 158: TemplateRef items
        1 at 180: TemplateRef child
        3 at 277: ComponentUse Child
        1 at 463: ProvidedSlot slot
        1 at 512: ComponentUse Child
        2 at 571: ComponentUse shown ? Child : 'p'
        1 at 600: EventHandler shown = !shown
        3 at 622: ComponentUse Missing
        1 at 647: EventHandler shown = false
        2 at 668: ComponentUse Transition
        3 at 750: Element li
        1 at 773: TemplateExpression rows
        9 at 855: Element input
        1 at 916: EventHandler shown = $event.repeat
        ",
    ),
    (
        "Wraps.vue",
        r#"<script setup lang="ts">
import Child from './Child.vue'
defineProps<{ title: string }>()
defineEmits<{ save: [id: number] }>()
</script>
<template><Child :title /></template>
"#,
        "
        8 at 0: Component, the whole file
        5 at 57: Props defineProps<{ title: string }>()
        3 at 71: Props title
        2 at 90: Emits defineEmits<{ save: [id: number] }>()
        5 at 104: Emits save
        4 at 149: ComponentUse Child
        ",
    ),
    (
        "Panel.svelte",
        r#"<script module lang="ts">
export const shared = 1
</script>
<script lang="ts" generics="Item extends string">
  import Card from './Card.svelte'
  let { depth, pick, ...rest }: { depth: number; pick?: Item } = $props()
  let open = $state(false)
  export function focus() {}
</script>
{#snippet row(line: number, mark = $count)}{line}{mark}{/snippet}
{#snippet plain()}x{/snippet}
{#if depth}
  {@const twice = $count * 2}{@const once = depth}{twice}{once}
  <svelte:self depth={depth - 1} />
{/if}
<svelte:component this={Chosen} />
<Field label={(copied) => copied} data-id="1" {...rest} />
<Card bind:open onpicked={(n) => n}>{#snippet title(text = $count)}{text}{/snippet}</Card>
<p onclick={(event) => event} class:open style:color={depth}>{#snippet inner()}y{/snippet}{@render inner()}</p>
{#each rows as { id }, at (id)}{id}{at}{:else}none{/each}
{#await load}wait{:then value}{value}{:catch problem}{problem}{/await}
{#key depth}<svelte:element this={depth ? 'p' : 'a'} bind:clientWidth={width} />{/key}
"#,
        "
        3 at 0: Component, the whole file
        4 at 177: Props { depth: number; pick?: Item }
        1 at 403: TemplateExpression twice = $count * 2
        1 at 460: ComponentUse svelte:self
        1 at 500: ComponentUse svelte:component
        1 at 535: ComponentUse Field
        1 at 548: TemplateExpression (copied) => copied
        1 at 639: TemplateExpression title
        1 at 645: TemplateExpression text = $count
        2 at 862: TemplateExpression load
        ",
    ),
    (
        "Legacy.svelte",
        r#"<script>
  import { createEventDispatcher } from 'svelte'
  import Card from './Card.svelte'
  export let size = 1
  const dispatch = createEventDispatcher()
  $: double = size * 2
</script>
<svelte:window on:keydown={press} bind:innerWidth={width} />
<Card let:entry={shown} let:at on:close={() => dispatch('close', 1)} on:open>{shown}{at}</Card>
<input bind:value={size} bind:this={field} use:tip={double} transition:fade|local={{ duration: 1 }} on:input|once={(event) => event} class:big={size > 1} style:--gap="1px">
{#each rows as row (row.id)}<p animate:flip={{ delay: 1 }}>{row}</p>{/each}
<slot name="cell" item={size} />
"#,
        "
        1 at 0: Component, the whole file
        ",
    ),
    (
        "Root.vue",
        r#"<script lang="ts">
import Child from './Child.vue'
export default { components: { Child }, props: { size: Number } }
</script>
<template><Child :size /></template>
"#,
        "
        14 at 51: Component export default { components: { Child }, props: { size: Number } }
        4 at 138: ComponentUse Child
        ",
    ),
    (
        "Generic.vue",
        r#"<script setup lang="ts" generic="Item extends string">
import Child from './Child.vue'
const props = defineProps({ size: { type: Number, default: 1 } })
const shown = defineExpose({ size: 1 })
const data = await Promise.resolve(1)
</script>
<template><Child :size="data" /></template>
"#,
        "
        11 at 0: Component, the whole file
        6 at 33: GenericParameter Item extends string
        6 at 101: Props defineProps({ size: { type: Number, default: 1 } })
        1 at 115: Props size
        1 at 123: Props type
        1 at 137: Props default
        1 at 199: ScriptBinding data
        4 at 252: ComponentUse Child
        ",
    ),
    (
        "Nameless.vue",
        r#"<script lang="ts">
export default class { size = 1 }
</script>
<template><p>x</p></template>
"#,
        "
        10 at 19: Component export default class { size = 1 }
        ",
    ),
    (
        "Called.vue",
        r#"<script lang="ts">
export default function () {}
</script>
<template><p>x</p></template>
"#,
        "
        10 at 19: Component export default function () {}
        ",
    ),
    (
        "Script.vue",
        r#"<script setup>
import Child from './Child.vue'
const props = withDefaults(defineProps({ size: Number }), { size: 1 })
const slots = defineSlots()
const open = defineModel('open')
defineExpose({ open })
</script>
<template><Child v-model="open" @done="(n) => n"><template #head="{ text }">{{ text }}</template></Child></template>
"#,
        "
        9 at 0: Component, the whole file
        6 at 74: Props defineProps({ size: Number })
        1 at 88: Props size
        2 at 132: Slots defineSlots()
        1 at 152: ScriptBinding open
        16 at 159: Model defineModel('open')
        1 at 179: Exposed defineExpose({ open })
        5 at 223: ComponentUse Child
        ",
    ),
    (
        "Dynamic.vue",
        r#"<script setup lang="ts">
const steps = [{ component: 'p', props: { id: 'a' } }]
</script>
<template><component :is="step.component" v-for="step in steps" v-bind="step.props" /></template>
"#,
        "
        not complete
        8 at 0: Component, the whole file
        1 at 31: ScriptBinding steps
        1 at 147: TemplateExpression steps
        ",
    ),
    (
        "Chosen.vue",
        r#"<script setup lang="ts">
import Child from './Child.vue'
import Other from './Other.vue'
const size = 1
</script>
<template><component :is="size > 1 ? Child : Other" /></template>
"#,
        "
        not complete
        7 at 0: Component, the whole file
        1 at 32: ScriptBinding Child
        1 at 64: ScriptBinding Other
        1 at 95: ScriptBinding size
        1 at 140: ComponentUse size > 1 ? Child : Other
        ",
    ),
    (
        "Each.vue",
        r#"<script setup lang="ts">
const table = { a: 1 }
const keep = (el: unknown) => el
</script>
<template><p v-for="(value, key, at) in table" :ref="keep" :key="key">{{ value }}{{ at }}</p></template>
"#,
        "
        8 at 0: Component, the whole file
        1 at 31: ScriptBinding table
        1 at 54: ScriptBinding keep
        1 at 102: Element p
        1 at 131: TemplateExpression table
        ",
    ),
    (
        "Keyed.vue",
        r#"<script setup lang="ts">
const name = 'title'
</script>
<template><p :[name]="1">x</p></template>
"#,
        "
        not complete
        8 at 0: Component, the whole file
        1 at 31: ScriptBinding name
        1 at 67: Element p
        ",
    ),
    (
        "Heard.vue",
        r#"<script setup lang="ts">
const name = 'title'
</script>
<template><p @[name]="(event) => event">x</p></template>
"#,
        "
        not complete
        8 at 0: Component, the whole file
        1 at 31: ScriptBinding name
        1 at 67: Element p
        ",
    ),
    (
        "Builtins.vue",
        r#"<template>
  <KeepAlive><p>x</p></KeepAlive>
  <Teleport to="body"><p>x</p></Teleport>
  <Suspense><p>x</p><template #fallback>y</template></Suspense>
  <TransitionGroup tag="ul"><li key="a">x</li></TransitionGroup>
</template>
"#,
        "
        8 at 0: Component, the whole file
        2 at 14: ComponentUse KeepAlive
        2 at 48: ComponentUse Teleport
        2 at 90: ComponentUse Suspense
        2 at 154: ComponentUse TransitionGroup
        1 at 180: Element li
        ",
    ),
    (
        "Slotted.vue",
        r#"<script setup lang="ts">
import Child from './Child.vue'
</script>
<template><Child v-slot="{ text = 'a', ...others }">{{ text }}{{ others }}</Child></template>
"#,
        "
        15 at 0: Component, the whole file
        4 at 78: ComponentUse Child
        ",
    ),
    (
        "Short.svelte",
        r#"<script lang="ts">
  import Field from './Field.svelte'
  let value = $state('')
</script>
<input {value} />
<Field {value} />
{#await load then loaded}{loaded}{/await}
{#await load catch problem}{problem}{/await}
"#,
        "
        1 at 0: Component, the whole file
        1 at 99: TemplateExpression value
        1 at 117: TemplateExpression value
        2 at 135: TemplateExpression load
        2 at 177: TemplateExpression load
        ",
    ),
    (
        "Again.svelte",
        r#"<script>
  import Card from './Card.svelte'
  let { depth } = $props()
</script>
<svelte:self depth={1} />
<Card>{#snippet title()}x{/snippet}</Card>
"#,
        "
        5 at 0: Component, the whole file
        1 at 82: ComponentUse svelte:self
        1 at 123: TemplateExpression title
        ",
    ),
];

#[test]
fn every_place_that_writes_a_declaration_says_what_it_stands_for() {
    let made: Vec<_> = DECLARING
        .iter()
        .map(|(name, source, _)| {
            let made = virtual_document(&ComponentInput::new(&format!("/{name}"), source));
            made.expect("a component")
        })
        .collect();
    let documents: Vec<_> = made.iter().collect();
    let mut wrong = String::new();
    for ((document, names), (name, source, expected)) in
        made.iter().zip(declared(&documents)).zip(DECLARING)
    {
        let mut constructs: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for declared in names {
            let stands_for = match document.stands_for(declared) {
                Some(StandsFor::Helper) => continue,
                Some(StandsFor::Construct { range, .. }) => {
                    let start = range.start;
                    format!("{start}: {}", told(document, source, declared))
                }
                Some(other) => format!("{other:?}"),
                None => {
                    original(document.to_original(declared));
                    continue;
                }
            };
            let written = declared.slice(&document.text);
            constructs.entry(stands_for).or_default().push(written);
        }
        let mut lines: BTreeMap<String, Vec<&str>> = constructs
            .into_iter()
            .map(|(stands_for, written)| (format!("{} at {stands_for}", written.len()), written))
            .collect();
        if !document.complete {
            lines.insert("not complete".to_owned(), Vec::new());
        }
        let expected: BTreeSet<&str> = expected.trim().lines().map(str::trim).collect();
        for (line, written) in &lines {
            if !expected.contains(&**line) {
                wrong += &format!("{name} also has {line}, written as {written:?}\n");
            }
        }
        for line in expected {
            if !lines.contains_key(line) {
                wrong += &format!("{name} is without {line}\n");
            }
        }
    }
    assert!(wrong.is_empty(), "\n{wrong}");
}

/// How many declarations there are of each kind.
#[derive(Default)]
struct Census {
    kinds: BTreeMap<String, usize>,
    unknown: Vec<String>,
}

impl Census {
    /// Count what `declared` stands for in `source`.
    fn count(&mut self, document: &VirtualDocument, source: &str, declared: ByteRange) {
        let path = &document.path;
        let answer = match document.stands_for(declared) {
            None => {
                let written = document.to_original(declared);
                assert!(
                    matches!(written, Some(Location::Original(_))),
                    "{path}: {declared:?}"
                );
                "written".to_owned()
            }
            Some(StandsFor::Construct { kind, range, .. }) => {
                // The whole of an empty component is empty.
                let written = !range.slice(source).is_empty();
                assert!(written || source.is_empty(), "{path}: {kind:?} {range:?}");
                format!("{kind:?}")
            }
            Some(StandsFor::Unknown) => {
                let name = declared.slice(&document.text);
                self.unknown.push(format!("{path}: {name}"));
                return;
            }
            Some(other) => format!("{other:?}"),
        };
        *self.kinds.entry(answer).or_default() += 1;
    }

    fn add(&mut self, other: Self) {
        for (kind, count) in other.kinds {
            *self.kinds.entry(kind).or_default() += count;
        }
        self.unknown.extend(other.unknown);
    }

    /// The counts, when something is known of every declaration.
    fn known(self) -> BTreeMap<String, usize> {
        let unknown = self.unknown;
        assert!(unknown.is_empty(), "nothing is known of {unknown:#?}");
        self.kinds
    }
}

/// The examples, as if they were in a project that has Vue installed.
#[derive(Clone)]
struct Examples {
    on_disk: PathBuf,
    /// The directory of the project, and that of the examples in it.
    root: String,
    shown: String,
    /// The Vue ones, by their paths below `src`.
    texts: BTreeMap<String, String>,
}

impl Examples {
    fn new() -> Self {
        let root = spelled(&installed());
        let on_disk = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        Self {
            shown: format!("{root}/virtual-examples"),
            texts: examples_below(&on_disk.join("src")),
            on_disk,
            root,
        }
    }

    /// Where one of the examples is on disk.
    fn on_disk(&self, path: &str) -> Option<PathBuf> {
        let rest = path.strip_prefix(&self.shown)?.strip_prefix('/')?;
        Some(self.on_disk.join(rest))
    }

    /// Follows every name in the examples `chosen` to its declarations, in one
    /// program over them, and counts each declaration once.
    ///
    /// A number changes with the examples, and with which declarations a name
    /// in them leads to.
    fn lead_to(&self, chosen: &[&str], expected: &str) {
        let below = format!("{}/src/", self.shown);
        let shown: Vec<_> = chosen
            .iter()
            .map(|path| (format!("{below}{path}"), self.texts.get(*path).expect(path)))
            .collect();
        let inputs: Vec<_> = shown
            .iter()
            .map(|(path, text)| ComponentInput::new(path, text).with_root(&self.root))
            .collect();
        let project = virtual_project(&inputs, self.clone()).expect("the project");
        let documents: Vec<(&VirtualDocument, &str)> = project
            .documents
            .iter()
            .filter_map(|document| {
                let path = document.path.strip_prefix(&below)?;
                let given = chosen.contains(&path);
                given.then(|| (document, &*self.texts[path]))
            })
            .collect();
        assert_eq!(documents.len(), chosen.len(), "one for each example");

        let mut census = Census::default();
        let mut declarations: BTreeMap<&str, Vec<ByteRange>> = BTreeMap::new();
        let follow: Vec<&str> = documents.iter().map(|(made, _)| &*made.file_name).collect();
        for led in led(&installed(), &project, &follow) {
            let path = led.to.path.strip_prefix(&below).expect("an example");
            let source = self.texts.get(path).expect("an example");
            census.count(led.to, source, led.declared);
            let here = declarations.entry(&led.to.path).or_default();
            here.push(led.declared);
        }

        // The census notices what nothing is known of. Each document has such a
        // place: two declarations next to each other, taken as one.
        for (document, source) in &documents {
            let mut here = declarations.remove(&*document.path).unwrap_or_default();
            here.sort_by_key(|declared| declared.start);
            let noticed = here.windows(2).any(|pair| {
                let mut both = Census::default();
                let range = ByteRange::new(pair[0].start, pair[1].end);
                both.count(document, source, range);
                !both.unknown.is_empty()
            });
            assert!(noticed, "{}", document.path);
        }

        let counts = census.known();
        let line = |(kind, count): (&String, &usize)| format!("{kind} {count}");
        assert_lines(&counts.iter().map(line).collect::<Vec<_>>(), expected);
    }
}

impl FileAccess for Examples {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        match self.on_disk(path) {
            Some(path) => std::fs::read(path).ok(),
            None => Disk.read_file(path),
        }
    }

    fn real_path(&self, path: &str) -> Option<String> {
        match self.on_disk(path) {
            Some(on_disk) => on_disk.exists().then(|| path.to_owned()),
            None => Disk.real_path(path),
        }
    }
}

/// One example of each feature that has any, and where one does not hold what
/// only this feature does, a second.
const OF_EACH_FEATURE: &[&str] = &[
    "async/Async.setup.ts.vue",
    "attrs/Attrs.setup.ts.vue",
    "bindings/Bindings.setup.ts.vue",
    "blocks/MultipleBlocks.vue",
    "builtins/BuiltinComponents.vue",
    "composables/App.vue",
    "computed/Computed.vue",
    "conditionals/Conditionals.vue",
    "css/CssModules.vue",
    "define-options/Full.vue",
    "directives/CustomDirectives.vue",
    "dynamic/Dynamic.setup.ts.vue",
    "edge-cases/EdgeCases.vue",
    "emits/EmitsPatterns.vue",
    "events/Events.setup.ts.vue",
    "expose/GenericExpose.vue",
    "functional/Functional.setup.ts.vue",
    "generic/App.vue",
    "generics/Generics.setup.ts.vue",
    "import/App.vue",
    "imports/ImportPatterns.vue",
    "infer/Function.setup.ts.vue",
    "jsx/UseJsx.vue",
    "lifecycle/LifecycleHooks.vue",
    "model/Comp.vue",
    "options/Comp.setup.vue",
    "options/OptionsComplete.parser.vue",
    "props-emits/PropsEmits.setup.ts.vue",
    "props/PropsPatterns.vue",
    "provide-inject/Provider.vue",
    "reactivity/Reactivity.vue",
    "refs/TemplateRefs.vue",
    "simple/App.setup.vue",
    "slot/Comp.vue",
    "slots/GenericSlots.vue",
    "slots/UseSlots.vue",
    "template-refs/TemplateRefs.setup.ts.vue",
    "templates/TemplateExpressions.vue",
    "typescript/TypeScriptPatterns.vue",
    "v-for/VForPatterns.vue",
    "v-if/compound.vue",
    "v-model/VModelModifiers.vue",
    "watch/Watch.vue",
];

/// The smaller versions of [`nightly_scale`]'s, which keep its guarantees: they
/// follow every name of an example of each feature, and the numbers hold every
/// kind of declaration that all the examples have. Two programs, so that
/// neither takes long.
fn features_lead_to(half: fn(&[&'static str]) -> Vec<&'static str>, expected: &str) {
    let examples = Examples::new();
    let feature = |path: &str| path.split('/').next().map(str::to_owned);
    let features: BTreeSet<_> = examples.texts.keys().map(|path| feature(path)).collect();
    let chosen: BTreeSet<_> = OF_EACH_FEATURE.iter().map(|path| feature(path)).collect();
    assert_eq!(chosen, features, "the features with an example here");
    examples.lead_to(&half(OF_EACH_FEATURE), expected);
}

#[test]
fn what_examples_of_the_first_features_lead_to_is_accounted_for() {
    features_lead_to(
        |all| all[..all.len() / 2].to_vec(),
        r"
        Component 69
        ComponentUse 59
        Element 191
        Emits 3
        EventHandler 34
        Exposed 1
        GenericParameter 11
        Helper 2754
        Props 13
        ScriptBinding 147
        TemplateExpression 9
        written 268
        ",
    );
}

#[test]
fn what_examples_of_the_other_features_lead_to_is_accounted_for() {
    features_lead_to(
        |all| all[all.len() / 2..].to_vec(),
        r"
        Component 65
        ComponentUse 15
        Element 85
        Emits 2
        EventHandler 3
        Exposed 1
        GenericParameter 5
        Helper 2331
        Model 4
        Props 18
        ProvidedSlot 1
        ScriptBinding 67
        Slots 2
        TemplateExpression 24
        TemplateRef 15
        written 216
        ",
    );
}

/// The largest program of the suite, which takes too long beside other tests.
mod nightly_scale {
    use super::Examples;

    #[test]
    fn what_all_the_examples_lead_to_is_accounted_for() {
        let examples = Examples::new();
        let all: Vec<&str> = examples.texts.keys().map(|path| &**path).collect();
        assert!(all.len() > 100, "the examples were found");
        examples.lead_to(
            &all,
            r"
        Component 740
        ComponentUse 262
        Element 1561
        Emits 5
        EventHandler 207
        Exposed 8
        GenericParameter 24
        Helper 22204
        Model 4
        Props 78
        ProvidedSlot 1
        ScriptBinding 734
        Slots 2
        TemplateExpression 135
        TemplateRef 31
        written 2435
            ",
        );
    }
}

/// The Vue examples below `root`: the path of each from there, and its text.
fn examples_below(root: &Path) -> BTreeMap<String, String> {
    let mut paths = Vec::new();
    sources(root, &mut paths);
    paths.retain(|path| path.extension().is_some_and(|extension| extension == "vue"));
    let below = |path: PathBuf| {
        let shown = spelled(path.strip_prefix(root).expect("below it"));
        let text = std::fs::read_to_string(path).expect("a UTF-8 example");
        (shown, text)
    };
    paths.into_iter().map(below).collect()
}

/// What `work` answers for each of `items`, in their order. A few threads
/// share the items, which are independent of each other.
fn side_by_side<T: Sync, A: Send>(items: &[T], work: impl Fn(&T) -> A + Sync) -> Vec<A> {
    let work = &work;
    std::thread::scope(|scope| {
        let parts: Vec<_> = items
            .chunks(items.len().div_ceil(4).max(1))
            .map(|part| scope.spawn(move || part.iter().map(work).collect::<Vec<_>>()))
            .collect();
        let answers = parts.into_iter().map(|part| part.join().expect("answers"));
        answers.flatten().collect()
    })
}

/// Asks what each declaration stands for in the documents of all the examples.
///
/// This also holds those no name leads to. TypeScript finds them when it binds
/// the documents, so the types of Vue and of the browser are not needed.
#[test]
fn every_declaration_of_the_examples_is_accounted_for() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/src");
    let examples = examples_below(&root);
    assert!(examples.len() > 100, "the examples were found");
    let documents = side_by_side(&examples.iter().collect::<Vec<_>>(), |(path, source)| {
        let document = virtual_document(&ComponentInput::new(&format!("/{path}"), source));
        document.expect("a component")
    });

    let documents: Vec<_> = documents.iter().collect();
    let declared: Vec<_> = documents.iter().zip(declared(&documents)).collect();
    let counts = side_by_side(&declared, |(document, names)| {
        assert!(!names.is_empty(), "{} declares nothing", document.path);
        let path = document.path.trim_start_matches('/');
        let mut census = Census::default();
        for name in names {
            census.count(document, &examples[path], *name);
        }
        (path, census)
    });
    let mut census = Census::default();
    let mut counted = Vec::new();
    for (path, of_one) in counts {
        counted.push(path);
        census.add(of_one);
    }
    assert!(counted.iter().eq(examples.keys()), "{counted:#?}");

    let counts = census.known();
    for kind in [
        "Component",
        "ComponentUse",
        "Element",
        "Emits",
        "EventHandler",
        "Exposed",
        "GenericParameter",
        "Helper",
        "Model",
        "Props",
        "ScriptBinding",
        "Slots",
        "TemplateExpression",
        "TemplateRef",
        "written",
    ] {
        assert!(counts.contains_key(kind), "no {kind} in {counts:#?}");
    }
}
