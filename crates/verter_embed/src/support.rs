//! What is answered for each component language, without a file at hand.

use crate::type_host::queries_of;

/// A language components are written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ComponentLanguage {
    Vue,
    Svelte,
}

impl ComponentLanguage {
    /// Every language Verter reads.
    pub const ALL: &'static [Self] = &[Self::Vue, Self::Svelte];

    /// The extension of its files, with the dot.
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Vue => ".vue",
            Self::Svelte => ".svelte",
        }
    }

    /// The language of the component at `path`, by its extension. `None` for
    /// a file that is no component.
    pub fn of_path(path: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|language| path.ends_with(language.extension()))
    }
}

/// How far one capability can be relied on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SupportLevel {
    /// Part of what a release promises.
    Stable,
    /// It works, and what it returns may still change.
    Experimental,
    /// The call says so instead of returning a result.
    Unsupported,
}

impl SupportLevel {
    /// Whether the capability answers at all.
    pub const fn is_supported(self) -> bool {
        !matches!(self, Self::Unsupported)
    }
}

/// What is answered for one component language.
///
/// This speaks of the language. Within one file, a construct Verter does not
/// know has a diagnostic at its range, and the part of the result it affects
/// is marked incomplete.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Support {
    /// [`ComponentAnalysis::blocks`](crate::ComponentAnalysis::blocks).
    pub structure: SupportLevel,
    /// [`ComponentAnalysis::surface`](crate::ComponentAnalysis::surface).
    pub surface: SupportLevel,
    /// [`ComponentAnalysis::references`](crate::ComponentAnalysis::references).
    pub bindings: SupportLevel,
    /// [`ComponentAnalysis::usages`](crate::ComponentAnalysis::usages).
    pub usages: SupportLevel,
    /// [`virtual_document`](crate::virtual_document) and
    /// [`virtual_project`](crate::virtual_project).
    pub virtual_code: SupportLevel,
    /// The queries of a [`TypeHost`](crate::TypeHost) inside such a file.
    pub type_queries: SupportLevel,
}

/// What is answered for components written in `language`.
pub fn support(language: ComponentLanguage) -> Support {
    let level = match language {
        ComponentLanguage::Vue => SupportLevel::Stable,
        ComponentLanguage::Svelte => SupportLevel::Experimental,
    };
    Support {
        structure: level,
        surface: level,
        bindings: level,
        usages: level,
        virtual_code: level,
        type_queries: if queries_of(language.extension()).is_empty() {
            SupportLevel::Unsupported
        } else {
            level
        },
    }
}
