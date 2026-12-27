//! Script setup mode parsing.
//!
//! This module handles parsing of `<script setup>` blocks,
//! extracting macros, declarations, and async markers.

#![allow(dead_code)]
#![allow(unused_imports)]
#![allow(unused_variables)]

use oxc_ast::ast::*;
use oxc_span::GetSpan;

use super::macros::{
    detect_macro_kind, is_define_component, MacroArrayArg, MacroArrayElement, MacroDeclarator,
    MacroObjectArg, MacroObjectStaticEligibility, MacroProperty, MacroTypeParams,
    MacroTypePropMember, RuntimeConstructorSyntax, ScriptMacro, VueMacroKind,
};
use super::shared::ScriptParseContext;
use super::types::{
    AsyncKind, CallableParam, CallableShape, DeclarationKind, ScriptAsync, ScriptBinding,
    ScriptDeclaration, ScriptError, ScriptErrorKind, ScriptItem, ScriptTypeDeclaration,
    TypeDeclarationKind,
};
use super::usage::{
    detect_vue_api_call, CallSiteContext, EmitCallUsage, EmitEventName, InjectUsage, LifecycleHook,
    LifecycleUsage, ProvideKey, ProvideKeyKind, ProvideUsage, ReactiveKind, ReactiveStateUsage,
    SyncContextUsage, TemplateUtilUsage, UsageCollector, VueApiCategory, VueApiKind, WatcherUsage,
};
use crate::common::Span;
use crate::utils::oxc::script::export_parts::NamedExportParts;
use verter_type_expr::facts::TypeDependencyPathFact;
use verter_type_expr_oxc::collect_type_dependency_paths;

/// Context for setup script parsing
pub struct SetupContext {
    /// Whether we've seen an await (makes script async)
    pub is_async: bool,
    /// Track if we're inside a function (macros should warn there)
    function_depth: u32,
    /// Track if we're inside a block that shouldn't track declarations
    block_depth: u32,
}

impl Default for SetupContext {
    fn default() -> Self {
        Self::new()
    }
}

impl SetupContext {
    pub fn new() -> Self {
        Self {
            is_async: false,
            function_depth: 0,
            block_depth: 0,
        }
    }

    /// Check if we should track declarations at current depth (top-level only)
    fn should_track_declarations(&self) -> bool {
        self.block_depth == 0
    }

    /// Enter a function body
    pub fn enter_function(&mut self) {
        self.function_depth += 1;
    }

    /// Leave a function body
    pub fn leave_function(&mut self) {
        self.function_depth = self.function_depth.saturating_sub(1);
    }

    /// Enter a block scope
    pub fn enter_block(&mut self) {
        self.block_depth += 1;
    }

    /// Leave a block scope
    pub fn leave_block(&mut self) {
        self.block_depth = self.block_depth.saturating_sub(1);
    }
}

/// Process statements for setup mode and collect items
pub fn process_setup_statements<'a>(
    statements: &'a [Statement<'a>],
    ctx: &ScriptParseContext<'a>,
    setup_ctx: &mut SetupContext,
    items: &mut Vec<ScriptItem<'a>>,
    errors: &mut Vec<ScriptError>,
) {
    for stmt in statements {
        process_setup_statement(stmt, ctx, setup_ctx, items, errors);
    }
}

/// Process a single statement in setup mode
pub fn process_setup_statement<'a>(
    stmt: &'a Statement<'a>,
    ctx: &ScriptParseContext<'a>,
    setup_ctx: &mut SetupContext,
    items: &mut Vec<ScriptItem<'a>>,
    errors: &mut Vec<ScriptError>,
) {
    match stmt {
        // Skip imports - handled separately by shared
        Statement::ImportDeclaration(_) => {}

        // Variable declarations
        Statement::VariableDeclaration(var_decl) => {
            // `declare const/let/var` has no runtime value — treat as type declaration
            if var_decl.declare {
                let name = var_decl
                    .declarations
                    .first()
                    .and_then(|d| extract_binding_name(&d.id));
                items.push(ScriptItem::TypeDeclaration(ScriptTypeDeclaration {
                    span: Span::new(var_decl.span.start, var_decl.span.end),
                    name,
                    kind: TypeDeclarationKind::TypeAlias,
                }));
            } else {
                process_variable_declaration(var_decl, ctx, setup_ctx, items);
            }
        }

        // Function declarations
        Statement::FunctionDeclaration(func) => {
            // `declare function` has no runtime value — treat as type declaration
            if func.declare {
                let name = func.id.as_ref().map(|id| id.name.as_str());
                items.push(ScriptItem::TypeDeclaration(ScriptTypeDeclaration {
                    span: Span::new(func.span.start, func.span.end),
                    name,
                    kind: TypeDeclarationKind::TypeAlias,
                }));
            } else {
                process_function_declaration(func, ctx, setup_ctx, items);
            }
        }

        // Class declarations
        Statement::ClassDeclaration(class) => {
            // `declare class` has no runtime value — treat as type declaration
            if class.declare {
                let name = class.id.as_ref().map(|id| id.name.as_str());
                items.push(ScriptItem::TypeDeclaration(ScriptTypeDeclaration {
                    span: Span::new(class.span.start, class.span.end),
                    name,
                    kind: TypeDeclarationKind::TypeAlias,
                }));
            } else if setup_ctx.should_track_declarations() {
                if let Some(id) = &class.id {
                    items.push(ScriptItem::Declaration(ScriptDeclaration {
                        span: Span::new(class.span.start, class.span.end),
                        name: Some(id.name.as_str()),
                        name_span: Some(Span::new(id.span.start, id.span.end)),
                        kind: DeclarationKind::Class,
                        is_ref_like: false,
                        callable: None,
                        type_annotation_span: None,
                    }));
                }
            }
        }

        // Expression statements (may contain macro calls, await, etc.)
        Statement::ExpressionStatement(expr_stmt) => {
            process_expression_statement(expr_stmt, ctx, setup_ctx, items);
        }

        // Block statements that prevent declaration tracking
        Statement::BlockStatement(block) => {
            setup_ctx.enter_block();
            process_setup_statements(&block.body, ctx, setup_ctx, items, errors);
            setup_ctx.leave_block();
        }

        Statement::IfStatement(if_stmt) => {
            // Check condition for await
            check_expression_for_async(&if_stmt.test, setup_ctx, items);

            setup_ctx.enter_block();
            process_setup_statement(&if_stmt.consequent, ctx, setup_ctx, items, errors);
            setup_ctx.leave_block();

            if let Some(alt) = &if_stmt.alternate {
                setup_ctx.enter_block();
                process_setup_statement(alt, ctx, setup_ctx, items, errors);
                setup_ctx.leave_block();
            }
        }

        Statement::ForStatement(for_stmt) => {
            setup_ctx.enter_block();
            process_setup_statement(&for_stmt.body, ctx, setup_ctx, items, errors);
            setup_ctx.leave_block();
        }

        Statement::ForInStatement(for_in) => {
            setup_ctx.enter_block();
            process_setup_statement(&for_in.body, ctx, setup_ctx, items, errors);
            setup_ctx.leave_block();
        }

        Statement::ForOfStatement(for_of) => {
            // for await ... of
            if for_of.r#await {
                setup_ctx.is_async = true;
                items.push(ScriptItem::Async(ScriptAsync {
                    span: Span::new(for_of.span.start, for_of.span.end),
                    arg_span: None,
                    kind: AsyncKind::ForAwaitOf,
                }));
            }
            setup_ctx.enter_block();
            process_setup_statement(&for_of.body, ctx, setup_ctx, items, errors);
            setup_ctx.leave_block();
        }

        Statement::WhileStatement(while_stmt) => {
            setup_ctx.enter_block();
            process_setup_statement(&while_stmt.body, ctx, setup_ctx, items, errors);
            setup_ctx.leave_block();
        }

        Statement::DoWhileStatement(do_while) => {
            setup_ctx.enter_block();
            process_setup_statement(&do_while.body, ctx, setup_ctx, items, errors);
            setup_ctx.leave_block();
        }

        Statement::SwitchStatement(switch_stmt) => {
            setup_ctx.enter_block();
            for case in &switch_stmt.cases {
                for stmt in &case.consequent {
                    process_setup_statement(stmt, ctx, setup_ctx, items, errors);
                }
            }
            setup_ctx.leave_block();
        }

        Statement::TryStatement(try_stmt) => {
            setup_ctx.enter_block();
            process_setup_statements(&try_stmt.block.body, ctx, setup_ctx, items, errors);
            setup_ctx.leave_block();

            if let Some(handler) = &try_stmt.handler {
                setup_ctx.enter_block();
                process_setup_statements(&handler.body.body, ctx, setup_ctx, items, errors);
                setup_ctx.leave_block();
            }

            if let Some(finalizer) = &try_stmt.finalizer {
                setup_ctx.enter_block();
                process_setup_statements(&finalizer.body, ctx, setup_ctx, items, errors);
                setup_ctx.leave_block();
            }
        }

        // Errors in setup mode
        Statement::ExportDefaultDeclaration(export) => {
            errors.push(ScriptError {
                span: Span::new(export.span.start, export.span.end),
                message: ScriptErrorKind::ExportDefaultInSetup,
            });
        }

        Statement::ReturnStatement(ret) => {
            errors.push(ScriptError {
                span: Span::new(ret.span.start, ret.span.end),
                message: ScriptErrorKind::ReturnInSetup,
            });
        }

        // Named exports in setup are allowed (for type exports).
        // Unwrap exported type declarations so they get stripped from output.
        Statement::ExportDeclaration(export) => {
            let decl = &export.declaration;
            // Use export's outer span so `export` keyword is also removed
            let export_span = Span::new(export.span.start, export.span.end);
            match decl {
                Declaration::TSTypeAliasDeclaration(alias) => {
                    items.push(ScriptItem::TypeDeclaration(ScriptTypeDeclaration {
                        span: export_span,
                        name: Some(alias.id.name.as_str()),
                        kind: TypeDeclarationKind::TypeAlias,
                    }));
                }
                Declaration::TSInterfaceDeclaration(interface) => {
                    items.push(ScriptItem::TypeDeclaration(ScriptTypeDeclaration {
                        span: export_span,
                        name: Some(interface.id.name.as_str()),
                        kind: TypeDeclarationKind::Interface,
                    }));
                }
                Declaration::TSEnumDeclaration(ts_enum) => {
                    items.push(ScriptItem::TypeDeclaration(ScriptTypeDeclaration {
                        span: export_span,
                        name: Some(ts_enum.id.name.as_str()),
                        kind: TypeDeclarationKind::Enum,
                    }));
                }
                _ => {}
            }
        }
        // `export type { A, B } from './x'` and `export type { A }` carry no
        // declaration and no runtime value. Vue hoists these to module scope
        // (`exportKind === 'type'`) exactly like an exported type alias, so
        // they are classified as type-only exports to move out of setup.
        // A value-kind specifier export is not a type and stays untouched.
        Statement::ExportNamedDeclaration(_) | Statement::ExportFromDeclaration(_) => {
            if let Some(parts) = NamedExportParts::of_statement(stmt) {
                if parts.export_kind.is_type() {
                    let name = match parts.specifiers {
                        [only] => Some(only.exported.name().as_str()),
                        _ => None,
                    };
                    items.push(ScriptItem::TypeDeclaration(ScriptTypeDeclaration {
                        span: Span::new(parts.span.start, parts.span.end),
                        name,
                        kind: TypeDeclarationKind::TypeAlias,
                    }));
                }
            }
        }
        Statement::ExportAllDeclaration(_) => {}

        // TypeScript-only declarations - need to be moved outside the component
        Statement::TSTypeAliasDeclaration(type_alias) => {
            items.push(ScriptItem::TypeDeclaration(ScriptTypeDeclaration {
                span: Span::new(type_alias.span.start, type_alias.span.end),
                name: Some(type_alias.id.name.as_str()),
                kind: TypeDeclarationKind::TypeAlias,
            }));
        }

        Statement::TSInterfaceDeclaration(interface) => {
            items.push(ScriptItem::TypeDeclaration(ScriptTypeDeclaration {
                span: Span::new(interface.span.start, interface.span.end),
                name: Some(interface.id.name.as_str()),
                kind: TypeDeclarationKind::Interface,
            }));
        }

        Statement::TSEnumDeclaration(ts_enum) => {
            items.push(ScriptItem::TypeDeclaration(ScriptTypeDeclaration {
                span: Span::new(ts_enum.span.start, ts_enum.span.end),
                name: Some(ts_enum.id.name.as_str()),
                kind: TypeDeclarationKind::Enum,
            }));
        }

        Statement::TSNamespaceDeclaration(module) => {
            items.push(ScriptItem::TypeDeclaration(ScriptTypeDeclaration {
                span: Span::new(module.span.start, module.span.end),
                name: Some(module.id.name.as_str()),
                kind: TypeDeclarationKind::Module,
            }));
        }
        Statement::TSExternalModuleDeclaration(module) => {
            items.push(ScriptItem::TypeDeclaration(ScriptTypeDeclaration {
                span: Span::new(module.span.start, module.span.end),
                name: Some(module.id.value.as_str()),
                kind: TypeDeclarationKind::Module,
            }));
        }

        // Other statements
        _ => {}
    }
}

