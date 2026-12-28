//! What a syntax tree of the native compiler says about positions and names.
//! `classic.cjs` answers the same questions with the classic compiler's own
//! functions, and the two have to agree.

use std::ops::RangeInclusive;
use std::rc::Rc;

use verter_tsgo_api::node_table::{NodeId, NodeTable};
use verter_tsgo_api::TsgoApiResult;

use super::query::RawDeclaration;
use super::sources::Source;

/// The `SyntaxKind`s told apart here, as the engine numbers them.
mod kind {
    use std::ops::RangeInclusive;

    pub(super) const NUMERIC_LITERAL: u32 = 8;
    pub(super) const STRING_LITERAL: u32 = 10;
    pub(super) const JSX_TEXT: u32 = 11;
    /// From a number to a template without substitutions.
    pub(super) const LITERALS: RangeInclusive<u32> = 8..=14;
    /// `=`, `||=`, `&&=` and `??=`.
    pub(super) const ASSIGNMENTS: &[u32] = &[63, 75, 76, 77];
    pub(super) const IDENTIFIER: u32 = 79;
    pub(super) const PRIVATE_IDENTIFIER: u32 = 80;
    pub(super) const SUPER: u32 = 107;
    pub(super) const THIS: u32 = 109;
    /// `private`, `protected`, `public`, `readonly` and `override`.
    pub(super) const PROPERTY_MODIFIERS: &[u32] = &[122, 123, 124, 148, 164];
    pub(super) const STATIC: u32 = 125;
    pub(super) const ASTERISK: u32 = 41;
    /// `,` and `&&`, which leave no object of what is on their left.
    pub(super) const RIGHT_ONLY: &[u32] = &[27, 55];
    pub(super) const QUALIFIED_NAME: u32 = 168;
    pub(super) const COMPUTED_NAME: u32 = 169;
    pub(super) const PARAMETER: u32 = 171;
    pub(super) const PROPERTY: u32 = 174;
    pub(super) const METHOD: u32 = 176;
    pub(super) const GET_ACCESSOR: u32 = 179;
    pub(super) const SET_ACCESSOR: u32 = 180;
    pub(super) const TYPE_REFERENCE: u32 = 185;
    pub(super) const TYPE_LITERAL: u32 = 189;
    pub(super) const UNION_TYPE: u32 = 194;
    pub(super) const INTERSECTION_TYPE: u32 = 195;
    pub(super) const PARENTHESIZED_TYPE: u32 = 198;
    pub(super) const INDEXED_ACCESS_TYPE: u32 = 201;
    pub(super) const LITERAL_TYPE: u32 = 203;
    pub(super) const OBJECT_PATTERN: u32 = 208;
    pub(super) const ARRAY_PATTERN: u32 = 209;
    pub(super) const BINDING_ELEMENT: u32 = 210;
    pub(super) const ARRAY_LITERAL: u32 = 211;
    pub(super) const OBJECT_LITERAL: u32 = 212;
    pub(super) const PROPERTY_ACCESS: u32 = 213;
    pub(super) const ELEMENT_ACCESS: u32 = 214;
    pub(super) const CALL: u32 = 215;
    pub(super) const NEW: u32 = 216;
    pub(super) const TAGGED_TEMPLATE: u32 = 217;
    pub(super) const PARENTHESES: u32 = 219;
    pub(super) const FUNCTION_EXPRESSION: u32 = 220;
    pub(super) const ARROW_FUNCTION: u32 = 221;
    pub(super) const BINARY: u32 = 228;
    pub(super) const CONDITIONAL: u32 = 229;
    pub(super) const TEMPLATE: u32 = 230;
    pub(super) const YIELD: u32 = 231;
    pub(super) const SPREAD: u32 = 232;
    pub(super) const CLASS_EXPRESSION: u32 = 233;
    /// What has the value of one of its parts: a type assertion, parentheses,
    /// `await`, an operator, a condition, `as`, `!` and `satisfies`.
    pub(super) const TRANSPARENT: &[u32] =
        &[218, PARENTHESES, 225, BINARY, CONDITIONAL, 236, 237, 240];
    /// From an array literal to `satisfies`.
    pub(super) const EXPRESSIONS: RangeInclusive<u32> = 211..=240;
    pub(super) const BLOCK: u32 = 243;
    pub(super) const FOR_OF: u32 = 252;
    pub(super) const RETURN: u32 = 255;
    pub(super) const VARIABLE: u32 = 262;
    pub(super) const VARIABLES: u32 = 263;
    pub(super) const FUNCTION: u32 = 264;
    pub(super) const CLASS: u32 = 265;
    pub(super) const INTERFACE: u32 = 266;
    pub(super) const MODULE: u32 = 269;
    pub(super) const IMPORT_SPECIFIER: u32 = 278;
    pub(super) const EXPORT_ASSIGNMENT: u32 = 279;
    pub(super) const NAMESPACE_EXPORT: u32 = 282;
    pub(super) const EXPORT_SPECIFIER: u32 = 283;
    pub(super) const TEMPLATE_SPAN: u32 = 241;
    pub(super) const JSX_ELEMENT: u32 = 286;
    pub(super) const JSX_SELF_CLOSING: u32 = 287;
    pub(super) const JSX_OPENING: u32 = 288;
    pub(super) const JSX_ATTRIBUTE: u32 = 293;
    pub(super) const JSX_SPREAD_ATTRIBUTE: u32 = 295;
    pub(super) const JSX_EXPRESSION: u32 = 296;
    pub(super) const HERITAGE: u32 = 300;
    pub(super) const PROPERTY_ASSIGNMENT: u32 = 304;
    pub(super) const SHORTHAND_PROPERTY: u32 = 305;
    pub(super) const SPREAD_PROPERTY: u32 = 306;
    /// What an object literal has a key for.
    pub(super) const OBJECT_ELEMENTS: &[u32] = &[
        PROPERTY_ASSIGNMENT,
        SHORTHAND_PROPERTY,
        METHOD,
        GET_ACCESSOR,
        SET_ACCESSOR,
    ];
    pub(super) const SOURCE_FILE: u32 = 308;
    pub(super) const JSDOC: RangeInclusive<u32> = 309..=344;
    pub(super) const JSDOC_SIGNATURE: u32 = 319;
    /// What a class or an interface has: properties, methods, accessors.
    pub(super) const MEMBERS: RangeInclusive<u32> = 173..=180;
    /// Methods, constructors, accessors, signatures, function types,
    /// functions.
    pub(super) const FUNCTIONS: &[RangeInclusive<u32>] =
        &[175..=176, 178..=183, 186..=187, 220..=221, 264..=264];
    /// Statements and the declarations that stand among them.
    pub(super) const STATEMENTS: &[RangeInclusive<u32>] =
        &[243..=261, 264..=269, 273..=274, 279..=279];
}

