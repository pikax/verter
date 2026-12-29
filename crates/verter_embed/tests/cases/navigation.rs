//! Where a position in a template leads.

use super::support::{slice, Files};
use verter_embed::{
    edit_targets, navigate, AnalyzeError, ComponentInput, FileAccess, Location, NavigateOptions,
    Navigation, NoFiles, RequestOutcome, ResolvedBy, TypeAnswer,
};

const PANEL: &str = r#"<script setup lang="ts">
import Card from './Card.vue'
import { Listed as Row, help } from './index'
import * as Parts from './index'
import Gone from './Gone.vue'
import type { Entry } from './types'
const props = defineProps<{ entries: Entry[]; size: number }>()
const emit = defineEmits<{ done: [] }>()
const query = 'y'
</script>
<template>
  <Card :hint="query">
    <template #header="{ label }">{{ label }}</template>
  </Card>
  <Row v-for="entry in entries" :entry="entry"><b>x</b></Row>
  <Parts.Listed />
  <Gone />
  <Panel />
  <Unknown />
  <component :is="Card" />
  <input @input="help()">{{ $props.size }} {{ $emit('done') }}
</template>
"#;

const FORM: &str = r#"<script setup lang="ts">
import Card from './Card.vue'
import Gone from './Gone.vue'
const title = 'x'
const query = 'y'
const open = () => {}
</script>
<template>
  <Card :title item-id="1" :hint="query" @close="open" @picked="open" @row-select="open" v-model="title" v-model:query="query">
    <template #header="{ label, wide }">{{ label }} {{ wide }}</template>
    <template #footer>x</template>
  </Card>
  <Gone some="thing" />
</template>
"#;

const LIST: &str = r#"<script setup>
import Row from './Row.vue'
const entries = [1]
const keep = () => {}
</script>
<template><Row v-for="entry in entries" :entry="entry" @update:entry="keep" /></template>
"#;

const FIELD: &str = r#"<script setup lang="ts">
import { vFocus, vTip as vHint, help } from './index'
const vLocal = {}
const open = () => {}
</script>
<template>
  <input v-focus v-hint:above="1" v-local v-nowhere v-show="open" @click="open" @input="help()" @blur=" help ">
  <i v-for="step of [open]" @click="step">x</i>
</template>
"#;

const CARD: &str = r#"<script setup lang="ts">
import type { Shared } from './types'
defineProps<Shared & { title: string; itemId: string; onRowSelect?: () => void }>()
defineEmits<{ close: []; (event: 'picked', id: number): void }>()
const model = defineModel<string>()
const query = defineModel<string>('query')
defineSlots<{ header(props: { label: string; wide: boolean }): unknown }>()
</script>
<template><slot name="header" label="a" wide /><slot name="footer" /></template>
"#;

const ROW: &str = r#"<script>
export default {
  props: { entry: Object },
  emits: ['update:entry'],
}
</script>
<template><slot /></template>
"#;

const INDEX: &str = "export { default as Listed } from './Row.vue'\nexport const vFocus = {}\nexport const vTip = {}\nexport { assist as help } from './help'\n";
const HELP: &str = "export function assist() {}\n";
const TYPES: &str =
    "export interface Entry { name: string }\nexport interface Shared { hint: string }\n";

fn files() -> Files {
    Files::new([
        ("src/Card.vue", CARD),
        ("src/Row.vue", ROW),
        ("src/index.ts", INDEX),
        ("src/help.ts", HELP),
        ("src/types.ts", TYPES),
    ])
}

/// The offset of what follows `|` in `spot`, a piece of `source` that occurs
/// once.
#[track_caller]
fn offset(source: &str, spot: &str) -> usize {
    let (before, after) = spot.split_once('|').expect("a mark");
    let piece = format!("{before}{after}");
    let mut found = source.match_indices(&piece);
    let (start, _) = found.next().unwrap_or_else(|| panic!("no {piece:?}"));
    assert_eq!(found.next(), None, "{piece:?} occurs more than once");
    start + before.len()
}

/// `Kind file:line name`, with a `~` when the place is not exactly the name.
fn shown(found: &Navigation, path: &str, source: &str, files: &Files) -> String {
    let targets = found.targets.iter().map(|target| {
        assert_eq!(target.resolved_by, ResolvedBy::Bindings);
        let at = target.location.original().expect("an original place");
        let text = if at.path == path {
            source
        } else {
            files.text(&at.path)
        };
        let line = text[..at.range.start].matches('\n').count() + 1;
        let mark = if at.exact { "" } else { "~" };
        let name = slice(text, at.range);
        format!("{:?} {}:{line} {name}{mark}", target.kind, at.path)
    });
    targets.collect::<Vec<_>>().join("; ")
}

#[track_caller]
fn assert_leads(path: &str, source: &str, files: &Files, expected: &[(&str, &str)]) {
    let actual: Vec<_> = expected
        .iter()
        .map(|(spot, _)| {
            let input = ComponentInput::new(path, source);
            let at = offset(source, spot);
            let found = navigate(&input, at, files.clone(), &NavigateOptions::new())
                .unwrap_or_else(|error| panic!("{spot}: {error}"));
            assert_eq!(found.types, TypeAnswer::NotAsked);
            (*spot, shown(&found, path, source, files))
        })
        .collect();
    let expected: Vec<_> = expected
        .iter()
        .map(|(spot, leads)| (*spot, (*leads).to_owned()))
        .collect();
    let table: Vec<_> = actual.iter().map(|row| format!("{row:?}")).collect();
    assert_eq!(actual, expected, "\n{}\n", table.join("\n"));
}

