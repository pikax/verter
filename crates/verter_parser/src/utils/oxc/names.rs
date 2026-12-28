//! The names a piece of script holds, each where it is written.
//!
//! Whoever replaces the bytes of a name has to know that they are that name
//! and nothing else. Only the parser can tell: the `total` of
//! `row['billing.total']` looks like a name and is part of a longer string.
//! So this collects what the syntax tree calls a name, and whatever is not
//! among them is not one.
//!
//! Neither is a name that something else decides: one that the language gives,
//! the key of an object that a type may ask for, and a member that another
//! type may declare as well. No type is known here, so a key counts only where
//! the syntax shows that nothing asks for it: in an object that a variable
//! without a type is made with, and in a class or an interface that neither
//! extends nor implements anything and is declared once. The members of a type
//! literal count outside of an intersection. A type that another one of the
//! same scripts is made of keeps the members that the other does not declare.

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    AccessorProperty, ArrowFunctionExpression, AssignmentTargetPropertyIdentifier,
    BindingIdentifier, BindingPattern, BindingProperty, CallExpression, Class, ClassHeritage,
    ComputedMemberExpression, Declaration, Decorator, ExportDeclaration, ExportDefaultDeclaration,
    ExportDefaultDeclarationKind, ExportSpecifier, Expression, FormalParameters, Function,
    FunctionBody, IdentifierName, IdentifierReference, ImportAttribute, ImportSpecifier,
    JSXIdentifier, JSXNamespacedName, LabelIdentifier, MethodDefinition, MethodDefinitionKind,
    ObjectProperty, PrivateIdentifier, Program, PropertyDefinition, PropertyKey, StaticBlock,
    StaticMemberExpression, StringLiteral, TSCallSignatureDeclaration, TSClassImplements,
    TSConditionalType, TSConstructSignatureDeclaration, TSConstructorType,
    TSExternalModuleDeclaration, TSFunctionType, TSGlobalDeclaration, TSIndexSignature,
    TSIndexedAccessType, TSInterfaceDeclaration, TSInterfaceHeritage, TSIntersectionType,
    TSMappedType, TSMethodSignature, TSMethodSignatureKind, TSPropertySignature, TSQualifiedName,
    TSTupleType, TSType, TSTypeAliasDeclaration, TSTypeAnnotation, TSTypeLiteral, TSTypeName,
    TSTypeOperator, TSTypeOperatorOperator, TSTypeParameter, TSTypeParameterDeclaration,
    TSTypeParameterInstantiation, TSTypeReference, TSUnionType, TemplateLiteral,
    VariableDeclaration, VariableDeclarationKind,
};
use oxc_ast_visit::{walk, Visit};
use oxc_span::{GetSpan, SourceType};
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::{FxHashMap, FxHashSet};
use verter_span::Span;

use super::vue::parse_generic;
use crate::oxc_parse::{leased_program_walk, leased_span_walk, with_program_stack, Parser};

/// The names of one text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Names {
    /// Each stands for one thing. A string or an attribute that is one name
    /// counts, without its quotes.
    pub single: Vec<Span>,
    /// Each is not only what stands there: `{ title }` names a property and a
    /// variable, `import { title }` the export of a module and the binding
    /// for it, `constructor(readonly title)` a parameter and a property, and a
    /// member may be one that another declaration has as well.
    pub shared: Vec<Span>,
}

impl Names {
    /// The same names in source order, those that turned out to be shared no
    /// longer among the others.
    #[must_use]
    pub fn sorted(mut self) -> Self {
        for spans in [&mut self.single, &mut self.shared] {
            spans.sort_unstable_by_key(|span| (span.start, span.end));
            spans.dedup();
        }
        let shared = &self.shared;
        self.single.retain(|name| {
            shared
                .binary_search_by_key(&(name.start, name.end), |span| (span.start, span.end))
                .is_err()
        });
        self
    }
}

/// Whether `text` is made as a name is, with `-` and `:` only between others.
#[must_use]
pub fn is_name(text: &str) -> bool {
    let in_identifier = |c: char| {
        c.is_ascii_alphanumeric() || matches!(c, '_' | '$') || (!c.is_ascii() && !c.is_whitespace())
    };
    text.starts_with(in_identifier)
        && text.ends_with(in_identifier)
        && text
            .chars()
            .all(|c| in_identifier(c) || matches!(c, '-' | ':'))
}

/// Whether a member called `name` is one that the language gives.
#[must_use]
pub fn is_given_member(name: &str) -> bool {
    matches!(
        name,
        "constructor" | "default" | "prototype" | "__esModule" | "__proto__"
    )
}

/// The names of the scripts of `source`, which are one module: each where it
/// stands and whether it may hold JSX. With them go the names of the type
/// parameters at `generics`, written without their angle brackets. Where one
/// does not parse, those of the part that does.
#[must_use]
pub fn names_of_scripts(source: &str, scripts: &[(Span, bool)], generics: Option<Span>) -> Names {
    let mut names = Names::default();
    let mut declared = Declared::default();
    for &(span, jsx) in scripts {
        let Some(text) = source.get(span.start as usize..span.end as usize) else {
            continue;
        };
        let source_type = if jsx {
            SourceType::tsx()
        } else {
            SourceType::ts()
        };
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, text, source_type).parse();
        let program = &parsed.program;
        let mut visitor = NameVisitor::of_program(source, span.start, program);
        visitor.declared = declared;
        let walked = leased_program_walk(program, || visitor.visit_program(program));
        // A walk refused its stack tells nothing, not even what else the
        // others declare.
        if walked.is_err() {
            return Names::default();
        }
        declared = visitor.declared;
        names.single.append(&mut visitor.names.single);
        names.shared.append(&mut visitor.names.shared);
    }
    let mut visitor = NameVisitor::new(source, 0, 0);
    visitor.declared = declared;
    if let Some(span) = generics {
        visitor.collect_generics(span);
    }
    names.single.append(&mut visitor.names.single);
    names.shared.append(&mut visitor.names.shared);
    names.shared.extend(visitor.declared.repeated());
    names.sorted()
}

/// The names of `program` that are not only what stands there (see
/// [`Names::shared`]), in source order. `source` is the text it was parsed
/// from.
#[must_use]
pub fn shared_names(program: &Program<'_>, source: &str) -> Vec<Span> {
    let mut visitor = NameVisitor::of_program(source, 0, program);
    with_program_stack(program, || visitor.visit_program(program));
    let mut names = visitor.names;
    names.shared.extend(visitor.declared.repeated());
    names.sorted().shared
}

