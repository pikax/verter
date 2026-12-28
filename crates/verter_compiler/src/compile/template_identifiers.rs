//! Every identifier a template expression refers to, with where the
//! template itself declares it.
//!
//! `RawTemplateData::binding_occurrences` answers which *script* bindings a
//! template uses: it drops template locals, callback parameters and globals.
//! This inventory drops nothing. Each reference carries how it is used and,
//! when a `v-for` alias, a slot parameter or a scope inside the expression
//! declares the name, the span of that declaration. A reference without a
//! declaration belongs to the component instance or is a global; deciding
//! which needs the script facts and is the reader's step.
//!
//! For a Vue template the walk reads the retained expression syntax trees,
//! so no text is searched and no expression is parsed again. A carrier that
//! retains only the spans of its expressions reads each one through
//! [`IdentifierInventory::expression_at`] and its siblings, which parse the
//! span once and share everything after that.

use std::rc::Rc;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    AssignmentTargetPropertyIdentifier, BindingIdentifier, BindingPattern, BindingProperty,
    CallExpression, Class, ClassType, Expression, FormalParameters, Function, FunctionType,
    IdentifierReference, NewExpression, ObjectProperty, SimpleAssignmentTarget, Statement,
    TSTypeAnnotation, TSTypeName, TaggedTemplateExpression, VariableDeclaration,
    VariableDeclarationKind,
};
use oxc_ast_visit::{walk, Visit};
use oxc_span::{GetSpan, SourceType};
use oxc_syntax::scope::{ScopeFlags, ScopeId};
use rustc_hash::{FxHashMap, FxHashSet};
use verter_parser::oxc_parse::{leased_program_walk, leased_span_walk, Parser, StackUnavailable};
use verter_parser::utils::oxc::names::{is_given_member, is_name, NameVisitor, Names};

use crate::ast::types::ElementNode;
use crate::common::Span;
use crate::template::oxc::types::{OxcParsedElement, OxcParsedExpression};
use crate::template::vue_syntax::camelize;
use crate::types::{BuiltinDirective, DirectiveKind, NodeProp};

/// How an expression uses an identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawIdentifierAccess {
    Read,
    /// Assigned, updated (`n++`) or bound by `v-model="name"`.
    Write,
    /// The callee of a call, a `new` or a tagged template.
    Call,
    /// Named in a type position, `typeof name` included.
    Type,
}

/// What kind of scope declares a template identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawTemplateDeclarationKind {
    /// An alias of a `v-for` or an `{#each}`.
    ForAlias,
    /// A parameter of a `v-slot`, a `{#snippet}` or a `let:` directive.
    SlotParameter,
    /// A value the markup names itself: a `{@const}` or `{const}` tag, the
    /// name of a `{#snippet}`, or what an `{#await}` came to.
    Markup,
    /// A parameter, variable, function or type parameter declared inside the
    /// expression.
    ExpressionLocal,
}

/// The template-side declaration of an identifier. The span is
/// file-absolute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawTemplateDeclaration {
    pub kind: RawTemplateDeclarationKind,
    pub span: Span,
    /// The span also names what the value is taken from, as in `{ item }`.
    pub shorthand: bool,
}

/// One identifier reference of a template expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawIdentifierReference {
    /// The referenced name. For the shorthand `:foo-bar` this is `fooBar`,
    /// while the span covers the authored `foo-bar`.
    pub name: String,
    /// File-absolute span of the authored identifier.
    pub span: Span,
    pub access: RawIdentifierAccess,
    /// The span also names what the value is given to, as in `:foo`,
    /// `bind:value` and `{ foo }`.
    pub shorthand: bool,
    /// `None` when no scope of the template declares the name.
    pub declaration: Option<RawTemplateDeclaration>,
}

/// A name the parameter of a `v-slot` takes a value from or gives one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawSlotName {
    /// File-absolute.
    pub span: Span,
    /// The property of what the slot hands over that is read here, for a key
    /// of the outermost object pattern. `None` for a name that only declares.
    pub property: Option<String>,
}

/// What the markup does with an expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExpressionRole {
    Read,
    /// It is assigned, so an identifier standing alone is written
    /// (`bind:value={name}`). In `form.name` the member is written and `form`
    /// read.
    Written,
    /// An identifier that also names what it is given to (`{title}`).
    NamesItsTarget,
}

