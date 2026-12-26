//! What TypeScript knows about a project's components and modules, from a
//! compiler the caller supplies.
//!
//! [`TypeHost`] is the caller's handle. An instance of it is one worker thread
//! ([`worker`]) that starts the compiler's process ([`process`], [`compiler`])
//! and speaks to it ([`classic`], [`native`]), serves it the project's files
//! and the components' virtual documents ([`sources`]), and brings positions
//! into and out of them ([`query`]).

mod classic;
mod compiler;
mod native;
mod process;
mod query;
mod sources;
mod syntax;
mod worker;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

pub use compiler::{Compiler, CompilerKind};
pub use process::{HostProcess, ProcessSpec, StartProcess};
pub(crate) use query::queries_of;
pub use query::{Answer, Declaration, Query, QueryKind, SelectedSignature, Unavailable};
pub use worker::CancelToken;

use crate::input::{AnalyzeError, FileAccess};
use worker::Instance;

/// What a [`TypeHost`] is started with.
///
/// Whatever would run code of the project is off, and has an option of its
/// own that turns it on for this one host.
#[derive(Clone)]
pub struct TypeHostOptions {
    root: String,
    compiler: Compiler,
    env: BTreeMap<String, String>,
    starter: Arc<dyn StartProcess>,
    program_files: Vec<String>,
    tsconfig: Option<String>,
    start_timeout: Option<Duration>,
    allowed: AllowedOptions,
}

impl TypeHostOptions {
    /// A host for the project in the directory `root`, an absolute path, that
    /// runs `compiler`.
    pub fn new(root: impl Into<String>, compiler: Compiler) -> Self {
        Self {
            root: root.into(),
            compiler,
            env: BTreeMap::new(),
            starter: Arc::new(process::Direct),
            program_files: Vec::new(),
            tsconfig: None,
            start_timeout: None,
            allowed: AllowedOptions::default(),
        }
    }

    /// Give the host's processes this environment variable.
    ///
    /// They get no other than those named here. Node.js needs `SystemRoot` on
    /// Windows.
    #[must_use]
    pub fn env(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.insert(name.into(), value.into());
        self
    }

    /// Start every process of the host with `start`, and none any other way.
    #[must_use]
    pub fn start_process(mut self, start: impl StartProcess + 'static) -> Self {
        self.starter = Arc::new(start);
        self
    }

    /// Hold these files in every program besides the files asked about and
    /// what they import, such as `src/env.d.ts`. A path is absolute or
    /// relative to the root.
    ///
    /// The host cannot list a directory, so the patterns in a configuration's
    /// `include` bring in no file. Its `files` do.
    ///
    /// Files that are asked about and that no program would hold otherwise are
    /// each answered in a program of their own. Naming them here puts them in
    /// one, which is much faster when there are many.
    #[must_use]
    pub fn program_files<P: Into<String>>(mut self, paths: impl IntoIterator<Item = P>) -> Self {
        self.program_files.extend(paths.into_iter().map(Into::into));
        self
    }

    /// Take the compiler options of every file from the configuration at
    /// `path`, absolute or relative to the root.
    ///
    /// By default each file has those of the nearest `tsconfig.json` or
    /// `jsconfig.json` that covers it.
    #[must_use]
    pub fn tsconfig(mut self, path: impl Into<String>) -> Self {
        self.tsconfig = Some(path.into());
        self
    }

    /// Fail the start when the compiler has not answered after `timeout`. By
    /// default it is waited for as long as it runs.
    #[must_use]
    pub fn start_timeout(mut self, timeout: Duration) -> Self {
        self.start_timeout = Some(timeout);
        self
    }

    /// Allow a compiler or a runtime that lies inside the root. **This runs
    /// code the project supplies.**
    #[must_use]
    pub fn allow_workspace_compiler(mut self) -> Self {
        self.allowed.workspace_compiler = true;
        self
    }

    /// Load the language-service plugins a project's configuration names under
    /// `plugins`. **This runs code the project supplies.**
    ///
    /// Only the classic compiler has them.
    #[must_use]
    pub fn allow_plugins(mut self) -> Self {
        self.allowed.plugins = true;
        self
    }

    /// Apply the program transformers a project's configuration names: the
    /// entries of `plugins` with a `transform` and `"transformProgram": true`,
    /// as ts-patch defines them. **This runs code the project supplies.**
    ///
    /// Only the classic compiler has them.
    #[must_use]
    pub fn allow_transformers(mut self) -> Self {
        self.allowed.transformers = true;
        self
    }

    /// Before the compiler is started, run the script `name` of the
    /// `package.json` in the root, with the system's shell and in the root.
    /// **This runs code the project supplies.**
    #[must_use]
    pub fn run_package_script(mut self, name: impl Into<String>) -> Self {
        self.allowed.package_script = Some(name.into());
        self
    }
}