/// What the types of a module are made of.
#[derive(Default)]
struct Declared<'s> {
    /// The types, and the places in them.
    places: Vec<Place<'s>>,
    /// The place that a step from another one leads to.
    steps: FxHashMap<(usize, Step<'s>), usize>,
    named: Vec<Named<'s>>,
}

/// All that is declared for one place, such as that of `data` in
/// `{ data: Row } | { data: { id: 1 } }`.
#[derive(Default)]
struct Place<'s> {
    /// The written names of the member it is.
    names: Vec<Span>,
    /// What stands for a type there.
    made_of: Vec<Part<'s>>,
    /// The places inside of it.
    inside: Vec<(Step<'s>, usize)>,
}

/// What stands for a type, as `Row`, `Partial<Row>` or `mixed(Base)` do.
#[derive(Default)]
struct Part<'s> {
    /// The names it is called by, of which there are two in `rows.Row`.
    names: Vec<Name<'s>>,
    /// The places of what it is given.
    arguments: Vec<usize>,
}

#[derive(Clone, Copy)]
enum Name<'s> {
    Written(&'s str),
    /// What is known to be at a place, as a type parameter in its scope.
    At(usize),
}

/// How a place is reached from the one around it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Step<'s> {
    Member(&'s str),
    Element(usize),
    Parameter(usize),
    Rest,
    Index,
    Call,
    New,
    /// To what the type of that name is given.
    Argument(&'s str, usize),
}

/// A name that stands for the type at a place: that of a declaration, or of a
/// variable that a class can be in.
struct Named<'s> {
    name: Option<&'s str>,
    at: usize,
    /// The places of its type parameters.
    parameters: Vec<usize>,
    /// Whether it is a class or an interface, which is one type with others of
    /// its name.
    merging: bool,
    /// Whether it is the default export, which is one type as well.
    by_default: bool,
    /// Whether it is a variable, which is no type of its own.
    variable: bool,
}

/// How much is still looked at.
struct Work(usize);

impl Work {
    /// `None` once it is too much.
    fn spend(&mut self, steps: usize) -> Option<()> {
        self.0 = self.0.checked_sub(steps)?;
        Some(())
    }
}

impl<'s> Declared<'s> {
    fn place(&mut self) -> usize {
        self.places.push(Place::default());
        self.places.len() - 1
    }

    /// The place that `step` leads to from the one at `from`.
    fn step(&mut self, from: usize, step: Step<'s>) -> usize {
        if let Some(&at) = self.steps.get(&(from, step)) {
            return at;
        }
        let at = self.place();
        self.steps.insert((from, step), at);
        self.places[from].inside.push((step, at));
        at
    }

    /// The names of the members that are, or may be, declared more than once: by
    /// one type or by two of those that one is made of. Scopes are not told
    /// apart, but for type parameters. Where names are used again so often that
    /// this is too much to look at, those of all members.
    fn repeated(&self) -> Vec<Span> {
        let mut work = Work(250_000 + 16 * self.places.len());
        let mut found = Vec::new();
        if self.find_repeated(&mut work, &mut found).is_none() {
            found.clear();
            found.extend(self.places.iter().flat_map(|place| &place.names));
        }
        found
    }

    fn find_repeated(&self, work: &mut Work, found: &mut Vec<Span>) -> Option<()> {
        let mut named = ByName::default();
        let mut merging: FxHashMap<Option<&str>, Vec<usize>> = FxHashMap::default();
        for it in &self.named {
            if let Some(name) = it.name {
                named.places.entry(name).or_default().push(it.at);
                if !it.parameters.is_empty() {
                    named.generic.entry(name).or_default().push(it);
                }
                if it.merging {
                    merging.entry(Some(name)).or_default().push(it.at);
                }
            }
            if it.by_default {
                merging.entry(None).or_default().push(it.at);
            }
        }

        let mut compared = FxHashSet::default();
        let mut compare = |types: Vec<usize>, found: &mut Vec<Span>| {
            let mut types = self.made_of(types, &named, work)?;
            types.retain(|&at| {
                let place = &self.places[at];
                !place.inside.is_empty() || place.made_of.iter().any(|of| !of.arguments.is_empty())
            });
            types.sort_unstable();
            if compared.insert(types.clone()) {
                self.compare(types, work, found)?;
            }
            Some(())
        };
        for declarations in merging.into_values().filter(|them| them.len() > 1) {
            let mut next = declarations.clone();
            while let Some(at) = next.pop() {
                found.extend(&self.places[at].names);
                next.extend(self.places[at].inside.iter().map(|&(_, at)| at));
            }
            compare(declarations, found)?;
        }
        let variables = self.named.iter().filter(|it| it.variable);
        let variables: FxHashSet<_> = variables.map(|it| it.at).collect();
        for (at, place) in self.places.iter().enumerate() {
            if place.names.len() > 1 {
                found.extend(&place.names);
            }
            let is_made = match place.made_of.as_slice() {
                [] => false,
                // It is the same type by another name, unless one that is
                // declared here makes more of what it is given.
                [of] if place.inside.is_empty() => {
                    !of.arguments.is_empty()
                        && of.names.iter().any(|name| match name {
                            Name::Written(name) => named.generic.contains_key(name),
                            Name::At(_) => false,
                        })
                }
                _ => true,
            };
            if is_made && !variables.contains(&at) {
                compare(vec![at], found)?;
            }
        }
        Some(())
    }

    /// The places of all that the types at `types` are made of, with those.
    fn made_of(
        &self,
        mut types: Vec<usize>,
        named: &ByName<'_, 's>,
        work: &mut Work,
    ) -> Option<Vec<usize>> {
        let mut seen: FxHashSet<_> = types.iter().copied().collect();
        let mut followed = FxHashSet::default();
        // What the type parameters stand for that were given something.
        let mut given: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
        let mut next = 0;
        while let Some(&at) = types.get(next) {
            next += 1;
            let mut parts = given.get(&at).cloned().unwrap_or_default();
            for of in &self.places[at].made_of {
                let mut takes = false;
                for name in &of.names {
                    let name = match name {
                        Name::At(at) => {
                            parts.push(*at);
                            continue;
                        }
                        Name::Written(name) => *name,
                    };
                    if followed.insert(name) {
                        parts.extend(named.places.get(name).into_iter().flatten());
                    }
                    if of.arguments.is_empty() {
                        continue;
                    }
                    for generic in named.generic.get(name).into_iter().flatten() {
                        takes = true;
                        work.spend(generic.parameters.len())?;
                        for (&parameter, &argument) in generic.parameters.iter().zip(&of.arguments)
                        {
                            given.entry(parameter).or_default().push(argument);
                            if seen.contains(&parameter) {
                                parts.push(argument);
                            }
                        }
                    }
                }
                // Nobody knows what becomes of it otherwise.
                if !takes {
                    parts.extend(&of.arguments);
                }
                work.spend(of.names.len())?;
            }
            work.spend(1 + parts.len())?;
            types.extend(parts.into_iter().filter(|at| seen.insert(*at)));
        }
        Some(types)
    }

