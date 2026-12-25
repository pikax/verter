//! Which file a type reference names: an entry of a configuration's `types`, or
//! a `/// <reference types="…" />`.
//!
//! TypeScript looks in the `typeRoots` first, which is not how it resolves an
//! import. After them it looks for an installed package, except for an entry of
//! `types` where `typeRoots` is configured: only those directories count then.

use verter_session_query::resolution::{
    join_paths, ProjectOwnership, ResolutionContext, ResolvePhase, ResolveRequestKind,
};

use crate::config::load_type_roots;
use crate::package_index::declarations_package;
use crate::traits::WorkspaceRead;

/// How the type references of one configuration's programs are resolved.
///
/// Every file of a program is resolved with the options of that program, so a
/// caller names the project it asks for, wherever the referring file lies.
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

    /// The canonical id of the file that `name`, an entry of the configuration's
    /// `types`, stands for in `project`.
    pub fn resolve_entry(
        &self,
        ws: &dyn WorkspaceRead,
        project: &ProjectOwnership,
        name: &str,
    ) -> Option<String> {
        match &self.roots {
            Some(roots) => declared_in_any(ws, roots, name),
            None => self.resolve(ws, project, self.config.as_deref()?, name),
        }
    }

    /// The canonical id of the file `name` stands for in a
    /// `/// <reference types="…" />` of the file `importer` in `project`.
    pub fn resolve(
        &self,
        ws: &dyn WorkspaceRead,
        project: &ProjectOwnership,
        importer: &str,
        name: &str,
    ) -> Option<String> {
        let installed = |importer: &str, name: &str| installed(ws, project, importer, name);
        let declarations = declarations_package(name);
        let first = match &self.roots {
            Some(roots) => declared_in_any(ws, roots, name),
            // Unless configured, the roots are the `node_modules/@types` from
            // the configuration upward.
            None => {
                let config = self.config.as_deref().unwrap_or(importer);
                installed(config, &declarations)
            }
        };
        first
            .or_else(|| installed(importer, name))
            .or_else(|| installed(importer, &declarations))
    }
}

/// The declarations of the package `name` as the file `importer` imports it in
/// `project`.
fn installed(
    ws: &dyn WorkspaceRead,
    project: &ProjectOwnership,
    importer: &str,
    name: &str,
) -> Option<String> {
    let context = ResolutionContext {
        phase: ResolvePhase::ProviderGraph,
        kind: ResolveRequestKind::TypeImport,
    };
    let found = ws.resolve_import_from_project_outcome(project, None, importer, name, context);
    Some(found.into_transient_result()?.source_id)
}

fn declared_in_any(ws: &dyn WorkspaceRead, roots: &[String], name: &str) -> Option<String> {
    roots.iter().find_map(|root| declared_in(ws, root, name))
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
#[path = "type_references_tests.rs"]
mod tests;
