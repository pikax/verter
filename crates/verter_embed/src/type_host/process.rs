//! The child processes of a type host, started the caller's way or this one.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use verter_tsgo_api::process::{configure_tree_spawn_std, TreeKill};

use super::TypeHostError;

/// A process a type host needs.
///
/// Its standard input and output have to be pipes the host can take. Its
/// standard error carries nothing the host reads.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProcessSpec {
    /// Absolute.
    pub program: PathBuf,
    pub args: Vec<String>,
    /// The whole environment: nothing of this process's own is to be added.
    pub env: BTreeMap<String, String>,
    /// Absolute.
    pub cwd: PathBuf,
}

/// Starts the processes of a type host.
///
/// Every function that takes a [`ProcessSpec`] and returns a [`HostProcess`]
/// is one, so a program can start them under an isolation of its own. It is
/// expected to return promptly.
pub trait StartProcess: Send + Sync {
    /// Start one process.
    ///
    /// # Errors
    ///
    /// When it cannot be started. Nothing else is started in its place.
    fn start(&self, spec: &ProcessSpec) -> io::Result<Box<dyn HostProcess>>;
}

impl<F> StartProcess for F
where
    F: Fn(&ProcessSpec) -> io::Result<Box<dyn HostProcess>> + Send + Sync,
{
    fn start(&self, spec: &ProcessSpec) -> io::Result<Box<dyn HostProcess>> {
        self(spec)
    }
}

/// A process started for a type host. [`std::process::Child`] is one.
pub trait HostProcess: Send {
    /// The pipe to its standard input, the first time it is asked for.
    fn take_stdin(&mut self) -> Option<Box<dyn Write + Send>>;
    /// The pipe from its standard output, the first time it is asked for.
    fn take_stdout(&mut self) -> Option<Box<dyn Read + Send>>;
    /// End it now, with whatever it started. Not an error when it has ended.
    ///
    /// # Errors
    ///
    /// When it could not be ended.
    fn kill(&mut self) -> io::Result<()>;
    /// Whether it succeeded, or `None` while it runs.
    ///
    /// # Errors
    ///
    /// When its state cannot be told.
    fn try_wait(&mut self) -> io::Result<Option<bool>>;
    /// Wait for it to end, and give up what the system keeps of it.
    ///
    /// # Errors
    ///
    /// When it cannot be waited for.
    fn wait(&mut self) -> io::Result<()>;
}

impl HostProcess for Child {
    fn take_stdin(&mut self) -> Option<Box<dyn Write + Send>> {
        Some(Box::new(self.stdin.take()?))
    }

    fn take_stdout(&mut self) -> Option<Box<dyn Read + Send>> {
        Some(Box::new(self.stdout.take()?))
    }

    fn kill(&mut self) -> io::Result<()> {
        Self::kill(self)
    }

    fn try_wait(&mut self) -> io::Result<Option<bool>> {
        Ok(Self::try_wait(self)?.map(|status| status.success()))
    }

    fn wait(&mut self) -> io::Result<()> {
        Self::wait(self).map(drop)
    }
}

/// How a host starts processes when its caller does not.
pub(super) struct Direct;

impl StartProcess for Direct {
    fn start(&self, spec: &ProcessSpec) -> io::Result<Box<dyn HostProcess>> {
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .env_clear()
            .envs(&spec.env)
            .current_dir(&spec.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let child = configure_tree_spawn_std(&mut command).spawn()?;
        let tree = TreeKill::arm(child.id());
        Ok(Box::new(Tree { child, tree }))
    }
}

/// A process that is ended together with those it started.
struct Tree {
    child: Child,
    tree: TreeKill,
}

impl HostProcess for Tree {
    fn take_stdin(&mut self) -> Option<Box<dyn Write + Send>> {
        self.child.take_stdin()
    }

    fn take_stdout(&mut self) -> Option<Box<dyn Read + Send>> {
        self.child.take_stdout()
    }

    fn kill(&mut self) -> io::Result<()> {
        self.tree.kill_tree();
        self.child.kill()
    }