#[test]
fn a_name_leads_to_the_binding_it_stands_for() {
    assert_leads(
        "src/Panel.vue",
        PANEL,
        &files(),
        &[
            (":hint=\"|query", "Binding src/Panel.vue:9 query"),
            ("in |entries", "Prop src/Panel.vue:7 entries"),
            (
                ":entry=\"|entry\"",
                "TemplateBinding src/Panel.vue:15 entry",
            ),
            ("{{ |label }}", "TemplateBinding src/Panel.vue:13 label~"),
            (
                "$|props.size",
                "Declaration src/Panel.vue:7 defineProps<{ entries: Entry[]; size: number }>()~",
            ),
            (
                "{{ $|emit(",
                "Declaration src/Panel.vue:8 defineEmits<{ done: [] }>()~",
            ),
            // Through the module it is imported from to the one declaring it.
            ("@input=\"|help", "Binding src/help.ts:1 assist"),
            (":is=\"|Card", "Component src/Card.vue:1 ~"),
        ],
    );
}

#[test]
fn a_tag_leads_to_the_component() {
    assert_leads(
        "src/Panel.vue",
        PANEL,
        &files(),
        &[
            ("<|Card :hint", "Component src/Card.vue:1 ~"),
            ("</Car|d>", "Component src/Card.vue:1 ~"),
            ("<|Row", "Component src/Row.vue:1 ~"),
            ("<Parts.|Listed", "Component src/Row.vue:1 ~"),
            ("<|Panel />", "Component src/Panel.vue:1 ~"),
            // Its file is not there: the import is all there is.
            ("<|Gone", "Binding src/Panel.vue:5 Gone"),
            ("<|Unknown", ""),
            ("<|component", ""),
        ],
    );
}

#[test]
fn what_is_passed_in_leads_to_its_declaration_in_the_component() {
    assert_leads(
        "src/Form.vue",
        FORM,
        &files(),
        &[
            // The binding whose value it is, then the prop.
            (
                "<Card :|title",
                "Binding src/Form.vue:4 title; Prop src/Card.vue:3 title~",
            ),
            ("|item-id", "Prop src/Card.vue:3 itemId~"),
            // Declared in the type of another file.
            (":|hint=", "Prop src/types.ts:2 hint"),
            ("@|close", "Event src/Card.vue:4 close"),
            ("@|picked", "Event src/Card.vue:4 'picked'~"),
            // A listener that is declared as a prop.
            ("@row-|select", "Prop src/Card.vue:3 onRowSelect~"),
            ("|v-model=", "Model src/Card.vue:5 defineModel<string>()~"),
            (
                "v-model:|query",
                "Model src/Card.vue:6 defineModel<string>('query')~",
            ),
            ("#|header", "Slot src/Card.vue:7 header"),
            ("{ |label, wide", "SlotProp src/Card.vue:7 label"),
            ("#|footer", "Slot src/Card.vue:9 <slot name=\"footer\" />~"),
            ("<Gone |some", ""),
        ],
    );
}

/// The two signatures are the same bytes of their files.
#[test]
fn a_listener_leads_to_the_file_of_the_call_signature_it_names() {
    let files = Files::new([
        (
            "src/open.ts",
            "export interface Open { (e: 'open'): void }\n",
        ),
        (
            "src/save.ts",
            "export interface Save { (e: 'save'): void }\n",
        ),
        (
            "src/Dialog.vue",
            r#"<script setup lang="ts">
import type { Open } from './open'
import type { Save } from './save'
defineEmits<Open & Save>()
</script>
<template><p /></template>
"#,
        ),
    ]);
    let page = r#"<script setup lang="ts">
import Dialog from './Dialog.vue'
</script>
<template><Dialog @open="1" @save="1" /></template>
"#;
    assert_leads(
        "src/Page.vue",
        page,
        &files,
        &[
            ("@|open", "Event src/open.ts:1 (e: 'open'): void~"),
            ("@|save", "Event src/save.ts:1 (e: 'save'): void~"),
        ],
    );
}

/// An edit of such a prop would leave the other declaration of it behind.
#[test]
fn a_prop_that_another_type_may_declare_as_well_is_no_edit_target() {
    let page = r#"<script setup lang="ts">
import Card from './Card.vue'
</script>
<template><Card value="ready" /></template>
"#;
    let base = "interface Base { value: string }\n";
    for (types, props, whole) in [
        ("interface Props { value: string }", "Props", true),
        (
            "interface Props extends Base { value: 'a' }",
            "Props",
            false,
        ),
        (
            "interface Props { value: string }\ninterface Props { more: 1 }",
            "Props",
            false,
        ),
        ("", "Base & { value: 'a' }", false),
        ("", "{ value: 'a' }", true),
    ] {
        let import = "import type { Props } from './props'\n";
        // Declared in the component, and in a file of its own.
        for apart in [false, true] {
            let declared = if props == "Props" {
                format!("{base}export {}", types.replace("\n", "\nexport "))
            } else {
                format!("{base}export type Props = {props}")
            };
            let script = if apart {
                format!("{import}defineProps<Props>()")
            } else {
                format!("{base}{types}\ndefineProps<{props}>()")
            };
            let card = format!("<script setup lang=\"ts\">\n{script}\n</script>\n");
            let files = Files::new([("src/Card.vue", &*card), ("src/props.ts", &*declared)]);
            let input = ComponentInput::new("src/Page.vue", page);
            let at = offset(page, "<Card |value");
            let found = navigate(&input, at, files.clone(), &NavigateOptions::new());
            let found = found.expect("an answer");
            let [target] = &found.targets[..] else {
                panic!("{card}{declared}: {:?}", found.targets);
            };
            let place = target.location.original().expect("an original place");
            let path = if apart {
                "src/props.ts"
            } else {
                "src/Card.vue"
            };
            assert_eq!(place.path, path);
            assert_eq!(slice(files.text(path), place.range), "value");
            let targets = edit_targets([&target.location]).targets;
            assert_eq!(targets.len(), usize::from(whole), "{card}{declared}");
        }
    }
}

