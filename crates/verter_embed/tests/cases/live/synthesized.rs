//! What the synthesized declarations of a virtual document stand for, asked of
//! those a plain TypeScript program finds behind the names in it.
//!
//! The workspace's installed TypeScript and Vue are used.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::json;
use verter_embed::{
    virtual_document, virtual_project, ByteRange, ComponentInput, FileAccess, StandsFor,
    VirtualDocument, VirtualProject,
};

use super::super::companion::sources;
use super::super::support::{assert_lines, spelled, Disk};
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
        let written = document.to_original(declared).expect("no answer at all");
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
    let inside: BTreeSet<String> = inside.iter().map(line).collect();
    for expected in [
        "Item: GenericParameter Item extends string",
        "__VerterExposedValue: Exposed defineExpose({ focus })",
        "__VerterExposed: Helper",
        "__VerterRef_0: TemplateRef field",
        "emit: ScriptBinding emit",
    ] {
        assert!(
            inside.contains(expected),
            "{expected} is not in {inside:#?}"
        );
    }
}

/// Every name each of `documents` declares, as TypeScript binds it.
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
    let declared = answer["declared"].as_array().expect("a list");
    assert_eq!(
        declared.len(),
        documents.len(),
        "an answer for each document"
    );
    let ranges = documents.iter().zip(declared).map(|(document, names)| {
        let offsets = document.offsets();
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
/// writes a declaration. After each: what it declares beside the author's own
/// text and the helpers that are the same in every document, and what every
/// copy of that is told to stand for.
///
/// A document that leaves a part of the template out is `not complete`.
///
/// A place that says nothing answers `Unknown`, and one that says something
/// else than its neighbour adds a line.
const DECLARING: &[(&str, &str, &str)] = &[
    (
        "Form.vue",
        FORM,
        r#"
        "onInput": Element input
        "onUpdate:open": Model defineModel<boolean>('open')
        "open": Model defineModel<boolean>('open')
        $attrs: Component, the whole file
        $emit: Emits defineEmits<{ save: [id: number] }>()
        $event: EventHandler emit('save', 1)
        $props: Props defineProps<{ title: string; pick?: Item }>()
        $slots: Slots defineSlots<{ footer(props: { total: number }): unknown }>()
        Item: GenericParameter Item extends string
        __VerterElement_3b540eea7370280d3ed15de7ff0bf98d512bf005080c5b8e0989ce47b4c0ae17: Element input
        __VerterExposedValue: Exposed defineExpose({ focus })
        __VerterPublicComponent: Component, the whole file
        __VerterPublicInstance: Component, the whole file
        __VerterPublicProps: Props defineProps<{ title: string; pick?: Item }>()
        __VerterRef_0: TemplateRef field
        emit: ScriptBinding emit
        event: Model defineModel<boolean>('open')
        footer: Slots footer
        openModifiers: Model defineModel<boolean>('open')
        pick: Props pick
        props: Props defineProps<{ title: string; pick?: Item }>()
        props: Slots props
        save: Emits save
        title: Props title
        total: Slots total
        value: Model defineModel<boolean>('open')
        "#,
    ),
    (
        "Runtime.vue",
        r#"<script setup lang="ts">
defineProps({ size: Number, 'data-mark': String })
const emit = defineEmits({ save: (id: number) => id > 0 })
</script>
<template><p :id="String(size)" @click="emit('save', 1)">{{ dataMark }}</p></template>
"#,
        r#"
        "onClick": Element p
        $attrs: Component, the whole file
        $emit: Emits defineEmits({ save: (id: number) => id > 0 })
        $event: EventHandler emit('save', 1)
        $props: Props defineProps({ size: Number, 'data-mark': String })
        $slots: Component, the whole file
        'data-mark': Props 'data-mark'
        __VerterElement_5939e7feaf3092475f895d7f60cfc33265bc9481ab412ada2b97e249013f09dc: Element p
        __VerterPublicComponent: Component, the whole file
        __VerterPublicInstance: Component, the whole file
        __VerterPublicProps: Props defineProps({ size: Number, 'data-mark': String })
        __VerterRuntimeEmits: Emits defineEmits({ save: (id: number) => id > 0 })
        __VerterRuntimeProps: Props defineProps({ size: Number, 'data-mark': String })
        args: Props defineProps({ size: Number, 'data-mark': String })
        emit: ScriptBinding emit
        id: Emits id
        save: Emits save
        size: Props size
        "#,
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
        r#"
        "onClick": Element p
        "size": Props 'size'
        $attrs: Component, the whole file
        $emit: Emits defineEmits(['save'])
        $event: EventHandler emit('save')
        $props: Props defineProps(['size'])
        $slots: Component, the whole file
        __VerterElement_594aa23db58c599439b223feda1e609cd8fcca1491772873cc2105e7ab88b072: Element p
        __VerterPublicComponent: Component, the whole file
        __VerterPublicInstance: Component, the whole file
        __VerterPublicProps: Props defineProps(['size'])
        emit: ScriptBinding emit
        local: ScriptBinding local
        props: Props defineProps(['size'])
        "#,
    ),
    (
        "Events.vue",
        r#"<script setup lang="ts">
defineEmits<{ (event: 'save', id: number): void; (event: 'close'): void }>()
</script>
<template><a href="/">x</a></template>
"#,
        r"
        $attrs: Component, the whole file
        $emit: Emits defineEmits<{ (event: 'save', id: number): void; (event: 'close'): void }>()
        $props: Component, the whole file
        $slots: Component, the whole file
        __VerterElement_2f9a5f21bba158d673f85be7dd0ee8678ebf6d1cbc2ceb0dd1a33a0dd2fe4c03: Element a
        __VerterPublicComponent: Component, the whole file
        __VerterPublicInstance: Component, the whole file
        __VerterPublicProps: Component, the whole file
        event: Emits event
        id: Emits id
        props: Component, the whole file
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
        r"
        $attrs: Component, the whole file
        $emit: Emits defineEmits<{ save: [id: number] }>()
        $props: Props defineProps<{ size?: number; kind?: string }>()
        $slots: Component, the whole file
        __VerterPublicComponent: Component, the whole file
        __VerterPublicInstance: Component, the whole file
        __VerterPublicProps: Props defineProps<{ size?: number; kind?: string }>()
        kind: Props kind
        kind: ScriptBinding kind
        props: Props defineProps<{ size?: number; kind?: string }>()
        save: Emits save
        size: Props size
        size: ScriptBinding size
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
        r#"
        "modelValue": Model defineModel(name)
        "modelValue": Model defineModel<string, 'trim'>()
        "onUpdate:modelValue": Model defineModel(name)
        "onUpdate:modelValue": Model defineModel<string, 'trim'>()
        "onUpdate:open": Model defineModel('open', { type: Boolean })
        "open": Model defineModel('open', { type: Boolean })
        $attrs: Component, the whole file
        $emit: Component, the whole file
        $props: Component, the whole file
        $slots: Component, the whole file
        __VerterElement_b1f86f574f5002dfe6b0b24894062e64d6fbc14b1e53e68477f33ce8d35714af: Element input
        __VerterModelOptions2: Model defineModel(name)
        __VerterNativeModel_b1f86f574f5002dfe6b0b24894062e64d6fbc14b1e53e68477f33ce8d35714af_0: Element input
        __VerterPublicComponent: Component, the whole file
        __VerterPublicInstance: Component, the whole file
        __VerterPublicProps: Component, the whole file
        args: Component, the whole file
        event: Model defineModel('open', { type: Boolean })
        event: Model defineModel(name)
        event: Model defineModel<string, 'trim'>()
        late: ScriptBinding late
        lazy: Element input
        marks: ScriptBinding marks
        modelModifiers: Model defineModel(name)
        modelModifiers: Model defineModel<string, 'trim'>()
        multiple: Element input
        name: ScriptBinding name
        number: Element input
        open: ScriptBinding open
        openModifiers: Model defineModel('open', { type: Boolean })
        required: Component, the whole file
        trim: Element input
        value: Model defineModel('open', { type: Boolean })
        value: Model defineModel(name)
        value: Model defineModel<string, 'trim'>()
        value: ScriptBinding value
        "#,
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
        r"
        $attrs: Component, the whole file
        $emit: Component, the whole file
        $props: Component, the whole file
        $slots: Component, the whole file
        __VerterElement_7ae3f377a257c16a38637ccd2f49d7e8891378fdb51389577820ae388b79d3e5: Element p
        __VerterExposedValue: Exposed defineExpose({ data })
        __VerterPublicComponent: Component, the whole file
        __VerterPublicInstance: Component, the whole file
        __VerterPublicProps: Component, the whole file
        __VerterRef_0: TemplateRef box
        attrs: ScriptBinding attrs
        data: ScriptBinding data
        inheritAttrs: Component, the whole file
        name: Component, the whole file
        props: Component, the whole file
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
        r#"
        "onClick": Element p
        $attrs: Component export default defineComponent({ props: { size: Number }, emits: ['save'], data: () => ({ count: 1 }) })
        $event: EventHandler count++
        $props: Component export default defineComponent({ props: { size: Number }, emits: ['save'], data: () => ({ count: 1 }) })
        __VerterAuthoredDefault: Component export default defineComponent({ props: { size: Number }, emits: ['save'], data: () => ({ count: 1 }) })
        __VerterElement_745eec00d32aaf2a941e512513cfb2aecd09a874d90966544ea5d1c212eff3e7: Element p
        __VerterOptionsComponent: Component export default defineComponent({ props: { size: Number }, emits: ['save'], data: () => ({ count: 1 }) })
        __VerterOptionsConstructor: Component export default defineComponent({ props: { size: Number }, emits: ['save'], data: () => ({ count: 1 }) })
        __VerterPublicComponent: Component export default defineComponent({ props: { size: Number }, emits: ['save'], data: () => ({ count: 1 }) })
        __VerterPublicInstance: Component export default defineComponent({ props: { size: Number }, emits: ['save'], data: () => ({ count: 1 }) })
        __VerterPublicProps: Component export default defineComponent({ props: { size: Number }, emits: ['save'], data: () => ({ count: 1 }) })
        args: Component export default defineComponent({ props: { size: Number }, emits: ['save'], data: () => ({ count: 1 }) })
        "#,
    ),
    (
        "Object.vue",
        r#"<script>
export const shared = 1
export default { props: { size: Number } }
</script>
<template><p>{{ size }}</p></template>
"#,
        r"
        $attrs: Component export default { props: { size: Number } }
        $props: Component export default { props: { size: Number } }
        __VerterOptionsComponent: Component export default { props: { size: Number } }
        __VerterOptionsConstructor: Component export default { props: { size: Number } }
        __VerterPublicComponent: Component export default { props: { size: Number } }
        __VerterPublicInstance: Component export default { props: { size: Number } }
        __VerterPublicProps: Component export default { props: { size: Number } }
        args: Component export default { props: { size: Number } }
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
        r"
        $attrs: Component Named
        $props: Component Named
        __VerterAuthoredDefault: Component Named
        __VerterOptionsComponent: Component Named
        __VerterOptionsConstructor: Component Named
        __VerterPublicComponent: Component Named
        __VerterPublicInstance: Component Named
        __VerterPublicProps: Component Named
        args: Component Named
        ",
    ),
    (
        "Classed.vue",
        r#"<script lang="ts">
export default class Classed { size = 1 }
</script>
<template><p>{{ size }}</p></template>
"#,
        r"
        $attrs: Component export default class Classed { size = 1 }
        $props: Component export default class Classed { size = 1 }
        __VerterAuthoredDefault: Component export default class Classed { size = 1 }
        __VerterOptionsComponent: Component export default class Classed { size = 1 }
        __VerterOptionsConstructor: Component export default class Classed { size = 1 }
        __VerterPublicComponent: Component export default class Classed { size = 1 }
        __VerterPublicInstance: Component export default class Classed { size = 1 }
        __VerterPublicProps: Component export default class Classed { size = 1 }
        args: Component export default class Classed { size = 1 }
        ",
    ),
    (
        "Passed.vue",
        r#"<script lang="ts">
export { default } from './Object.vue'
</script>
<template><p>x</p></template>
"#,
        r"
        $attrs: Component default
        $props: Component default
        __VerterOptionsComponent: Component default
        __VerterOptionsConstructor: Component default
        __VerterPublicComponent: Component default
        __VerterPublicInstance: Component default
        __VerterPublicProps: Component default
        args: Component default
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
        r"
        $attrs: Component, the whole file
        $emit: Component, the whole file
        $props: Props defineProps<{ row: Row }>()
        $slots: Component, the whole file
        __VerterOptionsComponent: Component export default { inheritAttrs: true, props: { legacy: String } }
        __VerterOptionsConstructor: Component export default { inheritAttrs: true, props: { legacy: String } }
        __VerterPublicComponent: Component, the whole file
        __VerterPublicInstance: Component, the whole file
        __VerterPublicProps: Props defineProps<{ row: Row }>()
        inheritAttrs: Component, the whole file
        props: Props defineProps<{ row: Row }>()
        row: Props row
        ",
    ),
    (
        "Bare.vue",
        "<template><p>x</p></template>
",
        r"
        $attrs: Component, the whole file
        $emit: Component, the whole file
        $props: Component, the whole file
        $slots: Component, the whole file
        __VerterPublicComponent: Component, the whole file
        __VerterPublicInstance: Component, the whole file
        __VerterPublicProps: Component, the whole file
        props: Component, the whole file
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
        r#"
        "lazy": ComponentUse Child
        "modelValue": ComponentUse Child
        "onInput": Element input
        "onKeyup": Element input
        $attrs: Component, the whole file
        $emit: Component, the whole file
        $event: EventHandler shown = !shown
        $event: EventHandler shown = $event.repeat
        $event: EventHandler shown = false
        $props: Component, the whole file
        $slots: Component, the whole file
        Child: ScriptBinding Child
        Missing: ComponentUse Missing
        __VerterBuiltin_9695dda43c5192aa: ComponentUse Transition
        __VerterCtx: Element input
        __VerterDirectiveCheck0: Element li
        __VerterDirectiveCheck1: Element li
        __VerterEach6: TemplateExpression rows
        __VerterElement_7730c8ede1e7cea6aecf645c1109fb0796251fa844a076b7a21ea781b9456d5a: Element li
        __VerterElement_8a336e1cb31feb7512fd50a719b0d2ec0bf2775c6ff71c1602bb2054136b393a: Element input
        __VerterNativeModel_8a336e1cb31feb7512fd50a719b0d2ec0bf2775c6ff71c1602bb2054136b393a_0: Element input
        __VerterPublicComponent: Component, the whole file
        __VerterPublicInstance: Component, the whole file
        __VerterPublicProps: Component, the whole file
        __VerterRef_0: TemplateRef child
        __VerterRef_1: TemplateRef items
        __VerterSlotKey_2: ProvidedSlot slot
        __VerterUse_50de62670406da86: ComponentUse Child
        __VerterUse_7c880b737d861302: ComponentUse Child
        __VerterUse_9695dda43c5192aa: ComponentUse Transition
        __VerterUse_a158e61ef0e37c81: ComponentUse Missing
        __VerterUse_a158e61ef0e37c81_check0: ComponentUse Missing
        __VerterUse_d90c7563b6062c6b: ComponentUse shown ? Child : 'p'
        __VerterUse_d90c7563b6062c6b_check0: ComponentUse shown ? Child : 'p'
        lazy: Element input
        multiple: Element input
        number: Element input
        props: Component, the whole file
        rows: ScriptBinding rows
        shown: ScriptBinding shown
        slot: ScriptBinding slot
        trim: Element input
        "#,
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
        r"
        $attrs: Component, the whole file
        $emit: Emits defineEmits<{ save: [id: number] }>()
        $props: ComponentUse Child
        $props: Props defineProps<{ title: string }>()
        $slots: Component, the whole file
        P: ComponentUse Child
        __VerterPublicComponent: Component, the whole file
        __VerterPublicInstance: Component, the whole file
        __VerterPublicProps: Props defineProps<{ title: string }>()
        __VerterTemplateInstance: Component, the whole file
        __VerterTemplateProps: Props defineProps<{ title: string }>()
        __VerterUse_4471ac3252e8db7a: ComponentUse Child
        __verterRootArm: Component, the whole file
        props: Props defineProps<{ title: string }>()
        save: Emits save
        title: Props title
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
        r#"
        "data-id": ComponentUse Field
        $props: Props { depth: number; pick?: Item }
        __VerterPublicComponent: Component, the whole file
        __VerterSelfProps: Props { depth: number; pick?: Item }
        __verter_self: Component, the whole file
        args: Component, the whole file
        copied: TemplateExpression (copied) => copied
        depth: Props { depth: number; pick?: Item }
        pick: Props { depth: number; pick?: Item }
        text: TemplateExpression text = $count
        title: TemplateExpression title
        twice: TemplateExpression twice = $count * 2
        "#,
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
        r"
        __VerterPublicComponent: Component, the whole file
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
        $attrs: Component export default { components: { Child }, props: { size: Number } }
        $props: Component export default { components: { Child }, props: { size: Number } }
        $props: ComponentUse Child
        P: ComponentUse Child
        __VerterOptionsComponent: Component export default { components: { Child }, props: { size: Number } }
        __VerterOptionsConstructor: Component export default { components: { Child }, props: { size: Number } }
        __VerterPublicComponent: Component export default { components: { Child }, props: { size: Number } }
        __VerterPublicInstance: Component export default { components: { Child }, props: { size: Number } }
        __VerterPublicProps: Component export default { components: { Child }, props: { size: Number } }
        __VerterTemplateInstance: Component export default { components: { Child }, props: { size: Number } }
        __VerterTemplateProps: Component export default { components: { Child }, props: { size: Number } }
        __VerterUse_f7ac3e455e6ce3ac: ComponentUse Child
        __verterRootArm: Component export default { components: { Child }, props: { size: Number } }
        args: Component export default { components: { Child }, props: { size: Number } }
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
        $attrs: Component, the whole file
        $emit: Component, the whole file
        $props: ComponentUse Child
        $props: Props defineProps({ size: { type: Number, default: 1 } })
        $slots: Component, the whole file
        Item: GenericParameter Item extends string
        P: ComponentUse Child
        __VerterPublicComponent: Component, the whole file
        __VerterPublicInstance: Component, the whole file
        __VerterPublicProps: Props defineProps({ size: { type: Number, default: 1 } })
        __VerterRuntimeProps: Props defineProps({ size: { type: Number, default: 1 } })
        __VerterTemplateInstance: Component, the whole file
        __VerterTemplateProps: Props defineProps({ size: { type: Number, default: 1 } })
        __VerterUse_a2a391bba4a299d5: ComponentUse Child
        __verterRootArm: Component, the whole file
        data: ScriptBinding data
        default: Props default
        props: Props defineProps({ size: { type: Number, default: 1 } })
        size: Props size
        type: Props type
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
        $attrs: Component export default class { size = 1 }
        $props: Component export default class { size = 1 }
        __VerterAuthoredDefault: Component export default class { size = 1 }
        __VerterOptionsComponent: Component export default class { size = 1 }
        __VerterOptionsConstructor: Component export default class { size = 1 }
        __VerterPublicComponent: Component export default class { size = 1 }
        __VerterPublicInstance: Component export default class { size = 1 }
        __VerterPublicProps: Component export default class { size = 1 }
        args: Component export default class { size = 1 }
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
        $attrs: Component export default function () {}
        $props: Component export default function () {}
        __VerterAuthoredDefault: Component export default function () {}
        __VerterOptionsComponent: Component export default function () {}
        __VerterOptionsConstructor: Component export default function () {}
        __VerterPublicComponent: Component export default function () {}
        __VerterPublicInstance: Component export default function () {}
        __VerterPublicProps: Component export default function () {}
        args: Component export default function () {}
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
        r#"
        "modelValue": ComponentUse Child
        "onUpdate:open": Model defineModel('open')
        "open": Model defineModel('open')
        $attrs: Component, the whole file
        $emit: Component, the whole file
        $props: ComponentUse Child
        $props: Props defineProps({ size: Number })
        $slots: Slots defineSlots()
        P: ComponentUse Child
        __VerterExposedValue: Exposed defineExpose({ open })
        __VerterPublicComponent: Component, the whole file
        __VerterPublicInstance: Component, the whole file
        __VerterPublicProps: Props defineProps({ size: Number })
        __VerterRuntimeProps: Props defineProps({ size: Number })
        __VerterTemplateInstance: Component, the whole file
        __VerterTemplateProps: Props defineProps({ size: Number })
        __VerterUse_991cd2a6b94efed9: ComponentUse Child
        __verterRootArm: Component, the whole file
        args: Props defineProps({ size: Number })
        event: Model defineModel('open')
        open: ScriptBinding open
        openModifiers: Model defineModel('open')
        size: Props size
        value: Model defineModel('open')
        "#,
    ),
    (
        "Dynamic.vue",
        r#"<script setup lang="ts">
const steps = [{ component: 'p', props: { id: 'a' } }]
</script>
<template><component :is="step.component" v-for="step in steps" v-bind="step.props" /></template>
"#,
        "
        $attrs: Component, the whole file
        $emit: Component, the whole file
        $props: Component, the whole file
        $slots: Component, the whole file
        __VerterEach1: TemplateExpression steps
        __VerterPublicComponent: Component, the whole file
        __VerterPublicInstance: Component, the whole file
        __VerterPublicProps: Component, the whole file
        not complete
        props: Component, the whole file
        steps: ScriptBinding steps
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
        $emit: Component, the whole file
        $props: Component, the whole file
        $slots: Component, the whole file
        Child: ScriptBinding Child
        Other: ScriptBinding Other
        __VerterPublicComponent: Component, the whole file
        __VerterPublicInstance: Component, the whole file
        __VerterPublicProps: Component, the whole file
        __VerterUse_3753d064df0e3056: ComponentUse size > 1 ? Child : Other
        not complete
        props: Component, the whole file
        size: ScriptBinding size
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
        $attrs: Component, the whole file
        $emit: Component, the whole file
        $props: Component, the whole file
        $slots: Component, the whole file
        __VerterEach1: TemplateExpression table
        __VerterElement_4d1a150f60dcd7d6070f6895e1ddd75360f9ef9fe52be92fd3739f4c42fabf6e: Element p
        __VerterPublicComponent: Component, the whole file
        __VerterPublicInstance: Component, the whole file
        __VerterPublicProps: Component, the whole file
        keep: ScriptBinding keep
        props: Component, the whole file
        table: ScriptBinding table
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
        $attrs: Component, the whole file
        $emit: Component, the whole file
        $props: Component, the whole file
        $slots: Component, the whole file
        __VerterElement_e107ce40b196a3e253f098e726dc1dafe44c80064af43c72e1e9b9ee8a3bb20e: Element p
        __VerterPublicComponent: Component, the whole file
        __VerterPublicInstance: Component, the whole file
        __VerterPublicProps: Component, the whole file
        name: ScriptBinding name
        not complete
        props: Component, the whole file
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
        $attrs: Component, the whole file
        $emit: Component, the whole file
        $props: Component, the whole file
        $slots: Component, the whole file
        __VerterElement_e0298627fd0bfd4160d35696ac6c4181aeab0f10a6d4842f584287b040f4d4a8: Element p
        __VerterPublicComponent: Component, the whole file
        __VerterPublicInstance: Component, the whole file
        __VerterPublicProps: Component, the whole file
        name: ScriptBinding name
        not complete
        props: Component, the whole file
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
        $attrs: Component, the whole file
        $emit: Component, the whole file
        $props: Component, the whole file
        $slots: Component, the whole file
        __VerterBuiltin_35a2c6a4d2bc2cc7: ComponentUse Suspense
        __VerterBuiltin_85649efec21f6112: ComponentUse TransitionGroup
        __VerterBuiltin_967875f9ba8f8f80: ComponentUse Teleport
        __VerterBuiltin_a721cf11480310fd: ComponentUse KeepAlive
        __VerterElement_467809da42023044d11e7f110e7f3a5c875ca14ee59b7d76c6edceefd8498632: Element li
        __VerterPublicComponent: Component, the whole file
        __VerterPublicInstance: Component, the whole file
        __VerterPublicProps: Component, the whole file
        __VerterUse_35a2c6a4d2bc2cc7: ComponentUse Suspense
        __VerterUse_85649efec21f6112: ComponentUse TransitionGroup
        __VerterUse_967875f9ba8f8f80: ComponentUse Teleport
        __VerterUse_a721cf11480310fd: ComponentUse KeepAlive
        props: Component, the whole file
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
        $attrs: Component, the whole file
        $emit: Component, the whole file
        $props: Component, the whole file
        $props: ComponentUse Child
        $slots: Component, the whole file
        P: ComponentUse Child
        __VerterPublicComponent: Component, the whole file
        __VerterPublicInstance: Component, the whole file
        __VerterPublicProps: Component, the whole file
        __VerterTemplateInstance: Component, the whole file
        __VerterTemplateProps: Component, the whole file
        __VerterUse_300711a6f646c4d7: ComponentUse Child
        __verterRootArm: Component, the whole file
        props: Component, the whole file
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
        __VerterPublicComponent: Component, the whole file
        value: TemplateExpression value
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
        $props: Component, the whole file
        __VerterPublicComponent: Component, the whole file
        __VerterSelfProps: Component, the whole file
        __verter_self: Component, the whole file
        args: Component, the whole file
        title: TemplateExpression title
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
        let mut lines: BTreeSet<String> = names
            .into_iter()
            .filter(|declared| document.to_original(*declared).is_none())
            .filter(|declared| document.stands_for(*declared) != Some(StandsFor::Helper))
            .map(|declared| {
                let written = declared.slice(&document.text);
                format!("{written}: {}", told(document, source, declared))
            })
            .collect();
        if !document.complete {
            lines.insert("not complete".to_owned());
        }
        let expected: BTreeSet<String> = expected.trim().lines().map(|l| l.trim().into()).collect();
        for line in lines.difference(&expected) {
            wrong += &format!("{name} also has {line}\n");
        }
        for line in expected.difference(&lines) {
            wrong += &format!("{name} is without {line}\n");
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
                assert!(written.is_some(), "{path}: {declared:?}");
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

/// The smaller version of [`nightly_scale`]'s, which keeps its guarantees: it
/// follows every name of an example of each feature, and the numbers hold every
/// kind of declaration that all the examples have.
#[test]
fn what_an_example_of_each_feature_leads_to_is_accounted_for() {
    let examples = Examples::new();
    let feature = |path: &str| path.split('/').next().map(str::to_owned);
    let features: BTreeSet<_> = examples.texts.keys().map(|path| feature(path)).collect();
    let chosen: BTreeSet<_> = OF_EACH_FEATURE.iter().map(|path| feature(path)).collect();
    assert_eq!(chosen, features, "the features with an example here");
    examples.lead_to(
        OF_EACH_FEATURE,
        r"
        Component 134
        ComponentUse 74
        Element 276
        Emits 5
        EventHandler 37
        Exposed 2
        GenericParameter 16
        Helper 5085
        Model 4
        Props 31
        ProvidedSlot 1
        ScriptBinding 214
        Slots 2
        TemplateExpression 33
        TemplateRef 15
        written 484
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

#[test]
fn every_declaration_in_the_first_half_of_the_examples_is_accounted_for() {
    inventoried(|all| &all[..all.len() / 2]);
}

#[test]
fn every_declaration_in_the_second_half_of_the_examples_is_accounted_for() {
    inventoried(|all| &all[all.len() / 2..]);
}

/// The path and the source of one example.
type Example = (String, String);

/// Asks what each declaration stands for in the documents of the examples
/// `half` chooses. Each half holds most kinds there are.
///
/// This also holds those no name leads to. TypeScript finds them when it binds
/// the documents, so the types of Vue and of the browser are not needed.
fn inventoried(half: fn(&[Example]) -> &[Example]) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/src");
    let examples: Vec<_> = examples_below(&root).into_iter().collect();
    let examples = half(&examples);
    assert!(examples.len() > 50, "the examples were found");
    let examples: Vec<_> = examples
        .iter()
        .map(|(path, source)| {
            let document = virtual_document(&ComponentInput::new(&format!("/{path}"), source));
            (document.expect("a component"), source)
        })
        .collect();

    let mut census = Census::default();
    let documents: Vec<_> = examples.iter().map(|(document, _)| document).collect();
    for ((document, source), names) in examples.iter().zip(declared(&documents)) {
        for name in names {
            census.count(document, source, name);
        }
    }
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
