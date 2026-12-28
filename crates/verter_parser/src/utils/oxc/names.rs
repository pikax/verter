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
//! extends nor implements anything.

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    AccessorProperty, AssignmentTargetPropertyIdentifier, BindingIdentifier, BindingPattern,
    BindingProperty, Class, ComputedMemberExpression, Declaration, Decorator, ExportDeclaration,
    ExportDefaultDeclaration, ExportDefaultDeclarationKind, ExportSpecifier, Expression,
    FormalParameter, FunctionBody, IdentifierName, IdentifierReference, ImportAttribute,
    ImportSpecifier, JSXIdentifier, JSXNamespacedName, LabelIdentifier, MethodDefinition,
    ObjectProperty, PrivateIdentifier, Program, PropertyDefinition, PropertyKey, StaticBlock,
    StaticMemberExpression, StringLiteral, TSInterfaceDeclaration, TSMethodSignature,
    TSPropertySignature, TSTypeAnnotation, TemplateLiteral, VariableDeclaration,
    VariableDeclarationKind,
};
use oxc_ast_visit::{walk, Visit};
use oxc_span::{GetSpan, SourceType};
use oxc_syntax::scope::ScopeFlags;
use verter_span::Span;

use super::vue::parse_generic;
use crate::oxc_parse::{leased_program_walk, leased_span_walk, with_program_stack, Parser};

/// The names of one text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Names {
    /// Each stands for one thing. A string or an attribute that is one name
    /// counts, without its quotes.
    pub single: Vec<Span>,
    /// Each stands for two things: `{ title }` names a property and a
    /// variable, `import { title }` the export of a module and the binding
    /// for it, `constructor(readonly title)` a parameter and a property.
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

/// The names of the script at `span` of `source`. Where it does not parse,
/// those of the part that does.
#[must_use]
pub fn names_of_script(source: &str, span: Span, jsx: bool) -> Names {
    let Some(text) = source.get(span.start as usize..span.end as usize) else {
        return Names::default();
    };
    let source_type = if jsx {
        SourceType::tsx()
    } else {
        SourceType::ts()
    };
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, text, source_type).parse();
    let mut visitor = NameVisitor::new(source, span.start, span.start);
    visitor.typing_comments = Some(TypingComments::of(&parsed.program));
    let walked = leased_program_walk(&parsed.program, || visitor.visit_program(&parsed.program));
    // A walk refused its stack tells nothing.
    walked.map_or_else(|_| Names::default(), |()| visitor.names.sorted())
}

/// The names of `program` that stand for two things (see [`Names::shared`]),
/// in source order. `source` is the text it was parsed from.
#[must_use]
pub fn shared_names(program: &Program<'_>, source: &str) -> Vec<Span> {
    let mut visitor = NameVisitor::new(source, 0, 0);
    with_program_stack(program, || visitor.visit_program(program));
    visitor.names.sorted().shared
}

/// The names of the type parameters at `span` of `source`, written without
/// their angle brackets.
#[must_use]
pub fn names_of_type_parameters(source: &str, span: Span) -> Names {
    let Some(text) = source.get(span.start as usize..span.end as usize) else {
        return Names::default();
    };
    let allocator = Allocator::default();
    let parsed = parse_generic(&allocator, text, span.start);
    let (Some(parameters), Some(offset)) = (
        parsed.type_parameters(),
        span.start.checked_sub(parsed.ast_offset),
    ) else {
        return Names::default();
    };
    let region = oxc_span::Span::new(span.start, span.end);
    let mut visitor = NameVisitor::new(source, offset, offset);
    let walked = leased_span_walk(source, region, || {
        visitor.visit_ts_type_parameter_declaration(parameters);
    });
    walked.map_or_else(|_| Names::default(), |()| visitor.names.sorted())
}

