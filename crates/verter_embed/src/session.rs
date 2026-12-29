//! One component loaded into the engine every Verter product runs on.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use verter_execution::pool_size::PoolSize;
use verter_language::{LanguageRegistry, ScriptSourceType, StaticClassification};
use verter_scheduler::scheduler::SchedulerConfig;
use verter_semantic::analysis::AnalysisScope;
use verter_session::{
    HostConfig, HostDiagnostic, HostResourcePolicy, PoolPolicy, PoolSpawn, UpsertRequest,
    VerterHost,
};
use verter_session_query::analysis::file_analysis::FileAnalysisSnapshot;
use verter_session_query::resolution::{
    CompiledGlob, IdeProjectConfig, ProjectOwnership, ResolutionContext, ResolutionKind,
    ResolvePhase, ResolveRequestKind, ResolveResult,
};
use verter_span::Span;
use verter_workspace::config::{
    load_project_references, load_type_packages, prefers_declarations_to_aliased_code,
    preserves_symlinks,
};
use verter_workspace::resolver::ide_project_config;
use verter_workspace::snapshot_builder::{
    build_selected_projects_snapshot, configured_ide_project,
};
use verter_workspace::type_references::{installed_declarations, path_targets, TypeReferences};
use verter_workspace::workspace_snapshot::SnapshotGeneration;
use verter_workspace::{
    CanonicalPath, FollowedLinks, MemoryOptions, MemoryWorkspace, SuppliedFileSource,
    SuppliedFiles, WorkspaceAccess, WorkspaceRead,
};

use crate::input::{AnalyzeError, ComponentInput, FileAccess, RequestOutcome, RequestedFile};
use crate::location::Location;
use crate::model::ByteRange;
use crate::names::shared_in_scripts;
use crate::paths::{is_inside, join, parent, ProjectPaths};
use crate::virtual_project::is_javascript;

/// One component, its project configuration and the caller's files, in an
/// engine instance of its own.
pub(crate) struct Session {
    pub(crate) host: VerterHost,
    pub(crate) paths: ProjectPaths,
    pub(crate) source: Arc<str>,
    /// Whether the component is a Svelte one; otherwise it is a Vue one.
    pub(crate) svelte: bool,
    /// What parsing the component reported.
    pub(crate) parse_diagnostics: Vec<HostDiagnostic>,
    files: ProjectFiles,
    /// The configuration of the program the component was reached in.
    program: Option<IdeProjectConfig>,
    /// The names of each file that are not only what stands there; `None` for a
    /// file whose script was not read.
    shared_names: RefCell<HashMap<String, Option<HashSet<Span>>>>,
}

impl Session {
    pub(crate) fn open(
        input: &ComponentInput<'_>,
        files: Arc<dyn FileAccess>,
    ) -> Result<Self, AnalyzeError> {
        let paths = ProjectPaths::new(input.path, input.root)?;
        let source: Arc<str> = input.text()?.into();
        let files = ProjectFiles::new(files, &paths, BTreeMap::new());
        let program = files.followed(&paths);
        let workspace = files.workspace(&paths, &source, program.as_ref());
        Self::load(files, workspace, program, paths, source)
    }

    /// The component at `canonical_id`, over the files this one has and in the
    /// same program: which configuration lies nearest to it says nothing here.
    pub(crate) fn neighbour(&self, canonical_id: &str) -> Option<Self> {
        let path = self.paths.external(canonical_id)?;
        let paths = self.paths.around(path).or_else(|_| {
            // A linked package may lie outside the root.
            ProjectPaths::new(path, parent(path))
        });
        let paths = paths.ok()?;
        let source = self.text_of(canonical_id)?;
        let program = self.program.clone();
        let workspace = self.files.workspace(&paths, &source, program.as_ref());
        workspace.inject_file(self.paths.file.clone(), Arc::clone(&self.source));
        Self::load(self.files.clone(), workspace, program, paths, source).ok()
    }