    /// Add the names of what two of the places `types` have inside of them, or
    /// in what one and the same type is given there.
    fn compare(&self, types: Vec<usize>, work: &mut Work, found: &mut Vec<Span>) -> Option<()> {
        let mut next = vec![types];
        while let Some(mut places) = next.pop() {
            if places.len() < 2 {
                continue;
            }
            let mut inside: FxHashMap<_, Vec<usize>> = FxHashMap::default();
            let mut seen: FxHashSet<_> = places.iter().copied().collect();
            let mut looked_at = 0;
            while let Some(&at) = places.get(looked_at) {
                looked_at += 1;
                let place = &self.places[at];
                work.spend(1 + place.inside.len() + place.made_of.len())?;
                for &(step, at) in &place.inside {
                    inside.entry(step).or_default().push(at);
                }
                for of in &place.made_of {
                    let Some(Name::Written(name)) = of.names.first() else {
                        continue;
                    };
                    work.spend(of.arguments.len())?;
                    for (index, &at) in of.arguments.iter().enumerate() {
                        let step = match (*name, index) {
                            (name, 0) if has_members_of_argument(name) => {
                                if seen.insert(at) {
                                    places.push(at);
                                }
                                continue;
                            }
                            ("Record", 1) => Step::Index,
                            (name, _) => Step::Argument(name, index),
                        };
                        inside.entry(step).or_default().push(at);
                    }
                }
            }
            for places in inside.into_values().filter(|places| places.len() > 1) {
                for at in &places {
                    work.spend(self.places[*at].names.len())?;
                    found.extend(&self.places[*at].names);
                }
                next.push(places);
            }
        }
        Some(())
    }
}

/// Whether the type of that name which the language gives has the members of
/// what it is given first. A list counts as what is in it, as `Row[]` does.
fn has_members_of_argument(name: &str) -> bool {
    matches!(
        name,
        "Array"
            | "ReadonlyArray"
            | "Partial"
            | "Required"
            | "Readonly"
            | "NonNullable"
            | "Pick"
            | "Omit"
    )
}

/// What is declared by each name.
#[derive(Default)]
struct ByName<'d, 's> {
    places: FxHashMap<&'s str, Vec<usize>>,
    /// Those that have type parameters.
    generic: FxHashMap<&'s str, Vec<&'d Named<'s>>>,
}

/// Collects the names of the syntax it visits, in the order of the visit.
pub struct NameVisitor<'s> {
    source: &'s str,
    /// Added to a span to make it point into `source`.
    offset: u32,
    /// The same for the inside of a type annotation, which some retained
    /// trees leave relative to their own parse.
    annotation_offset: u32,
    /// `None` for a piece of a script: any comment may give a type there, and
    /// what else the script declares is not known.
    typing_comments: Option<TypingComments<'s>>,
    /// Where the `export` before the declaration that comes next starts.
    exported: Option<u32>,
    /// Whether the declaration that comes next is the default export.
    by_default: bool,
    /// Whether nothing asks for the keys of an object that comes next.
    unasked: bool,
    /// Whether another type may declare the members that come next. Those that
    /// [`Declared`] knows of are not meant.
    others: bool,
    /// Whether what comes next is declared for everyone or for another module,
    /// either of which has declarations elsewhere.
    augmenting: bool,
    /// The place of what comes next in the type around it.
    at: Option<usize>,
    /// Whether what comes next goes with the last of [`Place::made_of`].
    together: bool,
    /// Whether what comes next are the keys of a mapped type, which has the
    /// members of what they are of.
    keys: bool,
    /// The type parameters in scope, and their places.
    parameters: Vec<(&'s str, usize)>,
    declared: Declared<'s>,
    pub names: Names,
}

impl<'s> NameVisitor<'s> {
    #[must_use]
    pub fn new(source: &'s str, offset: u32, annotation_offset: u32) -> Self {
        Self {
            source,
            offset,
            annotation_offset,
            typing_comments: None,
            exported: None,
            by_default: false,
            unasked: false,
            others: false,
            augmenting: false,
            at: None,
            together: false,
            keys: false,
            parameters: Vec::new(),
            declared: Declared::default(),
            names: Names::default(),
        }
    }

    /// For all of `program`, which starts at `offset` of `source`.
    fn of_program(source: &'s str, offset: u32, program: &Program<'_>) -> Self {
        Self {
            typing_comments: Some(TypingComments::of(program, source, offset)),
            ..Self::new(source, offset, offset)
        }
    }

    fn absolute(&self, span: oxc_span::Span) -> Span {
        Span::new(span.start + self.offset, span.end + self.offset)
    }

    /// Add the name at `span`, unless it is spelled otherwise there, as with
    /// an escape.
    fn add(&mut self, span: oxc_span::Span, name: &str) {
        let span = self.absolute(span);
        if self.source.get(span.start as usize..span.end as usize) == Some(name) {
            self.names.single.push(span);
        }
    }

    /// Add the name at `span`, which can be that of a member, unless it is one
    /// that the language gives.
    fn add_member(&mut self, span: oxc_span::Span, name: &str) {
        if !is_given_member(name) {
            self.add(span, name);
        }
    }

    /// Add the content of the quotes at `span` where all of it is one name.
    fn add_quoted(&mut self, span: oxc_span::Span, content: &str) {
        if is_name(content) && span.size() >= 2 {
            self.add_member(oxc_span::Span::new(span.start + 1, span.end - 1), content);
        }
    }

    fn add_shared(&mut self, span: oxc_span::Span) {
        let span = self.absolute(span);
        self.names.shared.push(span);
    }

    /// Add the key of a member, as a shared one where another type may declare
    /// the member as well. A private name is of its class alone.
    fn add_member_key(&mut self, key: &PropertyKey<'_>) {
        let is_private = matches!(key, PropertyKey::PrivateIdentifier(_));
        if let Some(span) = written_key(key).filter(|_| !is_private) {
            self.note_member(span);
            if self.others {
                return self.add_shared(span);
            }
        }
        self.visit_property_key(key);
    }

