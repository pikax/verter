//! What the synthesized declarations of a virtual document stand for, asked of
//! those a plain TypeScript program finds behind the names in it.
//!
//! The workspace's installed TypeScript and Vue are used.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::json;
use verter_embed::{
    virtual_document, virtual_project, ByteRange, ComponentInput, StandsFor, VirtualDocument,
    VirtualProject,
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

#[test]
fn every_declaration_in_the_first_half_of_the_examples_is_accounted_for() {
    accounted_for(|paths| &paths[..paths.len() / 2]);
}

#[test]
fn every_declaration_in_the_second_half_of_the_examples_is_accounted_for() {
    accounted_for(|paths| &paths[paths.len() / 2..]);
}

/// Asks what each declaration stands for in the documents of the examples
/// `half` chooses, which hold every kind there is.
///
/// TypeScript finds the declarations when it binds the documents, so the types
/// of Vue and of the browser are not needed: a name leads to one of these,
/// whatever its type is.
fn accounted_for(half: fn(&[PathBuf]) -> &[PathBuf]) {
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

    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut unknown = Vec::new();
    for ((document, source), names) in examples.iter().zip(declared) {
        let offsets = document.offsets();
        for name in names.as_array().expect("a list") {
            let number = |at: usize| name[at].as_u64().expect("a number") as usize;
            let range = offsets.range_to_bytes(number(0)..number(1));
            let range = range.expect("a range of the document");
            let answer = match document.stands_for(range) {
                None => {
                    assert!(document.to_original(range).is_some(), "{range:?}");
                    "written".to_owned()
                }
                Some(StandsFor::Construct { kind, range, .. }) => {
                    // The whole of an empty component is empty.
                    let written = !range.slice(source).is_empty();
                    assert!(written || source.is_empty(), "{kind:?} {range:?}");
                    format!("{kind:?}")
                }
                Some(StandsFor::Unknown) => {
                    unknown.push(format!(
                        "{}: {}",
                        document.path,
                        range.slice(&document.text)
                    ));
                    continue;
                }
                Some(other) => format!("{other:?}"),
            };
            *counts.entry(answer).or_default() += 1;
        }
    }
    assert!(unknown.is_empty(), "nothing is known of {unknown:#?}");
    let kinds: Vec<&str> = counts.keys().map(String::as_str).collect();
    assert_eq!(
        kinds,
        [
            "Component",
            "ComponentUse",
            "Emits",
            "Exposed",
            "GenericParameter",
            "Helper",
            "Model",
            "Props",
            "ScriptBinding",
            "Slots",
            "TemplateRef",
            "written",
        ],
        "{counts:#?}"
    );
}
