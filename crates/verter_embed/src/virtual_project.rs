//! Everything an external TypeScript program needs to check components.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use verter_language::{LanguageRegistry, ScriptSourceType, StaticClassification};
use verter_parser::oxc_parse::StackUnavailable;
use verter_parser::utils::oxc::script::route_inventory::{modules_named_by, NamedModules};
use verter_session_query::resolution::{join_paths, IdeProjectConfig};
use verter_workspace::type_references::TypeReferences;
use verter_workspace::{MemoryWorkspace, WorkspaceRead};

use crate::input::{AnalyzeError, ComponentInput, FileAccess, RequestedFile};
use crate::paths::{parent, ProjectPaths};
use crate::session::{internal, Ambient, Leads, Program, ProjectFiles, Scope};
use crate::virtual_code::{Generator, VirtualDocument};

/// The TypeScript versions virtual documents are written for, as an npm version
/// range that takes in prereleases. Another version may reject or misread them.
pub const SUPPORTED_TYPESCRIPT: &str = ">=5.4.5 <7.2.0";

/// A compiler option virtual documents need.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct CompilerOption {
    /// The option's name in `tsconfig.json`.
    pub name: &'static str,
    pub value: OptionValue,
}

/// The value of a [`CompilerOption`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum OptionValue {
    Bool(bool),
    /// A list that has to hold these, or later versions of them.
    Includes(&'static [&'static str]),
}

/// The options a TypeScript program over virtual documents has to set. Every
/// other option, `strict` included, is the project's own choice.
///
/// - `noEmit`: the documents exist to be checked. Their JavaScript is not the
///   component's.
/// - `allowJs`: a component whose script names no language is a JavaScript
///   document. Its errors are reported when `checkJs` is set too.
/// - `lib`: the types of elements and events, and the built-in types Vue's own
///   declarations use. TypeScript's default has them for a `target` of ES2015
///   or later.
pub const REQUIRED_COMPILER_OPTIONS: &[CompilerOption] = &[
    CompilerOption {
        name: "noEmit",
        value: OptionValue::Bool(true),
    },
    CompilerOption {
        name: "allowJs",
        value: OptionValue::Bool(true),
    },
    CompilerOption {
        name: "lib",
        value: OptionValue::Includes(&["ES2015", "DOM"]),
    },
];

/// What a TypeScript program over some components is built from.
///
/// Together, `documents` and `files` are every source file of the program
/// except TypeScript's own `lib.*.d.ts`, `roots` names those the program starts
/// from, and `imports` says which of them each import names. A host that answers
/// from these needs no file system.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct VirtualProject {
    /// The `tsconfig.json` or `jsconfig.json` whose options the program has to
    /// be given, or `None` when no configuration covers the inputs.
    pub configuration: Option<String>,
    /// The names of the files to start the program from: the inputs, in the order
    /// given, and then the declarations their configurations bring in.
    pub roots: Vec<String>,
    /// The virtual document of every component given, and of every component
    /// they reach by imports, in path order.
    pub documents: Vec<VirtualDocument>,
    /// The other files of the program, in path order: the modules given, and
    /// the declaration files and modules reached by imports, Vue's own among
    /// them.
    pub files: Vec<ProjectFile>,
    /// What every import in `documents` and `files` names, by importer and then
    /// in the order the importer writes them. The packages in a configuration's
    /// `types` are listed too, with the configuration as the importer. No
    /// program reads that file, so one of these without a target is for the
    /// caller to report: TypeScript's own error for it is TS2688.
    pub imports: Vec<ResolvedImport>,
    /// Every path the call asked of [`FileAccess`], in path order.
    pub requested_files: Vec<RequestedFile>,
}

/// A file of the program that is not a virtual document.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProjectFile {
    pub path: String,
    pub text: Arc<str>,
}

/// One module name, and the file it stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ResolvedImport {
    /// The importing file's name in the program: a
    /// [`VirtualDocument::file_name`] or a [`ProjectFile::path`].
    pub importer: String,
    pub kind: ImportKind,
    /// The name as written.
    pub specifier: String,
    /// The name of the file in the program, or `None` when none was found.
    pub target: Option<ImportTarget>,
}

/// How a file names another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum ImportKind {
    /// An import or re-export of any form, or a module augmentation.
    Module,
    /// A `/// <reference types="…" />`.
    TypeReference,
}

