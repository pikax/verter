//! Questions about positions of the original files, and their answers in them.

use std::ops::Range;
use std::sync::Arc;

use serde::Deserialize;

use super::sources::{Source, Sources};
use super::TypeHostError;
use crate::location::Location;
use crate::model::ByteRange;
use crate::support::ComponentLanguage;
use crate::virtual_code::{MappedRange, Origin, VirtualDocument};

/// A question about one position.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Query {
    /// The file, absolute or relative to the host's root.
    pub path: String,
    /// Where the character asked about starts, in bytes. For a name, that is
    /// any character of it.
    pub offset: usize,
    pub kind: QueryKind,
    source: Option<Arc<str>>,
}

impl Query {
    pub fn new(path: impl Into<String>, offset: usize, kind: QueryKind) -> Self {
        Self {
            path: path.into(),
            offset,
            kind,
            source: None,
        }
    }

    /// Answer only if `source` is what the host has for the file, and with
    /// [`Unavailable::OtherText`] otherwise.
    #[must_use]
    pub fn of_source(mut self, source: impl Into<Arc<str>>) -> Self {
        self.source = Some(source.into());
        self
    }

    /// Where the thing at `offset` is declared.
    pub fn definition(path: impl Into<String>, offset: usize) -> Self {
        Self::new(path, offset, QueryKind::Definition)
    }

    /// The type of the thing at `offset`.
    pub fn type_at(path: impl Into<String>, offset: usize) -> Self {
        Self::new(path, offset, QueryKind::Type)
    }

    /// The signature the call or component usage at `offset` selects.
    pub fn signature(path: impl Into<String>, offset: usize) -> Self {
        Self::new(path, offset, QueryKind::Signature)
    }
}

/// What a [`Query`] asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum QueryKind {
    /// Where the name at the position is declared.
    Definition,
    /// The type of the name or literal at the position, as text.
    Type,
    /// For the name that is called, constructed or rendered at the position:
    /// the signature selected among all it has, and its declaration.
    Signature,
}

/// The answer to one [`Query`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Answer {
    /// To [`QueryKind::Definition`]. Empty when TypeScript knows no
    /// declaration of what is at the position. A name declared in several
    /// places, such as an overloaded function or a member of a union, has them
    /// all, and none of them is [`exact`](crate::OriginalLocation::exact).
    Definition(Vec<Declaration>),
    /// To [`QueryKind::Type`]: the type as TypeScript prints it, or `None`
    /// when no name or literal is at the position.
    ///
    /// The type of something Verter generates code for may name helpers of
    /// that code.
    Type(Option<String>),
    /// To [`QueryKind::Signature`]: `None` when nothing is called by the name
    /// at the position.
    Signature(Option<SelectedSignature>),
    /// The host does not answer this kind of query for this type of file, see
    /// [`Capabilities::files`](super::Capabilities::files), or for what is at
    /// the position: the definition of an event a component is listened to for.
    Unsupported,
    /// The position could not be asked about.
    Unavailable(Unavailable),
}

/// Why a position could not be asked about.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Unavailable {
    /// [`FileAccess`](crate::FileAccess) has no such file, or it is not UTF-8.
    FileNotFound,
    /// The path is not inside the root.
    OutsideRoot,
    /// The host has other text for the file than [`Query::of_source`] says.
    OtherText,
    /// No character of the file starts at the offset.
    InvalidOffset,
    /// The project has a file of its own, `path`, where the component's
    /// generated document would be, and TypeScript takes that one.
    HiddenBy { path: String },
    /// TypeScript does not take the file into a program.
    NotInProgram,
}

/// A declaration a position resolves to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Declaration {
    /// The declared name. For a declaration without one, such as a call
    /// signature, this is all of it, and for a module it is the module's
    /// start.
    pub name: Location,
    /// The whole declaration, in the same file. `None` when it is not written
    /// in one piece.
    pub range: Option<ByteRange>,
}

/// The signature a call or a component usage selects.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct SelectedSignature {
    /// The signature as TypeScript prints it. `None` when it is one that only
    /// the code generated for a component has.
    pub text: Option<String>,
    /// Where the signature is declared, or for a component whose signature
    /// nobody wrote, the component itself.
    pub declaration: Option<Declaration>,
}