/// Neither file says that the other one declares the prop as well.
#[test]
fn a_prop_that_two_files_declare_is_no_edit_target() {
    let page = r#"<script setup lang="ts">
import Card from './Card.vue'
</script>
<template><Card value="ready" only="ready" /></template>
"#;
    let files = Files::new([
        (
            "src/Card.vue",
            r#"<script setup lang="ts">
import type { A } from './a'
import type { B } from './b'
defineProps<A & B>()
</script>
"#,
        ),
        (
            "src/a.ts",
            "export interface A { value: string }
",
        ),
        (
            "src/b.ts",
            "export interface B { value: string; only: string }
",
        ),
    ]);
    let input = ComponentInput::new("src/Page.vue", page);
    for (spot, declared, whole) in [
        ("<Card |value", "src/a.ts value", false),
        ("|only=", "src/b.ts only", true),
    ] {
        let at = offset(page, spot);
        let found = navigate(&input, at, files.clone(), &NavigateOptions::new());
        let found = found.expect("an answer");
        let [target] = &found.targets[..] else {
            panic!("{spot}: {:?}", found.targets);
        };
        let place = target.location.original().expect("an original place");
        let name = slice(files.text(&place.path), place.range);
        assert_eq!(format!("{} {name}", place.path), declared);
        let targets = edit_targets([&target.location]).targets;
        assert_eq!(targets.len(), usize::from(whole), "{spot}");
    }
}

/// The key in the pattern repeats a name that both types declare.
#[test]
fn a_prop_that_a_pattern_repeats_from_a_union_is_no_edit_target() {
    let page = "<script>\nimport Card from './Card.svelte'\n</script>\n<Card value=\"ready\" />\n";
    let files = |declared: &str| {
        let card = format!("<script lang=\"ts\">\nimport type {{ A }} from './a'\nimport type {{ B }} from './b'\nlet {{ value: shown }}{declared} = $props()\n</script>\n{{shown}}\n");
        Files::new([
            ("src/Card.svelte", card.as_str()),
            ("src/a.ts", "export interface A { value: string }\n"),
            (
                "src/b.ts",
                "export interface B { value: string; more: 1 }\n",
            ),
        ])
    };
    let input = ComponentInput::new("src/Page.svelte", page);
    for (declared, whole) in [("", true), (": A | B", false)] {
        let files = files(declared);
        let at = offset(page, "<Card |value");
        let found = navigate(&input, at, files.clone(), &NavigateOptions::new());
        let found = found.expect("an answer");
        let [target] = &found.targets[..] else {
            panic!("{declared}: {:?}", found.targets);
        };
        let place = target.location.original().expect("an original place");
        assert_eq!(place.path, "src/Card.svelte");
        assert_eq!(slice(files.text(&place.path), place.range), "value");
        let targets = edit_targets([&target.location]).targets;
        assert_eq!(targets.len(), usize::from(whole), "{declared}");
    }
}

/// The type parameters of a component can be made of the type of its props.
#[test]
fn a_prop_that_a_type_parameter_declares_as_well_is_no_edit_target() {
    for (constraint, whole) in [("Base & { value: 'a' }", false), ("Base", true)] {
        let card = format!(
            r#"<script setup lang="ts" generic="T extends {constraint}">
interface Base {{ value: string }}
const props = defineProps<Base>()
</script>
<template>{{{{ value }}}}</template>
"#
        );
        let input = ComponentInput::new("src/Card.vue", &*card);
        let at = offset(&card, "{{ |value");
        let found = navigate(&input, at, NoFiles, &NavigateOptions::new());
        let found = found.expect("an answer");
        assert!(!found.targets.is_empty(), "{card}");
        for target in &found.targets {
            let targets = edit_targets([&target.location]).targets;
            assert_eq!(targets.len(), usize::from(whole), "{card}");
        }
    }
}

#[test]
fn what_is_passed_to_an_options_component_leads_to_its_options() {
    assert_leads(
        "src/List.vue",
        LIST,
        &files(),
        &[
            (" |:entry=", ""),
            (" :|entry=", "Prop src/Row.vue:3 entry"),
            ("@|update:entry", "Event src/Row.vue:4 'update:entry'~"),
        ],
    );
}