/// The `NodeFlags` bit of what the engine makes a node of a comment for.
const REPARSED: u32 = 1 << 3;

/// The argument of a call that an object literal is a part of.
pub(super) struct Argument<'a> {
    pub(super) call: NodeId,
    /// All arguments of the call.
    pub(super) all: Vec<NodeId>,
    /// Unknown after a spread one, and in a JSX element and a tagged template.
    pub(super) index: Option<usize>,
    /// The way from the argument to the literal.
    pub(super) steps: Vec<Step<'a>>,
}

/// From a value to a part of it.
pub(super) enum Step<'a> {
    /// With its name, if that is written out.
    Property(Option<&'a str>),
    Element,
    /// What a function returns, once it is there.
    Result,
    /// What a generator yields or returns.
    Iterated,
    /// What a function takes at an index.
    Parameter(usize),
}

/// Where an object literal has its value taken from it.
pub(super) enum Taken {
    /// The expression that does so.
    By(NodeId),
    /// Something the compiler does not name asks for the value.
    Held,
}

/// What an argument says of the values it is given.
pub(super) enum Given {
    /// By its own type.
    Value(NodeId),
    /// By the type written for a parameter of a function.
    Parameter(NodeId),
}

/// A name that a type may have as well.
pub(super) enum Shared<'a> {
    /// The key of the element of an object literal with the handle `element`.
    Key { key: NodeId, element: String },
    /// That of a member.
    Member { name: &'a str, beside: Beside },
}

/// Where a member can have its name from, beside its own declaration.
pub(super) struct Beside {
    /// What stands for the types that the class or the interface it is in
    /// extends or implements, or for the other parts of the intersection.
    pub(super) types: Vec<NodeId>,
    /// The class or the interface, if other declarations of it can have the
    /// member.
    pub(super) declared: Option<NodeId>,
}

/// The syntax tree of one file of a program.
pub(super) struct Tree {
    file: String,
    table: NodeTable,
    source: Rc<Source>,
}

impl Tree {
    pub(super) fn new(file: String, bytes: Vec<u8>, source: Rc<Source>) -> TsgoApiResult<Self> {
        Ok(Self {
            file,
            table: NodeTable::new(bytes)?,
            source,
        })
    }

    /// The name requests have for `node`.
    pub(super) fn handle(&self, node: NodeId) -> String {
        self.table.handle(node, &self.file)
    }

    /// The innermost node holding the character at the UTF-16 offset
    /// `position`.
    pub(super) fn node_at(&self, position: u32) -> NodeId {
        let mut node = NodeId::ROOT;
        while let Some(child) = self.child_at(node, position) {
            node = child;
        }
        node
    }

    fn child_at(&self, node: NodeId, position: u32) -> Option<NodeId> {
        self.table.children(node).find_map(|child| {
            if self.table.is_list(child) {
                return self.child_at(child, position);
            }
            let written = !kind::JSDOC.contains(&self.table.kind(child))
                && self.table.flags(child) & REPARSED == 0;
            let holds = written
                && self.table.full_start(child) <= position
                && position < self.table.end(child)
                && self.start(child) <= position;
            holds.then_some(child)
        })
    }

