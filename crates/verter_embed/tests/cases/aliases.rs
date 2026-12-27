//! What an import that `paths` or `baseUrl` name leads to, for each way
//! TypeScript has of resolving modules. The gate asks the library for every row
//! and the provider lane asks the installed TypeScript, so both have to give the
//! one answer that is written here.

use serde_json::{json, Value};
use verter_embed::{virtual_project, ComponentInput};

use super::support::Files;

/// The importer, beside the configuration.
pub(super) const IMPORTER: &str = "/w/app/main.ts";

/// The option that chooses the way, if any does.
const MODES: [Option<(&str, &str)>; 11] = [
    Some(("moduleResolution", "classic")),
    Some(("moduleResolution", "node10")),
    Some(("moduleResolution", "bundler")),
    Some(("moduleResolution", "node16")),
    Some(("moduleResolution", "nodenext")),
    Some(("module", "none")),
    Some(("module", "amd")),
    Some(("module", "system")),
    Some(("module", "umd")),
    Some(("module", "commonjs")),
    None,
];

/// What `paths` name for the import, or `baseUrl` when that finds it.
enum Named {
    Paths(&'static [&'static str]),
    /// An import of this path inside the name, and what the patterns that begin
    /// with the name lead to.
    Inside(&'static str, Patterns),
    /// The same with this in front of the name, which makes a path of it.
    Path(&'static str, &'static str, Patterns),
    BaseUrl,
}
use Named::{BaseUrl, Inside, Path, Paths};

/// Patterns, each with its targets.
type Patterns = &'static [(&'static str, &'static [&'static str])];

const ALL: Patterns = &[("/*", &["./src/*"])];
/// One file twice. Only the second target names it with its extension.
const TWICE: Patterns = &[("/*", &["./src/*", "./src/own.js"])];
/// The first is the longer one, but not before its wildcard, which is what counts.
const NARROWER: Patterns = &[("/*/own", &["./src/*/own"]), ("/in/*", &["./out/*"])];
const EXACT: Patterns = &[("/*", &["./src/*"]), ("/own", &["./out"])];