/// The file an import names.
///
/// A package without types is named by its JavaScript file, which TypeScript
/// does not read and [`VirtualProject::files`] does not hold.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ImportTarget {
    /// The file's name in the program. For a component this is its virtual
    /// file.
    pub file_name: String,
    /// The file as the project knows it: `file_name`, or the component.
    pub path: String,
    /// Whether the file belongs to an installed package.
    pub package: bool,
}

/// Collect what an external TypeScript program over `inputs` needs.
///
/// An input is a component, or a TypeScript or JavaScript module that uses
/// some. Imports are followed from the inputs, through components, modules and
/// declaration files, and resolved the way TypeScript resolves them with the
/// `tsconfig.json` the inputs belong to.
///
/// That configuration's global declarations are followed too: the declaration
/// files it names in `files` or, without a pattern, in `include`, and the
/// packages in its `types`, which are looked up in its `typeRoots` alone when it
/// has them. A directory cannot be listed, so give a declaration file that only
/// a pattern matches as an input, and name the packages a `*` in `types` is to
/// bring in.
///
/// Whatever is needed besides the inputs is read through `files`, each path at
/// most once; an input is never asked for.
///
/// # Errors
///
/// When the inputs belong to different configurations: one program has one set
/// of options and of global declarations. [`virtual_projects`] takes those.
///
/// When one of the inputs cannot be read at all, is given twice, or is spelled
/// absolute while another is relative; see [`AnalyzeError`].
pub fn virtual_project(
    inputs: &[ComponentInput<'_>],
    files: impl FileAccess + 'static,
) -> Result<VirtualProject, AnalyzeError> {
    let (supplied, mut groups) = by_configuration(inputs, files)?;
    if let [first, second, ..] = &groups[..] {
        return Err(AnalyzeError::MixedConfigurations {
            path: second.first_input(),
            configuration: second.configuration(),
            expected: first.configuration(),
        });
    }
    let (Some(group), Some(files)) = (groups.pop(), supplied) else {
        return Ok(VirtualProject::default());
    };
    let mut project = group.collect(&files)?;
    project.requested_files = files.requested();
    Ok(project)
}

/// Collect what external TypeScript programs over `inputs` need, one program
/// for each configuration the inputs belong to.
///
/// Each project is complete in itself, as [`virtual_project`] makes it from the
/// inputs that share its configuration. They are in the order of their first
/// inputs. A file that several of them reach is in each, resolved with that
/// project's options, and is still read once. Every project lists all the paths
/// the call asked for.
///
/// # Errors
///
/// When one of the inputs cannot be read at all, is given twice, or is spelled
/// absolute while another is relative; see [`AnalyzeError`].
pub fn virtual_projects(
    inputs: &[ComponentInput<'_>],
    files: impl FileAccess + 'static,
) -> Result<Vec<VirtualProject>, AnalyzeError> {
    let (supplied, groups) = by_configuration(inputs, files)?;
    let Some(files) = supplied else {
        return Ok(Vec::new());
    };
    let projects = groups.into_iter().map(|group| group.collect(&files));
    let mut projects = projects.collect::<Result<Vec<_>, _>>()?;
    let requested = files.requested();
    for project in &mut projects {
        project.requested_files.clone_from(&requested);
    }
    Ok(projects)
}

/// The inputs that follow one configuration.
struct Group {
    configuration: Option<IdeProjectConfig>,
    inputs: Vec<ProjectPaths>,
}

/// Read `inputs` and put together those that follow the same configuration. The
/// files are `None` when there is no input.
fn by_configuration(
    inputs: &[ComponentInput<'_>],
    files: impl FileAccess + 'static,
) -> Result<(Option<ProjectFiles>, Vec<Group>), AnalyzeError> {
    let generator = Generator::new();
    let mut roots: Vec<ProjectPaths> = Vec::new();
    let mut given = BTreeMap::new();
    for input in inputs {
        let paths = ProjectPaths::new(input.path, input.root)?;
        let source: Arc<str> = input.text()?.into();
        if !generator.accepts(&paths.file) && !is_script(&paths.file) {
            return Err(input.unsupported());
        }
        let first = roots.first().unwrap_or(&paths);
        if first.is_relative() != paths.is_relative() {
            return Err(AnalyzeError::InvalidPath {
                path: input.path.to_owned(),
                reason: "the files must all be absolute or all be relative",
            });
        }
        if given.insert(paths.file.clone(), source).is_some() {
            return Err(AnalyzeError::InvalidPath {
                path: input.path.to_owned(),
                reason: "the file is given twice",
            });
        }
        roots.push(paths);
    }
    let Some(first) = roots.first() else {
        return Ok((None, Vec::new()));
    };
    let supplied = ProjectFiles::new(Arc::new(files), first, given.clone());
    let mut groups: Vec<Group> = Vec::new();
    for root in roots {
        let configuration = supplied.followed(&root);
        let followed = |project: &Option<IdeProjectConfig>| {
            let project = project.as_ref()?;
            project.tsconfig_path.clone()
        };
        let its_own = followed(&configuration);
        match groups
            .iter_mut()
            .find(|group| followed(&group.configuration) == its_own)
        {
            Some(group) => group.inputs.push(root),
            None => groups.push(Group {
                configuration,
                inputs: vec![root],
            }),
        }
    }
    Ok((Some(supplied), groups))
}

impl Group {
    /// The path of the configuration, as the caller spells paths.
    fn configuration(&self) -> Option<String> {
        let config = self.configuration.as_ref()?.tsconfig_path.as_ref()?;
        self.inputs[0].external(config).map(str::to_owned)
    }

    fn first_input(&self) -> String {
        let first = &self.inputs[0];
        first
            .external(&first.file)
            .unwrap_or(&first.file)
            .to_owned()
    }

    fn program(&self, files: &ProjectFiles) -> Program {
        let config = self.configuration.as_ref();
        let config = config.and_then(|config| config.tsconfig_path.as_deref());
        files.program(config, &self.inputs)
    }

    /// Everything the program over the inputs needs, without the paths that
    /// were asked for.
    fn collect(self, files: &ProjectFiles) -> Result<VirtualProject, AnalyzeError> {
        let configuration = self.configuration();
        let program = self.program(files);
        let ambient = self.configuration.map(|configuration| {
            let config = configuration.tsconfig_path.as_deref().unwrap_or_default();
            ProjectFiles::ambient(&program.scope(config).workspace, &configuration)
        });
        let mut walk = Walk {
            generator: Generator::new(),
            paths: self.inputs[0].clone(),
            program,
            references: match &ambient {
                Some(ambient) => ambient.references.clone(),
                None => TypeReferences::default(),
            },
            documents: BTreeMap::new(),
            files: BTreeMap::new(),
            imports: Vec::new(),
            leads: Leads::new(),
            generated: HashMap::new(),
            named: HashMap::new(),
        };
        let declared = ambient.map(|ambient| walk.ambient(ambient));
        let declared = declared.unwrap_or_default();
        walk.follow_all(&self.inputs, &declared)?;
        let mut entries: Vec<_> = self.inputs.iter().map(|p| p.file.clone()).collect();
        entries.extend(declared);
        let mut listed = BTreeSet::new();
        let entries = entries.iter().filter(|id| listed.insert(*id));
        let mut project = VirtualProject {
            configuration,
            roots: entries.filter_map(|id| walk.name(id)).collect(),
            documents: walk.documents.into_values().map(|(d, _)| d).collect(),
            files: walk.files.into_values().collect(),
            imports: walk.imports,
            requested_files: Vec::new(),
        };
        // Stable, so each importer's names stay in the order it writes them.
        project.imports.sort_by(|a, b| a.importer.cmp(&b.importer));
        Ok(project)
    }
}

/// Follows imports from one input after another, visiting each file once.
struct Walk {
    generator: Generator,
    /// Spells every path of the project; the inputs agree on the spelling.
    paths: ProjectPaths,
    program: Program,
    references: TypeReferences,
    /// By canonical id, each with whether its own imports were followed: an
    /// import needs the name of a component's document before that is visited.
    documents: BTreeMap<String, (VirtualDocument, bool)>,
    /// By canonical id.
    files: BTreeMap<String, ProjectFile>,
    imports: Vec<ResolvedImport>,
    /// What each file brings into the program.
    leads: Leads,
    /// Documents of an earlier walk, for the next one that needs them.
    generated: HashMap<String, VirtualDocument>,
    /// What each file names, by canonical id.
    named: HashMap<String, Rc<NamedModules>>,
}

impl Walk {
    /// Take in `inputs`, what the configuration declares, which belongs to them
    /// all, and everything these lead to.
    ///
    /// Where a file belongs decides what it leads to, and what leads to a file
    /// decides where that belongs. So the walk is repeated, each time with every
    /// file belonging where the links of the walk before put it and nothing kept
    /// of any earlier one, until a walk confirms what it went by.
    fn follow_all(
        &mut self,
        inputs: &[ProjectPaths],
        declared: &[String],
    ) -> Result<(), AnalyzeError> {
        let listed = self.imports.len();
        let starts = self.program.scopes.iter().map(|scope| {
            let own = inputs.iter().filter(|input| input.root == scope.root);
            let own = own.map(|input| &*input.file);
            let starts: BTreeSet<_> = own.chain(declared.iter().map(|id| &**id)).collect();
            starts.into_iter().collect()
        });
        let starts: Vec<Vec<&str>> = starts.collect();
        let mut walks = Vec::new();
        let mut moving = BTreeSet::new();
        loop {
            let lent = self.program.lent();
            self.follow(&starts)?;
            if starts.len() < 2 {
                return Ok(());
            }
            let reached = self.program.reach(&starts, &self.leads);
            let moved = self.program.settle(reached);
            if moved.is_empty() {
                return Ok(());
            }
            // A file moves because another one did a walk earlier. With more
            // walks than files that moved, one of them has moved itself, and
            // that may go on forever. Then it belongs to nobody for good, of
            // which there are only as many as files.
            moving.extend(moved.keys().cloned());
            walks.push((std::mem::take(&mut self.leads), moved));
            if self.program.lent() > lent {
                // One that was lent moves because it was. That ends by itself.
                walks.clear();
                moving.clear();
            } else if walks.len() > moving.len() {
                let circling = self.program.circling(&starts, &walks);
                let circling = circling.ok_or_else(|| internal("no root for a file was found"))?;
                self.program.disown(circling);
                walks.clear();
                moving.clear();
            }
            let documents = std::mem::take(&mut self.documents).into_iter();
            self.generated
                .extend(documents.map(|(id, (document, _))| (id, document)));
            self.files.clear();
            self.imports.truncate(listed);
        }
    }

    /// Take in the files each scope sets out from and all they lead to.
    ///
    /// A new file belongs to the first scope around it that leads there. One
    /// that others lead to waits until nothing else is left, and is then looked
    /// up within the root it lies in, if any: that scope may still lead there.
    fn follow(&mut self, starts: &[Vec<&str>]) -> Result<(), AnalyzeError> {
        let starts = starts
            .iter()
            .map(|ids| ids.iter().map(|id| (*id).to_owned()));
        let mut pending: Vec<VecDeque<String>> = starts.map(Iterator::collect).collect();
        let mut waiting = VecDeque::new();
        let mut seen = HashSet::new();
        loop {
            let mut scopes = pending.iter_mut().enumerate();
            let next = scopes.find_map(|(from, ids)| Some((from, ids.pop_front()?)));
            let nothing_else = next.is_none();
            let Some((from, id)) = next.or_else(|| waiting.pop_front()) else {
                return Ok(());
            };
            if !self.program.claim(&id, from) {
                if !nothing_else {
                    waiting.push_back((from, id));
                    continue;
                }
                self.program.lend(&id);
            }
            let step = (from, id);
            if seen.contains(&step) {
                continue;
            }
            self.look_into(&step.1)?;
            let leads = self.leads.get(&step.1).into_iter().flatten();
            pending[from].extend(leads.cloned());
            seen.insert(step);
        }
    }

    /// Take in the file at `id`, unless it was, and what it names.
    fn look_into(&mut self, id: &str) -> Result<(), AnalyzeError> {
        let scope = self.program.scope(id);
        let Some((importer, named)) = self.visit(&scope.workspace, id) else {
            return Ok(());
        };
        let named = named.map_err(internal)?;
        let NamedModules {
            references,
            augmentations,
        } = &*named;
        // TypeScript adds an extension to a path that is written without one.
        let beside = |path: &String| {
            let path = join_paths(parent(id).unwrap_or("/"), path);
            if path.rsplit('/').next()?.contains('.') {
                return Some(path);
            }
            [".ts", ".tsx", ".d.ts", ".js", ".jsx"]
                .iter()
                .map(|extension| format!("{path}{extension}"))
                .find(|path| scope.workspace.file_exists(path))
        };
        let mut leads: Vec<_> = references.paths.iter().filter_map(beside).collect();
        let types = references.types.iter();
        // An augmentation names the module it adds to. TypeScript resolves
        // the name, but only an import brings the module in.
        let modules = references.module_names.iter().map(|name| (name, true));
        let modules = modules.chain(augmentations.iter().map(|name| (name, false)));
        let names = types
            .map(|name| (ImportKind::TypeReference, name, true))
            .chain(modules.map(|(name, brings_in)| (ImportKind::Module, name, brings_in)));
        let mut listed = BTreeSet::new();
        for (kind, specifier, brings_in) in names {
            if !listed.insert((kind, specifier)) {
                continue;
            }
            let target = self
                .resolve(&scope, id, kind, specifier)
                .map(|(target, id)| {
                    if brings_in {
                        leads.push(id);
                    }
                    target
                });
            self.imports.push(ResolvedImport {
                importer: importer.clone(),
                kind,
                specifier: specifier.clone(),
                target,
            });
        }
        self.leads.insert(id.to_owned(), leads);
        Ok(())
    }

    /// The canonical ids of the files in which a configuration declares what is
    /// global.
    fn ambient(&mut self, ambient: Ambient) -> Vec<String> {
        let scope = self.program.scope(&ambient.config);
        let Scope {
            workspace, root, ..
        } = &*scope;
        let mut ids = ambient.declarations;
        let importer = self.paths.external(&ambient.config).map(str::to_owned);
        // `*` is every package there is, which nobody can list here. It is not
        // the name of one that was not found.
        for specifier in ambient.packages.into_iter().filter(|name| name != "*") {
            let found = ambient
                .references
                .resolve_entry(workspace, root, &specifier);
            let (target, id) = found.and_then(|id| self.target(workspace, id)).unzip();
            ids.extend(id);
            self.imports
                .extend(importer.clone().map(|importer| ResolvedImport {
                    importer,
                    kind: ImportKind::TypeReference,
                    specifier,
                    target,
                }));
        }
        ids
    }

    /// What the file at `id` is called in the program, if that holds it.
    fn name(&self, id: &str) -> Option<String> {
        let document = self.documents.get(id).map(|(d, _)| &d.file_name);
        document
            .or_else(|| self.files.get(id).map(|file| &file.path))
            .cloned()
    }

    /// Take the file at `id` into the program, and answer its name there and
    /// what it names itself. `None` for a file already visited, one that is
    /// not part of a TypeScript program and one that does not exist.
    fn visit(
        &mut self,
        workspace: &MemoryWorkspace,
        id: &str,
    ) -> Option<(String, Result<Rc<NamedModules>, StackUnavailable>)> {
        if self.generator.accepts(id) {
            self.document(workspace, id)?;
            let (document, followed) = self.documents.get_mut(id)?;
            if std::mem::replace(followed, true) {
                return None;
            }
            let named = named_by(&mut self.named, id, &document.file_name, &document.text)?;
            return Some((document.file_name.clone(), named));
        }
        if self.files.contains_key(id) || !in_program(workspace, id) {
            return None;
        }
        let path = self.paths.external(id)?.to_owned();
        let text = workspace.read_file(id)?;
        let named = named_by(&mut self.named, id, &path, &text);
        let file = ProjectFile {
            path: path.clone(),
            text,
        };
        self.files.insert(id.to_owned(), file);
        Some((path, named?))
    }

    /// The document of the component at `id`, generated when first asked for.
    fn document(&mut self, workspace: &MemoryWorkspace, id: &str) -> Option<&VirtualDocument> {
        if !self.documents.contains_key(id) {
            let document = match self.generated.remove(id) {
                Some(document) => document,
                None => {
                    self.paths.external(id)?;
                    let text = workspace.read_file(id)?;
                    self.generator.document(&self.paths, id, &text)
                }
            };
            self.documents.insert(id.to_owned(), (document, false));
        }
        self.documents.get(id).map(|(document, _)| document)
    }

    /// The file `specifier` names in `importer`, with its canonical id.
    fn resolve(
        &mut self,
        scope: &Scope,
        importer: &str,
        kind: ImportKind,
        specifier: &str,
    ) -> Option<(ImportTarget, String)> {
        let Scope {
            workspace, root, ..
        } = scope;
        let id = match kind {
            ImportKind::TypeReference => self
                .references
                .resolve(workspace, root, importer, specifier),
            ImportKind::Module => scope.resolve(importer, specifier),
        }?;
        self.target(workspace, id)
    }

    /// What a name that leads to the file at `id` has as its target.
    fn target(
        &mut self,
        workspace: &MemoryWorkspace,
        id: String,
    ) -> Option<(ImportTarget, String)> {
        let path = self.paths.external(&id)?.to_owned();
        let file_name = if self.generator.accepts(&id) {
            self.document(workspace, &id)?.file_name.clone()
        } else if is_script(&id) || is_json(&id) {
            path.clone()
        } else {
            return None;
        };
        let target = ImportTarget {
            file_name,
            path,
            package: workspace.is_package_backed(&id),
        };
        Some((target, id))
    }
}

/// What the file at `id`, called `path` in the program, names in its `text`.
fn named_by(
    known: &mut HashMap<String, Rc<NamedModules>>,
    id: &str,
    path: &str,
    text: &str,
) -> Option<Result<Rc<NamedModules>, StackUnavailable>> {
    if let Some(named) = known.get(id) {
        return Some(Ok(Rc::clone(named)));
    }
    let named = modules_named_by(path, text)?.map(Rc::new);
    if let Ok(named) = &named {
        known.insert(id.to_owned(), Rc::clone(named));
    }
    Some(named)
}

/// Whether TypeScript reads the file at `id` when something imports it. It
/// takes a package's types, never its JavaScript.
fn in_program(workspace: &MemoryWorkspace, id: &str) -> bool {
    match script(id) {
        Some(_) => !is_javascript(id) || !workspace.is_package_backed(id),
        None => is_json(id),
    }
}

fn script(id: &str) -> Option<ScriptSourceType> {
    match LanguageRegistry::global().classify_static(id) {
        StaticClassification::Resolved(language) => language.script_source_type(),
        StaticClassification::Gated(_) | StaticClassification::Unknown => None,
    }
}

pub(crate) fn is_javascript(id: &str) -> bool {
    let script = script(id);
    matches!(
        script,
        Some(ScriptSourceType::Js(_) | ScriptSourceType::Jsx(_))
    )
}

fn is_script(id: &str) -> bool {
    script(id).is_some()
}

fn is_json(id: &str) -> bool {
    id.ends_with(".json")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Files;

    impl FileAccess for Files {
        fn read_file(&self, path: &str) -> Option<Vec<u8>> {
            let text = match path {
                "/w/tsconfig.json" => r#"{ "include": ["**/*"] }"#,
                "/w/near/tsconfig.json" => r#"{ "files": ["index.ts"] }"#,
                _ => return None,
            };
            Some(text.into())
        }
    }

    /// A workspace loads each package it resolves an import to, so the work
    /// for a package does not grow with the number of components importing it.
    #[test]
    fn the_inputs_of_one_program_share_a_workspace() {
        let paths = ["/w/A.vue", "/w/deep/B.vue", "/w/near/C.vue", "/w/D.vue"];
        let inputs = paths.map(|path| ComponentInput::new(path, "<template />"));
        let (files, groups) = by_configuration(&inputs, Files).expect("the inputs are read");
        let [group] = &groups[..] else {
            panic!("one configuration owns them all");
        };
        assert_eq!(group.inputs.len(), paths.len());
        let program = group.program(&files.expect("files for the inputs"));
        assert_eq!(program.scopes.len(), 1);
    }

    /// Nearly every component of a directory imports the same few modules, and
    /// a lookup costs more than the rest of the work for an import.
    #[test]
    fn a_module_is_looked_up_once_for_all_the_files_of_a_directory() {
        let import = "<script>import './near'</script>";
        let paths = ["/w/A.vue", "/w/B.vue", "/w/deep/C.vue"];
        let mut inputs = paths.map(|path| ComponentInput::new(path, import)).to_vec();
        inputs.push(ComponentInput::new("/w/near.ts", ""));
        inputs.push(ComponentInput::new("/w/deep/near.ts", ""));
        let (files, groups) = by_configuration(&inputs, Files).expect("the inputs are read");
        let program = groups[0].program(&files.expect("files for the inputs"));
        let scope = program.scope(paths[0]);
        let found = paths.map(|path| scope.resolve(path, "./near"));
        let found = found.each_ref().map(Option::as_deref);
        let near = "/w/near.ts";
        assert_eq!(found, [Some(near), Some(near), Some("/w/deep/near.ts")]);
        assert_eq!(scope.lookups.get(), 2, "one for each directory");
    }
}