impl fmt::Debug for TypeHostOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The environment may hold secrets.
        f.debug_struct("TypeHostOptions")
            .field("root", &self.root)
            .field("compiler", &self.compiler)
            .field("program_files", &self.program_files)
            .field("tsconfig", &self.tsconfig)
            .field("start_timeout", &self.start_timeout)
            .field("allowed", &self.allowed)
            .finish_non_exhaustive()
    }
}

/// The options in force that run code a project supplies. All off by default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct AllowedOptions {
    /// [`TypeHostOptions::allow_workspace_compiler`]
    pub workspace_compiler: bool,
    /// [`TypeHostOptions::allow_plugins`]
    pub plugins: bool,
    /// [`TypeHostOptions::allow_transformers`]
    pub transformers: bool,
    /// The script given to [`TypeHostOptions::run_package_script`].
    pub package_script: Option<String>,
}

/// What a [`TypeHost`] can be asked, and what it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Capabilities {
    pub compiler: CompilerKind,
    /// The compiler's version, which is a supported one.
    pub version: String,
    /// The versions this kind of compiler is supported in.
    pub supported_versions: &'static str,
    /// Per file extension, the queries that are answered.
    pub files: Vec<FileSupport>,
    /// The policy every answer of this host is produced under.
    pub allowed: AllowedOptions,
}

/// The queries answered for one type of file.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct FileSupport {
    /// With its dot, such as `.vue`.
    pub extension: &'static str,
    /// Empty when the host answers nothing about these files.
    pub queries: &'static [QueryKind],
}

/// How long one request may take.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct RequestOptions {
    deadline: Option<Instant>,
    cancel: Option<CancelToken>,
}

impl RequestOptions {
    /// No deadline, and nothing that cancels the request.
    pub fn new() -> Self {
        Self::default()
    }

    /// Fail with [`TypeHostError::Timeout`] when there is no answer by
    /// `deadline`.
    #[must_use]
    pub fn deadline(mut self, deadline: Instant) -> Self {
        self.deadline = Some(deadline);
        self
    }

    /// Fail with [`TypeHostError::Cancelled`] as soon as `token` is cancelled.
    #[must_use]
    pub fn cancel(mut self, token: &CancelToken) -> Self {
        self.cancel = Some(token.clone());
        self
    }
}

/// A TypeScript compiler of the caller's choosing over the caller's files.
///
/// It answers what TypeScript resolves at a position of a `.vue`, TypeScript
/// or JavaScript file, in positions of the files as they were written. No
/// editor and no language server is involved.
///
/// The files are the ones [`FileAccess`] returns. Each path is read once, so
/// a host shows one state of the project: [`restart`](Self::restart) it, or
/// start another beside it, for a later one. Hosts share nothing, and any
/// number of them can run at once.
///
/// Dropping the host shuts it down.
pub struct TypeHost {
    options: TypeHostOptions,
    files: Arc<dyn FileAccess>,
    running: Mutex<Option<Arc<Instance>>>,
    version: String,
}

impl TypeHost {
    /// Start the compiler and wait until it can be asked.
    ///
    /// # Errors
    ///
    /// When the compiler is not there, is not allowed, is of a version that is
    /// not supported or does not start. No process is left running, and no
    /// other compiler is tried.
    pub fn start(
        options: TypeHostOptions,
        files: impl FileAccess + 'static,
    ) -> Result<Self, TypeHostError> {
        let files: Arc<dyn FileAccess> = Arc::new(files);
        let instance = Instance::start(&options, &files)?;
        Ok(Self {
            version: instance.version().to_owned(),
            running: Mutex::new(Some(Arc::new(instance))),
            options,
            files,
        })
    }

    /// Answer `queries` in order, in one exchange with the compiler for many
    /// of them.
    ///
    /// Every query has an answer: one that cannot be answered says so in its
    /// own [`Answer`] and does not affect the others.
    ///
    /// Requests are worked on one after another; use several hosts to have
    /// answers in parallel. A request that is given up on does not end the
    /// compiler's work at once, so a following one may have to wait for it.
    ///
    /// # Errors
    ///
    /// When the request as a whole fails; see [`TypeHostError`].
    pub fn query(
        &self,
        queries: &[Query],
        options: &RequestOptions,
    ) -> Result<Vec<Answer>, TypeHostError> {
        let instance = self.lock().clone();
        instance
            .ok_or(TypeHostError::Stopped)?
            .query(queries, options)
    }

    /// Answer a single query; see [`query`](Self::query).
    ///
    /// # Errors
    ///
    /// When the request fails; see [`TypeHostError`].
    pub fn query_one(
        &self,
        query: &Query,
        options: &RequestOptions,
    ) -> Result<Answer, TypeHostError> {
        let mut answers = self.query(std::slice::from_ref(query), options)?;
        answers.pop().ok_or_else(|| TypeHostError::Internal {
            message: "a query has no answer".to_owned(),
        })
    }