    /// Note the name of the member `step` leads to.
    fn note_member(&mut self, span: oxc_span::Span) {
        if let Some(at) = self.at {
            let name = self.absolute(span);
            let member = self.declared.step(at, Step::Member(self.written(span)));
            self.declared.places[member].names.push(name);
        }
    }

    /// Note a name of what stands for a type at this place.
    fn note_name(&mut self, span: oxc_span::Span) {
        if self.at.is_none() {
            return;
        }
        let written = self.written(span);
        let mut parameters = self.parameters.iter().rev();
        let parameter = parameters.find(|(name, _)| *name == written);
        self.note(parameter.map_or(Name::Written(written), |&(_, at)| Name::At(at)));
    }

    fn note(&mut self, name: Name<'s>) {
        if let Some(at) = self.at {
            let made_of = &mut self.declared.places[at].made_of;
            if made_of.is_empty() || !self.together {
                made_of.push(Part::default());
            }
            if let Some(part) = made_of.last_mut() {
                part.names.push(name);
            }
        }
    }

    fn written(&self, span: oxc_span::Span) -> &'s str {
        let span = self.absolute(span);
        let written = self.source.get(span.start as usize..span.end as usize);
        written.unwrap_or_default()
    }

    fn visit_at(&mut self, at: Option<usize>, visit: impl FnOnce(&mut Self)) {
        let outer = std::mem::replace(&mut self.at, at);
        let together = std::mem::replace(&mut self.together, false);
        visit(self);
        self.at = outer;
        self.together = together;
    }

    /// The name at `span`, which stands for a type that has no place yet.
    fn named(&self, span: oxc_span::Span) -> Named<'s> {
        Named {
            name: Some(self.written(span)),
            at: 0,
            parameters: Vec::new(),
            merging: false,
            by_default: false,
            variable: false,
        }
    }

    /// Visit what `named` stands for, whose place is given here, with the type
    /// parameters that it has.
    fn declare(
        &mut self,
        named: Named<'s>,
        parameters: Option<&TSTypeParameterDeclaration<'_>>,
        visit: impl FnOnce(&mut Self),
    ) {
        let at = self.declared.place();
        self.scoped(|names| {
            let outer = names.parameters.len();
            if let Some(parameters) = parameters {
                names.visit_ts_type_parameter_declaration(parameters);
            }
            let parameters = names.parameters[outer..].iter().map(|&(_, at)| at);
            let parameters = parameters.collect();
            names.declared.named.push(Named {
                at,
                parameters,
                ..named
            });
            names.visit_at(Some(at), visit);
        });
    }

    /// Visit an accessor of the member at this place, which is of the type that
    /// it takes as well as of the one that it gives.
    fn accessor(&mut self, visit: impl FnOnce(&mut Self)) {
        if let Some(at) = self.at {
            let taken = (at, Step::Parameter(0));
            self.declared.steps.entry(taken).or_insert(at);
        }
        visit(self);
    }

    /// Visit what may have type parameters of its own.
    fn scoped(&mut self, visit: impl FnOnce(&mut Self)) {
        let outer = self.parameters.len();
        visit(self);
        self.parameters.truncate(outer);
    }

    /// Visit what the constraint and the default of a type parameter say of it.
    fn visit_bounds(&mut self, it: &TSTypeParameter<'_>, at: usize) {
        self.visit_binding_identifier(&it.name);
        self.visit_at(Some(at), |names| {
            for bound in [&it.constraint, &it.default].into_iter().flatten() {
                names.visit_ts_type(bound);
            }
        });
    }

    /// Visit a name with the arguments that it is given.
    fn applied(
        &mut self,
        name: impl FnOnce(&mut Self),
        arguments: Option<&TSTypeParameterInstantiation<'_>>,
    ) {
        self.as_one(name);
        for argument in arguments.into_iter().flat_map(|it| &it.params) {
            self.argument(|names| names.visit_ts_type(argument));
        }
    }

    /// Visit what the last of [`Place::made_of`] is given.
    fn argument(&mut self, visit: impl FnOnce(&mut Self)) {
        let at = self.at.map(|at| {
            let argument = self.declared.place();
            if let Some(part) = self.declared.places[at].made_of.last_mut() {
                part.arguments.push(argument);
            }
            argument
        });
        self.visit_at(at, visit);
    }

    /// Visit what a member or a parameter is made with. A function and the type
    /// of a cast have something in them that is a part of its type.
    fn visit_value(&mut self, mut it: &Expression<'_>) {
        let mut after = Vec::new();
        loop {
            it = match it {
                Expression::ParenthesizedExpression(it) => &it.expression,
                Expression::TSAsExpression(cast) => {
                    after.push(&cast.type_annotation);
                    &cast.expression
                }
                Expression::TSTypeAssertion(cast) => {
                    self.visit_ts_type(&cast.type_annotation);
                    &cast.expression
                }
                _ => break,
            };
        }
        let is_function = matches!(
            it,
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
        );
        let at = self.at.filter(|_| is_function);
        self.visit_at(at, |names| names.visit_expression(it));
        for annotation in after.into_iter().rev() {
            self.visit_ts_type(annotation);
        }
    }

    /// Visit a type written out, at a place of its own unless it is in another.
    fn written_out(&mut self, visit: impl FnOnce(&mut Self)) {
        if self.at.is_some() {
            return visit(self);
        }
        let at = self.declared.place();
        self.visit_at(Some(at), visit);
    }

    /// Visit all the names of what stands for one type.
    fn as_one(&mut self, visit: impl FnOnce(&mut Self)) {
        let Some(at) = self.at.filter(|_| !self.together) else {
            return visit(self);
        };
        self.declared.places[at].made_of.push(Part::default());
        self.together = true;
        visit(self);
        self.together = false;
    }

    /// Visit types of which each stands for itself.
    fn each(&mut self, visit: impl FnOnce(&mut Self)) {
        self.written_out(|names| names.visit_at(names.at, visit));
    }

    /// Visit what `step` leads to.
    fn within(&mut self, step: Step<'s>, visit: impl FnOnce(&mut Self)) {
        let at = self.at.map(|at| self.declared.step(at, step));
        self.visit_at(at, visit);
    }

    /// Visit a member: its key, and what it is inside of that.
    fn member(&mut self, key: &PropertyKey<'_>, visit: impl FnOnce(&mut Self)) {
        self.add_member_key(key);
        let name = self.written(written_key(key).unwrap_or_else(|| key.span()));
        self.within(Step::Member(name), visit);
    }

    /// Visit what is neither in a type nor in a member of one.
    fn apart(&mut self, visit: impl FnOnce(&mut Self)) {
        self.beside(false, |names| names.visit_at(None, visit));
    }

    /// Visit members that `others` may declare as well, or not.
    fn beside(&mut self, others: bool, visit: impl FnOnce(&mut Self)) {
        let outer = std::mem::replace(&mut self.others, others);
        visit(self);
        self.others = outer;
    }

    /// Visit the members of a class or an interface.
    fn members(&mut self, inherits: bool, visit: impl FnOnce(&mut Self)) {
        let others = inherits || self.augmenting || self.typing_comments.is_none();
        self.beside(others, visit);
    }

    /// Visit the type parameters at `span`, written without angle brackets.
    fn collect_generics(&mut self, span: Span) {
        let source = self.source;
        let Some(text) = source.get(span.start as usize..span.end as usize) else {
            return;
        };
        let allocator = Allocator::default();
        let parsed = parse_generic(&allocator, text, span.start);
        let (Some(parameters), Some(offset)) = (
            parsed.type_parameters(),
            span.start.checked_sub(parsed.ast_offset),
        ) else {
            return;
        };
        self.offset = offset;
        self.annotation_offset = offset;
        self.typing_comments = Some(TypingComments::default());
        let region = oxc_span::Span::new(span.start, span.end);
        let walked = leased_span_walk(source, region, || {
            self.visit_ts_type_parameter_declaration(parameters);
        });
        if walked.is_err() {
            self.names = Names::default();
        }
        // They are in scope everywhere.
        for (name, at) in self.parameters.drain(..) {
            self.declared.named.push(Named {
                name: Some(name),
                at,
                parameters: Vec::new(),
                merging: false,
                by_default: false,
                variable: false,
            });
        }
    }

    /// Visit the first value of a variable, which can stand for a class.
    fn visit_initializer(&mut self, variable: &BindingPattern<'_>, value: &Expression<'_>) {
        let name = variable.get_binding_identifier();
        let Some(name) = name.filter(|_| may_be_class(value)) else {
            return self.visit_expression(value);
        };
        let variable = Named {
            variable: true,
            ..self.named(name.span)
        };
        self.declare(variable, None, |names| names.visit_expression(value));
    }

    fn augment(&mut self, visit: impl FnOnce(&mut Self)) {
        let augmenting = std::mem::replace(&mut self.augmenting, true);
        visit(self);
        self.augmenting = augmenting;
    }
}

