use verter_session_query::resolution::normalize_canonical_id;

use super::TypeReferences;
use crate::filesystem::{FilesystemOptions, FilesystemWorkspace};
use crate::traits::WorkspaceRead;

/// The type roots are those of the configuration that sets them, relative
/// to it. An installed package comes after them for a file's own reference, and
/// for an entry of `types` only where no configuration sets type roots.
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
        ("silent/tsconfig.json", "{}"),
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
    ] {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let ws = FilesystemWorkspace::new(FilesystemOptions::default());
    let root = normalize_canonical_id(&root.to_string_lossy());
    let rooted = "base/typings/both/index.d.ts";
    let scoped = "node_modules/@types/scope__name/index.d.ts";
    let (own, late) = ("node_modules/both/own.d.ts", "node_modules/late/own.d.ts");
    let declared = "node_modules/@types/both/index.d.ts";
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
    ] {
        let config = format!("{root}/{project}/tsconfig.json");
        let references = TypeReferences::new(&ws, Some(&config));
        let entry = references.resolve_entry(&ws, name);
        let reference = references.resolve(&ws, &format!("{root}/{project}/main.ts"), name);
        let expected = [configured, referred].map(|path| {
            let path = format!("{root}/{}", path?);
            Some(ws.realpath(&path).unwrap_or(path))
        });
        assert_eq!([entry, reference], expected, "{name} in {project}");
    }
}