/// Check if an expression is a call to a ref-creating Vue API.
/// These return a Ref wrapper, so inline template mode needs `.value`.
fn is_ref_creating_call(init: &Expression<'_>) -> bool {
    if let Expression::CallExpression(call) = init {
        if let Expression::Identifier(id) = &call.callee {
            return matches!(
                id.name.as_str(),
                "ref" | "computed" | "shallowRef" | "customRef" | "toRef"
            );
        }
    }
    false
}

/// Process a variable declaration
fn process_variable_declaration<'a>(
    var_decl: &'a VariableDeclaration<'a>,
    ctx: &ScriptParseContext<'a>,
    setup_ctx: &mut SetupContext,
    items: &mut Vec<ScriptItem<'a>>,
) {
    let kind = match var_decl.kind {
        VariableDeclarationKind::Const => DeclarationKind::Const,
        VariableDeclarationKind::Let => DeclarationKind::Let,
        VariableDeclarationKind::Var => DeclarationKind::Var,
        VariableDeclarationKind::Using => DeclarationKind::Const,
        VariableDeclarationKind::AwaitUsing => {
            setup_ctx.is_async = true;
            items.push(ScriptItem::Async(ScriptAsync {
                span: Span::new(var_decl.span.start, var_decl.span.end),
                arg_span: None,
                kind: AsyncKind::AwaitUsing,
            }));
            DeclarationKind::Const
        }
    };

    for declarator in &var_decl.declarations {
        // Detect if initializer is a ref-creating call (only relevant for const)
        let is_ref_like = kind == DeclarationKind::Const
            && declarator
                .init
                .as_ref()
                .is_some_and(|init| is_ref_creating_call(init));

        // Check if init is a macro call
        if let Some(init) = &declarator.init {
            // Check for await in init
            check_expression_for_async(init, setup_ctx, items);

            // Build declarator info for macro
            let macro_declarator = Some(MacroDeclarator {
                name: extract_binding_name(&declarator.id),
                binding_span: Span::new(declarator.id.span().start, declarator.id.span().end),
                statement_span: Span::new(var_decl.span.start, var_decl.span.end),
            });

            // Check if init is a macro call
            if let Some(macro_item) = try_parse_macro_from_expression(init, ctx, macro_declarator) {
                items.push(ScriptItem::Macro(macro_item));
            }
        }

        // Track declarations at top level
        if setup_ctx.should_track_declarations() {
            collect_declarations_from_pattern(
                &declarator.id,
                kind,
                is_ref_like,
                declarator
                    .init
                    .as_ref()
                    .and_then(callable_shape_of_initializer),
                declarator.type_annotation.as_ref().map(|annotation| {
                    Span::new(
                        annotation.type_annotation.span().start,
                        annotation.type_annotation.span().end,
                    )
                }),
                items,
            );
        }
    }
}

/// Extract the binding name from a pattern (only for simple identifiers)
fn extract_binding_name<'a>(pattern: &BindingPattern<'a>) -> Option<&'a str> {
    match pattern {
        BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
        _ => None, // Destructuring patterns don't have a single name
    }
}

