//! The compiler a caller names: what is checked before anything is started.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use serde::Deserialize;
use verter_tsgo_api::toolchain::policy::{TsgoVersion, VersionPolicy, SUPPORTED_TSGO_RANGE_LABEL};

use verter_workspace::native_fs::NativeFs;

use super::process::{ProcessSpec, Processes};
use super::{TypeHostError, TypeHostOptions};
use crate::paths::{join, parent, ProjectPaths};

/// The versions of the classic `typescript` package a type host runs.
const SUPPORTED_CLASSIC: &str = ">=5.4.5 <7.0.0";

/// As many links as one path may lead over. Systems follow 40 or 63.
const MAX_LINKS: usize = 64;

/// The TypeScript implementation a type host runs, and nothing else.
///
/// Nothing is searched for or downloaded, and nothing takes the place of a
/// compiler that cannot be started.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Compiler {
    /// TypeScript written in JavaScript: up to version 6.
    #[non_exhaustive]
    Classic {
        /// The directory of the `typescript` package.
        package: PathBuf,
        /// The Node.js binary that runs it: the binary itself, or a link to
        /// it. A version manager's stand-in, which looks at the name it was
        /// started by to choose a binary, does not work.
        runtime: PathBuf,
    },
    /// TypeScript as a program of its own: version 7 and later.
    #[non_exhaustive]
    Native {
        /// The `tsc` binary, beside its `lib.*.d.ts` files. It is inside the
        /// platform's package, `@typescript/typescript-<platform>`; the `tsc`
        /// a package manager links is a script that looks for it.
        binary: PathBuf,
    },
}

impl Compiler {
    pub fn classic(package: impl Into<PathBuf>, runtime: impl Into<PathBuf>) -> Self {
        Self::Classic {
            package: package.into(),
            runtime: runtime.into(),
        }
    }

    pub fn native(binary: impl Into<PathBuf>) -> Self {
        Self::Native {
            binary: binary.into(),
        }
    }

    pub fn kind(&self) -> CompilerKind {
        match self {
            Self::Classic { .. } => CompilerKind::Classic,
            Self::Native { .. } => CompilerKind::Native,
        }
    }
}

/// Which implementation of TypeScript a [`Compiler`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CompilerKind {
    Classic,
    Native,
}

impl CompilerKind {
    /// The versions Verter's generated code is supported with in this kind of
    /// compiler, as an npm version range that takes in prereleases.
    pub fn supported_versions(self) -> &'static str {
        match self {
            Self::Classic => SUPPORTED_CLASSIC,
            Self::Native => SUPPORTED_TSGO_RANGE_LABEL,
        }
    }

    /// `version`, when it is a supported one.
    pub(super) fn supported(self, version: &str) -> Result<String, TypeHostError> {
        let supported = match self {
            Self::Classic => TsgoVersion::parse(version)
                .is_ok_and(|found| ((5, 4, 5)..(7, 0, 0)).contains(&found.core())),
            Self::Native => VersionPolicy::production().check_str(version).is_ok(),
        };
        if supported {
            return Ok(version.to_owned());
        }
        Err(TypeHostError::UnsupportedVersion {
            kind: self,
            version: version.to_owned(),
            supported: self.supported_versions(),
        })
    }
}

/// A compiler whose files exist and may be used.
///
/// Its paths have every link followed: what was checked is what is started and
/// loaded, wherever a link on the way to it leads by then.
pub(super) struct Installation {
    pub(super) kind: CompilerKind,
    /// What is started.
    pub(super) program: PathBuf,
    /// Where it is started. The compiler's own directory, so that neither the
    /// runtime nor the compiler finds anything of the project's by itself.
    pub(super) directory: PathBuf,
    /// The canonical id of the file that is the compiler.
    pub(super) compiler: String,
    /// The canonical id of the directory of `compiler`, which holds its
    /// `lib.*.d.ts`.
    pub(super) library: String,
    /// The program and the compiler as they were when they were checked.
    checked: [(PathBuf, Stamp); 2],
}