    fn load(
        files: ProjectFiles,
        workspace: MemoryWorkspace,
        program: Option<IdeProjectConfig>,
        paths: ProjectPaths,
        source: Arc<str>,
    ) -> Result<Self, AnalyzeError> {
        let host = VerterHost::new_with_scheduler_config(
            HostConfig {
                analysis_scope: Some(AnalysisScope::LSP),
                resource_policy: HostResourcePolicy {
                    host_cpu_pool: ONE_LAZY_THREAD,
                    decl_lowering: ONE_LAZY_THREAD,
                },
                ..HostConfig::default()
            },
            Arc::new(workspace),
            SchedulerConfig {
                cpu_threads: 1,
                io_threads: 1,
                dag_budget: None,
            },
        );

        let file_language = host.language_classifier().classify(&paths.file);
        let svelte = file_language.is_svelte();
        if !svelte && file_language != verter_language::FileLanguage::vue() {
            let path = paths.external(&paths.file).unwrap_or(&paths.file);
            return Err(AnalyzeError::UnsupportedFile {
                path: path.to_owned(),
            });
        }
        let update = host
            .upsert(UpsertRequest {
                canonical_id: Some(paths.file.clone()),
                input_id: paths.file.clone(),
                source: Arc::clone(&source),
                file_language,
                aliases: Vec::new(),
            })
            .map_err(internal)?;

        Ok(Self {
            host,
            paths,
            source,
            svelte,
            parse_diagnostics: update.diagnostics.diagnostics.clone(),
            files,
            program,
            shared_names: RefCell::default(),
        })
    }

    /// The component's script facts.
    pub(crate) fn facts(&self) -> Result<FileAnalysisSnapshot, AnalyzeError> {
        let file = self.paths.file.as_str();
        self.host
            .get_analysis(file)
            .ok_or_else(|| internal("no analysis was produced"))
    }

    /// Every path asked of the caller so far, in path order.
    pub(crate) fn requested_files(&self) -> Vec<RequestedFile> {
        self.files.requested()
    }

    /// `span` of the file at `canonical_id`, whose script declares `name`
    /// there.
    pub(crate) fn location(&self, canonical_id: &str, span: Span, name: &str) -> Option<Location> {
        let path = self.paths.external(canonical_id)?;
        let exact = self
            .text_of(canonical_id)
            .is_some_and(|text| is_written(&text, span, name))
            && self.stands_alone(canonical_id, span);
        Some(Location::at(path, byte_range(span), exact))
    }

    /// `span` of the component itself, whose script declares `name` there.
    pub(crate) fn own_location(&self, span: Span, name: &str) -> Location {
        let exact = self.is_written(span, name) && self.stands_alone(&self.paths.file, span);
        self.written(span, exact)
    }

    /// `span` of the component itself. The caller knows whether it is exact.
    pub(crate) fn written(&self, span: Span, exact: bool) -> Location {
        Location::at(self.path(), byte_range(span), exact)
    }

    /// Whether `span` of the component holds `name` and nothing else.
    pub(crate) fn is_written(&self, span: Span, name: &str) -> bool {
        is_written(&self.source, span, name)
    }

    /// Whether the name at `span` of a script is only what stands there. Not
    /// known, and so denied, for a file whose script the engine did not read.
    fn stands_alone(&self, canonical_id: &str, span: Span) -> bool {
        let known = self.shared_names.borrow().contains_key(canonical_id);
        if !known {
            let script = self.host.scheduler_script_analysis(canonical_id);
            let mut names: Option<HashSet<_>> =
                script.map(|script| script.shared_names.iter().copied().collect());
            // The engine reads no attribute of the script with it.
            if let Some(names) = names.as_mut().filter(|_| canonical_id == self.paths.file) {
                names.extend(shared_in_scripts(self));
            }
            let mut shared_names = self.shared_names.borrow_mut();
            shared_names.insert(canonical_id.to_owned(), names);
        }
        self.shared_names.borrow()[canonical_id]
            .as_ref()
            .is_some_and(|names| !names.contains(&span))
    }

    /// The component's path as callers see it.
    pub(crate) fn path(&self) -> &str {
        self.paths
            .external(&self.paths.file)
            .unwrap_or(&self.paths.file)
    }

