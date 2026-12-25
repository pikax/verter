//! The compiler a caller names: what is checked before anything is started.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use verter_tsgo_api::toolchain::policy::{TsgoVersion, VersionPolicy, SUPPORTED_TSGO_RANGE_LABEL};

use super::process::{ProcessSpec, Processes};
use super::TypeHostError;
use crate::paths::ProjectPaths;

/// The versions of the classic `typescript` package a type host runs.
const SUPPORTED_CLASSIC: &str = ">=5.4.5 <7.0.0";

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
        /// The Node.js binary that runs it.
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
pub(super) struct Installation {
    pub(super) kind: CompilerKind,
    /// What is started.
    pub(super) program: PathBuf,
    /// Where it is started. The compiler's own directory, so that neither the
    /// runtime nor the compiler finds anything of the project's by itself.
    pub(super) directory: PathBuf,
    /// The directories holding the compiler's `lib.*.d.ts`: as named, and
    /// with every link followed.
    pub(super) libraries: Vec<PathBuf>,
}

impl Installation {
    /// Find `compiler` where it is said to be. No process is started.
    pub(super) fn find(
        compiler: &Compiler,
        root: &ProjectPaths,
        allow_workspace: bool,
    ) -> Result<Self, TypeHostError> {
        let boundary = Boundary::new(root);
        let accept = |path: &Path, directory: bool| -> Result<Found, TypeHostError> {
            let found = Found::at(path, directory)?;
            if !allow_workspace {
                boundary.refuse(&found)?;
            }
            Ok(found)
        };
        match compiler {
            Compiler::Classic { package, runtime } => {
                let package = accept(package, true)?;
                CompilerKind::Classic.supported(&package_version(&package.named)?)?;
                let library = accept(&package.named.join("lib").join("typescript.js"), false)?;
                let runtime = accept(runtime, false)?;
                Ok(Self {
                    kind: CompilerKind::Classic,
                    program: runtime.named,
                    libraries: library.directories(),
                    directory: package.named,
                })
            }
            Compiler::Native { binary } => {
                let binary = accept(binary, false)?;
                Ok(Self {
                    kind: CompilerKind::Native,
                    libraries: binary.directories(),
                    directory: directory_of(&binary.named),
                    program: binary.named,
                })
            }
        }
    }

    /// How to start the compiler with `args`.
    pub(super) fn spec(&self, args: Vec<String>, env: &BTreeMap<String, String>) -> ProcessSpec {
        ProcessSpec {
            program: self.program.clone(),
            args,
            env: env.clone(),
            cwd: self.directory.clone(),
        }
    }

    /// The version a native binary says it has, when it is a supported one.
    pub(super) fn native_version(
        &self,
        processes: &Processes,
        env: &BTreeMap<String, String>,
    ) -> Result<String, TypeHostError> {
        let spec = self.spec(vec!["--version".to_owned()], env);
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

/// A file or directory that exists.
struct Found {
    /// Absolute, as the caller names it.
    named: PathBuf,
    /// With every link followed.
    stored: PathBuf,
}

impl Found {
    fn at(path: &Path, directory: bool) -> Result<Self, TypeHostError> {
        let missing = || TypeHostError::NotFound {
            path: path.display().to_string(),
        };
        // An empty path is no path; it must not become the current directory.
        let named = std::path::absolute(path).map_err(|_| missing())?;
        let stored = named.canonicalize().map_err(|_| missing())?;
        if stored.is_dir() != directory {
            return Err(TypeHostError::NotACompiler {
                path: path.display().to_string(),
                reason: format!(
                    "it is not a {}",
                    if directory { "directory" } else { "file" }
                ),
            });
        }
        Ok(Self { named, stored })
    }

    /// The directories the file is in.
    fn directories(&self) -> Vec<PathBuf> {
        let mut directories = vec![directory_of(&self.named), directory_of(&self.stored)];
        directories.dedup();
        directories
    }
}

fn directory_of(file: &Path) -> PathBuf {
    file.parent().unwrap_or(file).to_path_buf()
}

/// The workspace, as named and as stored.
struct Boundary {
    roots: Vec<ProjectPaths>,
}

impl Boundary {
    fn new(root: &ProjectPaths) -> Self {
        // The root may exist only for the caller's file access.
        let stored = Path::new(&root.root).canonicalize().ok();
        let stored = stored.and_then(|path| ProjectPaths::at_root(&path.to_string_lossy()).ok());
        Self {
            roots: std::iter::once(root.clone()).chain(stored).collect(),
        }
    }

    fn refuse(&self, found: &Found) -> Result<(), TypeHostError> {
        let inside = |path: &Path| {
            let path = path.to_string_lossy();
            // A path that cannot be compared is not known to be outside.
            self.roots
                .iter()
                .any(|root| root.internal(&path).is_none_or(|id| root.holds(&id)))
        };
        if !inside(&found.named) && !inside(&found.stored) {
            return Ok(());
        }
        Err(TypeHostError::InsideWorkspace {
            path: found.named.display().to_string(),
            option: "allow_workspace_compiler",
        })
    }
}

/// The version of the `typescript` package in `directory`.
fn package_version(directory: &Path) -> Result<String, TypeHostError> {
    #[derive(Deserialize)]
    struct Manifest {
        name: String,
        version: String,
    }
    let refused = |reason: &str| TypeHostError::NotACompiler {
        path: directory.display().to_string(),
        reason: reason.to_owned(),
    };
    let manifest = std::fs::read(directory.join("package.json"))
        .map_err(|_| refused("it has no `package.json`"))?;
    let manifest: Manifest = serde_json::from_slice(&manifest)
        .map_err(|_| refused("its `package.json` names no package and version"))?;
    if manifest.name != "typescript" {
        return Err(refused("it is not the `typescript` package"));
    }
    Ok(manifest.version)
}
