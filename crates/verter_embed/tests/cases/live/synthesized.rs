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
/// A place that says nothing answers `Unknown`, and one that says something
/// else than its neighbour adds a line.
const DECLARING: &[(&str, &str, &str)] = &[
    ("Form.vue", FORM, ""),
    (
        "Runtime.vue",
        r#"<script setup lang="ts">
defineProps({ size: Number, 'data-mark': String })
const emit = defineEmits({ save: (id: number) => id > 0 })
</script>
<template><p :id="String(size)" @click="emit('save', 1)">{{ dataMark }}</p></template>
"#,
        "",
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
        "",
    ),
    (
        "Events.vue",
        r#"<script setup lang="ts">
defineEmits<{ (event: 'save', id: number): void; (event: 'close'): void }>()
</script>
<template><a href="/">x</a></template>
"#,
        "",
    ),
    (
        "Defaults.vue",
        r#"<script setup lang="ts">
const { size, kind = 'a' } = withDefaults(defineProps<{ size?: number; kind?: string }>(), { size: 1 })
defineEmits<{ save: [id: number] }>()
</script>
<template><p v-if="size">{{ kind }}</p><a v-else>x</a></template>
"#,
        "",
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
        "",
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
        "",
    ),
    (
        "Options.vue",
        r#"<script lang="ts">
import { defineComponent } from 'vue'
export default defineComponent({ props: { size: Number }, emits: ['save'], data: () => ({ count: 1 }) })
</script>
<template><p @click="count++">{{ size }}</p></template>
"#,
        "",
    ),
    (
        "Object.vue",
        r#"<script>
export const shared = 1
export default { props: { size: Number } }
</script>
<template><p>{{ size }}</p></template>
"#,
        "",
    ),
    (
        "Named.vue",
        r#"<script lang="ts">
const Named = { props: { size: Number } }
export { Named as default }
</script>
<template><p>{{ size }}</p></template>
"#,
        "",
    ),
    (
        "Classed.vue",
        r#"<script lang="ts">
export default class Classed { size = 1 }
</script>
<template><p>{{ size }}</p></template>
"#,
        "",
    ),
    (
        "Passed.vue",
        r#"<script lang="ts">
export { default } from './Object.vue'
</script>
<template><p>x</p></template>
"#,
        "",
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
        "",
    ),
    (
        "Bare.vue",
        "<template><p>x</p></template>
",
        "",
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
        "",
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
        "",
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
        "",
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
        "",
    ),
];

#[test]
fn every_place_that_writes_a_declaration_says_what_it_stands_for() {
    let made: Vec<_> = DECLARING
        .iter()
        .map(|(name, source, _)| {
            let made = virtual_document(&ComponentInput::new(&format!("/{name}"), source));
            let made = made.expect("a component");
            assert!(made.complete, "{name}: {:?}", made.diagnostics);
            made
        })
        .collect();
    let documents: Vec<_> = made.iter().collect();
    let mut wrong = String::new();
    for ((document, names), (name, source, expected)) in
        made.iter().zip(declared(&documents)).zip(DECLARING)
    {
        let lines: BTreeSet<String> = names
            .into_iter()
            .filter(|declared| document.to_original(*declared).is_none())
            .filter(|declared| document.stands_for(*declared) != Some(StandsFor::Helper))
            .map(|declared| {
                let written = declared.slice(&document.text);
                format!("{written}: {}", told(document, source, declared))
            })
            .collect();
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
    shown: String,
}

impl Examples {
    /// Where one of the examples is on disk.
    fn on_disk(&self, path: &str) -> Option<PathBuf> {
        let rest = path.strip_prefix(&self.shown)?.strip_prefix('/')?;
        Some(self.on_disk.join(rest))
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

/// Follows every name in the examples to its declarations, in one program over
/// all of them, and counts each declaration once.
///
/// A number changes with the examples, and with which declarations a name in
/// them leads to.
#[test]
fn what_the_examples_lead_to_is_accounted_for() {
    let package = installed();
    let root = spelled(&package);
    let examples = Examples {
        on_disk: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples"),
        shown: format!("{root}/virtual-examples"),
    };
    let mut paths = Vec::new();
    sources(&examples.on_disk.join("src"), &mut paths);
    paths.retain(|path| path.extension().is_some_and(|extension| extension == "vue"));
    paths.sort();
    let texts: BTreeMap<String, String> = paths
        .iter()
        .map(|path| {
            let shown = path.strip_prefix(&examples.on_disk).expect("below it");
            let shown = format!("{}/{}", examples.shown, spelled(shown));
            let text = std::fs::read_to_string(path).expect("a UTF-8 example");
            (shown, text)
        })
        .collect();

    let inputs: Vec<_> = texts
        .iter()
        .map(|(path, text)| ComponentInput::new(path, text).with_root(&root))
        .collect();
    let project = virtual_project(&inputs, examples.clone()).expect("the project");
    let documents = project.documents.iter();
    let follow: Vec<&str> = documents.map(|document| &*document.file_name).collect();
    assert!(inputs.len() > 100, "the examples were found");
    assert_eq!(follow.len(), inputs.len(), "a document for each example");

    let mut census = Census::default();
    for led in led(&package, &project, &follow) {
        let source = texts.get(&led.to.path).expect("an example");
        census.count(led.to, source, led.declared);
    }
    let counts = census.known();
    let line = |(kind, count): (&String, &usize)| format!("{kind} {count}");
    assert_lines(
        &counts.iter().map(line).collect::<Vec<_>>(),
        r"
        Component 0
        ",
    );
}

#[test]
fn every_declaration_in_the_first_half_of_the_examples_is_accounted_for() {
    inventoried(|paths| &paths[..paths.len() / 2]);
}

#[test]
fn every_declaration_in_the_second_half_of_the_examples_is_accounted_for() {
    inventoried(|paths| &paths[paths.len() / 2..]);
}

/// Asks what each declaration stands for in the documents of the examples
/// `half` chooses. Each half holds most kinds there are.
///
/// This also holds those no name leads to. TypeScript finds them when it binds
/// the documents, so the types of Vue and of the browser are not needed.
fn inventoried(half: fn(&[PathBuf]) -> &[PathBuf]) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/src");
    let mut paths = Vec::new();
    sources(&root, &mut paths);
    paths.retain(|path| path.extension().is_some_and(|extension| extension == "vue"));
    paths.sort();
    let paths = half(&paths);
    assert!(paths.len() > 50, "the examples were found");
    let examples: Vec<_> = paths
        .iter()
        .map(|path| {
            let shown = path.strip_prefix(&root).expect("below the root");
            let shown = format!("/{}", shown.to_string_lossy().replace('\\', "/"));
            let source = std::fs::read_to_string(path).expect("a UTF-8 example");
            let document = virtual_document(&ComponentInput::new(&shown, &source));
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
