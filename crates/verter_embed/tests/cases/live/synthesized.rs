//! What the synthesized declarations of a virtual document stand for, asked of
//! those a plain TypeScript program finds behind the names in it.
//!
//! The workspace's installed TypeScript and Vue are used.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::json;
use verter_embed::{
    virtual_project, ByteRange, ComponentInput, FileAccess, StandsFor, VirtualDocument,
    VirtualProject,
};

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

/// The examples, as if they were in a project that has Vue installed.
#[derive(Clone)]
struct Examples {
    on_disk: PathBuf,
    shown: String,
}

impl Examples {
    fn on_disk(&self, path: &str) -> Option<PathBuf> {
        let rest = path.strip_prefix(&self.shown)?.strip_prefix('/')?;
        Some(self.on_disk.join(rest))
    }

    /// Every component below `directory`, as shown.
    fn components(&self, directory: &str, found: &mut Vec<String>) {
        let on_disk = self.on_disk(directory).expect("one of the examples");
        for entry in std::fs::read_dir(on_disk).expect("a directory") {
            let entry = entry.expect("an entry");
            let name = entry.file_name().into_string().expect("a UTF-8 name");
            let path = format!("{directory}/{name}");
            if entry.file_type().expect("a type").is_dir() {
                self.components(&path, found);
            } else if name.ends_with(".vue") {
                found.push(path);
            }
        }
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

#[test]
fn the_examples_as_one_project() {
    let package = installed();
    let root = spelled(&package);
    let examples = Examples {
        on_disk: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples"),
        shown: format!("{root}/virtual-examples"),
    };
    let mut paths = Vec::new();
    examples.components(&format!("{}/src", examples.shown), &mut paths);
    paths.sort();
    let sources: Vec<String> = paths
        .iter()
        .map(|path| String::from_utf8(examples.read_file(path).expect("it")).expect("UTF-8"))
        .collect();
    let inputs: Vec<_> = paths
        .iter()
        .zip(&sources)
        .map(|(path, text)| ComponentInput::new(path, text).with_root(&root))
        .collect();
    let project = virtual_project(&inputs, examples.clone()).expect("the project");
    println!("LIBRARIES {root}");
    for line in program(&project).to_string().as_bytes().chunks(60_000) {
        println!(
            "PROJECT {}",
            line.iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
    }
}

#[test]
fn every_declaration_the_first_half_of_the_examples_leads_to_is_accounted_for() {
    accounted_for(|paths| &paths[..paths.len() / 2], &[]);
}

#[test]
fn every_declaration_the_second_half_of_the_examples_leads_to_is_accounted_for() {
    accounted_for(|paths| &paths[paths.len() / 2..], &["Slots", "Model"]);
}

/// Follows the names in the examples `half` chooses. Both halves lead to most
/// kinds of declaration, and this one to those of `also` too.
fn accounted_for(half: fn(&[String]) -> &[String], also: &[&str]) {
    let package = installed();
    let root = spelled(&package);
    let examples = Examples {
        on_disk: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples"),
        shown: format!("{root}/virtual-examples"),
    };
    let mut paths = Vec::new();
    examples.components(&format!("{}/src", examples.shown), &mut paths);
    paths.sort();
    let sources: BTreeMap<&str, String> = paths
        .iter()
        .map(|path| {
            let text = examples.read_file(path).expect("an example");
            (&**path, String::from_utf8(text).expect("a UTF-8 example"))
        })
        .collect();

    // What each declaration stands for, by its document and range. Programs
    // over a part of the examples each run side by side; a declaration two of
    // them reach is one declaration.
    let part = |paths: &[String]| {
        let inputs: Vec<_> = paths
            .iter()
            .map(|path| ComponentInput::new(path, &sources[&**path]).with_root(&root))
            .collect();
        let project = virtual_project(&inputs, examples.clone()).expect("the project");
        let follow: Vec<&str> = project
            .documents
            .iter()
            .filter(|document| paths.contains(&document.path))
            .map(|document| &*document.file_name)
            .collect();
        assert_eq!(follow.len(), paths.len());
        led(&package, &project, &follow)
            .into_iter()
            .map(|led| {
                let place = (led.to.path.clone(), led.declared.start, led.declared.end);
                let name = led.declared.slice(&led.to.text);
                let source = sources.get(&*led.to.path).expect("an example");
                let answer = match led.to.stands_for(led.declared) {
                    None => {
                        assert!(led.to.to_original(led.declared).is_some(), "{place:?}");
                        "written".to_owned()
                    }
                    Some(StandsFor::Construct { kind, range, .. }) => {
                        // The whole of an empty component is empty.
                        let written = !range.slice(source).is_empty();
                        assert!(written || source.is_empty(), "{place:?}");
                        format!("{kind:?}")
                    }
                    Some(other) => format!("{other:?}"),
                };
                (place, (answer, name.to_owned()))
            })
            .collect::<BTreeMap<_, _>>()
    };
    let part = &part;
    let found: BTreeMap<_, _> = std::thread::scope(|scope| {
        let paths = half(&paths);
        let parts: Vec<_> = paths
            .chunks(paths.len().div_ceil(2))
            .map(|paths| scope.spawn(move || part(paths)))
            .collect();
        parts
            .into_iter()
            .flat_map(|part| part.join().expect("the part"))
            .collect()
    });

    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut unknown = Vec::new();
    for ((path, ..), (answer, name)) in &found {
        *counts.entry(answer).or_default() += 1;
        if answer == "Unknown" {
            unknown.push(format!("{}: {name}", &path[examples.shown.len() + 1..]));
        }
    }
    println!("{counts:#?}");
    assert!(unknown.is_empty(), "nothing is known of {unknown:#?}");
    let both = [
        "Component",
        "Props",
        "Emits",
        "Exposed",
        "GenericParameter",
        "TemplateRef",
        "ScriptBinding",
        "ComponentUse",
        "Helper",
        "written",
    ];
    for kind in both.iter().chain(also) {
        assert!(counts.contains_key(kind), "no {kind} in {counts:#?}");
    }
}
