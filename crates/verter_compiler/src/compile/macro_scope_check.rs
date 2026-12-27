//! Vue macro scope-reference validation.
//!
//! Official `@vue/compiler-sfc` `checkInvalidScopeReference`: runtime macro
//! arguments (`defineProps` / `defineEmits` / `defineOptions` / `defineModel`
//! options, `withDefaults` defaults, and `defineProps` reactive-destructure
//! defaults) are hoisted outside `setup()`, so a reference to a locally
//! declared (setup-scope) variable breaks at runtime — the official compiler
//! rejects the SFC. This is COMPILER-LEVEL binding/syntax validation over the
//! prepared setup parse (no type resolution involved). Split out of
//! `compile::mod` to keep the orchestrator a readable size.
//!
//! A constant whose value is a literal is the exception: script codegen writes
//! its value beside the argument that reads it, so the same walk says where
//! constants are read ([`MacroScope::constant_reads`]).

use oxc_ast::ast::{
    Argument, BindingPattern, Expression, ObjectProperty, ObjectPropertyKind, PropertyKey,
    PropertyKind, Statement, VariableDeclarationKind,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::common::Span;
use crate::diagnostics::{CompilerErrorCode, Diagnostic};
use crate::script::prepared::{PreparedScript, PreparedSetup};
use crate::template::binding::BindingType;
use crate::utils::oxc::bindings::collect_expression_value_refs;
use crate::utils::oxc::vue::{ScriptItem, ScriptMacro};

/// The official `@vue/compiler-sfc` rejection message template for a
/// setup-scoped macro-argument reference (3.6.0-rc.5; the macro name is
/// substituted in).
pub(crate) fn scope_message(macro_name: &str) -> String {
    format!(
        "`{macro_name}()` in <script setup> cannot reference locally declared variables because it will be hoisted outside of the setup() function. If your component options require initialization in the module scope, use a separate normal <script> to export the options instead."
    )
}

/// What the macro arguments of a `<script setup>` read once they are outside
/// `setup()`.
#[derive(Default)]
pub(crate) struct MacroScope {
    diagnostics: Vec<Diagnostic>,
    constant_reads: Vec<Span>,
}

impl MacroScope {
    /// Where macro arguments read a constant of `setup()`, in source order. The
    /// spans are relative to the script's content.
    pub(crate) fn constant_reads(&self) -> &[Span] {
        &self.constant_reads
    }
}

/// The scope diagnostics of `prepared`, in file coordinates.
pub(super) fn collect_invalid_options_scope_diagnostics(
    prepared: &PreparedScript,
) -> Vec<Diagnostic> {
    prepared.macro_scope().diagnostics.clone()
}

/// The walk over the macro arguments, with what a name in them can mean.
struct ScopeWalk<'s> {
    content_str: &'s str,
    binding_types: FxHashMap<&'s str, BindingType>,
    constants: FxHashSet<&'s str>,
    /// The `defineModel` calls whose options object says which options it has.
    static_models: FxHashSet<u32>,
    constant_reads: Vec<Span>,
    diagnostics: Vec<Diagnostic>,
}