    /// The UTF-16 offset of the first character of `node` itself.
    fn start(&self, node: NodeId) -> u32 {
        let full = self.table.full_start(node);
        // White space is part of the text between tags.
        if self.table.kind(node) == kind::JSX_TEXT {
            return full;
        }
        let start = self.source.offsets.to_byte(full as usize).and_then(|full| {
            let start = full + trivia(&self.source.text[full..]);
            u32::try_from(self.source.offsets.to_utf16(start)?).ok()
        });
        // A node the source is missing is empty, and stands before the space.
        start.unwrap_or(full).min(self.table.end(node)).max(full)
    }

    fn range(&self, node: NodeId) -> (u32, u32) {
        (self.start(node), self.table.end(node))
    }

    fn text(&self, node: NodeId) -> Option<&str> {
        let (start, end) = self.range(node);
        let range = self
            .source
            .offsets
            .range_to_bytes(start as usize..end as usize)?;
        Some(range.slice(&self.source.text))
    }

    /// Whether something can be said about the type of `node` itself.
    pub(super) fn is_named(&self, node: NodeId) -> bool {
        let found = self.table.kind(node);
        kind::LITERALS.contains(&found)
            || matches!(
                found,
                kind::IDENTIFIER
                    | kind::PRIVATE_IDENTIFIER
                    | kind::SUPER
                    | kind::THIS
                    | kind::TEMPLATE
            )
    }

    /// The object literal `node` names an element of, and the name.
    pub(super) fn key_of(&self, node: NodeId) -> Option<(NodeId, &str)> {
        let element = self.table.parent(node)?;
        let literal = self.table.parent(element)?;
        let fills = kind::OBJECT_ELEMENTS.contains(&self.table.kind(element))
            && self.table.kind(literal) == kind::OBJECT_LITERAL
            && self.name_of(element) == Some(node);
        if !fills {
            return None;
        }
        Some((literal, self.key_text(node)?))
    }

    /// What `node` names a member of, and the name.
    pub(super) fn member_of(&self, node: NodeId) -> Option<(NodeId, &str)> {
        let parent = self.table.parent(node)?;
        let first = |node| self.table.children(node).next();
        let owner = match self.table.kind(parent) {
            kind::PROPERTY_ACCESS | kind::ELEMENT_ACCESS | kind::QUALIFIED_NAME => first(parent),
            kind::BINDING_ELEMENT if self.table.part(parent, 1) == Some(node) => {
                self.table.parent(parent)
            }
            kind::LITERAL_TYPE => {
                let indexed = self.table.parent(parent)?;
                (self.table.kind(indexed) == kind::INDEXED_ACCESS_TYPE)
                    .then(|| first(indexed))
                    .flatten()
                    .filter(|owner| *owner != parent)
            }
            _ => None,
        };
        let owner = owner.filter(|owner| *owner != node)?;
        Some((owner, self.key_text(node)?))
    }

    /// The name of the property the key `node` stands for.
    fn key_text(&self, node: NodeId) -> Option<&str> {
        let text = self.text(node)?;
        match self.table.kind(node) {
            kind::IDENTIFIER => Some(text),
            // One with an escape in it matches no property.
            kind::STRING_LITERAL => text.get(1..text.len().checked_sub(1)?),
            _ => None,
        }
    }