impl Installation {
    /// Find the compiler of `options` where it is said to be, for a host over
    /// `root`. No process is started.
    pub(super) fn find(
        options: &TypeHostOptions,
        root: &ProjectPaths,
    ) -> Result<Self, TypeHostError> {
        let boundary = Boundary::new(&options.root, root);
        let accept = |path: &Path, directory: bool| -> Result<Found, TypeHostError> {
            let found = Found::at(path, directory)?;
            if !options.allowed.workspace_compiler {
                boundary.refuse(&found)?;
            }
            Ok(found)
        };
        match &options.compiler {
            Compiler::Classic { package, runtime } => {
                let package = accept(package, true)?;
                let package = package.id(root)?;
                CompilerKind::Classic.supported(&package_version(&package)?)?;
                let library = Path::new(&package).join("lib").join("typescript.js");
                let compiler = accept(&library, false)?.id(root)?;
                let program = accept(runtime, false)?.id(root)?;
                Self::checked(CompilerKind::Classic, program, compiler, package)
            }
            Compiler::Native { binary } => {
                let compiler = accept(binary, false)?.id(root)?;
                let directory = directory_of(&compiler);
                Self::checked(CompilerKind::Native, compiler.clone(), compiler, directory)
            }
        }
    }

    fn checked(
        kind: CompilerKind,
        program: String,
        compiler: String,
        directory: String,
    ) -> Result<Self, TypeHostError> {
        if let Some(reason) = started_instead(&program) {
            return Err(TypeHostError::InvalidPath {
                path: program,
                reason,
            });
        }
        let stamped = |id: &str| {
            let path = PathBuf::from(id);
            match Stamp::of(&path) {
                Ok(stamp) => Ok((path, stamp)),
                Err(_) => Err(TypeHostError::NotFound {
                    path: id.to_owned(),
                }),
            }
        };
        Ok(Self {
            kind,
            checked: [stamped(&program)?, stamped(&compiler)?],
            program: program.into(),
            directory: directory.into(),
            library: directory_of(&compiler),
            compiler,
        })
    }

    /// Refuse a compiler whose files are no longer the ones that were checked.
    /// Asked directly before each of its processes starts, and once more when
    /// the last of them has loaded.
    ///
    /// This is a guard against an update in the middle of a start. The policy
    /// keeps a compiler out that lies in, or is reached through, the workspace.
    /// Whoever can write outside the workspace, where the compiler lies, could
    /// replace it before the check as well: a swap by them is not something
    /// this protects from, and no portable start can rule it out. Nor does it
    /// see a file that was put back before it looks, or one that takes another's
    /// place with the same length and times where the system gives files no
    /// number (Windows).
    pub(super) fn ensure_unchanged(&self) -> Result<(), TypeHostError> {
        let replaced =
            |(path, stamp): &&(PathBuf, Stamp)| Stamp::of(path).map_or(true, |now| now != *stamp);
        match self.checked.iter().find(replaced) {
            None => Ok(()),
            Some((path, _)) => Err(TypeHostError::StartFailed {
                program: self.program.display().to_string(),
                message: format!("`{}` was replaced after it was checked", path.display()),
            }),
        }
    }

    /// How to start the compiler with `args`, at once: its files were still
    /// the checked ones just now. Every start goes through here.
    pub(super) fn spec(
        &self,
        args: Vec<String>,
        env: &BTreeMap<String, String>,
    ) -> Result<ProcessSpec, TypeHostError> {
        self.ensure_unchanged()?;
        Ok(ProcessSpec {
            program: self.program.clone(),
            args,
            env: env.clone(),
            cwd: self.directory.clone(),
        })
    }