/// A name some markup declares.
#[derive(Debug)]
pub(crate) struct DeclaredName {
    pub(crate) name: String,
    /// File-absolute.
    pub(crate) span: Span,
    /// See [`RawTemplateDeclaration::shorthand`].
    pub(crate) shorthand: bool,
}

/// The names one element declares for the scopes below it.
#[derive(Debug)]
pub(crate) struct TemplateScope {
    parent: Option<Rc<TemplateScope>>,
    kind: RawTemplateDeclarationKind,
    names: Vec<DeclaredName>,
}

impl TemplateScope {
    /// `parent` extended by the names `locals` cover; `parent` itself when
    /// there are none. `shorthands` are the starts of the names that are
    /// written once for two things.
    fn extend(
        parent: Option<Rc<Self>>,
        kind: RawTemplateDeclarationKind,
        locals: &[Span],
        shorthands: &FxHashSet<u32>,
        source: &str,
    ) -> Option<Rc<Self>> {
        let names = locals.iter().map(|span| DeclaredName {
            name: span.slice(source).to_string(),
            span: *span,
            shorthand: shorthands.contains(&span.start),
        });
        let names = names.collect();
        Self::declaring(parent, kind, names)
    }

    /// `parent` extended by `names`; `parent` itself when there are none.
    pub(crate) fn declaring(
        parent: Option<Rc<Self>>,
        kind: RawTemplateDeclarationKind,
        names: Vec<DeclaredName>,
    ) -> Option<Rc<Self>> {
        if names.is_empty() {
            return parent;
        }
        Some(Rc::new(Self {
            parent,
            kind,
            names,
        }))
    }

    pub(crate) fn declaration_of(
        mut scope: Option<&Self>,
        name: &str,
    ) -> Option<RawTemplateDeclaration> {
        while let Some(current) = scope {
            if let Some(declared) = current.names.iter().find(|local| local.name == name) {
                return Some(RawTemplateDeclaration {
                    kind: current.kind,
                    span: declared.span,
                    shorthand: declared.shorthand,
                });
            }
            scope = current.parent.as_deref();
        }
        None
    }
}

/// What an [`IdentifierInventory`] collected.
pub(crate) struct FoundIdentifiers {
    /// In source order.
    pub(crate) references: Vec<RawIdentifierReference>,
    /// Every place that holds one whole name standing for one thing, of the
    /// markup and of its expressions, in source order.
    pub(crate) names: Vec<Span>,
    /// The names of every `v-slot` parameter, in source order.
    pub(crate) slot_names: Vec<RawSlotName>,
    /// The spans that did not parse, in source order.
    pub(crate) unread: Vec<Span>,
    /// Some expression, parsed or not, was left out of the references.
    pub(crate) incomplete: bool,
}

/// Collects the identifier references of one template.
pub(crate) struct IdentifierInventory<'s> {
    source: &'s str,
    references: Vec<RawIdentifierReference>,
    names: Names,
    slot_names: Vec<RawSlotName>,
    unread: Vec<Span>,
    /// An expression could not be walked, so names are missing.
    incomplete: bool,
}

impl<'s> IdentifierInventory<'s> {
    pub(crate) fn new(source: &'s str) -> Self {
        Self {
            source,
            references: Vec::new(),
            names: Names::default(),
            slot_names: Vec::new(),
            unread: Vec::new(),
            incomplete: false,
        }
    }

    pub(crate) fn finish(mut self) -> FoundIdentifiers {
        self.references
            .sort_by_key(|reference| (reference.span.start, reference.span.end));
        self.slot_names.sort_by_key(|name| name.span.start);
        // A pattern is read for the names it declares and those it refers to.
        self.unread.sort_by_key(|span| (span.start, span.end));
        self.unread.dedup();
        FoundIdentifiers {
            references: self.references,
            names: self.names.sorted().single,
            slot_names: self.slot_names,
            incomplete: self.incomplete || !self.unread.is_empty(),
            unread: self.unread,
        }
    }

    pub(super) fn interpolation(
        &mut self,
        expression: &OxcParsedExpression<'_>,
        scope: Option<&TemplateScope>,
    ) {
        self.expression(expression, scope, false);
    }

