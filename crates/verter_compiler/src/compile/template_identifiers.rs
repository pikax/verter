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
//! The walk reads the retained expression syntax trees, so no text is
//! searched and no expression is parsed again.

use std::rc::Rc;

use oxc_ast::ast::{
    AssignmentTargetPropertyIdentifier, BindingIdentifier, CallExpression, Class, ClassType,
    Expression, Function, FunctionType, IdentifierReference, NewExpression, SimpleAssignmentTarget,
    TSTypeAnnotation, TSTypeName, TaggedTemplateExpression, VariableDeclaration,
    VariableDeclarationKind,
};
use oxc_ast_visit::{walk, Visit};
use oxc_span::GetSpan;
use oxc_syntax::scope::{ScopeFlags, ScopeId};
use rustc_hash::{FxHashMap, FxHashSet};
use verter_parser::oxc_parse::{leased_program_walk, leased_span_walk, StackUnavailable};

use crate::ast::types::ElementNode;
use crate::common::Span;
use crate::template::oxc::types::{OxcParsedElement, OxcParsedExpression};
use crate::template::vue_syntax::camelize;
use crate::types::{BuiltinDirective, DirectiveKind};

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
    /// An alias of a `v-for`.
    ForAlias,
    /// A parameter of a `v-slot`.
    SlotParameter,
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
    /// `None` when no scope of the template declares the name.
    pub declaration: Option<RawTemplateDeclaration>,
}

/// The names one element declares for the scopes below it.
#[derive(Debug)]
pub(super) struct TemplateScope {
    parent: Option<Rc<TemplateScope>>,
    kind: RawTemplateDeclarationKind,
    names: Vec<(String, Span)>,
}

impl TemplateScope {
    /// `parent` extended by the names `locals` cover; `parent` itself when
    /// there are none.
    fn extend(
        parent: Option<Rc<Self>>,
        kind: RawTemplateDeclarationKind,
        locals: &[Span],
        source: &str,
    ) -> Option<Rc<Self>> {
        if locals.is_empty() {
            return parent;
        }
        Some(Rc::new(Self {
            parent,
            kind,
            names: locals
                .iter()
                .map(|span| (span.slice(source).to_string(), *span))
                .collect(),
        }))
    }

    fn declaration_of(mut scope: Option<&Self>, name: &str) -> Option<RawTemplateDeclaration> {
        while let Some(current) = scope {
            if let Some((_, span)) = current.names.iter().find(|(local, _)| local == name) {
                return Some(RawTemplateDeclaration {
                    kind: current.kind,
                    span: *span,
                });
            }
            scope = current.parent.as_deref();
        }
        None
    }
}

/// Collects the identifier references of one template.
pub(super) struct IdentifierInventory<'s> {
    source: &'s str,
    references: Vec<RawIdentifierReference>,
    /// An expression could not be walked, so names are missing.
    incomplete: bool,
}

impl<'s> IdentifierInventory<'s> {
    pub(super) fn new(source: &'s str) -> Self {
        Self {
            source,
            references: Vec::new(),
            incomplete: false,
        }
    }

    /// The references in source order, and whether any expression was left
    /// out of them.
    pub(super) fn finish(mut self) -> (Vec<RawIdentifierReference>, bool) {
        self.references
            .sort_by_key(|reference| (reference.span.start, reference.span.end));
        (self.references, self.incomplete)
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
            inner = TemplateScope::extend(
                outer,
                RawTemplateDeclarationKind::ForAlias,
                &v_for.parsed.locals,
                self.source,
            );
            if let Some(left) = &result.left {
                // The aliases are parsed as an expression: a name standing at
                // an alias span declares, everything else (a default, a
                // computed key) refers.
                let mut visitor = ReferenceVisitor::new(0, result.left_offset);
                visitor.declared_at = v_for.parsed.locals.iter().map(|span| span.start).collect();
                let walked = leased_span_walk(self.source, left.span(), || {
                    visitor.visit_expression(left);
                });
                self.record(walked, visitor, inner.as_deref());
            }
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
        let children = TemplateScope::extend(
            inner,
            RawTemplateDeclarationKind::SlotParameter,
            &v_slot.parsed.locals,
            self.source,
        );
        if let (Some(params), Some(value_start)) = (
            v_slot.parsed.params(),
            element.v_slot.as_ref().and_then(|prop| prop.value_start),
        ) {
            // Parameter positions are file-absolute; the inside of a type
            // annotation still counts from the parsed `(` wrapper.
            let wrapper = v_slot.parsed.offset();
            let mut visitor =
                ReferenceVisitor::new(0, value_start.checked_sub(wrapper).unwrap_or(value_start));
            visitor.root_declares = false;
            let walked = leased_span_walk(self.source, params.span, || {
                visitor.visit_formal_parameters(params);
            });
            self.record(walked, visitor, children.as_deref());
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
            self.references.push(RawIdentifierReference {
                declaration: TemplateScope::declaration_of(scope, &name),
                name,
                span,
                access: RawIdentifierAccess::Read,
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
            let mut visitor = ReferenceVisitor::new(parsed.offset, parsed.offset);
            if writes_root {
                visitor.mark(expression, RawIdentifierAccess::Write);
            }
            let relative = expression.span();
            let span =
                oxc_span::Span::new(parsed.offset + relative.start, parsed.offset + relative.end);
            let walked = leased_span_walk(self.source, span, || {
                visitor.visit_expression(expression);
            });
            self.record(walked, visitor, scope);
        } else if let Some(program) = parsed.statements {
            let mut visitor = ReferenceVisitor::new(parsed.offset, parsed.offset);
            let walked = leased_program_walk(program, || visitor.visit_program(program));
            self.record(walked, visitor, scope);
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
        let mut visitor = ReferenceVisitor::new(offset, annotation_offset);
        let walked = leased_span_walk(self.source, expression.span(), || {
            visitor.visit_expression(expression);
        });
        self.record(walked, visitor, scope);
    }

    /// Keep what a walk found.
    fn record(
        &mut self,
        walked: Result<(), StackUnavailable>,
        visitor: ReferenceVisitor,
        scope: Option<&TemplateScope>,
    ) {
        // A walk refused its stack reads nothing: the inventory is incomplete.
        if walked.is_err() {
            self.incomplete = true;
            return;
        }
        visitor.resolve_into(scope, &mut self.references);
    }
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
            scopes, pending, ..
        } = self;
        references.extend(pending.into_iter().map(|reference| {
            let mut scope = Some(reference.scope);
            let mut local = None;
            while let Some(index) = scope {
                if let Some(span) = scopes[index].names.get(&reference.name) {
                    local = Some(RawTemplateDeclaration {
                        kind: RawTemplateDeclarationKind::ExpressionLocal,
                        span: *span,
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
