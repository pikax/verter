//! What the synthesized declarations of a virtual document stand for, asked of
//! those a plain TypeScript program finds behind the names in it.
//!
//! The workspace's installed TypeScript and Vue are used.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::json;
use verter_embed::{
    virtual_document, virtual_project, ByteRange, ComponentInput, FileAccess, StandsFor,
    VirtualDocument, VirtualProject,
};

use super::super::companion::sources;
use super::super::support::{assert_lines, spelled, Disk};
use super::super::virtual_code::FORM;
use super::installed;
use super::typescript::{check, program};

/// Each statement of the script reads one part of `Form.vue`.
const USES: &str = r#"<script setup lang="ts">
import Form from './Form.vue'
const form = new Form({ title: '' })
form.$props.title
form.$props.open
form.$props.openModifiers
form.$emit
form.$slots.footer
form.focus
</script>
<template><p /></template>
"#;

/// A declaration in a document, and the first name that led there.
struct Led<'p> {
    from: &'p VirtualDocument,
    name: &'p str,
    to: &'p VirtualDocument,
    declared: ByteRange,
}

/// Where the names in the documents of `follow` lead.
fn led<'p>(package: &Path, project: &'p VirtualProject, follow: &[&str]) -> Vec<Led<'p>> {
    let documents: BTreeMap<&str, _> = project
        .documents
        .iter()
        .map(|document| (&*document.file_name, (document, document.offsets())))
        .collect();
    let mut program = program(project);
    program["options"]["jsx"] = json!("preserve");
    program["follow"] = json!(follow);
    let answer = check(package, &program);
    let rows = answer["led"].as_array().expect("a list");
    rows.iter()
        .map(|row| {
            let place = |at: usize| {
                let number = |at: usize| row[at].as_u64().expect("a number") as usize;
                let (document, offsets) = &documents[row[at].as_str().expect("a name")];
                let range = offsets.range_to_bytes(number(at + 1)..number(at + 2));
                (*document, range.expect("a range of the document"))
            };
            let (from, name) = place(0);
            let (to, declared) = place(3);
            Led {
                from,
                name: name.slice(&from.text),
                to,
                declared,
            }
        })
        .collect()
}

/// What `declared` is, with the text it stands for in `source`.
fn told(document: &VirtualDocument, source: &str, declared: ByteRange) -> String {
    let Some(stands_for) = document.stands_for(declared) else {
        let written = document.to_original(declared).expect("no answer at all");
        return format!("written {}", written.range.slice(source));
    };
    match stands_for {
        StandsFor::Construct { kind, range, .. } if range == ByteRange::new(0, source.len()) => {
            format!("{kind:?}, the whole file")
        }
        StandsFor::Construct { kind, range, .. } => format!("{kind:?} {}", range.slice(source)),
        other => format!("{other:?}"),
    }
}

#[test]
fn a_use_of_each_part_of_a_component_leads_to_what_declares_it() {
    let package = installed();
    let root = spelled(&package);
    let paths = ["Form.vue", "Uses.vue"].map(|name| format!("{root}/virtual-form/{name}"));
    let inputs = [(&paths[0], FORM), (&paths[1], USES)]
        .map(|(path, text)| ComponentInput::new(path, text).with_root(&root));
    let project = virtual_project(&inputs, Disk).expect("the project");
    let [form, uses] = &project.documents[..] else {
        panic!("two documents");
    };
    assert!(form.complete && uses.complete);

    let (outside, inside): (Vec<_>, Vec<_>) =
        led(&package, &project, &[&uses.file_name, &form.file_name])
            .into_iter()
            .filter(|led| led.to == form)
            .partition(|led| led.from == uses);
    let line = |led: &Led<'_>| format!("{}: {}", led.name, told(form, FORM, led.declared));
    assert_lines(
        &outside.iter().map(line).collect::<Vec<_>>(),
        r"
        Form: Component, the whole file
        $props: Props defineProps<{ title: string; pick?: Item }>()
        title: Props title
        open: Model defineModel<boolean>('open')
        openModifiers: Model defineModel<boolean>('open')
        $emit: Emits defineEmits<{ save: [id: number] }>()
        $slots: Slots defineSlots<{ footer(props: { total: number }): unknown }>()
        footer: Slots footer
        focus: written focus
        ",
    );
    let inside: BTreeSet<String> = inside.iter().map(line).collect();
    for expected in [
        "Item: GenericParameter Item extends string",
        "__VerterExposedValue: Exposed defineExpose({ focus })",
        "__VerterExposed: Helper",
        "__VerterRef_0: TemplateRef field",
        "emit: ScriptBinding emit",
    ] {
        assert!(
            inside.contains(expected),
            "{expected} is not in {inside:#?}"
        );
    }
}

/// How many declarations there are of each kind.
#[derive(Default)]
struct Census {
    kinds: BTreeMap<String, usize>,
    unknown: Vec<String>,
}

impl Census {
    /// Count what `declared` stands for in `source`.
    fn count(&mut self, document: &VirtualDocument, source: &str, declared: ByteRange) {
        let path = &document.path;
        let answer = match document.stands_for(declared) {
            None => {
                let written = document.to_original(declared);
                assert!(written.is_some(), "{path}: {declared:?}");
                "written".to_owned()
            }
            Some(StandsFor::Construct { kind, range, .. }) => {
                // The whole of an empty component is empty.
                let written = !range.slice(source).is_empty();
                assert!(written || source.is_empty(), "{path}: {kind:?} {range:?}");
                format!("{kind:?}")
            }
            Some(StandsFor::Unknown) => {
                let name = declared.slice(&document.text);
                self.unknown.push(format!("{path}: {name}"));
                return;
            }
            Some(other) => format!("{other:?}"),
        };
        *self.kinds.entry(answer).or_default() += 1;
    }

