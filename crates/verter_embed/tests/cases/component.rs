//! What one component's analysis says, read through its ranges.

use super::support::{alone, assert_lines, slice, texts, Files};
use verter_embed::{Access, BlockKind, ReferenceTarget, TemplateBindingKind, TemplateStatus};

const PANEL: &str = r#"<script setup lang="ts">
import { ref } from 'vue'
import Child from './Child.vue'
const props = withDefaults(defineProps<{ title: string; 'max-size'?: number }>(), { 'max-size': 3 })
const emit = defineEmits<{ close: [reason: string] }>()
defineSlots<{ footer(props: { total: number }): any }>()
const items = ref([{ id: 1 }])
let count = 0
function open() {}
</script>

<template>
  <h1 @click="open()">{{ title }} {{ missing }}</h1>
  <ul>
    <li v-for="(item, index) in items" :key="item.id" @click="count++">{{ index }}</li>
  </ul>
  <Child v-model="count" :label="title" class="wide" @done.once="emit('close', $event)">
    <template #row="{ cell: c }">{{ c }}</template>
  </Child>
  <slot name="footer" :total="items.length" />
</template>

<style scoped lang="scss">
.wide { color: red }
</style>

<i18n lang="json">{}</i18n>
"#;

#[test]
fn every_block_has_its_attributes_and_content() {
    let analysis = alone(PANEL);
    let kinds: Vec<_> = analysis.blocks.iter().map(|block| block.kind).collect();
    assert_eq!(
        kinds,
        [
            BlockKind::ScriptSetup,
            BlockKind::Template,
            BlockKind::Style,
            BlockKind::Custom
        ]
    );
    assert_eq!(analysis.blocks[2].lang(), Some("scss"));
    assert!(slice(PANEL, analysis.blocks[0].content_range).starts_with("\nimport { ref }"));

    let source = "<script lang=ts src='./a.ts'/><script setup generic=\"T extends 'a' | &quot;b&quot;\">let a</script><docs/>";
    let analysis = alone(source);
    assert_lines(
        &texts(source, &Files::default()).blocks(&analysis),
        r#"
        Script script ""
          lang=ts: lang = ts
          src='./a.ts': src = ./a.ts
        ScriptSetup script "let a"
          setup: setup = -
          generic="T extends 'a' | &quot;b&quot;": generic = T extends 'a' | &quot;b&quot;
        Custom docs ""
        "#,
    );
    let generic = analysis.blocks[1].attribute("generic").expect("generic");
    assert_eq!(generic.value.as_deref(), Some("T extends 'a' | \"b\""));
}

#[test]
fn a_script_setup_surface_has_types_defaults_and_declarations() {
    let files = Files::default();
    assert_lines(
        &texts(PANEL, &files).surface(&alone(PANEL)),
        r#"
        name Panel @ -
        prop title!: string @ title
        prop max-size?: number = 3 @ 'max-size'~
        event close: [reason: string] @ close
        slot footer! (total: number) @ footer
        "#,
    );
}

#[test]
fn template_identifiers_resolve_to_script_template_or_nothing() {
    let files = Files::default();
    let analysis = alone(PANEL);
    assert_eq!(analysis.template_status, TemplateStatus::Complete);
    assert_lines(
        &texts(PANEL, &files).references(&analysis),
        r#"
        open Call -> Function open @ open
        title Read -> Prop title @ title
        missing Read -> Unresolved
        items Read -> Const items @ items
        item Read -> ForAlias item on line 15
        count Write -> Let count @ count
        index Read -> ForAlias index on line 15
        count Write -> Let count @ count
        title Read -> Prop title @ title
        emit Call -> Const emit @ emit
        $event Read -> Builtin
        c Read -> SlotProp c on line 18
        items Read -> Const items @ items
        "#,
    );
}

