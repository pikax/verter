use super::*;
use crate::compile::template_data::RawTemplateData;
use oxc_allocator::Allocator;

fn extract(source: &str) -> RawTemplateData {
    let alloc = Allocator::new();
    let options = crate::compile::legacy_test_support::CodegenOptions {
        filename: Some("Test.vue".to_string()),
        ..Default::default()
    };
    let verter_opts = crate::compile::legacy_test_support::VerterCompileOptions {
        extract_template_data: true,
        ..Default::default()
    };
    crate::compile::legacy_test_support::compile(
        source,
        &options,
        &verter_opts,
        &crate::compile::VueMacroSemanticInput::Unavailable,
        &alloc,
    )
    .template_data
    .expect("template data was requested")
}

/// One line per reference: `name access`, then where its declaration starts,
/// counted in whole-word occurrences of the name (`#0` is the first).
/// The authored text at every span is checked on the way.
fn lines(source: &str) -> Vec<String> {
    let nth = |name: &str, start: u32| {
        let word = |byte: Option<&u8>| byte.is_some_and(u8::is_ascii_alphanumeric);
        let bytes = source.as_bytes();
        source
            .match_indices(name)
            .filter(|(at, _)| {
                !word(at.checked_sub(1).and_then(|before| bytes.get(before)))
                    && !word(bytes.get(at + name.len()))
            })
            .position(|(at, _)| at == start as usize)
            .unwrap_or_else(|| panic!("`{name}` does not start at {start}"))
    };
    extract(source)
        .identifier_references
        .iter()
        .map(|reference| {
            let authored = reference.span.slice(source);
            assert_eq!(camelize(authored), reference.name);
            match &reference.declaration {
                None => format!("{} {:?}", reference.name, reference.access),
                Some(declaration) => {
                    assert_eq!(declaration.span.slice(source), reference.name);
                    format!(
                        "{} {:?} {:?}#{}",
                        reference.name,
                        reference.access,
                        declaration.kind,
                        nth(&reference.name, declaration.span.start)
                    )
                }
            }
        })
        .collect()
}

#[test]
fn every_reference_states_its_access_and_template_declaration() {
    let cases: &[(&str, &[&str])] = &[
        // Globals and unknown names stay in the inventory.
        (
            "{{ count + Math.max(total, 1) }}",
            &["count Read", "Math Read", "total Read"],
        ),
        (
            r#"<b @click="save" @blur="save(id); n++; [a, { b }] = pair"/>"#,
            &[
                "save Read",
                "save Call",
                "id Read",
                "n Write",
                "a Write",
                "b Write",
                "pair Read",
            ],
        ),
        // Only a bare name is assigned by `v-model`; a member path reads it.
        (
            r#"<input v-model="name"><input v-model="form.name">"#,
            &["name Write", "form Read"],
        ),
        (
            r#"<C :foo-bar :[key]="v"/>"#,
            &["fooBar Read", "key Read", "v Read"],
        ),
        // The source computes outside the aliases, the key inside them.
        (
            r#"<li v-for="(item, i) in item.list" :key="i">{{ item }}</li>"#,
            &["item Read", "i Read ForAlias#0", "item Read ForAlias#0"],
        ),
        (
            r#"<li v-for="{ id, tag: { x } } in rows">{{ id }}{{ x }}{{ tag }}</li>{{ id }}"#,
            &[
                "rows Read",
                "id Read ForAlias#0",
                "x Read ForAlias#0",
                "tag Read",
                "id Read",
            ],
        ),
        // Slot parameters reach their own defaults and the content, not the
        // directives beside them.
        (
            r#"<C :a="row" #item="{ row, size = row.size + base }">{{ row }}{{ size }}</C>"#,
            &[
                "row Read",
                "row Read SlotParameter#1",
                "base Read",
                "row Read SlotParameter#1",
                "size Read SlotParameter#0",
            ],
        ),
        // Callback parameters shadow the outer alias; hoisted functions and
        // `var`s resolve before their declaration.
        (
            r#"<li v-for="x in xs" :a="ys.map(x => x + z)"/>"#,
            &["xs Read", "ys Read", "x Read ExpressionLocal#1", "z Read"],
        ),
        (
            r#"<b @click="() => { go(); { var t = 1 } function go() { t = 2 } }"/>"#,
            &["go Call ExpressionLocal#1", "t Write ExpressionLocal#0"],
        ),
    ];
    for (template, expected) in cases {
        let source =
            format!("<script setup lang=\"ts\"></script>\n<template>{template}</template>");
        assert_eq!(lines(&source), *expected, "{template}");
    }
}

