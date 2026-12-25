//! The processes of a type host: which are started, with what, by whom, and
//! that none is left.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{io, thread};

use verter_embed::{
    Answer, CancelToken, Compiler, CompilerKind, FileAccess, HostProcess, ProcessSpec, Query,
    RequestOptions, StartProcess, TypeHost, TypeHostError, TypeHostOptions,
};

use super::support::{installed, spelled};
use super::type_host::{compiler, node, options, Overlay};

const KINDS: [CompilerKind; 2] = [CompilerKind::Classic, CompilerKind::Native];

/// A directory that exists nowhere.
const ROOT: &str = if cfg!(windows) {
    "c:/no-such-project"
} else {
    "/no-such-project"
};

/// When a caller that should have been answered is taken to wait for ever.
const FOR_EVER: Duration = Duration::from_secs(20);

/// Starts processes as it is told to, and knows how many are left.
#[derive(Clone, Default)]
struct Watch {
    /// Given to every process instead of its own arguments.
    instead: Option<&'static [&'static str]>,
    specs: Arc<Mutex<Vec<ProcessSpec>>>,
    children: Arc<Mutex<Vec<Arc<Mutex<Child>>>>>,
    left: Arc<AtomicUsize>,
}

struct Watched {
    child: Arc<Mutex<Child>>,
    left: Arc<AtomicUsize>,
}

impl Watch {
    fn started(&self) -> Vec<ProcessSpec> {
        self.specs.lock().expect("no panic").clone()
    }

    fn left(&self) -> usize {
        self.left.load(Ordering::SeqCst)
    }

