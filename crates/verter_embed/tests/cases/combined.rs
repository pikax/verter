//! Programs that share files, each by itself and together with the others.
//!
//! The imports of each program are written here in full. The gate holds the
//! library to them for every program alone and for the programs combined, in
//! every order. The provider lane holds the installed TypeScript to the same
//! tables, so an answer that is wrong in every combination still fails.

use verter_embed::{virtual_project, virtual_projects, ComponentInput, VirtualProject};

use super::support::Files;
use super::virtual_code::imports;

/// A component or a module that starts a program.
#[derive(Clone, Copy)]
pub(super) struct Input {
    path: &'static str,
    root: &'static str,
    script: &'static str,
}

/// Both of these belong to `/w/app/tsconfig.json`, and their roots differ.
const A: Input = Input {
    path: "/w/app/A.vue",
    root: "/w/app",
    script: "import '../lib/helper'\nimport './deep/helper'\nimport 'dep'\nimport '@/leaf'\n",
};
const B: Input = Input {
    path: "/w/app/deep/B.vue",
    root: "/w",
    script: "import '../../lib/helper'\nimport './helper'\nimport 'dep'\nimport '@/leaf'\n",
};
/// This one belongs to the configuration between `B` and its own.
const NESTED: Input = Input {
    path: "/w/app/deep/other.ts",
    root: "/w",
    script: "import '../../lib/helper'\nimport './helper'\nimport 'dep'\nimport '@/leaf'\n",
};
/// This one alone leads to `late` inside its own root, and has no `up` there.
/// `D` leads there as well, by a file that is outside of both roots.
const C: Input = Input {
    path: "/w/app/C.vue",
    root: "/w/app",
    script: "import './late'\n",
};
const D: Input = Input {
    path: "/w/app/deep/D.vue",
    root: "/w",
    script: "import '../../../far/way'\n",
};

const APP: &str = "/w/app/tsconfig.json";
const DEEP: &str = "/w/app/deep/tsconfig.json";

const HELPER: &str = "/// <reference types=\"@/ambient\" />\nimport '@/leaf'\nexport * from './Part.vue'\nexport const helper = 1\n";
const PART: &str = "import '@/leaf'\n";