    /// The argument that `literal` is, or is a part of, of a call that names no
    /// types itself.
    pub(super) fn argument_of(&self, literal: NodeId) -> Option<Argument<'_>> {
        let mut steps = Vec::new();
        let mut node = literal;
        let key = |element| self.name_of(element).and_then(|name| self.key_text(name));
        let call = loop {
            let parent = self.table.parent(node)?;
            match self.table.kind(parent) {
                found if kind::TRANSPARENT.contains(&found) => node = parent,
                kind::SPREAD_PROPERTY => node = self.table.parent(parent)?,
                kind::SPREAD => {
                    let list = self.table.parent(parent)?;
                    let array = self.table.kind(list) == kind::ARRAY_LITERAL;
                    node = if array { list } else { parent };
                }
                kind::PROPERTY_ASSIGNMENT => {
                    steps.push(Step::Property(key(parent)));
                    node = self.table.parent(parent)?;
                }
                kind::ARRAY_LITERAL => {
                    steps.push(Step::Element);
                    node = parent;
                }
                kind::ARROW_FUNCTION | kind::RETURN | kind::YIELD => {
                    node = self.function_at(parent)?;
                    let made = self.table.kind(node);
                    let mut parts = self.table.children(node);
                    if parts.any(|part| self.table.kind(part) == kind::ASTERISK) {
                        steps.push(Step::Iterated);
                    } else if made != kind::GET_ACCESSOR {
                        steps.push(Step::Result);
                    }
                    if matches!(made, kind::METHOD | kind::GET_ACCESSOR) {
                        steps.push(Step::Property(key(node)));
                        node = self.table.parent(node)?;
                        if self.table.kind(node) != kind::OBJECT_LITERAL {
                            return None;
                        }
                    }
                }
                kind::CALL | kind::NEW => break parent,
                _ => return self.element_or_tag_of(parent),
            }
        };
        steps.reverse();
        let lists = self.table.children(call);
        let mut lists = lists.filter(|part| self.table.is_list(*part));
        // Types stand before the arguments.
        let arguments: Vec<NodeId> = self.table.children(lists.next()?).collect();
        let index = arguments.iter().position(|part| *part == node)?;
        let spread = |part: &NodeId| self.table.kind(*part) == kind::SPREAD;
        Some(Argument {
            call,
            index: (!arguments[..=index].iter().any(spread)).then_some(index),
            steps,
            all: arguments,
        })
    }

    /// The parts of `node`, an argument or a part of one, that are values of
    /// their own, and the way to each from the value of `node`, if it is another
    /// one. None if `node` counts as a whole. `on_way` is whether `node` is
    /// looked at for a literal in it, and an operator is only taken apart then.
    pub(super) fn values_in(
        &self,
        node: NodeId,
        on_way: bool,
    ) -> Option<Vec<(NodeId, Option<Step<'_>>)>> {
        let made = self.table.kind(node);
        let expression = |node| self.table.children(node).next();
        let key = |element| self.name_of(element).and_then(|name| self.key_text(name));
        let same = |node: Option<NodeId>| node.map(|node| (node, None));
        let found = match made {
            kind::OBJECT_LITERAL => {
                let elements = self.parts_of(node);
                let value = |element| match self.table.kind(element) {
                    kind::SPREAD_PROPERTY => same(expression(element)),
                    kind::PROPERTY_ASSIGNMENT => {
                        let value = self.table.part(element, 4)?;
                        Some((value, Some(Step::Property(key(element)))))
                    }
                    _ => Some((element, Some(Step::Property(key(element))))),
                };
                elements.filter_map(value).collect()
            }
            kind::ARRAY_LITERAL => {
                let elements = self.parts_of(node);
                let value = |element| match self.table.kind(element) {
                    kind::SPREAD => same(expression(element)),
                    _ => Some((element, Some(Step::Element))),
                };
                elements.filter_map(value).collect()
            }
            kind::ARROW_FUNCTION => self.values_of_function(node, [1, 3, 5])?,
            kind::FUNCTION_EXPRESSION => self.values_of_function(node, [3, 5, 6])?,
            kind::METHOD => self.values_of_function(node, [4, 6, 7])?,
            kind::GET_ACCESSOR => {
                let returned = self.values_of_function(node, [2, 4, 5])?;
                let value = |(value, _)| (value, None);
                returned.into_iter().map(value).collect()
            }
            _ if !on_way || !kind::TRANSPARENT.contains(&made) => return None,
            kind::CONDITIONAL | kind::BINARY => {
                let mut parts = self.table.children(node);
                let sides: &[u32] = if made == kind::CONDITIONAL {
                    &[2, 4]
                } else if parts.any(|part| kind::RIGHT_ONLY.contains(&self.table.kind(part))) {
                    &[4]
                } else {
                    &[1, 4]
                };
                let side = |side: &u32| same(self.table.part(node, *side));
                sides.iter().filter_map(side).collect()
            }
            _ => {
                let mut parts = self.table.children(node);
                let value = parts.find(|part| any(&[kind::EXPRESSIONS], self.table.kind(*part)));
                same(value).into_iter().collect()
            }
        };
        Some(found)
    }

    /// What the function `node` takes, where that is written there, and what it
    /// returns. None if that is not all there is to its type. `parts` are where
    /// its own type parameters, the type of its result and its body stand.
    fn values_of_function(
        &self,
        node: NodeId,
        parts: [u32; 3],
    ) -> Option<Vec<(NodeId, Option<Step<'_>>)>> {
        let [types, result, body] = parts.map(|part| self.table.part(node, part));
        let parts = self.parts_of(node);
        let of_kind = |made| move |part: &NodeId| self.table.kind(*part) == made;
        let parameters: Vec<NodeId> = parts.filter(of_kind(kind::PARAMETER)).collect();
        let this = |part: &NodeId| {
            let name = self.name_of(*part).and_then(|name| self.text(name));
            name == Some("this")
        };
        if types.or(result).is_some()
            || self
                .table
                .children(node)
                .any(|part| of_kind(kind::ASTERISK)(&part))
            || parameters.iter().any(this)
        {
            return None;
        }
        // One without a type or a default is what the function is expected to take.
        let written = |part: NodeId| self.table.part(part, 4).or(self.table.part(part, 5));
        let taken = parameters.into_iter().enumerate();
        let taken = taken
            .filter(|(_, part)| written(*part).is_some())
            .map(|(index, part)| (part, Some(Step::Parameter(index))));
        let returned = self.returned_by(body).into_iter();
        Some(
            taken
                .chain(returned.map(|value| (value, Some(Step::Result))))
                .collect(),
        )
    }

    /// What is in the parentheses `node`, if it is some.
    pub(super) fn in_parentheses(&self, node: NodeId) -> Option<NodeId> {
        let found = self.table.kind(node) == kind::PARENTHESES;
        found.then(|| self.table.children(node).next()).flatten()
    }

    /// Whether `node` is an object literal.
    pub(super) fn is_object(&self, node: NodeId) -> bool {
        self.table.kind(node) == kind::OBJECT_LITERAL
    }

    /// Whether `node` is `around` or stands in it.
    pub(super) fn is_in(&self, node: NodeId, around: NodeId) -> bool {
        let mut node = Some(node);
        while node.is_some_and(|node| node != around) {
            node = node.and_then(|node| self.table.parent(node));
        }
        node.is_some()
    }

    /// What a function with this `body` returns, as it is written there.
    fn returned_by(&self, body: Option<NodeId>) -> Vec<NodeId> {
        let Some(body) = body else {
            return Vec::new();
        };
        if self.table.kind(body) != kind::BLOCK {
            return vec![body];
        }
        let mut found = Vec::new();
        let mut open = vec![body];
        while let Some(node) = open.pop() {
            match self.table.kind(node) {
                kind::RETURN => found.extend(self.table.children(node).next()),
                made if any(kind::FUNCTIONS, made) => {}
                _ => open.extend(self.parts_of(node)),
            }
        }
        found
    }

    /// The innermost function that `node` is or stands in.
    fn function_at(&self, mut node: NodeId) -> Option<NodeId> {
        while !any(kind::FUNCTIONS, self.table.kind(node)) {
            node = self.table.parent(node)?;
        }
        Some(node)
    }

    /// The innermost expression that has its value from a part of `node`, or
    /// from calling it, and not from all of it: `[node][0]`, `[...node]`,
    /// `(() => node)()`, `((it) => it)(node)`, a class with a `node` in it, a
    /// function where `node` is the default of a parameter.
    pub(super) fn taken_from(&self, mut node: NodeId) -> Option<Taken> {
        let mut taken = false;
        loop {
            let parent = self.table.parent(node)?;
            if self.is_held(node, parent) {
                return Some(Taken::Held);
            }
            taken |= match self.table.kind(parent) {
                // A name keeps what a statement has, unless the function returns
                // it.
                kind::BLOCK => return None,
                kind::RETURN | kind::YIELD => {
                    node = self.function_at(parent)?;
                    continue;
                }
                kind::PROPERTY_ACCESS | kind::ELEMENT_ACCESS | kind::TAGGED_TEMPLATE => {
                    self.table.part(parent, 0) == Some(node)
                }
                kind::CALL | kind::NEW => {
                    let callee = self.table.part(parent, 0)?;
                    callee == node || self.written_out(callee).is_some()
                }
                kind::CLASS_EXPRESSION | kind::SPREAD => true,
                _ => matches!(self.table.kind(node), kind::PARAMETER | kind::SPREAD),
            };
            node = parent;
            if taken && kind::EXPRESSIONS.contains(&self.table.kind(node)) {
                return Some(Taken::By(node));
            }
        }
    }

    /// Whether something beside `node`, a part of `parent`, says what it has to
    /// be, and the compiler expects nothing of it for that: the parameters that
    /// arguments are spread over, the variable a loop assigns to, what a class
    /// extends or implements, and the overloads of a function.
    fn is_held(&self, node: NodeId, parent: NodeId) -> bool {
        let around = self.table.kind(parent);
        match self.table.kind(node) {
            kind::SPREAD => around != kind::ARRAY_LITERAL,
            kind::PROPERTY | kind::GET_ACCESSOR
                if matches!(around, kind::CLASS | kind::CLASS_EXPRESSION) =>
            {
                self.has_heritage(parent)
            }
            kind::METHOD | kind::FUNCTION => {
                self.has_heritage(parent) || self.has_overloads(node, parent)
            }
            _ if around == kind::FOR_OF && self.table.part(parent, 2) == Some(node) => {
                let assigned = self.table.part(parent, 1);
                assigned.is_some_and(|assigned| self.table.kind(assigned) != kind::VARIABLES)
            }
            _ => false,
        }
    }

    /// Whether `node` is a class that extends or implements something.
    fn has_heritage(&self, node: NodeId) -> bool {
        self.parts_of(node)
            .any(|part| self.table.kind(part) == kind::HERITAGE)
    }

    /// Whether signatures without a body stand before the function `node`, a
    /// part of `parent`.
    fn has_overloads(&self, node: NodeId, parent: NodeId) -> bool {
        let before = self.parts_of(parent).take_while(|part| *part != node);
        let Some(before) = before.last() else {
            return false;
        };
        let name = |node| self.name_of(node).and_then(|name| self.text(name));
        self.table.kind(before) == self.table.kind(node)
            && self.child_of(before, &[kind::BLOCK]).is_none()
            && name(before) == name(node)
    }

    /// The parts of `node`, those of its lists among them.
    fn parts_of(&self, node: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.table.children(node).flat_map(|part| {
            let list = self.table.is_list(part);
            let own = (!list).then_some(part);
            let listed = list.then(|| self.table.children(part));
            own.into_iter().chain(listed.into_iter().flatten())
        })
    }

    /// What says something of the value that `node` is a member of, if `node`
    /// is a call of that member, as `need` does in `[value].forEach(need)`.
    pub(super) fn given_with(&self, node: NodeId) -> Vec<Given> {
        let callee = self.table.part(node, 0);
        if self.table.kind(node) != kind::CALL
            || callee.is_none_or(|callee| self.written_out(callee).is_some())
        {
            return Vec::new();
        }
        let lists = self.table.children(node);
        // Types stand before the arguments.
        let arguments = lists.filter(|part| self.table.is_list(*part)).last();
        let arguments = arguments.map(|list| self.table.children(list));
        let mut given = Vec::new();
        for argument in arguments.into_iter().flatten() {
            if let Some(function) = self.written_out(argument) {
                let parameters = self.parts_of(function).filter(|part| {
                    let kind = self.table.kind(*part);
                    kind == kind::PARAMETER && self.table.part(*part, 4).is_some()
                });
                given.extend(parameters.map(Given::Parameter));
            } else if self.table.kind(argument) == kind::SPREAD {
                given.extend(self.table.children(argument).next().map(Given::Value));
            } else {
                given.push(Given::Value(argument));
            }
        }
        given
    }

    /// The function that `callee` is, if it is written out there.
    fn written_out(&self, mut callee: NodeId) -> Option<NodeId> {
        while self.table.kind(callee) == kind::PARENTHESES {
            callee = self.table.children(callee).next()?;
        }
        matches!(
            self.table.kind(callee),
            kind::ARROW_FUNCTION | kind::FUNCTION_EXPRESSION
        )
        .then_some(callee)
    }

    /// The JSX element or the tagged template that `node` holds a value for.
    fn element_or_tag_of(&self, node: NodeId) -> Option<Argument<'_>> {
        let parent = self.table.parent(node)?;
        let above = |node| self.table.parent(node);
        let call = match (self.table.kind(node), self.table.kind(parent)) {
            (kind::TEMPLATE_SPAN, _) => {
                above(parent).filter(|tag| self.table.kind(*tag) == kind::TAGGED_TEMPLATE)
            }
            (kind::JSX_EXPRESSION, kind::JSX_ELEMENT) => {
                let mut parts = self.table.children(parent);
                parts.find(|part| self.table.kind(*part) == kind::JSX_OPENING)
            }
            // Between an attribute and the element stand all attributes.
            (kind::JSX_EXPRESSION, kind::JSX_ATTRIBUTE) => above(parent).and_then(above),
            (kind::JSX_SPREAD_ATTRIBUTE, _) => above(parent),
            _ => None,
        }?;
        // Only types make a list in one.
        let typed = self
            .table
            .children(call)
            .any(|part| self.table.is_list(part));
        (!typed).then_some(Argument {
            call,
            all: Vec::new(),
            index: None,
            steps: Vec::new(),
        })
    }

    /// Whether `declared` is what an object literal in `node` has a key for.
    pub(super) fn has_element(&self, node: NodeId, declared: &Handle<'_>) -> bool {
        let part = self.table.node(declared.index);
        declared.file == self.file
            && kind::OBJECT_ELEMENTS.contains(&declared.kind)
            && part.is_some_and(|part| self.is_in(part, node))
    }

    /// The name of the declaration at `index`, if it is one that could be its
    /// own.
    pub(super) fn own_name_at(&self, index: u32) -> Option<NodeId> {
        let name = self.name_of(self.table.node(index)?)?;
        self.is_own_name(name).then_some(name)
    }

    /// The name of the declaration at `index`, if a type may have it as well.
    pub(super) fn shared_at(&self, index: u32) -> Option<Shared<'_>> {
        let declared = self.table.node(index)?;
        let key = self.name_of(declared)?;
        if self.key_of(key).is_some() {
            let element = self.handle(self.table.parent(key)?);
            return Some(Shared::Key { key, element });
        }
        let name = self.key_text(key)?;
        let beside = self.beside(declared)?;
        Some(Shared::Member { name, beside })
    }

    /// Where `member` may have its name from: for a static one only the class
    /// that is extended.
    fn beside(&self, member: NodeId) -> Option<Beside> {
        let around = self.table.parent(member)?;
        if !kind::MEMBERS.contains(&self.table.kind(member)) {
            return None;
        }
        match self.table.kind(around) {
            kind::CLASS | kind::CLASS_EXPRESSION | kind::INTERFACE => {}
            kind::TYPE_LITERAL => {
                let types = self.parts_beside(around);
                let declared = None;
                return Some(Beside { types, declared });
            }
            _ => return None,
        }
        let is_static = self
            .parts_of(member)
            .any(|part| self.table.kind(part) == kind::STATIC);
        let clauses = self
            .parts_of(around)
            .filter(|part| self.table.kind(*part) == kind::HERITAGE);
        let types = if is_static {
            clauses
                .filter(|clause| {
                    let text = self.text(*clause);
                    text.is_some_and(|text| text.starts_with("extends"))
                })
                .flat_map(|clause| self.parts_of(clause))
                .filter_map(|extended| self.table.children(extended).next())
                .collect()
        } else {
            clauses.flat_map(|clause| self.parts_of(clause)).collect()
        };
        let declared = (!is_static).then_some(around);
        Some(Beside { types, declared })
    }

    /// The other parts of the intersections that the type `node` is a part of,
    /// or a choice of one, or what one is made from as in
    /// `Readonly<{ part: 1 }>`.
    fn parts_beside(&self, mut node: NodeId) -> Vec<NodeId> {
        let mut beside = Vec::new();
        while let Some(parent) = self.table.parent(node) {
            match self.table.kind(parent) {
                kind::INTERSECTION_TYPE => {
                    beside.extend(self.parts_of(parent).filter(|part| *part != node));
                }
                kind::UNION_TYPE | kind::PARENTHESIZED_TYPE | kind::TYPE_REFERENCE => {}
                _ => break,
            }
            node = parent;
        }
        beside
    }

    /// The innermost call whose callee is or ends in `node`. A component's tag
    /// stands deeper, inside the callee of the `new` that checks its props.
    pub(super) fn call_of(&self, mut node: NodeId, component: bool) -> Option<NodeId> {
        while let Some(call) = self.table.parent(node) {
            let found = self.table.kind(call);
            let callee = matches!(
                found,
                kind::CALL
                    | kind::NEW
                    | kind::TAGGED_TEMPLATE
                    | kind::JSX_SELF_CLOSING
                    | kind::JSX_OPENING
            )
            .then(|| self.table.part(call, 0))
            .flatten();
            if component {
                if callee == Some(node) && found == kind::NEW {
                    return Some(call);
                }
            } else if callee.is_some() {
                return (callee == Some(node)).then_some(call);
            }
            if any(kind::FUNCTIONS, found) || any(kind::STATEMENTS, found) {
                return None;
            }
            node = call;
        }
        None
    }

    /// The declaration at `index` of the tree.
    pub(super) fn describe(&self, index: u32) -> Option<RawDeclaration> {
        let node = self.table.node(index)?;
        let end = self.table.end(node);
        let (range, name, exact) = if self.table.kind(node) == kind::SOURCE_FILE {
            ((0, end), (0, 0), false)
        } else {
            let name = self.name_of(node);
            let exact = name.is_some_and(|name| self.is_own_name(name));
            (self.range(node), self.range(name.unwrap_or(node)), exact)
        };
        Some(RawDeclaration {
            file: self.file.clone(),
            range,
            name,
            exact,
            value: Vec::new(),
        })
    }

    /// Whether `name` is an identifier that names one declaration and nothing
    /// else.
    ///
    /// What it names is what it is a part of: a function without a name of its
    /// own is called by the name it is assigned to.
    fn is_own_name(&self, name: NodeId) -> bool {
        let Some(node) = self.table.parent(name) else {
            return false;
        };
        let identifier = matches!(
            self.table.kind(name),
            kind::IDENTIFIER | kind::PRIVATE_IDENTIFIER
        );
        identifier
            && !self.is_given_name(name, node)
            && match self.table.kind(node) {
                // `{ title }` names a property as well, `{ ...rest }` and
                // `[first]` do not.
                kind::BINDING_ELEMENT => {
                    self.table.part(node, 0).is_some()
                        || self.table.part(node, 1).is_some()
                        || self
                            .table
                            .parent(node)
                            .is_some_and(|parent| self.table.kind(parent) == kind::ARRAY_PATTERN)
                }
                kind::IMPORT_SPECIFIER | kind::EXPORT_SPECIFIER => {
                    self.table.children(node).nth(1).is_some()
                }
                // `constructor(readonly title)` declares a property as well.
                kind::PARAMETER => !self
                    .table
                    .children(node)
                    .filter(|part| self.table.is_list(*part))
                    .any(|modifiers| self.child_of(modifiers, kind::PROPERTY_MODIFIERS).is_some()),
                kind::SHORTHAND_PROPERTY | kind::EXPORT_ASSIGNMENT => false,
                _ => true,
            }
    }

    /// Whether `name`, a part of `node`, is one that the language gives and
    /// nobody can change.
    fn is_given_name(&self, name: NodeId, node: NodeId) -> bool {
        let found = self.table.kind(node);
        match self.text(name) {
            Some("this") => found == kind::PARAMETER,
            Some("global") => found == kind::MODULE,
            Some("default") => matches!(
                found,
                kind::EXPORT_SPECIFIER | kind::NAMESPACE_EXPORT | kind::PROPERTY_ACCESS
            ),
            Some("prototype" | "__esModule") => found == kind::PROPERTY_ACCESS,
            Some("__proto__") => found == kind::PROPERTY_ASSIGNMENT,
            // Both names of `module.exports`.
            Some("module" | "exports") => {
                let object = self.table.part(node, 0);
                let member = self.table.children(node).last();
                found == kind::PROPERTY_ACCESS
                    && object.and_then(|object| self.text(object)) == Some("module")
                    && member.and_then(|member| self.text(member)) == Some("exports")
            }
            _ => false,
        }
    }

    /// The name the declaration `node` declares.
    fn name_of(&self, node: NodeId) -> Option<NodeId> {
        let last = |node| self.table.children(node).last();
        match self.table.kind(node) {
            kind::ARROW_FUNCTION => self.assigned_name(node),
            kind::FUNCTION_EXPRESSION | kind::CLASS_EXPRESSION => self
                .child_of(node, &[kind::IDENTIFIER])
                .or_else(|| self.assigned_name(node)),
            kind::BINDING_ELEMENT => self.table.part(node, 2),
            kind::IMPORT_SPECIFIER | kind::EXPORT_SPECIFIER | kind::PROPERTY_ACCESS => last(node),
            kind::ELEMENT_ACCESS => {
                let key = last(node)?;
                let literal = matches!(
                    self.table.kind(key),
                    kind::STRING_LITERAL | kind::NUMERIC_LITERAL
                );
                Some(if literal { key } else { node })
            }
            kind::EXPORT_ASSIGNMENT => self.child_of(node, &[kind::IDENTIFIER]),
            kind::BINARY => {
                let target = self.table.part(node, 1)?;
                match self.table.kind(target) {
                    kind::IDENTIFIER => Some(target),
                    kind::PROPERTY_ACCESS | kind::ELEMENT_ACCESS => self.name_of(target),
                    _ => None,
                }
            }
            _ => self.child_of(
                node,
                &[
                    kind::IDENTIFIER,
                    kind::PRIVATE_IDENTIFIER,
                    kind::STRING_LITERAL,
                    kind::NUMERIC_LITERAL,
                    kind::COMPUTED_NAME,
                    kind::OBJECT_PATTERN,
                    kind::ARRAY_PATTERN,
                ],
            ),
        }
    }

    /// The name of what the function or class `node` is the value of.
    fn assigned_name(&self, node: NodeId) -> Option<NodeId> {
        let parent = self.table.parent(node)?;
        let named = match self.table.kind(parent) {
            kind::PROPERTY_ASSIGNMENT | kind::BINDING_ELEMENT => true,
            kind::VARIABLE => self.child_of(parent, &[kind::IDENTIFIER]).is_some(),
            // `ready` in `ready && function () {}` is no name of the function.
            kind::BINARY => self
                .table
                .part(parent, 3)
                .is_some_and(|operator| kind::ASSIGNMENTS.contains(&self.table.kind(operator))),
            _ => false,
        };
        named.then(|| self.name_of(parent)).flatten()
    }

    /// The first part of `node` itself that is of one of `kinds`.
    fn child_of(&self, node: NodeId, kinds: &[u32]) -> Option<NodeId> {
        self.table
            .children(node)
            .find(|child| kinds.contains(&self.table.kind(*child)))
    }
}