    /// Collect an element's references and return the scope its children see.
    ///
    /// Vue's scoping: the `v-if` condition and the `v-for` source compute
    /// outside the element's own aliases, every other directive inside them,
    /// and slot parameters reach only the slot's own parameter list and the
    /// descendants.
    pub(super) fn element(
        &mut self,
        element: &ElementNode,
        parsed: &OxcParsedElement<'_>,
        outer: Option<Rc<TemplateScope>>,
    ) -> Option<Rc<TemplateScope>> {
        if let Some(condition) = &parsed.condition {
            self.expression(condition, outer.as_deref(), false);
        }

        let mut inner = outer.clone();
        if let Some(v_for) = &parsed.v_for {
            let result = &v_for.parsed.result;
            if let Some(right) = &result.right {
                self.value(right, 0, result.right_offset, outer.as_deref());
            }
            // The aliases are parsed as an expression: a name standing at an
            // alias span declares, everything else (a default, a computed
            // key) refers.
            let mut names = NameVisitor::new(self.source, 0, result.left_offset);
            let mut visitor = ReferenceVisitor::new(0, result.left_offset);
            visitor.declared_at = v_for.parsed.locals.iter().map(|span| span.start).collect();
            let walked = result.left.as_ref().map_or(Ok(()), |left| {
                leased_span_walk(self.source, left.span(), || {
                    visitor.visit_expression(left);
                    names.visit_expression(left);
                })
            });
            inner = TemplateScope::extend(
                outer,
                RawTemplateDeclarationKind::ForAlias,
                &v_for.parsed.locals,
                &visitor.shorthand_at,
                self.source,
            );
            self.record(walked, visitor, names, inner.as_deref());
        }

        for prop in &parsed.props {
            if let Some(argument) = &prop.arg {
                self.expression(argument, inner.as_deref(), false);
            }
            if let Some(value) = &prop.exp {
                let is_model = element.props.get(prop.prop_index).is_some_and(|authored| {
                    authored.kind(self.source.as_bytes())
                        == DirectiveKind::Builtin(BuiltinDirective::Model)
                });
                self.expression(value, inner.as_deref(), is_model);
            }
        }
        self.same_name_shorthands(element, inner.as_deref());

        let Some(v_slot) = &parsed.v_slot else {
            return inner;
        };
        if let Some(name) = &v_slot.dynamic_name {
            self.expression(name, inner.as_deref(), false);
        }
        if let Some(params) = v_slot.parsed.params() {
            let properties = slot_properties(params);
            // A shorthand is the property it reads first of all.
            let only_declared = v_slot.parsed.locals.iter().filter(|local| {
                let mut read = properties.iter();
                !read.any(|property| property.span.start == local.start)
            });
            let declared = only_declared.map(|span| RawSlotName {
                span: *span,
                property: None,
            });
            self.slot_names.extend(declared);
            self.slot_names.extend(properties);
        }
        let read = v_slot
            .parsed
            .params()
            .zip(element.v_slot.as_ref().and_then(|prop| prop.value_start))
            .map(|(params, value_start)| {
                // Parameter positions are file-absolute; the inside of a type
                // annotation still counts from the parsed `(` wrapper.
                let wrapper = v_slot.parsed.offset();
                let annotations = value_start.checked_sub(wrapper).unwrap_or(value_start);
                let mut names = NameVisitor::new(self.source, 0, annotations);
                let mut visitor = ReferenceVisitor::new(0, annotations);
                visitor.root_declares = false;
                let walked = leased_span_walk(self.source, params.span, || {
                    visitor.visit_formal_parameters(params);
                    names.visit_formal_parameters(params);
                });
                (walked, visitor, names)
            });
        let none = FxHashSet::default();
        let children = TemplateScope::extend(
            inner,
            RawTemplateDeclarationKind::SlotParameter,
            &v_slot.parsed.locals,
            read.as_ref()
                .map_or(&none, |(_, visitor, _)| &visitor.shorthand_at),
            self.source,
        );
        if let Some((walked, visitor, names)) = read {
            self.record(walked, visitor, names, children.as_deref());
        }
        children
    }

    /// `:foo` with no value reads the instance's `foo`.
    fn same_name_shorthands(&mut self, element: &ElementNode, scope: Option<&TemplateScope>) {
        for prop in &element.props {
            if prop.value_start.is_some()
                || prop.is_dynamic == Some(true)
                || prop.kind(self.source.as_bytes()) != DirectiveKind::Bind
            {
                continue;
            }
            let (Some(start), Some(end)) = (prop.arg_start, prop.arg_end) else {
                continue;
            };
            let span = Span::new(start, end);
            let name = camelize(span.slice(self.source)).into_owned();
            if name.is_empty() {
                continue;
            }
            self.names.shared.push(span);
            self.references.push(RawIdentifierReference {
                declaration: TemplateScope::declaration_of(scope, &name),
                name,
                span,
                access: RawIdentifierAccess::Read,
                shorthand: true,
            });
        }
    }