/// Process a function declaration
fn process_function_declaration<'a>(
    func: &Function<'a>,
    ctx: &ScriptParseContext<'a>,
    setup_ctx: &mut SetupContext,
    items: &mut Vec<ScriptItem<'a>>,
) {
    if setup_ctx.should_track_declarations() {
        if let Some(id) = &func.id {
            let kind = match (func.r#async, func.generator) {
                (true, true) => DeclarationKind::AsyncGeneratorFunction,
                (true, false) => DeclarationKind::AsyncFunction,
                (false, true) => DeclarationKind::GeneratorFunction,
                (false, false) => DeclarationKind::Function,
            };

            items.push(ScriptItem::Declaration(ScriptDeclaration {
                span: Span::new(func.span.start, func.span.end),
                name: Some(id.name.as_str()),
                name_span: Some(Span::new(id.span.start, id.span.end)),
                kind,
                is_ref_like: false,
                callable: Some(callable_shape(&func.params, func.return_type.as_deref())),
                // A `function` declaration's own binding has no `: T` position
                // of its own (it has no initializer to annotate) — its type
                // comes entirely through `callable` above.
                type_annotation_span: None,
            }));
        }
    }

    // Don't recurse into function body for declarations,
    // but we still track that we're in a function for macro warnings
}

/// Process an expression statement
fn process_expression_statement<'a>(
    expr_stmt: &'a ExpressionStatement<'a>,
    ctx: &ScriptParseContext<'a>,
    setup_ctx: &mut SetupContext,
    items: &mut Vec<ScriptItem<'a>>,
) {
    // Check for await expressions
    check_expression_for_async(&expr_stmt.expression, setup_ctx, items);

    // Check for macro calls at expression level (no declarator for standalone expressions)
    if let Some(macro_item) = try_parse_macro_from_expression(&expr_stmt.expression, ctx, None) {
        items.push(ScriptItem::Macro(macro_item));
    }
}

/// Check an expression for await and mark as async if found
fn check_expression_for_async<'a>(
    expr: &Expression<'a>,
    setup_ctx: &mut SetupContext,
    items: &mut Vec<ScriptItem<'a>>,
) {
    match expr {
        Expression::AwaitExpression(await_expr) => {
            setup_ctx.is_async = true;
            items.push(ScriptItem::Async(ScriptAsync {
                span: Span::new(await_expr.span.start, await_expr.span.end),
                arg_span: Some(Span::new(
                    await_expr.argument.span().start,
                    await_expr.argument.span().end,
                )),
                kind: AsyncKind::AwaitExpression,
            }));
            // Also check the argument
            check_expression_for_async(&await_expr.argument, setup_ctx, items);
        }
        Expression::CallExpression(call) => {
            check_expression_for_async(&call.callee, setup_ctx, items);
            for arg in &call.arguments {
                if let Argument::SpreadElement(spread) = arg {
                    check_expression_for_async(&spread.argument, setup_ctx, items);
                } else if let Some(expr) = arg.as_expression() {
                    check_expression_for_async(expr, setup_ctx, items);
                }
            }
        }
        Expression::BinaryExpression(bin) => {
            check_expression_for_async(&bin.left, setup_ctx, items);
            check_expression_for_async(&bin.right, setup_ctx, items);
        }
        Expression::ConditionalExpression(cond) => {
            check_expression_for_async(&cond.test, setup_ctx, items);
            check_expression_for_async(&cond.consequent, setup_ctx, items);
            check_expression_for_async(&cond.alternate, setup_ctx, items);
        }
        Expression::AssignmentExpression(assign) => {
            check_expression_for_async(&assign.right, setup_ctx, items);
        }
        Expression::ParenthesizedExpression(paren) => {
            check_expression_for_async(&paren.expression, setup_ctx, items);
        }
        Expression::SequenceExpression(seq) => {
            for expr in &seq.expressions {
                check_expression_for_async(expr, setup_ctx, items);
            }
        }
        Expression::UnaryExpression(unary) => {
            check_expression_for_async(&unary.argument, setup_ctx, items);
        }
        Expression::LogicalExpression(logical) => {
            check_expression_for_async(&logical.left, setup_ctx, items);
            check_expression_for_async(&logical.right, setup_ctx, items);
        }
        Expression::ComputedMemberExpression(computed) => {
            check_expression_for_async(&computed.object, setup_ctx, items);
            check_expression_for_async(&computed.expression, setup_ctx, items);
        }
        Expression::StaticMemberExpression(static_member) => {
            check_expression_for_async(&static_member.object, setup_ctx, items);
        }
        Expression::PrivateFieldExpression(private) => {
            check_expression_for_async(&private.object, setup_ctx, items);
        }
        Expression::ArrayExpression(arr) => {
            for elem in &arr.elements {
                if let ArrayExpressionElement::SpreadElement(spread) = elem {
                    check_expression_for_async(&spread.argument, setup_ctx, items);
                } else if let Some(expr) = elem.as_expression() {
                    check_expression_for_async(expr, setup_ctx, items);
                }
            }
        }
        Expression::ObjectExpression(obj) => {
            for prop in &obj.properties {
                match prop {
                    ObjectPropertyKind::ObjectProperty(p) => {
                        check_expression_for_async(&p.value, setup_ctx, items);
                    }
                    ObjectPropertyKind::SpreadProperty(spread) => {
                        check_expression_for_async(&spread.argument, setup_ctx, items);
                    }
                }
            }
        }
        Expression::NewExpression(new_expr) => {
            check_expression_for_async(&new_expr.callee, setup_ctx, items);
            for arg in &new_expr.arguments {
                if let Argument::SpreadElement(spread) = arg {
                    check_expression_for_async(&spread.argument, setup_ctx, items);
                } else if let Some(expr) = arg.as_expression() {
                    check_expression_for_async(expr, setup_ctx, items);
                }
            }
        }
        Expression::TaggedTemplateExpression(tagged) => {
            check_expression_for_async(&tagged.tag, setup_ctx, items);
        }
        Expression::TemplateLiteral(template) => {
            for expr in &template.expressions {
                check_expression_for_async(expr, setup_ctx, items);
            }
        }
        Expression::YieldExpression(yield_expr) => {
            if let Some(arg) = &yield_expr.argument {
                check_expression_for_async(arg, setup_ctx, items);
            }
        }
        // TS expression wrappers: recurse into the inner expression
        Expression::TSNonNullExpression(ts) => {
            check_expression_for_async(&ts.expression, setup_ctx, items);
        }
        Expression::TSAsExpression(ts) => {
            check_expression_for_async(&ts.expression, setup_ctx, items);
        }
        Expression::TSSatisfiesExpression(ts) => {
            check_expression_for_async(&ts.expression, setup_ctx, items);
        }
        Expression::TSTypeAssertion(ts) => {
            check_expression_for_async(&ts.expression, setup_ctx, items);
        }
        Expression::TSInstantiationExpression(ts) => {
            check_expression_for_async(&ts.expression, setup_ctx, items);
        }
        // Don't recurse into function expressions - they have their own async context
        Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_) => {}
        _ => {}
    }
}

/// Try to parse a macro from an expression, which may stand in parentheses and
/// TypeScript wrappers, as Vue's `unwrapTSNode` reads it
fn try_parse_macro_from_expression<'a>(
    expr: &'a Expression<'a>,
    ctx: &ScriptParseContext<'a>,
    declarator: Option<MacroDeclarator<'a>>,
) -> Option<ScriptMacro<'a>> {
    let Expression::CallExpression(call) = expr.get_inner_expression() else {
        return None;
    };
    let expression = Span::new(expr.span().start, expr.span().end);
    parse_macro_call(call, expression, ctx, declarator)
}