const EVERY_QUERY: &[QueryKind] = &[QueryKind::Definition, QueryKind::Type, QueryKind::Signature];

/// The files that are not components and are asked about.
const SCRIPTS: &[&str] = &[".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"];

/// The queries answered inside components written in `language`.
pub(crate) const fn queries_of(language: ComponentLanguage) -> &'static [QueryKind] {
    match language {
        ComponentLanguage::Vue => EVERY_QUERY,
        ComponentLanguage::Svelte => &[],
    }
}

/// The queries answered per file extension, which begins with a dot.
pub(super) fn file_support() -> impl Iterator<Item = (&'static str, &'static [QueryKind])> {
    ComponentLanguage::ALL
        .iter()
        .map(|language| (language.extension(), queries_of(*language)))
        .chain(SCRIPTS.iter().map(|extension| (*extension, EVERY_QUERY)))
}

/// The extensions of the components a program holds.
pub(super) fn components() -> impl Iterator<Item = &'static str> {
    ComponentLanguage::ALL
        .iter()
        .filter(|language| !queries_of(**language).is_empty())
        .map(|language| language.extension())
}

/// A query in the terms of a program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Ask {
    /// The file's name in the program.
    pub(super) file: String,
    pub(super) kind: QueryKind,
    /// Whether a component's tag is asked about.
    pub(super) component: bool,
    /// Every position that stands for the one asked about, the best first, in
    /// UTF-16.
    pub(super) at: Vec<u32>,
}

/// What a compiler says about one position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Said {
    Definition(Vec<RawDeclaration>),
    Type(Option<String>),
    Signature(Option<RawSignature>),
}

/// A declaration in the terms of a program: names and UTF-16 ranges.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(super) struct RawDeclaration {
    pub(super) file: String,
    pub(super) range: (u32, u32),
    pub(super) name: (u32, u32),
    /// Whether `name` is the declared name alone and names nothing else, as
    /// that of `{ title }` does.
    pub(super) exact: bool,
    /// What a shorthand property is the value of.
    #[serde(default)]
    pub(super) value: Vec<RawDeclaration>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(super) struct RawSignature {
    pub(super) text: String,
    pub(super) declaration: Option<RawDeclaration>,
    /// What the name that is called, or a component's tag, stands for.
    pub(super) named: Vec<RawDeclaration>,
}

/// A query on its way to a compiler.
pub(super) enum Planned {
    /// It needs no compiler.
    Known(Answer),
    Ask {
        /// The configuration whose program is asked.
        configuration: Option<String>,
        ask: Ask,
    },
}

/// Bring `query` into the terms of a program.
pub(super) fn plan(query: &Query, sources: &Sources) -> Planned {
    let unavailable = |why| Planned::Known(Answer::Unavailable(why));
    let supported = file_support()
        .any(|(end, queries)| query.path.ends_with(end) && queries.contains(&query.kind));
    if !supported {
        return Planned::Known(Answer::Unsupported);
    }
    let Ok(id) = sources.locate(&query.path) else {
        return unavailable(Unavailable::OutsideRoot);
    };
    if !sources.root.holds(&id) {
        return unavailable(Unavailable::OutsideRoot);
    }
    let Some(text) = sources.original(&id) else {
        return unavailable(Unavailable::FileNotFound);
    };
    if query
        .source
        .as_ref()
        .is_some_and(|source| **source != *text)
    {
        return unavailable(Unavailable::OtherText);
    }
    let Some(character) = text
        .get(query.offset..)
        .and_then(|rest| rest.chars().next())
    else {
        return unavailable(Unavailable::InvalidOffset);
    };
    let asked = ByteRange::new(query.offset, query.offset + character.len_utf8());
    if sources.is_component(&id) {
        if let Some(path) = sources.companion(&id) {
            return unavailable(Unavailable::HiddenBy { path });
        }
    }
    let file = sources.program_name(&id);
    let Some(source) = sources.read(&file) else {
        return unavailable(Unavailable::NotInProgram);
    };
    let (positions, component) = match &source.document {
        Some(document) => positions(document, asked),
        // The mark at the start of a file is no position of its text.
        None => (
            asked.start.checked_sub(source.mark).into_iter().collect(),
            false,
        ),
    };
    let at: Vec<u32> = positions
        .into_iter()
        .filter_map(|at| u32::try_from(source.offsets.to_utf16(at)?).ok())
        .collect();
    if at.is_empty() {
        return Planned::Known(nothing(query.kind));
    }
    Planned::Ask {
        configuration: sources.configuration(&id),
        ask: Ask {
            file,
            kind: query.kind,
            component: component && query.kind == QueryKind::Signature,
            at,
        },
    }
}