    /// The text of the file at `canonical_id`, if it is the component or one
    /// the engine loaded.
    pub(crate) fn text_of(&self, canonical_id: &str) -> Option<Arc<str>> {
        if canonical_id == self.paths.file {
            return Some(Arc::clone(&self.source));
        }
        self.host.workspace_read().read_file(canonical_id)
    }
}

fn is_written(text: &str, span: Span, name: &str) -> bool {
    !name.is_empty() && text.get(span.start as usize..span.end as usize) == Some(name)
}

pub(crate) fn byte_range(span: Span) -> ByteRange {
    ByteRange::new(span.start as usize, span.end as usize)
}

pub(crate) fn internal(reason: impl ToString) -> AnalyzeError {
    AnalyzeError::Internal {
        message: reason.to_string(),
    }
}

const ONE_LAZY_THREAD: PoolPolicy = PoolPolicy {
    spawn: PoolSpawn::LazyOnFirstUse,
    size: PoolSize::Fixed(1),
};

/// The caller's files as one unchanging set, each asked for at most once.
#[derive(Clone)]
pub(crate) struct ProjectFiles {
    files: Arc<SuppliedFiles>,
    given: Arc<BTreeMap<String, Arc<str>>>,
    not_utf8: Arc<Mutex<BTreeSet<String>>>,
    paths: ProjectPaths,
}

impl ProjectFiles {
    /// `files`, spelled as `paths` spells its own. The files in `given` stand
    /// in for the caller's, which is not asked for them.
    pub(crate) fn new(
        files: Arc<dyn FileAccess>,
        paths: &ProjectPaths,
        given: BTreeMap<String, Arc<str>>,
    ) -> Self {
        let given = Arc::new(given);
        let not_utf8 = Arc::<Mutex<BTreeSet<String>>>::default();
        let files = Arc::new(SuppliedFiles::new(Arc::new(CallerFiles {
            files,
            paths: paths.clone(),
            not_utf8: Arc::clone(&not_utf8),
            given: Arc::clone(&given),
        })));
        Self {
            files,
            given,
            not_utf8,
            paths: paths.clone(),
        }
    }

    /// A workspace of the program with the configuration `program`, holding
    /// `source` as the file `paths` names.
    fn workspace(
        &self,
        paths: &ProjectPaths,
        source: &Arc<str>,
        program: Option<&IdeProjectConfig>,
    ) -> MemoryWorkspace {
        let projects = projects_of(&self.unconfigured(&paths.root), program, &paths.root);
        let workspace = self.workspace_of(&paths.root, projects);
        workspace.inject_file(paths.file.clone(), Arc::clone(source));
        workspace
    }

    /// The configuration the file `paths` names follows.
    pub(crate) fn followed(&self, paths: &ProjectPaths) -> Option<IdeProjectConfig> {
        followed(&self.unconfigured(&paths.root), paths)
    }

    /// A workspace over `projects`, in which nothing above `root` is looked up.
    fn workspace_of(&self, root: &str, projects: Vec<IdeProjectConfig>) -> MemoryWorkspace {
        let workspace = self.unconfigured(root);
        workspace.configure_resolver(projects);
        workspace
    }

