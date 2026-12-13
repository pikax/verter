//! Unit tests for the projection of one component outside a project.

use oxc_allocator::Allocator;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use verter_parser::oxc_parse::{leased_program_walk, Parser};

use super::project_svelte_standalone;
use crate::code_transform::{MappingSpan, ProjectedClass};
use crate::ide::constructs::{ConstructKind, StandsFor};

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

/// Each name the generated code of `source` declares outside the author's
/// text, with what the projection says it stands for.
fn synthesized_declarations(source: &str) -> Vec<(String, StandsFor)> {
    let made = project_svelte_standalone(source);
    let kind = if made.is_jsx {
        SourceType::jsx()
    } else {
        SourceType::tsx()
    };
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, &made.code, kind).parse();
    assert!(parsed.diagnostics.is_empty(), "{}", made.code);
    let built = leased_program_walk(&parsed.program, || {
        SemanticBuilder::new().build(&parsed.program)
    })
    .expect("the generated code is walked");
    let scoping = built.semantic.scoping();
    let mut declared = Vec::new();
    for symbol in scoping.symbol_ids() {
        let again = scoping.symbol_redeclarations(symbol);
        let spans = std::iter::once(scoping.symbol_span(symbol))
            .chain(again.iter().map(|declaration| declaration.span));
        for span in spans {
            let name = MappingSpan {
                start: span.start,
                end: span.end,
            };
            let region = made.mapping.projected_at(name.start).expect("in the code");
            if region.class == ProjectedClass::Synthesized {
                declared.push((
                    scoping.symbol_name(symbol).to_owned(),
                    made.constructs.of(name),
                ));
            }
        }
    }
    declared
}

/// Every construct whose projection declares a name.
const DECLARING: &str = r#"
{#snippet row(line, mark = $count)}{line}{mark}{/snippet}
{#snippet plain()}x{/snippet}
{#if depth}
  {@const twice = $count * 2}{@const once = depth}{twice}{once}
  <svelte:self depth={depth - 1} />
{/if}
<svelte:component this={Chosen} />
<Field label={(copied) => copied} data-id="1" {...rest} />
<Card let:entry bind:open>{#snippet title(text = $count)}{text}{/snippet}</Card>
<p onclick={(event) => event}>{#snippet inner()}y{/snippet}{@render inner()}</p>
{#each rows as { id }, at (id)}{id}{at}{:else}none{/each}
{#await load}wait{:then value}{value}{:catch problem}{problem}{/await}
"#;

#[test]
fn every_synthesized_declaration_says_what_it_stands_for() {
    for script in [
        "<script lang=\"ts\">let { depth }: { depth: number } = $props()</script>",
        "<script>let { depth } = $props()</script>",
    ] {
        let source = format!("{script}{DECLARING}");
        let declared = synthesized_declarations(&source);
        let unknown: Vec<_> = declared
            .iter()
            .filter(|(_, stands_for)| *stands_for == StandsFor::Unknown)
            .collect();
        assert!(unknown.is_empty(), "{unknown:?}");

        for (name, kind, written) in [
            (
                "copied",
                ConstructKind::TemplateExpression,
                "(copied) => copied",
            ),
            (
                "mark",
                ConstructKind::TemplateExpression,
                "line, mark = $count",
            ),
            ("text", ConstructKind::TemplateExpression, "text = $count"),
            (
                "twice",
                ConstructKind::TemplateExpression,
                "twice = $count * 2",
            ),
            ("__verter_self", ConstructKind::Component, source.as_str()),
            ("__VerterPublicComponent", ConstructKind::Component, &source),
        ] {
            let told: Vec<_> = declared
                .iter()
                .filter(|(declared, _)| declared == name)
                .map(|(_, stands_for)| match stands_for {
                    StandsFor::Construct(construct) => (
                        construct.kind,
                        &source[construct.range.start as usize..construct.range.end as usize],
                    ),
                    other => panic!("{name}: {other:?}"),
                })
                .collect();
            assert_eq!(told, [(kind, written)], "{name}");
        }
    }
}
