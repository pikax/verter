//! Svelte components, through the same calls as Vue ones.

use super::support::{assert_lines, Files, Texts};
use verter_embed::{
    analyze, component_of_virtual_file, support, virtual_document, virtual_project, BlockKind,
    ByteRange, ComponentAnalysis, ComponentInput, ComponentLanguage, ConstructKind, NoFiles,
    ScriptKind, Severity, StandsFor, SupportLevel, TemplateStatus, VirtualDocument,
};

const PANEL: &str = r#"<script module lang="ts">
  export const LIMIT = 3
</script>

<script lang="ts">
  import type { Snippet } from 'svelte'
  import { theme } from './theme'
  import Card from './Card.svelte'
  interface Props { title: string; 'max-size'?: number; row?: Snippet<[number]> }
  let { title, 'max-size': size = 3, row }: Props = $props()
  let count = $state(0)
  let input: HTMLInputElement
  export function focus(): void { input.focus() }
</script>

<!-- 😀 -->
<h1 class:big={count > LIMIT}>{title} {missing}</h1>
{#each [1, 2] as item, index}
  <Card {title} size={item} on:done|once={() => count++} bind:open={count}>
    {#snippet head(cell)}{cell} {$theme}{/snippet}
    {item}{index}
  </Card>
{/each}
{@render row?.(size)}
<input bind:this={input}>

<style lang="scss">
  h1 { color: red }
</style>
"#;

const PROPS_BEFORE_RUNES: &str = r#"<script>
  import { createEventDispatcher } from 'svelte'
  export let title
  export let size = 3
  const dispatch = createEventDispatcher()
  $: double = size * 2
  export const reset = () => dispatch('reset')
</script>
<p on:click={reset}>{title}{double}{$$props.other}</p>
<slot name="foot" {double}>none</slot>
"#;

fn files() -> Files {
    Files::new([
        (
            "app/tsconfig.json",
            r#"{ "compilerOptions": { "module": "esnext", "moduleResolution": "bundler" } }"#,
        ),
        (
            "app/theme.ts",
            "import { writable } from 'svelte/store'\nexport const theme = writable('dark')\n",
        ),
        ("app/Card.svelte", "<script>export let title</script>\n<slot />\n"),
        (
            "app/node_modules/svelte/package.json",
            r#"{ "name": "svelte", "version": "5.56.10", "types": "./index.d.ts" }"#,
        ),
        (
            "app/node_modules/svelte/index.d.ts",
            "export interface Snippet<P extends unknown[] = []> { (this: void, ...args: P): unknown }\n\
             export declare function createEventDispatcher<E extends Record<string, any> = any>(): (type: string, detail?: any) => boolean\n",
        ),
    ])
}

fn input(source: &str) -> ComponentInput<'_> {
    ComponentInput::new("app/Panel.svelte", source).with_root("app")
}

fn analysed(source: &str) -> ComponentAnalysis {
    analyze(&input(source), files()).expect("analysis")
}

fn texts<'a>(source: &'a str, files: &'a Files) -> Texts<'a> {
    Texts {
        path: "app/Panel.svelte",
        source,
        files,
    }
}

#[test]
fn every_block_is_where_it_is_written() {
    for source in [PANEL.to_owned(), PANEL.replace('\n', "\r\n")] {
        let analysis = analysed(&source);
        let blocks: Vec<_> = analysis
            .blocks
            .iter()
            .map(|block| (block.kind, block.lang()))
            .collect();
        assert_eq!(
            blocks,
            [
                (BlockKind::ScriptModule, Some("ts")),
                (BlockKind::Script, Some("ts")),
                (BlockKind::Markup, None),
                (BlockKind::Style, Some("scss")),
            ]
        );
        let markup = analysis.blocks[2].content_range.slice(&source);
        assert!(markup.starts_with("<!-- 😀 -->") && markup.ends_with("<input bind:this={input}>"));
    }

    let source = "a<script>let b</script>{b}\n<style global>c{}</style>\n\n";
    assert_lines(
        &texts(source, &Files::default()).blocks(&analysed(source)),
        r#"
        Markup  "a"
        Script script "let b"
        Markup  "{b}"
        Style style "c{}"
          global: global = -
        "#,
    );
}

#[test]
fn a_surface_has_types_defaults_and_declarations() {
    let files = files();
    assert_lines(
        &texts(PANEL, &files).surface(&analysed(PANEL)),
        r#"
        name Panel @ -
        prop title!: string @ title
        prop max-size?: number = 3 @ 'max-size'
        prop row?: Snippet<[number]> @ row
        slot row? (arg0: -) @ row
        exposed focus: - @ focus
        "#,
    );
}

#[test]
fn a_surface_without_runes_is_read_from_its_exports() {
    let files = files();
    assert_lines(
        &texts(PROPS_BEFORE_RUNES, &files).surface(&analysed(PROPS_BEFORE_RUNES)),
        r#"
        name Panel @ -
        prop title!: - @ title
        prop size?: - = 3 @ size
        slot foot? (double: -) @ <slot name="foot" {double}>
        exposed reset: - @ reset
        "#,
    );
}

#[test]
fn markup_names_lead_to_what_declares_them() {
    let files = files();
    let analysis = analysed(PANEL);
    assert_eq!(analysis.template_status, TemplateStatus::Complete);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    assert_lines(
        &texts(PANEL, &files).references(&analysis),
        r#"
        count Read -> Let count @ count
        LIMIT Read -> Const LIMIT @ LIMIT
        title Read -> Let title @ title
        missing Read -> Unresolved
        title Read -> Let title @ title
        item Read -> ForAlias item on line 18
        count Write -> Let count @ count
        count Write -> Let count @ count
        cell Read -> SlotProp cell on line 20
        $theme Read -> Import theme @ theme
        item Read -> ForAlias item on line 18
        index Read -> ForAlias index on line 18
        row Call -> Let row @ row
        size Read -> Let size @ size
        input Write -> Let input @ input
        "#,
    );
}

#[test]
fn implicit_and_provided_names_are_told_from_unknown_ones() {
    let files = files();
    assert_lines(
        &texts(PROPS_BEFORE_RUNES, &files).references(&analysed(PROPS_BEFORE_RUNES)),
        r#"
        reset Read -> Const reset @ reset
        title Read -> Let title @ title
        double Read -> Let double @ double
        $$props Read -> Builtin
        double Read -> Let double @ double
        "#,
    );
}

#[test]
fn a_usage_lists_what_it_hands_over() {
    let files = files();
    assert_lines(
        &texts(PANEL, &files).usages(&analysed(PANEL)),
        r#"
        <Card> import Import Card @ Card from ./Card.svelte = app/Card.svelte
          prop title [title] bound title in {title}
          prop size [size] bound item in size={item}
          prop open [open] bound count in bind:open={count}
          event done [done] ["once"] () => count++ in on:done|once={() => count++}
          slot head {#snippet head(cell)}{cell} {$theme}{/snippet} content "{cell} {$theme}"
          slot default {item}{index} content "{item}{index}"
          v-bind open [] count in bind:open={count}
        "#,
    );
    let source = "<script>import * as ui from './ui'; let Shown = ui.A</script>\n\
        <ui.Card {...Shown} /><Shown let:a /><svelte:component this={Shown} /><svelte:self />\n\
        {#each [Shown] as Tab}<Tab />{/each}<Gone />\n";
    assert_lines(
        &texts(source, &files).usages(&analysed(source)),
        r#"
        <ui.Card> import Import ui @ ui from ./ui = -
          v-spread - [] Shown in {...Shown}
        <Shown> Let Shown @ Shown
          v-let a [] - in let:a
        <svelte:component> Dynamic
        <svelte:self> SelfReference
        <Tab> ForAlias Tab on line 3
        <Gone> Unresolved
        "#,
    );
}

#[test]
fn what_is_not_supported_is_reported_and_leaves_the_result_incomplete() {
    let files = files();
    for (markup, reported) in [
        ("{#wat a}{b}{/wat}", "{#wat a}"),
        ("{@wat a}", "{@wat a}"),
        ("<svelte:wat />", "<svelte:wat />"),
        ("<p wat:x={a}></p>", "wat:x={a}"),
    ] {
        let source = format!("<script>let a = 1, b = 2</script>\n{markup}<i>{{b}}</i>\n");
        let analysis = analysed(&source);
        let unsupported: Vec<_> = analysis
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == "svelte-unsupported-construct")
            .map(|diagnostic| (diagnostic.severity, diagnostic.range.slice(&source)))
            .collect();
        assert_eq!(unsupported, [(Severity::Error, reported)]);
        assert_eq!(
            analysis.template_status,
            TemplateStatus::Partial,
            "{markup}"
        );
        // What is understood is still there.
        let last = analysis.references.last().expect("`b` is read");
        assert_eq!(
            (last.name.as_str(), last.range.start),
            ("b", source.rfind("b}").unwrap())
        );

        let document = virtual_document(&input(&source)).expect("a document");
        assert!(!document.complete, "{markup}");
        assert!(document.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "svelte-unsupported-construct"
                && diagnostic.range.slice(&source) == reported
        }));
    }

    let source = "<script>let a = 1</script>\n<p title={a +}>{a}</p>\n";
    let analysis = analysed(source);
    assert_eq!(analysis.template_status, TemplateStatus::Partial);
    assert_lines(
        &texts(source, &files).diagnostics(&analysis),
        r#"
        Error svelte-unreadable-expression "a +"
        "#,
    );
    assert!(!virtual_document(&input(source)).unwrap().complete);
}