    /// The program that `configuration` gives its options, over `inputs`.
    pub(crate) fn program(&self, configuration: Option<&str>, inputs: &[ProjectPaths]) -> Program {
        let roots: BTreeSet<&str> = inputs.iter().map(|input| &*input.root).collect();
        let scope = |root: &str| {
            // Without the projects the configuration refers to: each is a
            // program of its own, and its options say nothing of this one.
            let configured = match configuration {
                Some(config) => project_of(&self.unconfigured(root), config, root),
                None => ide_project_config(root.to_owned(), root.to_owned(), None),
            };
            let project = ProjectOwnership {
                project_root: configured.root.clone(),
                tsconfig_path: configured.tsconfig_path.clone(),
            };
            let workspace = self.workspace_of(root, vec![configured.clone()]);
            let config = configured.tsconfig_path.as_deref();
            let links = match config {
                Some(config) if preserves_symlinks(&workspace, config) => FollowedLinks::None,
                _ => FollowedLinks::Installed,
            };
            let workspace = workspace.with_followed_links(links);
            Rc::new(Scope {
                root: root.to_owned(),
                declarations_first: config
                    .is_some_and(|config| prefers_declarations_to_aliased_code(&workspace, config)),
                workspace,
                project,
                configured,
                resolved: RefCell::default(),
                #[cfg(test)]
                lookups: std::cell::Cell::default(),
            })
        };
        let scopes: Vec<_> = roots.into_iter().map(scope).collect();
        let mut program = Program {
            given: HashMap::new(),
            reached: Reached::new(),
            disowned: BTreeSet::new(),
            lent: BTreeSet::new(),
            scopes: scopes.clone(),
        };
        for scope in &scopes {
            for input in inputs.iter().filter(|input| input.root == scope.root) {
                program.given.insert(input.file.clone(), Rc::clone(scope));
            }
        }
        // Every input follows it.
        if let Some(config) = configuration {
            let around = scopes.iter().find(|scope| is_inside(config, &scope.root));
            if let Some(scope) = around {
                let scope = Rc::clone(scope);
                program.given.entry(config.to_owned()).or_insert(scope);
            }
        }
        program
    }

    fn unconfigured(&self, root: &str) -> MemoryWorkspace {
        MemoryWorkspace::new(MemoryOptions {
            roots: vec![root.to_owned()],
            ..MemoryOptions::default()
        })
        .with_supplied_files(Arc::clone(&self.files))
    }

    /// The configuration that decides the options of the file `paths` names.
    pub(crate) fn configuration(&self, paths: &ProjectPaths) -> Option<String> {
        self.followed(paths)?.tsconfig_path
    }

    /// What `configuration` brings into its programs without an import.
    pub(crate) fn ambient(
        workspace: &MemoryWorkspace,
        configuration: &IdeProjectConfig,
    ) -> Ambient {
        let config = configuration.tsconfig_path.clone().unwrap_or_default();
        Ambient {
            declarations: named_declarations(configuration),
            packages: load_type_packages(workspace, &config),
            references: TypeReferences::new(workspace, Some(&config)),
            config,
        }
    }

    /// The text of the file at `canonical_id`.
    pub(crate) fn read(&self, canonical_id: &str) -> Option<Arc<str>> {
        self.files.read(canonical_id)
    }

    /// Where the file at `canonical_id` is really stored.
    pub(crate) fn real_path(&self, canonical_id: &str) -> Option<String> {
        self.files.real_path(canonical_id)
    }

    /// Every path asked of the caller so far, in path order.
    pub(crate) fn requested(&self) -> Vec<RequestedFile> {
        let not_utf8 = self.not_utf8.lock().unwrap_or_else(PoisonError::into_inner);
        self.files
            .requested()
            .into_iter()
            .filter(|(id, _)| !self.given.contains_key(id))
            .filter_map(|(id, found)| {
                let path = self.paths.external(&id)?.to_owned();
                let outcome = if found {
                    RequestOutcome::Found
                } else if not_utf8.contains(&id) {
                    RequestOutcome::NotUtf8
                } else {
                    RequestOutcome::NotFound
                };
                Some(RequestedFile { path, outcome })
            })
            .collect()
    }
}

/// Where the files of one program are read and their imports resolved: all with
/// the options of that program's configuration, as TypeScript does it, and not
/// with those of a configuration that lies nearer to the importing file.
pub(crate) struct Program {
    /// One for each root an input names, in path order: a directory comes before
    /// what is inside it.
    pub(crate) scopes: Vec<Rc<Scope>>,
    /// Where the inputs belong, and the configuration they follow.
    given: HashMap<String, Rc<Scope>>,
    /// Where the other files belong that the inputs reach.
    reached: Reached,
    /// The files that belong to none of the scopes, whichever lead to them.
    disowned: BTreeSet<String>,
    /// The files that were in the hands of a scope around them until it was
    /// known which scopes lead to them.
    lent: BTreeSet<String>,
}

