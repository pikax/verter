use verter_session_query::resolution::normalize_canonical_id;

use super::TypeReferences;
use crate::filesystem::{FilesystemOptions, FilesystemWorkspace};
use crate::traits::WorkspaceRead;

/// The type roots are those of the configuration that sets them, relative
/// to it, and an installed package of the same name comes after them.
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
    for (project, name, expected) in [
        ("app", "both", Some("base/typings/both/index.d.ts")),
        ("app", "file", Some("base/typings/file.d.ts")),
        ("app", "named", Some("base/typings/named/lib/main.d.ts")),
        (
            "app",
            "@scope/name",
            Some("node_modules/@types/scope__name/index.d.ts"),
        ),
        ("app", "late", Some("node_modules/late/own.d.ts")),
        ("app", "lost", None),
        ("none", "both", Some("node_modules/both/own.d.ts")),
        (
            "silent",
            "both",
            Some("node_modules/@types/both/index.d.ts"),
        ),
    ] {
        let config = format!("{root}/{project}/tsconfig.json");
        let references = TypeReferences::new(&ws, Some(&config));
        let found = references.resolve(&ws, &format!("{root}/{project}/main.ts"), name);
        let expected = expected.map(|path| {
            let path = format!("{root}/{path}");
            ws.realpath(&path).unwrap_or(path)
        });
        assert_eq!(found, expected, "{name} in {project}");
    }
}