fn may_be_class(value: &Expression<'_>) -> bool {
    matches!(
        value.get_inner_expression(),
        Expression::ClassExpression(_)
            | Expression::CallExpression(_)
            | Expression::Identifier(_)
            | Expression::StaticMemberExpression(_)
    )
}

fn is_module_exports(object: &Expression<'_>, member: &str) -> bool {
    member == "exports"
        && matches!(object, Expression::Identifier(object) if object.name == "module")
}

/// Whether `it` is a `keyof`.
fn is_keys(it: &TSTypeOperator<'_>) -> bool {
    it.operator == TSTypeOperatorOperator::Keyof
}

/// Whether `it` is only the name `name`.
fn is_named(it: &TSType<'_>, name: &str) -> bool {
    matches!(it, TSType::TSTypeReference(it) if matches!(
        &it.type_name,
        TSTypeName::IdentifierReference(it) if it.name == name
    ))
}

/// Whether `key` says itself what the property is called.
fn is_written_key(key: &PropertyKey<'_>) -> bool {
    written_key(key).is_some()
}

/// Where `key` says itself what the property is called, without quotes.
fn written_key(key: &PropertyKey<'_>) -> Option<oxc_span::Span> {
    let quoted = match key.as_expression().map(Expression::get_inner_expression) {
        None => return Some(key.span()),
        Some(Expression::StringLiteral(text)) => text.span,
        Some(Expression::TemplateLiteral(text)) if text.expressions.is_empty() => text.span,
        Some(_) => return None,
    };
    Some(oxc_span::Span::new(quoted.start + 1, quoted.end - 1))
}

/// The comments that give what they stand at or in a type, as those of
/// JavaScript do.
#[derive(Default)]
struct TypingComments<'s> {
    /// Where each starts, in source order.
    starts: Vec<u32>,
    /// Where the token starts that each stands before, in source order.
    before: Vec<u32>,
    /// The same of those that say what a class implements, with their words,
    /// which name that.
    before_class: Vec<(u32, Vec<&'s str>)>,
}

impl<'s> TypingComments<'s> {
    /// Those of `program`, which starts at `offset` of `source`.
    fn of(program: &Program<'_>, source: &'s str, offset: u32) -> Self {
        let mut found = Self::default();
        for comment in &program.comments {
            let span = comment.content_span();
            let (start, end) = (span.start + offset, span.end + offset);
            let text = source.get(start as usize..end as usize);
            let text = text.unwrap_or_default();
            let has = |tag: &str| {
                text.match_indices(tag).any(|(at, _)| {
                    // `@typedef` is another one.
                    !text[at + tag.len()..].starts_with(|next: char| next.is_ascii_alphanumeric())
                })
            };
            let implements = has("@implements");
            if implements {
                let words = text.split(|c: char| {
                    c.is_whitespace() || (c.is_ascii_punctuation() && !matches!(c, '_' | '$'))
                });
                let words = words.filter(|word| !word.is_empty()).collect();
                found.before_class.push((comment.attached_to, words));
            }
            if implements || ["@type", "@satisfies", "@enum"].into_iter().any(has) {
                found.starts.push(comment.span.start);
                found.before.push(comment.attached_to);
            }
        }
        found.before.sort_unstable();
        found.before_class.sort_by_key(|(at, _)| *at);
        found
    }

    /// Whether one stands before or in the statement from `start` to `end`.
    fn may_type(&self, start: u32, end: u32) -> bool {
        let next = self.starts.partition_point(|&at| at < start);
        self.starts.get(next).is_some_and(|&at| at < end)
            || self.before.binary_search(&start).is_ok()
    }

    /// The words of those before the class that starts at `start` that name what
    /// it implements.
    fn implemented_at(&self, start: u32) -> impl Iterator<Item = &'s str> + '_ {
        let first = self.before_class.partition_point(|(at, _)| *at < start);
        let these = self.before_class[first..].iter();
        these
            .take_while(move |(at, _)| *at == start)
            .flat_map(|(_, words)| words.iter().copied())
    }
}

