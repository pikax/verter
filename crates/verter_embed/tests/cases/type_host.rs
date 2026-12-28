//! Which compilers a type host accepts and what a failed start leaves, without
//! a compiler that runs.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use verter_embed::{
    Compiler, CompilerKind, HostProcess, ProcessSpec, Query, RequestOptions, StartProcess,
    TypeHost, TypeHostError,
};

use super::processes::{alike, files, Told, Watch, ROOT};
use super::support::{node, options, spelled, Overlay};

/// A package at `base/name` that looks like a supported TypeScript.
fn package(base: &Path, name: impl AsRef<Path>) -> PathBuf {
    let package = base.join(name);
    std::fs::create_dir_all(package.join("lib")).expect("a directory");
    let manifest = r#"{ "name": "typescript", "version": "5.9.0" }"#;
    std::fs::write(package.join("package.json"), manifest).expect("a file");
    std::fs::write(package.join("lib/typescript.js"), "").expect("a file");
    package
}

/// The text of a library that loads, and answers with `word` and with what
/// `lib.d.ts` beside it says.
fn tells(word: &str) -> String {
    let text = "Object.assign(exports, {
        version: '5.9.0',
        ScriptTarget: {},
        ModuleResolutionKind: {},
        createDocumentRegistry: () => ({}),
        convertCompilerOptionsFromJson: () => ({ options: { target: 99 } }),
        createModuleResolutionCache: () => ({}),
        getDefaultLibFileName: () => 'lib.d.ts',
        createLanguageService(host) {
            throw new Error('WORD, ' + host.readFile(host.getDefaultLibFileName({})));
        },
    });";
    text.replace("WORD", word)
}

