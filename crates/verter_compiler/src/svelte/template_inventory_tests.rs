//! Unit tests for the markup inventory.

use super::{
    SvelteTemplateInventory, SvelteUnsupportedKind, SvelteUsageKind, SVELTE_UNREADABLE_EXPRESSION,
    SVELTE_UNSUPPORTED_CONSTRUCT,
};
use crate::compile::{RawIdentifierAccess, RawTemplateDeclarationKind};
use crate::svelte::parser::parse_svelte;

fn read(source: &str) -> SvelteTemplateInventory {
    SvelteTemplateInventory::read(&parse_svelte(source), source)
}

/// `name access` for a reference the markup does not declare itself, with
/// ` <- kind` appended for one it does. Each span is checked to hold the name.
fn references(source: &str) -> Vec<String> {
    let found = read(source);
    assert!(!found.incomplete, "`{source}` is read whole");
    found
        .references
        .iter()
        .map(|reference| {
            assert_eq!(reference.span.slice(source), reference.name);
            let access = match reference.access {
                RawIdentifierAccess::Read => "read",
                RawIdentifierAccess::Write => "write",
                RawIdentifierAccess::Call => "call",
                RawIdentifierAccess::Type => "type",
            };
            let declared = match &reference.declaration {
                None => "",
                Some(declaration) => {
                    assert_eq!(declaration.span.slice(source), reference.name);
                    match declaration.kind {
                        RawTemplateDeclarationKind::ForAlias => " <- each",
                        RawTemplateDeclarationKind::SlotParameter => " <- parameter",
                        RawTemplateDeclarationKind::Markup => " <- markup",
                        RawTemplateDeclarationKind::ExpressionLocal => " <- local",
                    }
                }
            };
            format!("{} {access}{declared}", reference.name)
        })
        .collect()
}

#[test]
fn names_are_read_in_the_scope_svelte_gives_them() {
    let cases: &[(&str, &[&str])] = &[
        ("<p title={ tip }>{ text }</p>", &["tip read", "text read"]),
        (
            "<p title=\"a {b} c\">{count + 1}</p>",
            &["b read", "count read"],
        ),
        (
            "<button onclick={() => save(n)}>x</button>",
            &["save call", "n read"],
        ),
        (
            "{#each rows as { id, label }, i (id)}{label}{i}{other}{/each}{label}",
            &[
                "rows read",
                "id read <- each",
                "label read <- each",
                "i read <- each",
                "other read",
                "label read",
            ],
        ),
        (
            "{#snippet row(item, { size } = base)}{item}{size}{/snippet}{@render row(first)}",
            &[
                "base read",
                "item read <- parameter",
                "size read <- parameter",
                "row call <- markup",
                "first read",
            ],
        ),
        (
            "{#await load()}{wait}{:then value}{value}{:catch problem}{problem}{value}{/await}",
            &[
                "load call",
                "wait read",
                "value read <- markup",
                "problem read <- markup",
                "value read",
            ],
        ),
        (
            "{#if on}{total}{@const total = price * 2}{:else if off}{total}{/if}",
            &[
                "on read",
                "total read <- markup",
                "price read",
                "off read",
                "total read",
            ],
        ),
        (
            "<List let:item let:index={at}>{item}{at}{index}</List>{item}",
            &[
                "item read <- parameter",
                "at read <- parameter",
                "index read",
                "item read",
            ],
        ),
        (
            "<input bind:value bind:checked={form.on}>",
            &["value write", "form read"],
        ),
        (
            "<p class:active class:wide={w} style:color use:kit.tip={text} transition:fade></p>",
            &[
                "active read",
                "w read",
                "color read",
                "kit read",
                "text read",
                "fade read",
            ],
        ),
        (
            "<p {...rest} {@attach pin}>{@html body}</p>",
            &["rest read", "pin read", "body read"],
        ),
        ("<A on:click={pick} on:close />", &["pick read"]),
    ];
    for (source, expected) in cases {
        assert_eq!(references(source), *expected, "{source}");
    }
}

