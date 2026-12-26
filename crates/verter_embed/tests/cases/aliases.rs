//! What an import that `paths` or `baseUrl` name leads to, for each way
//! TypeScript has of resolving modules. The gate asks the library for every row
//! and the provider lane asks the installed TypeScript, so both have to give the
//! one answer that is written here.

use serde_json::{json, Value};
use verter_embed::{virtual_project, ComponentInput};

use super::support::Files;

/// The importer, beside the configuration.
pub(super) const IMPORTER: &str = "/w/app/main.ts";

const MODES: [Option<&str>; 6] = [
    Some("classic"),
    Some("node10"),
    Some("bundler"),
    Some("node16"),
    Some("nodenext"),
    None,
];

/// What `paths` name for the import, or `baseUrl` when that finds it.
enum Named {
    Paths(&'static [&'static str]),
    BaseUrl,
}
use Named::{BaseUrl, Paths};

/// Where the import leads without and with an `@types` package for its name.
/// `-` is nowhere, and `@types` is that package.
type Leads = [&'static str; 2];

/// Stands for `classic` where it differs from the library, which looks in
/// directories in every mode. The documentation lists this as a known limit.
const DIRECTORY: Leads = [""; 2];

/// The files there are, and what follows for `classic`, for `node10`, and for
/// every other mode.
#[rustfmt::skip]
const ROWS: [(Named, &[&str], Leads, Leads, Leads); 19] = [
    (Paths(&["./own.js"]), &["own.js"], ["own.js"; 2], ["own.js"; 2], ["own.js"; 2]),
    (Paths(&["./own"]), &["own.js"], ["own.js", "@types"], ["own.js", "@types"], ["own.js"; 2]),
    (Paths(&["./own.js"]), &["own.js", "own.d.ts"], ["own.js"; 2], ["own.js"; 2], ["own.js"; 2]),
    (Paths(&["./own"]), &["own.js", "own.d.ts"], ["own.d.ts"; 2], ["own.d.ts"; 2], ["own.d.ts"; 2]),
    (Paths(&["./own.js"]), &["own.js", "own.ts"], ["own.js"; 2], ["own.js"; 2], ["own.js"; 2]),
    (Paths(&["./own"]), &["own.js", "own.ts"], ["own.ts"; 2], ["own.ts"; 2], ["own.ts"; 2]),
    (Paths(&["./own.js"]), &["own.ts"], ["own.ts"; 2], ["own.ts"; 2], ["own.ts"; 2]),
    (Paths(&["./own"]), &["own.ts"], ["own.ts"; 2], ["own.ts"; 2], ["own.ts"; 2]),
    (Paths(&["./own.js"]), &["own.d.ts"], ["own.d.ts"; 2], ["own.d.ts"; 2], ["own.d.ts"; 2]),
    (Paths(&["./own"]), &["own.d.ts"], ["own.d.ts"; 2], ["own.d.ts"; 2], ["own.d.ts"; 2]),
    (Paths(&["./own.js"]), &[], ["-", "@types"], ["-", "@types"], ["-", "@types"]),
    (Paths(&["./own"]), &[], ["-", "@types"], ["-", "@types"], ["-", "@types"]),
    (Paths(&["./own.js"]), &["own/index.js"], ["-", "@types"], ["-", "@types"], ["-", "@types"]),
    (Paths(&["./own"]), &["own/index.js"], DIRECTORY, ["own/index.js", "@types"], ["own/index.js"; 2]),
    (Paths(&["./own"]), &["own/index.d.ts"], DIRECTORY, ["own/index.d.ts"; 2], ["own/index.d.ts"; 2]),
    (Paths(&["./a.js", "./b.js"]), &["b.js"], ["b.js"; 2], ["b.js"; 2], ["b.js"; 2]),
    (Paths(&["./a", "./b"]), &["a.js", "b.ts"], ["b.ts"; 2], ["b.ts"; 2], ["a.js"; 2]),
    (BaseUrl, &["own.js"], ["own.js", "@types"], ["own.js", "@types"], ["own.js"; 2]),
    (BaseUrl, &["own.d.ts"], ["own.d.ts"; 2], ["own.d.ts"; 2], ["own.d.ts"; 2]),
];

/// One configuration, the files around it, and where each import leads.
pub(super) struct Program {
    pub(super) name: String,
    pub(super) options: Value,
    pub(super) files: Vec<String>,
    /// Each specifier with the file it leads to, or `-`.
    pub(super) expected: Vec<(String, String)>,
}

/// Every row in every mode: one program for the rows with `paths` and one for
/// those with `baseUrl`, which would find files for the others too. Each import
/// has a directory of its own.
pub(super) fn programs() -> Vec<Program> {
    let mut programs = Vec::new();
    for mode in MODES {
        for by_base_url in [false, true] {
            let mut paths = json!({});
            let mut files = Vec::new();
            let mut expected = Vec::new();
            for (row, (named, present, classic, node10, other)) in ROWS.iter().enumerate() {
                if matches!(named, BaseUrl) != by_base_url {
                    continue;
                }
                let leads = match mode {
                    Some("classic") => classic,
                    Some("node10") => node10,
                    _ => other,
                };
                if *leads == DIRECTORY {
                    continue;
                }
                for (typed, lead) in [false, true].into_iter().zip(leads) {
                    let name = format!("{}{row}", if typed { "typed" } else { "plain" });
                    let directory = format!("/w/app/{name}");
                    let (specifier, declarations) = match named {
                        Paths(entries) => {
                            let entries = entries.iter();
                            let entries =
                                entries.map(|entry| entry.replacen('.', &format!("./{name}"), 1));
                            paths[&name] = json!(entries.collect::<Vec<_>>());
                            (name.clone(), "index.d.ts")
                        }
                        BaseUrl => (format!("{name}/own"), "own.d.ts"),
                    };
                    files.extend(present.iter().map(|file| format!("{directory}/{file}")));
                    let declarations = format!("/w/app/node_modules/@types/{name}/{declarations}");
                    if typed {
                        files.push(declarations.clone());
                    }
                    let target = match *lead {
                        "-" => "-".to_owned(),
                        "@types" => declarations,
                        file => format!("{directory}/{file}"),
                    };
                    expected.push((specifier, target));
                }
            }
            let mut options = if by_base_url {
                json!({ "baseUrl": "." })
            } else {
                json!({ "paths": paths })
            };
            if let Some(mode) = mode {
                options["moduleResolution"] = json!(mode);
            }
            programs.push(Program {
                name: format!(
                    "{} {}",
                    mode.unwrap_or("unset"),
                    if by_base_url { "baseUrl" } else { "paths" }
                ),
                options,
                files,
                expected,
            });
        }
    }
    programs
}

/// Fails with every import that leads elsewhere than its row says.
pub(super) fn assert_leads(program: &Program, found: &[(String, String)]) {
    let differs = |(expected, found): (&(String, String), &(String, String))| {
        (expected != found).then(|| format!("{}: {expected:?}, found {found:?}", program.name))
    };
    assert_eq!(program.expected.len(), found.len(), "{}", program.name);
    let differences: Vec<_> = program
        .expected
        .iter()
        .zip(found)
        .filter_map(differs)
        .collect();
    assert!(differences.is_empty(), "\n{}\n", differences.join("\n"));
}

#[test]
fn an_alias_leads_where_typescript_takes_it_in_every_mode() {
    let mut text = String::new();
    for program in programs() {
        text.clear();
        for (specifier, _) in &program.expected {
            text += &format!("import '{specifier}'\n");
        }
        let config = json!({ "compilerOptions": program.options }).to_string();
        let mut files: Vec<(&'static str, &str)> = vec![("/w/app/tsconfig.json", &config)];
        for file in &program.files {
            files.push((file.clone().leak(), "export {}\n"));
        }
        let main = ComponentInput::new(IMPORTER, &text).with_root("/w");
        let project = virtual_project(&[main], Files::new(files)).expect("a project");
        let found: Vec<_> = project
            .imports
            .iter()
            .filter(|import| import.importer == IMPORTER)
            .map(|import| {
                let target = import.target.as_ref();
                let target = target.map_or("-", |target| &*target.file_name);
                (import.specifier.clone(), target.to_owned())
            })
            .collect();
        assert_leads(&program, &found);
    }
}