/// By canonical id, the widest of the scopes that lead to a file and are around
/// it, or `None` where only others do.
pub(crate) type Reached = BTreeMap<String, Option<Rc<Scope>>>;

/// What each file leads to, all by canonical id.
pub(crate) type Leads = HashMap<String, Vec<String>>;

/// The files that belong elsewhere than they did, each with where it did and
/// where it does.
pub(crate) type Moved = BTreeMap<String, (Option<Rc<Scope>>, Option<Rc<Scope>>)>;

impl Program {
    /// Where the file at `canonical_id` belongs: an input to its own root, and
    /// any other file to the widest root around it of the inputs that reach it.
    /// Outside the roots of all that do, a file is looked up without a bound,
    /// as each root does it that is not around the file.
    pub(crate) fn scope(&self, canonical_id: &str) -> Rc<Scope> {
        let mut scopes = self.scopes.iter();
        let given = self.given.get(canonical_id);
        let scope = given
            .or_else(|| self.reached.get(canonical_id)?.as_ref())
            .or_else(|| scopes.find(|scope| !is_inside(canonical_id, &scope.root)))
            .unwrap_or(&self.scopes[0]);
        Rc::clone(scope)
    }

    /// Whether it is known where the file at `canonical_id` belongs, now that
    /// the scope at `from` leads to it. That scope takes a new file inside it.
    pub(crate) fn claim(&mut self, canonical_id: &str, from: usize) -> bool {
        let is_known = self.given.contains_key(canonical_id)
            || self.disowned.contains(canonical_id)
            || self.reached.contains_key(canonical_id);
        let scope = &self.scopes[from];
        if is_known || !is_inside(canonical_id, &scope.root) {
            return is_known;
        }
        let scope = Some(Rc::clone(scope));
        self.reached.insert(canonical_id.to_owned(), scope);
        true
    }

    /// Let the file at `canonical_id`, which no scope around it leads to so far,
    /// belong to the innermost of those there are: one may still lead to it, and
    /// nothing above its root may be asked for by then. A file is lent once.
    /// After that, and outside of all roots, it belongs to no scope.
    pub(crate) fn lend(&mut self, canonical_id: &str) {
        let mut innermost_first = self.scopes.iter().rev();
        let around = innermost_first.find(|scope| is_inside(canonical_id, &scope.root));
        let scope = around
            .filter(|_| self.lent.insert(canonical_id.to_owned()))
            .map(Rc::clone);
        self.reached.insert(canonical_id.to_owned(), scope);
    }

    /// How many files were lent so far.
    pub(crate) fn lent(&self) -> usize {
        self.lent.len()
    }

    /// Where the files belong that the inputs reach if each file leads to those
    /// that `leads` has for it. `starts` are the files each scope sets out from.
    pub(crate) fn reach(&self, starts: &[Vec<&str>], leads: &Leads) -> Reached {
        let mut reached = Reached::new();
        // The wider ones are first, and what they claim stays theirs.
        for (scope, starts) in self.scopes.iter().zip(starts) {
            let mut pending = starts.clone();
            let mut seen = HashSet::new();
            while let Some(id) = pending.pop() {
                if !seen.insert(id) {
                    continue;
                }
                if !self.given.contains_key(id) {
                    let belongs = reached.entry(id.to_owned()).or_default();
                    let is_free = belongs.is_none() && !self.disowned.contains(id);
                    if is_free && is_inside(id, &scope.root) {
                        *belongs = Some(Rc::clone(scope));
                    }
                }
                pending.extend(leads.get(id).into_iter().flatten().map(String::as_str));
            }
        }
        reached
    }

    /// Let the file at `canonical_id` belong to none of the scopes for good.
    pub(crate) fn disown(&mut self, canonical_id: String) {
        self.reached.remove(&canonical_id);
        self.disowned.insert(canonical_id);
    }