#[test]
fn a_usage_lists_what_it_hands_over() {
    let source = r#"<Card.Item title="Hi" {size} count={n} bind:open={shown} onpick={pick} on:close|once={shut} {...rest}>
  {#snippet head(row)}{row}{/snippet}
  <b slot="foot">f</b>
  text <i>{n}</i>
</Card.Item>
{#each tabs as Tab}<Tab />{/each}
<svelte:component this={current} />
{#if deep}<svelte:self depth={1} />{/if}"#;
    let found = read(source);
    assert!(!found.incomplete);
    let kinds: Vec<_> = found
        .usages
        .iter()
        .map(|usage| {
            assert_eq!(usage.name_span.slice(source), usage.name);
            let alias = usage.declaration.as_ref().map(|found| found.kind);
            (usage.name.as_str(), usage.kind, alias)
        })
        .collect();
    assert_eq!(
        kinds,
        [
            ("Card.Item", SvelteUsageKind::Component, None),
            (
                "Tab",
                SvelteUsageKind::Component,
                Some(RawTemplateDeclarationKind::ForAlias)
            ),
            ("svelte:component", SvelteUsageKind::Dynamic, None),
            ("svelte:self", SvelteUsageKind::SelfReference, None),
        ]
    );
    let card = &found.usages[0];
    assert!(card.span.slice(source).ends_with("</Card.Item>"));
    let closing = card.closing_name_span.expect("a closing tag");
    assert_eq!(closing.slice(source), "Card.Item");
    assert!(closing.start > card.name_span.end);
    assert_eq!(found.usages[1].closing_name_span, None);
    let props: Vec<_> = card
        .props
        .iter()
        .map(|prop| {
            assert_eq!(prop.name_span.slice(source), prop.name);
            let value = prop.value_span.map(|span| span.slice(source));
            (prop.name.as_str(), value, prop.bound)
        })
        .collect();
    assert_eq!(
        props,
        [
            ("title", Some("Hi"), false),
            ("size", Some("size"), true),
            ("count", Some("n"), true),
            ("open", Some("shown"), true),
            ("onpick", Some("pick"), true),
        ]
    );
    assert_eq!(card.events.len(), 1);
    assert_eq!(card.events[0].name_span.slice(source), "close");
    assert_eq!(card.events[0].modifiers, ["once"]);
    let contents: Vec<_> = card
        .contents
        .iter()
        .map(|content| {
            (
                content.name.as_str(),
                content.name_span.map(|span| span.slice(source)),
                content.shorthand,
                content.content_span.slice(source),
            )
        })
        .collect();
    assert_eq!(
        contents,
        [
            // A snippet is a local of the content too.
            ("head", Some("head"), true, "{row}"),
            ("foot", Some("foot"), false, "<b slot=\"foot\">f</b>"),
            ("default", None, false, "text <i>{n}</i>"),
        ]
    );
    let directives: Vec<_> = card
        .directives
        .iter()
        .map(|directive| {
            let value = directive.value_span.map(|span| span.slice(source));
            (
                directive.name.as_str(),
                directive.argument.as_deref(),
                value,
            )
        })
        .collect();
    assert_eq!(
        directives,
        [
            ("bind", Some("open"), Some("shown")),
            ("spread", None, Some("rest")),
        ]
    );
}

#[test]
fn a_snippet_names_a_property_only_right_inside_a_component() {
    for (source, shorthand) in [
        (
            "<Card>{#snippet head()}{/snippet}{@render head()}</Card>",
            true,
        ),
        ("<p>{#snippet head()}{/snippet}{@render head()}</p>", false),
        (
            "<Card>{#if on}{#snippet head()}{/snippet}{@render head()}{/if}</Card>",
            false,
        ),
        ("{#snippet head()}{/snippet}{@render head()}", false),
    ] {
        let found = read(source);
        let declaration = found
            .references
            .iter()
            .find(|reference| reference.name == "head")
            .and_then(|reference| reference.declaration.as_ref());
        let declaration = declaration.expect(source);
        assert_eq!(declaration.shorthand, shorthand, "{source}");
    }
}

#[test]
fn an_unknown_construct_leaves_the_inventory_incomplete() {
    let cases = [
        (
            "<svelte:wat a={b}>x</svelte:wat>",
            SvelteUnsupportedKind::Element,
            "<svelte:wat a={b}>",
        ),
        (
            "{#wat a}{b}{/wat}",
            SvelteUnsupportedKind::Block,
            "{#wat a}",
        ),
        ("{@wat a}", SvelteUnsupportedKind::Tag, "{@wat a}"),
        (
            "<p wat:x={a}></p>",
            SvelteUnsupportedKind::Directive,
            "wat:x={a}",
        ),
    ];
    for (source, kind, text) in cases {
        let found = read(source);
        assert!(found.incomplete, "{source}");
        let unsupported: Vec<_> = found
            .unsupported
            .iter()
            .map(|markup| (markup.kind, markup.span.slice(source)))
            .collect();
        assert_eq!(unsupported, [(kind, text)], "{source}");
        let problems = found.problems(source);
        assert_eq!(problems.len(), 1, "{source}");
        assert_eq!(problems[0].code, SVELTE_UNSUPPORTED_CONSTRUCT);
        assert_eq!(problems[0].span.slice(source), text);
        assert!(problems[0].message.contains("wat"), "{source}");
    }
    let broken = read("<p>{a +}</p>");
    assert!(broken.incomplete);
    let problems = broken.problems("<p>{a +}</p>");
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].code, SVELTE_UNREADABLE_EXPRESSION);
    assert_eq!(problems[0].span.slice("<p>{a +}</p>"), "a +");
}
