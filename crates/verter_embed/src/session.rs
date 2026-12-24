//! One component loaded into the engine every Verter product runs on.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};

use verter_execution::pool_size::PoolSize;
use verter_scheduler::scheduler::SchedulerConfig;
use verter_semantic::analysis::AnalysisScope;
use verter_session::{
    HostConfig, HostDiagnostic, HostResourcePolicy, PoolPolicy, PoolSpawn, UpsertRequest,
    VerterHost,
};
use verter_session_query::analysis::file_analysis::FileAnalysisSnapshot;
use verter_session_query::resolution::IdeProjectConfig;
use verter_span::Span;
use verter_workspace::config::{load_compiler_options, load_project_references};
use verter_workspace::resolver::ide_project_config;
use verter_workspace::snapshot_builder::configured_ide_project;
use verter_workspace::{
    CanonicalPath, MemoryOptions, MemoryWorkspace, SuppliedFileSource, SuppliedFiles,
    WorkspaceAccess, WorkspaceRead,
};

use crate::input::{AnalyzeError, ComponentInput, FileAccess, RequestOutcome, RequestedFile};
use crate::model::{ByteRange, Location};
use crate::paths::{join, parent, ProjectPaths};

/// One component, its project configuration and the caller's files, in an
/// engine instance of its own.
pub(crate) struct Session {
    pub(crate) host: VerterHost,
    pub(crate) paths: ProjectPaths,
    pub(crate) source: Arc<str>,
    /// What parsing the component reported.
    pub(crate) parse_diagnostics: Vec<HostDiagnostic>,
    files: Arc<SuppliedFiles>,
    not_utf8: Arc<Mutex<BTreeSet<String>>>,
}

impl Session {
    pub(crate) fn open(
        input: &ComponentInput<'_>,
        files: Arc<dyn FileAccess>,
    ) -> Result<Self, AnalyzeError> {
        let paths = ProjectPaths::new(input.path, input.root)?;
        if u32::try_from(input.source.len()).is_err() {
            return Err(AnalyzeError::TooLarge);
        }
        let source: Arc<str> = std::str::from_utf8(input.source)
            .map_err(|error| AnalyzeError::NotUtf8 {
                offset: error.valid_up_to(),
            })?
            .into();

        let not_utf8 = Arc::<Mutex<BTreeSet<String>>>::default();
        let files = Arc::new(SuppliedFiles::new(Arc::new(CallerFiles {
            files,
            paths: paths.clone(),
            not_utf8: Arc::clone(&not_utf8),
        })));
        let workspace = MemoryWorkspace::new(MemoryOptions {
            roots: vec![paths.root.clone()],
            ..MemoryOptions::default()
        })
        .with_supplied_files(Arc::clone(&files));
        workspace.inject_file(paths.file.clone(), Arc::clone(&source));
        workspace.configure_resolver(projects(&workspace, &paths));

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
        if file_language != verter_language::FileLanguage::vue() {
            return Err(AnalyzeError::UnsupportedFile {
                path: input.path.to_owned(),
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
            parse_diagnostics: update.diagnostics.diagnostics.clone(),
            files,
            not_utf8,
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
        let not_utf8 = self.not_utf8.lock().unwrap_or_else(PoisonError::into_inner);
        self.files
            .requested()
            .into_iter()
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

    /// `span` of the file at `canonical_id` as callers see it.
    pub(crate) fn location(&self, canonical_id: &str, span: Span) -> Option<Location> {
        Some(Location {
            path: self.paths.external(canonical_id)?.to_owned(),
            range: byte_range(span),
        })
    }

    /// `span` of the component itself.
    pub(crate) fn own_location(&self, span: Span) -> Location {
        Location {
            path: self.path().to_owned(),
            range: byte_range(span),
        }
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

/// The caller's files under the engine's ids.
struct CallerFiles {
    files: Arc<dyn FileAccess>,
    paths: ProjectPaths,
    not_utf8: Arc<Mutex<BTreeSet<String>>>,
}

impl SuppliedFileSource for CallerFiles {
    fn read(&self, canonical_id: &str) -> Option<Arc<str>> {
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
}

/// The projects imports are resolved with: the nearest configuration that
/// covers the component together with the projects it references, and a
/// project without configuration for the files none of them covers.
fn projects(workspace: &MemoryWorkspace, paths: &ProjectPaths) -> Vec<IdeProjectConfig> {
    let file = CanonicalPath::new(&paths.file);
    let mut uncovered = ide_project_config(paths.root.clone(), paths.root.clone(), None);
    let mut nearest = None;
    for directory in paths.directories() {
        let Some(config) = ["tsconfig.json", "jsconfig.json"]
            .iter()
            .map(|name| join(directory, name))
            .find(|config| workspace.read_file(config).is_some())
        else {
            continue;
        };
        let mut projects = with_references(workspace, &config, &paths.root);
        if projects
            .iter()
            .any(|project| project.membership.contains(&file))
        {
            projects.push(uncovered);
            return projects;
        }
        nearest.get_or_insert(config);
    }
    // A component no configuration covers still follows the options beside it,
    // as an editor shows it.
    if let Some(config) = nearest {
        uncovered.compiler_options = load_compiler_options(workspace, &config);
    }
    vec![uncovered]
}

fn with_references(workspace: &MemoryWorkspace, config: &str, root: &str) -> Vec<IdeProjectConfig> {
    let mut pending = vec![config.to_owned()];
    let mut projects = Vec::new();
    let mut next = 0;
    while let Some(config) = pending.get(next).cloned() {
        next += 1;
        let directory = parent(&config).unwrap_or(root).to_owned();
        let mut project = configured_ide_project(workspace, directory, root.to_owned(), &config);
        project.references = load_project_references(workspace, &config);
        for reference in &project.references {
            if !pending.contains(reference) {
                pending.push(reference.clone());
            }
        }
        projects.push(project);
    }
    projects
}
