//! Svelte components, through the same calls as Vue ones.

use super::support::{assert_lines, original, Files, Texts};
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

const TYPED_BEFORE_RUNES: &str = r#"<script lang="ts">
  export let title: string
  export let size: 1 | 2 = 1
  export let label = ''
  let kind: 'a' | 'b' = 'a'
  export { kind as variant }
  export const count: number = 1
  export const reset = (to = 0): void => {}
  export const seen = () => count
  export function focus(): void {}
  export async function pick<T extends object>(from: T[], at: number = 0, ...rest: string[]): Promise<T> {
    return from[at]
  }
  export function read(start: number = 0, by: (at: number) => number = (at) => at, end: number, last = true): void {}
  export function either(value: string): string
  export function either(value: number): number
  export function either(value: any): any { return value }
  export function guess(value: string) { return value }
  function hidden(value?: string): value is 'x' { return true }
  export { hidden as shown }
</script>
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
        prop max-size?: number = 3 @ 'max-size'~
        prop row?: Snippet<[number]> @ row
        slot row? (arg0: -) @ row
        exposed focus: () => void @ focus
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
        slot foot? (double: -) @ <slot name="foot" {double}>~
        exposed reset: - @ reset
        "#,
    );
    assert_lines(
        &texts(TYPED_BEFORE_RUNES, &files).surface(&analysed(TYPED_BEFORE_RUNES)),
        r#"
        name Panel @ -
        prop title!: string @ title
        prop size?: 1 | 2 = 1 @ size
        prop label?: - = '' @ label
        prop variant!: 'a' | 'b' @ variant
        exposed count: number @ count
        exposed reset: (to?) => void @ reset
        exposed seen: - @ seen
        exposed focus: () => void @ focus
        exposed pick: <T extends object>(from: T[], at?: number, ...rest: string[]) => Promise<T> @ pick
        exposed read: (start: number | undefined, by: ((at: number) => number) | undefined, end: number, last?) => void @ read
        exposed either: - @ either
        exposed guess: - @ guess
        exposed shown: (value?: string) => value is 'x' @ shown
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
        title Read -> Let title @ title~
        missing Read -> Unresolved
        title (written title~) Read -> Let title @ title~
        item Read -> ForAlias item on line 18
        count Write -> Let count @ count
        count Write -> Let count @ count
        cell Read -> SlotProp cell on line 20
        $theme (written $theme~) Read -> Import theme @ theme~
        item Read -> ForAlias item on line 18
        index Read -> ForAlias index on line 18
        row Call -> Let row @ row~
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
        double (written double~) Read -> Let double @ double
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
          prop title [title~] bound title in {title}
          prop size [size] bound item in size={item}
          prop open [open] bound count in bind:open={count}
          event done [done] ["once"] () => count++ in on:done|once={() => count++}
          slot head [head~] {#snippet head(cell)}{cell} {$theme}{/snippet} content "{cell} {$theme}"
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
        <ui.Card~> import Import ui @ ui from ./ui = -
          v-spread - [] Shown in {...Shown}
        <Shown> Let Shown @ Shown
          v-let a [] - in let:a
        <svelte:component> Dynamic
        <svelte:self~> SelfReference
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
            (
                last.name.as_str(),
                original(Some(last.location.clone())).range.start
            ),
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

    // Props that nothing names are missing from the surface, not from the markup.
    for (script, complete) in [
        ("<script>let props = $props()</script>", false),
        ("<script>let { a, ...rest } = $props()</script>", false),
        ("<script>let { a, b = 1 } = $props()</script>", true),
        (
            "<script lang=\"ts\">let { a, ...rest }: { a: string } = $props()</script>",
            true,
        ),
        (
            "<script lang=\"ts\">let props: { [key: string]: string } = $props()</script>",
            false,
        ),
        (
            "<script lang=\"ts\">interface Any { a: string; [key: `on${string}`]: string }\nlet { a }: Any = $props()</script>",
            false,
        ),
        (
            "<script lang=\"ts\">type Any = { a: string } & { [key: string]: string }\nlet props: Any = $props()</script>",
            false,
        ),
        (
            "<script lang=\"ts\">let props: Record<string, unknown> = $props()</script>",
            false,
        ),
        (
            "<script lang=\"ts\">let props: { a: string } & Record<string, unknown> = $props()</script>",
            false,
        ),
        (
            "<script lang=\"ts\">interface Any extends Record<string, unknown> { a: string }\nlet props: Any = $props()</script>",
            false,
        ),
        (
            "<script lang=\"ts\">let props: { a: string } & { [K in string]?: K } = $props()</script>",
            false,
        ),
        (
            "<script lang=\"ts\">let props: { a: string } & Partial<Record<string, unknown>> = $props()</script>",
            false,
        ),
        (
            "<script lang=\"ts\">let props: { a: string } & Readonly<{ b: string; [key: string]: string }> = $props()</script>",
            false,
        ),
        (
            "<script lang=\"ts\">let props: { a: string } & Partial<{ b: string } & Record<string, unknown>> = $props()</script>",
            false,
        ),
        (
            "<script lang=\"ts\">interface Any extends Record<string, unknown> { b: string }\nlet props: { a: string } & Partial<Any> = $props()</script>",
            false,
        ),
        (
            "<script lang=\"ts\">let props: { a: string } & Record<'b', unknown> = $props()</script>",
            true,
        ),
        (
            "<script lang=\"ts\">type Named<T> = { [K in keyof T as string extends K ? never : K]: T[K] }\nlet props: { a: string } & Named<{ b: string; [key: string]: string }> = $props()</script>",
            true,
        ),
        (
            "<script lang=\"ts\">let props: { a: string } = $props()</script>",
            true,
        ),
    ] {
        let source = format!("{script}\n<p></p>\n");
        let analysis = analysed(&source);
        let found: Vec<_> = analysis
            .diagnostics
            .iter()
            .map(|diagnostic| {
                assert_eq!(diagnostic.severity, Severity::Error);
                assert_eq!(diagnostic.code, "svelte-unsupported-construct");
                diagnostic.range.slice(&source)
            })
            .collect();
        let reported = if complete { vec![] } else { vec!["$props()"] };
        assert_eq!(found, reported, "{script}");
        assert_eq!(analysis.surface.complete, complete, "{script}");
        assert_eq!(
            analysis.template_status,
            TemplateStatus::Complete,
            "{script}"
        );
    }
}

#[test]
fn a_mapped_type_with_an_index_key_still_names_its_props() {
    const MAPPERS: &str = "type Opt<T> = { [K in keyof T]?: T[K] }\ntype Box<T> = { [K in keyof T]: { of: K } }\ntype Rest<T> = { [K in keyof T as Exclude<K, 'b'>]: T[K] }\ntype Any = { b: string; [key: string]: string }";
    for (props, names) in [
        ("{ a: string } & Readonly<Any>", vec!["a", "b"]),
        ("{ a: string } & Opt<Any>", vec!["a", "b"]),
        ("{ a: string } & Box<Any>", vec!["a", "b"]),
        ("{ a: string } & Opt<Partial<Any>>", vec!["a", "b"]),
        ("{ a: string } & Rest<Any>", vec!["a"]),
        ("{ a: string } & Readonly<Rest<Any>>", vec!["a"]),
        ("{ a: string } & Rest<Opt<Any>>", vec!["a"]),
        (
            "{ a: string } & { [K in 'b' | number]: string }",
            vec!["a", "b"],
        ),
    ] {
        let source =
            format!("<script lang=\"ts\">{MAPPERS}\nlet props: {props} = $props()</script>\n");
        let surface = analysed(&source).surface;
        let found: Vec<_> = surface
            .props
            .iter()
            .map(|prop| prop.name.as_str())
            .collect();
        assert_eq!(found, names, "{props}");
        assert!(!surface.complete, "{props}");
    }
}

/// How many elements and blocks may be open at once.
const NESTING_LIMIT: usize = 128;

/// An opening, its close, and how many levels the two add.
const NESTINGS: [(&str, &str, usize); 3] = [
    ("<div>", "</div>", 1),
    ("{#if ok}", "{/if}", 1),
    ("<div>{#if ok}", "{/if}</div>", 2),
];

fn nested(open: &str, close: &str, times: usize) -> String {
    format!(
        "<script>let ok = true</script>\n{}x{}\n",
        open.repeat(times),
        close.repeat(times)
    )
}

#[test]
fn markup_is_read_to_the_nesting_limit_on_a_small_stack() {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            for (open, close, levels) in NESTINGS {
                let source = nested(open, close, NESTING_LIMIT / levels);
                let analysis = analysed(&source);
                assert!(
                    analysis.diagnostics.is_empty(),
                    "{open}: {:?}",
                    analysis.diagnostics
                );
                assert_eq!(analysis.template_status, TemplateStatus::Complete, "{open}");
                assert!(analysis.surface.complete, "{open}");
                assert!(document(&source).complete, "{open}");
            }
        })
        .expect("a thread")
        .join()
        .expect("the limit fits the stack");
}

