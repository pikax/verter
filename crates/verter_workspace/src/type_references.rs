//! Which file a type reference names: an entry of a configuration's `types`, or
//! a `/// <reference types="…" />`.
//!
//! TypeScript looks in the `typeRoots` first and then for an installed package,
//! except for an entry of `types` where `typeRoots` is configured: only those
//! directories count then. That is not how it resolves an import: a reference
//! names declarations, so `paths` do not apply to it and a package that has
//! only code to run is passed over.
//!
//! A package's `typesVersions` is not read.

use std::collections::HashSet;

use verter_resolution::{
    ancestor_dirs, exported_paths, split_package_specifier, tsconfig_path_candidates,
};
use verter_session_query::resolution::{
    is_absolute_specifier, is_relative_specifier, join_paths, normalize_canonical_id, parent_dir,
    IdeProjectConfig,
};

use crate::config::{load_type_roots, preserves_symlinks};
use crate::package_index::declarations_package;
use crate::traits::WorkspaceRead;

/// How the type references of one configuration's programs are resolved.
///
/// Every file of a program is resolved with the options of that program,
/// wherever the referring file lies.
#[derive(Debug, Clone, Default)]
pub struct TypeReferences {
    config: Option<String>,
    /// The directories of the effective `typeRoots`, when that is set. An empty
    /// list leaves no directory to look in first.
    roots: Option<Vec<String>>,
    /// Whether what is found is named by the link that leads to it.
    keeps_links: bool,
}

impl TypeReferences {
    /// Those of the programs of the configuration at `config`, read from `ws`.
    pub fn new(ws: &dyn WorkspaceRead, config: Option<&str>) -> Self {
        Self {
            config: config.map(str::to_owned),
            roots: config.and_then(|config| load_type_roots(ws, config)),
            keeps_links: config.is_some_and(|config| preserves_symlinks(ws, config)),
        }
    }

    /// The canonical id of the file that `name`, an entry of the configuration's
    /// `types`, stands for. Nothing is looked for above the directory `boundary`.
    pub fn resolve_entry(
        &self,
        ws: &dyn WorkspaceRead,
        boundary: &str,
        name: &str,
    ) -> Option<String> {
        let config = self.config.as_deref()?;
        match &self.roots {
            Some(_) => self.named(ws, self.in_roots(ws, boundary, config, name)),
            None => self.resolve(ws, boundary, config, name),
        }
    }

    /// The canonical id of the file `name` stands for in a
    /// `/// <reference types="…" />` of the file `importer`. Nothing is looked
    /// for above the directory `boundary`.
    pub fn resolve(
        &self,
        ws: &dyn WorkspaceRead,
        boundary: &str,
        importer: &str,
        name: &str,
    ) -> Option<String> {
        let declarations = Declarations(ws);
        let found = self.in_roots(ws, boundary, importer, name).or_else(|| {
            if is_relative_specifier(name) || is_absolute_specifier(name) {
                declarations.at(&join_paths(&parent_dir(importer), name))
            } else {
                declarations.installed(boundary, importer, name)
            }
        });
        self.named(ws, found)
    }

    /// What the file `found` is called in a program.
    fn named(&self, ws: &dyn WorkspaceRead, found: Option<String>) -> Option<String> {
        if self.keeps_links {
            found
        } else {
            Declarations(ws).stored(found)
        }
    }

    fn in_roots(
        &self,
        ws: &dyn WorkspaceRead,
        boundary: &str,
        importer: &str,
        name: &str,
    ) -> Option<String> {
        let declarations = Declarations(ws);
        let package = declarations_package(name);
        if let Some(roots) = &self.roots {
            return roots.iter().find_map(|root| {
                let entry = match root.strip_suffix("/@types") {
                    Some(modules) if modules.ends_with("/node_modules") => {
                        join_paths(modules, &package)
                    }
                    _ => join_paths(root, name),
                };
                declarations.at(&entry)
            });
        }
        // Unless configured, the roots are the `node_modules/@types` from the
        // configuration upward, and only a directory counts in them.
        let from = self.config.as_deref().unwrap_or(importer);
        directories_above(from, boundary)
            .iter()
            .find_map(|directory| {
                let modules = join_paths(directory, "node_modules");
                declarations.in_directory(&join_paths(&modules, &package))
            })
    }
}

