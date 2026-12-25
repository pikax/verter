//! Unit tests for the projection of one component outside a project.

use super::project_svelte_standalone;
use crate::code_transform::MappingSpan;

const SOURCE: &str = r#"<script lang="ts">
  let { size }: { size: number } = $props()
</script>
<Card title={heading} on:close={shut} let:entry bind:open={shown}>
  {size}
  <button onclick={press} use:tip>go</button>
</Card>
{#each rows as line}<slot name="cell" />{/each}
"#;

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
    let roles = project_svelte_standalone(SOURCE).roles;
    let expected = [
        ("size: number", "Script"),
        ("heading", "PropBinding"),
        ("title", "PropBinding"),
        ("close", "EventHandler"),
        ("shut", "EventHandler"),
        ("entry", "Slot"),
        ("shown", "PropBinding"),
        ("press", "EventHandler"),
        ("tip", "Directive"),
        ("rows", "Directive"),
        ("line", "Directive"),
        ("cell", "Slot"),
    ];
    for (text, role) in expected {
        let found = roles
            .role_of(span(text))
            .map_or_else(|| "none".to_string(), |role| format!("{role:?}"));
        assert_eq!(found, role, "{text}");
    }
}

#[test]
fn the_text_is_the_one_the_editor_checks() {
    let alone = project_svelte_standalone(SOURCE);
    let parsed = crate::svelte::parser::parse_svelte(SOURCE);
    let editor =
        crate::svelte::ide::project_svelte_ide(SOURCE, &parsed, Some("Panel.svelte"), true);
    assert_eq!(alone.code, editor.code);
    assert!(!alone.is_jsx);
    assert!(alone.parse_diagnostics.is_empty() && alone.diagnostics.is_empty());
}

#[test]
fn an_unknown_construct_is_reported_once_where_it_stands() {
    let source = "{#wat a}x{/wat}<p wat:x={a}></p>{@wat a}<svelte:wat />";
    let reported: Vec<_> = project_svelte_standalone(source)
        .diagnostics
        .iter()
        .map(|known| (known.code, known.span.slice(source).to_owned()))
        .collect();
    let expected = ["{#wat a}", "wat:x={a}", "{@wat a}", "<svelte:wat />"]
        .map(|text| ("svelte-unsupported-construct", text.to_owned()));
    assert_eq!(reported, expected);
}