#[test]
fn markup_nested_too_deep_is_reported_and_leaves_the_result_incomplete() {
    for (open, close, levels) in NESTINGS {
        let source = nested(open, close, 20_000);
        let first = source.find(open).expect("the markup");
        let start = first + NESTING_LIMIT / levels * open.len();
        let reported = if open.starts_with('<') { "<div>" } else { open };

        let analysis = analysed(&source);
        let found: Vec<_> = analysis
            .diagnostics
            .iter()
            .map(|diagnostic| {
                (
                    diagnostic.severity,
                    diagnostic.code.as_str(),
                    diagnostic.range.start,
                    diagnostic.range.slice(&source),
                )
            })
            .collect();
        assert_eq!(
            found,
            [(Severity::Error, "nesting-too-deep", start, reported)]
        );
        assert_eq!(analysis.template_status, TemplateStatus::Partial, "{open}");
        assert!(!analysis.surface.complete, "{open}");

        let document = document(&source);
        assert!(!document.complete, "{open}");
        assert!(document.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "nesting-too-deep" && diagnostic.range.start == start
        }));
    }
}

/// The extension of a component file is known where a constant needs it.
const EXTENSIONS: [&str; 2] = [
    ComponentLanguage::Vue.extension(),
    ComponentLanguage::Svelte.extension(),
];

