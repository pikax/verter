//! Reactive props destructure: `const { label, step = 1 } = defineProps()`.
//!
//! The names look like locals but stand for props, so a read has to reach the
//! props object each time. Script codegen drops the declaration, writes every
//! read as `__props.<key>`, and gives the defaults to the component's `props`
//! option. The template and CSS lanes read a name that equals its prop as a
//! prop; a renamed prop is a ref over it and a rest name is a proxy over the
//! others, both declared in `setup()`.
//!
//! `withDefaults(defineProps(), …)` turns this off, as it does in Vue: its
//! pattern is an ordinary destructure.

use oxc_ast::ast::{
    BindingPattern, CallExpression, Expression, Ident, PropertyKey, Statement, VariableDeclaration,
};
use oxc_ast::AstKind;
use oxc_semantic::{Scoping, Semantic, SemanticBuilder, SymbolId};
use oxc_span::GetSpan;
use verter_macro_dto::RuntimeConstructor;

use super::macro_text::MacroText;
use super::macros::{js_string_literal, push_runtime_prop_key};
use super::ScriptContext;
use crate::common::Span;
use crate::compile::macro_scope_check::scope_message;
use crate::diagnostics::CompilerErrorCode;
use crate::template::binding::{is_simple_ident, BindingType};
use crate::utils::oxc::vue::{MacroProperty, ScriptItem, ScriptMacro};

/// The one destructured `defineProps()` declaration of a `<script setup>`.
/// Every span is relative to the script's content.
pub(crate) struct PropsDestructure<'alloc> {
    /// The `defineProps()` call.
    pub(super) call: Span,
    declarator: Span,
    /// What goes when the declarator leaves nothing behind: the statement, or
    /// the declarator with one of its commas.
    removable: Span,
    is_only_declarator: bool,
    props: Vec<DestructuredProp<'alloc>>,
    rest: Option<&'alloc str>,
    reads: Vec<PropRead>,
    /// Another name for the props object, when a read stands below a `__props`
    /// of the author's.
    alias: Option<String>,
    problems: Vec<PropsDestructureProblem>,
}

struct DestructuredProp<'alloc> {
    key: String,
    local: &'alloc str,
    default: Option<&'alloc Expression<'alloc>>,
}

struct PropRead {
    prop: usize,
    span: Span,
    /// `{ label }`: the read is also the property's name.
    shorthand: bool,
    /// `__props` means something of the author's here.
    shadowed: bool,
}

/// A use of the pattern that cannot keep its meaning.
pub(crate) struct PropsDestructureProblem {
    pub code: CompilerErrorCode,
    pub message: String,
    pub span: Span,
}

impl DestructuredProp<'_> {
    fn access(&self, object: &str) -> String {
        if is_simple_ident(&self.key) {
            format!("{object}.{}", self.key)
        } else {
            format!("{object}[{}]", js_string_literal(&self.key))
        }
    }

    fn is_renamed(&self) -> bool {
        self.key != self.local
    }
}