/// `defineProps` / `defineEmits` / `defineOptions` / `defineModel` (and
/// `withDefaults` defaults) scope-reference validation (official
/// `checkInvalidScopeReference`): runtime macro arguments are hoisted outside
/// `setup()`, so a reference to a locally declared (setup-scope) variable
/// breaks at runtime — the official compiler rejects the SFC. Exemptions
/// match official: literal constants, incl. all-literal enums, whose value is
/// known outside `setup()`, and imports (module scope).
pub(crate) fn read_macro_scope(prepared: &PreparedScript) -> MacroScope {
    let Some(setup) = prepared.setup() else {
        return MacroScope::default();
    };
    let content_str = setup.content_str();
    let parse_result = setup.parse_result();

    // Name → BindingType map over the SETUP-LOCAL value/import bindings only.
    //
    // The scope check keys names by slicing the content-relative `content_str`,
    // so every span fed in MUST be content-relative. `parse_result.bindings`
    // mixes coordinate systems: the setup value/import declarations
    // (`is_setup()`) carry content-relative spans, but the `Props` family
    // (runtime `defineProps({ x: ... })` keys, `defineProps<T>()` members) carry
    // FILE-relative spans (offset by `content_offset` for downstream template
    // mapping). Feeding those file-relative Props spans into a content-relative
    // slice reads the wrong bytes and can land on — and overwrite — a genuine
    // setup binding of the same length (e.g. a 1-char prop key shifted onto a
    // 1-char `ref` local), silently demoting it to `Props` and skipping the
    // error. `is_setup()` selects exactly the content-relative subset, which is
    // also the only subset the check can flag; the `Props` prop-definition keys
    // are never referenceable setup locals. The `end > len` guard still drops
    // any companion-folded inventory span that lands out of bounds.
    let mut binding_types: FxHashMap<&str, BindingType> = FxHashMap::default();
    for (span, bt) in &parse_result.bindings {
        if !bt.is_setup() {
            continue;
        }
        let (start, end) = (span.start as usize, span.end as usize);
        if end > content_str.len() {
            continue;
        }
        let name = &content_str[start..end];
        binding_types.insert(name, *bt);
    }
    let static_models = parse_result
        .items
        .iter()
        .filter_map(|item| match item {
            ScriptItem::Macro(ScriptMacro::DefineModel {
                span,
                options_object: Some(options),
                ..
            }) if options.static_eligibility.is_eligible() => Some(span.start),
            _ => None,
        })
        .collect();

    let diagnostics: Vec<_> = setup
        .props_destructure()
        .into_iter()
        .flat_map(|destructure| destructure.problems())
        .map(|problem| {
            Diagnostic::error_with_message(
                "script",
                problem.code,
                problem.message.clone(),
                problem.span,
            )
        })
        .collect();
    let mut walk = ScopeWalk {
        content_str,
        binding_types,
        constants: constants(setup),
        static_models,
        constant_reads: Vec::new(),
        diagnostics,
    };
    // Macro calls at top level — bare statements (defineProps/defineEmits/
    // defineOptions, withDefaults) and assigned declarators (defineModel is
    // `const m = defineModel(...)`; withDefaults wraps defineProps into a
    // const).
    //
    // Official peels wrappers around the CALL before `isCallOf` dispatch:
    // `unwrapTSNode(node.expression)` for a bare `ExpressionStatement` and
    // `unwrapTSNode(decl.init)` for a declarator init (see `compileScript`). Babel
    // additionally folds parentheses into a flag with no wrapper node, whereas OXC
    // materialises an explicit `ParenthesizedExpression`, so `unwrap_ts_node`
    // strips parens plus the 5 TS wrapper nodes. Without the peel a wrapped
    // `(defineProps({ … }))` / `defineProps({ … }) as T` is not recognised as a
    // macro call and the entire scope walk is skipped.
    let mut called = FxHashSet::default();
    for stmt in &setup.program().body {
        match stmt {
            Statement::ExpressionStatement(es) => {
                if let Expression::CallExpression(call) = unwrap_ts_node(&es.expression) {
                    check_called_once(call, &mut called, &mut walk.diagnostics);
                    walk.macro_call(call);
                }
            }
            Statement::VariableDeclaration(decl) => {
                for declarator in &decl.declarations {
                    let Some(init) = declarator.init.as_ref().map(|e| unwrap_ts_node(e)) else {
                        continue;
                    };
                    let Expression::CallExpression(call) = init else {
                        continue;
                    };
                    check_called_once(call, &mut called, &mut walk.diagnostics);
                    walk.macro_call(call);
                    // A DIRECT `defineProps` reactive-destructure declaration over
                    // an OBJECT pattern (`const { x = <default> } = defineProps(...)`)
                    // hoists its default expressions with the props runtime decl
                    // (the `mergeDefaults` merge), so a default referencing a
                    // setup-local is rejected under `defineProps()` — official
                    // `checkInvalidScopeReference(ctx.propsDestructureDecl, DEFINE_PROPS)`.
                    // Official records `ctx.propsDestructureDecl` ONLY in
                    // `processDefineProps` when `!isWithDefaults` AND
                    // `declId.type === "ObjectPattern"`. Two forms are therefore
                    // NOT props destructures and must not be scope-checked: under
                    // `withDefaults(...)` reactive destructure is disabled (defaults
                    // stay in setup scope), and a top-level ARRAY pattern is never a
                    // props destructure.
                    if let Expression::Identifier(callee) = &call.callee {
                        if callee.name.as_str() == "defineProps"
                            && matches!(&declarator.id, BindingPattern::ObjectPattern(_))
                        {
                            walk.pattern_defaults(&declarator.id);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    // The walk reads the script's own text; a diagnostic points into the file.
    let start = setup.content_start();
    for diagnostic in &mut walk.diagnostics {
        diagnostic.span = Span::new(start + diagnostic.span.start, start + diagnostic.span.end);
    }
    walk.constant_reads.sort_unstable_by_key(|read| read.start);
    MacroScope {
        diagnostics: walk.diagnostics,
        constant_reads: walk.constant_reads,
    }
}

/// The names whose every declaration is a `const` of a literal or an enum of
/// literals.
fn constants<'s>(setup: &PreparedSetup<'s>) -> FxHashSet<&'s str> {
    let bindings = &setup.parse_result().bindings;
    let is_literal = |id: oxc_span::Span| {
        bindings.iter().any(|(span, kind)| {
            *kind == BindingType::LiteralConst && (span.start, span.end) == (id.start, id.end)
        })
    };
    let mut constants = FxHashSet::default();
    let mut others = FxHashSet::default();
    let mut declared = |id: oxc_span::Span, constant: bool| {
        let name = &setup.content_str()[id.start as usize..id.end as usize];
        let names = if constant {
            &mut constants
        } else {
            &mut others
        };
        names.insert(name);
    };
    for statement in &setup.program().body {
        match statement {
            Statement::VariableDeclaration(declaration) => {
                let constant =
                    declaration.kind == VariableDeclarationKind::Const && !declaration.declare;
                for declarator in &declaration.declarations {
                    let whole = matches!(declarator.id, BindingPattern::BindingIdentifier(_));
                    for id in declarator.id.get_binding_identifiers() {
                        declared(id.span, constant && whole && is_literal(id.span));
                    }
                }
            }
            Statement::TSEnumDeclaration(declaration) => {
                let id = declaration.id.span;
                declared(id, !declaration.declare && is_literal(id));
            }
            _ => {}
        }
    }
    constants.retain(|name| !others.contains(name));
    constants
}

/// Reject the second call of a macro that declares the whole of one component
/// option: only one of the calls could reach the output.
fn check_called_once<'a>(
    call: &'a oxc_ast::ast::CallExpression<'_>,
    called: &mut FxHashSet<&'a str>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Expression::Identifier(callee) = &call.callee else {
        return;
    };
    let name = match callee.name.as_str() {
        "withDefaults" => "defineProps",
        name @ ("defineProps" | "defineEmits" | "defineOptions" | "defineExpose"
        | "defineSlots") => name,
        _ => return,
    };
    if !called.insert(name) {
        diagnostics.push(Diagnostic::error_with_message(
            "script",
            CompilerErrorCode::XDuplicateMacro,
            format!("duplicate {name}() call"),
            Span::new(call.span.start, call.span.end),
        ));
    }
}

impl ScopeWalk<'_> {
    /// Apply the official scope-reference rule to one top-level macro call.
    fn macro_call(&mut self, call: &oxc_ast::ast::CallExpression) {
        let Expression::Identifier(callee) = &call.callee else {
            return;
        };
        let callee_name = callee.name.as_str();
        match callee_name {
            "defineProps" | "defineEmits" => {
                // Official checks the runtime declarations — every argument. The
                // whole `defineProps` / `defineEmits` runtime argument is hoisted
                // out of setup(), so a setup-local reference anywhere in it is
                // rejected.
                for arg in &call.arguments {
                    if let Some(expr) = arg.as_expression() {
                        self.references(expr, Some(callee_name));
                    }
                }
            }
            "defineModel" => {
                // `defineModel` is NOT hoisted wholesale: its options object's
                // `get`/`set` transformer functions are emitted back INTO setup()
                // (they wrap the model ref via `useModel`), so a setup-local
                // reference inside `get`/`set` is valid. Official scope-checks only
                // the non-`get`/`set` option properties.
                self.define_model(call);
            }
            "defineOptions" => {
                // Official checks `optionsRuntimeDecl` (the first argument).
                if let Some(expr) = call.arguments.first().and_then(|a| a.as_expression()) {
                    self.references(expr, Some(callee_name));
                }
            }
            "withDefaults" => {
                // Official checks `propsRuntimeDefaults` (the defaults
                // argument) — reported under `defineProps()`.
                if let Some(expr) = call.arguments.get(1).and_then(|a| a.as_expression()) {
                    self.references(expr, Some("defineProps"));
                }
            }
            _ => {}
        }
    }

    /// Scope-check the default expressions of a `defineProps` reactive-destructure
    /// pattern.
    ///
    /// The caller enters here ONLY for a direct `defineProps(...)` declaration whose
    /// declaration id is an `ObjectPattern` — official's `processPropsDestructure`
    /// precondition (`!isWithDefaults && declId.type === "ObjectPattern"`), the sole
    /// case that records `ctx.propsDestructureDecl`.
    ///
    /// A destructure declaration's defaults (`const { x = <default>, y: z = <default> }
    /// = defineProps(...)`) are hoisted with the props runtime decl (the
    /// `mergeDefaults` merge), so a default that references a setup-local breaks at
    /// runtime. Official records the whole destructure declaration
    /// (`ctx.propsDestructureDecl`) and runs
    /// `checkInvalidScopeReference(ctx.propsDestructureDecl, DEFINE_PROPS)`;
    /// `walkIdentifiers` flags only the REFERENCED identifiers — the `right` side of
    /// each `AssignmentPattern` default — never the destructured binding targets /
    /// aliases (`walkDeclaration` does not register a props destructure's names in
    /// `setupBindings`). This mirrors that exactly: every default `right` expression
    /// is scope-checked under `defineProps`, while binding targets are only recursed
    /// through to reach further nested defaults. The runtime form is
    /// [`crate::script::props_destructure`]'s.
    fn pattern_defaults(&mut self, pattern: &BindingPattern) {
        match pattern {
            BindingPattern::BindingIdentifier(_) => {}
            BindingPattern::AssignmentPattern(assign) => {
                self.references(&assign.right, Some("defineProps"));
                self.pattern_defaults(&assign.left);
            }
            BindingPattern::ObjectPattern(obj) => {
                for prop in &obj.properties {
                    self.pattern_defaults(&prop.value);
                }
                if let Some(rest) = &obj.rest {
                    self.pattern_defaults(&rest.argument);
                }
            }
            BindingPattern::ArrayPattern(arr) => {
                for elem in arr.elements.iter().flatten() {
                    self.pattern_defaults(elem);
                }
                if let Some(rest) = &arr.rest {
                    self.pattern_defaults(&rest.argument);
                }
            }
        }
    }

    /// Apply the official scope-reference rule to a `defineModel` call.
    ///
    /// Official `processDefineModel` (`@vue/compiler-sfc` 3.6.0-rc.5) treats a
    /// `defineModel` options object differently from `defineProps` / `defineEmits`:
    /// the `get` / `set` transformer functions are emitted back INTO `setup()` (they
    /// wrap the model ref through `useModel`), so ONLY the remaining option
    /// properties (`default`, `type`, `required`, `validator`, …) are hoisted and
    /// collected into `runtimeOptionNodes` for the scope check. A setup-local
    /// referenced inside `get` / `set` is therefore valid.
    ///
    /// Options that cannot be read statically (a spread, a computed key, any
    /// other expression) become part of the component as a whole. Official checks
    /// nothing there; here what the module evaluates is checked, since it would
    /// throw when the module loads. A function that may be an accessor is not run
    /// there, so what it reads is left alone: one under `[key]` may be one, one
    /// under `['default']` is none.
    fn define_model(&mut self, call: &oxc_ast::ast::CallExpression) {
        // The arguments as the parser reads them: the options follow a name, and
        // only a string literal is one.
        let named = matches!(call.arguments.first(), Some(Argument::StringLiteral(_)));
        let options = call.arguments.get(usize::from(named));
        let Some(options) = options.and_then(|argument| argument.as_expression()) else {
            return;
        };
        let options = unwrap_ts_node(options);
        let macro_name = Some("defineModel");
        let Expression::ObjectExpression(object) = options else {
            self.references(options, macro_name);
            return;
        };
        let is_static = self.static_models.contains(&call.span.start);
        for property in &object.properties {
            let property = match property {
                ObjectPropertyKind::SpreadProperty(spread) => {
                    self.references(&spread.argument, macro_name);
                    continue;
                }
                ObjectPropertyKind::ObjectProperty(property) => property,
            };
            if property.computed {
                if let Some(key) = property.key.as_expression() {
                    self.references(key, macro_name);
                }
            }
            let may_be_accessor = may_name_an_accessor(&property.key, property.computed);
            let stays = may_be_accessor && (is_static || is_function(property));
            self.references(&property.value, macro_name.filter(|_| !stays));
        }
    }

    /// Read every free identifier of a macro argument (complete Visit walker —
    /// nested calls/member chains included, property keys and types excluded):
    /// where a
    /// constant is read is recorded, and any other setup-scope name is the
    /// official error of `macro_name`. Without one, nothing is reported.
    fn references(&mut self, expr: &Expression, macro_name: Option<&str>) {
        let mut refs = FxHashSet::default();
        collect_expression_value_refs(expr, self.content_str, &mut refs);
        for reference in &refs {
            let span = Span::new(reference.span.start, reference.span.end);
            let name = &self.content_str[span.start as usize..span.end as usize];
            let is_setup_local = self
                .binding_types
                .get(name)
                .is_some_and(|bt| bt.is_setup() && *bt != BindingType::SetupImport);
            if !is_setup_local {
                continue;
            }
            if self.constants.contains(name) {
                self.constant_reads.push(span);
            } else if let Some(macro_name) = macro_name {
                self.diagnostics.push(Diagnostic::error_with_message(
                    "script",
                    CompilerErrorCode::XInvalidMacroScopeReference,
                    scope_message(macro_name),
                    span,
                ));
            }
        }
    }
}

/// Strip the TS wrapper nodes official `unwrapTSNode` peels (`as` / satisfies /
/// non-null / type-assertion / instantiation), plus parentheses, so a wrapped
/// options object (`defineModel({ … } as ModelOptions)`, `defineModel(({ … }))`)
/// is analysed like its inner expression.
fn unwrap_ts_node<'a>(expr: &'a Expression<'a>) -> &'a Expression<'a> {
    let mut current = expr;
    loop {
        current = match current {
            Expression::ParenthesizedExpression(inner) => &inner.expression,
            Expression::TSAsExpression(inner) => &inner.expression,
            Expression::TSSatisfiesExpression(inner) => &inner.expression,
            Expression::TSNonNullExpression(inner) => &inner.expression,
            Expression::TSTypeAssertion(inner) => &inner.expression,
            Expression::TSInstantiationExpression(inner) => &inner.expression,
            _ => break,
        };
    }
    current
}

/// Whether evaluating the object only makes this property's function.
fn is_function(property: &ObjectProperty) -> bool {
    property.kind == PropertyKind::Init
        && matches!(
            unwrap_ts_node(&property.value),
            Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_)
        )
}

/// Whether an object-property key is `get` or `set`, or may turn out to be: a
/// `computed` key that is not written out as a literal is only known at run time.
fn may_name_an_accessor(key: &PropertyKey, computed: bool) -> bool {
    let is_accessor = |name: &str| matches!(name, "get" | "set");
    if let PropertyKey::StaticIdentifier(id) = key {
        return is_accessor(id.name.as_str());
    }
    match key.as_expression().map(unwrap_ts_node) {
        Some(Expression::StringLiteral(name)) => is_accessor(name.value.as_str()),
        Some(Expression::TemplateLiteral(name)) if name.expressions.is_empty() => name
            .single_quasi()
            .is_some_and(|name| is_accessor(name.as_str())),
        Some(literal) if literal.is_literal() => false,
        _ => computed,
    }
}