#[test]
fn type_positions_are_references_with_exact_spans() {
    // The inside of an annotation keeps parse-relative positions in the
    // retained slot tree, so a wrong base shows up as a wrong slice.
    let source = "<script setup lang=\"ts\"></script>\n<template><C #item=\"{ row }: { row: Row<typeof base> }\">{{ (row as Wide)!.id as const }}</C></template>";
    assert_eq!(
        lines(source),
        [
            "Row Type",
            "base Type",
            "row Read SlotParameter#0",
            "Wide Type"
        ]
    );
}

#[test]
fn the_inventory_covers_every_script_binding_occurrence() {
    // Two extractions read the same expressions; the narrower one must never
    // know a reference the complete one misses.
    let source = r#"<script setup>
const list = [], fmt = (v) => v, open = 1, name = '', slot = 'a', attrs = {}
</script>
<template>
  <Card v-if="open" v-bind="attrs" :title="`a${fmt(name)}`" @close="open = !open" :name>
    <template v-for="(row, i) of list.filter((r) => r.ok && open)" :key="i" #[slot]="{ cell = fmt(row) }">
      {{ fmt(cell) }} {{ { name, [slot]: row } }}
      <input v-model="name" @input="(e) => { const open = e; fmt(open) }">
    </template>
  </Card>
</template>"#;
    let data = extract(source);
    assert!(!data.has_expression_errors);
    assert!(data.binding_occurrences.len() > 12);
    for occurrence in &data.binding_occurrences {
        assert!(
            data.identifier_references
                .iter()
                .any(|reference| reference.span == occurrence.span
                    && reference.name == occurrence.name),
            "`{}` at {:?} is missing",
            occurrence.name,
            occurrence.span
        );
    }
}

/// Whoever renames `count` in `:count` or `{ count }` also renames what it is
/// given to, so those places are told apart from a name standing alone.
#[test]
fn a_name_that_also_names_a_property_is_marked() {
    let source = r#"<template>
<Row v-for="({ id, key: other }, at) in rows" :count :total="total" @click="({ x }) => use({ x, y: x })">
{{ [id, other, at] }}
<Cell v-slot="{ item, as: alias, size = item }">{{ alias + item + size }}</Cell>
<b @blur="[{ first }, { key: last }] = pairs"/>
</Row>
</template>"#;
    let references = extract(source).identifier_references;
    let mut marked: Vec<_> = references
        .iter()
        .filter(|reference| reference.shorthand)
        .map(|reference| (reference.name.as_str(), reference.span.start))
        .collect();
    let declared = references.iter().filter_map(|reference| {
        let declaration = reference
            .declaration
            .filter(|declared| declared.shorthand)?;
        Some((reference.name.as_str(), declaration.span.start))
    });
    marked.extend(declared);
    marked.sort_by_key(|(_, start)| *start);
    marked.dedup();
    let at = |text: &str, skip: usize| (source.find(text).expect(text) + skip) as u32;
    assert_eq!(
        marked,
        [
            ("id", at("({ id", 3)),
            ("count", at(":count", 1)),
            ("x", at("({ x })", 3)),
            ("x", at("({ x, y", 3)),
            ("item", at("{ item", 2)),
            ("size", at("size = item", 0)),
            ("first", at("{ first", 2)),
        ]
    );
}

/// A key of the outermost pattern is a property the slot hands over; every
/// other name only declares, whatever it is called.
#[test]
fn a_slot_parameter_tells_the_properties_it_reads_from_the_names_it_declares() {
    let source = r#"<template>
<Row v-slot="{ item, title: local, user: { local: inner, item: item2 }, size = item, 'data-id': id, [key]: at, ...rest }">{{ rest }}</Row>
<Row v-slot="{ é: ü } = {}">{{ ü }}</Row>
<Row v-slot="whole: { title: string }">{{ whole }}</Row>
<Row v-slot="[first]">{{ first }}</Row>
<Row v-slot="{ broken: ">x</Row>
<p v-for="{ title: other } in rows">{{ other }}</p>
</template>"#;
    let names = extract(source).slot_names;
    let names: Vec<_> = names
        .iter()
        .map(|name| {
            let text = &source[name.span.start as usize..name.span.end as usize];
            (text, name.property.as_deref())
        })
        .collect();
    assert_eq!(
        names,
        [
            ("item", Some("item")),
            ("title", Some("title")),
            ("local", None),
            ("user", Some("user")),
            ("inner", None),
            ("item2", None),
            ("size", Some("size")),
            ("'data-id'", Some("data-id")),
            ("id", None),
            ("at", None),
            ("rest", None),
            ("é", Some("é")),
            ("ü", None),
            ("whole", None),
            ("first", None),
        ]
    );
}