#[test]
fn a_component_usage_lists_what_it_passes() {
    let files = Files::default();
    assert_lines(
        &texts(PANEL, &files).usages(&alone(PANEL)),
        r##"
        <Child> import Import Child @ Child from ./Child.vue = -
          prop modelValue [v-model~] bound count in v-model="count"
          prop label [label] bound title in :label="title"
          prop class [class] wide in class="wide"
          event update:modelValue [v-model~] [] - in v-model="count"
          event done [done] ["once"] emit('close', $event) in @done.once="emit('close', $event)"
          slot row [row] #row="{ cell: c }" content "{{ c }}"
          v-model - [] count in v-model="count"
        "##,
    );
}

/// `v-model` on a component is a prop and the listener for its update, and its
/// modifiers are a prop of their own. Each is where the author wrote its name,
/// or at the directive's own name.
#[test]
fn v_model_on_a_component_passes_a_prop_and_listens_for_its_update() {
    let source = r#"<script setup>
import Child from './Child.vue'
let a, b, c, d, e
</script>
<template>
  <Child v-model.trim="a" v-model:title="b" v-model:max-size.lazy.trim="c" v-model:[d].number="e" v-model:none.lazy />
  <Child v-model:modelValue.trim="a" v-model:model.lazy="b" />
  <Child v-model:model-value.trim="a" />
  <input v-model="a">
</template>
"#;
    let files = Files::default();
    assert_lines(
        &texts(source, &files).usages(&alone(source)),
        r#"
        <Child> import Import Child @ Child from ./Child.vue = -
          prop modelModifiers [trim~] bound - in v-model.trim="a"
          prop modelValue [v-model~] bound a in v-model.trim="a"
          prop title [title~] bound b in v-model:title="b"
          prop max-sizeModifiers [lazy.trim~] bound - in v-model:max-size.lazy.trim="c"
          prop max-size [max-size~] bound c in v-model:max-size.lazy.trim="c"
          prop - [number~] bound - in v-model:[d].number="e"
          prop - [[d]~] bound e in v-model:[d].number="e"
          event update:modelValue [v-model~] [] - in v-model.trim="a"
          event update:title [title~] [] - in v-model:title="b"
          event update:maxSize [max-size~] [] - in v-model:max-size.lazy.trim="c"
          event - [[d]~] [] - in v-model:[d].number="e"
          v-model - ["trim"] a in v-model.trim="a"
          v-model title [] b in v-model:title="b"
          v-model max-size ["lazy", "trim"] c in v-model:max-size.lazy.trim="c"
          v-model [d] ["number"] e in v-model:[d].number="e"
          v-model none ["lazy"] - in v-model:none.lazy
        <Child> import Import Child @ Child from ./Child.vue = -
          prop modelModifiers [trim~] bound - in v-model:modelValue.trim="a"
          prop modelValue [modelValue~] bound a in v-model:modelValue.trim="a"
          prop modelModifiers$ [lazy~] bound - in v-model:model.lazy="b"
          prop model [model~] bound b in v-model:model.lazy="b"
          event update:modelValue [modelValue~] [] - in v-model:modelValue.trim="a"
          event update:model [model~] [] - in v-model:model.lazy="b"
          v-model modelValue ["trim"] a in v-model:modelValue.trim="a"
          v-model model ["lazy"] b in v-model:model.lazy="b"
        <Child> import Import Child @ Child from ./Child.vue = -
          prop modelModifiers [trim~] bound - in v-model:model-value.trim="a"
          prop model-value [model-value~] bound a in v-model:model-value.trim="a"
          event update:modelValue [model-value~] [] - in v-model:model-value.trim="a"
          v-model model-value ["trim"] a in v-model:model-value.trim="a"
        "#,
    );
}