    /// The version a native binary says it has, when it is a supported one.
    pub(super) fn native_version(
        &self,
        processes: &Processes,
        env: &BTreeMap<String, String>,
    ) -> Result<String, TypeHostError> {
        let spec = self.spec(vec!["--version".to_owned()], env)?;
        let (written, _) = processes.run(&spec)?;
        let written = String::from_utf8_lossy(&written);
        match written.trim().strip_prefix("Version ") {
            Some(version) => self.kind.supported(version),
            None => Err(TypeHostError::NotACompiler {
                path: self.program.display().to_string(),
                reason: "it does not answer `--version` as TypeScript does".to_owned(),
            }),
        }
    }
}

/// Why starting `program` would start another file, where it would.
///
/// On Windows `std::process::Command` adds `.exe` to a name without it, and
/// takes the file as named only when nothing has the longer name.
fn started_instead(program: &str) -> Option<&'static str> {
    let extension = Path::new(program).extension();
    let named = extension.is_some_and(|extension| extension.eq_ignore_ascii_case("exe"));
    (cfg!(windows) && !named && Path::new(&format!("{program}.exe")).exists())
        .then_some("Windows starts the file beside it whose name has `.exe` added")
}

/// What tells a file from one that takes its place.
#[derive(PartialEq, Eq)]
struct Stamp {
    length: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    /// The device and the file's number on it, where the system tells.
    number: Option<(u64, u64)>,
}

impl Stamp {
    fn of(path: &Path) -> io::Result<Self> {
        let file = NativeFs::new().symlink_metadata(path)?;
        #[cfg(unix)]
        let number = {
            use std::os::unix::fs::MetadataExt;
            Some((file.dev(), file.ino()))
        };
        #[cfg(not(unix))]
        let number = None;
        Ok(Self {
            length: file.len(),
            modified: file.modified().ok(),
            created: file.created().ok(),
            number,
        })
    }
}

/// A file or directory that exists.
struct Found {
    /// Absolute, as the caller names it. As `stored` when it has a `..`,
    /// which leads elsewhere after a link than its spelling says.
    named: PathBuf,
    /// With every link followed.
    stored: PathBuf,
    /// The path as the caller names it, whatever it has in it.
    asked: PathBuf,
    /// The directory of each link the path leads over, with every link
    /// followed. Whoever writes there decides what the path leads to.
    links: Vec<PathBuf>,
}

impl Found {
    fn at(path: &Path, directory: bool) -> Result<Self, TypeHostError> {
        let missing = || TypeHostError::NotFound {
            path: path.display().to_string(),
        };
        // The system says whether the path leads anywhere, and where. Reading
        // out where is not enough: macOS takes a file for a directory there. The
        // walk only collects the links, and one that ends elsewhere took another
        // way.
        if !path.exists() {
            return Err(missing());
        }
        let stored = path.canonicalize().map_err(|_| missing())?;
        let asked = std::path::absolute(path).map_err(|_| missing())?;
        let (links, arrived) = links_on(&asked).map_err(|_| missing())?;
        if !arrived.canonicalize().is_ok_and(|place| place == stored) {
            return Err(missing());
        }
        if stored.is_dir() != directory {
            return Err(TypeHostError::NotACompiler {
                path: path.display().to_string(),
                reason: format!(
                    "it is not a {}",
                    if directory { "directory" } else { "file" }
                ),
            });
        }
        let climbs = asked.components().any(|part| part == Component::ParentDir);
        Ok(Self {
            named: if climbs { &stored } else { &asked }.clone(),
            stored,
            asked,
            links,
        })
    }

    /// The canonical id of the path as stored, for a host over `root`. It is
    /// what is loaded, so it has to be the path that was checked: one that an id
    /// spells differently is refused, and where the other spelling leads is not
    /// looked at. On Windows an id always has other separators and no `\\?\`, so
    /// there it has to lead back.
    fn id(&self, root: &ProjectPaths) -> Result<String, TypeHostError> {
        let id = self.stored.to_str().and_then(|path| root.internal(path));
        id.filter(|id| {
            if cfg!(windows) {
                let back = Path::new(id).canonicalize();
                back.is_ok_and(|back| back == self.stored)
            } else {
                self.stored.as_os_str() == id.as_str()
            }
        })
        .ok_or_else(|| TypeHostError::InvalidPath {
            path: self.stored.display().to_string(),
            reason: "a name in it is not UTF-8, or has something in it that is read differently elsewhere",
        })
    }
}