/// The canonical id of the declarations of the package that `name`, as an
/// import of the file `importer` in a program of `project`, belongs to. These
/// are its own or those of its `@types` package, and nothing is looked for above
/// the directory `boundary`.
///
/// TypeScript takes them before the code of a package that lies nearer. Whether
/// they come before code that `paths` or `baseUrl` name depends on the
/// configuration, see [`prefers_declarations_to_aliased_code`].
///
/// [`prefers_declarations_to_aliased_code`]: crate::config::prefers_declarations_to_aliased_code
pub fn installed_declarations(
    ws: &dyn WorkspaceRead,
    project: &IdeProjectConfig,
    boundary: &str,
    importer: &str,
    name: &str,
) -> Option<String> {
    let declarations = Declarations(ws);
    let found = declarations.installed(boundary, importer, name)?;
    if keeps_links(ws, project) {
        return Some(found);
    }
    declarations.stored(Some(found))
}

fn keeps_links(ws: &dyn WorkspaceRead, project: &IdeProjectConfig) -> bool {
    let config = project.tsconfig_path.as_deref();
    config.is_some_and(|config| preserves_symlinks(ws, config))
}

/// What the `paths` of `project` name for the import `name`, in the order
/// TypeScript tries them, each with whether it is the answer as it stands: a
/// file that is there and whose extension the configuration writes. No
/// declarations beside such a file take its place, as they do where the
/// extension comes from the import. Such a file of an installed package is named
/// by where it is stored, since the package's own imports are looked up from
/// there, unless `preserveSymlinks` is on. For a relative name, `paths` name
/// nothing.
pub fn path_targets<'a>(
    ws: &'a dyn WorkspaceRead,
    project: &'a IdeProjectConfig,
    name: &'a str,
) -> impl Iterator<Item = (String, bool)> + 'a {
    let names_a_file = |target: &str| {
        let mut spellings = SPELLINGS.iter().map(|(written, _)| *written);
        target.ends_with(".json") || spellings.any(|written| target.ends_with(written))
    };
    let targets = (!is_relative_specifier(name)).then(|| tsconfig_path_candidates(project, name));
    let found = targets.into_iter().flatten().map(move |(path, target)| {
        let is_answer = names_a_file(target) && ws.file_exists(&path);
        (path, is_answer)
    });
    // Two targets may lead to one file of which only the later names it.
    let mut seen = HashSet::new();
    let found = found.filter(move |found| seen.insert(found.clone()));
    found.map(move |(path, is_answer)| {
        let is_installed = path.split('/').any(|name| name == "node_modules");
        let follows_links = is_answer && is_installed && !keeps_links(ws, project);
        let stored = follows_links.then(|| ws.realpath(&path));
        let path = stored.flatten().unwrap_or_else(|| path.to_string());
        (path, is_answer)
    })
}

/// How the code extensions of a file name are spelled in TypeScript: as `ts`
/// after this letter.
const SPELLINGS: [(&str, &str); 11] = [
    (".d.mts", "m"),
    (".d.cts", "c"),
    (".d.ts", ""),
    (".mts", "m"),
    (".mjs", "m"),
    (".cts", "c"),
    (".cjs", "c"),
    (".tsx", ""),
    (".jsx", ""),
    (".ts", ""),
    (".js", ""),
];

/// The directories above `path` in which packages may be installed, nearest
/// first, up to `boundary` or else to the root of the file system.
fn directories_above(path: &str, boundary: &str) -> Vec<String> {
    let boundary = normalize_canonical_id(boundary);
    let mut directories = ancestor_dirs(path, Some(&boundary));
    // The root of a drive is among them, but not the one that has no name.
    let has_root = path.starts_with('/') && !path.starts_with("//");
    if has_root && directories.last() != Some(&boundary) {
        directories.push("/".to_owned());
    }
    directories
}

