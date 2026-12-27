//! The processes of a type host: which are started, with what, by whom, and
//! that none is left.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use verter_embed::{
    Answer, CancelToken, Compiler, CompilerKind, ProcessSpec, Query, RequestOptions, TypeHost,
    TypeHostError, TypeHostOptions,
};

use super::super::processes::{alike, files, Told, Watch, ROOT};
use super::super::support::{node, options, spelled, Disk, Overlay};
use super::{compiler, installed};

const KINDS: [CompilerKind; 2] = [CompilerKind::Classic, CompilerKind::Native];

/// When a caller that should have been answered is taken to wait for ever.
const FOR_EVER: Duration = Duration::from_secs(20);

fn type_of(host: &TypeHost, file: &str, options: &RequestOptions) -> Result<Answer, TypeHostError> {
    let offset = if file == "a.ts" { 13 } else { 4 };
    host.query_one(&Query::type_at(file, offset), options)
}

fn text(answer: &str) -> Result<Answer, TypeHostError> {
    Ok(Answer::Type(Some(answer.to_owned())))
}

/// Run `case` with every kind of compiler.
fn for_each_kind(case: impl Fn(CompilerKind, TypeHostOptions, Watch)) {
    for kind in KINDS {
        let compiler = compiler(kind);
        let watch = Watch::default();
        case(
            kind,
            options(ROOT, compiler).start_process(watch.clone()),
            watch,
        );
    }
}

