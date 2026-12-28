//! Where something is: in a file its author wrote, or in generated text only.

use std::collections::HashSet;

use crate::model::ByteRange;
use crate::virtual_code::ConstructKind;

/// Where something is.
///
/// Only an [`Original`](Self::Original) location has a range, so a range read
/// from a location is always one of a file its author wrote:
///
/// ```compile_fail,E0609
/// fn start(location: &verter_embed::Location) -> usize {
///     location.range.start
/// }
/// ```
///
/// ```
/// fn start(location: &verter_embed::Location) -> Option<usize> {
///     Some(location.original()?.range.start)
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Location {
    /// In a file as its author wrote it.
    Original(OriginalLocation),
    /// In a virtual document or compiled output, in text that nobody wrote.
    Generated(GeneratedLocation),
}

/// A place in a file its author wrote.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct OriginalLocation {
    /// The file, spelled as [`FileAccess`](crate::FileAccess) receives paths.
    pub path: String,
    pub range: ByteRange,
    /// Whether the range holds exactly the name this location is for, so that
    /// replacing it changes that name and nothing else.
    ///
    /// `false` where the name is spelled differently (`item-id` for `itemId`),
    /// where it names two things at once (`:count`, `{ title }`,
    /// `constructor(readonly title)`), where the language gives the name (the
    /// parameter `this`, `export { title as default }`, `module.exports`),
    /// where it is a key that the type expected of an object asks for or may
    /// ask for (`value` in the descriptor of a property), where it is a member
    /// that another declaration has or may have as well (a type that the class
    /// or the interface extends or implements, another part of an intersection,
    /// another declaration of the same class or interface), where the range is
    /// part of a name (`size` of `max-size`) or that of a larger construct, such
    /// as a `defineModel` call, and where it is empty.
    ///
    /// Only the type host knows what is in a type. Every other place is found in
    /// the source alone. Where a mapped place is answered, a key is exact only
    /// in an object that a `const` or `let` of the script without a type is made
    /// with. A member is exact only in a class or an interface that neither
    /// extends nor implements anything and that the script declares once, and in
    /// a type that is no part of an intersection, and only if no type that is
    /// made of this one in the same scripts declares it as well. The members of
    /// a class that is an expression count as the keys of an object do.
    /// A member of the component's own surface is exact only if one declaration
    /// alone stands behind it, in whichever files the types lie that its props,
    /// events or slots are made of.
    pub exact: bool,
}

/// A place that exists in generated text only.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct GeneratedLocation {
    /// The generated text: a virtual document by its
    /// [`file_name`](crate::VirtualDocument::file_name), a compiled style by
    /// its specifier, or a compiled module by the component's path.
    pub document: String,
    /// The component it was generated for.
    pub component: String,
    /// The kind of construct the text was generated for; `None` for text that
    /// other generated code needs, or whose reason is not known.
    pub construct: Option<ConstructKind>,
}

impl Location {
    pub(crate) fn at(path: &str, range: ByteRange, exact: bool) -> Self {
        Self::Original(OriginalLocation {
            path: path.to_owned(),
            range,
            // A position holds no name.
            exact: exact && !range.is_empty(),
        })
    }

    /// The same place, which is not the only one of its name.
    pub(crate) fn inexact(mut self) -> Self {
        if let Self::Original(original) = &mut self {
            original.exact = false;
        }
        self
    }

    /// The place in a file its author wrote, if there is one.
    pub fn original(&self) -> Option<&OriginalLocation> {
        match self {
            Self::Original(original) => Some(original),
            Self::Generated(_) => None,
        }
    }
}

/// What of several locations can be edited to change the name they are for.
///
/// Returned by [`edit_targets`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct EditTargets {
    /// The ranges to replace, each once.
    pub targets: Vec<EditTarget>,
    /// The locations no plain replacement is right for, each once.
    pub refused: Vec<RefusedEdit>,
}

/// A range that holds the name alone.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct EditTarget {
    pub path: String,
    pub range: ByteRange,
}

/// A location that is not an edit target.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct RefusedEdit {
    pub location: Location,
    pub reason: NotEditable,
}

/// Why a location is not an edit target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NotEditable {
    /// It is in generated text only: there is nothing to edit.
    Generated,
    /// Its range is not the name alone: see [`OriginalLocation::exact`].
    Inexact,
}

/// Sort `locations` into the ranges an edit of the name can replace, and those
/// it cannot, each with the reason. Both are in the order given.
pub fn edit_targets<'a>(locations: impl IntoIterator<Item = &'a Location>) -> EditTargets {
    let mut sorted = EditTargets::default();
    let mut seen = HashSet::new();
    for location in locations {
        if !seen.insert(location) {
            continue;
        }
        let reason = match location {
            Location::Original(original) if original.exact => {
                sorted.targets.push(EditTarget {
                    path: original.path.clone(),
                    range: original.range,
                });
                continue;
            }
            Location::Original(_) => NotEditable::Inexact,
            Location::Generated(_) => NotEditable::Generated,
        };
        sorted.refused.push(RefusedEdit {
            location: location.clone(),
            reason,
        });
    }
    sorted
}