/// Where a document stands for the character `asked`, and whether that is part
/// of a component's tag.
fn positions(document: &VirtualDocument, asked: ByteRange) -> (Vec<usize>, bool) {
    let mut found = document.to_generated(asked);
    // A copy of what is written says more than something made from it.
    found.sort_by_key(|mapped| !mapped.exact);
    let mut positions: Vec<usize> = Vec::new();
    for MappedRange { range, .. } in found {
        if !positions.contains(&range.start) {
            positions.push(range.start);
        }
    }
    let component = document.segments.iter().any(|segment| {
        segment.original.is_some_and(|original| {
            original.origin == Origin::ComponentTag
                && original.range.start <= asked.start
                && asked.end <= original.range.end
        })
    });
    (positions, component)
}

/// The answer that there is nothing at the position.
fn nothing(kind: QueryKind) -> Answer {
    match kind {
        QueryKind::Definition => Answer::Definition(Vec::new()),
        QueryKind::Type => Answer::Type(None),
        QueryKind::Signature => Answer::Signature(None),
    }
}

/// Bring what a compiler said about each position of `ask` back to the files
/// as they were written.
pub(super) fn answer(
    ask: &Ask,
    said: Option<Vec<Said>>,
    sources: &Sources,
) -> Result<Answer, TypeHostError> {
    let Some(said) = said else {
        return Ok(Answer::Unavailable(Unavailable::NotInProgram));
    };
    let mut generated = None;
    let mut listener = false;
    for said in said {
        let answer = match said {
            Said::Definition(mut raw) => {
                raw.retain(|raw| match own_key(raw, ask, sources) {
                    Some(origin) => {
                        listener |= origin == Origin::EventHandler;
                        false
                    }
                    None => true,
                });
                let declarations = declarations(&raw, sources)?;
                if declarations.is_empty() {
                    continue;
                }
                let written = declarations.iter().any(Declaration::is_original);
                let answer = Answer::Definition(declarations);
                if !written {
                    generated.get_or_insert(answer);
                    continue;
                }
                answer
            }
            Said::Type(None) | Said::Signature(None) => continue,
            Said::Type(text) => Answer::Type(text),
            Said::Signature(Some(raw)) => {
                Answer::Signature(Some(signature(raw, ask.component, sources)?))
            }
        };
        return Ok(answer);
    }
    Ok(match generated {
        Some(answer) => answer,
        // Whether the component declares the event is not known here.
        None if listener => Answer::Unsupported,
        None => nothing(ask.kind),
    })
}

/// What the attribute asked about is, when `raw` is only the key generated for
/// it, as `onPicked` is for `@picked`. TypeScript answers a key itself when it
/// finds no declaration for it.
fn own_key(raw: &RawDeclaration, ask: &Ask, sources: &Sources) -> Option<Origin> {
    let (start, end) = raw.name;
    if raw.file != ask.file || !ask.at.iter().any(|at| (start..end).contains(at)) {
        return None;
    }
    let source = sources.read(&raw.file)?;
    let document = source.document.as_ref()?;
    let key = source
        .offsets
        .range_to_bytes(start as usize..end as usize)?;
    if document.source_of(key).ok()?.exact {
        return None;
    }
    let mut segments = document.segments.iter();
    let segment = segments.find(|segment| {
        segment.original.is_some()
            && segment.generated.start < key.end
            && key.start < segment.generated.end
    })?;
    segment.original.map(|original| original.origin)
}

impl Declaration {
    fn is_original(&self) -> bool {
        self.name.original().is_some()
    }

    fn is_exact(&self) -> bool {
        self.name.original().is_some_and(|name| name.exact)
    }

