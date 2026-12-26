//! Between the caller's path spelling and the canonical ids the engine uses.

use std::borrow::Cow;

use crate::input::AnalyzeError;

/// Where a relative project lives inside one call. Never shown to a caller.
const RELATIVE_BASE: &str = "/project";

/// The project one call looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectPaths {
    /// Canonical id of the component.
    pub(crate) file: String,
    /// Canonical directory lookups stop at.
    pub(crate) root: String,
    relative: bool,
}

impl ProjectPaths {
    pub(crate) fn new(path: &str, root: Option<&str>) -> Result<Self, AnalyzeError> {
        let path = &*without_verbatim_prefix(path);
        let root = root.map(without_verbatim_prefix);
        let root = root.as_deref();
        let relative = !is_absolute(path);
        let base = if relative { RELATIVE_BASE } else { "" };
        let file = canonical(path, base)?;
        let root = match root {
            None if relative => RELATIVE_BASE.to_owned(),
            None => file_system_root(&file).to_owned(),
            Some(root) if is_absolute(root) == relative => {
                return Err(invalid(
                    root,
                    "the root and the component must both be absolute or both be relative",
                ));
            }
            Some(root) => canonical(root, base)?,
        };
        let project = Self {
            file,
            root,
            relative,
        };
        if !is_inside(&project.file, &project.root) || project.file == project.root {
            return Err(invalid(path, "the component is not inside the root"));
        }
        Ok(project)
    }

    /// The project at the absolute directory `root`, with no component chosen.
    pub(crate) fn at_root(root: &str) -> Result<Self, AnalyzeError> {
        let root = &*without_verbatim_prefix(root);
        if !is_absolute(root) {
            return Err(invalid(root, "the root must be absolute"));
        }
        let root = canonical(root, "")?;
        Ok(Self {
            file: root.clone(),
            root,
            relative: false,
        })
    }

    /// The same project around another of its files.
    pub(crate) fn around(&self, path: &str) -> Result<Self, AnalyzeError> {
        Self::new(path, self.external(&self.root))
    }

    /// Whether the file or directory at `canonical_id` is in the project.
    pub(crate) fn holds(&self, canonical_id: &str) -> bool {
        is_inside(canonical_id, &self.root)
    }

    /// `canonical_id` as the caller spells it, or `None` when it lies outside
    /// the directory relative paths start from.
    pub(crate) fn external<'a>(&self, canonical_id: &'a str) -> Option<&'a str> {
        if !self.relative {
            return Some(canonical_id);
        }
        canonical_id.strip_prefix(RELATIVE_BASE)?.strip_prefix('/')
    }

    /// `message` of the compiler, with the files it quotes as the caller
    /// spells them.
    pub(crate) fn respelled(&self, message: &str) -> String {
        if !self.relative {
            return message.to_owned();
        }
        message.replace(&format!("'{RELATIVE_BASE}/"), "'")
    }

    /// The canonical id of `path`, a path the caller spelled like the
    /// component's own. `None` when it is spelled the other way or names no
    /// file of the project.
    pub(crate) fn internal(&self, path: &str) -> Option<String> {
        let path = &*without_verbatim_prefix(path);
        let base = if self.relative { RELATIVE_BASE } else { "" };
        (is_absolute(path) != self.relative)
            .then(|| canonical(path, base).ok())
            .flatten()
    }

    /// Whether paths are relative to the project rather than absolute.
    pub(crate) fn is_relative(&self) -> bool {
        self.relative
    }

    /// The directories holding the component, nearest first, up to the root.
    pub(crate) fn directories(&self) -> impl Iterator<Item = &str> {
        std::iter::successors(parent(&self.file), |dir| parent(dir))
            .take_while(|dir| is_inside(dir, &self.root))
    }
}

/// `name` in the directory `dir`.
pub(crate) fn join(dir: &str, name: &str) -> String {
    let separator = if dir.ends_with('/') { "" } else { "/" };
    format!("{dir}{separator}{name}")
}

/// The directory holding `path`; `None` for a file system root.
pub(crate) fn parent(path: &str) -> Option<&str> {
    let root = file_system_root(path);
    if path.len() <= root.len() {
        return None;
    }
    let end = path.rfind('/')?;
    Some(if end < root.len() { root } else { &path[..end] })
}

/// Whether `path` is `dir` or lies in it; both are canonical ids.
pub(crate) fn is_inside(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir)
        .is_some_and(|rest| rest.is_empty() || dir.ends_with('/') || rest.starts_with('/'))
}

fn has_drive(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// `\\?\C:\app` as `C:\app`: the first is the form Windows returns canonical
/// paths in. All that follows the prefix stays, for [`canonical`] to judge, and
/// so does a prefix no other path can go without.
fn without_verbatim_prefix(path: &str) -> Cow<'_, str> {
    let slashes = path.get(..4).map(|prefix| prefix.replace('\\', "/"));
    if slashes.as_deref() != Some("//?/") {
        return Cow::Borrowed(path);
    }
    let rest = &path[4..];
    match rest.get(..4) {
        Some("UNC/" | "UNC\\") => Cow::Owned(format!("//{}", &rest[4..])),
        _ if has_drive(rest) => Cow::Borrowed(rest),
        _ => Cow::Borrowed(path),
    }
}

