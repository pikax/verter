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
            r#"{ "compilerOptions": { "typeRoots": ["./typings", "../node_modules/@types", "./@types"] } }"#,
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
        // Null takes back what the base sets.
        (
            "unset/tsconfig.json",
            r#"{ "extends": "../base/tsconfig.json", "compilerOptions": { "typeRoots": null } }"#,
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
        ("base/typings/theme.d.css.ts", ""),
        // Only installed packages have a name without a scope there.
        ("base/@types/@scope/here/index.d.ts", ""),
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
        (
            "node_modules/typings/package.json",
            r#"{ "typings": "./typings.d.ts", "types": "./types.d.ts" }"#,
        ),
        ("node_modules/typings/typings.d.ts", ""),
        ("node_modules/typings/types.d.ts", ""),
        // A source for the types, by its name and by that of what is made of it.
        (
            "node_modules/source/package.json",
            r#"{ "types": "./src/main.ts" }"#,
        ),
        ("node_modules/source/src/main.ts", ""),
        (
            "node_modules/jsx/package.json",
            r#"{ "types": "./src/main.js" }"#,
        ),
        ("node_modules/jsx/src/main.tsx", ""),
        (
            "node_modules/folder/package.json",
            r#"{ "types": "./lib" }"#,
        ),
        ("node_modules/folder/lib/index.d.ts", ""),
        (
            "node_modules/fallback/package.json",
            r#"{ "main": "main.js" }"#,
        ),
        ("node_modules/fallback/main.js", ""),
        ("node_modules/fallback/index.d.ts", ""),
        ("node_modules/@types/node/fs.d.ts", ""),
        (
            "node_modules/listed/package.json",
            r#"{ "exports": ["./gone.d.ts", "./own.d.ts"] }"#,
        ),
        ("node_modules/listed/own.d.ts", ""),
        ("node_modules/listed/inside.d.ts", ""),
        (
            "node_modules/plain/package.json",
            r#"{ "exports": { "types": "./own.d.ts", "default": "./main.js" } }"#,
        ),
        ("node_modules/plain/own.d.ts", ""),
        ("node_modules/plain/main.js", ""),
        (
            "node_modules/wide/package.json",
            r#"{ "exports": { "./*": "./lib/*.d.ts", "./inner/*": null } }"#,
        ),
        ("node_modules/wide/lib/sub.d.ts", ""),
        ("node_modules/wide/lib/inner/one.d.ts", ""),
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
    ws.configure_resolver(["app", "none", "silent", "unset"].map(project).to_vec());
    let rooted = "base/typings/both/index.d.ts";
    let scoped = "node_modules/@types/scope__name/index.d.ts";
    let (own, late) = ("node_modules/both/own.d.ts", "node_modules/late/own.d.ts");
    let declared = "node_modules/@types/both/index.d.ts";
    let split = "node_modules/@types/split/sub.d.ts";
    let typed = "node_modules/split/typed/index.d.ts";
    let beside = "node_modules/beside/lib/main.d.mts";
    let client = "node_modules/exporting/types/client.d.ts";
    let near = "silent/near.d.ts";
    let theme = "base/typings/theme.d.css.ts";
    let here = "base/@types/@scope/here/index.d.ts";
    let typings = "node_modules/typings/typings.d.ts";
    let (source, jsx) = (
        "node_modules/source/src/main.ts",
        "node_modules/jsx/src/main.tsx",
    );
    let folder = "node_modules/folder/lib/index.d.ts";
    let fallback = "node_modules/fallback/index.d.ts";
    let (listed, plain) = (
        "node_modules/listed/own.d.ts",
        "node_modules/plain/own.d.ts",
    );
    let wide = "node_modules/wide/lib/sub.d.ts";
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
        ("app", "@scope/here", Some(here), Some(here)),
        ("app", "theme.css", Some(theme), Some(theme)),
        ("app", "late", None, Some(late)),
        ("app", "lost", None, None),
        ("none", "both", None, Some(own)),
        ("unset", "both", Some(declared), Some(declared)),
        ("unset", "late", Some(late), Some(late)),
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
        ("silent", "typings", Some(typings), Some(typings)),
        ("silent", "source", Some(source), Some(source)),
        ("silent", "jsx", Some(jsx), Some(jsx)),
        ("silent", "folder", Some(folder), Some(folder)),
        ("silent", "fallback", Some(fallback), Some(fallback)),
        ("silent", "node:fs", None, None),
        ("silent", "listed", Some(listed), Some(listed)),
        ("silent", "listed/inside", None, None),
        ("silent", "plain", Some(plain), Some(plain)),
        ("silent", "wide/sub", Some(wide), Some(wide)),
        ("silent", "wide/inner/one", None, None),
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