/// Parse a CallExpression into a ScriptMacro enum variant
fn parse_macro_call<'a>(
    call: &'a CallExpression<'a>,
    expression: Span,
    ctx: &ScriptParseContext<'a>,
    declarator: Option<MacroDeclarator<'a>>,
) -> Option<ScriptMacro<'a>> {
    // Get callee name as bytes
    let name = match &call.callee {
        Expression::Identifier(id) => id.name.as_bytes(),
        _ => return None,
    };

    let kind = detect_macro_kind(name)?;
    let span = Span::new(call.span.start, call.span.end);

    // Extract type parameters if present
    let type_params = call
        .type_arguments
        .as_ref()
        .map(|tp| extract_type_params(tp, ctx));

    match kind {
        VueMacroKind::DefineProps => {
            let (object_arg, array_arg) = extract_arg_spans(call, ctx);
            Some(ScriptMacro::DefineProps {
                span,
                expression,
                declarator,
                type_params,
                argument: first_argument_span(call),
                object_arg,
                array_arg,
            })
        }
        VueMacroKind::DefineEmits => {
            let (object_arg, array_arg) = extract_arg_spans(call, ctx);
            Some(ScriptMacro::DefineEmits {
                span,
                expression,
                declarator,
                type_params,
                argument: first_argument_span(call),
                object_arg,
                array_arg,
            })
        }
        VueMacroKind::DefineExpose => {
            let object_arg = extract_object_arg_from_call(call, 0, ctx);
            Some(ScriptMacro::DefineExpose {
                span,
                expression,
                declarator,
                type_params,
                object_arg,
            })
        }
        VueMacroKind::DefineOptions => {
            let object_arg = extract_object_arg_from_call(call, 0, ctx);
            let has_inherit_attrs_false = detect_inherit_attrs_false(call);
            Some(ScriptMacro::DefineOptions {
                span,
                expression,
                declarator,
                argument: first_argument_span(call),
                object_arg,
                has_inherit_attrs_false,
            })
        }
        VueMacroKind::DefineModel => {
            // defineModel(name?, options?)
            let (name, name_span) = call
                .arguments
                .first()
                .and_then(|arg| {
                    let Expression::StringLiteral(literal) = arg.as_expression()? else {
                        return None;
                    };
                    Some((
                        literal.value.as_str(),
                        Span::new(literal.span.start, literal.span.end),
                    ))
                })
                .map_or((None, None), |(name, span)| (Some(name), Some(span)));

            // Options is second arg if first is string, or first arg if no string
            let options_idx = if name.is_some() { 1 } else { 0 };
            let options = call
                .arguments
                .get(options_idx)
                .and_then(|arg| arg.as_expression())
                .map(Expression::get_inner_expression);
            let options_span = options.map(|options| {
                let span = options.span();
                Span::new(span.start, span.end)
            });
            let options_object = match options {
                Some(Expression::ObjectExpression(obj)) => Some(extract_object_arg(obj, ctx)),
                _ => None,
            };

            Some(ScriptMacro::DefineModel {
                span,
                expression,
                declarator,
                type_params,
                name,
                name_span,
                options_span,
                options_object,
            })
        }
        VueMacroKind::DefineSlots => Some(ScriptMacro::DefineSlots {
            span,
            expression,
            declarator,
            type_params,
        }),
        VueMacroKind::WithDefaults => {
            // First arg should be defineProps call
            let (define_props_span, define_props_type_params) = call
                .arguments
                .first()
                .and_then(|arg| {
                    let arg = arg.as_expression().map(Expression::get_inner_expression);
                    if let Some(Expression::CallExpression(inner)) = arg {
                        // Verify it's defineProps
                        if let Expression::Identifier(id) = &inner.callee {
                            if id.name.as_bytes() == b"defineProps" {
                                let inner_type_params = inner
                                    .type_arguments
                                    .as_ref()
                                    .map(|tp| extract_type_params(tp, ctx));
                                return Some((
                                    Some(Span::new(inner.span.start, inner.span.end)),
                                    inner_type_params,
                                ));
                            }
                        }
                    }
                    None
                })
                .unwrap_or((None, None));

            // Second arg is defaults object
            let defaults = extract_object_arg_from_call(call, 1, ctx);

            // Capture the raw span of the second argument (any expression type)
            let defaults_arg_span = call
                .arguments
                .get(1)
                .and_then(|arg| arg.as_expression())
                .map(|expr| Span::new(expr.span().start, expr.span().end));

            Some(ScriptMacro::WithDefaults {
                span,
                expression,
                declarator,
                define_props_span,
                define_props_type_params,
                defaults,
                defaults_arg_span,
            })
        }
    }
}

/// Extract type parameters from a TSTypeParameterInstantiation.
fn extract_type_params<'a>(
    tp: &'a TSTypeParameterInstantiation<'a>,
    ctx: &ScriptParseContext<'a>,
) -> MacroTypeParams {
    let full_span = tp.span;
    let offset = ctx.content_offset;

    // Type annotation spans are NOT adjusted by adjust_program_spans(),
    // so we add content_offset to convert from local to SFC coordinates.

    // The < is at the start
    let lt_span = Span::new(full_span.start + offset, full_span.start + 1 + offset);

    // The > is at the end
    let gt_span = Span::new(full_span.end - 1 + offset, full_span.end + offset);

    // The type content is between < and >
    let type_span = Span::new(full_span.start + 1 + offset, full_span.end - 1 + offset);

    let mut prop_members = Vec::new();
    let mut emit_member_spans = Vec::new();
    let type_dependency_paths = tp
        .params
        .first()
        .map(collect_type_dependency_paths)
        .unwrap_or_default()
        .into_iter()
        .collect();
    if let Some(first) = tp.params.first() {
        collect_macro_type_member_spans(first, offset, &mut prop_members, &mut emit_member_spans);
    }

    MacroTypeParams {
        lt_span,
        type_span,
        gt_span,
        prop_members,
        emit_member_spans,
        type_dependency_paths,
    }
}

fn collect_macro_type_member_spans(
    ty: &TSType<'_>,
    offset: u32,
    prop_members: &mut Vec<MacroTypePropMember>,
    emit_spans: &mut Vec<Span>,
) {
    match ty {
        TSType::TSTypeLiteral(literal) => {
            for member in &literal.members {
                match member {
                    TSSignature::TSPropertySignature(property) => {
                        let Some((name, span)) = authored_property_key(&property.key) else {
                            continue;
                        };
                        let span = Span::new(
                            span.start.saturating_add(offset),
                            span.end.saturating_add(offset),
                        );
                        prop_members.push(MacroTypePropMember {
                            name,
                            key_span: span,
                            type_span: property.type_annotation.as_ref().map(|annotation| {
                                let span = annotation.type_annotation.span();
                                Span::new(
                                    span.start.saturating_add(offset),
                                    span.end.saturating_add(offset),
                                )
                            }),
                            optional: property.optional,
                        });
                        emit_spans.push(span);
                    }
                    TSSignature::TSCallSignatureDeclaration(call) => {
                        let Some(TSType::TSLiteralType(literal)) = call
                            .params
                            .items
                            .first()
                            .and_then(|parameter| parameter.type_annotation.as_ref())
                            .map(|annotation| &annotation.type_annotation)
                        else {
                            continue;
                        };
                        let TSLiteral::StringLiteral(event_name) = &literal.literal else {
                            continue;
                        };
                        emit_spans.push(Span::new(
                            event_name.span.start.saturating_add(offset),
                            event_name.span.end.saturating_add(offset),
                        ));
                    }
                    TSSignature::TSMethodSignature(_)
                    | TSSignature::TSIndexSignature(_)
                    | TSSignature::TSConstructSignatureDeclaration(_) => {}
                }
            }
        }
        TSType::TSIntersectionType(intersection) => {
            for arm in &intersection.types {
                collect_macro_type_member_spans(arm, offset, prop_members, emit_spans);
            }
        }
        TSType::TSParenthesizedType(parenthesized) => {
            collect_macro_type_member_spans(
                &parenthesized.type_annotation,
                offset,
                prop_members,
                emit_spans,
            );
        }
        _ => {}
    }
}

fn authored_property_key(key: &PropertyKey<'_>) -> Option<(String, oxc_span::Span)> {
    match key {
        PropertyKey::StaticIdentifier(identifier) => {
            Some((identifier.name.to_string(), identifier.span))
        }
        PropertyKey::StringLiteral(literal) => Some((literal.value.to_string(), literal.span)),
        _ => None,
    }
}

/// Extract both object and array arguments from a call expression
fn extract_arg_spans<'a>(
    call: &CallExpression<'a>,
    ctx: &ScriptParseContext<'a>,
) -> (Option<MacroObjectArg<'a>>, Option<MacroArrayArg<'a>>) {
    let object_arg = extract_object_arg_from_call(call, 0, ctx);
    let array_arg = extract_array_arg_from_call(call, 0, ctx);
    (object_arg, array_arg)
}

/// The span of a call's first argument, with the parentheses and type wrappers
/// around it.
fn first_argument_span(call: &CallExpression<'_>) -> Option<Span> {
    let span = call.arguments.first()?.as_expression()?.span();
    Some(Span::new(span.start, span.end))
}

/// Check if a `defineOptions()` call has `inheritAttrs: false` in its first object argument.
fn detect_inherit_attrs_false(call: &CallExpression<'_>) -> bool {
    let Some(first_arg) = call.arguments.first() else {
        return false;
    };
    let Some(Expression::ObjectExpression(obj)) = first_arg.as_expression() else {
        return false;
    };
    for prop in &obj.properties {
        if let ObjectPropertyKind::ObjectProperty(p) = prop {
            let is_inherit_attrs = match &p.key {
                PropertyKey::StaticIdentifier(id) => id.name == "inheritAttrs",
                PropertyKey::StringLiteral(lit) => lit.value == "inheritAttrs",
                _ => false,
            };
            if is_inherit_attrs {
                if let Expression::BooleanLiteral(b) = &p.value {
                    return !b.value; // inheritAttrs: false → true
                }
            }
        }
    }
    false
}