/// The compiler that answers and the declarations it answers from are the ones
/// at the path that was given, beside others whose names a careless reading of
/// a path takes for it.
#[test]
fn a_compiler_answers_from_the_exact_place_it_was_named_at() {
    for kind in KINDS {
        let directory = tempfile::tempdir().expect("a directory");
        let base = directory.path().canonicalize().expect("it exists");
        let installed = match compiler(kind) {
            Compiler::Classic { package, .. } => package.join("lib/typescript.js"),
            Compiler::Native { binary, .. } => binary,
            other => panic!("the case does not know {other:?}"),
        };
        let mut named = Vec::new();
        for (package, word) in alike(&base) {
            let library = package.join("lib");
            std::fs::create_dir_all(&library).expect("a directory");
            let manifest = r#"{ "name": "typescript", "version": "5.9.0" }"#;
            std::fs::write(package.join("package.json"), manifest).expect("a file");
            let declared = format!("declare const place: '{word}';\n");
            // The native compiler does not start without the first of them.
            for name in ["lib.d.ts", "lib.esnext.full.d.ts"] {
                std::fs::write(library.join(name), &declared).expect("a file");
            }
            let file = library.join(installed.file_name().expect("a file"));
            if named.is_empty() {
                // A link to the file itself is quick, and is no link to follow.
                if std::fs::hard_link(&installed, &file).is_err() {
                    std::fs::copy(&installed, &file).expect("a file");
                }
            } else {
                std::fs::write(&file, "throw new Error('another one')").expect("a file");
            }
            named.push((package, file));
        }
        let (package, file) = &named[0];
        let (compiler, program, cwd) = match kind {
            CompilerKind::Classic => (Compiler::classic(package, node()), node(), &**package),
            _ => (Compiler::native(file), &**file, &*package.join("lib")),
        };
        let program = program.canonicalize().expect("it exists");
        let watch = Watch::default();
        let options = options(ROOT, compiler).start_process(watch.clone());
        let files = Overlay::new(ROOT, [("a.ts", "export const a = place\n")]);
        let host = TypeHost::start(options, files).expect("it starts");
        let answer = type_of(&host, "a.ts", &RequestOptions::new());
        assert_eq!(answer, text("\"checked\""), "{kind:?}");
        let started = watch.started();
        assert!(!started.is_empty());
        for spec in started {
            assert_eq!(spec.program.to_str(), Some(&*spelled(&program)));
            assert_eq!(spec.cwd.to_str(), Some(&*spelled(cwd)));
        }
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
    let root = installed();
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
        wait.recv_timeout(FOR_EVER).expect("the file was asked for");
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

/// What is seen of a request about `b.ts`.
#[derive(Debug)]
enum Seen {
    Read,
    Answered(Result<Answer, TypeHostError>),
}

/// Ask `host` about `b.ts`, whose file is held until `release` is used or gone,
/// and call `end` while the compiler waits for that file. The answer the request
/// has after `end`, while the file is held as `end` left it; none when it is not
/// answered. Reading the file tells `seen`, whose other end is `tell`.
///
/// That a request in the queue behind it ends too is seen in the unit tests of
/// the worker: from here nobody can tell when one is in the queue.
fn answer_after(
    host: &TypeHost,
    (tell, seen): (Sender<Seen>, &Receiver<Seen>),
    release: Sender<()>,
    end: impl FnOnce(&Sender<()>),
) -> Option<Result<Answer, TypeHostError>> {
    thread::scope(|scope| {
        // Goes before the scope waits, which lets go of the file.
        let release = release;
        scope.spawn(move || {
            let answer = type_of(host, "b.ts", &RequestOptions::new());
            let _ = tell.send(Seen::Answered(answer));
        });
        let first = seen.recv_timeout(FOR_EVER);
        assert!(
            matches!(first, Ok(Seen::Read)),
            "before the file was read: {first:?}"
        );
        end(&release);
        loop {
            match seen.recv_timeout(FOR_EVER).ok()? {
                Seen::Read => {}
                Seen::Answered(answer) => return Some(answer),
            }
        }
    })
}

#[test]
fn requests_end_with_the_compiler() {
    // The one that serves the requests finds the compiler gone, or cannot see
    // it because the file stays held.
    for stays_held in [false, true] {
        for_each_kind(|kind, options, watch| end_with_it(stays_held, kind, options, &watch));
    }

    fn end_with_it(stays_held: bool, kind: CompilerKind, options: TypeHostOptions, watch: &Watch) {
        let (tell, seen) = channel();
        let (release, held) = channel::<()>();
        let (held, victims) = (Mutex::new(held), watch.clone());
        let reached = tell.clone();
        let read = move || {
            let _ = reached.send(Seen::Read);
            if held.lock().expect("no panic").recv().is_ok() {
                victims.kill_all();
            }
        };
        let files = Told(files(), "/b.ts", read);
        let mut host = TypeHost::start(options, files).expect("it starts");
        let under_way = answer_after(&host, (tell, &seen), release, |release| {
            if stays_held {
                watch.kill_all();
            } else {
                release.send(()).expect("the file is held");
            }
        });
        assert_eq!(watch.left(), 0, "what crashed is cleared away");
        let later = Some(type_of(&host, "b.ts", &RequestOptions::new()));
        for answer in [under_way, later] {
            assert!(
                matches!(answer, Some(Err(TypeHostError::Crashed { .. }))),
                "{kind:?}, held {stays_held}: {answer:?}"
            );
        }
        host.restart().expect("it starts again");
        let answer = type_of(&host, "b.ts", &RequestOptions::new());
        assert_eq!(answer, text("string"));
    }
}

#[test]
fn shutting_down_ends_requests_while_a_file_is_held() {
    for_each_kind(|kind, options, watch| {
        let (tell, seen) = channel();
        let (release, held) = channel::<()>();
        let held = Mutex::new(held);
        let reached = tell.clone();
        let read = move || {
            let _ = reached.send(Seen::Read);
            let _ = held.lock().expect("no panic").recv();
        };
        let host = TypeHost::start(options, Told(files(), "/b.ts", read)).expect("it starts");
        let answer = answer_after(&host, (tell, &seen), release, |_| host.shutdown());
        assert_eq!(watch.left(), 0, "{kind:?}");
        assert_eq!(answer, Some(Err(TypeHostError::Stopped)), "{kind:?}");
    });
}

#[test]
fn hosts_run_side_by_side_and_share_nothing() {
    let compiler = compiler(CompilerKind::Classic);
    // Each is held at its file until the other has come as far.
    let ((to_one, one), (to_two, two)) = (channel(), channel());
    let together = Arc::new(AtomicUsize::new(0));
    let answers: Vec<_> = thread::scope(|scope| {
        let hosts = [("'one'", to_two, one), ("'two'", to_one, two)].map(|(value, tell, wait)| {
            let compiler = compiler.clone();
            let together = Arc::clone(&together);
            scope.spawn(move || {
                let text = format!("export const a = {value}\n");
                let files = Overlay::new(ROOT, [("a.ts", &text)]);
                let (met, wait) = (AtomicBool::new(false), Mutex::new(wait));
                let read = move || {
                    if !met.swap(true, Ordering::SeqCst) {
                        let _ = tell.send(());
                        let other = wait.lock().expect("no panic").recv_timeout(FOR_EVER);
                        together.fetch_add(usize::from(other.is_ok()), Ordering::SeqCst);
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
    assert_eq!(
        together.load(Ordering::SeqCst),
        2,
        "each waited for the other"
    );
    assert_eq!(answers, [text("\"one\""), text("\"two\"")]);
}

#[test]
fn code_of_the_project_runs_only_when_allowed() {
    let compiler = compiler(CompilerKind::Classic);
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
        let host = TypeHost::start(options, Disk).expect("it starts");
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

    let error = TypeHost::start(plain.run_package_script("none"), Disk);
    assert!(
        matches!(error, Err(TypeHostError::ScriptFailed { .. })),
        "{error:?}"
    );
}

/// Loaded before the driver: writes down, whenever TypeScript's registry of
/// parsed files changes, how many files were parsed and which it still holds.
const REGISTRY_WATCH: &str = r#"
const { writeFileSync } = require("node:fs");
const { basename } = require("node:path");
const Module = require("node:module");
const load = Module._load;
Module._load = function (...request) {
  const loaded = load.apply(this, request);
  if (!Object.hasOwn(loaded ?? {}, "createDocumentRegistry")) return loaded;
  const createDocumentRegistry = (...how) => {
    const registry = loaded.createDocumentRegistry(...how);
    const parsed = new Set();
    const watched = (change) => (...file) => {
      const source = change(...file);
      const name = source && basename(source.fileName);
      if (name && !name.startsWith("lib.")) parsed.add(source);
      const paths = [...registry.getBuckets().values()].flatMap((files) => [...files.keys()]);
      const held = paths.map((path) => basename(path)).filter((path) => !path.startsWith("lib."));
      writeFileSync(REPORT, JSON.stringify([parsed.size, held.sort()]));
      return source;
    };
    return {
      ...registry,
      acquireDocumentWithKey: watched(registry.acquireDocumentWithKey),
      updateDocumentWithKey: watched(registry.updateDocumentWithKey),
      releaseDocumentWithKey: watched(registry.releaseDocumentWithKey),
    };
  };
  return Object.create(loaded, { createDocumentRegistry: { value: createDocumentRegistry } });
};
"#;

#[test]
fn parsed_files_are_let_go_of_with_the_programs_that_used_them() {
    /// How many programs of one file the driver keeps.
    const KEPT: usize = 4;
    const ASKED: usize = 7;

    let directory = tempfile::tempdir().expect("a directory");
    let directory = spelled(&directory.path().canonicalize().expect("it exists"));
    let (watch, report) = (format!("{directory}/watch.js"), format!("{directory}/held"));
    let script = REGISTRY_WATCH.replace("REPORT", &format!("{report:?}"));
    std::fs::write(&watch, script).expect("a file");

    let mut files = BTreeMap::from([(
        format!("{ROOT}/shared.ts"),
        "export const shared = 'all'\n".to_owned(),
    )]);
    for at in 0..ASKED {
        let own = format!(
            "let own = {{ part, shared }}\n\
             import {{ part }} from './part{at}'\n\
             import {{ shared }} from './shared'\n"
        );
        files.insert(format!("{ROOT}/own{at}.ts"), own);
        let part = format!("export const part = {{ of{at}: 1 }}\n");
        files.insert(format!("{ROOT}/part{at}.ts"), part);
    }
    let options = options(ROOT, compiler(CompilerKind::Classic))
        .env("NODE_OPTIONS", format!("--require {watch:?}"));
    let host = TypeHost::start(options, Overlay(Arc::new(files))).expect("it starts");
    // The files parsed so far, and those held, after asking about one of them.
    let ask = |at: usize| -> (usize, Vec<String>) {
        let answer = type_of(&host, &format!("own{at}.ts"), &RequestOptions::new());
        let expected = format!("{{ part: {{ of{at}: number; }}; shared: string; }}");
        assert_eq!(answer, text(&expected));
        let report = std::fs::read(&report).expect("the registry is watched");
        serde_json::from_slice(&report).expect("what the script writes")
    };
    let held = |programs: &[usize]| -> Vec<String> {
        let own = programs.iter().map(|at| format!("own{at}.ts"));
        let parts = programs.iter().map(|at| format!("part{at}.ts"));
        let mut held: Vec<_> = own.chain(parts).chain(["shared.ts".to_owned()]).collect();
        held.sort();
        held
    };

    for at in 0..ASKED {
        let kept: Vec<_> = ((at + 1).saturating_sub(KEPT)..=at).collect();
        // The shared file is parsed once, and each program adds two.
        assert_eq!(ask(at), (1 + 2 * (at + 1), held(&kept)), "own{at}.ts");
    }
    // A program that is kept answers without parsing, and one that is gone is
    // made again, in place of the one not used for longest.
    let parsed = 1 + 2 * ASKED;
    assert_eq!(ask(3), (parsed, held(&[3, 4, 5, 6])));
    assert_eq!(ask(0), (parsed + 2, held(&[0, 3, 5, 6])));
}