#[test]
fn the_support_report_needs_no_file_and_agrees_with_the_results() {
    let svelte = support(ComponentLanguage::Svelte);
    for level in [
        svelte.structure,
        svelte.surface,
        svelte.bindings,
        svelte.usages,
        svelte.virtual_code,
    ] {
        assert_eq!(level, SupportLevel::Experimental);
    }
    assert_eq!(svelte.type_queries, SupportLevel::Unsupported);
    assert!(!svelte.type_queries.is_supported());

    let vue = support(ComponentLanguage::Vue);
    assert_eq!(vue.type_queries, SupportLevel::Stable);

    assert_eq!(
        ComponentLanguage::of_path("app/Panel.svelte"),
        Some(ComponentLanguage::Svelte)
    );
    // A module of runes is a script, not a component.
    assert_eq!(ComponentLanguage::of_path("app/state.svelte.ts"), None);
    assert!(analyze(&ComponentInput::new("app/state.svelte.ts", ""), NoFiles).is_err());
}

fn document(source: &str) -> VirtualDocument {
    virtual_document(&input(source)).expect("a document")
}

#[test]
fn exact_segments_copy_the_source() {
    for source in [
        PANEL.to_owned(),
        PANEL.replace('\n', "\r\n"),
        PROPS_BEFORE_RUNES.to_owned(),
    ] {
        let panel = document(&source);
        assert!(panel.complete, "{:?}", panel.diagnostics);
        let mut end = 0;
        let mut exact = 0;
        for segment in &panel.segments {
            assert_eq!(segment.generated.start, end, "a gap or an overlap");
            end = segment.generated.end;
            let Some(original) = segment.original.filter(|original| original.exact) else {
                continue;
            };
            exact += 1;
            let generated = segment.generated.slice(&panel.text);
            assert_eq!(generated, original.range.slice(&source));
            assert!(panel
                .to_generated(original.range)
                .iter()
                .any(|found| found.range == segment.generated));
        }
        assert_eq!(end, panel.text.len());
        assert!(exact > 5, "{exact}");
    }
}