impl<'a> Visit<'a> for NameVisitor<'_> {
    fn visit_identifier_name(&mut self, it: &IdentifierName<'a>) {
        self.add_member(it.span, it.name.as_str());
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.note_name(it.span);
        // `as const` is spelled as a reference to a type named `const`.
        if !matches!(
            it.name.as_str(),
            "const" | "undefined" | "arguments" | "globalThis" | "exports"
        ) {
            self.add(it.span, it.name.as_str());
        }
    }

    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        self.add(it.span, it.name.as_str());
    }

    fn visit_label_identifier(&mut self, it: &LabelIdentifier<'a>) {
        self.add(it.span, it.name.as_str());
    }

    fn visit_private_identifier(&mut self, it: &PrivateIdentifier<'a>) {
        // `#` is part of a private name.
        self.add(it.span, &format!("#{}", it.name));
    }

    fn visit_jsx_identifier(&mut self, it: &JSXIdentifier<'a>) {
        self.add_member(it.span, it.name.as_str());
    }

    fn visit_jsx_namespaced_name(&mut self, it: &JSXNamespacedName<'a>) {
        // The directive of `v-model:title` is no part of the name it is given.
        if it.namespace.name.starts_with("v-") {
            self.visit_jsx_identifier(&it.name);
        } else {
            let name = format!("{}:{}", it.namespace.name, it.name.name);
            self.add(it.span, &name);
        }
    }

    fn visit_string_literal(&mut self, it: &StringLiteral<'a>) {
        self.add_quoted(it.span, it.value.as_str());
    }

    fn visit_template_literal(&mut self, it: &TemplateLiteral<'a>) {
        if let ([], [text]) = (it.expressions.as_slice(), it.quasis.as_slice()) {
            self.add_quoted(it.span, text.value.raw.as_str());
        }
        walk::walk_template_literal(self, it);
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        if !is_module_exports(&it.object, it.property.name.as_str()) {
            self.as_one(|names| {
                names.note_name(it.property.span);
                walk::walk_static_member_expression(names, it);
            });
        }
    }

    fn visit_computed_member_expression(&mut self, it: &ComputedMemberExpression<'a>) {
        let member = it.static_property_name();
        if !member.is_some_and(|member| is_module_exports(&it.object, member.as_str())) {
            walk::walk_computed_member_expression(self, it);
        }
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        self.applied(
            |names| names.visit_expression(&it.callee),
            it.type_arguments.as_deref(),
        );
        for argument in &it.arguments {
            if argument.as_expression().is_some_and(may_be_class) {
                self.argument(|names| names.visit_argument(argument));
            } else {
                self.visit_at(None, |names| names.visit_argument(argument));
            }
        }
    }

    /// The `type: 'json'` of an import.
    fn visit_import_attribute(&mut self, _: &ImportAttribute<'a>) {}

    fn visit_export_declaration(&mut self, it: &ExportDeclaration<'a>) {
        if let Declaration::VariableDeclaration(_) | Declaration::ClassDeclaration(_) =
            &it.declaration
        {
            self.exported = Some(it.span.start);
        }
        walk::walk_export_declaration(self, it);
    }

    fn visit_export_default_declaration(&mut self, it: &ExportDefaultDeclaration<'a>) {
        if let ExportDefaultDeclarationKind::ClassDeclaration(_) = &it.declaration {
            self.exported = Some(it.span.start);
        }
        self.by_default = matches!(
            it.declaration,
            ExportDefaultDeclarationKind::ClassDeclaration(_)
                | ExportDefaultDeclarationKind::TSInterfaceDeclaration(_)
        );
        walk::walk_export_default_declaration(self, it);
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        let start = self.exported.take().unwrap_or(it.span.start);
        let by_default = std::mem::replace(&mut self.by_default, false);
        let implemented: Option<Vec<_>> = self.typing_comments.as_ref().map(|comments| {
            let outer = (start != it.span.start).then_some(start);
            let starts = [Some(it.span.start), outer].into_iter().flatten();
            starts.flat_map(|at| comments.implemented_at(at)).collect()
        });
        let noted = implemented.as_ref().is_none_or(|words| !words.is_empty());
        // A type can ask for the class that an expression makes.
        let asked = it.is_expression() && !self.unasked;
        let unasked = std::mem::replace(&mut self.unasked, false);
        let inherits = it.heritage.is_some() || !it.implements.is_empty() || noted || asked;
        let members = |names: &mut Self| {
            for word in implemented.into_iter().flatten() {
                names.note(Name::Written(word));
            }
            if let Some(heritage) = &it.heritage {
                names.visit_class_heritage(heritage);
            }
            names.visit_ts_class_implements_list(&it.implements);
            names.members(inherits, |names| names.visit_class_body(&it.body));
        };
        self.beside(false, |names| {
            names.visit_decorators(&it.decorators);
            if let Some(name) = &it.id {
                names.visit_binding_identifier(name);
            }
            let class = Named {
                name: it.id.as_ref().map(|id| names.written(id.span)),
                at: 0,
                parameters: Vec::new(),
                merging: !it.is_expression(),
                by_default,
                variable: false,
            };
            if it.is_expression() {
                // What it is given to has it by its place.
                let at = names.declared.places.len();
                names.note(Name::At(at));
            }
            names.declare(class, it.type_parameters.as_deref(), members);
        });
        self.unasked = unasked;
    }

    fn visit_ts_interface_declaration(&mut self, it: &TSInterfaceDeclaration<'a>) {
        let interface = Named {
            merging: true,
            by_default: std::mem::replace(&mut self.by_default, false),
            ..self.named(it.id.span)
        };
        self.beside(false, |names| {
            names.visit_binding_identifier(&it.id);
            names.declare(interface, it.type_parameters.as_deref(), |names| {
                names.visit_ts_interface_heritages(&it.extends);
                names.members(!it.extends.is_empty(), |names| {
                    names.visit_ts_interface_body(&it.body);
                });
            });
        });
    }

    fn visit_ts_type_alias_declaration(&mut self, it: &TSTypeAliasDeclaration<'a>) {
        let alias = self.named(it.id.span);
        self.beside(false, |names| {
            names.visit_binding_identifier(&it.id);
            names.declare(alias, it.type_parameters.as_deref(), |names| {
                names.visit_ts_type(&it.type_annotation);
            });
        });
    }

    fn visit_ts_type_parameter_declaration(&mut self, it: &TSTypeParameterDeclaration<'a>) {
        // One can be in the constraint of another before it.
        let first = self.parameters.len();
        for parameter in &it.params {
            let at = self.declared.place();
            let name = self.written(parameter.name.span);
            self.parameters.push((name, at));
        }
        for (index, parameter) in it.params.iter().enumerate() {
            self.visit_bounds(parameter, self.parameters[first + index].1);
        }
    }

    /// The one of an `infer`.
    fn visit_ts_type_parameter(&mut self, it: &TSTypeParameter<'a>) {
        let at = self.declared.place();
        self.parameters.push((self.written(it.name.span), at));
        self.visit_bounds(it, at);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.scoped(|names| {
            names.within(Step::Call, |names| walk::walk_function(names, it, flags));
        });
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.scoped(|names| {
            names.within(Step::Call, |names| {
                walk::walk_arrow_function_expression(names, it);
            });
        });
    }

    fn visit_class_heritage(&mut self, it: &ClassHeritage<'a>) {
        self.applied(
            |names| names.visit_expression(&it.expression),
            it.type_arguments.as_deref(),
        );
    }

    fn visit_ts_class_implements(&mut self, it: &TSClassImplements<'a>) {
        self.applied(
            |names| names.visit_ts_type_name(&it.expression),
            it.type_arguments.as_deref(),
        );
    }

    fn visit_ts_interface_heritage(&mut self, it: &TSInterfaceHeritage<'a>) {
        self.applied(
            |names| names.visit_ts_type_name(&it.type_name),
            it.type_arguments.as_deref(),
        );
    }

    fn visit_ts_qualified_name(&mut self, it: &TSQualifiedName<'a>) {
        self.as_one(|names| {
            names.note_name(it.right.span);
            walk::walk_ts_qualified_name(names, it);
        });
    }

    fn visit_ts_type_reference(&mut self, it: &TSTypeReference<'a>) {
        if it.type_arguments.is_none() {
            return walk::walk_ts_type_reference(self, it);
        }
        self.written_out(|names| {
            names.applied(
                |names| names.visit_ts_type_name(&it.type_name),
                it.type_arguments.as_deref(),
            );
        });
    }

    fn visit_ts_type_literal(&mut self, it: &TSTypeLiteral<'a>) {
        self.written_out(|names| walk::walk_ts_type_literal(names, it));
    }

    fn visit_ts_global_declaration(&mut self, it: &TSGlobalDeclaration<'a>) {
        self.augment(|names| walk::walk_ts_global_declaration(names, it));
    }

    fn visit_ts_external_module_declaration(&mut self, it: &TSExternalModuleDeclaration<'a>) {
        self.augment(|names| walk::walk_ts_external_module_declaration(names, it));
    }

    /// What is in one part can be in another as well.
    fn visit_ts_intersection_type(&mut self, it: &TSIntersectionType<'a>) {
        self.beside(self.others || it.types.len() > 1, |names| {
            names.each(|names| walk::walk_ts_intersection_type(names, it));
        });
    }

    /// A member of a union is each that its parts have by that name. What
    /// those of a piece of a script have is not looked at.
    fn visit_ts_union_type(&mut self, it: &TSUnionType<'a>) {
        let others = self.typing_comments.is_none() && it.types.len() > 1;
        self.beside(self.others || others, |names| {
            names.each(|names| walk::walk_ts_union_type(names, it));
        });
    }

    /// The type is one of the last two; the others are only looked into.
    fn visit_ts_conditional_type(&mut self, it: &TSConditionalType<'a>) {
        self.scoped(|names| {
            names.visit_at(None, |names| {
                names.visit_ts_type(&it.check_type);
                names.visit_ts_type(&it.extends_type);
            });
            names.each(|names| {
                names.visit_ts_type(&it.true_type);
                names.visit_ts_type(&it.false_type);
            });
        });
    }

    /// The type is that of a member, which is not looked for.
    fn visit_ts_indexed_access_type(&mut self, it: &TSIndexedAccessType<'a>) {
        self.visit_at(None, |names| {
            walk::walk_ts_indexed_access_type(names, it);
        });
    }

    fn visit_ts_type_operator(&mut self, it: &TSTypeOperator<'a>) {
        let at = self.at.filter(|_| self.keys || !is_keys(it));
        self.visit_at(at, |names| walk::walk_ts_type_operator(names, it));
    }

    fn visit_ts_function_type(&mut self, it: &TSFunctionType<'a>) {
        self.scoped(|names| {
            names.within(Step::Call, |names| walk::walk_ts_function_type(names, it));
        });
    }

    fn visit_ts_constructor_type(&mut self, it: &TSConstructorType<'a>) {
        self.scoped(|names| {
            names.within(Step::New, |names| walk::walk_ts_constructor_type(names, it));
        });
    }

    fn visit_ts_call_signature_declaration(&mut self, it: &TSCallSignatureDeclaration<'a>) {
        self.scoped(|names| {
            names.within(Step::Call, |names| {
                walk::walk_ts_call_signature_declaration(names, it);
            });
        });
    }

    fn visit_ts_construct_signature_declaration(
        &mut self,
        it: &TSConstructSignatureDeclaration<'a>,
    ) {
        self.scoped(|names| {
            names.within(Step::New, |names| {
                walk::walk_ts_construct_signature_declaration(names, it);
            });
        });
    }

    fn visit_ts_index_signature(&mut self, it: &TSIndexSignature<'a>) {
        self.within(Step::Index, |names| {
            walk::walk_ts_index_signature(names, it)
        });
    }

    fn visit_ts_mapped_type(&mut self, it: &TSMappedType<'a>) {
        self.visit_binding_identifier(&it.key);
        let outer = std::mem::replace(&mut self.keys, true);
        self.visit_ts_type(&it.constraint);
        self.keys = outer;
        if let Some(name) = &it.name_type {
            self.visit_at(None, |names| names.visit_ts_type(name));
        }
        match &it.type_annotation {
            // As in `{ [K in Keys]: Row[K] }`, where it is not known what the
            // keys are of.
            Some(TSType::TSIndexedAccessType(member))
                if !matches!(&it.constraint, TSType::TSTypeOperatorType(keys) if is_keys(keys))
                    && is_named(&member.index_type, it.key.name.as_str()) =>
            {
                self.visit_ts_type(&member.object_type);
                self.visit_at(None, |names| names.visit_ts_type(&member.index_type));
            }
            Some(annotation) => {
                self.within(Step::Index, |names| names.visit_ts_type(annotation));
            }
            None => {}
        }
    }

    fn visit_ts_tuple_type(&mut self, it: &TSTupleType<'a>) {
        for (at, element) in it.element_types.iter().enumerate() {
            self.within(Step::Element(at), |names| {
                names.visit_ts_tuple_element(element);
            });
        }
    }

    /// What a member does is its own.
    fn visit_function_body(&mut self, it: &FunctionBody<'a>) {
        self.apart(|names| walk::walk_function_body(names, it));
    }

    fn visit_static_block(&mut self, it: &StaticBlock<'a>) {
        self.apart(|names| walk::walk_static_block(names, it));
    }

    fn visit_decorator(&mut self, it: &Decorator<'a>) {
        self.apart(|names| walk::walk_decorator(names, it));
    }

    fn visit_property_definition(&mut self, it: &PropertyDefinition<'a>) {
        self.visit_decorators(&it.decorators);
        self.member(&it.key, |names| {
            if let Some(annotation) = &it.type_annotation {
                names.visit_ts_type_annotation(annotation);
            }
            if let Some(value) = &it.value {
                names.visit_value(value);
            }
        });
    }

    fn visit_accessor_property(&mut self, it: &AccessorProperty<'a>) {
        self.visit_decorators(&it.decorators);
        self.member(&it.key, |names| {
            if let Some(annotation) = &it.type_annotation {
                names.visit_ts_type_annotation(annotation);
            }
            if let Some(value) = &it.value {
                names.visit_value(value);
            }
        });
    }

    fn visit_method_definition(&mut self, it: &MethodDefinition<'a>) {
        self.visit_decorators(&it.decorators);
        if it.kind == MethodDefinitionKind::Constructor {
            // Its parameters can be members of the class.
            self.visit_property_key(&it.key);
            return walk::walk_function(self, &it.value, ScopeFlags::Function);
        }
        self.member(&it.key, |names| match it.kind {
            MethodDefinitionKind::Get | MethodDefinitionKind::Set => names.accessor(|names| {
                walk::walk_function(names, &it.value, ScopeFlags::Function);
            }),
            _ => names.visit_function(&it.value, ScopeFlags::Function),
        });
    }

    fn visit_ts_property_signature(&mut self, it: &TSPropertySignature<'a>) {
        self.member(&it.key, |names| {
            if let Some(annotation) = &it.type_annotation {
                names.visit_ts_type_annotation(annotation);
            }
        });
    }

    fn visit_ts_method_signature(&mut self, it: &TSMethodSignature<'a>) {
        let signature = |names: &mut Self| {
            if let Some(parameters) = &it.type_parameters {
                names.visit_ts_type_parameter_declaration(parameters);
            }
            if let Some(this) = &it.this_param {
                names.visit_ts_this_parameter(this);
            }
            names.visit_formal_parameters(&it.params);
            if let Some(annotation) = &it.return_type {
                names.visit_ts_type_annotation(annotation);
            }
        };
        self.scoped(|names| {
            names.member(&it.key, |names| match it.kind {
                TSMethodSignatureKind::Method => names.within(Step::Call, signature),
                TSMethodSignatureKind::Get | TSMethodSignatureKind::Set => {
                    names.accessor(signature);
                }
            });
        });
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        let start = self.exported.take().unwrap_or(it.span.start);
        let typed = self
            .typing_comments
            .as_ref()
            .is_none_or(|comments| comments.may_type(start, it.span.end));
        // Another `var` may give the variable a type, and `using` asks for one.
        let untyped = matches!(
            it.kind,
            VariableDeclarationKind::Const | VariableDeclarationKind::Let
        ) && !typed;
        for declarator in &it.declarations {
            self.unasked = untyped
                && declarator.type_annotation.is_none()
                && matches!(declarator.id, BindingPattern::BindingIdentifier(_));
            self.visit_binding_pattern(&declarator.id);
            if let Some(annotation) = &declarator.type_annotation {
                self.visit_ts_type_annotation(annotation);
            }
            if let Some(value) = &declarator.init {
                self.visit_initializer(&declarator.id, value);
            }
            self.unasked = false;
        }
    }

    fn visit_expression(&mut self, it: &Expression<'a>) {
        let unasked = self.unasked;
        self.unasked &= match it {
            Expression::ObjectExpression(_)
            | Expression::ArrayExpression(_)
            | Expression::ClassExpression(_)
            | Expression::ParenthesizedExpression(_) => true,
            Expression::TSAsExpression(cast) => cast.type_annotation.is_const_type_reference(),
            Expression::TSTypeAssertion(cast) => cast.type_annotation.is_const_type_reference(),
            _ => false,
        };
        walk::walk_expression(self, it);
        self.unasked = unasked;
    }

    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        if it.shorthand {
            self.add_shared(it.key.span());
        }
        if self.unasked || !is_written_key(&it.key) {
            self.visit_property_key(&it.key);
        }
        self.visit_expression(&it.value);
    }

    fn visit_binding_property(&mut self, it: &BindingProperty<'a>) {
        if it.shorthand {
            self.add_shared(it.key.span());
        }
        walk::walk_binding_property(self, it);
    }

    fn visit_assignment_target_property_identifier(
        &mut self,
        it: &AssignmentTargetPropertyIdentifier<'a>,
    ) {
        self.add_shared(it.binding.span);
        walk::walk_assignment_target_property_identifier(self, it);
    }

    fn visit_formal_parameters(&mut self, it: &FormalParameters<'a>) {
        for (at, parameter) in it.items.iter().enumerate() {
            self.visit_decorators(&parameter.decorators);
            let access = parameter.accessibility.is_some();
            if access || parameter.readonly || parameter.r#override {
                // It is a member of the class as well.
                if let Some(name) = parameter.pattern.get_binding_identifier() {
                    self.note_member(name.span);
                    self.add_shared(name.span);
                }
            }
            self.within(Step::Parameter(at), |names| {
                names.visit_binding_pattern(&parameter.pattern);
                if let Some(annotation) = &parameter.type_annotation {
                    names.visit_ts_type_annotation(annotation);
                }
                if let Some(value) = &parameter.initializer {
                    names.visit_value(value);
                }
            });
        }
        if let Some(rest) = &it.rest {
            self.within(Step::Rest, |names| names.visit_formal_parameter_rest(rest));
        }
    }

    fn visit_import_specifier(&mut self, it: &ImportSpecifier<'a>) {
        if it.imported.span() == it.local.span {
            self.add_shared(it.local.span);
        }
        walk::walk_import_specifier(self, it);
    }

    fn visit_export_specifier(&mut self, it: &ExportSpecifier<'a>) {
        if it.local.span() == it.exported.span() {
            self.add_shared(it.local.span());
        }
        walk::walk_export_specifier(self, it);
    }

    fn visit_ts_type_annotation(&mut self, it: &TSTypeAnnotation<'a>) {
        let outer = std::mem::replace(&mut self.offset, self.annotation_offset);
        walk::walk_ts_type_annotation(self, it);
        self.offset = outer;
    }
}
