//! Where a position in a template leads when a type host is asked as well.

use std::path::Path;

use verter_embed::{
    navigate, CancelToken, CompilerKind, ComponentInput, FileAccess, Location, NavigateOptions,
    Navigation, RequestOptions, ResolvedBy, TypeAnswer, TypeHost, TypeHostError, Unavailable,
};

use super::super::support::{assert_lines, options, spelled, Overlay};
use super::{compiler, installed};

const APP: &str = r#"<script setup lang="ts">
import Child from './Child.vue'
import { User } from './user'
const user = new User('é')
const emit = defineEmits<{ save: [id: number] }>()
</script>
<template>
  <p @click="$emit('save', 1)">é {{ user.greet() }}</p>
  <Child :label="user.name" />
</template>
"#;

const CHILD: &str = "<script setup lang=\"ts\">\ndefineProps<{ label: string }>()\n</script>\n<template><b>{{ label }}</b></template>\n";

const USER: &str = "export class User {\n  constructor(readonly name: string) {}\n  greet(): string { return this.name }\n}\n";

const PAGE: &str = "<script>\n  let open = $state(true)\n</script>\n<p>{open}</p>\n";

const CONFIGURATION: &str = r#"{ "compilerOptions": { "strict": true, "target": "es2022", "module": "esnext", "types": [] } }"#;

/// Beside the installed Vue, whose types a component refers to.
const FOLDER: &str = "virtual-navigation";

#[derive(Clone)]
struct Project {
    root: String,
    files: Overlay,
}

impl Project {
    fn new() -> Self {
        let root = spelled(&installed());
        let files = Overlay::new(
            &format!("{root}/{FOLDER}"),
            [
                ("tsconfig.json", CONFIGURATION),
                ("App.vue", APP),
                ("Child.vue", CHILD),
                ("Page.svelte", PAGE),
                ("user.ts", USER),
            ],
        );
        Self { root, files }
    }

    fn start(&self, kind: CompilerKind) -> TypeHost {
        let options = options(&self.root, compiler(kind));
        TypeHost::start(options, self.files.clone()).expect("the host starts")
    }
}

/// Relative paths are taken from the root.
impl FileAccess for Project {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        match Path::new(path).is_absolute() {
            true => self.files.read_file(path),
            false => self.files.read_file(&format!("{}/{path}", self.root)),
        }
    }
}

fn after(source: &str, spot: &str) -> usize {
    let (before, after) = spot.split_once('|').expect("a mark");
    let start = source.find(&format!("{before}{after}")).expect("the spot");
    start + before.len()
}

/// `who kind file:line name`, a target after another.
fn shown(found: &Navigation, project: &Project) -> String {
    let targets = found.targets.iter().map(|target| {
        let place = match &target.location {
            Location::Original(at) => {
                let path = at.path.strip_prefix(&project.root);
                let path = path.unwrap_or(&at.path).trim_start_matches('/');
                let text = &project.files.0[&format!("{}/{path}", project.root)];
                let line = text[..at.range.start].matches('\n').count() + 1;
                let file = path.rsplit('/').next().expect("a name");
                format!("{file}:{line} {}", at.range.slice(text))
            }
            Location::Generated(_) => "generated".to_owned(),
            other => format!("{other:?}"),
        };
        let place = place.trim_end();
        match target.resolved_by {
            ResolvedBy::Bindings => format!("{:?} {place}", target.kind),
            ResolvedBy::TypeHost => format!("by types: {:?} {place}", target.kind),
            other => format!("{other:?}"),
        }
    });
    targets.collect::<Vec<_>>().join("; ")
}

const SPOTS: &[&str] = &[
    "user.|greet",
    "{{ |user",
    "<|Child",
    ":|label",
    "user.|name",
    "|$emit",
    "const |user",
    "|<p",
];