/// The same component behind a byte order mark, with multibyte characters
/// before every part and Windows line endings, has the same facts at ranges
/// that name the same text.
#[test]
fn ranges_name_the_same_text_after_multibyte_characters_and_crlf() {
    let files = Files::default();
    let moved = format!(
        "\u{feff}<!-- größe 日本 👩‍💻 -->\n{}",
        PANEL
            .replace("<h1", "<p>ü👩‍💻 {{ 'é' }}</p><h1")
            .replace("let count", "/* 𝒳é */ let count")
    )
    .replace('\n', "\r\n");
    let (plain, other) = (alone(PANEL), alone(&moved));
    let (plain_texts, other_texts) = (texts(PANEL, &files), texts(&moved, &files));

    assert_lines(
        &other_texts.surface(&other),
        &plain_texts.surface(&plain).join("\n"),
    );
    assert_lines(
        &other_texts.usages(&other),
        &plain_texts.usages(&plain).join("\n"),
    );
    // The added first line moves the declarations' lines by one.
    let expected = plain_texts
        .references(&plain)
        .join("\n")
        .replace("line 18", "line 19")
        .replace("line 15", "line 16");
    assert_lines(&other_texts.references(&other), &expected);
    assert!(other.diagnostics.is_empty(), "{:?}", other.diagnostics);
    assert!(slice(&moved, other.blocks[3].content_range) == "{}");
}

#[test]
fn every_declaration_style_yields_a_surface() {
    for (source, expected) in [
        (
            "<script setup>\ndefineOptions({ name: 'Nice' })\ndefineProps({ a: String, b: { type: [Number, Boolean], required: true }, c: { default: 1 } })\ndefineEmits(['x', 'y'])\ndefineExpose({ focus, z: 1 })\nfunction focus() {}\n</script>",
            r#"
        name Nice @ 'Nice'~
        prop a?: String @ a
        prop b!: [Number, Boolean] @ b
        prop c?: - = 1 @ c
        event x: - @ 'x'~
        event y: - @ 'y'~
        exposed focus: - @ focus~
        exposed z: - @ z
        "#,
        ),
        (
            "<script setup lang='ts' generic=\"T extends string = 'a', U = T\">\ninterface P { v: T; w?: U }\nconst { v, w = 'q' } = defineProps<P>()\nconst size = defineModel<number>('size', { default: 2 })\nconst m = defineModel({ type: String, required: true })\nconst emit = defineEmits<{ (e: 'go', at: number): void }>()\n</script>",
            r#"
        name Panel @ -
        prop v!: T @ v
        prop w?: U = 'q' @ w
        prop size?: number = 2 @ defineModel<number>('size', { default: 2 })~
        prop modelValue!: String @ defineModel({ type: String, required: true })~
        event go: [at: number] @ 'go'~
        event update:size: - @ defineModel<number>('size', { default: 2 })~
        event update:modelValue: - @ defineModel({ type: String, required: true })~
        model size?: number = 2 @ defineModel<number>('size', { default: 2 })~
        model modelValue!: String @ defineModel({ type: String, required: true })~
        generic T: string = 'a' @ T
        generic U: - = T @ U
        "#,
        ),
        (
            "<script>\nexport default { name: 'old-one', props: { a: { type: String, default: 'k' }, b: Number }, emits: ['up'], expose: ['reset'], methods: { reset() {} } }\n</script>\n<template><slot :row='a'>-</slot></template>",
            r#"
        name old-one @ 'old-one'~
        prop a?: String = 'k' @ a
        prop b?: Number @ b
        event up: - @ 'up'~
        slot default? (row: -) @ <slot :row='a'>-</slot>~
        exposed reset: - @ 'reset'~
        "#,
        ),
        (
            "<template><p/></template>",
            "
        name Panel @ -
        ",
        ),
    ] {
        let analysis = alone(source);
        let files = Files::default();
        assert_lines(&texts(source, &files).surface(&analysis), expected);
        assert!(analysis.surface.complete, "{source}");
        assert!(analysis.diagnostics.is_empty(), "{:?}", analysis.diagnostics);
    }
}