    /// `writes_root`: the directive assigns the value's root identifier
    /// (`v-model="name"`).
    fn expression(
        &mut self,
        parsed: &OxcParsedExpression<'_>,
        scope: Option<&TemplateScope>,
        writes_root: bool,
    ) {
        if let Some(expression) = &parsed.expression {
            let mut names = NameVisitor::new(self.source, parsed.offset, parsed.offset);
            let mut visitor = ReferenceVisitor::new(parsed.offset, parsed.offset);
            if writes_root {
                visitor.mark(expression, RawIdentifierAccess::Write);
            }
            let relative = expression.span();
            let span =
                oxc_span::Span::new(parsed.offset + relative.start, parsed.offset + relative.end);
            let walked = leased_span_walk(self.source, span, || {
                visitor.visit_expression(expression);
                names.visit_expression(expression);
            });
            self.record(walked, visitor, names, scope);
        } else if let Some(program) = parsed.statements {
            let mut names = NameVisitor::new(self.source, parsed.offset, parsed.offset);
            let mut visitor = ReferenceVisitor::new(parsed.offset, parsed.offset);
            let walked = leased_program_walk(program, || {
                visitor.visit_program(program);
                names.visit_program(program);
            });
            self.record(walked, visitor, names, scope);
        }
    }

    /// An expression whose spans are already file-absolute.
    fn value(
        &mut self,
        expression: &Expression<'_>,
        offset: u32,
        annotation_offset: u32,
        scope: Option<&TemplateScope>,
    ) {
        let mut names = NameVisitor::new(self.source, offset, annotation_offset);
        let mut visitor = ReferenceVisitor::new(offset, annotation_offset);
        let walked = leased_span_walk(self.source, expression.span(), || {
            visitor.visit_expression(expression);
            names.visit_expression(expression);
        });
        self.record(walked, visitor, names, scope);
    }

    /// Read the expression written at `span`.
    pub(crate) fn expression_at(
        &mut self,
        span: Span,
        scope: Option<&TemplateScope>,
        role: ExpressionRole,
    ) {
        let written = span.slice(self.source);
        let text = written.trim();
        if text.is_empty() {
            return;
        }
        let offset = span.start + (written.len() - written.trim_start().len()) as u32;
        let allocator = Allocator::default();
        let Ok(expression) = Parser::new(&allocator, text, SourceType::ts()).parse_expression()
        else {
            self.unread.push(span);
            return;
        };
        let mut names = NameVisitor::new(self.source, offset, offset);
        let mut visitor = ReferenceVisitor::new(offset, offset);
        match role {
            ExpressionRole::Read => {}
            ExpressionRole::Written => visitor.mark(&expression, RawIdentifierAccess::Write),
            ExpressionRole::NamesItsTarget => {
                // Without the spaces of `{ title }`: the marks are compared with
                // the name's own span.
                let name = expression.span();
                let name = Span::new(offset + name.start, offset + name.end);
                visitor.shorthand_at.insert(name.start);
                names.names.shared.push(name);
            }
        }
        let region = oxc_span::Span::new(offset, offset + text.len() as u32);
        let walked = leased_span_walk(self.source, region, || {
            visitor.visit_expression(&expression);
            names.visit_expression(&expression);
        });
        self.record(walked, visitor, names, scope);
    }

    /// The names the binding patterns at `span` declare: one pattern, or a
    /// parameter list written without its parentheses.
    pub(crate) fn names_of_patterns(&mut self, span: Span) -> Vec<DeclaredName> {
        self.with_patterns(span, |inventory, params, offset| {
            let walked = leased_span_walk(inventory.source, oxc_region(span), || {
                let mut names = Vec::new();
                for param in &params.items {
                    push_names(&param.pattern, offset, &mut names);
                }
                if let Some(rest) = &params.rest {
                    push_names(&rest.rest.argument, offset, &mut names);
                }
                names
            });
            inventory.declared(walked)
        })
        .unwrap_or_default()
    }

    /// Read what the binding patterns at `span` refer to: defaults, computed
    /// keys and types.
    pub(crate) fn references_of_patterns(&mut self, span: Span, scope: Option<&TemplateScope>) {
        self.with_patterns(span, |inventory, params, offset| {
            let mut names = NameVisitor::new(inventory.source, offset, offset);
            let mut visitor = ReferenceVisitor::new(offset, offset);
            visitor.root_declares = false;
            let walked = leased_span_walk(inventory.source, oxc_region(span), || {
                visitor.visit_formal_parameters(params);
                names.visit_formal_parameters(params);
            });
            inventory.record(walked, visitor, names, scope);
        });
    }