/// What both know is there once, as the bindings have it.
const EXPECTED: &str = "
        user.|greet -> by types: Declaration user.ts:3 greet
        {{ |user -> Binding App.vue:4 user
        <|Child -> Component Child.vue:1
        :|label -> Prop Child.vue:2 label
        user.|name -> by types: Declaration user.ts:2 name
        |$emit -> Declaration App.vue:5 defineEmits<{ save: [id: number] }>(); by types: Declaration generated
        const |user -> by types: Declaration App.vue:4 user
        |<p -> none
";

fn assert_types_are_added(kind: CompilerKind) {
    let project = Project::new();
    let host = project.start(kind);
    let options = NavigateOptions::new().with_types(&host);
    let full = format!("{}/{FOLDER}/App.vue", project.root);
    let answer = |spot: &str, relative: bool| {
        // A relative path is one below the root of the host.
        let input = match relative {
            true => ComponentInput::new("virtual-navigation/App.vue", APP),
            false => ComponentInput::new(&full, APP).with_root(&project.root),
        };
        let found = navigate(&input, after(APP, spot), project.clone(), &options);
        let found = found.expect("a component");
        assert_eq!(found.types, TypeAnswer::Answered, "{spot}");
        for target in &found.targets {
            if let Some(at) = target.location.original() {
                assert_eq!(at.path.starts_with(FOLDER), relative, "{target:?}");
            }
        }
        let shown = match shown(&found, &project) {
            none if none.is_empty() => "none".to_owned(),
            shown => shown,
        };
        format!("{spot} -> {shown}")
    };
    let answers: Vec<_> = SPOTS.iter().map(|spot| answer(spot, false)).collect();
    assert_lines(&answers, EXPECTED);
    assert_eq!(answer("user.|greet", true), answers[0]);
}

#[test]
fn a_classic_type_host_adds_what_the_bindings_do_not_know() {
    assert_types_are_added(CompilerKind::Classic);
}

#[test]
fn a_native_type_host_adds_what_the_bindings_do_not_know() {
    assert_types_are_added(CompilerKind::Native);
}

/// Whatever comes of asking the type host, the bindings answer.
#[test]
fn without_an_answer_of_the_type_host_the_bindings_remain() {
    let project = Project::new();
    let host = project.start(CompilerKind::Classic);
    let app = &format!("{}/{FOLDER}/App.vue", project.root);
    let page = &format!("{}/{FOLDER}/Page.svelte", project.root);
    let edited = &APP.replace("'é'", "'éé'");
    let ask = |path: &str, source: &str, spot: &str, request: RequestOptions| {
        let options = NavigateOptions::new()
            .with_types(&host)
            .with_request(request);
        let input = ComponentInput::new(path, source).with_root(&project.root);
        let found = navigate(&input, after(source, spot), project.clone(), &options);
        let found = found.expect("a component");
        (found.types.clone(), shown(&found, &project))
    };
    let user = "Binding App.vue:4 user".to_owned();
    let none = RequestOptions::new;

    // The host has the text that was saved, and offsets into it differ.
    let other_text = TypeAnswer::Unavailable(Unavailable::OtherText);
    let (types, shown) = ask(app, edited, "{{ |user", none());
    assert_eq!((types, shown), (other_text, user.clone()));

    let (types, shown) = ask(page, PAGE, "{|open", none());
    let open = "Binding Page.svelte:2 open".to_owned();
    assert_eq!((types, shown), (TypeAnswer::Unsupported, open));

    let token = CancelToken::new();
    token.cancel();
    let (types, shown) = ask(app, APP, "{{ |user", none().cancel(&token));
    let cancelled = TypeAnswer::Failed(TypeHostError::Cancelled);
    assert_eq!((types, shown), (cancelled, user));
}

/// The path of a target beside the root starts like one in it, but it is none.
#[test]
fn a_target_beside_the_root_of_the_type_host_keeps_its_full_path() {
    let above = spelled(&installed());
    let app = "<script setup lang=\"ts\">\nimport { User } from '../virtual-app-shared/user'\n\
               const user = new User('a')\n</script>\n<template>{{ user.greet() }}</template>\n";
    let project = Project {
        root: format!("{above}/virtual-app"),
        files: Overlay::new(
            &above,
            [
                ("virtual-app/tsconfig.json", CONFIGURATION),
                ("virtual-app/App.vue", app),
                ("virtual-app-shared/user.ts", USER),
            ],
        ),
    };
    let host = project.start(CompilerKind::Classic);
    let options = NavigateOptions::new().with_types(&host);
    let input = ComponentInput::new("App.vue", app);
    let found = navigate(&input, after(app, "user.|greet"), project.clone(), &options);
    let found = found.expect("a component");

    assert_eq!(found.types, TypeAnswer::Answered);
    let places = found.targets.iter().map(|target| &target.location);
    let places: Vec<_> = places.filter_map(Location::original).collect();
    let paths: Vec<_> = places.iter().map(|at| at.path.as_str()).collect();
    assert_eq!(paths, [format!("{above}/virtual-app-shared/user.ts")]);
    assert_eq!(places[0].range.slice(USER), "greet");
}