#[test]
fn options_api_members_are_bindings_of_their_kind() {
    let source = "<script>\nimport Item from './Item.vue'\nexport default { components: { Item, 'my-row': Item }, props: ['p'], inject: ['i'], data() { return { d: 1 } }, computed: { c() { return 1 } }, methods: { m() {} }, setup() { const s = 1; return { s, t: 2 } } }\n</script>\n<template><Item/><my-row/><Other/><Panel/><KeepAlive/><component :is='c'/>{{ p }}{{ i }}{{ d }}{{ m() }}{{ s }}{{ t }}{{ $emit }}{{ Math }}{{ window }}</template>";
    let analysis = alone(source);
    let files = Files::default();
    assert_lines(
        &texts(source, &files).references(&analysis),
        r#"
        c Read -> Computed c @ c
        p Read -> Prop p @ 'p'~
        i Read -> Inject i @ 'i'~
        d Read -> Data d @ d
        m Call -> Method m @ m
        s Read -> Setup s @ s~
        t Read -> Setup t @ t
        $emit Read -> Builtin
        Math Read -> Builtin
        window Read -> Unresolved
        "#,
    );
    assert_lines(
        &texts(source, &files).usages(&analysis),
        r#"
        <Item> registered Item @ Item~ from ./Item.vue = -
        <my-row> registered my-row @ 'my-row'~ from ./Item.vue = -
        <Other> Unresolved
        <Panel> SelfReference
        <KeepAlive> Builtin
        <component> Dynamic
          prop is [is] bound c in :is='c'
        "#,
    );
}

/// Expressions a plain text search would get wrong.
#[test]
fn references_follow_scopes_types_shorthands_and_character_references() {
    let source = r#"<script setup lang="ts">
enum Tone { Loud }
interface Row { id: number }
const itemId = 1, row = {} as unknown, rows = [], f = 1, g = 2
</script>
<template>
  <p :item-id :title="f &amp;&amp; g" :class="{ row, f: g }">{{ (row as Row).id }} {{ Tone.Loud }}</p>
  <p v-for="row in rows" @click="(e) => (f = e.row)">{{ rows.map((g) => g + row) }}</p>
  {{ deep }}{{ nested }}{{ helper() }}{{ Kind }}{{ renamed }}
</template>
<script lang="ts">
export const { deep, list: [nested = 1] } = {} as any
export async function helper() {}
export class Kind {}
export { deep as renamed }
</script>
"#;
    let files = Files::default();
    let analysis = alone(source);
    assert_lines(
        &texts(source, &files).references(&analysis),
        r#"
        itemId (written item-id~) Read -> Const itemId @ itemId
        f Read -> Const f @ f
        g Read -> Const g @ g
        row (written row~) Read -> Const row @ row
        g Read -> Const g @ g
        row Read -> Const row @ row
        Row Type -> Type Row @ Row
        Tone Read -> Enum Tone @ Tone
        rows Read -> Const rows @ rows
        f Write -> Const f @ f
        e Read -> Local e on line 8
        rows Read -> Const rows @ rows
        g Read -> Local g on line 8
        row Read -> ForAlias row on line 8
        deep Read -> Const deep @ deep~
        nested Read -> Const nested @ nested
        helper Call -> Function helper @ helper
        Kind Read -> Class Kind @ Kind
        renamed Read -> Unresolved
        "#,
    );
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
}