    /// The names the declarators at `span` declare (`x = 1` of
    /// `{@const x = 1}`).
    pub(crate) fn names_of_declarators(&mut self, span: Span) -> Vec<DeclaredName> {
        self.with_declarators(span, |inventory, declaration, offset| {
            let walked = leased_span_walk(inventory.source, oxc_region(span), || {
                let mut names = Vec::new();
                for declarator in &declaration.declarations {
                    push_names(&declarator.id, offset, &mut names);
                }
                names
            });
            inventory.declared(walked)
        })
        .unwrap_or_default()
    }

    /// Read what the declarators at `span` refer to.
    pub(crate) fn references_of_declarators(&mut self, span: Span, scope: Option<&TemplateScope>) {
        self.with_declarators(span, |inventory, declaration, offset| {
            let mut names = NameVisitor::new(inventory.source, offset, offset);
            let mut visitor = ReferenceVisitor::new(offset, offset);
            visitor.root_declares = false;
            let walked = leased_span_walk(inventory.source, oxc_region(span), || {
                visitor.visit_variable_declaration(declaration);
                names.visit_variable_declaration(declaration);
            });
            inventory.record(walked, visitor, names, scope);
        });
    }

    /// Record a name the markup spells outside every expression, as the
    /// shorthand `bind:value` and the action of `use:tooltip`.
    pub(crate) fn name_at(
        &mut self,
        span: Span,
        access: RawIdentifierAccess,
        shorthand: bool,
        scope: Option<&TemplateScope>,
    ) {
        let name = span.slice(self.source);
        if name.is_empty() {
            return;
        }
        self.written_name(span, shorthand);
        self.references.push(RawIdentifierReference {
            declaration: TemplateScope::declaration_of(scope, name),
            name: name.to_string(),
            span,
            access,
            shorthand,
        });
    }

    /// Note what the markup writes at `span` outside every expression: a tag,
    /// an attribute, the value it is given as text. Only one whole name
    /// counts. `shared` if it stands for two things.
    pub(crate) fn written_name(&mut self, span: Span, shared: bool) {
        let written = self.source.get(span.start as usize..span.end as usize);
        if shared {
            self.names.shared.push(span);
        } else if written.is_some_and(|name| is_name(name) && !is_given_member(name)) {
            self.names.single.push(span);
        }
    }

    /// Note each part of the dotted name at `span`, as the tag `<form.Field>`.
    pub(crate) fn written_path(&mut self, span: Span) {
        let mut start = span.start;
        for part in span.slice(self.source).split('.') {
            let end = start + part.len() as u32;
            self.written_name(Span::new(start, end), false);
            start = end + 1;
        }
    }

    /// Note the names an element's own tags spell.
    pub(crate) fn names_of_tags(&mut self, element: &ElementNode) {
        let open = &element.tag_open;
        self.written_path(Span::new(open.start + 1, open.name_end));
        if let Some(close) = &element.tag_close {
            // After `</`.
            self.written_path(Span::new(close.start + 2, close.name_end));
        }
        let condition = element
            .v_condition
            .as_ref()
            .map(|condition| &condition.prop);
        let props = element.props.iter().chain(condition);
        // The `.` of `#item.name` is part of the slot's name.
        let slot = element
            .v_slot
            .as_ref()
            .filter(|slot| slot.modifiers.is_empty());
        let single = [&element.v_for, &element.v_once, &element.v_ref]
            .map(Option::as_ref)
            .into_iter()
            .chain([slot]);
        for prop in props.chain(single.flatten()) {
            self.names_of_attribute(prop);
        }
    }

    fn names_of_attribute(&mut self, prop: &NodeProp) {
        if prop.is_directive {
            // The expressions are read where they are parsed.
            if let (Some(start), Some(end), false) =
                (prop.arg_start, prop.arg_end, prop.is_dynamic == Some(true))
            {
                // `v-model:open` names the prop and the event `update:open`.
                let is_model = prop.kind(self.source.as_bytes())
                    == DirectiveKind::Builtin(BuiltinDirective::Model);
                self.written_name(Span::new(start, end), is_model);
            }
            for modifier in &prop.modifiers {
                self.written_name(*modifier, false);
            }
            return;
        }
        self.written_name(Span::new(prop.start, prop.name_end), false);
        if let (Some(start), Some(end)) = (prop.value_start, prop.value_end) {
            self.written_name(Span::new(start, end), false);
        }
    }

