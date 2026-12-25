//! One run of a compiler: the thread that owns it, and the requests to it.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

use serde::Deserialize;

use super::classic::Classic;
use super::compiler::{CompilerKind, Installation};
use super::native::Native;
use super::process::{ProcessSpec, Processes};
use super::query::{self, Answer, Ask, Planned, Query, Said};
use super::sources::Sources;
use super::{RequestOptions, TypeHostError, TypeHostOptions};
use crate::input::FileAccess;
use crate::paths::{join, ProjectPaths};

/// The queries put to a compiler at once. Between two such parts a request
/// that was given up on is dropped.
const PART: usize = 256;

type Reply = Result<Vec<Answer>, TypeHostError>;

/// A compiler that has been started.
pub(super) trait Engine {
    /// Answer `asks` in one program, that of `configuration`, which holds the
    /// files `roots`. Per ask, what is said about each of its positions, or
    /// `None` when its file is not in the program.
    fn answer(
        &mut self,
        configuration: Option<&str>,
        roots: &[String],
        asks: &[Ask],
        sources: &Sources,
    ) -> Result<Vec<Option<Vec<Said>>>, Failure>;
}

/// Why a compiler has no answer.
#[derive(Debug)]
pub(super) enum Failure {
    /// It cannot be spoken to any more.
    Ended(String),
    /// It failed on this request and can be sent another.
    Request(String),
}

/// What an engine is started for.
pub(super) struct Start<'a> {
    pub(super) installation: &'a Installation,
    pub(super) env: &'a BTreeMap<String, String>,
    pub(super) processes: &'a Processes,
    pub(super) sources: &'a Sources,
    /// The names of the files that are in every program.
    pub(super) roots: Vec<String>,
    pub(super) plugins: bool,
    pub(super) transformers: bool,
}

/// One run of a compiler.
pub(super) struct Instance {
    version: String,
    jobs: Sender<Job>,
    processes: Arc<Processes>,
    ended: Arc<OnceLock<TypeHostError>>,
}

struct Job {
    queries: Vec<Query>,
    waiter: Waiter,
}

/// Where the answer to a request is waited for.
#[derive(Clone)]
struct Waiter {
    reply: Sender<Reply>,
    abandoned: Arc<AtomicBool>,
}

impl Instance {
    /// Start the compiler, and return when it can be asked.
    pub(super) fn start(
        options: &TypeHostOptions,
        files: &Arc<dyn FileAccess>,
    ) -> Result<Self, TypeHostError> {
        let root = ProjectPaths::at_root(&options.root)?;
        let kind = options.compiler.kind();
        for (asked, option) in [
            (options.allowed.plugins, "allow_plugins"),
            (options.allowed.transformers, "allow_transformers"),
        ] {
            if asked && kind == CompilerKind::Native {
                return Err(TypeHostError::UnsupportedOption { kind, option });
            }
        }
        let installation =
            Installation::find(&options.compiler, &root, options.allowed.workspace_compiler)?;

        let processes = Arc::new(Processes::new(Arc::clone(&options.starter)));
        let ended = Arc::<OnceLock<TypeHostError>>::default();
        let (jobs, queue) = channel();
        let (started, ready) = channel();
        let run = Run {
            options: options.clone(),
            files: Arc::clone(files),
            root,
            installation,
            processes: Stopping(Arc::clone(&processes)),
            ended: Arc::clone(&ended),
        };
        let program = run.installation.program.display().to_string();
        std::thread::Builder::new()
            .name("verter-type-host".to_owned())
            .spawn(move || run.work(&started, &queue))
            .map_err(|error| TypeHostError::Internal {
                message: format!("no thread could be started: {error}"),
            })?;

        let version = match options.start_timeout {
            None => ready.recv().ok(),
            Some(timeout) => match ready.recv_timeout(timeout) {
                Err(RecvTimeoutError::Timeout) => {
                    processes.stop();
                    return Err(TypeHostError::Timeout);
                }
                answer => answer.ok(),
            },
        };
        let version = version.unwrap_or_else(|| {
            Err(TypeHostError::StartFailed {
                program,
                message: "the project's files could not be read".to_owned(),
            })
        })?;
        Ok(Self {
            version,
            jobs,
            processes,
            ended,
        })
    }

    pub(super) fn version(&self) -> &str {
        &self.version
    }

