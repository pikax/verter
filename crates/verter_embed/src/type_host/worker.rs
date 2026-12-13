//! One run of a compiler: the thread that owns it, and the requests to it.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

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

/// How long a caller waits at most before it looks whether the compiler still
/// runs.
const LOOK: Duration = Duration::from_millis(50);

/// Queries asked together, by their place in the request, and the file a program
/// of their own is about.
type Part<'a> = (Option<&'a str>, Vec<&'a (usize, Ask)>);

type Reply = Result<Vec<Answer>, TypeHostError>;

/// A compiler that has been started.
///
/// Its programs are those of a configuration: the files that belong to every
/// one of its programs, and at most one more. What a program holds decides what
/// its files can see, so it depends on nothing that was asked before.
pub(super) trait Engine {
    /// For each of `files`, whether the program of `configuration` holds it
    /// without its being added.
    fn holds(
        &mut self,
        configuration: Option<&str>,
        files: &[String],
        sources: &Sources,
    ) -> Result<Vec<bool>, Failure>;

    /// Answer `asks` in the program of `configuration` with the file `extra`
    /// added. Per ask, what is said about each of its positions, or `None`
    /// when its file is not in the program.
    fn answer(
        &mut self,
        configuration: Option<&str>,
        extra: Option<&str>,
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
    requests: Arc<Waiters>,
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
        let installation = Installation::find(options, &root)?;

        let processes = Arc::new(Processes::new(Arc::clone(&options.starter)));
        let requests = Arc::<Waiters>::default();
        let (jobs, queue) = channel();
        let (started, ready) = channel();
        let run = Run {
            options: options.clone(),
            files: Arc::clone(files),
            root,
            installation,
            ends: Ends {
                processes: Arc::clone(&processes),
                requests: Arc::clone(&requests),
            },
        };
        let program = run.installation.program.display().to_string();
        std::thread::Builder::new()
            .name("verter-type-host".to_owned())
            .spawn(move || run.work(&started, &queue))
            .map_err(|error| TypeHostError::Internal {
                message: format!("no thread could be started: {error}"),
            })?;

        let deadline = options
            .start_timeout
            .and_then(|timeout| Instant::now().checked_add(timeout));
        let failed = |message: &str| TypeHostError::StartFailed {
            program,
            message: message.to_owned(),
        };
        let version = match wait(&ready, deadline, &processes) {
            Waited::Answer(version) => version?,
            Waited::Late => {
                processes.stop();
                return Err(TypeHostError::Timeout);
            }
            Waited::Lost => {
                processes.stop();
                return Err(failed(ENDED));
            }
            Waited::Unanswered => return Err(failed("the project's files could not be read")),
        };
        Ok(Self {
            version,
            jobs,
            processes,
            requests,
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
        if options.deadline.is_some_and(|at| at <= Instant::now()) {
            return Err(TypeHostError::Timeout);
        }
        // Dropped on return, which ends the interest in the request.
        let _cancelled = match &options.cancel {
            Some(token) => Some(token.requests.register(&waiter)?),
            None => None,
        };
        let _ended = self.requests.register(&waiter)?;
        let job = Job {
            queries: queries.to_vec(),
            waiter: waiter.clone(),
        };
        // Without a worker to take the job, the end of the run answers it.
        let _ = self.jobs.send(job);
        match wait(&answer, options.deadline, &self.processes) {
            Waited::Answer(reply) => reply,
            Waited::Late => {
                waiter.abandoned.store(true, Ordering::Relaxed);
                Err(TypeHostError::Timeout)
            }
            Waited::Lost => {
                let message = ENDED.to_owned();
                end_run(
                    &self.processes,
                    &self.requests,
                    &TypeHostError::Crashed { message },
                );
                // This request is among those that were just answered.
                answer.recv().unwrap_or_else(|_| Err(unreadable()))
            }
            Waited::Unanswered => Err(unreadable()),
        }
    }

    pub(super) fn stop(&self) {
        // The worker may be waiting for a file of the caller's, so it is not
        // the one to say so.
        self.requests.end(&TypeHostError::Stopped);
        self.processes.stop();
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What is said of a compiler that is found to have ended.
const ENDED: &str = "its process is gone";

/// How waiting for the worker went.
enum Waited<T> {
    Answer(T),
    /// The deadline passed.
    Late,
    /// The compiler has ended by itself.
    Lost,
    /// The worker ended without a word.
    Unanswered,
}

/// Wait for what the worker says. It may be waiting for a file of the caller's
/// and see nothing of the compiler, so whoever waits looks after that too.
fn wait<T>(answer: &Receiver<T>, deadline: Option<Instant>, processes: &Processes) -> Waited<T> {
    loop {
        let left = deadline.map(|at| at.saturating_duration_since(Instant::now()));
        match answer.recv_timeout(left.map_or(LOOK, |left| left.min(LOOK))) {
            Ok(answer) => return Waited::Answer(answer),
            Err(RecvTimeoutError::Disconnected) => return Waited::Unanswered,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if processes.has_lost_one() {
            // The worker may have had its last words.
            return answer.try_recv().map_or(Waited::Lost, Waited::Answer);
        }
        if deadline.is_some_and(|at| at <= Instant::now()) {
            return Waited::Late;
        }
    }
}

/// The run is over because of `reason`, unless it was before.
fn end_run(processes: &Processes, requests: &Waiters, reason: &TypeHostError) {
    // Nothing may be left running when a caller hears of it.
    processes.stop();
    requests.end(reason);
}

/// Why a request ends when the worker does without a word.
fn unreadable() -> TypeHostError {
    TypeHostError::Internal {
        message: "the project's files could not be read".to_owned(),
    }
}

/// Ends the processes and every request when the thread that serves them ends
/// in any way.
struct Ends {
    processes: Arc<Processes>,
    requests: Arc<Waiters>,
}

impl Ends {
    fn now(&self, reason: &TypeHostError) {
        end_run(&self.processes, &self.requests, reason);
    }
}

impl Drop for Ends {
    fn drop(&mut self) {
        self.now(&unreadable());
    }
}

/// What the worker thread runs on.
struct Run {
    options: TypeHostOptions,
    files: Arc<dyn FileAccess>,
    root: ProjectPaths,
    installation: Installation,
    ends: Ends,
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
                self.ends.processes.stop();
                let _ = started.send(Err(error));
                return;
            }
        };
        while let Ok(Job { queries, waiter }) = queue.recv() {
            let reply = match request(&mut *engine, &queries, &waiter.abandoned, &sources) {
                Err(Refused::Ended(message)) => {
                    self.ends.now(&TypeHostError::Crashed { message });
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
        let processes = &*self.ends.processes;
        let sources = Sources::new(
            &self.root,
            Arc::clone(&self.files),
            &installation.library,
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
        let (_, succeeded) = self.ends.processes.run(&ProcessSpec {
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

impl From<Failure> for Refused {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Ended(message) => Self::Ended(message),
            Failure::Request(message) => Self::Request(TypeHostError::RequestFailed { message }),
        }
    }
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
    for (configuration, mut asked) in programs {
        let configuration = configuration.as_deref();
        asked.sort_by(|(_, one), (_, other)| one.file.cmp(&other.file));
        let by_file = || asked.chunk_by(|(_, one), (_, other)| one.file == other.file);
        let files: Vec<String> = by_file().map(|asked| asked[0].1.file.clone()).collect();
        given_up()?;
        let held = engine.holds(configuration, &files, sources)?;
        if held.len() != files.len() {
            return Err(Refused::Ended("it did not say what it holds".to_owned()));
        }
        // Files of the configuration's own program are asked about together.
        // Any other is in a program of its own: beside another of them it
        // would see that one's global declarations too.
        let mut together: Vec<&(usize, Ask)> = Vec::new();
        let mut parts: Vec<Part<'_>> = Vec::new();
        for (asked, held) in by_file().zip(held) {
            if held {
                together.extend(asked);
            } else {
                let file = asked[0].1.file.as_str();
                parts.extend(
                    asked
                        .chunks(PART)
                        .map(|part| (Some(file), part.iter().collect())),
                );
            }
        }
        parts.extend(together.chunks(PART).map(|part| (None, part.to_vec())));
        for (extra, part) in parts {
            given_up()?;
            let asks: Vec<Ask> = part.iter().map(|(_, ask)| ask.clone()).collect();
            let said = engine.answer(configuration, extra, &asks, sources)?;
            if said.len() != asks.len() {
                return Err(Refused::Ended("it did not answer every query".to_owned()));
            }
            for ((index, ask), said) in part.into_iter().zip(said) {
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
    requests: Arc<Waiters>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    /// Fail every request that has this token with
    /// [`TypeHostError::Cancelled`].
    pub fn cancel(&self) {
        self.requests.end(&TypeHostError::Cancelled);
    }

    pub fn is_cancelled(&self) -> bool {
        self.requests.lock().over.is_some()
    }
}

impl fmt::Debug for CancelToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CancelToken")
            .field("cancelled", &self.is_cancelled())
            .finish_non_exhaustive()
    }
}

/// The requests that end together, whatever the worker is doing.
#[derive(Default)]
struct Waiters {
    state: Mutex<Waiting>,
}

#[derive(Default)]
struct Waiting {
    /// Why no request is taken any more.
    over: Option<TypeHostError>,
    registered: u64,
    requests: BTreeMap<u64, Waiter>,
}

impl Waiters {
    fn register(&self, waiter: &Waiter) -> Result<Registration<'_>, TypeHostError> {
        let mut state = self.lock();
        if let Some(reason) = &state.over {
            return Err(reason.clone());
        }
        let id = state.registered;
        state.registered += 1;
        state.requests.insert(id, waiter.clone());
        Ok(Registration { among: self, id })
    }

    /// Fail every request that waits, and every later one, with `reason`. The
    /// first reason given stays.
    fn end(&self, reason: &TypeHostError) {
        let mut state = self.lock();
        let reason = state.over.get_or_insert_with(|| reason.clone()).clone();
        for waiter in std::mem::take(&mut state.requests).into_values() {
            waiter.abandoned.store(true, Ordering::Relaxed);
            let _ = waiter.reply.send(Err(reason.clone()));
        }
    }

    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Registration<'a> {
    among: &'a Waiters,
    id: u64,
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        self.among.lock().requests.remove(&self.id);
    }
}

#[cfg(test)]
mod tests {
    use std::io::{self, Read, Write};

    use super::super::process::HostProcess;
    use super::*;

    /// A process that runs until it is told to have ended. Its output stays
    /// open, as when another process holds it too.
    #[derive(Clone, Default)]
    struct Pretended {
        ended: Arc<AtomicBool>,
        cleared: Arc<AtomicBool>,
    }

    impl HostProcess for Pretended {
        fn take_stdin(&mut self) -> Option<Box<dyn Write + Send>> {
            Some(Box::new(io::sink()))
        }

        fn take_stdout(&mut self) -> Option<Box<dyn Read + Send>> {
            Some(Box::new(io::empty()))
        }

        fn kill(&mut self) -> io::Result<()> {
            Ok(())
        }

        fn try_wait(&mut self) -> io::Result<Option<bool>> {
            Ok(self.ended.load(Ordering::SeqCst).then_some(false))
        }

        fn wait(&mut self) -> io::Result<()> {
            self.cleared.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    /// An instance over `process`, and the queue of its worker, which is not
    /// there: whoever has the queue holds the requests.
    fn held(process: &Pretended) -> (Instance, Receiver<Job>) {
        let process = process.clone();
        let start = move |_: &ProcessSpec| -> io::Result<Box<dyn HostProcess>> {
            Ok(Box::new(process.clone()))
        };
        let processes = Processes::new(Arc::new(start));
        let spec = ProcessSpec {
            program: "compiler".into(),
            args: Vec::new(),
            env: BTreeMap::new(),
            cwd: ".".into(),
        };
        processes.start(&spec).expect("it starts");
        let (jobs, queue) = channel();
        let instance = Instance {
            version: String::new(),
            jobs,
            processes: Arc::new(processes),
            requests: Arc::default(),
        };
        (instance, queue)
    }

    /// The next request in the queue. The time decides nothing: it ends the wait
    /// for a request that was answered before it got here.
    fn next(queue: &Receiver<Job>) -> Job {
        let asked = queue.recv_timeout(Duration::from_secs(5));
        asked.expect("a request ended before it was in the queue")
    }

    /// Two requests are in the queue of a worker that can see nothing: the one
    /// under way and the one behind it, which could also be given up on.
    #[test]
    fn requests_in_the_queue_end_with_the_compiler() {
        let process = Pretended::default();
        let (instance, queue) = held(&process);
        // The deadline decides nothing: it keeps a lost request from hanging.
        let options = RequestOptions::new().deadline(Instant::now() + Duration::from_secs(5));
        let cancellable = options.clone().cancel(&CancelToken::new());
        let gone = Some(TypeHostError::Crashed {
            message: ENDED.to_owned(),
        });
        std::thread::scope(|scope| {
            // A job is in the queue only after its request waits.
            let asked = [&options, &cancellable].map(|options| {
                let asked = scope.spawn(|| instance.query(&[], options));
                (asked, next(&queue))
            });
            assert_eq!(instance.requests.lock().requests.len(), 2);

            process.ended.store(true, Ordering::SeqCst);
            for (asked, _held) in asked {
                assert_eq!(asked.join().expect("no panic").err(), gone);
            }
        });
        assert!(process.cleared.load(Ordering::SeqCst));
        let later = instance.query(&[], &options);
        assert_eq!(later.err(), gone, "a later request");
        assert!(queue.try_recv().is_err(), "it was not asked");
    }

    /// The same two, ended by the caller.
    #[test]
    fn requests_in_the_queue_end_with_their_token_and_with_the_run() {
        let (instance, queue) = held(&Pretended::default());
        let token = CancelToken::new();
        // The deadline decides nothing: it keeps a lost request from hanging.
        let options = RequestOptions::new().deadline(Instant::now() + Duration::from_secs(5));
        let cancellable = options.clone().cancel(&token);
        let waiting = || instance.requests.lock().requests.len();
        std::thread::scope(|scope| {
            // A job is taken from the queue only after its request waits, and
            // held so that nothing but an end answers it.
            let first = scope.spawn(|| instance.query(&[], &options));
            let _first = next(&queue);
            let second = scope.spawn(|| instance.query(&[], &cancellable));
            let _second = next(&queue);
            assert_eq!(waiting(), 2);

            token.cancel();
            let second = second.join().expect("no panic");
            assert_eq!(second.err(), Some(TypeHostError::Cancelled));
            assert_eq!(waiting(), 1, "the other request still waits");

            instance.stop();
            let first = first.join().expect("no panic");
            assert_eq!(first.err(), Some(TypeHostError::Stopped));
        });
        assert_eq!(waiting(), 0);
        let later = instance.query(&[], &options);
        assert_eq!(later.err(), Some(TypeHostError::Stopped));
        assert!(queue.try_recv().is_err(), "it was not asked");
    }
}