#[test]
fn the_support_report_needs_no_file_and_agrees_with_the_results() {
    let svelte = support(ComponentLanguage::Svelte);
    for level in [
        svelte.structure,
        svelte.surface,
        svelte.bindings,
        svelte.usages,
        svelte.virtual_code,
        svelte.compilation,
        svelte.navigation,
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
    for (extension, language) in EXTENSIONS
        .into_iter()
        .zip([ComponentLanguage::Vue, ComponentLanguage::Svelte])
    {
        let path = format!("app/Panel{extension}");
        assert_eq!(ComponentLanguage::of_path(&path), Some(language));
    }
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
        let back = original(panel.to_original(found.range));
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
    let source = "<script lang=\"ts\">\n  let { depth }: { depth: number } = $props()\n</script>\n{#if depth > 0}<svelte:self depth={depth - 1} />{/if}\n<input {title} />\n";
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
        // Of the component's own instance, as `<svelte:self>` makes one.
        ("$props: __Ver", ConstructKind::Props, "{ depth: number }"),
        ("title={", ConstructKind::TemplateExpression, "title"),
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

    // Written over the tags of a block, or of an element that is made anew.
    let source = "<script lang=\"ts\">\n  let { rows, load, Row } = $props()\n</script>\n{#each rows}r{/each}\n{#await load}a{:then}b{:catch}c{/await}\n<svelte:component this={Row} />\n";
    let blocks = document(source);
    for (name, after, kind, written) in [
        (
            "__verter_item",
            ".map((",
            ConstructKind::TemplateExpression,
            "rows",
        ),
        (
            "__verter_p",
            "{((",
            ConstructKind::TemplateExpression,
            "load",
        ),
        ("__VA", "type ", ConstructKind::TemplateExpression, "load"),
        (
            "__verter_v",
            "const ",
            ConstructKind::TemplateExpression,
            "load",
        ),
        (
            "__verter_e",
            "const ",
            ConstructKind::TemplateExpression,
            "load",
        ),
        (
            "__VerterDyn",
            "const ",
            ConstructKind::ComponentUse,
            "svelte:component",
        ),
    ] {
        let declared = format!("{after}{name}");
        let start = blocks.text.find(&declared).expect(name) + after.len();
        let told = blocks.stands_for(ByteRange::new(start, start + name.len()));
        let Some(StandsFor::Construct {
            kind: told, range, ..
        }) = told
        else {
            panic!("{name}: {told:?}");
        };
        assert_eq!((told, range.slice(source)), (kind, written), "{name}");
    }

    // Without a template the function is written another way.
    let bare = document("<script lang=\"ts\">\n  let depth = 1\n</script>");
    let render = "__verter_render() { return (<></>); }";
    let start = bare.text.find(render).expect("the function");
    let declared = ByteRange::new(start, start + "__verter_render".len());
    assert_eq!(bare.stands_for(declared), Some(StandsFor::Helper));
}