/// Extract an object argument from a call at a specific index
fn extract_object_arg_from_call<'a>(
    call: &CallExpression<'a>,
    index: usize,
    ctx: &ScriptParseContext<'a>,
) -> Option<MacroObjectArg<'a>> {
    call.arguments.get(index).and_then(|arg| {
        if let Some(Expression::ObjectExpression(obj)) = arg.as_expression() {
            Some(extract_object_arg(obj, ctx))
        } else {
            None
        }
    })
}

/// Extract an array argument from a call at a specific index
fn extract_array_arg_from_call<'a>(
    call: &CallExpression<'a>,
    index: usize,
    _ctx: &ScriptParseContext<'a>,
) -> Option<MacroArrayArg<'a>> {
    call.arguments.get(index).and_then(|arg| {
        if let Some(Expression::ArrayExpression(arr)) = arg.as_expression() {
            Some(extract_array_arg(arr))
        } else {
            None
        }
    })
}

/// Map a JS constructor identifier name to syntax inventory.
fn constructor_ident_to_runtime_type(name: &str) -> Option<RuntimeConstructorSyntax> {
    match name {
        "String" => Some(RuntimeConstructorSyntax::String),
        "Number" => Some(RuntimeConstructorSyntax::Number),
        "Boolean" => Some(RuntimeConstructorSyntax::Boolean),
        "Object" => Some(RuntimeConstructorSyntax::Object),
        "Array" => Some(RuntimeConstructorSyntax::Array),
        "Function" => Some(RuntimeConstructorSyntax::Function),
        "Symbol" => Some(RuntimeConstructorSyntax::Symbol),
        _ => None,
    }
}

/// Extract runtime types from an AST expression.
///
/// Handles:
fn extract_runtime_types_from_expr(expr: &Expression<'_>) -> Vec<RuntimeConstructorSyntax> {
    match expr {
        Expression::Identifier(id) => {
            if let Some(rt) = constructor_ident_to_runtime_type(id.name.as_str()) {
                vec![rt]
            } else {
                vec![]
            }
        }
        Expression::ArrayExpression(arr) => {
            let mut types = Vec::new();
            for elem in &arr.elements {
                if let Some(Expression::Identifier(id)) = elem.as_expression() {
                    if let Some(rt) = constructor_ident_to_runtime_type(id.name.as_str()) {
                        types.push(rt);
                    }
                }
            }
            types
        }
        Expression::TSAsExpression(ts_as) => extract_runtime_types_from_expr(&ts_as.expression),
        _ => vec![],
    }
}

/// Extract the `PropType<T>` type annotation span from a `TSAsExpression`.
///
/// For `X as PropType<T>`, returns the span of `T`.
fn extract_prop_type_annotation<'ast, 'expr>(
    expr: &'expr Expression<'ast>,
) -> Option<(&'expr TSType<'ast>, Span)> {
    let Expression::TSAsExpression(ts_as) = expr else {
        return None;
    };
    let TSType::TSTypeReference(type_ref) = &ts_as.type_annotation else {
        return None;
    };
    let TSTypeName::IdentifierReference(id) = &type_ref.type_name else {
        return None;
    };
    if id.name.as_str() != "PropType" {
        return None;
    }
    let Some(type_args) = &type_ref.type_arguments else {
        return None;
    };
    type_args
        .params
        .first()
        .map(|ty: &TSType<'_>| (ty, Span::new(ty.span().start, ty.span().end)))
}

fn extend_parameter_type_dependencies(
    parameters: &FormalParameters<'_>,
    dependencies: &mut std::collections::BTreeSet<TypeDependencyPathFact>,
) {
    for parameter in &parameters.items {
        if let Some(annotation) = &parameter.type_annotation {
            dependencies.extend(collect_type_dependency_paths(&annotation.type_annotation));
        }
    }
    if let Some(rest) = &parameters.rest {
        if let Some(annotation) = &rest.type_annotation {
            dependencies.extend(collect_type_dependency_paths(&annotation.type_annotation));
        }
    }
}

fn callable_type_dependencies(expr: &Expression<'_>) -> Vec<TypeDependencyPathFact> {
    let mut dependencies = std::collections::BTreeSet::new();
    match expr {
        Expression::ArrowFunctionExpression(arrow) => {
            extend_parameter_type_dependencies(&arrow.params, &mut dependencies);
            if let Some(annotation) = &arrow.return_type {
                dependencies.extend(collect_type_dependency_paths(&annotation.type_annotation));
            }
        }
        Expression::FunctionExpression(function) => {
            extend_parameter_type_dependencies(&function.params, &mut dependencies);
            if let Some(annotation) = &function.return_type {
                dependencies.extend(collect_type_dependency_paths(&annotation.type_annotation));
            }
        }
        Expression::TSAsExpression(expression) => {
            dependencies.extend(callable_type_dependencies(&expression.expression));
        }
        Expression::TSSatisfiesExpression(expression) => {
            dependencies.extend(callable_type_dependencies(&expression.expression));
        }
        Expression::TSNonNullExpression(expression) => {
            dependencies.extend(callable_type_dependencies(&expression.expression));
        }
        Expression::ParenthesizedExpression(expression) => {
            dependencies.extend(callable_type_dependencies(&expression.expression));
        }
        _ => {}
    }
    dependencies.into_iter().collect()
}

/// Extract prop metadata from an object-form prop value:
/// `{ type: X, required: true, default: ... }`.
///
/// Returns `(required, has_default, runtime_types, prop_type_annotation)`.
fn extract_prop_object_metadata(
    obj: &ObjectExpression<'_>,
) -> (
    bool,
    bool,
    Vec<RuntimeConstructorSyntax>,
    Option<Span>,
    Vec<TypeDependencyPathFact>,
) {
    let mut required = false;
    let mut has_default = false;
    let mut runtime_types = Vec::new();
    let mut prop_type_annotation = None;
    let mut type_dependency_paths = std::collections::BTreeSet::new();

    for prop in &obj.properties {
        if let ObjectPropertyKind::ObjectProperty(p) = prop {
            let key_name = match &p.key {
                PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
                _ => None,
            };
            match key_name {
                Some("type") => {
                    runtime_types = extract_runtime_types_from_expr(&p.value);
                    if let Some((ty, span)) = extract_prop_type_annotation(&p.value) {
                        prop_type_annotation = Some(span);
                        type_dependency_paths.extend(collect_type_dependency_paths(ty));
                    }
                }
                Some("required") => {
                    if let Expression::BooleanLiteral(b) = &p.value {
                        required = b.value;
                    }
                }
                Some("default") => {
                    has_default = true;
                }
                _ => {}
            }
        }
    }

    (
        required,
        has_default,
        runtime_types,
        prop_type_annotation,
        type_dependency_paths.into_iter().collect(),
    )
}

/// Extract object argument details.
///
/// For each property, extracts AST-level metadata: runtime types, required flag,
/// default flag, and PropType<T> annotation span.
fn extract_object_arg<'a>(
    obj: &ObjectExpression<'a>,
    ctx: &ScriptParseContext<'a>,
) -> MacroObjectArg<'a> {
    let mut properties = Vec::new();
    // Object spreads (`...Defaults`) — the PopperContent-style pattern:
    // `withDefaults(defineProps<T>(), { ...SharedDefaultValues })`.
    // ANY spread (identifier or arbitrary expression) makes the defaults
    // object non-static: codegen routes the whole object expression
    // through `_mergeDefaults` at runtime.
    let mut has_spread = false;
    let mut has_unsupported_key = false;

    for prop in &obj.properties {
        match prop {
            ObjectPropertyKind::ObjectProperty(p) => {
                if let Some((name, name_span)) = extract_property_key(&p.key, ctx) {
                    let value_span = if p.shorthand {
                        None
                    } else {
                        Some(Span::new(p.value.span().start, p.value.span().end))
                    };

                    let (
                        required,
                        has_default,
                        runtime_types,
                        prop_type_annotation,
                        mut type_dependency_paths,
                    ) = if p.shorthand {
                        (false, false, vec![], None, Vec::new())
                    } else {
                        match &p.value {
                            Expression::Identifier(_) | Expression::ArrayExpression(_) => {
                                let types = extract_runtime_types_from_expr(&p.value);
                                (false, false, types, None, Vec::new())
                            }
                            Expression::TSAsExpression(_) => {
                                let types = extract_runtime_types_from_expr(&p.value);
                                let (annotation, dependencies) =
                                    extract_prop_type_annotation(&p.value)
                                        .map(|(ty, span)| {
                                            (
                                                Some(span),
                                                collect_type_dependency_paths(ty)
                                                    .into_iter()
                                                    .collect(),
                                            )
                                        })
                                        .unwrap_or_default();
                                (false, false, types, annotation, dependencies)
                            }
                            Expression::ObjectExpression(obj) => extract_prop_object_metadata(obj),
                            _ => (false, false, vec![], None, Vec::new()),
                        }
                    };
                    type_dependency_paths.extend(callable_type_dependencies(&p.value));
                    type_dependency_paths.sort();
                    type_dependency_paths.dedup();

                    properties.push(MacroProperty {
                        name,
                        name_span,
                        property_span: Span::new(p.span.start, p.span.end),
                        value_span,
                        is_method: p.method,
                        callable: callable_shape_of_initializer(&p.value),
                        required,
                        has_default,
                        runtime_types,
                        prop_type_annotation,
                        type_dependency_paths,
                    });
                } else {
                    has_unsupported_key = true;
                }
            }
            ObjectPropertyKind::SpreadProperty(_) => {
                has_spread = true;
            }
        }
    }

    MacroObjectArg {
        span: Span::new(obj.span.start, obj.span.end),
        properties,
        has_spread,
        static_eligibility: MacroObjectStaticEligibility::from_shape(
            has_spread,
            has_unsupported_key,
        ),
    }
}