fn is_absolute(path: &str) -> bool {
    path.starts_with(['/', '\\']) || has_drive(path)
}

/// `/`, `c:/` or `//server/share/`: the part no `..` can leave.
fn file_system_root(path: &str) -> &str {
    if let Some(unc) = path.strip_prefix("//") {
        let mut separators = unc.match_indices('/').map(|(at, _)| at + 3);
        separators.next();
        return &path[..separators.next().unwrap_or(path.len())];
    }
    if has_drive(path) {
        return &path[..path.len().min(3)];
    }
    &path[..path.len().min(1)]
}

fn invalid(path: &str, reason: &'static str) -> AnalyzeError {
    AnalyzeError::InvalidPath {
        path: path.to_owned(),
        reason,
    }
}

fn canonical(path: &str, base: &str) -> Result<String, AnalyzeError> {
    let slashes = path.replace('\\', "/");
    if has_drive(path) && slashes.as_bytes().get(2) != Some(&b'/') {
        return Err(invalid(path, "a drive letter must be followed by a slash"));
    }
    let absolute = if base.is_empty() {
        slashes
    } else {
        format!("{base}/{slashes}")
    };
    let root = if base.is_empty() {
        file_system_root(&absolute)
    } else {
        base
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in absolute[root.len()..].split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(invalid(path, "`..` leaves the root"));
                }
            }
            part => parts.push(part),
        }
    }
    let mut normalized = root.to_owned();
    for part in parts {
        if !normalized.ends_with('/') {
            normalized.push('/');
        }
        normalized.push_str(part);
    }
    // The engine reads a query and its own virtual-file suffixes out of an id,
    // and lowers a drive letter. Anything but the last would name another file.
    let id = verter_session::canonicalize_id(&normalized).into_owned();
    if !id.eq_ignore_ascii_case(&normalized) || path.contains('\0') {
        return Err(invalid(path, "the path contains a reserved sequence"));
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(path: &str, root: Option<&str>) -> ProjectPaths {
        ProjectPaths::new(path, root).unwrap()
    }

    #[test]
    fn paths_are_normalized_and_spelled_back_as_given() {
        for (path, root, file, directories) in [
            ("src/App.vue", None, "src/App.vue", 2),
            ("./src/x/../App.vue", None, "src/App.vue", 2),
            ("src\\App.vue", Some("src"), "src/App.vue", 1),
            ("App.vue", Some("."), "App.vue", 1),
            ("/app/src/App.vue", None, "/app/src/App.vue", 3),
            ("/app/src/App.vue", Some("/app/"), "/app/src/App.vue", 2),
            ("C:\\app\\src\\App.vue", None, "c:/app/src/App.vue", 3),
            ("\\\\?\\C:\\app\\App.vue", None, "c:/app/App.vue", 2),
            (
                "\\\\?\\UNC\\host\\share\\app\\App.vue",
                None,
                "//host/share/app/App.vue",
                2,
            ),
            (
                "\\\\host\\share\\app\\App.vue",
                None,
                "//host/share/app/App.vue",
                2,
            ),
        ] {
            let project = project(path, root);
            assert_eq!(project.external(&project.file), Some(file), "{path}");
            assert_eq!(project.directories().count(), directories, "{path}");
        }
    }

    #[test]
    fn a_path_that_names_no_file_under_the_root_is_refused() {
        for (path, root) in [
            ("../App.vue", None),
            ("/../App.vue", None),
            ("C:App.vue", None),
            ("src/App.vue", Some("other")),
            ("src/App.vue", Some("sr")),
            ("src/App.vue", Some("/src")),
            ("/src/App.vue", Some("src")),
            ("App.vue?raw", None),
            ("", None),
            // Windows' own spelling hides nothing that would be left out, and
            // is no relative path where nothing else spells the same place.
            ("\\\\?\\C:\\app\\App.vue._VERTER_.script.ts", None),
            ("\\\\?\\C:\\app\\App.vue?raw", None),
            ("\\\\?\\C:\\app\\App.vue ", None),
            ("\\\\?\\UNC\\host\\share\\App.vue._VERTER_.script.ts", None),
            ("\\\\?\\Volume{0}\\App.vue", None),
            ("//?/app/App.vue", None),
        ] {
            assert!(
                matches!(
                    ProjectPaths::new(path, root),
                    Err(AnalyzeError::InvalidPath { .. })
                ),
                "{path} under {root:?}"
            );
        }
    }

    #[test]
    fn a_file_above_a_relative_project_has_no_spelling() {
        assert_eq!(project("App.vue", None).external("/other/x.ts"), None);
    }
}