impl<'alloc> PropsDestructure<'alloc> {
    /// Read the declaration and every use of its names, or nothing when the
    /// script does not destructure its props.
    pub(super) fn read(
        program: &'alloc oxc_ast::ast::Program<'alloc>,
        items: &[ScriptItem<'alloc>],
    ) -> Option<Self> {
        let (statement, index, call) = program.body.iter().find_map(|statement| {
            let Statement::VariableDeclaration(declaration) = statement else {
                return None;
            };
            declaration
                .declarations
                .iter()
                .enumerate()
                .find_map(|(index, declarator)| {
                    let call = define_props_call(declarator.init.as_ref()?)?;
                    matches!(declarator.id, BindingPattern::ObjectPattern(_)).then_some((
                        &**declaration,
                        index,
                        call,
                    ))
                })
        })?;
        let declarator = &statement.declarations[index];
        let BindingPattern::ObjectPattern(pattern) = &declarator.id else {
            return None;
        };

        let mut found = Self {
            call: span_of(call.span),
            declarator: span_of(declarator.span),
            removable: removable_span(statement, index),
            is_only_declarator: statement.declarations.len() == 1,
            props: Vec::new(),
            rest: None,
            reads: Vec::new(),
            alias: None,
            problems: Vec::new(),
        };
        let mut symbols: Vec<Option<SymbolId>> = Vec::new();
        // Binding the names assigns their symbols, so it comes first.
        let semantic = verter_parser::oxc_parse::with_program_stack(program, || {
            SemanticBuilder::new()
                .with_build_nodes(true)
                .build(program)
                .semantic
        });
        for property in &pattern.properties {
            let Some(key) = property_name(&property.key, property.computed) else {
                found.problem(
                    "defineProps() destructure cannot use computed key.",
                    property.key.span(),
                );
                continue;
            };
            let (target, default) = match &property.value {
                BindingPattern::AssignmentPattern(with_default) => {
                    (&with_default.left, Some(&with_default.right))
                }
                target => (target, None),
            };
            let BindingPattern::BindingIdentifier(local) = target else {
                found.problem(
                    "defineProps() destructure does not support nested patterns.",
                    target.span(),
                );
                continue;
            };
            symbols.push(local.symbol_id.get());
            found.props.push(DestructuredProp {
                key,
                local: local.name.as_str(),
                default,
            });
        }
        if let Some(rest) = &pattern.rest {
            if let BindingPattern::BindingIdentifier(local) = &rest.argument {
                found.rest = Some(local.name.as_str());
            }
        }

        let watchers = vue_watchers(program);
        for (prop, symbol) in symbols.into_iter().enumerate() {
            if let Some(symbol) = symbol {
                found.read_uses(prop, symbol, &semantic, items, &watchers);
            }
        }
        found.reads.sort_by_key(|read| read.span.start);
        if found.reads.iter().any(|read| read.shadowed) {
            found.alias = Some(free_name(semantic.scoping()));
        }
        Some(found)
    }

    fn problem(&mut self, message: impl Into<String>, span: oxc_span::Span) {
        self.problems.push(PropsDestructureProblem {
            code: CompilerErrorCode::XInvalidPropsDestructure,
            message: message.into(),
            span: span_of(span),
        });
    }

    fn read_uses(
        &mut self,
        prop: usize,
        symbol: SymbolId,
        semantic: &Semantic<'alloc>,
        items: &[ScriptItem<'alloc>],
        watchers: &[(SymbolId, &str)],
    ) {
        let scoping = semantic.scoping();
        for reference in scoping.get_resolved_references(symbol) {
            // A name inside a type has no value to redirect.
            if !reference.is_value() || reference.flags().is_value_as_type() {
                continue;
            }
            let nodes = semantic.nodes();
            let span = nodes.get_node(reference.node_id()).kind().span();
            if reference.is_write() {
                self.problem(
                    "Cannot assign to destructured props as they are readonly.",
                    span,
                );
                continue;
            }
            if let Some(macro_name) = self.hoisted_into(span, items) {
                self.problems.push(PropsDestructureProblem {
                    code: CompilerErrorCode::XInvalidMacroScopeReference,
                    message: scope_message(macro_name),
                    span: span_of(span),
                });
                continue;
            }
            let parent = nodes.parent_kind(reference.node_id());
            if let AstKind::CallExpression(call) = parent {
                if let Some(watcher) = watcher_of(call, span, scoping, watchers) {
                    let name = self.props[prop].local;
                    self.problem(
                        format!(
                            "\"{name}\" is a destructured prop and should not be passed directly to {watcher}(). Pass a getter () => {name} instead."
                        ),
                        span,
                    );
                    continue;
                }
            }
            let shorthand = matches!(
                parent,
                AstKind::ObjectProperty(property)
                    if property.shorthand && property.value.span() == span
            );
            self.reads.push(PropRead {
                prop,
                span: span_of(span),
                shorthand,
                shadowed: scoping
                    .find_binding(reference.scope_id(), "__props".into())
                    .is_some(),
            });
        }
    }

    /// The macro whose argument, moved out of `setup()`, holds `span`.
    fn hoisted_into(
        &self,
        span: oxc_span::Span,
        items: &[ScriptItem<'alloc>],
    ) -> Option<&'static str> {
        let holds = |outer: Span| outer.start <= span.start && span.end <= outer.end;
        if holds(self.declarator) {
            return Some("defineProps");
        }
        items.iter().find_map(|item| match item {
            ScriptItem::Macro(ScriptMacro::DefineEmits { span, .. }) if holds(*span) => {
                Some("defineEmits")
            }
            ScriptItem::Macro(ScriptMacro::DefineOptions { span, .. }) if holds(*span) => {
                Some("defineOptions")
            }
            ScriptItem::Macro(ScriptMacro::DefineModel {
                span,
                options_object,
                ..
            }) if holds(*span) => {
                let stays = options_object.as_ref().is_some_and(|options| {
                    // Options read only at run time are also part of the
                    // component, where a function is not run but a value is.
                    let runs_late = |property: &MacroProperty<'_>| {
                        options.static_eligibility.is_eligible() || property.callable.is_some()
                    };
                    options.properties.iter().any(|property| {
                        matches!(property.name, "get" | "set")
                            && holds(property.property_span)
                            && runs_late(property)
                    })
                });
                (!stays).then_some("defineModel")
            }
            _ => None,
        })
    }

    pub(crate) fn problems(&self) -> &[PropsDestructureProblem] {
        &self.problems
    }

    /// The class of a name this pattern declares as a value of its own in
    /// `setup()`; a name that equals its prop has none.
    pub(super) fn local_class(&self, name: &str) -> Option<BindingType> {
        if self.rest == Some(name) {
            return Some(BindingType::SetupReactiveConst);
        }
        self.props
            .iter()
            .any(|prop| prop.is_renamed() && prop.local == name)
            .then_some(BindingType::SetupRef)
    }

    /// The authored default expressions, for the pass that strips types from
    /// text moved out of `setup()`.
    pub(super) fn defaults(&self) -> impl Iterator<Item = &'alloc Expression<'alloc>> + '_ {
        self.props.iter().filter_map(|prop| prop.default)
    }