/// Extract array argument details.
///
/// Each element carries its full expression span (for source mapping) and the
/// resolved string-literal name read from the AST. Prop / event names come from
/// the literal value, never from slicing the element span — so a TS-wrapped
/// element like `'foo' as const` still names the prop `foo`.
fn extract_array_arg<'a>(arr: &ArrayExpression<'a>) -> MacroArrayArg<'a> {
    let elements = arr
        .elements
        .iter()
        .filter_map(|elem| match elem {
            ArrayExpressionElement::SpreadElement(s) => Some(MacroArrayElement {
                span: Span::new(s.span.start, s.span.end),
                name: None,
            }),
            ArrayExpressionElement::Elision(_) => None,
            _ => elem.as_expression().map(|e| MacroArrayElement {
                span: Span::new(e.span().start, e.span().end),
                name: array_element_literal_name(e),
            }),
        })
        .collect();

    MacroArrayArg {
        span: Span::new(arr.span.start, arr.span.end),
        elements,
    }
}

/// The runtime `props` / `emits` argument forms extracted from an Options-API
/// `defineComponent({ props, emits })` options object, in the SAME shapes the
/// `<script setup>` `defineProps` / `defineEmits` macros carry.
///
/// This is the typed bridge that lets an Options-API component reuse the
/// shared prop/emit normalization (`process_props` / `process_emits` in the TSC
/// codegen) instead of a second extraction engine: an options object's
/// `props: { … }` is identical in structure to `defineProps({ … })`, and its
/// `emits: [ … ]` / `emits: { … }` to `defineEmits([ … ])` / `defineEmits({ … })`.
#[derive(Debug, Default)]
pub struct OptionsComponentMacroArgs<'a> {
    /// `props: { … }` object form, if present.
    pub props_object: Option<MacroObjectArg<'a>>,
    /// `props: [ … ]` array (string-name) form, if present.
    pub props_array: Option<MacroArrayArg<'a>>,
    /// `emits: { … }` object form, if present.
    pub emits_object: Option<MacroObjectArg<'a>>,
    /// `emits: [ … ]` array (string-name) form, if present.
    pub emits_array: Option<MacroArrayArg<'a>>,
}

/// Extract the runtime `props` / `emits` arguments from an Options-API
/// component's default export — `export default defineComponent({ … })` or the
/// plain `export default { … }` form — in the same `MacroObjectArg` /
/// `MacroArrayArg` shapes the `<script setup>` macros produce.
///
/// Typed-IR only: locates the options `ObjectExpression` on the program's
/// default export (the SAME `defineComponent`-call / plain-object detection the
/// Options-API parser uses) and reuses the existing macro-argument extractors
/// (`extract_object_arg` / `extract_array_arg`) — no string slicing of the
/// options object, no second prop/emit engine. Returns `None` for an arm whose
/// `props`/`emits` is missing or is neither an object nor an array (a
/// genuinely-empty surface), and an all-`None` result when the program has no
/// options-object default export. Only the FIRST `props` / `emits` property is
/// considered (a duplicate key is invalid Options-API input).
#[must_use]
pub fn extract_options_component_macro_args<'a>(
    program: &'a Program<'a>,
    ctx: &ScriptParseContext<'a>,
) -> OptionsComponentMacroArgs<'a> {
    let mut out = OptionsComponentMacroArgs::default();
    let Some(options_obj) = find_default_export_options_object(program) else {
        return out;
    };

    for prop in &options_obj.properties {
        let ObjectPropertyKind::ObjectProperty(p) = prop else {
            continue;
        };
        let Some((name, _)) = extract_property_key(&p.key, ctx) else {
            continue;
        };
        match name {
            "props" if out.props_object.is_none() && out.props_array.is_none() => match &p.value {
                Expression::ObjectExpression(obj) => {
                    out.props_object = Some(extract_object_arg(obj, ctx));
                }
                Expression::ArrayExpression(arr) => {
                    out.props_array = Some(extract_array_arg(arr));
                }
                _ => {}
            },
            "emits" if out.emits_object.is_none() && out.emits_array.is_none() => match &p.value {
                Expression::ObjectExpression(obj) => {
                    out.emits_object = Some(extract_object_arg(obj, ctx));
                }
                Expression::ArrayExpression(arr) => {
                    out.emits_array = Some(extract_array_arg(arr));
                }
                _ => {}
            },
            _ => {}
        }
    }

    out
}

/// Locate the options `ObjectExpression` on a program's `export default`, for
/// both `export default { … }` and `export default defineComponent({ … })`.
/// `None` for any other default-export shape (function/class/arrow/identifier)
/// or when there is no default export.
fn find_default_export_options_object<'a>(
    program: &'a Program<'a>,
) -> Option<&'a ObjectExpression<'a>> {
    for stmt in &program.body {
        let Statement::ExportDefaultDeclaration(export) = stmt else {
            continue;
        };
        let expr = export.declaration.as_expression()?;
        return match expr {
            // export default { ... }
            Expression::ObjectExpression(obj) => Some(&**obj),
            // export default defineComponent({ ... })
            Expression::CallExpression(call) => {
                let is_define_comp = matches!(
                    &call.callee,
                    Expression::Identifier(id) if is_define_component(id.name.as_bytes())
                );
                if !is_define_comp {
                    return None;
                }
                call.arguments.first().and_then(|arg| {
                    if let Some(Expression::ObjectExpression(obj)) = arg.as_expression() {
                        Some(&**obj)
                    } else {
                        None
                    }
                })
            }
            _ => None,
        };
    }
    None
}

/// Resolve a `defineProps` / `defineEmits` array element to its string-literal
/// name, transparently unwrapping a TS `as` / `satisfies` / non-null wrapper
/// around the literal (`'foo' as const`). The value is the decoded literal, so
/// any escapes are already resolved. Any other (dynamic, non-literal) element
/// names nothing — matching Vue's string-literal-only array syntax and the
/// runtime-binding extraction path.
fn array_element_literal_name<'a>(expr: &Expression<'a>) -> Option<&'a str> {
    match expr {
        Expression::StringLiteral(s) => Some(s.value.as_str()),
        Expression::TSAsExpression(e) => array_element_literal_name(&e.expression),
        Expression::TSSatisfiesExpression(e) => array_element_literal_name(&e.expression),
        Expression::TSNonNullExpression(e) => array_element_literal_name(&e.expression),
        _ => None,
    }
}

/// Extract property key name and span
fn extract_property_key<'a>(
    key: &PropertyKey<'a>,
    ctx: &ScriptParseContext<'a>,
) -> Option<(&'a str, Span)> {
    match key {
        PropertyKey::StaticIdentifier(id) => {
            Some((id.name.as_str(), Span::new(id.span.start, id.span.end)))
        }
        PropertyKey::StringLiteral(s) => {
            Some((s.value.as_str(), Span::new(s.span.start, s.span.end)))
        }
        PropertyKey::NumericLiteral(n) => {
            // For numeric keys, we'd need to convert to string
            // For now, skip these as they're rare in Vue macros
            None
        }
        _ => None,
    }
}