/// In the pattern of a `v-slot` a key of the outermost object is a property of
/// the child. Every other word is not, even one the child has a property for.
#[test]
fn a_slot_pattern_leads_to_the_child_by_its_outermost_keys_only() {
    let child = r#"<script setup lang="ts">
defineSlots<{ default(props: { title: string; local: number; count: number; user: { local: string }; rest: string; 'data-id': string }): unknown; whole(props: { props: string; title: string }): unknown }>()
</script>
<template><slot /></template>
"#;
    let source = r#"<script setup lang="ts">
import Pair from './Pair.vue'
const local = 1
</script>
<template>
  <Pair #default="{ title: local, user: { local: inner }, count = local, 'data-id': id, ...rest }">{{ inner + id }}</Pair>
  <Pair><template #whole="props: { title: string }">{{ props }}</template></Pair>
</template>
"#;
    assert_leads(
        "src/Page.vue",
        source,
        &Files::new([("src/Pair.vue", child)]),
        &[
            ("{ |title: local", "SlotProp src/Pair.vue:2 title"),
            ("title: |local", "TemplateBinding src/Page.vue:6 local"),
            ("|user: {", "SlotProp src/Pair.vue:2 user"),
            ("{ |local: inner", ""),
            ("local: |inner", "TemplateBinding src/Page.vue:6 inner"),
            ("|count = ", "SlotProp src/Pair.vue:2 count"),
            ("count = |local", "TemplateBinding src/Page.vue:6 local"),
            ("'|data-id': id", "SlotProp src/Pair.vue:2 'data-id'~"),
            ("...|rest", "TemplateBinding src/Page.vue:6 rest"),
            ("|props: {", "TemplateBinding src/Page.vue:7 props"),
            (": { |title: string", ""),
        ],
    );
}

/// A slot is a key of an object: another spelling of it is another slot.
#[test]
fn a_slot_is_matched_by_the_exact_name_it_is_declared_by() {
    let declared = r#"<script setup lang="ts">
defineSlots<{ rowItem(props: { title: string }): unknown; 'row-end'(): unknown }>()
</script>
<template><slot name="rowItem" title="a" /><slot name="row-end" /></template>
"#;
    let outlets = "<template><slot name=\"rowItem\" /><slot name=\"row-end\" /></template>\n";
    let imported = r#"<script setup lang="ts">
import type { Slots } from './slots'
defineSlots<Slots>()
</script>
<template><p /></template>
"#;
    let types = "export interface Slots { rowItem(): unknown; 'row-end'(): unknown }\n";
    let source = r#"<script setup lang="ts">
import Child from './Child.vue'
</script>
<template>
  <Child><template #row-item="{ title }">{{ title }}</template><template #rowEnd>x</template></Child>
  <Child><template #rowItem="{ title }">{{ title }}</template><template #row-end>x</template></Child>
</template>
"#;
    for (child, exact) in [
        (
            declared,
            [
                "Slot src/Child.vue:2 rowItem",
                "Slot src/Child.vue:2 'row-end'~",
            ],
        ),
        (
            outlets,
            [
                "Slot src/Child.vue:1 <slot name=\"rowItem\" />~",
                "Slot src/Child.vue:1 <slot name=\"row-end\" />~",
            ],
        ),
        (
            imported,
            [
                "Slot src/slots.ts:1 rowItem",
                "Slot src/slots.ts:1 'row-end'~",
            ],
        ),
    ] {
        assert_leads(
            "src/Page.vue",
            source,
            &Files::new([("src/Child.vue", child), ("src/slots.ts", types)]),
            &[
                ("#|row-item", ""),
                ("#|rowEnd", ""),
                ("#|rowItem", exact[0]),
                ("#|row-end", exact[1]),
            ],
        );
    }
    assert_leads(
        "src/Page.vue",
        source,
        &Files::new([("src/Child.vue", declared)]),
        &[
            ("#row-item=\"{ |title", ""),
            ("#rowItem=\"{ |title", "SlotProp src/Child.vue:2 title"),
        ],
    );
}

