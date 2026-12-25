//! Unit tests for the authored roles module.

use super::checking_module_tests::artifact;
use crate::code_transform::MappingSpan;
use crate::framework_common::vue_projection_backend::{AuthoredRoles, VueProjectionBackend};

const SOURCE: &str = r#"<script setup lang="ts" generic="Item">
const shown = true
</script>
<template>
  <Card :foo-bar="value" title="plain" @pick-one="choose" v-slot:header="{ row }">
    {{ message }}
  </Card>
  <component :is="current" />
  <slot :name="outlet" :count="total" />
  <input v-if="visible" v-model="typed" v-focus="target">
  loose text
</template>
<style>p { color: v-bind(tint) }</style>
"#;

fn roles() -> AuthoredRoles {
    VueProjectionBackend
        .authored_roles(SOURCE, &artifact(SOURCE))
        .expect("the parse is this backend's")
}

/// The only occurrence of `text`.
fn span(text: &str) -> MappingSpan {
    let mut found = SOURCE.match_indices(text);
    let (start, _) = found.next().expect("the text is in the source");
    assert_eq!(found.next(), None, "`{text}` is ambiguous");
    MappingSpan {
        start: start as u32,
        end: (start + text.len()) as u32,
    }
}

#[test]
fn every_authored_construct_has_the_role_it_is_written_as() {
    let roles = roles();
    let expected = [
        ("Item", "Script"),
        ("shown = true", "Script"),
        ("message", "TemplateExpression"),
        ("Card :", "none"),
        ("foo-bar", "PropBinding"),
        ("value", "PropBinding"),
        ("plain", "PropBinding"),
        ("pick-one", "EventHandler"),
        ("choose", "EventHandler"),
        ("header", "Slot"),
        ("{ row }", "Slot"),
        ("component", "ComponentTag"),
        ("current", "ComponentTag"),
        ("outlet", "Slot"),
        ("total", "PropBinding"),
        ("input", "ElementTag"),
        ("visible", "Directive"),
        ("typed", "Directive"),
        ("target", "Directive"),
        ("tint", "none"),
        ("loose text", "none"),
        ("value\" title", "none"),
    ];
    let actual = expected.map(|(text, _)| {
        let role = roles.role_of(span(text));
        (
            text,
            role.map_or("none".to_owned(), |role| format!("{role:?}")),
        )
    });
    assert_eq!(
        actual.each_ref().map(|(text, role)| (*text, role.as_str())),
        expected
    );
}

#[test]
fn a_token_is_found_only_where_it_begins() {
    let roles = roles();
    for text in ["foo-bar", "pick-one", "value", "input"] {
        let token = span(text);
        assert_eq!(
            roles
                .token_at(token.start)
                .map(|token| &SOURCE[token.start as usize..token.end as usize]),
            Some(text),
            "at `{text}`"
        );
        assert_eq!(roles.token_at(token.start + 1), None, "inside `{text}`");
    }
    assert_eq!(roles.token_at(span("loose text").start), None);
}