/// Finds declaration files, as TypeScript does when nothing else will do.
struct Declarations<'a>(&'a dyn WorkspaceRead);

impl Declarations<'_> {
    fn stored(&self, found: Option<String>) -> Option<String> {
        found.map(|found| self.0.realpath(&found).unwrap_or(found))
    }

    fn file(&self, path: String) -> Option<String> {
        self.0.file_exists(&path).then_some(path)
    }

    /// Those of the package `name` belongs to, in the `node_modules` nearest to
    /// `importer` that has any.
    fn installed(&self, boundary: &str, importer: &str, name: &str) -> Option<String> {
        split_package_specifier(name)?;
        let package = declarations_package(name);
        directories_above(importer, boundary)
            .iter()
            .find_map(|directory| {
                let modules = join_paths(directory, "node_modules");
                self.packaged(&modules, name)
                    .or_else(|| self.packaged(&modules, &package))
            })
    }

    /// Those `name` stands for in the `node_modules` directory `modules`. What
    /// a package exports is all there is of it.
    fn packaged(&self, modules: &str, name: &str) -> Option<String> {
        let (package, inside) = split_package_specifier(name)?;
        let package = join_paths(modules, &package);
        let manifest = self
            .0
            .read_package_manifest(&join_paths(&package, "package.json"));
        match manifest.and_then(|manifest| manifest.exports) {
            Some(exports) => exported_paths(&package, &exports, inside)
                .iter()
                .find_map(|path| self.beside(path, false)),
            None => self.at(&join_paths(modules, name)),
        }
    }

    /// Those at `path`: a file, or a directory.
    fn at(&self, path: &str) -> Option<String> {
        self.beside(path, false)
            .or_else(|| self.file(format!("{path}.d.ts")))
            .or_else(|| self.in_directory(path))
    }

    /// Those in the directory `path`: what its `package.json` names, or its
    /// `index.d.ts`.
    fn in_directory(&self, path: &str) -> Option<String> {
        let manifest = self
            .0
            .read_package_manifest(&join_paths(path, "package.json"));
        manifest
            .and_then(|manifest| manifest.typings.or(manifest.types).or(manifest.main))
            .and_then(|named| {
                let target = join_paths(path, &named);
                // A manifest may name a source for its types.
                let sources = |stem: &str| {
                    [".ts", ".tsx", ".d.ts"]
                        .iter()
                        .find_map(|extension| self.file(format!("{stem}{extension}")))
                };
                self.beside(&target, false)
                    .or_else(|| self.beside(&target, true))
                    .or_else(|| sources(&target))
                    .or_else(|| sources(&join_paths(&target, "index")))
            })
            .or_else(|| self.file(join_paths(path, "index.d.ts")))
    }

    /// The declarations of the file `path`, whose name has an extension. With
    /// `sources`, also the TypeScript it is made from.
    fn beside(&self, path: &str, sources: bool) -> Option<String> {
        let known = SPELLINGS
            .iter()
            .find_map(|(written, letter)| Some((path.strip_suffix(written)?, letter)));
        let Some((stem, letter)) = known else {
            let name = path.rsplit('/').next()?;
            let (_, extension) = name.rsplit_once('.')?;
            let stem = path.strip_suffix(extension)?;
            return self.file(format!("{stem}d.{extension}.ts"));
        };
        let source = |extension: &str| self.file(format!("{stem}{extension}"));
        sources
            .then(|| {
                source(&format!(".{letter}ts"))
                    .or_else(|| letter.is_empty().then(|| source(".tsx")).flatten())
            })
            .flatten()
            .or_else(|| source(&format!(".d.{letter}ts")))
    }
}

#[cfg(test)]
#[path = "type_references_tests.rs"]
mod tests;