/// Where the import leads without and with an `@types` package for its name.
/// `-` is nowhere, and `@types` is that package.
type Leads = [&'static str; 2];

/// Stands for the modes in which TypeScript treats a directory differently. The
/// library does in every mode what `node10` does: it looks in directories, and
/// for TypeScript there before JavaScript beside them. The documentation lists
/// both as known limits.
const DIRECTORY: Leads = [""; 2];

/// The files there are, and what follows for `classic`, for `node10`, and for
/// every other mode.
#[rustfmt::skip]
const ROWS: [(Named, &[&str], Leads, Leads, Leads); 36] = [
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
    (Paths(&["./own"]), &["own.js", "own/index.d.ts"], DIRECTORY, ["own/index.d.ts"; 2], DIRECTORY),
    (Paths(&["./own.json"]), &["own.json"], ["own.json"; 2], ["own.json"; 2], ["own.json"; 2]),
    (Paths(&["./a.js", "./b.js"]), &["b.js"], ["b.js"; 2], ["b.js"; 2], ["b.js"; 2]),
    (Paths(&["./a", "./b"]), &["a.js", "b.ts"], ["b.ts"; 2], ["b.ts"; 2], ["a.js"; 2]),
    (Inside("/own.js", ALL), &["src/own.js"], ["src/own.js", "@types"], ["src/own.js", "@types"], ["src/own.js"; 2]),
    (Inside("/own.js", ALL), &["src/own.js", "src/own.d.ts"], ["src/own.d.ts"; 2], ["src/own.d.ts"; 2], ["src/own.d.ts"; 2]),
    (Inside("/own.js", ALL), &["src/own.js", "src/own.ts"], ["src/own.ts"; 2], ["src/own.ts"; 2], ["src/own.ts"; 2]),
    (Inside("/own.js", TWICE), &["src/own.js"], ["src/own.js"; 2], ["src/own.js"; 2], ["src/own.js"; 2]),
    (Inside("/own", &[("/*", &["./src/*.js"])]), &["src/own.js", "src/own.d.ts"], ["src/own.js"; 2], ["src/own.js"; 2], ["src/own.js"; 2]),
    (Inside("/in/own", NARROWER), &["src/in/own.ts", "out/own.ts"], ["out/own.ts"; 2], ["out/own.ts"; 2], ["out/own.ts"; 2]),
    (Inside("/in/own", NARROWER), &["src/in/own.ts"], ["-", "@types"], ["-", "@types"], ["-", "@types"]),
    (Inside("/own", EXACT), &["src/own.ts", "out.ts"], ["out.ts"; 2], ["out.ts"; 2], ["out.ts"; 2]),
    (Inside("/own", EXACT), &["src/own.ts"], ["-", "@types"], ["-", "@types"], ["-", "@types"]),
    (BaseUrl, &["own.js"], ["own.js", "@types"], ["own.js", "@types"], ["own.js"; 2]),
    (BaseUrl, &["own.d.ts"], ["own.d.ts"; 2], ["own.d.ts"; 2], ["own.d.ts"; 2]),
    // No pattern is for a relative import, and one may be for an absolute one.
    (Path("./", "/own", ALL), &["own.ts", "src/own.ts"], ["own.ts"; 2], ["own.ts"; 2], ["own.ts"; 2]),
    (Path("/", "/own", ALL), &["src/own.ts"], ["src/own.ts"; 2], ["src/own.ts"; 2], ["src/own.ts"; 2]),
    (Path("./", "/own.css", &[]), &["own.css", "own.d.css.ts"], ["own.d.css.ts"; 2], ["own.d.css.ts"; 2], ["own.d.css.ts"; 2]),
    (Path("./", "/own.css", &[]), &["own.css", "own.css.d.ts"], ["own.css.d.ts"; 2], ["own.css.d.ts"; 2], ["own.css.d.ts"; 2]),
    (Path("./", "/own.css", &[]), &["own.css", "own.css.ts"], ["own.css.ts"; 2], ["own.css.ts"; 2], ["own.css.ts"; 2]),
    (Path("./", "/own.css", &[]), &["own.d.css.ts", "own.css.ts"], ["own.d.css.ts"; 2], ["own.d.css.ts"; 2], ["own.d.css.ts"; 2]),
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
                    Some((_, "classic" | "none" | "amd" | "system" | "umd")) => classic,
                    Some((_, "node10")) => node10,
                    _ => other,
                };
                if *leads == DIRECTORY {
                    continue;
                }
                for (typed, lead) in [false, true].into_iter().zip(leads) {
                    let name = format!("{}{row}", if typed { "typed" } else { "plain" });
                    let directory = format!("/w/app/{name}");
                    let below = |entry: &str| entry.replacen('.', &format!("./{name}"), 1);
                    let (specifier, declarations) = match named {
                        Paths(entries) => {
                            let entries = entries.iter().map(|entry| below(entry));
                            paths[&name] = json!(entries.collect::<Vec<_>>());
                            (name.clone(), "index.d.ts".to_owned())
                        }
                        Inside(inside, patterns) | Path(_, inside, patterns) => {
                            let before = match named {
                                Path(before, ..) => *before,
                                _ => "",
                            };
                            for (pattern, entries) in *patterns {
                                let entries = entries.iter().map(|entry| below(entry));
                                let entries = json!(entries.collect::<Vec<_>>());
                                paths[format!("{before}{name}{pattern}")] = entries;
                            }
                            let stem = inside.trim_start_matches('/').trim_end_matches(".js");
                            (format!("{before}{name}{inside}"), format!("{stem}.d.ts"))
                        }
                        BaseUrl => (format!("{name}/own"), "own.d.ts".to_owned()),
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
            if let Some((option, value)) = mode {
                options[option] = json!(value);
            }
            programs.push(Program {
                name: format!(
                    "{} {}",
                    mode.map_or("unset", |(_, value)| value),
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
