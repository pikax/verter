//! The names a piece of script holds, each where it is written.
//!
//! Whoever replaces the bytes of a name has to know that they are that name
//! and nothing else. Only the parser can tell: the `total` of
//! `row['billing.total']` looks like a name and is part of a longer string.
//! So this collects what the syntax tree calls a name, and whatever is not
//! among them is not one.

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    AssignmentTargetPropertyIdentifier, BindingIdentifier, BindingPattern, BindingProperty,
    ExportSpecifier, FormalParameter, IdentifierName, IdentifierReference, ImportSpecifier,
    JSXIdentifier, JSXNamespacedName, LabelIdentifier, ObjectProperty, PrivateIdentifier, Program,
    StringLiteral, TSTypeAnnotation, TemplateLiteral,
};
use oxc_ast_visit::{walk, Visit};
use oxc_span::{GetSpan, SourceType};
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
    pub names: Names,
}

impl<'s> NameVisitor<'s> {
    #[must_use]
    pub fn new(source: &'s str, offset: u32, annotation_offset: u32) -> Self {
        Self {
            source,
            offset,
            annotation_offset,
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

    /// Add the content of the quotes at `span` where all of it is one name.
    fn add_quoted(&mut self, span: oxc_span::Span, content: &str) {
        if is_name(content) && span.size() >= 2 {
            self.add(oxc_span::Span::new(span.start + 1, span.end - 1), content);
        }
    }

    fn add_shared(&mut self, span: oxc_span::Span) {
        let span = self.absolute(span);
        self.names.shared.push(span);
    }
}

impl<'a> Visit<'a> for NameVisitor<'_> {
    fn visit_identifier_name(&mut self, it: &IdentifierName<'a>) {
        self.add(it.span, it.name.as_str());
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        // `as const` is spelled as a reference to a type named `const`.
        if it.name != "const" {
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
        self.add(it.span, it.name.as_str());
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

    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        if it.shorthand {
            self.add_shared(it.key.span());
        }
        walk::walk_object_property(self, it);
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
