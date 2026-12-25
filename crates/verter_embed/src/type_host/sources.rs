//! The files a compiler sees: the caller's, the documents that stand for its
//! components, and the compiler's own library.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use super::TypeHostError;
use crate::input::FileAccess;
use crate::offsets::Utf16Offsets;
use crate::paths::{join, parent, ProjectPaths};
use crate::session::ProjectFiles;
use crate::virtual_code::{Generator, VirtualDocument};

/// A file as the compiler reads it.
pub(super) struct Source {
    /// Without a byte order mark, which not every compiler counts.
    pub(super) text: Arc<str>,
    /// The bytes of the mark that was left out.
    pub(super) mark: usize,
    /// Of `text`.
    pub(super) offsets: Utf16Offsets,
    /// The document this is the text of, unless it is a file of the caller's.
    pub(super) document: Option<VirtualDocument>,
}

pub(super) struct Sources {
    pub(super) root: ProjectPaths,
    files: ProjectFiles,
    generator: Generator,
    /// The directories of the compiler's `lib.*.d.ts`.
    libraries: Vec<String>,
    /// The configuration of every file, when the caller chose one.
    tsconfig: Option<String>,
    read: RefCell<HashMap<String, Option<Rc<Source>>>>,
    configurations: RefCell<HashMap<String, Option<String>>>,
}

impl Sources {
    pub(super) fn new(
        root: &ProjectPaths,
        files: Arc<dyn FileAccess>,
        libraries: &[PathBuf],
        tsconfig: Option<&str>,
    ) -> Result<Self, TypeHostError> {
        let mut sources = Self {
            files: ProjectFiles::new(files, root, BTreeMap::new()),
            generator: Generator::new(),
            libraries: libraries
                .iter()
                .filter_map(|directory| root.internal(&directory.to_string_lossy()))
                .collect(),
            tsconfig: None,
            read: RefCell::default(),
            configurations: RefCell::default(),
            root: root.clone(),
        };
        if let Some(path) = tsconfig {
            let id = sources.locate(path)?;
            if sources.files.read(&id).is_none() {
                return Err(TypeHostError::NotFound { path: id });
            }
            sources.tsconfig = Some(id);
        }
        Ok(sources)
    }

    /// The file the caller names `path`, absolute or relative to the root.
    pub(super) fn locate(&self, path: &str) -> Result<String, TypeHostError> {
        let id = self
            .root
            .internal(path)
            .or_else(|| self.root.internal(&join(&self.root.root, path)));
        id.ok_or_else(|| TypeHostError::InvalidPath {
            path: path.to_owned(),
            reason: "it names no file",
        })
    }

    /// Whether the file at `id` is a component.
    pub(super) fn is_component(&self, id: &str) -> bool {
        self.generator.accepts(id)
    }

    /// Whether the caller has a file at `id`.
    pub(super) fn exists(&self, id: &str) -> bool {
        self.files.read(id).is_some()
    }

    /// The caller's own text of the file at `id`.
    pub(super) fn original(&self, id: &str) -> Option<Arc<str>> {
        self.files.read(id)
    }

    /// The caller's file that has the name of the document of the component at
    /// `id`, or would be found before it. It is what the component's importers
    /// get, and no document takes its place.
    pub(super) fn companion(&self, id: &str) -> Option<String> {
        let mut names = self.generator.document_names(id);
        names.find(|name| self.exists(name))
    }

    /// The name of the file at `id` in a program: of a component, its
    /// document's.
    pub(super) fn program_name(&self, id: &str) -> String {
        if !self.is_component(id) {
            return id.to_owned();
        }
        let mut names = self.generator.document_names(id);
        names
            .find(|name| self.read(name).is_some())
            .unwrap_or_else(|| id.to_owned())
    }

    /// The file the compiler calls `name`.
    pub(super) fn read(&self, name: &str) -> Option<Rc<Source>> {
        let id = self.root.internal(name)?;
        if let Some(known) = self.read.borrow().get(&id) {
            return known.clone();
        }
        let source = self.load(&id).map(Rc::new);
        self.read.borrow_mut().insert(id, source.clone());
        source
    }

    fn load(&self, id: &str) -> Option<Source> {
        if self.is_library(id) {
            let text = std::fs::read(id).ok()?;
            return Some(Source::written(String::from_utf8(text).ok()?.into()));
        }
        if let Some(text) = self.files.read(id) {
            return Some(Source::written(text));
        }
        let component = self.generator.component_of(id)?;
        let text = self.files.read(&component)?;
        if self.companion(&component).is_some() {
            return None;
        }
        let document = self.generator.document(&self.root, &component, &text);
        if document.file_name != id {
            return None;
        }
        Some(Source {
            text: document.text.as_str().into(),
            mark: 0,
            offsets: document.offsets(),
            document: Some(document),
        })
    }

    /// Whether the file at `id` is the compiler's and not the caller's.
    fn is_library(&self, id: &str) -> bool {
        parent(id).is_some_and(|directory| {
            let name = id[directory.len()..].trim_start_matches('/');
            name.starts_with("lib.")
                && name.ends_with(".d.ts")
                && self.libraries.iter().any(|library| library == directory)
        })
    }

    /// Where the file the compiler calls `name` is really stored.
    pub(super) fn real_path(&self, name: &str) -> Option<String> {
        let id = self.root.internal(name)?;
        if self.is_library(&id) {
            return None;
        }
        match self.generator.component_of(&id) {
            Some(component) if !self.exists(&id) => {
                let stored = self.files.real_path(&component)?;
                Some(stored + &id[component.len()..])
            }
            _ => self.files.real_path(&id),
        }
    }

    /// The configuration whose options the file at `id`, inside the root, has.
    pub(super) fn configuration(&self, id: &str) -> Option<String> {
        if self.tsconfig.is_some() {
            return self.tsconfig.clone();
        }
        if let Some(known) = self.configurations.borrow().get(id) {
            return known.clone();
        }
        let around = self.root.around(id).ok()?;
        let configuration = self.files.configuration(&around);
        self.configurations
            .borrow_mut()
            .insert(id.to_owned(), configuration.clone());
        configuration
    }
}

impl Source {
    /// The source of a file the caller or the compiler has.
    fn written(text: Arc<str>) -> Self {
        let bare = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let mark = text.len() - bare.len();
        let text = if mark == 0 { text } else { bare.into() };
        Self {
            mark,
            offsets: Utf16Offsets::new(&text),
            text,
            document: None,
        }
    }
}