    /// Let the files belong where `reached` says, and answer which of them
    /// belonged elsewhere.
    pub(crate) fn settle(&mut self, reached: Reached) -> Moved {
        let before = std::mem::replace(&mut self.reached, reached);
        let belongs = |reached: &Reached, id: &str| reached.get(id).cloned().flatten();
        let ids: BTreeSet<&String> = before.keys().chain(self.reached.keys()).collect();
        let moves = ids.into_iter().map(|id| {
            let sides = (belongs(&before, id), belongs(&self.reached, id));
            (id.clone(), sides)
        });
        let root = |scope: &Option<Rc<Scope>>| scope.as_ref().map(|scope| scope.root.clone());
        moves
            .filter(|(_, (was, is))| root(was) != root(is))
            .collect()
    }

    /// A file that moved because it had moved itself, given what the files led
    /// to in each walk and which moved after it. More walks than files that
    /// moved are certain to show one. Of a whole circle it is the first by path.
    pub(crate) fn circling(
        &self,
        starts: &[Vec<&str>],
        walks: &[(Leads, Moved)],
    ) -> Option<String> {
        let (_, last) = walks.last()?;
        let mut trail = vec![last.keys().next()?.as_str()];
        for pair in walks.windows(2).rev() {
            let [(before, _), (now, moved)] = pair else {
                return None;
            };
            let id = *trail.last()?;
            let cause = self.cause(id, moved.get(id)?, starts, before, now)?;
            if let Some(at) = trail.iter().position(|id| *id == cause) {
                return trail[at..].iter().min().map(|id| (*id).to_owned());
            }
            trail.push(cause);
        }
        None
    }

    /// Which file made the one at `canonical_id` move from one scope to another
    /// when the files led to `now` and no longer to `before`: the first that
    /// leads elsewhere on a way by which the file was won or lost.
    fn cause<'a>(
        &self,
        canonical_id: &str,
        (was, is): &(Option<Rc<Scope>>, Option<Rc<Scope>>),
        starts: &[Vec<&'a str>],
        before: &'a Leads,
        now: &'a Leads,
    ) -> Option<&'a str> {
        // Of two scopes around one file the wider one decides.
        let (scope, there, elsewhere) = match (was, is) {
            (Some(was), Some(is)) if is_inside(&is.root, &was.root) => (was, before, now),
            (_, Some(is)) => (is, now, before),
            (was, None) => (was.as_ref()?, before, now),
        };
        let from = self.scopes.iter().position(|it| Rc::ptr_eq(it, scope))?;
        let starts = starts[from].iter().map(|id| (*id, None));
        let mut pending: VecDeque<(&str, Option<&str>)> = starts.collect();
        let mut seen = HashSet::new();
        while let Some((id, changed)) = pending.pop_front() {
            if id == canonical_id {
                return changed;
            }
            if !seen.insert(id) {
                continue;
            }
            let kept = elsewhere.get(id);
            let leads = there.get(id).into_iter().flatten();
            pending.extend(leads.map(|led| {
                let is_kept = kept.is_some_and(|kept| kept.contains(led));
                (led.as_str(), changed.or((!is_kept).then_some(id)))
            }));
        }
        None
    }
}

/// The part of a program below one root.
pub(crate) struct Scope {
    pub(crate) root: String,
    pub(crate) workspace: MemoryWorkspace,
    /// The project the program is.
    pub(crate) project: ProjectOwnership,
    configured: IdeProjectConfig,
    /// Whether declarations come before code that `paths` or `baseUrl` name.
    declarations_first: bool,
    /// What each import led to, by the importer's directory and the specifier.
    /// The answer depends on nothing else: the files and the project stay as
    /// they are, and all files of a directory look in the same places.
    resolved: RefCell<HashMap<(String, String), Option<String>>>,
    /// How many imports were looked up.
    #[cfg(test)]
    pub(crate) lookups: std::cell::Cell<usize>,
}

impl Scope {
    /// The canonical id of the file the import `specifier` of `importer` names.
    pub(crate) fn resolve(&self, importer: &str, specifier: &str) -> Option<String> {
        let directory = parent(importer).unwrap_or("/").to_owned();
        let asked = (directory, specifier.to_owned());
        if let Some(found) = self.resolved.borrow().get(&asked) {
            return found.clone();
        }
        let found = self.look_up(importer, specifier);
        self.resolved.borrow_mut().insert(asked, found.clone());
        found
    }