/// Collects the names of the syntax it visits, in the order of the visit.
pub struct NameVisitor<'s> {
    source: &'s str,
    /// Added to a span to make it point into `source`.
    offset: u32,
    /// The same for the inside of a type annotation, which some retained
    /// trees leave relative to their own parse.
    annotation_offset: u32,
    /// `None` where the comments are not known, so any may give a type.
    typing_comments: Option<TypingComments>,
    /// Where the `export` before the declaration that comes next starts.
    exported: Option<u32>,
    /// Whether nothing asks for the keys of an object that comes next.
    unasked: bool,
    /// Whether another type may declare the members that come next as well.
    inherited: bool,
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
            unasked: false,
            inherited: false,
            names: Names::default(),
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

    /// Add the key of a member, unless another type may declare the member as
    /// well. A private name is of its class alone.
    fn add_member_key(&mut self, key: &PropertyKey<'_>) {
        let own = matches!(key, PropertyKey::PrivateIdentifier(_)) || !is_written_key(key);
        if own || !self.inherited {
            self.visit_property_key(key);
        }
    }
}

fn is_module_exports(object: &Expression<'_>, member: &str) -> bool {
    member == "exports"
        && matches!(object, Expression::Identifier(object) if object.name == "module")
}

/// Whether `key` says itself what the property is called.
fn is_written_key(key: &PropertyKey<'_>) -> bool {
    match key.as_expression().map(Expression::get_inner_expression) {
        None => true,
        Some(Expression::StringLiteral(_)) => true,
        Some(Expression::TemplateLiteral(text)) => text.expressions.is_empty(),
        Some(_) => false,
    }
}

/// The comments that give what they stand at or in a type, as those of
/// JavaScript do.
struct TypingComments {
    /// Where each starts, in source order.
    starts: Vec<u32>,
    /// Where the token starts that each stands before, in source order.
    before: Vec<u32>,
    /// The same of those that say what a class implements.
    before_class: Vec<u32>,
}

impl TypingComments {
    fn of(program: &Program<'_>) -> Self {
        let mut found = Self {
            starts: Vec::new(),
            before: Vec::new(),
            before_class: Vec::new(),
        };
        for comment in &program.comments {
            let text = comment.content_span().source_text(program.source_text);
            let has = |tag: &str| {
                text.match_indices(tag).any(|(at, _)| {
                    // `@typedef` is another one.
                    !text[at + tag.len()..].starts_with(|next: char| next.is_ascii_alphanumeric())
                })
            };
            let implements = has("@implements");
            if implements {
                found.before_class.push(comment.attached_to);
            }
            if implements || ["@type", "@satisfies", "@enum"].into_iter().any(has) {
                found.starts.push(comment.span.start);
                found.before.push(comment.attached_to);
            }
        }
        found.before.sort_unstable();
        found.before_class.sort_unstable();
        found
    }

    /// Whether one stands before or in the statement from `start` to `end`.
    fn may_type(&self, start: u32, end: u32) -> bool {
        let next = self.starts.partition_point(|&at| at < start);
        self.starts.get(next).is_some_and(|&at| at < end)
            || self.before.binary_search(&start).is_ok()
    }

    /// Whether one before the class that starts at `start` names a type that
    /// the class implements.
    fn may_implement(&self, start: u32) -> bool {
        self.before_class.binary_search(&start).is_ok()
    }
}