/// A character reference is the character it names, wherever it stands in an
/// expression, and a range covers it as it is written.
#[test]
fn character_references_are_read_as_the_characters_they_name() {
    let source = r#"<script setup>
import Row from './Row.vue'
const foobar = 1, rows = [1], tone = 'a&b', café = 2, last = 3
</script>
<template>
  <p :title="foo&#98;ar" :class="{ on: rows.length &gt;= 2 }">{{ &#102;oobar + caf&eacute; }}{{ tone }}</p>
  <Row v-for="r&#111;w of rows" :key="row" :n="r&#111;w &lt;= l&#97;st" @open="t&#111;ne = 'a&amp;b'" />
  <Row v-slot="{ c&#101;ll }">{{ cell }}{{ last }}</Row>
</template>
"#;
    let files = Files::default();
    let analysis = alone(source);
    assert_eq!(analysis.template_status, TemplateStatus::Complete);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    assert_lines(
        &texts(source, &files).references(&analysis),
        r#"
        foobar (written foo&#98;ar~) Read -> Const foobar @ foobar
        rows Read -> Const rows @ rows
        foobar (written &#102;oobar~) Read -> Const foobar @ foobar
        café (written caf&eacute;~) Read -> Const café @ café
        tone Read -> Const tone @ tone
        rows Read -> Const rows @ rows
        row Read -> ForAlias r&#111;w~ on line 7
        row (written r&#111;w~) Read -> ForAlias r&#111;w~ on line 7
        last (written l&#97;st~) Read -> Const last @ last
        tone (written t&#111;ne~) Write -> Const tone @ tone
        cell Read -> SlotProp c&#101;ll~ on line 8
        last Read -> Const last @ last
        "#,
    );
    assert_lines(
        &texts(source, &files).usages(&analysis),
        r##"
        <Row> import Import Row @ Row from ./Row.vue = -
          prop key [key] bound row in :key="row"
          prop n [n] bound r&#111;w &lt;= l&#97;st in :n="r&#111;w &lt;= l&#97;st"
          event open [open] [] t&#111;ne = 'a&amp;b' in @open="t&#111;ne = 'a&amp;b'"
          v-for - [] r&#111;w of rows in v-for="r&#111;w of rows"
        <Row> import Import Row @ Row from ./Row.vue = -
          slot default v-slot="{ c&#101;ll }" content "{{ cell }}{{ last }}"
        "##,
    );
}

/// A broken part is reported where it is, and the rest is still described.
#[test]
fn mistakes_are_reported_beside_what_did_parse() {
    let files = Files::default();
    for (source, status, diagnostics, references) in [
        (
            "<script setup>const b = 1</script><template><div><p>{{ b }}</p></template>",
            TemplateStatus::Partial,
            "        Error XMissingEndTag \"<div>\"",
            "        b Read -> Const b @ b",
        ),
        (
            "<script setup>const b = 1</script><template><p :a=\"b +\">{{ b }}</p></template>",
            TemplateStatus::Partial,
            "        Warning XInvalidExpression \"\"",
            "        b Read -> Const b @ b",
        ),
        (
            "<script setup>const b = ;</script><template>{{ b }}</template>",
            TemplateStatus::Complete,
            "        Error ScriptSyntax \";\"",
            "        b Read -> Unresolved",
        ),
        (
            "<template lang=\"pug\">p {{ b }}</template>",
            TemplateStatus::Unavailable,
            "",
            "",
        ),
    ] {
        let analysis = alone(source);
        let texts = texts(source, &files);
        assert_eq!(analysis.template_status, status, "{source}");
        assert_lines(&texts.diagnostics(&analysis), diagnostics);
        assert_lines(&texts.references(&analysis), references);
    }
}

/// The names the result gives are enough to tell a loop's alias from a script
/// variable of the same name.
#[test]
fn a_loop_alias_hides_a_script_variable_only_inside_its_loop() {
    let source = "<script setup>\nconst row = 1\n</script>\n<template><i>{{ row }}</i><b v-for=\"row in 3\">{{ row }}</b></template>";
    let references = alone(source).references;
    assert_eq!(references.len(), 2);
    assert!(matches!(references[0].target, ReferenceTarget::Script(_)));
    let ReferenceTarget::Template(alias) = &references[1].target else {
        panic!("{:?}", references[1]);
    };
    assert_eq!(alias.kind, TemplateBindingKind::ForAlias);
    let declaration = alias.declaration.original().expect("written");
    assert_eq!(slice(source, declaration.range), "row");
    let used = references[1].location.original().expect("written");
    assert!(declaration.range.start < used.range.start);
    assert_eq!(references[1].access, Access::Read);
}