    fn kill_all(&self) {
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

/// Files that call a function when one of them is read.
struct Told<F>(Overlay, &'static str, F);

impl<F: Fn() + Send + Sync> FileAccess for Told<F> {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        if path.ends_with(self.1) {
            self.2();
        }
        self.0.read_file(path)
    }
}

fn files() -> Overlay {
    Overlay::new(
        ROOT,
        [("a.ts", "export const a = 1\n"), ("b.ts", "let b = ''\n")],
    )
}

fn type_of(host: &TypeHost, file: &str, options: &RequestOptions) -> Result<Answer, TypeHostError> {
    let offset = if file == "a.ts" { 13 } else { 4 };
    host.query_one(&Query::type_at(file, offset), options)
}

fn text(answer: &str) -> Result<Answer, TypeHostError> {
    Ok(Answer::Type(Some(answer.to_owned())))
}

/// Run `case` with every kind of compiler that is installed.
fn for_each_kind(case: impl Fn(CompilerKind, TypeHostOptions, Watch)) {
    for kind in KINDS {
        let Some(compiler) = compiler(kind) else {
            eprintln!("skipped: a {kind:?} TypeScript is not installed");
            continue;
        };
        let watch = Watch::default();
        case(
            kind,
            options(ROOT, compiler).start_process(watch.clone()),
            watch,
        );
    }
}

fn environment(spec: &ProcessSpec) -> Vec<(&str, &str)> {
    let env = spec.env.iter().map(|(name, value)| (&**name, &**value));
    env.filter(|(name, _)| *name != "SystemRoot").collect()
}

#[test]
fn every_process_is_started_by_the_caller_and_none_is_left() {
    for_each_kind(|kind, options, watch| {
        let mut host = TypeHost::start(options.env("ONLY", "this"), files()).expect("it starts");
        let none = RequestOptions::new();
        assert_eq!(type_of(&host, "a.ts", &none), text("1"), "{kind:?}");
        let started = watch.started();
        assert!(!started.is_empty());
        for spec in &started {
            assert_eq!(environment(spec), [("ONLY", "this")]);
            assert!(spec.program.is_absolute() && spec.cwd.is_absolute());
        }
        assert_eq!(watch.left(), 1, "one process answers");

        host.shutdown();
        assert_eq!(watch.left(), 0);
        assert_eq!(
            type_of(&host, "a.ts", &none),
            Err(TypeHostError::Stopped),
            "nothing is started for a request"
        );
        assert_eq!(watch.started().len(), started.len());

        host.restart().expect("it starts again");
        assert_eq!(type_of(&host, "b.ts", &none), text("string"));
        drop(host);
        assert_eq!(watch.left(), 0);
    });
}

#[test]
fn a_compiler_inside_the_root_runs_only_when_allowed() {
    let Some(root) = installed() else {
        eprintln!("skipped: TypeScript is not installed");
        return;
    };
    let root = spelled(&root);
    // The package manager stores the package elsewhere and links to it.
    let package = format!("{root}/node_modules/typescript");
    let watch = Watch::default();
    let options = options(&root, Compiler::classic(&package, node())).start_process(watch.clone());
    let refused = TypeHost::start(options.clone(), files()).expect_err("it is the project's");
    assert!(
        matches!(&refused, TypeHostError::InsideWorkspace { path, .. }
            if spelled(Path::new(path)) == package),
        "{refused:?}"
    );
    assert!(
        refused.to_string().contains("allow_workspace_compiler"),
        "{refused}"
    );
    assert_eq!(watch.started(), []);

    let host = TypeHost::start(options.allow_workspace_compiler(), files()).expect("it is allowed");
    assert!(host.capabilities().allowed.workspace_compiler);
    drop(host);
    assert_eq!((watch.started().len(), watch.left()), (1, 0));
}

#[test]
fn a_compiler_that_cannot_be_used_is_not_replaced() {
    let directory = tempfile::tempdir().expect("a directory");
    let package = |name: &str, manifest: &str| {
        let package = directory.path().join(name);
        std::fs::create_dir_all(&package).expect("a directory");
        std::fs::write(package.join("package.json"), manifest).expect("a file");
        package
    };
    let missing = directory.path().join("nowhere");
    let old = package("old", r#"{ "name": "typescript", "version": "4.9.5" }"#);
    let native = package("new", r#"{ "name": "typescript", "version": "7.0.0" }"#);
    let other = package("other", r#"{ "name": "something", "version": "5.9.0" }"#);
    let watch = Watch::default();
    let start = |compiler| {
        let options = options(ROOT, compiler).start_process(watch.clone());
        TypeHost::start(options, files()).expect_err("it cannot be used")
    };

    for compiler in [
        Compiler::classic(&missing, node()),
        Compiler::native(&missing),
    ] {
        let error = start(compiler);
        assert!(matches!(error, TypeHostError::NotFound { .. }), "{error:?}");
        let named = missing.display().to_string();
        assert!(error.to_string().contains(&named), "{error}");
    }
    for (package, version) in [(&old, "4.9.5"), (&native, "7.0.0")] {
        let error = start(Compiler::classic(package, node()));
        assert!(
            matches!(&error, TypeHostError::UnsupportedVersion { version: found, .. }
                if found == version),
            "{error:?}"
        );
    }
    let error = start(Compiler::classic(&other, node()));
    assert!(
        matches!(error, TypeHostError::NotACompiler { .. }),
        "{error:?}"
    );
    assert_eq!(watch.started(), [], "none of these is run");

    // It has to be run to be known.
    let error = start(Compiler::native(node()));
    assert!(
        matches!(
            error,
            TypeHostError::NotACompiler { .. } | TypeHostError::UnsupportedVersion { .. }
        ),
        "{error:?}"
    );
    assert_eq!((watch.started().len(), watch.left()), (1, 0));
}

/// A backslash is a character like any other here, and a separator to
/// TypeScript.
#[cfg(unix)]
#[test]
fn a_compiler_is_judged_by_where_it_is_and_not_by_another_reading_of_its_path() {
    let directory = tempfile::tempdir().expect("a directory");
    let base = directory.path().canonicalize().expect("it exists");
    let package = |name: &str| {
        let package = base.join(name);
        std::fs::create_dir_all(package.join("lib")).expect("a directory");
        let manifest = r#"{ "name": "typescript", "version": "5.9.0" }"#;
        std::fs::write(package.join("package.json"), manifest).expect("a file");
        std::fs::write(package.join("lib/typescript.js"), "").expect("a file");
        package
    };
    let root = spelled(&base.join("root"));
    let start = |package: &Path| {
        let watch = Watch::default();
        let runtime = package.join("package.json");
        let options = options(&root, Compiler::classic(package, runtime));
        let error = TypeHost::start(options.start_process(watch.clone()), files());
        assert_eq!(watch.started(), [], "{}", package.display());
        error.expect_err("it cannot be used")
    };

    // Read the other way, this is `outside/typescript` beside the root.
    let inside = start(&package("root/..\\outside/typescript"));
    assert!(
        matches!(inside, TypeHostError::InsideWorkspace { .. }),
        "{inside:?}"
    );
    // Outside the root, and the compiler could only be told of the other one.
    package("other/typescript");
    let unspeakable = start(&package("x\\..\\other/typescript"));
    assert!(
        matches!(unspeakable, TypeHostError::InvalidPath { .. }),
        "{unspeakable:?}"
    );
}

#[test]
fn a_start_that_fails_leaves_no_process() {
    let Some(compiler) = compiler(CompilerKind::Classic) else {
        eprintln!("skipped: TypeScript is not installed");
        return;
    };
    let start = |instead, timeout| {
        let watch = Watch {
            instead: Some(instead),
            ..Watch::default()
        };
        let mut options = options(ROOT, compiler.clone()).start_process(watch.clone());
        if let Some(timeout) = timeout {
            options = options.start_timeout(timeout);
        }
        let error = TypeHost::start(options, files()).expect_err("nothing answers");
        assert_eq!((watch.started().len(), watch.left()), (1, 0));
        error
    };
    let ends = start(&["-e", ""], None);
    assert!(
        matches!(ends, TypeHostError::StartFailed { .. }),
        "{ends:?}"
    );
    let silent = start(
        &["-e", "setInterval(() => {}, 1e6)"],
        Some(Duration::from_millis(20)),
    );
    assert_eq!(silent, TypeHostError::Timeout);

    let refuse = |_: &ProcessSpec| -> io::Result<Box<dyn HostProcess>> {
        Err(io::Error::other("not in this sandbox"))
    };
    let options = options(ROOT, compiler.clone()).start_process(refuse);
    let error = TypeHost::start(options, files()).expect_err("it is refused");
    assert!(error.to_string().contains("not in this sandbox"), "{error}");
}

#[test]
fn a_request_can_be_given_up_on() {
    for_each_kind(|kind, options, watch| {
        let late = CancelToken::new();
        let (reached, wait) = channel();
        let (release, held) = channel::<()>();
        let held = Mutex::new(held);
        let token = late.clone();
        let read = move || {
            // The compiler is waiting for this file: the request is under way.
            token.cancel();
            let _ = reached.send(());
            let _ = held.lock().expect("no panic").recv();
        };
        let host = TypeHost::start(options, Told(files(), "/b.ts", read)).expect("it starts");
        let none = RequestOptions::new();

        let passed = none.clone().deadline(Instant::now());
        assert_eq!(
            type_of(&host, "a.ts", &passed),
            Err(TypeHostError::Timeout),
            "{kind:?}"
        );
        // The file is held until this has returned.
        assert_eq!(
            type_of(&host, "b.ts", &none.clone().cancel(&late)),
            Err(TypeHostError::Cancelled)
        );
        wait.recv().expect("the file was asked for");
        let soon = none
            .clone()
            .deadline(Instant::now() + Duration::from_millis(20));
        assert_eq!(
            type_of(&host, "a.ts", &soon),
            Err(TypeHostError::Timeout),
            "the request before still holds the compiler"
        );
        assert_eq!(
            type_of(&host, "a.ts", &none.clone().cancel(&late)),
            Err(TypeHostError::Cancelled),
            "a token stays cancelled"
        );
        drop(release);
        // Neither ended the compiler.
        assert_eq!(type_of(&host, "a.ts", &none), text("1"));
        assert_eq!(type_of(&host, "b.ts", &none), text("string"));
        drop(host);
        assert_eq!(watch.left(), 0);
    });
}

/// Ask `host` about `b.ts`, whose file is held until `release` is used or gone,
/// and behind it about `a.ts` with a token that is not cancelled. The answers
/// both have after `end`, while the file is held as `end` left it.
fn answers_after(
    host: &TypeHost,
    reached: &Receiver<()>,
    release: Sender<()>,
    end: impl FnOnce(&Sender<()>),
) -> Vec<Result<Answer, TypeHostError>> {
    let token = CancelToken::new();
    let (answered, answers) = channel();
    thread::scope(|scope| {
        let release = release;
        let (first, second) = (answered.clone(), answered);
        scope.spawn(move || {
            let _ = first.send(type_of(host, "b.ts", &RequestOptions::new()));
        });
        reached.recv().expect("the file was asked for");
        let (asks, asking) = channel();
        let behind = RequestOptions::new().cancel(&token);
        scope.spawn(move || {
            let _ = asks.send(());
            let _ = second.send(type_of(host, "a.ts", &behind));
        });
        asking.recv().expect("no panic");
        end(&release);
        let given = (0..2).map_while(|_| answers.recv_timeout(FOR_EVER).ok());
        let given = given.collect();
        // Lets go of a caller nobody answered.
        token.cancel();
        given
    })
}

#[test]
fn requests_end_with_the_compiler() {
    for_each_kind(|kind, options, watch| {
        let (reached, wait) = channel();
        let (release, held) = channel::<()>();
        let (held, victims) = (Mutex::new(held), watch.clone());
        let read = move || {
            let _ = reached.send(());
            if held.lock().expect("no panic").recv().is_ok() {
                victims.kill_all();
            }
        };
        let files = Told(files(), "/b.ts", read);
        let mut host = TypeHost::start(options, files).expect("it starts");
        let mut answers = answers_after(&host, &wait, release, |release| {
            release.send(()).expect("the file is held");
        });
        assert_eq!(watch.left(), 0, "what crashed is cleared away");
        answers.push(type_of(&host, "b.ts", &RequestOptions::new()));
        assert!(
            matches!(
                &answers[..],
                [
                    Err(TypeHostError::Crashed { .. }),
                    Err(TypeHostError::Crashed { .. }),
                    Err(TypeHostError::Crashed { .. })
                ]
            ),
            "{kind:?}: under way, behind it and later: {answers:?}"
        );
        host.restart().expect("it starts again");
        let answer = type_of(&host, "b.ts", &RequestOptions::new());
        assert_eq!(answer, text("string"));
    });
}

#[test]
fn shutting_down_ends_requests_while_a_file_is_held() {
    for_each_kind(|kind, options, watch| {
        let (reached, wait) = channel();
        let (release, held) = channel::<()>();
        let held = Mutex::new(held);
        let read = move || {
            let _ = reached.send(());
            let _ = held.lock().expect("no panic").recv();
        };
        let host = TypeHost::start(options, Told(files(), "/b.ts", read)).expect("it starts");
        let answers = answers_after(&host, &wait, release, |_| host.shutdown());
        assert_eq!(watch.left(), 0, "{kind:?}");
        let stopped = Err(TypeHostError::Stopped);
        assert_eq!(answers, [stopped.clone(), stopped], "{kind:?}");
    });
}

#[test]
fn hosts_run_side_by_side_and_share_nothing() {
    let Some(compiler) = compiler(CompilerKind::Classic) else {
        eprintln!("skipped: TypeScript is not installed");
        return;
    };
    // Each is held at its file until the other has come as far.
    let together = Arc::new(std::sync::Barrier::new(2));
    let answers: Vec<_> = thread::scope(|scope| {
        let hosts = ["'one'", "'two'"].map(|value| {
            let (compiler, together) = (compiler.clone(), Arc::clone(&together));
            scope.spawn(move || {
                let text = format!("export const a = {value}\n");
                let files = Overlay::new(ROOT, [("a.ts", &text)]);
                let met = AtomicBool::new(false);
                let read = move || {
                    if !met.swap(true, Ordering::SeqCst) {
                        together.wait();
                    }
                };
                let host = TypeHost::start(options(ROOT, compiler), Told(files, "/a.ts", read));
                let host = host.expect("it starts");
                type_of(&host, "a.ts", &RequestOptions::new())
            })
        });
        let hosts = hosts.map(|host| host.join().expect("no panic"));
        hosts.into_iter().collect()
    });
    assert_eq!(answers, [text("\"one\""), text("\"two\"")]);
}

#[test]
fn code_of_the_project_runs_only_when_allowed() {
    let Some(compiler) = compiler(CompilerKind::Classic) else {
        eprintln!("skipped: TypeScript is not installed");
        return;
    };
    let directory = tempfile::tempdir().expect("a directory");
    let real = directory.path().canonicalize().expect("it exists");
    let root = spelled(&real);
    let write = |name: &str, text: &str| {
        let path = real.join(name);
        std::fs::create_dir_all(path.parent().expect("a directory")).expect("a directory");
        std::fs::write(path, text).expect("a file");
    };
    // Each leaves a file behind when it runs.
    let ran = |name: &str| {
        format!(
            "require('fs').writeFileSync({:?}, '')",
            format!("{root}/{name}")
        )
    };
    write(
        "node_modules/a-plugin/index.js",
        &format!(
            "module.exports = () => ({{ create(info) {{ {}; return info.languageService }} }})",
            ran("plugin-ran")
        ),
    );
    write(
        "transform.js",
        &format!(
            "module.exports = (program) => {{ {}; return program }}",
            ran("transformer-ran")
        ),
    );
    write(
        "package.json",
        r#"{ "scripts": { "types": "echo made > script-ran" } }"#,
    );
    write("a.ts", "export const a = 1\n");
    write(
        "tsconfig.json",
        r#"{ "compilerOptions": { "strict": true, "types": [], "plugins": [
            { "name": "a-plugin" },
            { "transform": "./transform.js", "transformProgram": true }
        ] } }"#,
    );
    let all = ["plugin-ran", "transformer-ran", "script-ran"];
    let run = |options: TypeHostOptions| -> Vec<&str> {
        for name in all {
            let _ = std::fs::remove_file(real.join(name));
        }
        let host = TypeHost::start(options, super::support::Disk).expect("it starts");
        assert_eq!(type_of(&host, "a.ts", &RequestOptions::new()), text("1"));
        all.into_iter()
            .filter(|name| real.join(name).exists())
            .collect()
    };
    let mut plain = options(&root, compiler);
    if let Some(shell) = std::env::var("ComSpec").ok().filter(|_| cfg!(windows)) {
        plain = plain.env("ComSpec", shell);
    }
    assert_eq!(run(plain.clone()), [""; 0]);
    assert_eq!(run(plain.clone().allow_plugins()), ["plugin-ran"]);
    assert_eq!(run(plain.clone().allow_transformers()), ["transformer-ran"]);
    assert_eq!(
        run(plain.clone().run_package_script("types")),
        ["script-ran"]
    );

    let error = TypeHost::start(plain.run_package_script("none"), super::support::Disk);
    assert!(
        matches!(error, Err(TypeHostError::ScriptFailed { .. })),
        "{error:?}"
    );
}

#[test]
fn an_option_a_compiler_cannot_honour_is_refused() {
    let compiler = Compiler::native(node());
    for (options, option) in [
        (
            options(ROOT, compiler.clone()).allow_plugins(),
            "allow_plugins",
        ),
        (
            options(ROOT, compiler).allow_transformers(),
            "allow_transformers",
        ),
    ] {
        let watch = Watch::default();
        let error = TypeHost::start(options.start_process(watch.clone()), files());
        assert_eq!(
            error.err(),
            Some(TypeHostError::UnsupportedOption {
                kind: CompilerKind::Native,
                option,
            })
        );
        assert_eq!(watch.started(), []);
    }
}
