//! What a program that embeds Verter relies on, checked from outside Verter's
//! workspace: `verter_embed` is the only Verter crate this names.

use std::path::Path;

use verter_embed::{
    analyze, compile, edit_targets, navigate, virtual_document, ByteRange, CompileFor,
    CompileOptions, ComponentInput, FileAccess, Location, NavigateOptions, Navigation, NotEditable,
    OriginalLocation, ResolvedBy, TargetKind,
};

const CART: &str = "app/Cart.vue";
const CART_LINE: &str = "app/CartLine.vue";
const SCORES: &str = "app/Scores.svelte";
const TALLY: &str = "app/Tally.svelte";

/// The fixture, under the paths this program chose for it. Line endings are
/// whatever the checkout has.
struct Fixture;

impl FileAccess for Fixture {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        let name = path.strip_prefix("app/")?;
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixture");
        std::fs::read(fixture.join(name)).ok()
    }
}

fn read(path: &str) -> String {
    let bytes = Fixture.read_file(path).expect("a file of the fixture");
    String::from_utf8(bytes).expect("UTF-8")
}

/// Where `part` starts inside `piece`, which occurs once in `source`.
#[track_caller]
fn offset(source: &str, piece: &str, part: &str) -> usize {
    assert_eq!(source.matches(piece).count(), 1, "{piece:?}");
    let within = piece.find(part).expect("a part of the piece");
    source.find(piece).expect("the piece") + within
}

fn go(path: &str, piece: &str, part: &str) -> Navigation {
    let source = read(path);
    let input = ComponentInput::new(path, &source);
    let at = offset(&source, piece, part);
    navigate(&input, at, Fixture, &NavigateOptions::new()).expect("a navigation")
}

/// Kind, file and text of each target.
fn places(found: &Navigation) -> Vec<(TargetKind, String, String)> {
    let places = found.targets.iter().map(|target| {
        assert_eq!(target.resolved_by, ResolvedBy::Bindings);
        let at = target.location.original().expect("a written place");
        let text = at.range.slice(&read(&at.path)).to_owned();
        (target.kind, at.path.clone(), text)
    });
    places.collect()
}

fn place(kind: TargetKind, path: &str, text: &str) -> Vec<(TargetKind, String, String)> {
    vec![(kind, path.to_owned(), text.to_owned())]
}

#[test]
fn a_component_is_analysed() {
    let source = read(CART);
    let analysis = analyze(&ComponentInput::new(CART, &source), Fixture).expect("an analysis");
    let props: Vec<_> = analysis
        .surface
        .props
        .iter()
        .map(|prop| &prop.name)
        .collect();
    assert_eq!(props, ["items", "currency", "note"]);
    assert_eq!(analysis.usages[0].name, "CartLine");
}

#[test]
fn a_template_leads_to_other_components() {
    let component = go(CART, "<CartLine", "CartLine");
    assert_eq!(
        places(&component),
        place(TargetKind::Component, CART_LINE, "")
    );
    let whole = component.targets[0].extent.expect("the whole file");
    assert_eq!(whole, ByteRange::new(0, read(CART_LINE).len()));

    let prop = go(CART, ":item=\"item\"", "item");
    assert_eq!(places(&prop), place(TargetKind::Prop, CART_LINE, "item"));
    let event = go(CART, "@remove=", "remove");
    assert_eq!(
        places(&event),
        place(TargetKind::Event, CART_LINE, "remove")
    );
    let slot = go(CART, "#price=", "price");
    // Nothing but its element declares the slot.
    let outlet = "<slot name=\"price\" :amount=\"item.price\" />";
    assert_eq!(places(&slot), place(TargetKind::Slot, CART_LINE, outlet));
    let binding = go(CART, "{{ total }}", "total");
    assert_eq!(places(&binding), place(TargetKind::Binding, CART, "total"));
}

#[test]
fn svelte_markup_leads_to_other_components() {
    let component = go(SCORES, "<Tally", "Tally");
    assert_eq!(places(&component), place(TargetKind::Component, TALLY, ""));
    let prop = go(SCORES, "label=\"Points\"", "label");
    assert_eq!(places(&prop), place(TargetKind::Prop, TALLY, "label"));
    let binding = go(SCORES, "{points}", "points");
    assert_eq!(
        places(&binding),
        place(TargetKind::Binding, SCORES, "points")
    );
}

/// The author's own `total` in the output of a build leads back to the bytes
/// it was written as, for the browser and for a server.
#[test]
fn compiled_code_leads_back_to_what_was_written() {
    for target in [CompileFor::Client, CompileFor::Server] {
        let source = read(CART);
        let mut options = CompileOptions::default();
        options.source_map = true;
        options.force_js = true;
        options.target = target;
        let input = ComponentInput::new(CART, &source);
        let compiled = compile(&input, Fixture, &options).expect("a module");
        assert!(compiled.script.code.contains("export default"));

        let start = offset(&compiled.script.code, "const total =", "total");
        let at = compiled
            .script
            .locate(ByteRange::new(start, start + "total".len()))
            .expect("a source map");
        let written = at.original().expect("a written place");
        let declared = offset(&source, "const total =", "total");
        assert_eq!(written.path, CART);
        assert_eq!(written.range, ByteRange::new(declared, declared + 5));
        assert!(written.exact);
    }
}

/// A rename of `total` edits its declaration and its two uses, and nothing that
/// Verter generated.
#[test]
fn only_written_names_are_edit_targets() {
    let source = read(CART);
    let input = ComponentInput::new(CART, &source);
    let mut locations: Vec<Location> = Vec::new();
    let declared = go(CART, "{{ total }}", "total");
    locations.extend(declared.targets.into_iter().map(|target| target.location));
    let analysis = analyze(&input, Fixture).expect("an analysis");
    let uses = analysis.references.into_iter().map(|used| used.location);
    locations.extend(uses.filter(|at| {
        at.original()
            .is_some_and(|at| at.range.slice(&source) == "total")
    }));

    // Text of the compiled module that stands for nothing written.
    let mut options = CompileOptions::default();
    options.source_map = true;
    let compiled = compile(&input, Fixture, &options).expect("a module");
    let default = offset(&compiled.script.code, "export default", "export");
    let generated = compiled.script.locate(ByteRange::new(default, default + 6));
    let generated = generated.expect("a source map");
    assert_eq!(generated.original(), None::<&OriginalLocation>);
    locations.push(generated.clone());

    let sorted = edit_targets(&locations);
    let texts: Vec<_> = sorted
        .targets
        .iter()
        .map(|target| (target.path.as_str(), target.range.slice(&source)))
        .collect();
    assert_eq!(texts, [(CART, "total"); 3]);
    assert_eq!(sorted.refused.len(), 1);
    assert_eq!(sorted.refused[0].location, generated);
    assert_eq!(sorted.refused[0].reason, NotEditable::Generated);
}

#[test]
fn virtual_code_maps_both_ways() {
    let source = read(CART);
    let document = virtual_document(&ComponentInput::new(CART, &source)).expect("a document");
    assert!(document.complete);
    let start = offset(&source, "{{ total }}", "total");
    let written = ByteRange::new(start, start + "total".len());
    let generated = document.to_generated(written);
    assert!(!generated.is_empty());
    for mapped in generated {
        assert_eq!(mapped.range.slice(&document.text), "total");
        let back = document.to_original(mapped.range);
        let back = back.as_ref().and_then(Location::original);
        assert_eq!(back.map(|at| at.range), Some(written));
    }
}