#[test]
fn a_document_is_named_after_the_component_and_its_script() {
    let panel = document(PANEL);
    assert_eq!(panel.script_kind, ScriptKind::Tsx);
    assert_eq!(panel.file_name, "app/Panel.svelte.tsx");
    assert_eq!(
        component_of_virtual_file(&panel.file_name).as_deref(),
        Some("app/Panel.svelte")
    );
    assert_eq!(document(PROPS_BEFORE_RUNES).script_kind, ScriptKind::Jsx);

    let title = PANEL.find("{title} {missing}").unwrap() + 1;
    let written = verter_embed::ByteRange::new(title, title + "title".len());
    let found = panel.to_generated(written);
    assert!(!found.is_empty());
    for found in found {
        let back = panel.to_original(found.range).expect("written");
        assert_eq!((back.range, back.exact), (written, true));
    }
}

#[test]
fn a_project_holds_the_components_its_imports_reach() {
    let project = virtual_project(&[input(PANEL)], files()).expect("a project");
    let mut names: Vec<_> = project
        .documents
        .iter()
        .map(|document| document.file_name.as_str())
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["app/Card.svelte.jsx", "app/Panel.svelte.tsx"]);
}

#[test]
fn a_synthesized_declaration_says_what_it_stands_for() {
    let source = "<script lang=\"ts\">\n  let { depth }: { depth: number } = $props()\n</script>\n{#if depth > 0}<svelte:self depth={depth - 1} />{/if}\n";
    let tree = document(source);
    let told = |name: &str| {
        let start = tree.text.find(name).expect("the declaration");
        tree.stands_for(ByteRange::new(start, start + name.len()))
    };
    for (name, kind, written) in [
        (
            "__VerterSelfProps",
            ConstructKind::Props,
            "{ depth: number }",
        ),
        ("__verter_self", ConstructKind::Component, source),
        ("__VerterPublicComponent", ConstructKind::Component, source),
    ] {
        let Some(StandsFor::Construct {
            kind: told, range, ..
        }) = told(name)
        else {
            panic!("{name}: {:?}", told(name));
        };
        assert_eq!((told, range.slice(source)), (kind, written), "{name}");
    }
    assert_eq!(told("__verter_render"), Some(StandsFor::Helper));
    assert_eq!(told("let { depth }"), None);
}
