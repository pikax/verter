//! The text of a `<script setup>` macro argument, as the module evaluates it.
//!
//! Script codegen writes a macro's argument into the component's options, above
//! `setup()`. Its types are gone by then in a JavaScript output, and a constant
//! of `setup()` it reads is bound around it: `((KEY) => (KEY + 1))('a')`. The
//! declaration itself stays where the author wrote it, and its name reaches no
//! other code of the module.

use oxc_allocator::Allocator;
use oxc_ast::ast::{BindingPattern, Expression, ObjectPropertyKind, Statement, TSEnumDeclaration};
use oxc_span::GetSpan;
use rustc_hash::FxHashMap;

use super::prepared::{PreparedScript, PreparedSetup};
use crate::code_transform::CodeTransform;
use crate::common::Span;
use crate::strip_types::typescript::{strip_enum_members, strip_typescript_from_expression, Enums};

/// The argument text of one component's macros. Every span is relative to the
/// script's content.
pub(super) struct MacroText<'t> {
    content_str: &'t str,
    /// The text without its types; nothing when the output keeps them.
    stripped: Option<StrippedSections>,
    /// Where an argument reads a constant of `setup()`.
    reads: &'t [Span],
    /// The value of each constant read.
    values: FxHashMap<&'t str, String>,
}

/// Type-stripped text by the span of its expression.
type StrippedSections = FxHashMap<(u32, u32), String>;

impl<'t> MacroText<'t> {
    pub(super) fn read(
        prepared: &'t PreparedScript<'_>,
        setup: &'t PreparedSetup<'_>,
        keep_types: bool,
    ) -> Self {
        let content_str = setup.content_str();
        let reads = prepared.macro_scope().constant_reads();
        Self {
            content_str,
            stripped: (!keep_types).then(|| strip_macro_arguments(setup, content_str)),
            reads,
            values: constant_values(setup, reads, keep_types),
        }
    }

    /// The source as the author wrote it.
    pub(super) fn raw(&self, start: u32, end: u32) -> Option<&'t str> {
        self.content_str.get(start as usize..end as usize)
    }

    /// The expression at `span` without its types.
    pub(super) fn authored(&self, span: Span) -> &str {
        self.stripped
            .as_ref()
            .and_then(|sections| sections.get(&(span.start, span.end)))
            .map(String::as_str)
            .unwrap_or(&self.content_str[span.start as usize..span.end as usize])
    }

    /// The expression at `span`, valid outside `setup()`.
    pub(super) fn of(&self, span: Span) -> String {
        self.binding(&[span], self.authored(span).to_owned())
    }

    /// Whether an expression at `span` reads a constant that has to be bound.
    pub(super) fn reads_constant(&self, span: Span) -> bool {
        !self.constants_of(&[span]).is_empty()
    }

    /// The expression `text`, made of the source at `spans`, with the constants
    /// it reads bound around it.
    pub(super) fn binding(&self, spans: &[Span], text: String) -> String {
        let constants = self.constants_of(spans);
        if constants.is_empty() {
            return text;
        }
        let names: Vec<_> = constants.iter().map(|(name, _)| *name).collect();
        let values: Vec<_> = constants.iter().map(|(_, value)| *value).collect();
        format!(
            "/*@__PURE__*/(({}) => ({text}))({})",
            names.join(", "),
            values.join(", ")
        )
    }

    fn constants_of(&self, spans: &[Span]) -> Vec<(&'t str, &str)> {
        let mut found: Vec<(&str, &str)> = Vec::new();
        for read in self.reads {
            let inside = |span: &Span| span.start <= read.start && read.end <= span.end;
            if !spans.iter().any(inside) {
                continue;
            }
            let name = &self.content_str[read.start as usize..read.end as usize];
            if let Some(value) = self.values.get(name) {
                if found.iter().all(|(known, _)| *known != name) {
                    found.push((name, value));
                }
            }
        }
        found
    }
}

/// The value of every constant at `reads`, as an expression. An enum has none
/// when the types are kept: its declaration is at the top of the module then.
fn constant_values<'t>(
    setup: &'t PreparedSetup<'_>,
    reads: &[Span],
    keep_types: bool,
) -> FxHashMap<&'t str, String> {
    let mut values = FxHashMap::default();
    if reads.is_empty() {
        return values;
    }
    let content_str = setup.content_str();
    let name_at = |start: u32, end: u32| &content_str[start as usize..end as usize];
    let is_read = |name: &str| {
        reads
            .iter()
            .any(|read| name_at(read.start, read.end) == name)
    };
    let alloc = Allocator::new();
    let mut enums: Vec<(&str, String)> = Vec::new();
    let mut written = Enums::default();
    for statement in &setup.program().body {
        match statement {
            Statement::VariableDeclaration(declaration) => {
                for declarator in &declaration.declarations {
                    let (BindingPattern::BindingIdentifier(id), Some(init)) =
                        (&declarator.id, &declarator.init)
                    else {
                        continue;
                    };
                    let name = name_at(id.span.start, id.span.end);
                    if !is_read(name) {
                        continue;
                    }
                    let value = if keep_types {
                        name_at(init.span().start, init.span().end).to_owned()
                    } else {
                        strip_expression_to_string(init, content_str, &alloc)
                    };
                    values.insert(name, value);
                }
            }
            Statement::TSEnumDeclaration(declaration) if !keep_types => {
                let name = name_at(declaration.id.span.start, declaration.id.span.end);
                if !is_read(name) {
                    continue;
                }
                let members = enum_members(declaration, content_str, &alloc, &mut written);
                match enums.iter_mut().find(|(known, _)| *known == name) {
                    Some((_, all)) => all.push_str(&members),
                    None => enums.push((name, members)),
                }
            }
            _ => {}
        }
    }
    values.extend(enums.into_iter().map(|(name, members)| {
        let value = format!("(function ({name}) {{\n{members}  return {name};\n}})({{}})");
        (name, value)
    }));
    values
}