    fn look_up(&self, importer: &str, specifier: &str) -> Option<String> {
        #[cfg(test)]
        self.lookups.set(self.lookups.get() + 1);
        if let Some(found) = self.aliased(importer, specifier) {
            return Some(found);
        }
        let found = self.found(importer, specifier);
        let settled = found.as_ref().is_some_and(|found| {
            let aliased = found.resolution_kind == ResolutionKind::TsConfigPath;
            !is_javascript(&found.source_id) || aliased && !self.declarations_first
        });
        let found = found.map(|found| found.source_id);
        if settled || specifier.starts_with('#') {
            return found;
        }
        // Whatever declares a package anywhere comes before its code.
        installed_declarations(
            &self.workspace,
            &self.configured,
            &self.root,
            importer,
            specifier,
        )
        .or(found)
    }

    /// The file `paths` name for an import, unless it is code and declarations
    /// come first: then all of them are asked for those before any for code.
    fn aliased(&self, importer: &str, specifier: &str) -> Option<String> {
        path_targets(&self.workspace, &self.configured, specifier).find_map(|(path, is_answer)| {
            if is_answer {
                return Some(path);
            }
            let found = self.found(importer, &path)?.source_id;
            (!self.declarations_first || !is_javascript(&found)).then_some(found)
        })
    }

    /// What the workspace itself makes of an import.
    fn found(&self, importer: &str, specifier: &str) -> Option<ResolveResult> {
        let context = ResolutionContext {
            phase: ResolvePhase::ProviderGraph,
            kind: ResolveRequestKind::TypeImport,
        };
        let workspace = &self.workspace;
        workspace
            .resolve_import_from_project_outcome(&self.project, None, importer, specifier, context)
            .into_transient_result()
    }
}

/// The global declarations of a configuration's programs.
pub(crate) struct Ambient {
    /// The configuration's canonical id.
    pub(crate) config: String,
    /// The declaration files it names, by canonical id. One may not exist.
    pub(crate) declarations: Vec<String>,
    /// The packages of its `types`.
    pub(crate) packages: Vec<String>,
    /// How those and the type references of its files are resolved.
    pub(crate) references: TypeReferences,
}

/// The caller's files under the engine's ids.
struct CallerFiles {
    files: Arc<dyn FileAccess>,
    given: Arc<BTreeMap<String, Arc<str>>>,
    paths: ProjectPaths,
    not_utf8: Arc<Mutex<BTreeSet<String>>>,
}

impl SuppliedFileSource for CallerFiles {
    fn read(&self, canonical_id: &str) -> Option<Arc<str>> {
        if let Some(text) = self.given.get(canonical_id) {
            return Some(Arc::clone(text));
        }
        let bytes = self.files.read_file(self.paths.external(canonical_id)?)?;
        match String::from_utf8(bytes) {
            Ok(text) => Some(text.into()),
            Err(_) => {
                self.not_utf8
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(canonical_id.to_owned());
                None
            }
        }
    }

    fn real_path(&self, canonical_id: &str) -> Option<String> {
        if self.given.contains_key(canonical_id) {
            return None;
        }
        let stored = self.files.real_path(self.paths.external(canonical_id)?)?;
        self.paths.internal(&stored)
    }
}