/// The directory of each link on the way that the absolute `path` describes:
/// of those in the path, and of those one of these leads over in turn. Then
/// where that way ends. Whether the system can go it is not looked at.
fn links_on(path: &Path) -> io::Result<(Vec<PathBuf>, PathBuf)> {
    let ahead_of = |path: &Path| {
        let parts = path.components().rev();
        parts.map(|part| part.as_os_str().to_owned()).collect()
    };
    let mut ahead: Vec<OsString> = ahead_of(path);
    let mut links = Vec::new();
    // Holds no link, so the parent of a directory is the one it is spelled in.
    let mut at = PathBuf::new();
    while let Some(part) = ahead.pop() {
        match Path::new(&part).components().next() {
            Some(Component::ParentDir) => {
                at.pop();
                continue;
            }
            Some(Component::CurDir) | None => continue,
            Some(Component::Normal(_)) => at.push(&part),
            Some(Component::Prefix(_) | Component::RootDir) => {
                at.push(&part);
                continue;
            }
        }
        if !at.is_symlink() {
            continue;
        }
        if links.len() == MAX_LINKS {
            return Err(io::Error::other("too many links"));
        }
        let target = NativeFs::new().read_link(&at)?;
        at.pop();
        links.push(at.canonicalize()?);
        ahead.extend::<Vec<_>>(ahead_of(&target));
    }
    Ok((links, at))
}

fn directory_of(id: &str) -> String {
    parent(id).unwrap_or(id).to_owned()
}

/// The workspace, as named and as stored.
struct Boundary<'a> {
    root: &'a ProjectPaths,
    directories: Vec<PathBuf>,
}

impl<'a> Boundary<'a> {
    /// `named` is `root` as the caller spells it.
    fn new(named: &str, root: &'a ProjectPaths) -> Self {
        let mut directories = vec![PathBuf::from(named), PathBuf::from(&root.root)];
        // The root may exist only for the caller's file access.
        let stored = directories.iter().map(|path| path.canonicalize());
        let stored: Vec<_> = stored.filter_map(Result::ok).collect();
        // A spelling with a `..` says nothing of what lies below it.
        directories.retain(|path| !path.components().any(|part| part == Component::ParentDir));
        directories.extend(stored);
        Self { root, directories }
    }

    fn refuse(&self, found: &Found) -> Result<(), TypeHostError> {
        // By its components as the system reads them, and by its id, which
        // does not depend on how a drive is spelled.
        let inside = |path: &Path| {
            let id = path.to_str().and_then(|path| self.root.internal(path));
            self.directories.iter().any(|root| path.starts_with(root))
                || id.is_some_and(|id| self.root.holds(&id))
        };
        let mut places = [&found.named, &found.stored]
            .into_iter()
            .chain(&found.links);
        if !places.any(|path| inside(path)) {
            return Ok(());
        }
        Err(TypeHostError::InsideWorkspace {
            path: found.asked.display().to_string(),
            option: "allow_workspace_compiler",
        })
    }
}

/// The version of the `typescript` package in the directory `package`.
fn package_version(package: &str) -> Result<String, TypeHostError> {
    #[derive(Deserialize)]
    struct Manifest {
        name: String,
        version: String,
    }
    let refused = |reason: &str| TypeHostError::NotACompiler {
        path: package.to_owned(),
        reason: reason.to_owned(),
    };
    let manifest = NativeFs::new()
        .read_file(&join(package, "package.json"))
        .ok_or_else(|| refused("it has no `package.json`"))?;
    let manifest: Manifest = serde_json::from_str(&manifest)
        .map_err(|_| refused("its `package.json` names no package and version"))?;
    if manifest.name != "typescript" {
        return Err(refused("it is not the `typescript` package"));
    }
    Ok(manifest.version)
}
