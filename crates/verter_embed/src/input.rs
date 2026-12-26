//! What a caller hands in: the component, access to other files, and the ways
//! a call can be refused.

use std::fmt;

/// One component to analyse.
#[derive(Debug, Clone, Copy)]
pub struct ComponentInput<'a> {
    pub(crate) path: &'a str,
    pub(crate) source: &'a [u8],
    pub(crate) root: Option<&'a str>,
}

impl<'a> ComponentInput<'a> {
    /// The source as text, refused when no range could address it.
    pub(crate) fn text(&self) -> Result<&'a str, AnalyzeError> {
        if u32::try_from(self.source.len()).is_err() {
            return Err(AnalyzeError::TooLarge);
        }
        std::str::from_utf8(self.source).map_err(|error| AnalyzeError::NotUtf8 {
            offset: error.valid_up_to(),
        })
    }

    pub(crate) fn unsupported(&self) -> AnalyzeError {
        AnalyzeError::UnsupportedFile {
            path: self.path.to_owned(),
        }
    }

    /// The component at `path` with the bytes `source`.
    ///
    /// The path is an identifier: it names the component in the result, and
    /// relative imports and configuration files are looked up from it. It may
    /// be absolute (`/app/src/App.vue`, `C:\app\src\App.vue`) or relative to
    /// the project (`src/App.vue`), with either kind of separator.
    pub fn new<S: AsRef<[u8]> + ?Sized>(path: &'a str, source: &'a S) -> Self {
        Self {
            path,
            source: source.as_ref(),
            root: None,
        }
    }

    /// Stop looking for configuration files and packages above `root`.
    ///
    /// Without it, an absolute path is looked up to the root of its file
    /// system and a relative one up to the directory it is relative to.
    ///
    /// In a project of several inputs each keeps its own root. Any other file
    /// has one answer in the project: that of the widest root around it among
    /// the inputs that lead to it.
    #[must_use]
    pub fn with_root(mut self, root: &'a str) -> Self {
        self.root = Some(root);
        self
    }
}

/// Read-only access to the files around a component.
///
/// Paths are spelled like the component's own path, with forward slashes:
/// absolute if it is absolute, otherwise relative to the same directory. A
/// drive letter is in lower case. Each path is asked for at most once per call.
pub trait FileAccess: Send + Sync {
    /// The file's bytes, or `None` when there is no such file.
    ///
    /// Most lookups try several candidate names, so `None` is an ordinary
    /// answer. Return `None` for a directory.
    fn read_file(&self, path: &str) -> Option<Vec<u8>>;

    /// Where the file at `path` is really stored, when a symbolic link leads
    /// to it: the path with every link followed, spelled like `path`.
    ///
    /// Package managers such as pnpm link each package from a shared store,
    /// and a package's own dependencies are found only beside its stored copy.
    /// The default, `None`, means `path` itself.
    fn real_path(&self, _path: &str) -> Option<String> {
        None
    }
}

/// Answers every request with "no such file".
#[derive(Debug, Clone, Copy, Default)]
pub struct NoFiles;

impl FileAccess for NoFiles {
    fn read_file(&self, _path: &str) -> Option<Vec<u8>> {
        None
    }
}

impl<T: FileAccess + ?Sized> FileAccess for std::sync::Arc<T> {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        (**self).read_file(path)
    }

    fn real_path(&self, path: &str) -> Option<String> {
        (**self).real_path(path)
    }
}

/// A path the analysis asked [`FileAccess`] for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct RequestedFile {
    /// The path as [`FileAccess::read_file`] received it.
    pub path: String,
    pub outcome: RequestOutcome,
}

/// What came back for a requested path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RequestOutcome {
    Found,
    NotFound,
    /// The file is not UTF-8 and was treated as missing.
    NotUtf8,
}

/// Why a component could not be analysed at all.
///
/// Mistakes in the component's code are not errors: they are reported as
/// [`Diagnostic`](crate::Diagnostic)s beside whatever could be understood.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum AnalyzeError {
    /// The component's bytes are not UTF-8 from `offset` on.
    NotUtf8 { offset: usize },
    /// The component is larger than the 4 GiB a range can address.
    TooLarge,
    /// The path cannot name a file under the root.
    InvalidPath { path: String, reason: &'static str },
    /// The path's extension is not one of a supported component format.
    UnsupportedFile { path: String },
    /// The files of one project belong to different ones, whose options and
    /// global declarations are not each other's: `path` follows
    /// `configuration`, and the first file `expected`.
    MixedConfigurations {
        path: String,
        configuration: Option<String>,
        expected: Option<String>,
    },
    /// No character of the component starts at `offset`.
    InvalidOffset { offset: usize },
    /// Verter could not process the component. This is a defect in Verter.
    Internal { message: String },
}

impl fmt::Display for AnalyzeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotUtf8 { offset } => {
                write!(f, "the component is not valid UTF-8 at byte {offset}")
            }
            Self::TooLarge => f.write_str("the component is larger than 4 GiB"),
            Self::InvalidPath { path, reason } => write!(f, "invalid path `{path}`: {reason}"),
            Self::UnsupportedFile { path } => {
                write!(f, "`{path}` is not a supported component file")
            }
            Self::MixedConfigurations {
                path,
                configuration,
                expected,
            } => {
                let named = |configuration: &Option<String>| match configuration {
                    Some(path) => format!("`{path}`"),
                    None => "no configuration".to_owned(),
                };
                write!(
                    f,
                    "`{path}` follows {} and the first file {}: they are not one project",
                    named(configuration),
                    named(expected)
                )
            }
            Self::InvalidOffset { offset } => {
                write!(f, "no character of the component starts at byte {offset}")
            }
            Self::Internal { message } => {
                write!(f, "the component could not be processed: {message}")
            }
        }
    }
}

impl std::error::Error for AnalyzeError {}