    /// The counts, when something is known of every declaration.
    fn known(self) -> BTreeMap<String, usize> {
        let unknown = self.unknown;
        assert!(unknown.is_empty(), "nothing is known of {unknown:#?}");
        self.kinds
    }
}

/// The examples, as if they were in a project that has Vue installed.
#[derive(Clone)]
struct Examples {
    on_disk: PathBuf,
    shown: String,
}

impl Examples {
    /// Where one of the examples is on disk.
    fn on_disk(&self, path: &str) -> Option<PathBuf> {
        let rest = path.strip_prefix(&self.shown)?.strip_prefix('/')?;
        Some(self.on_disk.join(rest))
    }
}

impl FileAccess for Examples {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        match self.on_disk(path) {
            Some(path) => std::fs::read(path).ok(),
            None => Disk.read_file(path),
        }
    }

    fn real_path(&self, path: &str) -> Option<String> {
        match self.on_disk(path) {
            Some(on_disk) => on_disk.exists().then(|| path.to_owned()),
            None => Disk.real_path(path),
        }
    }
}

/// Follows every name in the examples to its declarations, in one program over
/// all of them, and counts each declaration once.
///
/// A number changes with the examples, and with which declarations a name in
/// them leads to.
#[test]
fn what_the_examples_lead_to_is_accounted_for() {
    let package = installed();
    let root = spelled(&package);
    let examples = Examples {
        on_disk: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples"),
        shown: format!("{root}/virtual-examples"),
    };
    let mut paths = Vec::new();
    sources(&examples.on_disk.join("src"), &mut paths);
    paths.retain(|path| path.extension().is_some_and(|extension| extension == "vue"));
    paths.sort();
    let texts: BTreeMap<String, String> = paths
        .iter()
        .map(|path| {
            let shown = path.strip_prefix(&examples.on_disk).expect("below it");
            let shown = format!("{}/{}", examples.shown, spelled(shown));
            let text = std::fs::read_to_string(path).expect("a UTF-8 example");
            (shown, text)
        })
        .collect();

    let inputs: Vec<_> = texts
        .iter()
        .map(|(path, text)| ComponentInput::new(path, text).with_root(&root))
        .collect();
    let project = virtual_project(&inputs, examples.clone()).expect("the project");
    let documents = project.documents.iter();
    let follow: Vec<&str> = documents.map(|document| &*document.file_name).collect();
    assert!(inputs.len() > 100, "the examples were found");
    assert_eq!(follow.len(), inputs.len(), "a document for each example");

    let mut census = Census::default();
    for led in led(&package, &project, &follow) {
        let source = texts.get(&led.to.path).expect("an example");
        census.count(led.to, source, led.declared);
    }
    let counts = census.known();
    let line = |(kind, count): (&String, &usize)| format!("{kind} {count}");
    assert_lines(
        &counts.iter().map(line).collect::<Vec<_>>(),
        r"
        Component 0
        ",
    );
}

#[test]
fn every_declaration_in_the_first_half_of_the_examples_is_accounted_for() {
    inventoried(|paths| &paths[..paths.len() / 2]);
}

#[test]
fn every_declaration_in_the_second_half_of_the_examples_is_accounted_for() {
    inventoried(|paths| &paths[paths.len() / 2..]);
}

/// Asks what each declaration stands for in the documents of the examples
/// `half` chooses. Each half holds most kinds there are.
///
/// This also holds those no name leads to. TypeScript finds them when it binds
/// the documents, so the types of Vue and of the browser are not needed.
fn inventoried(half: fn(&[PathBuf]) -> &[PathBuf]) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/src");
    let mut paths = Vec::new();
    sources(&root, &mut paths);
    paths.retain(|path| path.extension().is_some_and(|extension| extension == "vue"));
    paths.sort();
    let paths = half(&paths);
    assert!(paths.len() > 50, "the examples were found");
    let examples: Vec<_> = paths
        .iter()
        .map(|path| {
            let shown = path.strip_prefix(&root).expect("below the root");
            let shown = format!("/{}", shown.to_string_lossy().replace('\\', "/"));
            let source = std::fs::read_to_string(path).expect("a UTF-8 example");
            let document = virtual_document(&ComponentInput::new(&shown, &source));
            (document.expect("a component"), source)
        })
        .collect();

    let documents = examples.iter().map(|(d, _)| (&d.file_name, &d.text));
    let program = json!({
        "options": { "allowJs": true, "jsx": "preserve", "noLib": true, "noResolve": true },
        "roots": examples.iter().map(|(d, _)| &d.file_name).collect::<Vec<_>>(),
        "documents": documents.collect::<Vec<_>>(),
        "files": [],
        "imports": [],
        "declared": true,
    });
    let answer = check(&installed(), &program);
    let declared = answer["declared"].as_array().expect("a list");
    assert_eq!(
        declared.len(),
        examples.len(),
        "an answer for each document"
    );

    let mut census = Census::default();
    for ((document, source), names) in examples.iter().zip(declared) {
        let offsets = document.offsets();
        for name in names.as_array().expect("a list") {
            let number = |at: usize| name[at].as_u64().expect("a number") as usize;
            let range = offsets.range_to_bytes(number(0)..number(1));
            census.count(document, source, range.expect("a range of the document"));
        }
    }
    let counts = census.known();
    for kind in [
        "Component",
        "ComponentUse",
        "Element",
        "Emits",
        "EventHandler",
        "Exposed",
        "GenericParameter",
        "Helper",
        "Model",
        "Props",
        "ScriptBinding",
        "Slots",
        "TemplateExpression",
        "TemplateRef",
        "written",
    ] {
        assert!(counts.contains_key(kind), "no {kind} in {counts:#?}");
    }
}