/// Collect declarations from a binding pattern
#[allow(clippy::too_many_arguments)]
fn collect_declarations_from_pattern<'a>(
    pattern: &BindingPattern<'a>,
    kind: DeclarationKind,
    is_ref_like: bool,
    callable: Option<CallableShape<'a>>,
    type_annotation_span: Option<Span>,
    items: &mut Vec<ScriptItem<'a>>,
) {
    match pattern {
        BindingPattern::BindingIdentifier(id) => {
            items.push(ScriptItem::Declaration(ScriptDeclaration {
                span: Span::new(id.span.start, id.span.end),
                name: Some(id.name.as_str()),
                name_span: Some(Span::new(id.span.start, id.span.end)),
                kind,
                is_ref_like,
                callable,
                type_annotation_span,
            }));
        }
        BindingPattern::ObjectPattern(obj) => {
            // Destructured bindings are never ref-like, and a destructuring
            // pattern's own `: T` annotation has no single sub-binding
            // position — it does not apply to any one destructured name.
            for prop in &obj.properties {
                collect_declarations_from_pattern(&prop.value, kind, false, None, None, items);
            }
            if let Some(rest) = &obj.rest {
                collect_declarations_from_pattern(&rest.argument, kind, false, None, None, items);
            }
        }
        BindingPattern::ArrayPattern(arr) => {
            // Destructured bindings are never ref-like
            for elem in arr.elements.iter().flatten() {
                collect_declarations_from_pattern(elem, kind, false, None, None, items);
            }
            if let Some(rest) = &arr.rest {
                collect_declarations_from_pattern(&rest.argument, kind, false, None, None, items);
            }
        }
        BindingPattern::AssignmentPattern(assign) => {
            collect_declarations_from_pattern(
                &assign.left,
                kind,
                is_ref_like,
                callable,
                type_annotation_span,
                items,
            );
        }
    }
}

// =============================================================================
// Vue API Usage Collection
// =============================================================================

/// Check an expression tree for Vue API calls and collect usage.
/// This runs in parallel with `check_expression_for_async`.
pub fn check_expression_for_usage<'a>(
    expr: &Expression<'a>,
    ctx: &ScriptParseContext<'a>,
    usage_ctx: &mut UsageCollector<'a>,
    current_binding_span: Option<Span>,
    aliases: &super::bindings::VueImportAliases<'_>,
) {
    match expr {
        // Track await expressions for before/after context
        Expression::AwaitExpression(await_expr) => {
            usage_ctx.record_await(Span::new(await_expr.span.start, await_expr.span.end));
            // Also check the argument for Vue API calls
            check_expression_for_usage(&await_expr.argument, ctx, usage_ctx, None, aliases);
        }
        Expression::CallExpression(call) => {
            // Check if callee is a Vue API function
            if let Expression::Identifier(id) = &call.callee {
                if let Some(api_kind) = aliases.api_kind(id.name.as_str()).or_else(|| {
                    // Existing non-template utility observations also support
                    // implicit APIs. Template ref keys require import evidence.
                    detect_vue_api_call(id.name.as_bytes())
                        .filter(|kind| *kind != VueApiKind::UseTemplateRef)
                }) {
                    collect_api_usage(call, api_kind, ctx, usage_ctx, current_binding_span);
                }
            }

            // Recurse into arguments (may contain nested Vue API calls)
            for arg in &call.arguments {
                if let Some(expr) = arg.as_expression() {
                    check_expression_for_usage(expr, ctx, usage_ctx, None, aliases);
                }
            }
        }
        Expression::BinaryExpression(bin) => {
            check_expression_for_usage(&bin.left, ctx, usage_ctx, None, aliases);
            check_expression_for_usage(&bin.right, ctx, usage_ctx, None, aliases);
        }
        Expression::ConditionalExpression(cond) => {
            check_expression_for_usage(&cond.test, ctx, usage_ctx, None, aliases);
            check_expression_for_usage(&cond.consequent, ctx, usage_ctx, None, aliases);
            check_expression_for_usage(&cond.alternate, ctx, usage_ctx, None, aliases);
        }
        Expression::AssignmentExpression(assign) => {
            check_expression_for_usage(&assign.right, ctx, usage_ctx, None, aliases);
        }
        Expression::ParenthesizedExpression(paren) => {
            check_expression_for_usage(
                &paren.expression,
                ctx,
                usage_ctx,
                current_binding_span,
                aliases,
            );
        }
        Expression::SequenceExpression(seq) => {
            for expr in &seq.expressions {
                check_expression_for_usage(expr, ctx, usage_ctx, None, aliases);
            }
        }
        Expression::LogicalExpression(logical) => {
            check_expression_for_usage(&logical.left, ctx, usage_ctx, None, aliases);
            check_expression_for_usage(&logical.right, ctx, usage_ctx, None, aliases);
        }
        Expression::ArrayExpression(arr) => {
            for elem in &arr.elements {
                if let Some(expr) = elem.as_expression() {
                    check_expression_for_usage(expr, ctx, usage_ctx, None, aliases);
                }
            }
        }
        Expression::ObjectExpression(obj) => {
            for prop in &obj.properties {
                if let ObjectPropertyKind::ObjectProperty(p) = prop {
                    check_expression_for_usage(&p.value, ctx, usage_ctx, None, aliases);
                }
            }
        }
        // Don't recurse into function expressions - they have their own scope
        Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_) => {}
        _ => {}
    }
}

/// Collect specific Vue API usage details
fn collect_api_usage<'a>(
    call: &CallExpression<'a>,
    kind: VueApiKind,
    ctx: &ScriptParseContext<'a>,
    usage_ctx: &mut UsageCollector<'a>,
    binding_span: Option<Span>,
) {
    let span = Span::new(call.span.start, call.span.end);

    match kind.category() {
        VueApiCategory::DependencyInjection => {
            collect_di_usage(call, kind, ctx, usage_ctx, binding_span, span);
        }
        VueApiCategory::Reactivity => {
            collect_reactivity_usage(kind, usage_ctx, binding_span, span, call, ctx);
        }
        VueApiCategory::Lifecycle => {
            collect_lifecycle_usage(call, kind, ctx, usage_ctx, span);
        }
        VueApiCategory::Watchers => {
            collect_watcher_usage(call, kind, ctx, usage_ctx, span);
        }
        VueApiCategory::TemplateUtils => {
            usage_ctx
                .record_template_util(collect_template_util_usage(call, kind, ctx, binding_span).0);
        }
        VueApiCategory::InstanceAccess => {
            collect_instance_access_usage(ctx, usage_ctx, binding_span, span);
        }
    }
}

/// Collect provide/inject usage
fn collect_di_usage<'a>(
    call: &CallExpression<'a>,
    kind: VueApiKind,
    ctx: &ScriptParseContext<'a>,
    usage_ctx: &mut UsageCollector<'a>,
    binding_span: Option<Span>,
    span: Span,
) {
    match kind {
        VueApiKind::Provide => {
            if let Some(usage) = extract_provide_usage(call, ctx, span) {
                usage_ctx.record_provide(usage);
            }
        }
        VueApiKind::Inject => {
            if let Some(usage) = extract_inject_usage(call, ctx, binding_span, span) {
                usage_ctx.record_inject(usage);
            }
        }
        _ => {}
    }
}

/// Extract provide() call details
fn extract_provide_usage<'a>(
    call: &CallExpression<'a>,
    ctx: &ScriptParseContext<'a>,
    span: Span,
) -> Option<ProvideUsage> {
    // Get key (first argument)
    let key = call
        .arguments
        .first()
        .and_then(|arg| extract_provide_key(arg.as_expression()?, ctx))?;

    // Get value (second argument)
    let value_span = call
        .arguments
        .get(1)
        .and_then(|a| a.as_expression())
        .map(|e| Span::new(e.span().start, e.span().end))?;

    Some(ProvideUsage {
        span,
        key,
        value_span,
    })
}

/// Extract inject() call details
fn extract_inject_usage<'a>(
    call: &CallExpression<'a>,
    ctx: &ScriptParseContext<'a>,
    binding_span: Option<Span>,
    span: Span,
) -> Option<InjectUsage> {
    // Get key (first argument)
    let key = call
        .arguments
        .first()
        .and_then(|arg| extract_provide_key(arg.as_expression()?, ctx))?;

    // Check if default value is provided (second argument)
    let has_default = call.arguments.len() > 1;

    Some(InjectUsage {
        span,
        key,
        has_default,
        binding_span,
    })
}