/// The files beside the inputs, a component by its script alone. Each
/// configuration in the way gives `@` a directory of its own.
#[rustfmt::skip]
const FILES: [(&str, &str); 29] = [
    (APP, r#"{ "files": ["A.vue", "deep/B.vue", "C.vue", "deep/D.vue"], "references": [{ "path": "../ref" }], "compilerOptions": { "paths": { "@/*": ["./right/*"] } } }"#),
    (DEEP, r#"{ "files": ["other.ts"], "compilerOptions": { "paths": { "@/*": ["./wrong/*"] } } }"#),
    // Of a project the program refers to, which is another program.
    ("/w/ref/tsconfig.json", r#"{ "compilerOptions": { "composite": true, "paths": { "@ref/*": ["./src/*"] } } }"#),
    ("/w/ref/src/leaf.ts", "export {}\n"),
    // Around the helper alone, which it covers.
    ("/w/lib/tsconfig.json", COVERS_ALL),
    ("/w/app/node_modules/dep/tsconfig.json", COVERS_ALL),
    ("/w/tsconfig.json", COVERS_ALL),
    ("/w/lib/helper.ts", HELPER),
    ("/w/lib/Part.vue", PART),
    ("/w/app/deep/helper.ts", HELPER),
    ("/w/app/deep/Part.vue", PART),
    ("/w/app/node_modules/dep/index.d.ts", "import '@/leaf'\nexport declare const dep: 1\n"),
    ("/w/app/right/leaf.ts", "import '@/next'\nimport '@ref/leaf'\nexport {}\n"),
    ("/w/app/right/next.ts", "export {}\n"),
    ("/w/app/right/ambient.d.ts", "declare const right: 1\n"),
    ("/w/app/deep/wrong/leaf.ts", "import '@/next'\nimport '@/only'\nexport {}\n"),
    ("/w/app/deep/wrong/next.ts", "export {}\n"),
    ("/w/app/deep/wrong/only.ts", "export {}\n"),
    ("/w/app/deep/wrong/ambient.d.ts", "declare const wrong: 1\n"),
    ("/w/lib/wrong/leaf.ts", "export {}\n"),
    ("/w/lib/wrong/next.ts", "export {}\n"),
    ("/w/lib/wrong/ambient.d.ts", "declare const wrong: 1\n"),
    ("/w/wrong/leaf.ts", "export {}\n"),
    ("/w/wrong/next.ts", "export {}\n"),
    ("/w/app/node_modules/dep/wrong/leaf.ts", "export {}\n"),
    ("/far/way.ts", "import '../w/app/late'\n"),
    ("/w/app/late.ts", "import 'up'\nimport '@/next'\nexport {}\n"),
    ("/w/node_modules/up/index.d.ts", "import './more'\nexport declare const up: 1\n"),
    ("/w/node_modules/up/more.d.ts", "export {}\n"),
];
const COVERS_ALL: &str = r#"{ "compilerOptions": { "paths": { "@/*": ["./wrong/*"] } } }"#;

/// What only the first input imports, only the second, and what both lead to.
const OF_A: &str = "
/w/app/A.vue.ts ../lib/helper -> /w/lib/helper.ts
/w/app/A.vue.ts ./deep/helper -> /w/app/deep/helper.ts
/w/app/A.vue.ts @/leaf -> /w/app/right/leaf.ts
/w/app/A.vue.ts dep -> /w/app/node_modules/dep/index.d.ts (package)
";
const OF_B: &str = "
/w/app/deep/B.vue.ts ../../lib/helper -> /w/lib/helper.ts
/w/app/deep/B.vue.ts ./helper -> /w/app/deep/helper.ts
/w/app/deep/B.vue.ts @/leaf -> /w/app/right/leaf.ts
/w/app/deep/B.vue.ts dep -> /w/app/node_modules/dep/index.d.ts (package)
";
const OF_BOTH: &str = "
/w/app/deep/Part.vue.ts @/leaf -> /w/app/right/leaf.ts
/w/app/deep/helper.ts ./Part.vue -> /w/app/deep/Part.vue.ts
/w/app/deep/helper.ts @/ambient -> -
/w/app/deep/helper.ts @/leaf -> /w/app/right/leaf.ts
/w/app/node_modules/dep/index.d.ts @/leaf -> /w/app/right/leaf.ts
/w/app/right/leaf.ts @/next -> /w/app/right/next.ts
/w/app/right/leaf.ts @ref/leaf -> -
/w/lib/Part.vue.ts @/leaf -> /w/app/right/leaf.ts
/w/lib/helper.ts ./Part.vue -> /w/lib/Part.vue.ts
/w/lib/helper.ts @/ambient -> -
/w/lib/helper.ts @/leaf -> /w/app/right/leaf.ts
";
/// The same shared files in the program of the nested configuration.
const OF_NESTED: &str = "
/w/app/deep/Part.vue.ts @/leaf -> /w/app/deep/wrong/leaf.ts
/w/app/deep/helper.ts ./Part.vue -> /w/app/deep/Part.vue.ts
/w/app/deep/helper.ts @/ambient -> -
/w/app/deep/helper.ts @/leaf -> /w/app/deep/wrong/leaf.ts
/w/app/deep/other.ts ../../lib/helper -> /w/lib/helper.ts
/w/app/deep/other.ts ./helper -> /w/app/deep/helper.ts
/w/app/deep/other.ts @/leaf -> /w/app/deep/wrong/leaf.ts
/w/app/deep/other.ts dep -> /w/app/node_modules/dep/index.d.ts (package)
/w/app/deep/wrong/leaf.ts @/next -> /w/app/deep/wrong/next.ts
/w/app/deep/wrong/leaf.ts @/only -> /w/app/deep/wrong/only.ts
/w/app/node_modules/dep/index.d.ts @/leaf -> /w/app/deep/wrong/leaf.ts
/w/lib/Part.vue.ts @/leaf -> /w/app/deep/wrong/leaf.ts
/w/lib/helper.ts ./Part.vue -> /w/lib/Part.vue.ts
/w/lib/helper.ts @/ambient -> -
/w/lib/helper.ts @/leaf -> /w/app/deep/wrong/leaf.ts
";
const OF_C_AND_D: &str = "
/far/way.ts ../w/app/late -> /w/app/late.ts
/w/app/C.vue.ts ./late -> /w/app/late.ts
/w/app/deep/D.vue.ts ../../../far/way -> /far/way.ts
/w/app/late.ts @/next -> /w/app/right/next.ts
/w/app/late.ts up -> /w/node_modules/up/index.d.ts (package)
/w/node_modules/up/index.d.ts ./more -> /w/node_modules/up/more.d.ts (package)
";

/// One program: its inputs, and every import it has to have.
pub(super) struct Program {
    pub(super) configuration: &'static str,
    inputs: &'static [Input],
    imports: &'static [&'static str],
}

const A_ALONE: Program = Program {
    configuration: APP,
    inputs: &[A],
    imports: &[OF_A, OF_BOTH],
};
const B_ALONE: Program = Program {
    configuration: APP,
    inputs: &[B],
    imports: &[OF_B, OF_BOTH],
};
const A_AND_B: Program = Program {
    configuration: APP,
    inputs: &[A, B],
    imports: &[OF_A, OF_B, OF_BOTH],
};
const B_AND_A: Program = Program {
    configuration: APP,
    inputs: &[B, A],
    imports: &[OF_A, OF_B, OF_BOTH],
};
const NESTED_ALONE: Program = Program {
    configuration: DEEP,
    inputs: &[NESTED],
    imports: &[OF_NESTED],
};
const C_AND_D: Program = Program {
    configuration: APP,
    inputs: &[C, D],
    imports: &[OF_C_AND_D],
};
const D_AND_C: Program = Program {
    configuration: APP,
    inputs: &[D, C],
    imports: &[OF_C_AND_D],
};

pub(super) fn programs() -> [Program; 7] {
    [
        A_ALONE,
        B_ALONE,
        A_AND_B,
        B_AND_A,
        NESTED_ALONE,
        C_AND_D,
        D_AND_C,
    ]
}

/// The name a program knows the file at `path` by.
fn name(path: &str) -> String {
    let document = if path.ends_with(".vue") { ".ts" } else { "" };
    format!("{path}{document}")
}

/// Every file as a TypeScript program reads it, the inputs among them.
pub(super) fn typescript_files() -> Vec<(String, &'static str)> {
    let inputs = [A, B, C, D, NESTED].map(|input| (input.path, input.script));
    let files = FILES.into_iter().chain(inputs);
    files.map(|(path, text)| (name(path), text)).collect()
}

/// The text of the file at `path`, whose script is `script`.
fn text(path: &str, script: &str) -> String {
    if path.ends_with(".vue") {
        format!("<script setup lang=\"ts\">\n{script}</script>\n<template><p/></template>")
    } else {
        script.to_owned()
    }
}

fn files() -> Files {
    let texts = FILES.map(|(path, script)| (path, text(path, script)));
    Files::new(texts.iter().map(|(path, text)| (*path, text.as_str())))
}

/// What `inputs` give, one project for each configuration they belong to.
fn projects(inputs: &[Input]) -> Vec<VirtualProject> {
    let texts: Vec<_> = inputs
        .iter()
        .map(|input| text(input.path, input.script))
        .collect();
    let inputs: Vec<_> = inputs
        .iter()
        .zip(&texts)
        .map(|(input, text)| ComponentInput::new(input.path, text).with_root(input.root))
        .collect();
    let projects = virtual_projects(&inputs, files()).expect("the projects");
    if let [only] = &projects[..] {
        let project = virtual_project(&inputs, files());
        assert_eq!(project.as_ref(), Ok(only));
    }
    projects
}

impl Program {
    pub(super) fn roots(&self) -> Vec<String> {
        self.inputs.iter().map(|input| name(input.path)).collect()
    }

    /// Whether these are the imports of the program, each once, in any order.
    #[track_caller]
    pub(super) fn assert_imports(&self, found: &[String]) {
        let lines = self.imports.iter().flat_map(|table| table.lines());
        let mut expected: Vec<_> = lines.filter(|line| !line.is_empty()).collect();
        let mut found: Vec<_> = found.iter().map(String::as_str).collect();
        expected.sort_unstable();
        found.sort_unstable();
        assert!(
            found == expected,
            "{:?}\n--- expected\n{}\n--- found\n{}\n",
            self.roots(),
            expected.join("\n"),
            found.join("\n")
        );
    }

    /// Whether `project` is this program, with nothing of another one.
    #[track_caller]
    fn assert_is(&self, project: &VirtualProject) {
        assert_eq!(project.configuration.as_deref(), Some(self.configuration));
        assert_eq!(project.roots, self.roots());
        self.assert_imports(&imports(project));
    }
}

/// A program has one set of options, and TypeScript resolves everything in it
/// with those. So which configuration lies nearest to a file, and which input
/// leads to it, decide nothing.
#[test]
fn every_import_of_a_program_is_resolved_with_the_configuration_of_the_program() {
    for program in programs() {
        let projects = projects(program.inputs);
        let [project] = &projects[..] else {
            panic!("{:?}: {} projects", program.roots(), projects.len());
        };
        program.assert_is(project);
    }
    for both in [[A_AND_B, B_AND_A], [C_AND_D, D_AND_C]] {
        let [one, other] = both.map(|program| {
            let mut project = projects(program.inputs).remove(0);
            project.roots.sort();
            project
        });
        assert_eq!(one, other, "the order of the inputs decides something");
    }
}

/// Which root a file belongs to can turn out only after its imports were looked
/// up, as `B` leads to `helper` from outside the root of `A`. It is looked up
/// within that root until then. If `A` turns out to lead there too, nothing
/// above was asked for. If not, `helper` has no bound, and the look within the
/// root, which found no `dep`, is no part of the project.
#[test]
fn a_file_that_moves_out_of_a_root_keeps_nothing_of_the_look_before() {
    let texts = [
        ("/w/a/A.vue", "import '../b/x'\n"),
        ("/w/a/Alone.vue", "export {}\n"),
        ("/w/b/B.vue", "import '../a/helper'\n"),
        ("/w/b/x.ts", "import './y'\n"),
        ("/w/b/y.ts", "import '../a/helper'\n"),
        ("/w/a/helper.ts", "import 'dep'\nimport './near'\n"),
        ("/w/a/near.ts", "export {}\n"),
        ("/w/node_modules/dep/index.d.ts", "import './more'\n"),
        ("/w/node_modules/dep/more.d.ts", "export {}\n"),
    ]
    .map(|(path, script)| (path, text(path, script)));
    let files = || Files::new(texts.iter().map(|(path, text)| (*path, text.as_str())));
    let [a, alone, b] = [
        ("/w/a", &texts[0]),
        ("/w/a", &texts[1]),
        ("/w/b", &texts[2]),
    ]
    .map(|(root, (path, text))| ComponentInput::new(path, text).with_root(root));
    let within: (&[&str], &[&str]) = (
        &[
            "/w/a/A.vue.ts ../b/x -> /w/b/x.ts",
            "/w/a/helper.ts ./near -> /w/a/near.ts",
            "/w/a/helper.ts dep -> -",
            "/w/b/B.vue.ts ../a/helper -> /w/a/helper.ts",
            "/w/b/x.ts ./y -> /w/b/y.ts",
            "/w/b/y.ts ../a/helper -> /w/a/helper.ts",
        ],
        &["/w/a/helper.ts", "/w/a/near.ts", "/w/b/x.ts", "/w/b/y.ts"],
    );
    let without: (&[&str], &[&str]) = (
        &[
            "/w/a/helper.ts ./near -> /w/a/near.ts",
            "/w/a/helper.ts dep -> /w/node_modules/dep/index.d.ts (package)",
            "/w/b/B.vue.ts ../a/helper -> /w/a/helper.ts",
            "/w/node_modules/dep/index.d.ts ./more -> /w/node_modules/dep/more.d.ts (package)",
        ],
        &[
            "/w/a/helper.ts",
            "/w/a/near.ts",
            "/w/node_modules/dep/index.d.ts",
            "/w/node_modules/dep/more.d.ts",
        ],
    );
    for (inputs, (expected, holds), looks_above) in [
        ([a, b], within, false),
        ([b, a], within, false),
        ([alone, b], without, true),
        ([b, alone], without, true),
    ] {
        let project = virtual_project(&inputs, files()).expect("the project");
        let mut found = imports(&project);
        found.sort_unstable();
        assert_eq!(found, expected);
        let held: Vec<_> = project.files.iter().map(|file| &*file.path).collect();
        assert_eq!(held, holds);
        let mut asked = project.requested_files.iter();
        let above = asked.any(|asked| asked.path == "/w/node_modules/dep/index.d.ts");
        assert_eq!(above, looks_above);
    }
}

/// What a program finds is the same whether or not one of another configuration
/// is made in the same call, before it or after it.
#[test]
fn programs_of_two_configurations_take_nothing_from_each_other() {
    let cases: [(&[Input], [Program; 2]); 10] = [
        (&[A, NESTED], [A_ALONE, NESTED_ALONE]),
        (&[NESTED, A], [NESTED_ALONE, A_ALONE]),
        (&[B, NESTED], [B_ALONE, NESTED_ALONE]),
        (&[NESTED, B], [NESTED_ALONE, B_ALONE]),
        (&[A, B, NESTED], [A_AND_B, NESTED_ALONE]),
        (&[A, NESTED, B], [A_AND_B, NESTED_ALONE]),
        (&[B, A, NESTED], [B_AND_A, NESTED_ALONE]),
        (&[B, NESTED, A], [B_AND_A, NESTED_ALONE]),
        (&[NESTED, A, B], [NESTED_ALONE, A_AND_B]),
        (&[NESTED, B, A], [NESTED_ALONE, B_AND_A]),
    ];
    for (inputs, programs) in cases {
        let combined = projects(inputs);
        assert_eq!(combined.len(), programs.len());
        for (program, mut project) in programs.iter().zip(combined) {
            program.assert_is(&project);
            // The rest of it is what its own inputs give, but for the paths the
            // other program asked for. An input is given and never asked for.
            let alone = projects(program.inputs).remove(0);
            for asked in &alone.requested_files {
                let given = inputs.iter().any(|input| input.path == asked.path);
                assert!(
                    given || project.requested_files.contains(asked),
                    "{asked:?}"
                );
            }
            project.requested_files.clone_from(&alone.requested_files);
            assert_eq!(project, alone);
        }
    }
}