/// `<Form.Input>` is another component than `Form`. Which one is known only for
/// a member of a whole module, so nothing it is given is looked up in `Form`.
#[test]
fn a_member_in_a_tag_is_not_taken_for_what_it_is_a_member_of() {
    let child = r#"<script setup lang="ts">
defineProps<{ label: string }>()
defineEmits<{ close: [] }>()
defineSlots<{ header(): unknown }>()
const checked = defineModel<boolean>('checked')
</script>
<template><slot name="header" /></template>
"#;
    let files = Files::new([
        ("src/Form.vue", child),
        ("src/Input.vue", child),
        (
            "src/parts.ts",
            "export { default as Input } from './Input.vue'\nexport { default as Form } from './Form.vue'\nexport const Kit = {}\nexport * as Own from './parts'\n",
        ),
        (
            "src/Form.svelte",
            "<script lang=\"ts\">\nlet { label }: { label: string } = $props()\n</script>\n",
        ),
        ("src/all.ts", "export { default as Form } from './Form.svelte'\n"),
    ]);

    for (import, tag, root, member) in [
        (
            "import Form from './Form.vue'",
            "Form.Input",
            "Component src/Form.vue:1 ~",
            None,
        ),
        (
            "import { Form } from './parts'",
            "Form.Input",
            "Component src/Form.vue:1 ~",
            None,
        ),
        (
            "import { Form as F } from './parts'",
            "F.Input",
            "Component src/Form.vue:1 ~",
            None,
        ),
        (
            "import { Kit } from './parts'",
            "Kit.Input",
            "Binding src/parts.ts:3 Kit",
            None,
        ),
        (
            "const Local = {}",
            "Local.Input",
            "Binding src/Page.vue:2 Local",
            None,
        ),
        (
            "import * as All from './parts'",
            "All.Input",
            "Binding src/Page.vue:2 All",
            Some("src/Input.vue"),
        ),
        (
            "import * as All from './parts'",
            "All.Form.Input",
            "Binding src/Page.vue:2 All",
            None,
        ),
    ] {
        let source = format!(
            "<script setup lang=\"ts\">\n{import}\n</script>\n<template>\n  <{tag} :label=\"1\" @close=\"2\" v-model:checked=\"a\"><template #header>x</template></{tag}>\n</template>\n"
        );
        let (first, last) = tag.rsplit_once('.').expect("a member");
        let [component, label, close, checked, header] = match member {
            Some(file) => [
                format!("Component {file}:1 ~"),
                format!("Prop {file}:2 label"),
                format!("Event {file}:3 close"),
                format!("Model {file}:5 defineModel<boolean>('checked')~"),
                format!("Slot {file}:4 header"),
            ],
            None => Default::default(),
        };
        let spots = [
            (format!("  <|{tag}"), root),
            (format!("</|{tag}"), root),
            (format!("  <{first}.|{last}"), component.as_str()),
            (format!("</{first}.|{last}"), component.as_str()),
            (":|label".to_owned(), label.as_str()),
            ("@|close".to_owned(), close.as_str()),
            ("v-model:|checked".to_owned(), checked.as_str()),
            ("#|header".to_owned(), header.as_str()),
        ];
        let spots: Vec<_> = spots
            .iter()
            .map(|(spot, leads)| (spot.as_str(), *leads))
            .collect();
        assert_leads("src/Page.vue", &source, &files, &spots);
    }

    // The member of a member of a module is one of that module again.
    let source = "<script setup>\nimport * as All from './parts'\n</script>\n<template><All.Form.Input /></template>\n";
    let middle = [("<All.|Form.Input", "Component src/Form.vue:1 ~")];
    assert_leads("src/Page.vue", source, &files, &middle);

    let source = "<script>\nimport Form from './Form.svelte'\nimport * as All from './all'\n</script>\n<Form.Input label=\"a\" />\n<All.Form label=\"b\" />\n{#each [Form] as item}<item.Icon label=\"c\" />{/each}\n";
    assert_leads(
        "src/Page.svelte",
        source,
        &files,
        &[
            ("<|Form.Input", "Component src/Form.svelte:1 ~"),
            ("<Form.|Input", ""),
            ("|label=\"a\"", ""),
            ("<|All.Form", "Binding src/Page.svelte:3 All"),
            ("<All.|Form", "Component src/Form.svelte:1 ~"),
            ("|label=\"b\"", "Prop src/Form.svelte:2 label"),
            ("<|item.Icon", "TemplateBinding src/Page.svelte:7 item"),
            ("<item.|Icon", ""),
            ("|label=\"c\"", ""),
        ],
    );
}

/// `<user-card>` is `UserCard` before it is `userCard`, as it is compiled: a
/// variable that holds the component's instance is commonly called that.
#[test]
fn a_tag_in_kebab_case_is_the_component_and_not_a_variable_like_it() {
    let child = "<script setup lang=\"ts\">\ndefineProps<{ label: string }>()\n</script>\n<template><p /></template>\n";
    let files = Files::new([("src/UserCard.vue", child)]);
    for (script, tag, prop) in [
        (
            "import UserCard from './UserCard.vue'; const userCard = 1",
            "Component src/UserCard.vue:1 ~",
            "Prop src/UserCard.vue:2 label",
        ),
        (
            "const userCard = 1; import UserCard from './UserCard.vue'",
            "Component src/UserCard.vue:1 ~",
            "Prop src/UserCard.vue:2 label",
        ),
        // Vue takes this one when there is no other.
        (
            "import userCard from './UserCard.vue'",
            "Component src/UserCard.vue:1 ~",
            "Prop src/UserCard.vue:2 label",
        ),
        ("const userCard = 1", "Binding src/Page.vue:2 userCard", ""),
    ] {
        let source = format!(
            "<script setup lang=\"ts\">\n{script}\n</script>\n<template><user-card ref=\"userCard\" :label=\"1\"></user-card></template>\n"
        );
        assert_leads(
            "src/Page.vue",
            &source,
            &files,
            &[
                ("<|user-card", tag),
                ("</|user-card", tag),
                (":|label", prop),
            ],
        );
    }
}

/// The name of a registration says nothing about what is registered, even when
/// something else imported has that name.
#[test]
fn a_registered_component_leads_to_the_binding_it_names() {
    let source = "<script>
import { First, Second } from './components'
export default { components: { Card: Second, Second: First, 'cart-line': First, First } }
</script>
<template><Card /><Second /><cart-line /><First /></template>
";
    let files = Files::new([
        (
            "src/components.ts",
            "export { default as First } from './First.vue'\nexport { default as Second } from './Second.vue'\n",
        ),
        ("src/First.vue", ROW),
        ("src/Second.vue", ROW),
    ]);
    assert_leads(
        "src/Shop.vue",
        source,
        &files,
        &[
            ("<|Card", "Component src/Second.vue:1 ~"),
            ("<|Second", "Component src/First.vue:1 ~"),
            ("<|cart-line", "Component src/First.vue:1 ~"),
            ("<|First", "Component src/First.vue:1 ~"),
        ],
    );
}