fn any(ranges: &[RangeInclusive<u32>], kind: u32) -> bool {
    ranges.iter().any(|range| range.contains(&kind))
}

/// A handle of the engine in its parts.
pub(super) struct Handle<'a> {
    pub(super) index: u32,
    kind: u32,
    pub(super) file: &'a str,
}

impl<'a> Handle<'a> {
    pub(super) fn parse(handle: &'a str) -> Option<Self> {
        let mut parts = handle.splitn(3, '.');
        Some(Self {
            index: parts.next()?.parse().ok()?,
            kind: parts.next()?.parse().ok()?,
            file: parts.next()?,
        })
    }

    /// Whether this is `{ name }` in an object.
    pub(super) fn is_shorthand(&self) -> bool {
        self.kind == kind::SHORTHAND_PROPERTY
    }

    /// Whether this is a class or an interface.
    pub(super) fn is_type_with_members(&self) -> bool {
        matches!(
            self.kind,
            kind::CLASS | kind::CLASS_EXPRESSION | kind::INTERFACE
        )
    }

    /// Whether this is a signature written in a comment.
    pub(super) fn is_comment(&self) -> bool {
        self.kind == kind::JSDOC_SIGNATURE
    }
}

/// The length of the white space and the comments `text` starts with.
fn trivia(text: &str) -> usize {
    let mut rest = text;
    loop {
        rest = rest.trim_start_matches(|character: char| {
            character.is_whitespace() || matches!(character, '\u{feff}' | '\u{200b}' | '\u{180e}')
        });
        let first = rest.len() == text.len();
        let length = if rest.starts_with("//") || (first && rest.starts_with("#!")) {
            rest.find(['\n', '\r', '\u{2028}', '\u{2029}'])
        } else if let Some(comment) = rest.strip_prefix("/*") {
            comment.find("*/").map(|end| end + 4)
        } else {
            return text.len() - rest.len();
        };
        rest = &rest[length.unwrap_or(rest.len())..];
    }
}

#[cfg(test)]
mod tests {
    use super::trivia;

    #[test]
    fn space_and_comments_come_before_a_token() {
        for (text, token) in [
            ("a", "a"),
            (" \r\n\t\u{a0}\u{feff}a b", "a b"),
            ("// é\n/* 🎉 * / */ /**/a // b", "a // b"),
            ("#!/usr/bin/env node\na", "a"),
            (" #!a", "#!a"),
            ("/a/", "/a/"),
            ("/* a", ""),
            ("// a", ""),
        ] {
            assert_eq!(&text[trivia(text)..], token, "{text:?}");
        }
    }
}