/// The configuration that the file `paths` names follows. Looked at are the
/// nearest one and those it references, then the ones in the directories above
/// until one of them owns the file.
///
/// Which one owns it is the workspace's own decision, the one an editor makes.
/// A file none of them owns has no project there; here it follows the nearest
/// configuration, since the caller asked about this very file.
fn followed(workspace: &MemoryWorkspace, paths: &ProjectPaths) -> Option<IdeProjectConfig> {
    let file = CanonicalPath::new(&paths.file);
    let mut seen: Vec<IdeProjectConfig> = Vec::new();
    let mut owner = None;
    for directory in paths.directories() {
        let Some(config) = ["tsconfig.json", "jsconfig.json"]
            .iter()
            .map(|name| join(directory, name))
            .find(|config| workspace.read_file(config).is_some())
        else {
            continue;
        };
        add_with_references(workspace, &config, &paths.root, &mut seen);
        let configurations: Vec<_> = seen
            .iter()
            .filter_map(|project| project.tsconfig_path.clone())
            .collect();
        let snapshot = build_selected_projects_snapshot(
            workspace,
            &configurations,
            &paths.root,
            SnapshotGeneration::default(),
        );
        // By what the configurations say, since no directory can be listed.
        if let Some(found) = snapshot.default_configured_owner_for_generated_unit(&file) {
            owner = snapshot
                .tsconfig_path(found)
                .map(|path| path.as_str().to_owned());
            break;
        }
        let ends_search = seen.iter().any(|project| {
            project.tsconfig_path.as_ref() == Some(&config)
                && project.compiler_options.disable_solution_searching
        });
        if ends_search {
            break;
        }
    }
    match owner {
        Some(owner) => seen
            .into_iter()
            .find(|project| project.tsconfig_path.as_ref() == Some(&owner)),
        None => seen.into_iter().next(),
    }
}

/// What a program with the configuration `followed` resolves its imports with.
/// TypeScript gives a program one set of options, for whatever file it reaches,
/// also one that another configuration covers. Only the files of a project it
/// refers to keep the options of that project.
fn projects_of(
    workspace: &MemoryWorkspace,
    followed: Option<&IdeProjectConfig>,
    root: &str,
) -> Vec<IdeProjectConfig> {
    let mut projects = Vec::new();
    let mut uncovered = ide_project_config(root.to_owned(), root.to_owned(), None);
    if let Some(followed) = followed {
        uncovered.compiler_options = followed.compiler_options.clone();
        if let Some(config) = &followed.tsconfig_path {
            add_with_references(workspace, config, root, &mut projects);
        }
    }
    projects.push(uncovered);
    projects
}

/// The project of `config` alone.
fn project_of(workspace: &MemoryWorkspace, config: &str, root: &str) -> IdeProjectConfig {
    let directory = parent(config).unwrap_or(root).to_owned();
    configured_ide_project(workspace, directory, root.to_owned(), config)
}

/// Add the project of `config` and of every one it references to `projects`,
/// each once.
fn add_with_references(
    workspace: &MemoryWorkspace,
    config: &str,
    root: &str,
    projects: &mut Vec<IdeProjectConfig>,
) {
    let mut pending = VecDeque::from([config.to_owned()]);
    while let Some(config) = pending.pop_front() {
        let known = |project: &IdeProjectConfig| project.tsconfig_path.as_ref() == Some(&config);
        if projects.iter().any(known) {
            continue;
        }
        let mut project = project_of(workspace, &config, root);
        project.references = load_project_references(workspace, &config);
        pending.extend(project.references.iter().cloned());
        projects.push(project);
    }
}

/// The files `project` names one by one that hold declarations: nothing has to
/// import those for them to be part of the program. What a pattern of its
/// `include` matches is not known, since no directory can be listed.
fn named_declarations(project: &IdeProjectConfig) -> Vec<String> {
    let spec = &project.membership.spec;
    let files = spec.files.iter().map(CanonicalPath::as_str);
    let included = spec.include.iter().map(CompiledGlob::as_str);
    let included = included
        .filter(|entry| !entry.contains(['*', '?', '[']))
        .filter(|entry| spec.matches(&CanonicalPath::new(entry)));
    let mut named: Vec<String> = Vec::new();
    for id in files.chain(included).filter(|id| is_declaration(id)) {
        if !named.iter().any(|known| known == id) {
            named.push(id.to_owned());
        }
    }
    named
}

fn is_declaration(id: &str) -> bool {
    match LanguageRegistry::global().classify_static(id) {
        StaticClassification::Resolved(language) => {
            language.script_source_type() == Some(ScriptSourceType::Dts)
        }
        StaticClassification::Gated(_) | StaticClassification::Unknown => false,
    }
}
