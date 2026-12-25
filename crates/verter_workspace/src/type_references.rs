//! Which file a type reference names: an entry of a configuration's `types`, or
//! a `/// <reference types="…" />`.
//!
//! TypeScript looks in the configured `typeRoots` first and only then for an
//! installed package, which is not how it resolves an import.

use verter_session_query::resolution::{
    join_paths, ResolutionContext, ResolvePhase, ResolveRequestKind,
};

use crate::config::load_type_roots;
use crate::package_index::declarations_package;
use crate::traits::WorkspaceRead;

/// How the type references of one configuration's programs are resolved.
#[derive(Debug, Clone, Default)]
pub struct TypeReferences {
    config: Option<String>,
    /// The directories of the effective `typeRoots`, when that is set. An empty
    /// list leaves no directory to look in first.
    roots: Option<Vec<String>>,
}

impl TypeReferences {
    /// Those of the programs of the configuration at `config`, read from `ws`.
    pub fn new(ws: &dyn WorkspaceRead, config: Option<&str>) -> Self {
        Self {
            config: config.map(str::to_owned),
            roots: config.and_then(|config| load_type_roots(ws, config)),
        }
    }

    /// The canonical id of the file `name` stands for in the file `importer`.
    pub fn resolve(&self, ws: &dyn WorkspaceRead, importer: &str, name: &str) -> Option<String> {
        let context = ResolutionContext {
            phase: ResolvePhase::ProviderGraph,
            kind: ResolveRequestKind::TypeImport,
        };
        let installed = |importer: &str, package: &str| {
            let found = ws.resolve_import(importer, package, context)?;
            Some(found.source_id)
        };
        let declarations = declarations_package(name);
        let first = match &self.roots {
            Some(roots) => roots.iter().find_map(|root| declared_in(ws, root, name)),
            // Unless configured, the roots are the `node_modules/@types` from
            // the configuration upward.
            None => installed(self.config.as_deref().unwrap_or(importer), &declarations),
        };
        first
            .or_else(|| installed(importer, name))
            .or_else(|| installed(importer, &declarations))
    }
}

/// The declarations of `name` in the type root `root`: a file, or a directory
/// that is a package or has an `index.d.ts`.
fn declared_in(ws: &dyn WorkspaceRead, root: &str, name: &str) -> Option<String> {
    let entry = if root.ends_with("/node_modules/@types") {
        let package = declarations_package(name);
        join_paths(root, package.strip_prefix("@types/").unwrap_or(&package))
    } else {
        join_paths(root, name)
    };
    let file = |path: String| ws.file_exists(&path).then_some(path);
    let packaged = || {
        let manifest = ws.read_package_manifest(&join_paths(&entry, "package.json"))?;
        let named = manifest.typings.or(manifest.types).or(manifest.main)?;
        let target = join_paths(&entry, &named);
        if is_typescript(&target) {
            if let Some(found) = file(target.clone()) {
                return Some(found);
            }
        }
        let stem = [".js", ".jsx"]
            .iter()
            .find_map(|extension| target.strip_suffix(extension));
        for stem in [stem.unwrap_or(&target), &join_paths(&target, "index")] {
            for extension in [".ts", ".tsx", ".d.ts"] {
                if let Some(found) = file(format!("{stem}{extension}")) {
                    return Some(found);
                }
            }
        }
        None
    };
    let found = file(format!("{entry}.d.ts"))
        .or_else(packaged)
        .or_else(|| file(join_paths(&entry, "index.d.ts")))?;
    Some(ws.realpath(&found).unwrap_or(found))
}

fn is_typescript(path: &str) -> bool {
    [".ts", ".tsx", ".mts", ".cts"]
        .iter()
        .any(|extension| path.ends_with(extension))
}

#[cfg(test)]
mod tests {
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
}