/// Extract provide/inject key from expression
fn extract_provide_key<'a>(
    expr: &Expression<'a>,
    ctx: &ScriptParseContext<'a>,
) -> Option<ProvideKey> {
    match expr {
        Expression::StringLiteral(s) => Some(ProvideKey {
            span: Span::new(s.span.start, s.span.end),
            kind: ProvideKeyKind::StringLiteral,
        }),
        Expression::Identifier(id) => Some(ProvideKey {
            span: Span::new(id.span.start, id.span.end),
            kind: ProvideKeyKind::Symbol,
        }),
        _ => Some(ProvideKey {
            span: Span::new(expr.span().start, expr.span().end),
            kind: ProvideKeyKind::Dynamic,
        }),
    }
}

/// Collect reactivity API usage (ref, reactive, computed, etc.)
fn collect_reactivity_usage<'a>(
    kind: VueApiKind,
    usage_ctx: &mut UsageCollector<'a>,
    binding_span: Option<Span>,
    span: Span,
    call: &CallExpression<'a>,
    ctx: &ScriptParseContext<'a>,
) {
    if let Some(reactive_kind) = ReactiveKind::from_api_kind(kind) {
        if let Some(binding) = binding_span {
            let initializer_span = call
                .arguments
                .first()
                .and_then(|a| a.as_expression())
                .map(|e| Span::new(e.span().start, e.span().end));

            usage_ctx.record_reactive(ReactiveStateUsage {
                kind: reactive_kind,
                binding_span: binding,
                initializer_span,
            });
        }
    }
}

/// Collect lifecycle hook usage
fn collect_lifecycle_usage<'a>(
    call: &CallExpression<'a>,
    kind: VueApiKind,
    ctx: &ScriptParseContext<'a>,
    usage_ctx: &mut UsageCollector<'a>,
    span: Span,
) {
    if let Some(hook) = LifecycleHook::from_api_kind(kind) {
        // Get callback span (first argument)
        let callback_span = call
            .arguments
            .first()
            .and_then(|a| a.as_expression())
            .map(|e| Span::new(e.span().start, e.span().end))
            .unwrap_or(span);

        usage_ctx.record_lifecycle(LifecycleUsage {
            span,
            hook,
            callback_span,
        });
    }
}

/// Collect watcher usage (watch, watchEffect, etc.)
fn collect_watcher_usage<'a>(
    call: &CallExpression<'a>,
    kind: VueApiKind,
    ctx: &ScriptParseContext<'a>,
    usage_ctx: &mut UsageCollector<'a>,
    span: Span,
) {
    let (callback_span, source_spans) = match kind {
        VueApiKind::Watch => {
            // watch(source, callback, options?)
            let source_spans: Vec<Span> = call
                .arguments
                .first()
                .and_then(|a| a.as_expression())
                .map(|e| vec![Span::new(e.span().start, e.span().end)])
                .unwrap_or_default();

            let callback_span = call
                .arguments
                .get(1)
                .and_then(|a| a.as_expression())
                .map(|e| Span::new(e.span().start, e.span().end))
                .unwrap_or(span);

            (callback_span, source_spans)
        }
        _ => {
            // watchEffect, watchPostEffect, watchSyncEffect - just callback
            let callback_span = call
                .arguments
                .first()
                .and_then(|a| a.as_expression())
                .map(|e| Span::new(e.span().start, e.span().end))
                .unwrap_or(span);

            (callback_span, Vec::new())
        }
    };

    usage_ctx.record_watcher(WatcherUsage {
        span,
        kind,
        callback_span,
        source_spans,
    });
}

/// Extract usage spans and the decoded literal key from an already resolved
/// template utility call. Expression spans use the caller's AST coordinates;
/// unadjusted TypeScript spans receive `ctx.content_offset`.
pub fn collect_template_util_usage<'a>(
    call: &CallExpression<'a>,
    kind: VueApiKind,
    ctx: &ScriptParseContext<'a>,
    binding_span: Option<Span>,
) -> (TemplateUtilUsage, Option<&'a str>) {
    let ref_name = if kind == VueApiKind::UseTemplateRef {
        call.arguments
            .first()
            .and_then(|a| a.as_expression())
            .and_then(|e| {
                if let Expression::StringLiteral(s) = e {
                    Some((Span::new(s.span.start, s.span.end), s.value.as_str()))
                } else {
                    None
                }
            })
    } else {
        None
    };

    // Extract the authored utility type argument.
    // Type annotation spans are NOT adjusted by adjust_program_spans, so we add content_offset
    let type_arg_span = if matches!(kind, VueApiKind::UseAttrs | VueApiKind::UseTemplateRef) {
        call.type_arguments.as_ref().and_then(|tp| {
            tp.params.first().map(|param: &oxc_ast::ast::TSType<'_>| {
                let s = param.span();
                Span::new(ctx.content_offset + s.start, ctx.content_offset + s.end)
            })
        })
    } else {
        None
    };

    (
        TemplateUtilUsage {
            span: Span::new(call.span.start, call.span.end),
            kind,
            binding_span,
            ref_name_span: ref_name.map(|(span, _)| span),
            type_arg_span,
        },
        ref_name.map(|(_, key)| key),
    )
}

/// Collect instance access API usage (getCurrentInstance)
///
/// This tracks calls to APIs that require synchronous setup/lifecycle context.
/// The context (before/after await) is determined by comparing span positions.
fn collect_instance_access_usage(
    _ctx: &ScriptParseContext<'_>,
    usage_ctx: &mut UsageCollector<'_>,
    binding_span: Option<Span>,
    span: Span,
) {
    // Determine call site context based on await tracking
    let (context, preceding_await_span) = if usage_ctx.has_await_before(span.start) {
        (CallSiteContext::AfterAwait, usage_ctx.first_await_span())
    } else {
        (CallSiteContext::BeforeAwait, None)
    };

    usage_ctx.record_sync_context_usage(SyncContextUsage {
        span,
        kind: VueApiKind::GetCurrentInstance,
        context,
        binding_span,
        preceding_await_span,
    });
}

/// The authored call shape of a formal parameter list.
///
/// Syntax only: names where the parameter is a plain identifier, optionality
/// from a default initializer or an explicit `?`, and whether a rest parameter
/// follows. Nothing here inspects a body or infers a type.
///
/// `optional` is the AUTHORED fact — "this parameter has a default, or is
/// explicitly `?`" — not a claim that it can be spelled `?` in a TypeScript
/// declaration. JavaScript allows `function f(a = 1, b) {}`; TypeScript does
/// not allow `(a?: any, b: any)`. Reconciling the two is the RENDERER's job
/// (`render_callable_shape`), which marks only a trailing run of optional
/// parameters. Losing the fact here instead would erase optionality from the
/// `(a = 1, b = 2)` case, where it is expressible and useful.
fn callable_shape<'a>(
    params: &FormalParameters<'a>,
    return_type: Option<&TSTypeAnnotation<'a>>,
) -> CallableShape<'a> {
    CallableShape {
        params: params
            .items
            .iter()
            .map(|param| CallableParam {
                name: match &param.pattern {
                    BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
                    _ => None,
                },
                optional: param.optional || param.initializer.is_some(),
                type_span: param.type_annotation.as_ref().map(|annotation| {
                    Span::new(
                        annotation.type_annotation.span().start,
                        annotation.type_annotation.span().end,
                    )
                }),
            })
            .collect(),
        has_rest: params.rest.is_some(),
        return_type_span: return_type.map(|annotation| {
            Span::new(
                annotation.type_annotation.span().start,
                annotation.type_annotation.span().end,
            )
        }),
    }
}

/// The call shape of a variable declarator's INITIALIZER, when the initializer
/// is itself a function.
///
/// `const bump = (step) => …` and `const bump = function (step) {…}` declare a
/// callable binding exactly as `function bump(step) {…}` does; anything else —
/// including `ref(0)`, a call, a literal — has no syntactically knowable call
/// shape and yields `None`.
fn callable_shape_of_initializer<'a>(init: &Expression<'a>) -> Option<CallableShape<'a>> {
    match init {
        Expression::ArrowFunctionExpression(arrow) => {
            Some(callable_shape(&arrow.params, arrow.return_type.as_deref()))
        }
        Expression::FunctionExpression(func) => {
            Some(callable_shape(&func.params, func.return_type.as_deref()))
        }
        _ => None,
    }
}