    pub(super) fn query(&self, queries: &[Query], options: &RequestOptions) -> Reply {
        let (reply, answer) = channel();
        let waiter = Waiter {
            reply,
            abandoned: Arc::default(),
        };
        let remaining = options
            .deadline
            .map(|deadline| deadline.saturating_duration_since(Instant::now()));
        if remaining.is_some_and(|remaining| remaining.is_zero()) {
            return Err(TypeHostError::Timeout);
        }
        // Dropped on return, which ends the token's interest in the request.
        let _registered = match &options.cancel {
            Some(token) => Some(token.register(&waiter)?),
            None => None,
        };
        let job = Job {
            queries: queries.to_vec(),
            waiter: waiter.clone(),
        };
        if self.jobs.send(job).is_err() {
            return Err(self.reason());
        }
        let abandoned = Arc::clone(&waiter.abandoned);
        // The worker's and the token's ends remain.
        drop(waiter);
        let answer = match remaining {
            None => answer.recv().ok(),
            Some(remaining) => match answer.recv_timeout(remaining) {
                Err(RecvTimeoutError::Timeout) => {
                    abandoned.store(true, Ordering::Relaxed);
                    return Err(TypeHostError::Timeout);
                }
                answer => answer.ok(),
            },
        };
        answer.unwrap_or_else(|| Err(self.reason()))
    }

    /// Why the worker is gone.
    fn reason(&self) -> TypeHostError {
        self.ended
            .get()
            .cloned()
            .unwrap_or(TypeHostError::Internal {
                message: "the project's files could not be read".to_owned(),
            })
    }