    /// Whether both have their name at the same place of a file.
    fn is_named_at(&self, other: &Self) -> bool {
        let place = |of: &Self| of.name.original().map(|at| (at.path.clone(), at.range));
        place(self).is_some_and(|at| Some(at) == place(other))
    }

    fn exact_if(mut self, whole: bool) -> Self {
        if !whole {
            self.name = self.name.inexact();
        }
        self
    }
}

fn signature(
    raw: RawSignature,
    component: bool,
    sources: &Sources,
) -> Result<SelectedSignature, TypeHostError> {
    let own = raw.declaration.iter();
    let mut own = own
        .map(|declaration| declaration_of(declaration, sources))
        .next()
        .transpose()?;
    let named = declarations(&raw.named, sources)?;
    // What is called can have the signature of one of several declarations, and
    // under another name nothing says so: `const invoke = row.run`. Of two
    // functions with equal signatures the compiler itself keeps only one.
    own = own.map(|own| {
        let whole = matches!(&*named, [named] if named.is_exact() && named.is_named_at(&own));
        own.exact_if(whole)
    });
    if !component || own.as_ref().is_some_and(Declaration::is_original) {
        return Ok(SelectedSignature {
            text: Some(raw.text),
            declaration: own,
        });
    }
    // The signature is Verter's own, of the component as its importers see it.
    Ok(SelectedSignature {
        text: None,
        declaration: named.into_iter().next().or(own),
    })
}

/// `raw` as it was written, each once. Of several, none alone says what the name
/// is.
fn declarations(
    raw: &[RawDeclaration],
    sources: &Sources,
) -> Result<Vec<Declaration>, TypeHostError> {
    let mut found: Vec<Declaration> = Vec::new();
    for raw in raw {
        let declaration = declaration_of(raw, sources)?;
        // Generated code hands a name on in shorthand, which says where the
        // name comes from.
        let mapped = if declaration.is_original() || raw.value.is_empty() {
            vec![declaration]
        } else {
            declarations(&raw.value, sources)?
        };
        for declaration in mapped {
            if !found.contains(&declaration) {
                found.push(declaration);
            }
        }
    }
    let whole = found.len() < 2;
    Ok(found.into_iter().map(|one| one.exact_if(whole)).collect())
}

fn declaration_of(raw: &RawDeclaration, sources: &Sources) -> Result<Declaration, TypeHostError> {
    let unknown = || TypeHostError::Internal {
        message: format!("the compiler answered no range of `{}`: {raw:?}", raw.file),
    };
    let source = sources.read(&raw.file).ok_or_else(unknown)?;
    let bytes = |(start, end): (u32, u32)| {
        let range: Range<usize> = start as usize..end as usize;
        source.offsets.range_to_bytes(range).ok_or_else(unknown)
    };
    let whole = bytes(raw.range)?;
    let name = bytes(raw.name)?;
    let Some(document) = &source.document else {
        let path = sources.root.internal(&raw.file).ok_or_else(unknown)?;
        return Ok(Declaration {
            name: Location::at(&path, marked(&source, name), raw.exact),
            range: Some(marked(&source, whole)),
        });
    };
    // A module is what an import of the component names, and so is what the
    // document exports for it.
    let module = raw.range.0 == 0 && whole.end == source.text.len();
    if module || document.names_component(name) {
        let end = sources.original(&document.path).ok_or_else(unknown)?.len();
        return Ok(Declaration {
            name: Location::at(&document.path, ByteRange::new(0, 0), false),
            range: Some(ByteRange::new(0, end)),
        });
    }
    let Ok(mapped) = document.declaration_source_of(name) else {
        return Ok(Declaration {
            name: document.generated(name),
            range: None,
        });
    };
    Ok(Declaration {
        name: Location::at(&document.path, mapped.range, mapped.exact && raw.exact),
        range: document
            .declaration_source_of(whole)
            .ok()
            .map(|whole| whole.range),
    })
}

/// `range` of the source's text in the file with its byte order mark.
fn marked(source: &Source, range: ByteRange) -> ByteRange {
    ByteRange::new(range.start + source.mark, range.end + source.mark)
}
