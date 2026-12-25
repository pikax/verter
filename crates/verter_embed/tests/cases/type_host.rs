//! Which compilers a type host accepts and what a failed start leaves, without
//! a compiler that runs.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::sync::Mutex;
use std::time::Duration;

use verter_embed::{Compiler, CompilerKind, HostProcess, ProcessSpec, TypeHost, TypeHostError};

use super::processes::{files, Told, Watch, ROOT};
use super::support::{node, options, spelled};

/// A package at `base/name` that looks like a supported TypeScript.
fn package(base: &Path, name: &str) -> PathBuf {
    let package = base.join(name);
    std::fs::create_dir_all(package.join("lib")).expect("a directory");
    let manifest = r#"{ "name": "typescript", "version": "5.9.0" }"#;
    std::fs::write(package.join("package.json"), manifest).expect("a file");
    std::fs::write(package.join("lib/typescript.js"), "").expect("a file");
    package
}

#[test]
fn a_compiler_inside_the_root_is_refused() {
    let directory = tempfile::tempdir().expect("a directory");
    let base = directory.path().canonicalize().expect("it exists");
    let inside = package(&base, "node_modules/typescript");
    let watch = Watch::default();
    let options = options(&spelled(&base), Compiler::classic(inside, node()));
    let refused = TypeHost::start(options.start_process(watch.clone()), files());
    let refused = refused.expect_err("it is the project's");
    assert!(
        matches!(refused, TypeHostError::InsideWorkspace { .. }),
        "{refused:?}"
    );
    assert_eq!(watch.started(), []);
}

/// What the project's own link leads to is what the project chooses, however
/// the path to that link is spelled.
#[cfg(unix)]
#[test]
fn a_compiler_reached_over_a_link_inside_the_root_is_refused() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().expect("a directory");
    let base = directory.path().canonicalize().expect("it exists");
    let outside = package(&base, "elsewhere/typescript");
    for directory in ["root/src", "root/node_modules"] {
        std::fs::create_dir_all(base.join(directory)).expect("a directory");
    }
    symlink(&outside, base.join("root/node_modules/typescript")).expect("a link");
    symlink(base.join("root"), base.join("alias")).expect("a link");
    symlink(
        base.join("root/node_modules/typescript"),
        base.join("typescript"),
    )
    .expect("a link");
    let start = |package: &str, runtime: PathBuf| {
        let watch = Watch::default();
        let compiler = Compiler::classic(base.join(package), runtime);
        let options = options(&spelled(&base.join("root")), compiler);
        let error = TypeHost::start(options.start_process(watch.clone()), files());
        assert_eq!(watch.started(), [], "{package}");
        error.expect_err("it cannot be used")
    };

    for package in [
        "root/node_modules/typescript",
        "root/src/../node_modules/typescript",
        "elsewhere/../root/node_modules/typescript",
        "alias/src/../node_modules/typescript",
        // A link of the caller's that leads to one of the project's.
        "typescript",
    ] {
        let refused = start(package, node().to_path_buf());
        assert!(
            matches!(&refused, TypeHostError::InsideWorkspace { path, .. }
                if path == &spelled(&base.join(package))),
            "{package}: {refused:?}"
        );
    }

    // Only the parent of the root is named, and no link of the project's.
    let missing = start("root/../elsewhere/typescript", base.join("nowhere"));
    assert!(
        matches!(missing, TypeHostError::NotFound { .. }),
        "{missing:?}"
    );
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
    let inside = start(&package(&base, "root/..\\outside/typescript"));
    assert!(
        matches!(inside, TypeHostError::InsideWorkspace { .. }),
        "{inside:?}"
    );
    // Outside the root, and the compiler could only be told of the other one.
    package(&base, "other/typescript");
    let unspeakable = start(&package(&base, "x\\..\\other/typescript"));
    assert!(
        matches!(unspeakable, TypeHostError::InvalidPath { .. }),
        "{unspeakable:?}"
    );
}

#[test]
fn a_start_that_fails_leaves_no_process() {
    let directory = tempfile::tempdir().expect("a directory");
    let compiler = Compiler::classic(package(directory.path(), "typescript"), node());
    let start = |instead, timeout| {
        let watch = Watch::giving(instead);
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

/// The thread that talks to the compiler waits for the file meanwhile, and
/// cannot see that the compiler is gone.
#[test]
fn a_start_ends_with_the_compiler_while_a_file_is_held() {
    let directory = tempfile::tempdir().expect("a directory");
    let compiler = Compiler::classic(package(directory.path(), "typescript"), node());
    // Asks for a file, and for nothing more.
    let watch = Watch::giving(&[
        "-e",
        "console.log(JSON.stringify({ read: process.env.FILE })); setInterval(() => {}, 1e6)",
    ]);
    let (release, held) = channel::<()>();
    let (held, victims) = (Mutex::new(held), watch.clone());
    let read = move || {
        victims.kill_all();
        let _ = held.lock().expect("no panic").recv();
    };
    // The timeout decides nothing: it keeps a lost start from hanging.
    let options = options(ROOT, compiler)
        .env("FILE", format!("{ROOT}/a.ts"))
        .start_process(watch.clone())
        .start_timeout(Duration::from_secs(5));
    let error = TypeHost::start(options, Told(files(), "/a.ts", read)).expect_err("it is gone");
    assert!(
        matches!(error, TypeHostError::StartFailed { .. }),
        "{error:?}"
    );
    assert_eq!((watch.started().len(), watch.left()), (1, 0));
    drop(release);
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