    pub(super) fn stop(&self) {
        let _ = self.ended.set(TypeHostError::Stopped);
        self.processes.stop();
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Stops the processes when the thread that speaks to them ends in any way.
struct Stopping(Arc<Processes>);

impl Drop for Stopping {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// What the worker thread runs on.
struct Run {
    options: TypeHostOptions,
    files: Arc<dyn FileAccess>,
    root: ProjectPaths,
    installation: Installation,
    processes: Stopping,
    ended: Arc<OnceLock<TypeHostError>>,
}

impl Run {
    fn work(self, started: &Sender<Result<String, TypeHostError>>, queue: &Receiver<Job>) {
        let (mut engine, sources) = match self.start() {
            Ok((engine, sources, version)) => {
                let _ = started.send(Ok(version));
                (engine, sources)
            }
            Err(error) => {
                // Nothing may be left running when the caller hears of it.
                self.processes.0.stop();
                let _ = started.send(Err(error));
                return;
            }
        };
        while let Ok(Job { queries, waiter }) = queue.recv() {
            let reply = match request(&mut *engine, &queries, &waiter.abandoned, &sources) {
                Err(Refused::Ended(message)) => {
                    // Whoever stopped the processes has said so already.
                    let _ = self.ended.set(TypeHostError::Crashed { message });
                    self.processes.0.stop();
                    let ended = self.ended.get().cloned();
                    let _ = waiter
                        .reply
                        .send(Err(ended.unwrap_or(TypeHostError::Stopped)));
                    return;
                }
                Err(Refused::Request(error)) => Err(error),
                Ok(answers) => Ok(answers),
            };
            let _ = waiter.reply.send(reply);
        }
    }

    fn start(&self) -> Result<(Box<dyn Engine>, Sources, String), TypeHostError> {
        let Self {
            options,
            installation,
            ..
        } = self;
        let processes = &*self.processes.0;
        let sources = Sources::new(
            &self.root,
            Arc::clone(&self.files),
            &installation.libraries,
            options.tsconfig.as_deref(),
        )?;
        let mut roots = Vec::new();
        for path in &options.program_files {
            roots.push(sources.program_name(&sources.locate(path)?));
        }
        if let Some(script) = &options.allowed.package_script {
            self.run_script(script, &sources)?;
        }
        let start = Start {
            installation,
            env: &options.env,
            processes,
            sources: &sources,
            roots,
            plugins: options.allowed.plugins,
            transformers: options.allowed.transformers,
        };
        let (engine, version): (Box<dyn Engine>, String) = match installation.kind {
            CompilerKind::Classic => {
                let (engine, version) = Classic::start(&start)?;
                (Box::new(engine), version)
            }
            CompilerKind::Native => {
                let (engine, version) = Native::start(&start)?;
                (Box::new(engine), version)
            }
        };
        Ok((engine, sources, version))
    }

    /// Run a script of the root's `package.json`, as a package manager would
    /// but with the host's environment.
    fn run_script(&self, script: &str, sources: &Sources) -> Result<(), TypeHostError> {
        #[derive(Deserialize)]
        struct Manifest {
            #[serde(default)]
            scripts: BTreeMap<String, String>,
        }
        let failed = |message: &str| TypeHostError::ScriptFailed {
            script: script.to_owned(),
            message: message.to_owned(),
        };
        let manifest = join(&self.root.root, "package.json");
        let manifest = sources
            .original(&manifest)
            .ok_or_else(|| failed("the root has no `package.json`"))?;
        let mut manifest: Manifest = serde_json::from_str(manifest.trim_start_matches('\u{feff}'))
            .map_err(|_| failed("the root's `package.json` cannot be read"))?;
        let command = manifest
            .scripts
            .remove(script)
            .ok_or_else(|| failed("the root's `package.json` does not have it"))?;
        let env = &self.options.env;
        let (shell, args): (&str, &[&str]) = if cfg!(windows) {
            let named = env
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("ComSpec"));
            let shell = named.map(|(_, shell)| shell.as_str());
            let shell = shell.ok_or_else(|| failed("the environment has no `ComSpec`"))?;
            (shell, &["/d", "/s", "/c"])
        } else {
            ("/bin/sh", &["-c"])
        };
        let mut args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
        args.push(command);
        let (_, succeeded) = self.processes.0.run(&ProcessSpec {
            program: shell.into(),
            args,
            env: env.clone(),
            cwd: self.root.root.clone().into(),
        })?;
        if succeeded {
            Ok(())
        } else {
            Err(failed("it did not succeed"))
        }
    }
}

/// Why a request has no answers.
enum Refused {
    Ended(String),
    Request(TypeHostError),
}

fn request(
    engine: &mut dyn Engine,
    queries: &[Query],
    abandoned: &AtomicBool,
    sources: &Sources,
) -> Result<Vec<Answer>, Refused> {
    let given_up = || {
        if abandoned.load(Ordering::Relaxed) {
            // Nobody waits for this answer.
            return Err(Refused::Request(TypeHostError::Cancelled));
        }
        Ok(())
    };
    let mut answers = Vec::with_capacity(queries.len());
    let mut programs: BTreeMap<Option<String>, Vec<(usize, Ask)>> = BTreeMap::new();
    for (index, query) in queries.iter().enumerate() {
        if index % PART == 0 {
            given_up()?;
        }
        match query::plan(query, sources) {
            Planned::Known(answer) => answers.push(Some(answer)),
            Planned::Ask { configuration, ask } => {
                answers.push(None);
                programs
                    .entry(configuration)
                    .or_default()
                    .push((index, ask));
            }
        }
    }
    for (configuration, asked) in programs {
        let mut roots: Vec<String> = asked.iter().map(|(_, ask)| ask.file.clone()).collect();
        roots.sort_unstable();
        roots.dedup();
        for part in asked.chunks(PART) {
            given_up()?;
            let asks: Vec<Ask> = part.iter().map(|(_, ask)| ask.clone()).collect();
            let said = engine
                .answer(configuration.as_deref(), &roots, &asks, sources)
                .map_err(|failure| match failure {
                    Failure::Ended(message) => Refused::Ended(message),
                    Failure::Request(message) => {
                        Refused::Request(TypeHostError::RequestFailed { message })
                    }
                })?;
            if said.len() != asks.len() {
                return Err(Refused::Ended("it did not answer every query".to_owned()));
            }
            for ((index, ask), said) in part.iter().zip(said) {
                let answer = query::answer(ask, said, sources).map_err(Refused::Request)?;
                answers[*index] = Some(answer);
            }
        }
    }
    Ok(answers.into_iter().flatten().collect())
}

/// Cancels requests from another thread.
///
/// A token can be given to any number of requests, one after another or at
/// once. Cancelling it fails those that wait for an answer and every later one.
#[derive(Clone, Default)]
pub struct CancelToken {
    state: Arc<Mutex<Cancellation>>,
}

#[derive(Default)]
struct Cancellation {
    cancelled: bool,
    waiting: BTreeMap<u64, Waiter>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    /// Fail every request that has this token with
    /// [`TypeHostError::Cancelled`].
    pub fn cancel(&self) {
        let mut state = self.lock();
        state.cancelled = true;
        for waiter in std::mem::take(&mut state.waiting).into_values() {
            waiter.abandoned.store(true, Ordering::Relaxed);
            let _ = waiter.reply.send(Err(TypeHostError::Cancelled));
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.lock().cancelled
    }

    fn register(&self, waiter: &Waiter) -> Result<Registration<'_>, TypeHostError> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut state = self.lock();
        if state.cancelled {
            return Err(TypeHostError::Cancelled);
        }
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        state.waiting.insert(id, waiter.clone());
        Ok(Registration { token: self, id })
    }

    fn lock(&self) -> MutexGuard<'_, Cancellation> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl fmt::Debug for CancelToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CancelToken")
            .field("cancelled", &self.is_cancelled())
            .finish_non_exhaustive()
    }
}

struct Registration<'a> {
    token: &'a CancelToken,
    id: u64,
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        self.token.lock().waiting.remove(&self.id);
    }
}