    fn try_wait(&mut self) -> io::Result<Option<bool>> {
        HostProcess::try_wait(&mut self.child)
    }

    fn wait(&mut self) -> io::Result<()> {
        HostProcess::wait(&mut self.child)
    }
}

/// The two ends of a started process.
pub(super) struct Pipes {
    pub(super) to: Box<dyn Write + Send>,
    pub(super) from: Box<dyn Read + Send>,
}

/// Every process of one host instance. Once stopped, none can be started.
pub(super) struct Processes {
    starter: Arc<dyn StartProcess>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    stopped: bool,
    running: Option<Box<dyn HostProcess>>,
    /// Whether what runs is to run until it is stopped.
    stays: bool,
}

impl Processes {
    pub(super) fn new(starter: Arc<dyn StartProcess>) -> Self {
        Self {
            starter,
            state: Mutex::default(),
        }
    }

    /// Start a process that is to run until it is stopped. One runs at a time:
    /// the one before must have ended.
    pub(super) fn start(&self, spec: &ProcessSpec) -> Result<Pipes, TypeHostError> {
        self.start_one(spec, true)
    }

    fn start_one(&self, spec: &ProcessSpec, stays: bool) -> Result<Pipes, TypeHostError> {
        let failed = |message: String| TypeHostError::StartFailed {
            program: spec.program.display().to_string(),
            message,
        };
        // Held while starting, so that stopping never misses a process.
        let mut state = self.state();
        if state.stopped {
            return Err(TypeHostError::Stopped);
        }
        let mut process = self
            .starter
            .start(spec)
            .map_err(|error| failed(error.to_string()))?;
        let pipes = process.take_stdin().zip(process.take_stdout());
        state.running = Some(process);
        state.stays = stays;
        match pipes {
            Some((to, from)) => Ok(Pipes { to, from }),
            None => {
                end(&mut state);
                Err(failed("its input and output are no pipes".to_owned()))
            }
        }
    }

    /// Run a process that takes no input to its end, and answer what it wrote
    /// and whether it succeeded.
    pub(super) fn run(&self, spec: &ProcessSpec) -> Result<(Vec<u8>, bool), TypeHostError> {
        let Pipes { to, mut from } = self.start_one(spec, false)?;
        drop(to);
        let mut written = Vec::new();
        // A process that is stopped meanwhile is told apart below.
        let _ = from.read_to_end(&mut written);
        // It may close its output before it ends. The lock is not kept in
        // between, so that it can be stopped.
        let mut pause = Duration::from_millis(1);
        loop {
            let mut state = self.state();
            let Some(process) = state.running.as_mut() else {
                return Err(TypeHostError::Stopped);
            };
            let ended = process.try_wait();
            if let Ok(None) = ended {
                drop(state);
                std::thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_millis(50));
                continue;
            }
            end(&mut state);
            return match ended {
                Ok(success) => Ok((written, success == Some(true))),
                Err(error) => Err(TypeHostError::StartFailed {
                    program: spec.program.display().to_string(),
                    message: error.to_string(),
                }),
            };
        }
    }

    /// End what runs and refuse to start more. Whether this call did it.
    pub(super) fn stop(&self) -> bool {
        let mut state = self.state();
        end(&mut state);
        !std::mem::replace(&mut state.stopped, true)
    }

    /// Whether a process that was to stay has ended by itself. What its pipes
    /// say does not count: another process may hold them.
    pub(super) fn has_lost_one(&self) -> bool {
        let mut state = self.state();
        let State { running, stays, .. } = &mut *state;
        let running = running.as_mut().filter(|_| *stays);
        running.is_some_and(|process| !matches!(process.try_wait(), Ok(None)))
    }

    pub(super) fn is_stopped(&self) -> bool {
        self.state().stopped
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn end(state: &mut State) {
    if let Some(mut process) = state.running.take() {
        // Also after it ended by itself, for what it may have left running.
        // One that cannot be ended is not waited for.
        if process.kill().is_ok() {
            let _ = process.wait();
        }
    }
}