#[test]
fn a_compiler_inside_the_root_is_refused() {
    let directory = tempfile::tempdir().expect("a directory");
    let base = directory.path().canonicalize().expect("it exists");
    let root = base.join("root");
    let inside = package(&root, "node_modules/typescript");
    let outside = package(&base, "typescript");
    let program = root.join("program");
    std::fs::write(&program, "").expect("a file");
    for (compiler, path) in [
        (Compiler::classic(&inside, node()), &inside),
        (Compiler::classic(&outside, &program), &program),
        (Compiler::native(&program), &program),
    ] {
        let watch = Watch::default();
        let options = options(&spelled(&root), compiler).start_process(watch.clone());
        let refused = TypeHost::start(options, files()).expect_err("it is the project's");
        assert_eq!(
            refused,
            TypeHostError::InsideWorkspace {
                path: path.display().to_string(),
                option: "allow_workspace_compiler",
            }
        );
        assert_eq!(watch.started(), []);
    }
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

    // The package lies outside, and its library is a link that leads out again
    // over the project's, from where that link is.
    let library = package(&base, "halfway").join("lib/typescript.js");
    std::fs::remove_file(&library).expect("it is there");
    let over = "../../root/node_modules/typescript/lib/typescript.js";
    symlink(over, &library).expect("a link");
    assert_eq!(
        library.canonicalize().ok(),
        outside.join("lib/typescript.js").canonicalize().ok()
    );
    let refused = start("halfway", node().to_path_buf());
    assert!(
        matches!(&refused, TypeHostError::InsideWorkspace { path, .. }
            if path == &spelled(&library)),
        "{refused:?}"
    );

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
    let base = directory.path().canonicalize().expect("it exists");
    let package = |name: &str, manifest: &str| {
        let package = base.join(name);
        std::fs::create_dir_all(&package).expect("a directory");
        std::fs::write(package.join("package.json"), manifest).expect("a file");
        package
    };
    let missing = base.join("nowhere");
    let old = package("old", r#"{ "name": "typescript", "version": "4.9.5" }"#);
    let older = package("older", r#"{ "name": "typescript", "version": "5.4.4" }"#);
    let native = package("new", r#"{ "name": "typescript", "version": "7.0.0" }"#);
    let tagged = package("tagged", r#"{ "name": "typescript", "version": "latest" }"#);
    let other = package("other", r#"{ "name": "something", "version": "5.9.0" }"#);
    let unnamed = package("unnamed", r#"{ "name": "typescript" }"#);
    let empty = base.join("empty");
    std::fs::create_dir(&empty).expect("a directory");
    // Of the first version that is supported.
    let bare = package("bare", r#"{ "name": "typescript", "version": "5.4.5" }"#);
    let library = |package: &Path| {
        let package = PathBuf::from(spelled(package));
        package.join("lib").join("typescript.js")
    };
    let hollow = package("hollow", r#"{ "name": "typescript", "version": "5.9.0" }"#);
    std::fs::create_dir_all(library(&hollow)).expect("a directory");
    let whole = package("whole", r#"{ "name": "typescript", "version": "5.9.0" }"#);
    std::fs::create_dir(whole.join("lib")).expect("a directory");
    // Not the version its manifest names.
    let text = "exports.version = '4.9.5'; exports.createDocumentRegistry = () => ({});";
    std::fs::write(library(&whole), text).expect("a file");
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
    let unsupported = |kind: CompilerKind, version: &str| TypeHostError::UnsupportedVersion {
        kind,
        version: version.to_owned(),
        supported: kind.supported_versions(),
    };
    for (package, version) in [
        (&old, "4.9.5"),
        (&older, "5.4.4"),
        (&native, "7.0.0"),
        (&tagged, "latest"),
    ] {
        let error = start(Compiler::classic(package, node()));
        assert_eq!(error, unsupported(CompilerKind::Classic, version));
    }
    let error = start(Compiler::classic(&bare, node()));
    let path = library(&bare).display().to_string();
    assert_eq!(error, TypeHostError::NotFound { path });
    let manifest = other.join("package.json");
    for (package, runtime, path, reason) in [
        (
            &other,
            node(),
            spelled(&other),
            "it is not the `typescript` package",
        ),
        (
            &unnamed,
            node(),
            spelled(&unnamed),
            "its `package.json` names no package and version",
        ),
        (&empty, node(), spelled(&empty), "it has no `package.json`"),
        (
            &manifest,
            node(),
            manifest.display().to_string(),
            "it is not a directory",
        ),
        (
            &hollow,
            node(),
            library(&hollow).display().to_string(),
            "it is not a file",
        ),
        (
            &whole,
            empty.as_path(),
            empty.display().to_string(),
            "it is not a file",
        ),
    ] {
        let error = start(Compiler::classic(package, runtime));
        let reason = reason.to_owned();
        assert_eq!(error, TypeHostError::NotACompiler { path, reason });
    }
    assert_eq!(watch.started(), [], "none of these is run");

    // These have to be run to be known. Node says a version of its own.
    let stored = node().canonicalize().expect("it exists");
    for (compiler, watch, expected) in [
        (
            Compiler::native(node()),
            Watch::default(),
            TypeHostError::NotACompiler {
                path: spelled(&stored),
                reason: "it does not answer `--version` as TypeScript does".to_owned(),
            },
        ),
        (
            Compiler::native(node()),
            Watch::giving(&["-e", "console.log('Version 6.0.0')"]),
            unsupported(CompilerKind::Native, "6.0.0"),
        ),
        (
            Compiler::classic(&whole, node()),
            Watch::default(),
            unsupported(CompilerKind::Classic, "4.9.5"),
        ),
    ] {
        let options = options(ROOT, compiler).start_process(watch.clone());
        let error = TypeHost::start(options, files()).expect_err("it cannot be used");
        assert_eq!(error, expected);
        assert_eq!((watch.started().len(), watch.left()), (1, 0), "{expected}");
    }
}

/// The system does not go through what is not there, or is no directory, and a
/// spelling that comes out again behind it names nothing.
#[cfg(unix)]
#[test]
fn a_path_the_system_does_not_follow_names_no_compiler() {
    let directory = tempfile::tempdir().expect("a directory");
    let base = directory.path().canonicalize().expect("it exists");
    let typescript = package(&base, "typescript");
    let binary = base.join("tsc");
    std::fs::write(&binary, "").expect("a file");
    std::fs::create_dir(base.join("there")).expect("a directory");
    for (over, leads) in [("there", true), ("missing", false), ("tsc", false)] {
        let over = base.join(over).join("..");
        for compiler in [
            Compiler::classic(over.join("typescript"), node()),
            Compiler::classic(&typescript, over.join("tsc")),
            Compiler::native(over.join("tsc")),
        ] {
            let case = format!("{compiler:?}");
            let watch = Watch::default();
            let options = options(ROOT, compiler).start_process(watch.clone());
            let error = TypeHost::start(options, files()).expect_err("it is no compiler");
            let missing = matches!(error, TypeHostError::NotFound { .. });
            assert_eq!(missing, !leads, "{case}: {error:?}");
            assert_eq!(watch.started().len(), usize::from(leads), "{case}");
        }
    }
}

/// A backslash is a character like any other here, and a separator to
/// TypeScript.
#[cfg(unix)]
#[test]
fn a_compiler_is_judged_by_where_it_is_and_not_by_another_reading_of_its_path() {
    use std::os::unix::fs::symlink;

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
    // The other reading leads to the same file, over a link the project has.
    let same = package(&base, "y\\..\\alias/typescript");
    std::fs::create_dir(base.join("root/links")).expect("a directory");
    symlink(base.join("y\\..\\alias"), base.join("root/links/alias")).expect("a link");
    symlink(base.join("root/links/alias"), base.join("alias")).expect("a link");
    let alias = base.join("alias/typescript").canonicalize();
    assert_eq!(alias.expect("it exists"), same);
    let elsewhere = start(&same);
    assert!(
        matches!(elsewhere, TypeHostError::InvalidPath { .. }),
        "{elsewhere:?}"
    );
}

/// Each of these names is another one after some reading of a path: of the
/// engine's, of the system's or of the compiler's. What has that other name
/// was never checked.
#[test]
fn a_compiler_whose_name_is_read_as_another_is_refused() {
    let directory = tempfile::tempdir().expect("a directory");
    // As the system spells it, which on Windows takes every name as it is.
    let base = directory.path().canonicalize().expect("it exists");
    let typescript = package(&base, "typescript");
    let library = typescript.join("lib");
    std::fs::write(library.join("typescript"), "").expect("a file");
    let mut names = vec![
        PathBuf::from("typescript._VERTER_.checked"),
        PathBuf::from("typescript "),
        PathBuf::from("typescript\u{3000}"),
    ];
    if cfg!(windows) {
        names.push("typescript.".into());
    } else {
        names
            .extend(["typescript?checked", "typescript\n", "x\\..\\typescript"].map(PathBuf::from));
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStringExt;
        names.push(std::ffi::OsString::from_vec(b"typescript\xff".to_vec()).into());
    }
    for name in names {
        let binary = library.join(&name);
        std::fs::write(&binary, "").expect("a file");
        let package = package(&base, &name);
        let compilers = [
            (Compiler::classic(&package, node()), &package),
            (Compiler::classic(&typescript, &binary), &binary),
            (Compiler::native(&binary), &binary),
        ];
        // The package has a plain name, and its library is a link to this one.
        #[cfg(unix)]
        let compilers = {
            let linked = self::package(&base, "linked");
            let library = linked.join("lib/typescript.js");
            std::fs::remove_file(&library).expect("it is there");
            std::os::unix::fs::symlink(&binary, library).expect("a link");
            let linked = (Compiler::classic(linked, node()), &binary);
            compilers.into_iter().chain([linked])
        };
        for (compiler, path) in compilers {
            let watch = Watch::default();
            // The script would be the first process of all.
            let options = options(ROOT, compiler)
                .start_process(watch.clone())
                .run_package_script("prepare")
                .env("ComSpec", "cmd");
            let manifest = r#"{ "scripts": { "prepare": "update" } }"#;
            let files = Overlay::new(ROOT, [("package.json", manifest)]);
            let refused = TypeHost::start(options, files).expect_err("it cannot be used");
            assert!(
                matches!(&refused, TypeHostError::InvalidPath { path: told, .. }
                    if *told == path.display().to_string()),
                "{name:?}: {refused:?}"
            );
            assert_eq!(watch.started(), [], "{name:?}");
        }
    }
}

/// Told to start `tsc`, Windows starts `tsc.exe` when there is one beside it.
#[cfg(windows)]
#[test]
fn a_program_that_another_is_started_for_is_refused() {
    let directory = tempfile::tempdir().expect("a directory");
    let base = directory.path().canonicalize().expect("it exists");
    let typescript = package(&base, "typescript");
    for name in ["tsc", "tsc.cmd"] {
        let program = base.join(name);
        std::fs::write(&program, "checked").expect("a file");
        std::fs::write(base.join(format!("{name}.exe")), "other").expect("a file");
        for compiler in [
            Compiler::classic(&typescript, &program),
            Compiler::native(&program),
        ] {
            let watch = Watch::default();
            let options = options(ROOT, compiler).start_process(watch.clone());
            let refused = TypeHost::start(options, files()).expect_err("it cannot be used");
            assert!(
                matches!(refused, TypeHostError::InvalidPath { .. }),
                "{name}: {refused:?}"
            );
            assert_eq!(watch.started(), [], "{name}");
        }
    }
}

/// What a process is started with leads to the files that were checked, and
/// not to ones whose names differ from theirs only in how a path is read.
#[test]
fn a_compiler_is_started_and_loaded_by_its_exact_name() {
    let directory = tempfile::tempdir().expect("a directory");
    let base = directory.path().canonicalize().expect("it exists");
    let programs = base.join("programs");
    std::fs::create_dir(&programs).expect("a directory");
    let mut packages = Vec::new();
    for (at, word) in alike(&base) {
        let library = package(&base, &at).join("lib");
        std::fs::write(library.join("typescript.js"), tells(word)).expect("a file");
        std::fs::write(library.join("lib.d.ts"), word).expect("a file");
        packages.push(at);
    }
    let mut binaries = Vec::new();
    for (at, word) in alike(&programs) {
        std::fs::write(&at, word).expect("a file");
        binaries.push(at);
    }
    let (package, program) = (&packages[0], &binaries[0]);
    assert!(packages.len() > 4 && binaries.len() > 4, "there are others");

    // Notes each start, with what is in the file that is started, and has
    // Node.js take its place.
    let start = |compiler: Compiler, watch: Watch| {
        let starts = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&starts);
        let options = options(ROOT, compiler).start_process(move |spec: &ProcessSpec| {
            let word = std::fs::read_to_string(&spec.program)?;
            seen.lock().expect("no panic").push((spec.clone(), word));
            let mut run = spec.clone();
            run.program = node().to_owned();
            watch.start(&run)
        });
        let host = TypeHost::start(options, files());
        let starts = std::mem::take(&mut *starts.lock().expect("no panic"));
        for (spec, word) in &starts {
            assert_eq!(word, "checked", "{spec:?}");
            assert_eq!(spec.program.to_str(), Some(&*spelled(program)));
        }
        let starts: Vec<ProcessSpec> = starts.into_iter().map(|(spec, _)| spec).collect();
        (host, starts)
    };

    let (host, starts) = start(Compiler::classic(package, program), Watch::default());
    let [driver] = &starts[..] else {
        panic!("one process: {starts:?}")
    };
    assert_eq!(driver.cwd.to_str(), Some(&*spelled(package)));
    let host = host.expect("it loads");
    let told = host.query_one(&Query::type_at("a.ts", 13), &RequestOptions::new());
    let message = "checked, checked".to_owned();
    assert_eq!(told, Err(TypeHostError::RequestFailed { message }));

    // This one is asked for its version first. It answers nothing else.
    let version = Watch::giving(&["-e", "console.log('Version 7.1.0-beta')"]);
    let (host, starts) = start(Compiler::native(program), version);
    host.expect_err("it is no compiler");
    let [probe, server] = &starts[..] else {
        panic!("two processes: {starts:?}")
    };
    assert_eq!(probe.args, ["--version"]);
    assert_eq!(server.args[..3], ["--api", "--cwd", ROOT]);
    for spec in [probe, server] {
        assert_eq!(spec.cwd.to_str(), Some(&*spelled(&programs)));
    }
}

/// Whoever can change a link after the check must not choose what runs.
#[cfg(unix)]
#[test]
fn the_compiler_that_was_checked_is_the_one_that_is_loaded() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().expect("a directory");
    let base = directory.path().canonicalize().expect("it exists");
    // Says which of the two it is instead of being a compiler.
    let store = |name: &str| {
        let package = package(&base, name);
        let text = format!("throw new Error('the {name} one')");
        std::fs::write(package.join("lib/typescript.js"), text).expect("a file");
        package
    };
    let (checked, other) = (store("checked"), store("other"));
    // The link: the package, its library directory, or the library itself.
    for linked in ["", "lib", "lib/typescript.js"] {
        let at = base.join(format!("linked-{}", linked.len()));
        let link = if linked.is_empty() {
            at.clone()
        } else {
            package(&base, &at).join(linked)
        };
        if link.is_dir() {
            std::fs::remove_dir_all(&link).expect("it is there");
        } else if link.exists() {
            std::fs::remove_file(&link).expect("it is there");
        }
        symlink(checked.join(linked), &link).expect("a link");
        let watch = Watch::default();
        let (link_now, others) = (link.clone(), other.join(linked));
        let started = watch.clone();
        let swap = move |spec: &ProcessSpec| {
            std::fs::remove_file(&link_now)?;
            symlink(&others, &link_now)?;
            started.start(spec)
        };
        let options = options(ROOT, Compiler::classic(&at, node())).start_process(swap);
        let error = TypeHost::start(options, files()).expect_err("it is no compiler");
        assert!(
            error.to_string().contains("the checked one"),
            "{linked}: {error}"
        );
        std::fs::remove_file(&link).expect("it is there");
    }

    // The declarations of the language are read beside the library that was
    // checked, and not beside the link to it. This library only tells them.
    let [holds, leads] = ["holds", "leads"].map(|name| {
        let library = package(&base, name).join("lib");
        std::fs::write(library.join("lib.d.ts"), name).expect("a file");
        library.join("typescript.js")
    });
    std::fs::write(&holds, tells("holds")).expect("a file");
    std::fs::remove_file(&leads).expect("it is there");
    symlink(&holds, &leads).expect("a link");
    let compiler = Compiler::classic(base.join("leads"), node());
    let host = TypeHost::start(options(ROOT, compiler), files()).expect("it loads");
    let told = host.query_one(&Query::type_at("a.ts", 13), &RequestOptions::new());
    let message = "holds, holds".to_owned();
    assert_eq!(told, Err(TypeHostError::RequestFailed { message }));
}

/// The program that is started is the one that was checked, at every start of
/// it. What takes the place of the file itself during a start is noticed after
/// it.
#[cfg(unix)]
#[test]
fn the_program_that_was_checked_is_the_one_that_is_started() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().expect("a directory");
    let base = directory.path().canonicalize().expect("it exists");
    let typescript = package(&base, "typescript");
    let classic: fn(&Path, &Path) -> Compiler =
        |package, program| Compiler::classic(package, program);
    let native: fn(&Path, &Path) -> Compiler = |_, program| Compiler::native(program);
    for (host, compiler, starts) in [("classic", classic, 1), ("native", native, 2)] {
        for replaced in ["link", "file"] {
            let case = base.join(format!("{host}-{replaced}"));
            std::fs::create_dir(&case).expect("a directory");
            let [checked, other, link] = ["checked", "other", "link"].map(|name| case.join(name));
            std::fs::write(&checked, "checked").expect("a file");
            std::fs::write(&other, "other").expect("a file");
            symlink(&checked, &link).expect("a link");
            let programs = Arc::new(Mutex::new(Vec::new()));
            let seen = Arc::clone(&programs);
            let (from, to) = match replaced {
                "link" => (case.join("new"), link.clone()),
                _ => (other.clone(), checked.clone()),
            };
            symlink(&other, case.join("new")).expect("a link");
            // Swaps just before the last start, and answers `--version` alone. It
            // stays until its input is closed: that one process ends would be
            // another reason why there is no compiler.
            let swap = move |spec: &ProcessSpec| -> io::Result<Box<dyn HostProcess>> {
                let mut seen = seen.lock().expect("no panic");
                if seen.len() + 1 == starts {
                    std::fs::rename(&from, &to)?;
                }
                seen.push(spec.program.canonicalize()?);
                let child = Command::new(node())
                    .args([
                        "-e",
                        "console.log('Version 7.1.0-beta'); process.stdin.resume()",
                    ])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()?;
                Ok(Box::new(child))
            };
            let options = options(ROOT, compiler(&typescript, &link)).start_process(swap);
            let error = TypeHost::start(options, files()).expect_err("it is no compiler");
            let programs = programs.lock().expect("no panic");
            assert_eq!(*programs, vec![checked; starts], "{host}, {replaced}");
            assert_eq!(
                error.to_string().contains("was replaced"),
                replaced == "file",
                "{host}, {replaced}: {error}"
            );
        }
    }
}

/// An update may write the compiler's files at any time after the check: while
/// a package script runs, or while the compiler says its version.
#[test]
fn a_compiler_that_changed_after_the_check_is_not_started() {
    let directory = tempfile::tempdir().expect("a directory");
    let base = directory.path().canonicalize().expect("it exists");
    let library = "typescript/lib/typescript.js";
    let written = Some("another one");
    for (case, native, scripted, changed, now) in [
        ("classic-program", false, true, "program", written),
        ("classic-library", false, true, library, written),
        ("classic-removed", false, true, library, None),
        ("native-program", true, true, "program", written),
        ("native-version", true, false, "program", written),
    ] {
        let case_base = base.join(case);
        let typescript = package(&case_base, "typescript");
        let program = case_base.join("program");
        std::fs::write(&program, "checked").expect("a file");
        let compiler = if native {
            Compiler::native(&program)
        } else {
            Compiler::classic(typescript, &program)
        };
        let started = Arc::new(Mutex::new(0));
        let (count, changed) = (Arc::clone(&started), case_base.join(changed));
        let told = format!("`{}` was replaced", spelled(&changed));
        // Every process says a version and ends well, whatever it stands for.
        let update = move |_: &ProcessSpec| -> io::Result<Box<dyn HostProcess>> {
            *count.lock().expect("no panic") += 1;
            match now {
                Some(text) => std::fs::write(&changed, text)?,
                None => std::fs::remove_file(&changed)?,
            }
            let child = Command::new(node())
                .args(["-e", "console.log('Version 7.1.0-beta')"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()?;
            Ok(Box::new(child))
        };
        let mut options = options(ROOT, compiler).start_process(update);
        if scripted {
            options = options.run_package_script("prepare").env("ComSpec", "cmd");
        }
        let manifest = r#"{ "scripts": { "prepare": "update" } }"#;
        let files = Overlay::new(ROOT, [("package.json", manifest)]);
        let error = TypeHost::start(options, files).expect_err("it changed");
        assert!(error.to_string().contains(&told), "{case}: {error}");
        assert_eq!(*started.lock().expect("no panic"), 1, "{case}");
    }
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
        assert_eq!(watch.left(), 0);
        (error, watch.started().len())
    };
    let (ends, started) = start(&["-e", ""], None);
    assert!(
        matches!(ends, TypeHostError::StartFailed { .. }),
        "{ends:?}"
    );
    assert_eq!(started, 1);
    // A timeout may pass before there is a process, and then none is started.
    // It grows until one was: every length has to end the same way.
    let mut timeout = Duration::from_millis(20);
    loop {
        let (silent, started) = start(&["-e", "setInterval(() => {}, 1e6)"], Some(timeout));
        assert_eq!(silent, TypeHostError::Timeout);
        if started == 1 {
            break;
        }
        assert_eq!(started, 0);
        timeout *= 2;
    }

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