/// `export default` before a value has no name in it, however it is written.
#[test]
fn a_default_export_without_a_name_has_nothing_to_edit() {
    let source = "<script setup>
import one from './one'
import two from './two'
import three from './three'
import run from './run'
</script>
<template>{{ one }}{{ two }}{{ three }}{{ run }}</template>
";
    let files = Files::new([
        ("src/one.ts", "export default 42\n"),
        ("src/two.ts", "export  default 42\n"),
        ("src/three.ts", "export /* default */\n  default 42\n"),
        ("src/run.ts", "export  default function start() {}\n"),
    ]);
    assert_leads(
        "src/Shop.vue",
        source,
        &files,
        &[
            ("{{ |one", "Binding src/one.ts:1 default~"),
            ("{{ |two", "Binding src/two.ts:1 default~"),
            ("{{ |three", "Binding src/three.ts:2 default~"),
            ("{{ |run", "Binding src/run.ts:1 start"),
        ],
    );
}

#[test]
fn a_directive_leads_to_what_it_runs() {
    assert_leads(
        "src/Field.vue",
        FIELD,
        &files(),
        &[
            ("<input |v-focus", "Binding src/index.ts:2 vFocus"),
            // Imported under another name.
            ("v-|hint:above", "Binding src/index.ts:3 vTip"),
            ("v-hint:|above", ""),
            ("v-|local", "Binding src/Field.vue:3 vLocal"),
            ("v-|nowhere", ""),
            ("v-|show", ""),
            // The handler of an element's event.
            ("open\" @|click", "Binding src/Field.vue:4 open"),
            ("@|blur", "Binding src/help.ts:1 assist"),
            ("[open]\" @|click", "TemplateBinding src/Field.vue:8 step"),
            // It runs code of its own.
            ("@|input", ""),
        ],
    );
}

#[test]
fn a_component_leads_to_its_whole_file() {
    let input = ComponentInput::new("src/Panel.vue", PANEL);
    let at = offset(PANEL, "<|Card :hint");
    let found = navigate(&input, at, files(), &NavigateOptions::new()).expect("a navigation");
    let extent = found.targets[0].extent.expect("an extent");
    assert_eq!(slice(CARD, extent), CARD);
    let asked = |path: &str| {
        let mut requests = found.requested_files.iter();
        requests
            .find(|request| request.path == path)
            .map(|request| request.outcome)
    };
    assert_eq!(asked("src/Card.vue"), Some(RequestOutcome::Found));
    assert_eq!(asked("src/Panel.vue"), None);
}

/// The component being edited is the one another component names, not the text
/// its file has.
#[test]
fn the_given_text_is_used_wherever_the_component_is_named() {
    let source =
        "<script setup>\ndefineProps(['fresh'])\n</script>\n<template><Panel fresh /></template>\n";
    let files = Files::new([(
        "src/Panel.vue",
        "<script setup>\ndefineProps(['stale'])\n</script>\n",
    )]);
    assert_leads(
        "src/Panel.vue",
        source,
        &files,
        &[("<Panel |fresh", "Prop src/Panel.vue:2 'fresh'~")],
    );
}

#[test]
fn a_position_in_a_script_is_left_to_the_type_host() {
    assert_leads(
        "src/Panel.vue",
        PANEL,
        &files(),
        &[("const |query", ""), ("import |Card", "")],
    );
}

const PAGE: &str = r#"<script lang="ts">
  import Card from './Card.svelte'
  let { size }: { size: number } = $props()
  let open = $state(false)
  const save = () => {}
