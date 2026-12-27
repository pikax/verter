//! Starting a type host's processes, and counting them.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use verter_embed::{FileAccess, HostProcess, ProcessSpec, StartProcess};

use super::support::Overlay;

/// A directory that exists nowhere.
pub(crate) const ROOT: &str = if cfg!(windows) {
    "c:/no-such-project"
} else {
    "/no-such-project"
};

/// A name with something in it for each reading of a path that changes a name:
/// both cases, an escape, a fragment, a space, and a letter with an accent in
/// one character and in two.
const EXACT: &str = "Type%20Script#5 \u{e9}e\u{301}";

/// What such a reading makes of it.
const ALIKE: [&str; 8] = [
    "type%20script#5 \u{e9}e\u{301}",
    "TYPE%20SCRIPT#5 \u{c9}E\u{301}",
    "Type Script#5 \u{e9}e\u{301}",
    "Type%2520Script%235%20%C3%A9e%CC%81",
    "Type%20Script",
    "Type%20Script#5",
    "Type%20Script#5 \u{e9}\u{e9}",
    "Type%20Script#5 e\u{301}e\u{301}",
];

/// Paths in `base` that a careless reading takes for each other, each with the
/// word its files are to say. The first is the one that is checked. A path the
/// system itself takes for one that was made before is left out.
pub(crate) fn alike(base: &Path) -> impl Iterator<Item = (PathBuf, &'static str)> + '_ {
    std::iter::once((EXACT, "checked"))
        .chain(ALIKE.map(|name| (name, "other")))
        .map(|(name, word)| (base.join(name), word))
        .filter(|(path, _)| !path.exists())
}

/// Starts processes as it is told to, and knows how many are left.
#[derive(Clone, Default)]
pub(crate) struct Watch {
    /// Given to every process instead of its own arguments.
    instead: Option<&'static [&'static str]>,
    specs: Arc<Mutex<Vec<ProcessSpec>>>,
    children: Arc<Mutex<Vec<Arc<Mutex<Child>>>>>,
    left: Arc<AtomicUsize>,
}

pub(crate) struct Watched {
    child: Arc<Mutex<Child>>,
    left: Arc<AtomicUsize>,
}

impl Watch {
    /// Gives every process `args` instead of its own arguments.
    pub(crate) fn giving(args: &'static [&'static str]) -> Self {
        Self {
            instead: Some(args),
            ..Self::default()
        }
    }

    pub(crate) fn started(&self) -> Vec<ProcessSpec> {
        self.specs.lock().expect("no panic").clone()
    }

    pub(crate) fn left(&self) -> usize {
        self.left.load(Ordering::SeqCst)
    }

    pub(crate) fn kill_all(&self) {
        for child in &*self.children.lock().expect("no panic") {
            // One that has ended is no concern.
            let _ = child.lock().expect("no panic").kill();
        }
    }
}

impl StartProcess for Watch {
    fn start(&self, spec: &ProcessSpec) -> io::Result<Box<dyn HostProcess>> {
        self.specs.lock().expect("no panic").push(spec.clone());
        let mut command = Command::new(&spec.program);
        match self.instead {
            Some(args) => command.args(args),
            None => command.args(&spec.args),
        };
        let child = command
            .env_clear()
            .envs(&spec.env)
            .current_dir(&spec.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let child = Arc::new(Mutex::new(child));
        self.children
            .lock()
            .expect("no panic")
            .push(Arc::clone(&child));
        self.left.fetch_add(1, Ordering::SeqCst);
        let left = Arc::clone(&self.left);
        Ok(Box::new(Watched { child, left }))
    }
}

impl HostProcess for Watched {
    fn take_stdin(&mut self) -> Option<Box<dyn io::Write + Send>> {
        self.child.lock().expect("no panic").take_stdin()
    }

    fn take_stdout(&mut self) -> Option<Box<dyn io::Read + Send>> {
        self.child.lock().expect("no panic").take_stdout()
    }

    fn kill(&mut self) -> io::Result<()> {
        self.child.lock().expect("no panic").kill()
    }

    fn try_wait(&mut self) -> io::Result<Option<bool>> {
        HostProcess::try_wait(&mut *self.child.lock().expect("no panic"))
    }

    fn wait(&mut self) -> io::Result<()> {
        HostProcess::wait(&mut *self.child.lock().expect("no panic"))?;
        self.left.fetch_sub(1, Ordering::SeqCst);
        Ok(())
    }
}

/// Files that call a function when the one with this name is read.
pub(crate) struct Told<F>(pub(crate) Overlay, pub(crate) &'static str, pub(crate) F);

impl<F: Fn() + Send + Sync> FileAccess for Told<F> {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        if path.ends_with(self.1) {
            self.2();
        }
        self.0.read_file(path)
    }
}

pub(crate) fn files() -> Overlay {
    Overlay::new(
        ROOT,
        [("a.ts", "export const a = 1\n"), ("b.ts", "let b = ''\n")],
    )
}
