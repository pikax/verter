use verter_session_query::resolution::normalize_canonical_id;

use super::TypeReferences;
use crate::filesystem::{FilesystemOptions, FilesystemWorkspace};
use crate::snapshot_builder::configured_ide_project;
use crate::traits::{WorkspaceAccess, WorkspaceRead};

/// The type roots are those of the configuration that sets them, relative
/// to it. An installed package comes after them for a file's own reference, and
/// for an entry of `types` only where no configuration sets type roots.
///
/// A name stands for declarations or for nothing: a package that has only code
/// to run leaves it to the next place, and `paths` are for imports alone.
#[test]
fn a_type_reference_is_looked_up_in_the_effective_type_roots_first() {
    let directory = tempfile::TempDir::new().unwrap();
    let root = directory.path();
    for (path, text) in [
        (
            "base/tsconfig.json",
            r#"{ "compilerOptions": { "typeRoots": ["./typings", "../node_modules/@types"] } }"#,
        ),
        (
            "app/tsconfig.json",
            r#"{ "extends": "../base/tsconfig.json" }"#,
        ),
        (
            "none/tsconfig.json",
            r#"{ "extends": "../base/tsconfig.json", "compilerOptions": { "typeRoots": [] } }"#,
        ),
        (
            "silent/tsconfig.json",
            r#"{ "compilerOptions": { "paths": { "@/*": ["./mapped/*"], "bare": ["./mapped/bare"] } } }"#,
        ),
        ("silent/mapped/bare.d.ts", ""),
        ("silent/near.d.ts", ""),
        ("silent/near.js", ""),
        ("silent/code.js", ""),
        ("base/typings/both/index.d.ts", ""),
        ("base/typings/file.d.ts", ""),
        ("base/typings/file/index.d.ts", ""),
        (
            "base/typings/named/package.json",
            r#"{ "types": "./lib/main" }"#,
        ),
        ("base/typings/named/lib/main.d.ts", ""),
        ("base/typings/named/index.d.ts", ""),
        (
            "node_modules/both/package.json",
            r#"{ "types": "own.d.ts" }"#,
        ),
        ("node_modules/both/own.d.ts", ""),
        ("node_modules/@types/both/index.d.ts", ""),
        ("node_modules/@types/scope__name/index.d.ts", ""),
        (
            "node_modules/late/package.json",
            r#"{ "types": "own.d.ts" }"#,
        ),
        ("node_modules/late/own.d.ts", ""),
        // Code alone, at the package and at one inside the project.
        ("node_modules/run/package.json", r#"{ "main": "main.js" }"#),
        ("node_modules/run/main.js", ""),
        (
            "node_modules/split/package.json",
            r#"{ "main": "main.js" }"#,
        ),
        ("node_modules/split/main.js", ""),
        ("node_modules/split/typed/index.d.ts", ""),
        ("node_modules/@types/split/sub.d.ts", ""),
        ("silent/node_modules/late/index.js", ""),
        // What is beside the main file declares it.
        (
            "node_modules/beside/package.json",
            r#"{ "main": "lib/main.mjs" }"#,
        ),
        ("node_modules/beside/lib/main.mjs", ""),
        ("node_modules/beside/lib/main.d.mts", ""),
        (
            "node_modules/exporting/package.json",
            r#"{ "types": "hidden.d.ts", "exports": {
                ".": "./main.js",
                "./client": { "types": "./types/client.d.ts", "default": "./client.js" },
                "./run": "./run.js"
            } }"#,
        ),
        ("node_modules/exporting/hidden.d.ts", ""),
        ("node_modules/exporting/main.js", ""),
        ("node_modules/exporting/client.js", ""),
        ("node_modules/exporting/run.js", ""),
        ("node_modules/exporting/types/client.d.ts", ""),
    ] {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let ws = FilesystemWorkspace::new(FilesystemOptions::default());
    let root = normalize_canonical_id(&root.to_string_lossy());
    let project = |name: &str| {
        let directory = format!("{root}/{name}");
        let config = format!("{directory}/tsconfig.json");
        configured_ide_project(&ws, directory, root.clone(), &config)
    };
    ws.configure_resolver(["app", "none", "silent"].map(project).to_vec());
    let rooted = "base/typings/both/index.d.ts";
    let scoped = "node_modules/@types/scope__name/index.d.ts";
    let (own, late) = ("node_modules/both/own.d.ts", "node_modules/late/own.d.ts");
    let declared = "node_modules/@types/both/index.d.ts";
    let split = "node_modules/@types/split/sub.d.ts";
    let typed = "node_modules/split/typed/index.d.ts";
    let beside = "node_modules/beside/lib/main.d.mts";
    let client = "node_modules/exporting/types/client.d.ts";
    let near = "silent/near.d.ts";
    for (project, name, configured, referred) in [
        ("app", "both", Some(rooted), Some(rooted)),
        (
            "app",
            "file",
            Some("base/typings/file.d.ts"),
            Some("base/typings/file.d.ts"),
        ),
        (
            "app",
            "named",
            Some("base/typings/named/lib/main.d.ts"),
            Some("base/typings/named/lib/main.d.ts"),
        ),
        ("app", "@scope/name", Some(scoped), Some(scoped)),
        ("app", "late", None, Some(late)),
        ("app", "lost", None, None),
        ("none", "both", None, Some(own)),
        ("silent", "both", Some(declared), Some(declared)),
        ("silent", "late", Some(late), Some(late)),
        ("silent", "@/bare", None, None),
        ("silent", "bare", None, None),
        ("silent", "run", None, None),
        ("silent", "split/sub", Some(split), Some(split)),
        ("silent", "split/typed", Some(typed), Some(typed)),
        ("silent", "beside", Some(beside), Some(beside)),
        ("silent", "exporting", None, None),
        ("silent", "exporting/client", Some(client), Some(client)),
        ("silent", "exporting/run", None, None),
        ("silent", "exporting/hidden", None, None),
        ("silent", "./near", Some(near), Some(near)),
        ("silent", "./code", None, None),
    ] {
        let config = format!("{root}/{project}/tsconfig.json");
        let references = TypeReferences::new(&ws, Some(&config));
        let main = format!("{root}/{project}/main.ts");
        let entry = references.resolve_entry(&ws, &root, name);
        let reference = references.resolve(&ws, &root, &main, name);
        let expected = [configured, referred].map(|path| {
            let path = format!("{root}/{}", path?);
            Some(ws.realpath(&path).unwrap_or(path))
        });
        assert_eq!([entry, reference], expected, "{name} in {project}");
    }
}