    /// `default: …` of the prop `key`, whose declared runtime types are
    /// `types`.
    pub(super) fn typed_default(
        &self,
        key: &str,
        types: &[RuntimeConstructor],
        text: &MacroText<'_>,
    ) -> Option<String> {
        let default = self.default_of(key)?;
        let value = text.of(span_of(default.span()));
        // The runtime calls a function default unless the prop is a function.
        let as_is = is_literal(default) || types.contains(&RuntimeConstructor::Function);
        Some(if as_is {
            format!("default: {value}")
        } else {
            format!("default: () => ({value})")
        })
    }

    /// The second argument of `mergeDefaults` for a runtime declaration, whose
    /// prop types are unknown here.
    pub(super) fn runtime_defaults(&self, text: &MacroText<'_>) -> Option<String> {
        let mut entries = Vec::new();
        for prop in &self.props {
            let Some(default) = self.default_of(&prop.key) else {
                continue;
            };
            let value = text.of(span_of(default.span()));
            let mut entry = String::new();
            push_runtime_prop_key(&mut entry, &prop.key);
            entry.push_str(": ");
            if matches!(
                default.get_inner_expression(),
                Expression::FunctionExpression(_)
                    | Expression::ArrowFunctionExpression(_)
                    | Expression::Identifier(_)
            ) {
                // It may be the value itself or a factory: say it is the value.
                entry.push_str(&value);
                entry.push_str(", ");
                push_runtime_prop_key(&mut entry, &format!("__skip_{}", prop.key));
                entry.push_str(": true");
            } else if is_literal(default) {
                entry.push_str(&value);
            } else {
                entry.push_str(&format!("() => ({value})"));
            }
            entries.push(entry);
        }
        (!entries.is_empty()).then(|| format!("{{\n  {}\n}}", entries.join(",\n  ")))
    }

    fn default_of(&self, key: &str) -> Option<&'alloc Expression<'alloc>> {
        self.props
            .iter()
            .rfind(|prop| prop.key == key)
            .and_then(|prop| prop.default)
    }

    /// The declaration as a whole, when nothing of its statement is left.
    pub(super) fn removed_statement(&self) -> Option<Span> {
        let keeps_locals = self.alias.is_some()
            || self.rest.is_some()
            || self.props.iter().any(DestructuredProp::is_renamed);
        (self.is_only_declarator && !keeps_locals).then_some(self.removable)
    }