</script>
<Card {size} title="x" bind:open onsave={save}>
  {#snippet head(row)}{row}{/snippet}
  <b slot="foot">x</b>
</Card>
{#each [1] as step}<button onclick={save}>{step}</button>{/each}
"#;

const SVELTE_CARD: &str = r#"<script lang="ts">
  import type { Snippet } from 'svelte'
  let { size, title, open = $bindable(), onsave, head }: {
    size: number
    title: string
    open: boolean
    onsave: () => void
    head: Snippet<[number]>
  } = $props()
</script>
{@render head(size)}
<slot name="foot" />
"#;

#[test]
fn svelte_markup_leads_to_the_same_kinds_of_places() {
    assert_leads(
        "src/Page.svelte",
        PAGE,
        &Files::new([("src/Card.svelte", SVELTE_CARD)]),
        &[
            ("<|Card", "Component src/Card.svelte:1 ~"),
            ("</|Card", "Component src/Card.svelte:1 ~"),
            (
                "{|size}",
                "Binding src/Page.svelte:3 size~; Prop src/Card.svelte:4 size",
            ),
            ("|title=", "Prop src/Card.svelte:5 title"),
            (
                "bind:|open",
                "Binding src/Page.svelte:4 open; Prop src/Card.svelte:6 open",
            ),
            ("|onsave", "Prop src/Card.svelte:7 onsave"),
            ("onsave={|save", "Binding src/Page.svelte:5 save"),
            ("snippet |head", "Prop src/Card.svelte:8 head"),
            (
                "slot=\"|foot",
                "Slot src/Card.svelte:12 <slot name=\"foot\" />~",
            ),
            ("{|row}", "TemplateBinding src/Page.svelte:8 row"),
            ("{|step}", "TemplateBinding src/Page.svelte:11 step"),
        ],
    );
}

/// Vue hands an attribute over as a property and nothing else. Svelte hands
/// callbacks and snippets over as properties, by exactly the name that is
/// written.
#[test]
fn what_is_passed_in_leads_only_to_what_receives_it() {
    let child = r#"<script setup lang="ts">
defineProps<{ onSave?: () => void }>()
defineEmits<{ close: [] }>()
defineSlots<{ header(): unknown }>()
</script>
<template><slot name="header" /></template>
"#;
    let source = r#"<script setup lang="ts">
import Card from './Card.vue'
</script>
<template><Card :header="1" close="2" @save="3" @close="4"><template #header>x</template></Card></template>
"#;
    assert_leads(
        "src/Form.vue",
        source,
        &Files::new([("src/Card.vue", child)]),
        &[
            (":|header", ""),
            (" |close=", ""),
            ("@|save", "Prop src/Card.vue:2 onSave"),
            ("@|close", "Event src/Card.vue:3 close"),
            ("#|header", "Slot src/Card.vue:4 header"),
        ],
    );

    let child = r#"<script lang="ts">
  let { firstName, onSave }: {
    firstName: string
    onSave: () => void
  } = $props()
</script>
<slot name="sideBar" />
"#;
    let source = r#"<script lang="ts">
  import Card from './Card.svelte'
</script>
<Card first-name="a" on:save={() => {}} onSave={() => {}} firstName="b">
  <b slot="side-bar">x</b>
  <i slot="sideBar">x</i>
</Card>
"#;
    assert_leads(
        "src/Page.svelte",
        source,
        &Files::new([("src/Card.svelte", child)]),
        &[
            ("|first-name", ""),
            ("on:|save", ""),
            ("|onSave=", "Prop src/Card.svelte:4 onSave"),
            ("|firstName", "Prop src/Card.svelte:3 firstName"),
            ("|side-bar", ""),
            (
                "|sideBar",
                "Slot src/Card.svelte:7 <slot name=\"sideBar\" />~",
            ),
        ],
    );
}

#[test]
fn an_offset_that_starts_no_character_is_refused() {
    let source = "<template>é{{ a }}</template>";
    let inside = source.find('é').expect("a character") + 1;
    for offset in [inside, source.len(), usize::MAX] {
        let input = ComponentInput::new("src/Panel.vue", source);
        assert_eq!(
            navigate(&input, offset, NoFiles, &NavigateOptions::new()),
            Err(AnalyzeError::InvalidOffset { offset })
        );
    }
}

/// Files below a root, and a linked package beside it that imports from the
/// program around it.
struct Linked;

impl FileAccess for Linked {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        let text = match path {
            "/kit/Button.vue" | "/work/app/node_modules/kit/Button.vue" => {
                "<script setup>\ndefineProps(['label'])\n</script>\n"
            }
            "/kit/Typed.vue" | "/work/app/node_modules/kit/Typed.vue" => {
                "<script setup lang=\"ts\">\nimport type { Shape } from '@/shape'\ndefineProps<Shape>()\n</script>\n"
            }
            "/work/app/tsconfig.json" => {
                r#"{ "compilerOptions": { "paths": { "@/*": ["./right/*"] } } }"#
            }
            "/work/app/right/shape.ts" => "export interface Shape { size?: string }\n",
            "/work/app/node_modules/kit/package.json" | "/kit/package.json" => {
                r#"{ "name": "kit" }"#
            }
            _ => return None,
        };
        Some(text.as_bytes().to_vec())
    }

    fn real_path(&self, path: &str) -> Option<String> {
        let rest = path.strip_prefix("/work/app/node_modules/kit/");
        Some(rest.map_or_else(|| path.to_owned(), |rest| format!("/kit/{rest}")))
    }
}

/// The component reaches everything by two barrels, which the configuration
/// beside it or around it covers while its own does not name them. A program has
/// one set of options, so those of the component decide for every file that is
/// reached from it. Only a project its configuration refers to keeps its own.
#[test]
fn a_component_leads_through_the_configuration_of_its_program() {
    const COVERS_ALL: &str = r#"{ "compilerOptions": { "paths": { "@/*": ["./wrong/*"] } } }"#;
    const BARREL: &str =
        "export { default as Body } from '@/Body.vue'\nexport { default as Part } from './Part.vue'\n";
    const PART: &str = "<script setup lang=\"ts\">\nimport type { Dep } from 'dep'\nimport type { Leaf } from '@/leaf'\ndefineProps<Leaf & Dep>()\n</script>\n<template><p /></template>\n";
    const LEAF: &str = "import type { Next } from '@/next'\nexport interface Leaf extends Next { leaf?: string }\n";
    const NEXT: &str = "export interface Next { next?: string }\n";
    const GIVEN: &str = "export interface Given { given?: string }\n";
    const BODY: &str = "<template><p /></template>\n";
    let files = Files::new([
        (
            "app/tsconfig.json",
            r#"{ "files": ["A.vue", "deep/B.vue"], "references": [{ "path": "../ref" }], "compilerOptions": { "paths": { "@/*": ["./right/*"] } } }"#,
        ),
        (
            "app/deep/tsconfig.json",
            r#"{ "files": ["Other.vue"], "compilerOptions": { "paths": { "@/*": ["./wrong/*"] } } }"#,
        ),
        (
            "app/deep/Other.vue",
            "<script setup>\nimport './barrel'\nimport '../../lib/barrel'\n</script>",
        ),
        ("tsconfig.json", COVERS_ALL),
        ("lib/tsconfig.json", COVERS_ALL),
        ("ref/tsconfig.json", COVERS_ALL),
        ("lib/barrel.ts", BARREL),
        ("lib/Part.vue", PART),
        ("app/deep/barrel.ts", BARREL),
        ("app/deep/Part.vue", PART),
        ("ref/Part.vue", PART),
        (
            "node_modules/dep/index.d.ts",
            "import type { Given } from '@/given'\nexport interface Dep extends Given { dep?: string }\n",
        ),
        ("app/right/Body.vue", BODY),
        ("app/right/leaf.ts", LEAF),
        ("app/right/next.ts", NEXT),
        ("app/right/given.ts", GIVEN),
        ("app/deep/wrong/Body.vue", BODY),
        ("app/deep/wrong/leaf.ts", LEAF),
        ("app/deep/wrong/next.ts", NEXT),
        ("app/deep/wrong/given.ts", GIVEN),
        ("lib/wrong/Body.vue", BODY),
        ("lib/wrong/leaf.ts", LEAF),
        ("lib/wrong/next.ts", NEXT),
        ("wrong/Body.vue", BODY),
        ("wrong/leaf.ts", LEAF),
        ("wrong/next.ts", NEXT),
        ("wrong/given.ts", GIVEN),
        ("ref/wrong/leaf.ts", LEAF),
        ("ref/wrong/next.ts", NEXT),
    ]);
    // The directory of `@`: for the component, and behind the reference.
    let programs = [
        ("app/A.vue", "..", "./deep", "app/right"),
        ("app/deep/B.vue", "../..", ".", "app/right"),
        ("app/deep/Other.vue", "../..", ".", "app/deep/wrong"),
    ];
    let mut wrong = Vec::new();
    for (path, up, near, program) in programs {
        let source = format!(
            r#"<script setup lang="ts">
import {{ Body as FarBody, Part as FarPart }} from '{up}/lib/barrel'
import {{ Body, Part }} from '{near}/barrel'
import RefPart from '{up}/ref/Part.vue'
</script>
<template>
  <FarBody />
  <FarPart leaf="far" next="far" dep="far" given="far" />
  <Body />
  <Part leaf="near" next="near" dep="near" given="near" />
  <RefPart leaf="ref" next="ref" />
</template>
"#
        );
        let input = ComponentInput::new(path, &source);
        let behind = if program == "app/right" {
            "ref/wrong"
        } else {
            program
        };
        for (spot, expected) in [
            ("<|FarBody", format!("{program}/Body.vue")),
            ("<|FarPart", "lib/Part.vue".to_owned()),
            ("|leaf=\"far", format!("{program}/leaf.ts")),
            ("|next=\"far", format!("{program}/next.ts")),
            ("|dep=\"far", "node_modules/dep/index.d.ts".to_owned()),
            ("|given=\"far", format!("{program}/given.ts")),
            ("<|Body", format!("{program}/Body.vue")),
            ("|leaf=\"near", format!("{program}/leaf.ts")),
            ("|next=\"near", format!("{program}/next.ts")),
            ("|given=\"near", format!("{program}/given.ts")),
            ("|leaf=\"ref", format!("{behind}/leaf.ts")),
            ("|next=\"ref", format!("{behind}/next.ts")),
        ] {
            let at = offset(&source, spot);
            let found = navigate(&input, at, files.clone(), &NavigateOptions::new());
            let found = found.expect("an answer");
            let places = found.targets.iter().map(|target| {
                let place = target.location.original();
                place.expect("an original place").path.as_str()
            });
            let places: Vec<_> = places.filter(|place| *place != path).collect();
            if places != [expected.as_str()] {
                wrong.push(format!("{path} {spot}: {places:?}, not {expected}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_component_outside_the_root_is_read_where_it_is_stored() {
    let source = "<script setup>\nimport Button from 'kit/Button.vue'\n</script>\n<template><Button label=\"x\" /></template>\n";
    let input = ComponentInput::new("/work/app/App.vue", source).with_root("/work/app");
    let at = offset(source, "|label");
    let found = navigate(&input, at, Linked, &NavigateOptions::new()).expect("a navigation");
    let places: Vec<_> = found
        .targets
        .iter()
        .filter_map(|target| target.location.original())
        .map(|at| (at.path.as_str(), at.range.start))
        .collect();
    assert_eq!(places, [("/kit/Button.vue", 28)]);
    assert!(matches!(found.targets[0].location, Location::Original(_)));
}

#[test]
fn a_component_outside_the_root_leads_through_the_configuration_of_the_program() {
    let source = "<script setup>\nimport Typed from 'kit/Typed.vue'\n</script>\n<template><Typed size=\"x\" /></template>\n";
    let input = ComponentInput::new("/work/app/App.vue", source).with_root("/work/app");
    let at = offset(source, "|size");
    let found = navigate(&input, at, Linked, &NavigateOptions::new()).expect("a navigation");
    let places = found.targets.iter().map(|target| &target.location);
    let places: Vec<_> = places.filter_map(Location::original).collect();
    let places: Vec<_> = places.iter().map(|at| at.path.as_str()).collect();
    assert_eq!(places, ["/work/app/right/shape.ts"]);
}