/// Strip the types from every macro argument the component's options take. The
/// macro call is overwritten before the types of the script are stripped, so
/// that pass never sees the text written elsewhere.
fn strip_macro_arguments(setup: &PreparedSetup<'_>, content_str: &str) -> StrippedSections {
    let alloc = Allocator::new();
    let mut sections = StrippedSections::default();
    if let Some(destructure) = setup.props_destructure() {
        for default in destructure.defaults() {
            strip_section(default, content_str, &alloc, &mut sections);
        }
    }
    for statement in &setup.program().body {
        match statement {
            Statement::ExpressionStatement(statement) => {
                strip_call(&statement.expression, content_str, &alloc, &mut sections);
            }
            Statement::VariableDeclaration(declaration) => {
                for declarator in &declaration.declarations {
                    if let Some(init) = &declarator.init {
                        strip_call(init, content_str, &alloc, &mut sections);
                    }
                }
            }
            _ => {}
        }
    }
    sections
}

/// Strip the arguments of one top-level macro call. `defineProps`,
/// `defineEmits` and `defineOptions` give their argument as a whole;
/// `defineModel` and `withDefaults` an object as a whole or by property.
fn strip_call(
    expression: &Expression<'_>,
    content_str: &str,
    alloc: &Allocator,
    sections: &mut StrippedSections,
) {
    let Expression::CallExpression(call) = expression.get_inner_expression() else {
        return;
    };
    let Expression::Identifier(callee) = &call.callee else {
        return;
    };
    let arguments = call
        .arguments
        .iter()
        .map(|argument| argument.as_expression());
    match callee.name.as_str() {
        "defineOptions" | "defineProps" | "defineEmits" => {
            for argument in arguments.take(1).flatten() {
                strip_section(argument, content_str, alloc, sections);
            }
        }
        "defineModel" => {
            for argument in arguments.flatten() {
                let argument = argument.get_inner_expression();
                strip_object(argument, content_str, alloc, sections);
            }
        }
        "withDefaults" => {
            for argument in arguments.skip(1).take(1).flatten() {
                strip_object(argument, content_str, alloc, sections);
            }
        }
        _ => {}
    }
}

/// The expression as a whole and, of an object, every value.
fn strip_object(
    expression: &Expression<'_>,
    content_str: &str,
    alloc: &Allocator,
    sections: &mut StrippedSections,
) {
    strip_section(expression, content_str, alloc, sections);
    if let Expression::ObjectExpression(object) = expression {
        for property in &object.properties {
            if let ObjectPropertyKind::ObjectProperty(property) = property {
                strip_section(&property.value, content_str, alloc, sections);
            }
        }
    }
}

fn strip_section(
    expression: &Expression<'_>,
    content_str: &str,
    alloc: &Allocator,
    sections: &mut StrippedSections,
) {
    let span = expression.span();
    sections
        .entry((span.start, span.end))
        .or_insert_with(|| strip_expression_to_string(expression, content_str, alloc));
}

/// The expression as plain JavaScript, through the visitor the whole script
/// goes through.
fn strip_expression_to_string<'a>(
    expression: &Expression<'_>,
    content_str: &'a str,
    alloc: &'a Allocator,
) -> String {
    verter_audit::specialise!(crate::code_transform::installed_capture_mode() => M, {
        let mut ct = CodeTransform::<M>::new_in(content_str, alloc);
        strip_typescript_from_expression(expression, &mut ct, 0, content_str);
        region(&ct.build_string(), content_str, expression.span()).to_owned()
    })
}

/// The statements that write an enum's members to the object of its name.
/// `written` are the enums before it.
fn enum_members<'a>(
    declaration: &TSEnumDeclaration<'_>,
    content_str: &'a str,
    alloc: &'a Allocator,
    written: &mut Enums,
) -> String {
    verter_audit::specialise!(crate::code_transform::installed_capture_mode() => M, {
        let mut ct = CodeTransform::<M>::new_in(content_str, alloc);
        strip_enum_members(declaration, &mut ct, content_str, written);
        region(&ct.build_string(), content_str, declaration.span).to_owned()
    })
}

/// What `span` of the source became in `output`. Every edit falls inside the
/// span, so the unchanged text around it bounds the region exactly.
fn region<'o>(output: &'o str, source: &str, span: oxc_span::Span) -> &'o str {
    let tail = source.len() - span.end as usize;
    &output[span.start as usize..output.len() - tail]
}