    /// Replace the declaration and redirect every read.
    pub(super) fn rewrite(&self, content_start: u32, ctx: &mut ScriptContext<'alloc>) {
        let mut locals = Vec::new();
        if let Some(alias) = &self.alias {
            locals.push(format!("{alias} = __props"));
        }
        for prop in self.props.iter().filter(|prop| prop.is_renamed()) {
            locals.push(format!(
                "{} = {}(__props, {})",
                prop.local,
                ctx.helpers.local("_toRef"),
                js_string_literal(&prop.key)
            ));
        }
        if let Some(rest) = self.rest {
            let keys: Vec<_> = self
                .props
                .iter()
                .map(|prop| js_string_literal(&prop.key))
                .collect();
            locals.push(format!(
                "{rest} = {}(__props, [{}])",
                ctx.helpers.local("_createPropsRestProxy"),
                keys.join(", ")
            ));
        }
        let replaced = if locals.is_empty() {
            self.removable
        } else {
            self.declarator
        };
        ctx.out.overwrite(
            content_start + replaced.start,
            content_start + replaced.end,
            &locals.join(", "),
        );

        for read in &self.reads {
            let prop = &self.props[read.prop];
            let object = match &self.alias {
                Some(alias) if read.shadowed => alias,
                _ => "__props",
            };
            let start = content_start + read.span.start;
            if read.shorthand {
                ctx.out.prepend_alloc(start, &format!("{}: ", prop.local));
            }
            if !prop.is_renamed() {
                ctx.out.prepend_alloc(start, &format!("{object}."));
                ctx.out.add_sourcemap_location(start);
            } else {
                ctx.out
                    .overwrite(start, content_start + read.span.end, &prop.access(object));
            }
        }
    }
}

fn span_of(span: oxc_span::Span) -> Span {
    Span::new(span.start, span.end)
}

fn define_props_call<'a>(init: &'a Expression<'a>) -> Option<&'a CallExpression<'a>> {
    match init.get_inner_expression() {
        Expression::CallExpression(call) if matches!(&call.callee, Expression::Identifier(callee) if callee.name == "defineProps") => {
            Some(call)
        }
        _ => None,
    }
}

fn property_name(key: &PropertyKey<'_>, computed: bool) -> Option<String> {
    match key {
        PropertyKey::StringLiteral(_) | PropertyKey::NumericLiteral(_) => {}
        PropertyKey::StaticIdentifier(_) if !computed => {}
        _ => return None,
    }
    key.static_name().map(|name| name.into_owned())
}

fn removable_span(statement: &VariableDeclaration<'_>, index: usize) -> Span {
    let declarations = &statement.declarations;
    let own = declarations[index].span;
    if let Some(next) = declarations.get(index + 1) {
        Span::new(own.start, next.span.start)
    } else if index > 0 {
        Span::new(declarations[index - 1].span.end, own.end)
    } else {
        span_of(statement.span)
    }
}

/// The first `__props_<n>` no name of the script uses.
fn free_name(scoping: &Scoping) -> String {
    let is_used = |name: &str| {
        scoping.symbol_names().any(|used| used == name)
            || scoping
                .root_unresolved_references()
                .contains_key(&Ident::from(name))
    };
    let mut number = 1_u32;
    loop {
        let name = format!("__props_{number}");
        if !is_used(&name) {
            return name;
        }
        number += 1;
    }
}

/// The imported functions that need a source to track, not the value read
/// once, each with Vue's name for it.
fn vue_watchers(program: &oxc_ast::ast::Program<'_>) -> Vec<(SymbolId, &'static str)> {
    use oxc_ast::ast::ImportDeclarationSpecifier;
    program
        .body
        .iter()
        .filter_map(|statement| match statement {
            Statement::ImportDeclaration(import) if import.source.value == "vue" => {
                import.specifiers.as_ref()
            }
            _ => None,
        })
        .flatten()
        .filter_map(|specifier| match specifier {
            ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                let name = match specifier.imported.name().as_str() {
                    "watch" => "watch",
                    "toRef" => "toRef",
                    _ => return None,
                };
                Some((specifier.local.symbol_id.get()?, name))
            }
            _ => None,
        })
        .collect()
}

fn watcher_of<'w>(
    call: &CallExpression<'_>,
    argument: oxc_span::Span,
    scoping: &Scoping,
    watchers: &[(SymbolId, &'w str)],
) -> Option<&'w str> {
    let Expression::Identifier(callee) = &call.callee else {
        return None;
    };
    if call.arguments.first()?.span() != argument {
        return None;
    }
    let called = scoping
        .get_reference(callee.reference_id.get()?)
        .symbol_id()?;
    watchers
        .iter()
        .find(|(watcher, _)| *watcher == called)
        .map(|(_, name)| *name)
}

fn is_literal(expression: &Expression<'_>) -> bool {
    match expression.get_inner_expression() {
        Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::RegExpLiteral(_)
        | Expression::StringLiteral(_) => true,
        // With an expression in it, it is computed for each component.
        Expression::TemplateLiteral(template) => template.expressions.is_empty(),
        _ => false,
    }
}