impl<'a> Visit<'a> for NameVisitor<'_> {
    fn visit_identifier_name(&mut self, it: &IdentifierName<'a>) {
        self.add_member(it.span, it.name.as_str());
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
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
            walk::walk_static_member_expression(self, it);
        }
    }

    fn visit_computed_member_expression(&mut self, it: &ComputedMemberExpression<'a>) {
        let member = it.static_property_name();
        if !member.is_some_and(|member| is_module_exports(&it.object, member.as_str())) {
            walk::walk_computed_member_expression(self, it);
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
        walk::walk_export_default_declaration(self, it);
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        let start = self.exported.take().unwrap_or(it.span.start);
        let noted = self.typing_comments.as_ref().is_none_or(|comments| {
            comments.may_implement(start) || comments.may_implement(it.span.start)
        });
        // A type can ask for the class that an expression makes.
        let asked = it.is_expression() && !self.unasked;
        let unasked = std::mem::replace(&mut self.unasked, false);
        let inherited = std::mem::replace(&mut self.inherited, false);
        self.visit_decorators(&it.decorators);
        if let Some(name) = &it.id {
            self.visit_binding_identifier(name);
        }
        if let Some(parameters) = &it.type_parameters {
            self.visit_ts_type_parameter_declaration(parameters);
        }
        if let Some(heritage) = &it.heritage {
            self.visit_class_heritage(heritage);
        }
        self.visit_ts_class_implements_list(&it.implements);
        self.inherited = it.heritage.is_some() || !it.implements.is_empty() || noted || asked;
        self.visit_class_body(&it.body);
        self.inherited = inherited;
        self.unasked = unasked;
    }

    fn visit_ts_interface_declaration(&mut self, it: &TSInterfaceDeclaration<'a>) {
        let inherited = std::mem::replace(&mut self.inherited, false);
        self.visit_binding_identifier(&it.id);
        if let Some(parameters) = &it.type_parameters {
            self.visit_ts_type_parameter_declaration(parameters);
        }
        self.visit_ts_interface_heritages(&it.extends);
        self.inherited = !it.extends.is_empty();
        self.visit_ts_interface_body(&it.body);
        self.inherited = inherited;
    }

    /// What a member does is its own.
    fn visit_function_body(&mut self, it: &FunctionBody<'a>) {
        let inherited = std::mem::replace(&mut self.inherited, false);
        walk::walk_function_body(self, it);
        self.inherited = inherited;
    }

    fn visit_static_block(&mut self, it: &StaticBlock<'a>) {
        let inherited = std::mem::replace(&mut self.inherited, false);
        walk::walk_static_block(self, it);
        self.inherited = inherited;
    }

    fn visit_decorator(&mut self, it: &Decorator<'a>) {
        let inherited = std::mem::replace(&mut self.inherited, false);
        walk::walk_decorator(self, it);
        self.inherited = inherited;
    }

    fn visit_property_definition(&mut self, it: &PropertyDefinition<'a>) {
        self.visit_decorators(&it.decorators);
        self.add_member_key(&it.key);
        if let Some(annotation) = &it.type_annotation {
            self.visit_ts_type_annotation(annotation);
        }
        if let Some(value) = &it.value {
            self.visit_expression(value);
        }
    }

    fn visit_accessor_property(&mut self, it: &AccessorProperty<'a>) {
        self.visit_decorators(&it.decorators);
        self.add_member_key(&it.key);
        if let Some(annotation) = &it.type_annotation {
            self.visit_ts_type_annotation(annotation);
        }
        if let Some(value) = &it.value {
            self.visit_expression(value);
        }
    }

    fn visit_method_definition(&mut self, it: &MethodDefinition<'a>) {
        self.visit_decorators(&it.decorators);
        self.add_member_key(&it.key);
        self.visit_function(&it.value, ScopeFlags::Function);
    }

    fn visit_ts_property_signature(&mut self, it: &TSPropertySignature<'a>) {
        self.add_member_key(&it.key);
        if let Some(annotation) = &it.type_annotation {
            self.visit_ts_type_annotation(annotation);
        }
    }

    fn visit_ts_method_signature(&mut self, it: &TSMethodSignature<'a>) {
        self.add_member_key(&it.key);
        if let Some(parameters) = &it.type_parameters {
            self.visit_ts_type_parameter_declaration(parameters);
        }
        if let Some(this) = &it.this_param {
            self.visit_ts_this_parameter(this);
        }
        self.visit_formal_parameters(&it.params);
        if let Some(annotation) = &it.return_type {
            self.visit_ts_type_annotation(annotation);
        }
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
            self.visit_variable_declarator(declarator);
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

    fn visit_formal_parameter(&mut self, it: &FormalParameter<'a>) {
        if it.accessibility.is_some() || it.readonly || it.r#override {
            if let BindingPattern::BindingIdentifier(name) = &it.pattern {
                self.add_shared(name.span);
            }
        }
        walk::walk_formal_parameter(self, it);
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