    /// The directory of the project, as the caller gave it.
    pub(crate) fn root(&self) -> &str {
        &self.options.root
    }

    /// The compiler in use, what it can be asked, and the options in force.
    pub fn capabilities(&self) -> Capabilities {
        let compiler = self.options.compiler.kind();
        Capabilities {
            compiler,
            version: self.version.clone(),
            supported_versions: compiler.supported_versions(),
            files: query::file_support()
                .map(|(extension, queries)| FileSupport { extension, queries })
                .collect(),
            allowed: self.options.allowed.clone(),
        }
    }

    /// End the compiler if it runs, and start it again with the same options.
    /// Every file is read anew.
    ///
    /// # Errors
    ///
    /// As [`start`](Self::start). The host is then stopped, and can be
    /// restarted again.
    pub fn restart(&mut self) -> Result<(), TypeHostError> {
        self.shutdown();
        let instance = Instance::start(&self.options, &self.files)?;
        instance.version().clone_into(&mut self.version);
        *self.lock() = Some(Arc::new(instance));
        Ok(())
    }

    /// End every process of the host and wait until they are gone. Requests
    /// under way, and every later one, fail with [`TypeHostError::Stopped`].
    pub fn shutdown(&self) {
        let instance = self.lock().take();
        if let Some(instance) = instance {
            instance.stop();
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Arc<Instance>>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for TypeHost {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl fmt::Debug for TypeHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TypeHost")
            .field("options", &self.options)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

/// Why a [`TypeHost`] did not start, or a request to it failed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TypeHostError {
    /// The root, or a path among the options, is not one the host can use.
    InvalidPath { path: String, reason: &'static str },
    /// There is nothing at a path the options name.
    NotFound { path: String },
    /// What is at `path` is not the compiler or runtime it was named as.
    NotACompiler { path: String, reason: String },
    /// The compiler or its runtime lies inside the root, which only the
    /// method `option` of [`TypeHostOptions`] allows.
    InsideWorkspace { path: String, option: &'static str },
    /// Verter's generated code is not supported in this version.
    UnsupportedVersion {
        kind: CompilerKind,
        version: String,
        supported: &'static str,
    },
    /// The compiler has nothing the method `option` of [`TypeHostOptions`]
    /// could turn on.
    UnsupportedOption {
        kind: CompilerKind,
        option: &'static str,
    },
    /// A process could not be started, or ended before it could be asked.
    StartFailed { program: String, message: String },
    /// The package script is missing or failed.
    ScriptFailed { script: String, message: String },
    /// There was no answer in the time allowed.
    Timeout,
    /// The request was cancelled.
    Cancelled,
    /// The compiler's process ended by itself. The host can be
    /// [restarted](TypeHost::restart).
    Crashed { message: String },
    /// The host was shut down.
    Stopped,
    /// The compiler could not work on the request.
    RequestFailed { message: String },
    /// Verter failed to do its part. This is a defect in Verter.
    Internal { message: String },
}

impl fmt::Display for TypeHostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath { path, reason } => write!(f, "invalid path `{path}`: {reason}"),
            Self::NotFound { path } => write!(f, "there is nothing at `{path}`"),
            Self::NotACompiler { path, reason } => write!(f, "`{path}` cannot be used: {reason}"),
            Self::InsideWorkspace { path, option } => write!(
                f,
                "`{path}` lies inside the workspace, whose code is not run unless \
                 `TypeHostOptions::{option}` allows it"
            ),
            Self::UnsupportedVersion {
                kind,
                version,
                supported,
            } => {
                let kind = match kind {
                    CompilerKind::Classic => "classic",
                    CompilerKind::Native => "native",
                };
                write!(
                    f,
                    "TypeScript {version} is not supported as a {kind} compiler; the supported \
                     versions are {supported}"
                )
            }
            Self::UnsupportedOption { kind, option } => {
                write!(f, "`TypeHostOptions::{option}` does nothing for {kind:?}")
            }
            Self::StartFailed { program, message } => {
                write!(f, "`{program}` could not be started: {message}")
            }
            Self::ScriptFailed { script, message } => {
                write!(f, "the package script `{script}` failed: {message}")
            }
            Self::Timeout => f.write_str("there was no answer in the time allowed"),
            Self::Cancelled => f.write_str("the request was cancelled"),
            Self::Crashed { message } => write!(f, "the compiler ended: {message}"),
            Self::Stopped => f.write_str("the host is shut down"),
            Self::RequestFailed { message } => write!(f, "the compiler failed: {message}"),
            Self::Internal { message } => write!(f, "the request failed: {message}"),
        }
    }
}

impl std::error::Error for TypeHostError {}

impl From<AnalyzeError> for TypeHostError {
    fn from(error: AnalyzeError) -> Self {
        match error {
            AnalyzeError::InvalidPath { path, reason } => Self::InvalidPath { path, reason },
            other => Self::Internal {
                message: other.to_string(),
            },
        }
    }
}