    /// Run `read` on the patterns at `span`, parsed as a parameter list, with
    /// the offset that makes their spans file-absolute.
    fn with_patterns<R>(
        &mut self,
        span: Span,
        read: impl FnOnce(&mut Self, &FormalParameters<'_>, u32) -> R,
    ) -> Option<R> {
        const OPEN: &str = "(";
        let written = span.slice(self.source);
        if written.trim().is_empty() {
            return None;
        }
        let allocator = Allocator::default();
        let text = format!("{OPEN}{written}\n)=>{{}}");
        let parsed = Parser::new(&allocator, &text, SourceType::ts()).parse_expression();
        match (parsed, span.start.checked_sub(OPEN.len() as u32)) {
            (Ok(Expression::ArrowFunctionExpression(arrow)), Some(offset)) => {
                Some(read(self, &arrow.params, offset))
            }
            _ => {
                self.unread.push(span);
                None
            }
        }
    }

    /// The same for the declarators of a `let`.
    fn with_declarators<R>(
        &mut self,
        span: Span,
        read: impl FnOnce(&mut Self, &VariableDeclaration<'_>, u32) -> R,
    ) -> Option<R> {
        const OPEN: &str = "let ";
        let written = span.slice(self.source);
        if written.trim().is_empty() {
            return None;
        }
        let allocator = Allocator::default();
        let text = format!("{OPEN}{written}\n;");
        let parsed = Parser::new(&allocator, &text, SourceType::ts()).parse();
        match (
            parsed.diagnostics.is_empty(),
            parsed.program.body.first(),
            span.start.checked_sub(OPEN.len() as u32),
        ) {
            (true, Some(Statement::VariableDeclaration(declaration)), Some(offset)) => {
                Some(read(self, declaration, offset))
            }
            _ => {
                self.unread.push(span);
                None
            }
        }
    }

    /// The names a walk found. One refused its stack found none: the
    /// inventory is incomplete.
    fn declared(
        &mut self,
        walked: Result<Vec<DeclaredName>, StackUnavailable>,
    ) -> Vec<DeclaredName> {
        walked.unwrap_or_else(|_| {
            self.incomplete = true;
            Vec::new()
        })
    }

    /// Keep what a walk found.
    fn record(
        &mut self,
        walked: Result<(), StackUnavailable>,
        visitor: ReferenceVisitor,
        names: NameVisitor<'_>,
        scope: Option<&TemplateScope>,
    ) {
        // A walk refused its stack reads nothing: the inventory is incomplete.
        if walked.is_err() {
            self.incomplete = true;
            return;
        }
        visitor.resolve_into(scope, &mut self.references);
        self.names.single.extend(names.names.single);
        self.names.shared.extend(names.names.shared);
    }
}

fn oxc_region(span: Span) -> oxc_span::Span {
    oxc_span::Span::new(span.start, span.end)
}

/// The properties the parameters of a `v-slot` take from what the slot hands
/// over, which is the first of them. Deeper keys belong to a property's value.
fn slot_properties(params: &FormalParameters<'_>) -> Vec<RawSlotName> {
    let Some(BindingPattern::ObjectPattern(pattern)) =
        params.items.first().map(|first| &first.pattern)
    else {
        return Vec::new();
    };
    let keys = pattern.properties.iter().map(|property| &property.key);
    keys.filter_map(|key| {
        let span = key.span();
        Some(RawSlotName {
            span: Span::new(span.start, span.end),
            property: Some(key.static_name()?.into_owned()),
        })
    })
    .collect()
}

/// Add every name `pattern` declares, `offset` making its span file-absolute.
fn push_names(pattern: &BindingPattern<'_>, offset: u32, names: &mut Vec<DeclaredName>) {
    // A shorthand property spells its key and the name in one place.
    let mut shorthands = ReferenceVisitor::new(offset, offset);
    shorthands.visit_binding_pattern(pattern);
    names.extend(pattern.get_binding_identifiers().into_iter().map(|name| {
        let span = Span::new(name.span.start + offset, name.span.end + offset);
        DeclaredName {
            name: name.name.to_string(),
            span,
            shorthand: shorthands.shorthand_at.contains(&span.start),
        }
    }));
}

/// A lexical scope inside one expression.
struct ExpressionScope {
    parent: Option<usize>,
    /// Whether a `var` declared below lands here.
    holds_var: bool,
    names: FxHashMap<String, Span>,
}

struct PendingReference {
    name: String,
    span: Span,
    access: RawIdentifierAccess,
    scope: usize,
}

/// One pass over an expression. Declarations may follow their uses, so
/// references resolve only after the walk.
struct ReferenceVisitor {
    /// Added to a span to make it file-absolute.
    offset: u32,
    /// The same for the inside of a type annotation, which some retained
    /// trees leave relative to their own parse.
    annotation_offset: u32,
    scopes: Vec<ExpressionScope>,
    current: usize,
    /// Accesses decided by an enclosing node, by unshifted start.
    accesses: FxHashMap<u32, RawIdentifierAccess>,
    /// Identifiers that declare although the tree spells them as references,
    /// by file-absolute start.
    declared_at: FxHashSet<u32>,
    /// The identifiers that are also the key of their property, by
    /// file-absolute start.
    shorthand_at: FxHashSet<u32>,
    /// Whether a binding outside every nested scope is an expression local.
    /// Slot parameters are declared by the template scope instead.
    root_declares: bool,
    /// The pattern being walked belongs to a `var` declaration.
    in_var_pattern: bool,
    in_type_name: bool,
    pending: Vec<PendingReference>,
}

impl ReferenceVisitor {
    fn new(offset: u32, annotation_offset: u32) -> Self {
        Self {
            offset,
            annotation_offset,
            scopes: vec![ExpressionScope {
                parent: None,
                holds_var: true,
                names: FxHashMap::default(),
            }],
            current: 0,
            accesses: FxHashMap::default(),
            declared_at: FxHashSet::default(),
            shorthand_at: FxHashSet::default(),
            root_declares: true,
            in_var_pattern: false,
            in_type_name: false,
            pending: Vec::new(),
        }
    }

    fn absolute(&self, span: oxc_span::Span) -> Span {
        Span::new(span.start + self.offset, span.end + self.offset)
    }

    /// Record how the identifier `expression` boils down to is used. Any
    /// other expression keeps the accesses its own parts have.
    fn mark(&mut self, expression: &Expression<'_>, access: RawIdentifierAccess) {
        if let Expression::Identifier(identifier) = expression.get_inner_expression() {
            self.accesses.insert(identifier.span.start, access);
        }
    }

    fn declare(&mut self, scope: usize, identifier: &BindingIdentifier<'_>) {
        if scope == 0 && !self.root_declares {
            return;
        }
        let span = self.absolute(identifier.span);
        self.scopes[scope]
            .names
            .entry(identifier.name.to_string())
            .or_insert(span);
    }

    fn var_scope(&self) -> usize {
        let mut scope = self.current;
        while !self.scopes[scope].holds_var {
            match self.scopes[scope].parent {
                Some(parent) => scope = parent,
                None => break,
            }
        }
        scope
    }

    fn resolve_into(
        self,
        template: Option<&TemplateScope>,
        references: &mut Vec<RawIdentifierReference>,
    ) {
        let Self {
            scopes,
            pending,
            shorthand_at,
            ..
        } = self;
        references.extend(pending.into_iter().map(|reference| {
            let mut scope = Some(reference.scope);
            let mut local = None;
            while let Some(index) = scope {
                if let Some(span) = scopes[index].names.get(&reference.name) {
                    local = Some(RawTemplateDeclaration {
                        kind: RawTemplateDeclarationKind::ExpressionLocal,
                        span: *span,
                        shorthand: shorthand_at.contains(&span.start),
                    });
                    break;
                }
                scope = scopes[index].parent;
            }
            RawIdentifierReference {
                declaration: local
                    .or_else(|| TemplateScope::declaration_of(template, &reference.name)),
                name: reference.name,
                span: reference.span,
                access: reference.access,
                shorthand: shorthand_at.contains(&reference.span.start),
            }
        }));
    }
}

impl<'a> Visit<'a> for ReferenceVisitor {
    fn enter_scope(&mut self, flags: ScopeFlags, _scope_id: &std::cell::Cell<Option<ScopeId>>) {
        self.scopes.push(ExpressionScope {
            parent: Some(self.current),
            holds_var: flags.is_var(),
            names: FxHashMap::default(),
        });
        self.current = self.scopes.len() - 1;
    }

    fn leave_scope(&mut self) {
        self.current = self.scopes[self.current].parent.unwrap_or(0);
    }

    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        if it.shorthand {
            let key = self.absolute(it.key.span());
            self.shorthand_at.insert(key.start);
        }
        walk::walk_object_property(self, it);
    }

    fn visit_binding_property(&mut self, it: &BindingProperty<'a>) {
        if it.shorthand {
            let key = self.absolute(it.key.span());
            self.shorthand_at.insert(key.start);
        }
        walk::walk_binding_property(self, it);
    }

    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        let scope = if self.in_var_pattern {
            self.var_scope()
        } else {
            self.current
        };
        self.declare(scope, it);
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        for declarator in &it.declarations {
            let outer = std::mem::replace(
                &mut self.in_var_pattern,
                it.kind == VariableDeclarationKind::Var,
            );
            self.visit_binding_pattern(&declarator.id);
            self.in_var_pattern = outer;
            if let Some(annotation) = &declarator.type_annotation {
                self.visit_ts_type_annotation(annotation);
            }
            if let Some(init) = &declarator.init {
                self.visit_expression(init);
            }
        }
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if it.r#type == FunctionType::FunctionDeclaration {
            if let Some(id) = &it.id {
                self.declare(self.current, id);
            }
        }
        // A default inside a `var` pattern may hold a whole function.
        let outer = std::mem::replace(&mut self.in_var_pattern, false);
        walk::walk_function(self, it, flags);
        self.in_var_pattern = outer;
    }

    fn visit_arrow_function_expression(&mut self, it: &oxc_ast::ast::ArrowFunctionExpression<'a>) {
        let outer = std::mem::replace(&mut self.in_var_pattern, false);
        walk::walk_arrow_function_expression(self, it);
        self.in_var_pattern = outer;
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        let outer = std::mem::replace(&mut self.in_var_pattern, false);
        if it.r#type == ClassType::ClassExpression {
            // The tree walk declares a class name around the class; the name
            // of a class expression is visible only inside it.
            self.enter_scope(ScopeFlags::empty(), &it.scope_id);
            walk::walk_class(self, it);
            self.leave_scope();
        } else {
            walk::walk_class(self, it);
        }
        self.in_var_pattern = outer;
    }

    fn visit_ts_type_annotation(&mut self, it: &TSTypeAnnotation<'a>) {
        let outer = std::mem::replace(&mut self.offset, self.annotation_offset);
        walk::walk_ts_type_annotation(self, it);
        self.offset = outer;
    }

    fn visit_ts_type_name(&mut self, it: &TSTypeName<'a>) {
        let outer = std::mem::replace(&mut self.in_type_name, true);
        walk::walk_ts_type_name(self, it);
        self.in_type_name = outer;
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        self.mark(&it.callee, RawIdentifierAccess::Call);
        walk::walk_call_expression(self, it);
    }

    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        self.mark(&it.callee, RawIdentifierAccess::Call);
        walk::walk_new_expression(self, it);
    }

    fn visit_tagged_template_expression(&mut self, it: &TaggedTemplateExpression<'a>) {
        self.mark(&it.tag, RawIdentifierAccess::Call);
        walk::walk_tagged_template_expression(self, it);
    }

    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        match it {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(identifier) => {
                self.accesses
                    .insert(identifier.span.start, RawIdentifierAccess::Write);
            }
            other => {
                if let Some(expression) = other.get_expression() {
                    self.mark(expression, RawIdentifierAccess::Write);
                }
            }
        }
        walk::walk_simple_assignment_target(self, it);
    }

    fn visit_assignment_target_property_identifier(
        &mut self,
        it: &AssignmentTargetPropertyIdentifier<'a>,
    ) {
        self.accesses
            .insert(it.binding.span.start, RawIdentifierAccess::Write);
        let name = self.absolute(it.binding.span);
        self.shorthand_at.insert(name.start);
        walk::walk_assignment_target_property_identifier(self, it);
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        let span = self.absolute(it.span);
        // `as const` is spelled as a reference to a type named `const`.
        if self.declared_at.contains(&span.start) || (self.in_type_name && it.name == "const") {
            return;
        }
        let access = if self.in_type_name {
            RawIdentifierAccess::Type
        } else {
            self.accesses
                .get(&it.span.start)
                .copied()
                .unwrap_or(RawIdentifierAccess::Read)
        };
        self.pending.push(PendingReference {
            name: it.name.to_string(),
            span,
            access,
            scope: self.current,
        });
    }
}

#[cfg(test)]
#[path = "template_identifiers_tests.rs"]
mod tests;
