//! Build an [`EvalEnv`] from an OXC program AST.
//!
//! Walks top-level declarations, lowers each to its TRANSIENT typed-IR parts,
//! and populates the type and value symbol tables with the content-free
//! facts + locators minted from those parts (the transient typed IR is
//! discarded; bodies are lowered again on demand through the shared
//! resolver's body service).
use verter_session_query::analysis::field_path::PathSegment;
use verter_session_query::analysis::indexed_value::IndexedValueReadRoot;
use verter_session_query::analysis::signature_params::narrow_signature_type_params;

use std::io::Write;
use std::sync::{Arc, OnceLock};

use crate::analysis::class_field_value::ClassField;
use verter_session_query::declarations::class_fields::ClassFieldValues;

#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
#[cfg(target_arch = "wasm32")]
use web_time::Instant;

use oxc_ast::ast::{
    ArrowFunctionExpression, BinaryOperator, BindingPattern, Class, ClassElement, Declaration,
    ExportDefaultDeclarationKind, Expression, FormalParameters, Function, MethodDefinition,
    MethodDefinitionKind, ObjectExpression, ObjectPropertyKind, Program, PropertyKey, PropertyKind,
    Statement, TSAccessibility, TSEnumDeclaration, TSExternalModuleDeclaration,
    TSInterfaceDeclaration, TSModuleBlock, TSNamespaceDeclaration, TSNamespaceDeclarationBody,
    TSSignature, TSThisParameter, TSType, TSTypeAliasDeclaration, TSTypeName,
    TSTypeOperatorOperator, TSTypeParameterDeclaration, UnaryExpression, UnaryOperator,
    VariableDeclarationKind, VariableDeclarator,
};
use oxc_ast_visit::Visit;
use verter_session_query::analysis::fact_projection::{
    signature_return_reference_head_fact, value_type_annotation_fact,
};
use verter_session_query::analysis::top_level_owners::{
    TopLevelOwnerTable, TopLevelStatementOwner,
};
use verter_session_query::declarations::*;

use crate::analysis::namespace_walk::for_each_namespace;
use oxc_span::GetSpan;
use verter_parser::utils::oxc::script::route_inventory::statements_have_export_declarations;
use verter_session_query::source::transient_parts::{
    LoweredSignatureOrigin, LoweredSignatureParts,
};
use verter_span::Span;
use verter_type_expr::facts::{
    AuthoredReferenceHeadFact, ClosedTypeFact, DeclaredLiteralFreshness, EnumMemberEntry,
    EnumMemberFact, EnumMemberNamesFact, EnumPrimitiveDomain, FlowFunctionReturnIdentity,
    FunctionParamFact, FunctionPartIdentity, FunctionReturnSource, FunctionSignatureFact,
    IndexSignatureFact, InferenceUnavailableReason, KeyTypeShape, LeafTypeFact, MemberHeaderFact,
    NarrowTypeParam, ObjectMemberFact, ObjectMethodFact, ObjectPropertyFact, ObjectShapeFact,
    SemanticTypeSource, SpreadMemberFact, TypeParamDeclFact, TypeParamVariance,
};
use verter_type_expr::locators::{
    AuthoredAnchor, AuthoredBodyLocator, FunctionReturnLocator, LocatorSymbolSpace,
    TypeBodyPathStep, TypeBodySlot, TypeParamBoundPosition,
};
use verter_type_expr::span_origins::{
    DeclContributorAnchor, FunctionParamSelector, FunctionParamSpanOrigin, FunctionSpansOrigin,
    IndexSignatureSpansOrigin, MemberSpansOrigin, SourceSynthetic,
};
use verter_type_expr::{
    AuthoredPropertyKey, FunctionExpr, FunctionParam, FunctionSpans, IndexSignature,
    IndexSignatureSpans, IndexedValueLiteralMode, LiteralValue, MemberSpans, MemberVisibility,
    MethodSignature, ObjectExpr, ObjectMember, ObjectMethodKind, PrimitiveName, TopLevelOwnerId,
    TupleElement, TypeAuthoredPropertyKey, TypeExpr, TypeParam, ValueRef,
};
use verter_type_expr_oxc::{lower_property_key, lower_return_annotation, lower_ts_type};

#[path = "type_eval_build_shallow.rs"]
mod shallow;

use verter_type_expr::{IndexedElaboratedProperty, IndexedElaborationForm, IndexedReportSite};
pub use verter_type_expr::{
    IndexedValueCall, IndexedValueCallArg, IndexedValueCallKind, IndexedValueExpression,
};

/// One direct input of an indexed call, excluding inputs of nested calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexedCallReadSite {
    Argument(usize),
    Receiver,
}

/// Rebase substring-relative program points to their containing source file.
pub fn offset_indexed_value_expression(expression: &mut IndexedValueExpression, base: u32) {
    map_indexed_value_expression_spans(expression, |span| {
        Span::new(
            span.start.saturating_add(base),
            span.end.saturating_add(base),
        )
    });
}

/// Replace every range the record holds by what `map` gives for it; a point
/// is an empty range. The records nested in a record are visited from an
/// explicit stack.
pub fn map_indexed_value_expression_spans(
    expression: &mut IndexedValueExpression,
    mut map: impl FnMut(Span) -> Span,
) {
    let mut pending = vec![expression];
    while let Some(expression) = pending.pop() {
        match expression {
            IndexedValueExpression::Value(_) => {}
            IndexedValueExpression::UnsupportedCall { point }
            | IndexedValueExpression::TemplateStrings { point } => {
                *point = map(Span::new(*point, *point)).start;
            }
            IndexedValueExpression::Member { object, .. } => pending.push(object),
            IndexedValueExpression::Call(call) => {
                call.point = map(Span::new(call.point, call.point)).start;
                let report = map(Span::new(call.report_point, call.report_end));
                (call.report_point, call.report_end) = (report.start, report.end);
                let IndexedValueCall {
                    callee,
                    receiver,
                    args,
                    ..
                } = call;
                pending.push(callee);
                if let Some(receiver) = receiver.as_mut() {
                    pending.push(receiver);
                }
                for argument in Arc::make_mut(args) {
                    argument.point = map(Span::new(argument.point, argument.point)).start;
                    argument.report.map_spans(&mut map);
                    pending.push(&mut argument.expression);
                }
            }
        }
    }
}

/// The object and name of a static member read whose object is a value the
/// indexed domain evaluates: a direct call, construct or tagged template,
/// an object, array or primitive literal (`[1, "a"].filter`, `"ab".concat`),
/// or a member read off one (`f().a.b`). Its value is the object's member
/// ([`IndexedValueExpression::Member`]), read through the object's
/// apparent type as the checker reads it.
fn member_of_evaluated_value<'a>(
    expr: &'a Expression<'a>,
) -> Option<(&'a Expression<'a>, &'a str)> {
    let Expression::StaticMemberExpression(member) = unwrap_expression_wrappers(expr) else {
        return None;
    };
    if member.optional {
        return None;
    }
    let mut root = &member.object;
    loop {
        match unwrap_expression_wrappers(root) {
            Expression::CallExpression(call) if !call.optional => {
                return Some((&member.object, member.property.name.as_str()));
            }
            Expression::NewExpression(_)
            | Expression::TaggedTemplateExpression(_)
            | Expression::ArrayExpression(_)
            | Expression::ObjectExpression(_)
            | Expression::StringLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::BigIntLiteral(_) => {
                return Some((&member.object, member.property.name.as_str()));
            }
            Expression::StaticMemberExpression(inner) if !inner.optional => root = &inner.object,
            _ => return None,
        }
    }
}

/// Tracing switch of an instrumentation build. Every other build reads no
/// environment here.
fn type_expand_debug_enabled() -> bool {
    if !cfg!(feature = "semantic-observe") {
        return false;
    }
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var_os("VERTER_COMPONENT_META_DEBUG").is_some()
            || std::env::var_os("VERTER_META_DEBUG").is_some()
    })
}

fn type_expand_debug(message: impl FnOnce() -> String) {
    if type_expand_debug_enabled() {
        let mut stderr = std::io::stderr().lock();
        let _ = writeln!(stderr, "[verter-type-expand] {}", message());
        let _ = stderr.flush();
    }
}

fn expansion_metadata_hit_budget(
    exactness: verter_session_query::analysis::type_expand::ExpansionExactness,
    diagnostics: &[verter_session_query::analysis::type_expand::ExpansionDiagnostic],
) -> bool {
    exactness == verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete
        && diagnostics.iter().any(|diagnostic| {
            diagnostic.reason == verter_session_query::analysis::type_expand::ExpansionStopReason::BudgetExceeded
        })
}

struct ExpandStageLog<'a> {
    macro_index: usize,
    macro_kind: verter_session_query::analysis::types::AnalyzedMacroKind,
    stage: &'a str,
    target: &'a str,
    started: Instant,
    start_steps: usize,
}

fn log_expand_stage(
    log: ExpandStageLog<'_>,
    exactness: verter_session_query::analysis::type_expand::ExpansionExactness,
    execution_status: verter_session_query::analysis::type_expand::ExpansionExecutionStatus,
    diagnostics: &[verter_session_query::analysis::type_expand::ExpansionDiagnostic],
    env: Option<&EvalEnv>,
) {
    type_expand_debug(|| {
        format!(
            "expand_macro_types:item macro_index={} macro_kind={:?} stage={} target={} took {:?} steps_delta={} exactness={:?} execution_status={:?} diagnostics={} budget_hit={}",
            log.macro_index,
            log.macro_kind,
            log.stage,
            log.target,
            log.started.elapsed(),
            env.map(|env| env.steps().saturating_sub(log.start_steps))
                .unwrap_or(0),
            exactness,
            execution_status,
            diagnostics.len(),
            expansion_metadata_hit_budget(exactness, diagnostics),
        )
    });
}

fn log_expand_stage_start(log: &ExpandStageLog<'_>) {
    type_expand_debug(|| {
        format!(
            "expand_macro_types:item_start macro_index={} macro_kind={:?} stage={} target={} steps={}",
            log.macro_index,
            log.macro_kind,
            log.stage,
            log.target,
            log.start_steps,
        )
    });
}

/// Producer context for one whole-file eval-env lowering walk.
///
/// Carries the PRODUCING canonical id — the anchor canonical every
/// producer-emitted authored locator / span-origin fact names
/// (`AuthoredAnchor.canonical_id`). Locators/origins are minted ONLY where the
/// OXC nodes are in scope (this walk); a pre-lowered consumer cannot recover
/// them. Callers building a whole-file environment supply the file's canonical
/// id; test fixtures supply a deterministic fixture canonical.
#[derive(Debug, Clone)]
pub struct BuildEvalEnvContext {
    /// Canonical id of the file whose parse this walk lowers.
    pub canonical_id: Arc<str>,
}

impl BuildEvalEnvContext {
    /// Context anchored at `canonical_id`.
    pub fn new(canonical_id: impl Into<Arc<str>>) -> Self {
        Self {
            canonical_id: canonical_id.into(),
        }
    }
}

/// Per-statement producer context: the whole-walk build context plus this
/// statement's PRODUCER-EMITTED contributor index (the `program.body` ordinal —
/// the `DeclContributorAnchor` ordinal authored span-origin minting anchors
/// to). Selective per-statement lowering passes the statement's ORIGINAL
/// top-level index (recorded by the header index's `contributors` locators),
/// never a renumbered position.
#[derive(Debug, Clone, Copy)]
pub struct StatementLowerCtx<'a> {
    /// The whole-walk build context (the anchor canonical).
    pub build: &'a BuildEvalEnvContext,
    /// This statement's `program.body` ordinal.
    pub contributor_index: u32,
    /// Validated lexical owner coordinates of this statement.
    pub statement_owner: TopLevelStatementOwner,
}

impl<'a> StatementLowerCtx<'a> {
    #[must_use]
    pub fn ordinary_file(build: &'a BuildEvalEnvContext, contributor_index: u32) -> Self {
        Self {
            build,
            contributor_index,
            statement_owner: TopLevelStatementOwner {
                owner: TopLevelOwnerId::ordinary_file(),
                owner_local_ordinal: contributor_index,
            },
        }
    }

    #[must_use]
    pub fn from_contributor_anchor(
        build: &'a BuildEvalEnvContext,
        anchor: DeclContributorAnchor,
    ) -> Self {
        Self {
            build,
            contributor_index: anchor.contributor_index,
            statement_owner: TopLevelStatementOwner {
                owner: anchor.owner,
                owner_local_ordinal: anchor.owner_local_ordinal,
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Transient lowered declaration parts
// ---------------------------------------------------------------------------

/// TRANSIENT lowered parts of one TYPE declaration: the fully-lowered typed-IR
/// view the producer builds, derives facts and locators from, and DISCARDS.
/// Returned by the shared statement lowering so in-crate lowering tests can
/// characterize the lowering semantics the fact minting consumes. Never stored
/// on [`EvalEnv`] or any cache.
#[derive(Debug, Clone)]
pub struct LoweredTypeDeclParts {
    pub name: String,
    pub kind: TypeDeclKind,
    /// Lowered type-parameter headers (constraint/default typed IR included).
    pub type_parameters: Vec<TypeParam>,
    /// Each type parameter's authored variance annotation, by ordinal;
    /// shorter than `type_parameters` when the tail is unannotated.
    pub type_parameter_variances: Vec<TypeParamVariance>,
    /// The fully-lowered declaration body.
    pub body: TypeExpr,
    /// Statically-named members whose authored annotations are exactly
    /// `unique symbol` — object-type-literal and interface property
    /// members, including intersection arms.
    pub unique_symbol_members: Vec<String>,
    /// Whether the declaration is a type alias whose authored body is the
    /// `intrinsic` keyword (`type NoInfer<T> = intrinsic`).
    pub intrinsic: bool,
}

/// TRANSIENT lowered parts of one VALUE declaration.
#[derive(Debug, Clone)]
pub struct LoweredValueDeclParts {
    pub name: String,
    pub kind: ValueDeclKind,
    /// Exact declaration-site nominality for an authored `unique symbol`
    /// annotation.
    pub is_unique_symbol: bool,
    /// Statically-named MEMBERS whose authored annotations are exactly
    /// `unique symbol` — class statics and object-type-literal annotation
    /// members. The lowered [`TypeExpr`] erases the `unique` keyword, so this
    /// list is the only member-level nominal record; a `typeof Root.Member`
    /// reference to a listed member denotes the member's own nominal type.
    pub unique_symbol_members: Vec<String>,
    /// The lowered annotation typed IR: the authored TS annotation, the JSDoc
    /// `@type` payload, or the initializer-inferred type (in that precedence).
    pub type_annotation: Option<TypeExpr>,
    /// Whether [`type_annotation`](Self::type_annotation) is an AUTHORED
    /// annotation (TS annotation or JSDoc `@type`) vs initializer-inferred.
    /// Drives the minted annotation SOURCE: an authored annotation is its
    /// decl-body locator; an inferred one is carried as a closed leaf fact
    /// when trivially closed, else recovered by demand.
    pub annotation_is_authored: bool,
    /// Typed refusal when initializer inference could not safely produce an
    /// exact annotation. Mutually exclusive with `type_annotation`.
    pub inference_unavailable: Option<InferenceUnavailableReason>,
    /// Root offset of the indexed parsed expression that supplies an inferred
    /// value when no `TypeExpr` annotation is stored.
    pub expression_source_offset: Option<u32>,
    /// Lowered function signatures (source order within this declaration).
    pub signatures: Vec<LoweredSignatureParts>,
    /// Lowered object shape (const object initializer / class constructor
    /// shape).
    pub object_shape: Option<ObjectExpr>,
    /// Ordered enum member inventory (`Some` exactly for an enum decl).
    pub enum_members: Option<Vec<(String, EnumMemberValue)>>,
    /// Enum member-NAME inventory fact (`Some` exactly for an enum decl).
    pub enum_member_names: Option<EnumMemberNamesFact>,
    /// Whether the declared type is a widening literal type (a `const`
    /// initialized with a literal, see [`DeclaredLiteralFreshness`]).
    pub literal_freshness: DeclaredLiteralFreshness,
    /// The positions of the initializer-inferred annotation whose widening
    /// waits on the bindings they read; `None` when it has none.
    pub read_provenance: Option<Arc<verter_type_expr::DeclaredReadProvenance>>,
}

/// The TRANSIENT lowered parts one top-level statement contributes, routed to
/// their target inventory scope. Registration order within each vector is the
/// statement's own declaration order.
#[derive(Debug, Clone, Default)]
pub struct LoweredStatementParts {
    pub type_decls: Vec<LoweredTypeDeclParts>,
    pub value_decls: Vec<LoweredValueDeclParts>,
    pub aug_type_decls: Vec<(AugmentationScopeKind, LoweredTypeDeclParts)>,
    pub aug_value_decls: Vec<(AugmentationScopeKind, LoweredValueDeclParts)>,
    /// `export default class C` / `export default interface I` — after
    /// registration, mirror the declared-name type symbol under the `default`
    /// export name (see [`alias_default_export_type_symbol`]).
    pub alias_default_type_to: Option<String>,
    /// INPUT, not output: the header walk's classification of the class
    /// fields this lowering meets ([`ClassFieldValues`]), read instead of
    /// walking an initializer again.
    pub class_fields: Arc<ClassFieldValues>,
}

impl LoweredStatementParts {
    /// Empty parts that read `class_fields`.
    fn reading(class_fields: &Arc<ClassFieldValues>) -> Self {
        Self {
            class_fields: Arc::clone(class_fields),
            ..Self::default()
        }
    }
}

/// Build an inventory environment from an OXC program AST.
///
/// Lowers each statement's declarations to TRANSIENT typed-IR parts, mints the
/// content-free facts + locators the inventory stores, and discards the
/// transient forms:
/// - Type aliases / interfaces / classes → [`TypeDeclInfo`] (body slot +
///   header facts)
/// - Functions / variables / enums → [`ValueDeclInfo`] (annotation /
///   signature / shape / enum facts)
pub fn build_eval_env(program: &Program<'_>, source: &str, ctx: &BuildEvalEnvContext) -> EvalEnv {
    let owners = TopLevelOwnerTable::ordinary_file(program.body.len());
    // No header walk ran: each class's fields are classified as it lowers.
    build_eval_env_with_owners(program, source, ctx, &owners, &Arc::default())
}

/// Build an eval environment under an explicit validated lexical-owner table.
///
/// `class_fields` is the header walk's classification of the program's
/// class fields ([`ClassFieldValues`]); a class it does not cover is
/// classified as it lowers.
pub fn build_eval_env_with_owners(
    program: &Program<'_>,
    source: &str,
    ctx: &BuildEvalEnvContext,
    owners: &TopLevelOwnerTable,
    class_fields: &Arc<ClassFieldValues>,
) -> EvalEnv {
    assert_eq!(
        owners.len(),
        program.body.len(),
        "validated owner table must cover the lowered program exactly"
    );
    let mut env = EvalEnv::new();

    for (contributor_index, stmt) in program.body.iter().enumerate() {
        let statement_owner = owners.statement(contributor_index);
        let Some(contributor_index) = u32::try_from(contributor_index).ok() else {
            break;
        };
        lower_top_level_statement(
            stmt,
            StatementLowerCtx {
                build: ctx,
                contributor_index,
                statement_owner,
            },
            source,
            program.source_type.is_typescript_definition(),
            class_fields,
            &mut env,
        );
    }

    // JSDoc `@typedef {T} Name` declarations are first-class REGULAR types: a
    // `/** @typedef {{a: number}} Alias */` block declares `Alias` exactly like
    // a TS `type Alias = { a: number }`. Register them on the SAME type-symbol
    // registry the TS declarations above populated, so a later `@type {Alias}`
    // or bare `Alias` reference resolves through the shared dispatch with no
    // JSDoc-specific path. This runs AFTER the statement walk so a real TS
    // declaration of the same name always wins (TS-decl precedence).
    register_jsdoc_typedefs(program, source, ctx, owners, &mut env);

    // NOTE: a value whose annotation REFERENCES a named type (`a: Shape`) does
    // NOT copy that type's `unique_symbol_members` onto its own fact here. A
    // same-file bare-name match is scope-blind (shadowing, imports), and the
    // copy would anchor the member's nominal identity on the VALUE — where tsc
    // unifies `typeof a.K` and `typeof b.K` through the one interface member
    // type. Certification through a named type happens at consumption, in
    // `ProjectSemanticDispatch::member_nominal_typeof`, through the annotation
    // fact's own `name_resolution` (the proper scope-aware authority), and
    // anchors the identity on the TYPE declaration it resolves to.
    env
}

/// Lower ONE top-level statement's declarations into `env`.
///
/// The statement-granular lowering entry: [`build_eval_env`] folds every
/// statement through it, and the lazy declaration-body service lowers only
/// a demanded symbol's contributing statements through the same arms — one
/// shared lowering path, no per-consumer fork. JSDoc `@typedef`
/// registration is NOT part of the statement walk (it reads the program's
/// comments); whole-env builds run [`build_eval_env`], selective demands
/// register a demanded typedef through
/// [`lower_jsdoc_typedef_named`].
///
/// `ctx` is the producer-emitted anchor context (producing canonical +
/// contributor index) the minted authored locators / span origins anchor to.
pub fn lower_top_level_statement(
    stmt: &Statement<'_>,
    ctx: StatementLowerCtx<'_>,
    source: &str,
    declaration_file: bool,
    class_fields: &Arc<ClassFieldValues>,
    env: &mut EvalEnv,
) {
    let parts = lower_statement_parts(stmt, source, declaration_file, class_fields);
    register_statement_parts(parts, ctx, env);
}

/// Lower ONE top-level statement to its TRANSIENT declaration parts, without
/// registering anything. The single dispatch both the production registration
/// walk and the in-crate lowering tests consume — one lowering path, no fork.
///
/// `declaration_file` says the statement belongs to a declaration file,
/// where every declaration is ambient. `class_fields` is the header walk's
/// classification of the class fields ([`ClassFieldValues`]).
pub fn lower_statement_parts(
    stmt: &Statement<'_>,
    source: &str,
    declaration_file: bool,
    class_fields: &Arc<ClassFieldValues>,
) -> LoweredStatementParts {
    let mut out = LoweredStatementParts::reading(class_fields);
    collect_statement_parts(stmt, source, declaration_file, &mut out);
    out
}

/// Lower one top-level statement under Svelte 5 runes semantics.
///
/// This is deliberately a narrow extension of [`lower_statement_parts`], not a
/// second declaration-lowering engine: the ordinary statement walk produces
/// the complete transient declaration inventory first, then this function
/// replaces only an inferred top-level variable annotation whose initializer
/// is a supported identity-like rune call (`$state`, `$state.raw`,
/// `$state.snapshot`, `$state.eager`, `$derived`, or `$derived.by`). Explicit
/// TypeScript/JSDoc annotations continue to win, and callers must select this
/// entry only after the component's scope-aware mode classifier has proved
/// runes mode. Consequently a legacy store accessor named `$state` is never
/// reinterpreted as a rune.
pub fn lower_svelte_runes_statement_parts(
    stmt: &Statement<'_>,
    source: &str,
    class_fields: &Arc<ClassFieldValues>,
) -> LoweredStatementParts {
    let mut out = lower_statement_parts(stmt, source, false, class_fields);
    apply_svelte_rune_initializer_inference(stmt, source, &mut out.value_decls);
    out
}

/// Mint the stored facts/locators from TRANSIENT statement parts and register
/// them on `env`, discarding the transient typed IR.
///
/// Public alongside [`lower_statement_parts`] so a demand-time producer can
/// SPLIT the two steps — retain the transient lowered bodies it needs for
/// fact-production (the decl-body content fingerprint) between lowering and
/// registration — without forking the lowering path. The retained transients
/// remain fact-production intermediates; only the minted facts/locators are
/// registered.
pub fn register_statement_parts(
    parts: LoweredStatementParts,
    ctx: StatementLowerCtx<'_>,
    env: &mut EvalEnv,
) {
    let LoweredStatementParts {
        type_decls,
        value_decls,
        aug_type_decls,
        aug_value_decls,
        alias_default_type_to,
        class_fields: _,
    } = parts;
    for parts in type_decls {
        env.add_type(mint_type_decl(
            &parts,
            &ctx.build.canonical_id,
            ctx.statement_owner.owner,
        ));
    }
    for parts in value_decls {
        env.add_value(mint_value_decl(&parts, &ctx.build.canonical_id, ctx));
    }
    for (scope, parts) in aug_type_decls {
        env.add_augmentation_type(
            scope,
            mint_type_decl(&parts, &ctx.build.canonical_id, ctx.statement_owner.owner),
        );
    }
    for (scope, parts) in aug_value_decls {
        env.add_augmentation_value(scope, mint_value_decl(&parts, &ctx.build.canonical_id, ctx));
    }
    if let Some(name) = alias_default_type_to {
        alias_default_export_type_symbol(env, ctx.statement_owner.owner, &name);
    }
}

fn collect_statement_parts(
    stmt: &Statement<'_>,
    source: &str,
    declaration_file: bool,
    out: &mut LoweredStatementParts,
) {
    match stmt {
        Statement::TSTypeAliasDeclaration(decl) => {
            out.type_decls.push(lower_named_type_alias_parts(
                decl,
                source,
                decl.id.name.to_string(),
            ));
        }
        Statement::TSInterfaceDeclaration(decl) => {
            out.type_decls.push(lower_named_interface_parts(
                decl,
                source,
                decl.id.name.to_string(),
            ));
        }
        Statement::TSNamespaceDeclaration(module) => {
            collect_module_declaration(module, source, out, None, declaration_file);
        }
        Statement::TSExternalModuleDeclaration(module) => {
            collect_external_module_declaration(module, source, out);
        }
        Statement::TSGlobalDeclaration(global) => {
            collect_augmentation_block(&global.body, source, out, AugmentationScopeKind::Global);
        }
        Statement::ClassDeclaration(decl) => {
            collect_class(decl, source, out);
        }
        Statement::TSEnumDeclaration(decl) => {
            collect_enum(decl, decl.id.name.to_string(), declaration_file, out);
        }
        Statement::FunctionDeclaration(func) => {
            if let Some(parts) = lower_function_parts(func, source) {
                out.value_decls.push(parts);
            }
        }
        Statement::VariableDeclaration(var_decl) => {
            for decl in &var_decl.declarations {
                for parts in lower_variable_parts(decl, var_decl.kind, source, None) {
                    out.value_decls.push(parts);
                }
            }
        }
        Statement::ExportDeclaration(export) => {
            let decl = &export.declaration;
            collect_from_declaration(decl, source, declaration_file, out);
        }
        Statement::ExportDefaultDeclaration(export) => match &export.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(func) => {
                if let Some(parts) = lower_function_parts(func, source) {
                    out.value_decls.push(parts);
                }
            }
            ExportDefaultDeclarationKind::ClassDeclaration(cls) => {
                collect_class(cls, source, out);
                // `export default class Props { … }` exports the class under
                // the `default` export name (the named identifier is NOT a
                // separate export — see ShallowFileState's default-export
                // contract), but the class lowering keys the instance shape
                // under the declared name `Props`. A barrel that reaches this
                // file resolves the `(canonical, "default")` route, so the
                // class body must also be reachable under `default`. Alias the
                // declared-name type symbol into a `default` entry (same body
                // slot, same params) so the prepared-decl lookup at the
                // resolved default route hydrates the class.
                out.alias_default_type_to = class_or_function_default_name(&cls.id);
            }
            ExportDefaultDeclarationKind::TSInterfaceDeclaration(iface) => {
                out.type_decls.push(lower_named_interface_parts(
                    iface,
                    source,
                    iface.id.name.to_string(),
                ));
                out.alias_default_type_to = Some(iface.id.name.to_string());
            }
            other => {
                if let Some(expr) = other.as_expression() {
                    out.value_decls
                        .push(lower_default_expression_parts(expr, source));
                }
            }
        },
        _ => {}
    }
    collect_hoisted_vars(stmt, source, out);
}

/// Where a `var` a top-level statement declares inside a nested block takes
/// its type from.
#[derive(Clone, Copy)]
pub(crate) enum HoistedVarSource<'s, 'a> {
    /// An ordinary declarator: its annotation or its initializer.
    Declarator,
    /// The loop variable of a `for…in`: a property key, `string`.
    ForInKey,
    /// The loop variable of a `for…of` over `iterated`: one element of it.
    ForOfElement(&'s Expression<'a>),
}

/// Visit every `var` declarator a top-level statement declares INSIDE its
/// nested blocks. A `var` is scoped to the top level it hoists to, not to
/// the block that spells it; function and class bodies are scopes of their
/// own and are never entered, and `let` / `const` stay block-scoped. The
/// statement's own top-level declarators are not nested and are not visited.
pub(crate) fn for_each_hoisted_var<'s, 'a>(
    stmt: &'s Statement<'a>,
    visit: &mut dyn FnMut(&'s VariableDeclarator<'a>, HoistedVarSource<'s, 'a>),
) {
    walk_hoisted_vars(stmt, false, visit);
}

fn walk_hoisted_vars<'s, 'a>(
    stmt: &'s Statement<'a>,
    nested: bool,
    visit: &mut dyn FnMut(&'s VariableDeclarator<'a>, HoistedVarSource<'s, 'a>),
) {
    let declarators =
        |declaration: &'s oxc_ast::ast::VariableDeclaration<'a>,
         source: HoistedVarSource<'s, 'a>,
         visit: &mut dyn FnMut(&'s VariableDeclarator<'a>, HoistedVarSource<'s, 'a>)| {
            if declaration.kind == VariableDeclarationKind::Var {
                for declarator in &declaration.declarations {
                    visit(declarator, source);
                }
            }
        };
    match stmt {
        Statement::VariableDeclaration(declaration) if nested => {
            declarators(declaration, HoistedVarSource::Declarator, visit);
        }
        Statement::BlockStatement(block) => {
            for inner in &block.body {
                walk_hoisted_vars(inner, true, visit);
            }
        }
        Statement::IfStatement(branch) => {
            walk_hoisted_vars(&branch.consequent, true, visit);
            if let Some(alternate) = &branch.alternate {
                walk_hoisted_vars(alternate, true, visit);
            }
        }
        Statement::ForStatement(for_statement) => {
            if let Some(oxc_ast::ast::ForStatementInit::VariableDeclaration(declaration)) =
                &for_statement.init
            {
                declarators(declaration, HoistedVarSource::Declarator, visit);
            }
            walk_hoisted_vars(&for_statement.body, true, visit);
        }
        Statement::ForInStatement(for_in) => {
            if let oxc_ast::ast::ForStatementLeft::VariableDeclaration(declaration) = &for_in.left {
                declarators(declaration, HoistedVarSource::ForInKey, visit);
            }
            walk_hoisted_vars(&for_in.body, true, visit);
        }
        Statement::ForOfStatement(for_of) => {
            if let oxc_ast::ast::ForStatementLeft::VariableDeclaration(declaration) = &for_of.left {
                // An awaited loop reads an async iterable's elements, which
                // this reading does not model: the loop variable stays
                // untyped.
                let source = if for_of.r#await {
                    HoistedVarSource::Declarator
                } else {
                    HoistedVarSource::ForOfElement(&for_of.right)
                };
                declarators(declaration, source, visit);
            }
            walk_hoisted_vars(&for_of.body, true, visit);
        }
        Statement::WhileStatement(loop_statement) => {
            walk_hoisted_vars(&loop_statement.body, true, visit);
        }
        Statement::DoWhileStatement(loop_statement) => {
            walk_hoisted_vars(&loop_statement.body, true, visit);
        }
        Statement::TryStatement(try_statement) => {
            for inner in &try_statement.block.body {
                walk_hoisted_vars(inner, true, visit);
            }
            if let Some(handler) = &try_statement.handler {
                for inner in &handler.body.body {
                    walk_hoisted_vars(inner, true, visit);
                }
            }
            if let Some(finalizer) = &try_statement.finalizer {
                for inner in &finalizer.body {
                    walk_hoisted_vars(inner, true, visit);
                }
            }
        }
        Statement::SwitchStatement(switch) => {
            for case in &switch.cases {
                for inner in &case.consequent {
                    walk_hoisted_vars(inner, true, visit);
                }
            }
        }
        Statement::LabeledStatement(labeled) => walk_hoisted_vars(&labeled.body, true, visit),
        Statement::WithStatement(with) => walk_hoisted_vars(&with.body, true, visit),
        _ => {}
    }
}

/// The type of one element of a `for…of` loop's iterated value: an array's
/// element, a tuple's elements, a string's characters. `None` for any other
/// iterated value, which this reading does not model.
fn iterated_element_type(iterated: &Expression<'_>, source: &str) -> Option<TypeExpr> {
    let iterated =
        infer_declaration_expression_type(iterated, source, TopLevelLiteralPolicy::Widen).ok()?;
    match &iterated {
        TypeExpr::Array { element, .. } => Some(element.as_ref().clone()),
        TypeExpr::Primitive(PrimitiveName::String) => {
            Some(TypeExpr::Primitive(PrimitiveName::String))
        }
        _ => None,
    }
}

/// Lower the `var` declarators a top-level statement hoists out of its
/// nested blocks (see [`for_each_hoisted_var`]). A `for…in` key is a
/// `string`; a `for…of` variable is an element of the iterated value.
fn collect_hoisted_vars(stmt: &Statement<'_>, source: &str, out: &mut LoweredStatementParts) {
    for_each_hoisted_var(stmt, &mut |declarator, hoisted| {
        let lowered = lower_variable_parts(declarator, VariableDeclarationKind::Var, source, None);
        // A destructuring declarator binds each element from its pattern.
        if !matches!(declarator.id, BindingPattern::BindingIdentifier(_)) {
            out.value_decls.extend(lowered);
            return;
        }
        let Some(mut parts) = lowered.into_iter().next() else {
            return;
        };
        // A loop variable takes its type from the loop, not from the
        // implicit `any` of a declarator without an initializer; an
        // iterated value this reading does not model leaves it untyped.
        if !parts.annotation_is_authored && declarator.init.is_none() {
            match hoisted {
                HoistedVarSource::Declarator => {}
                HoistedVarSource::ForInKey => {
                    parts.type_annotation = Some(TypeExpr::Primitive(PrimitiveName::String));
                }
                HoistedVarSource::ForOfElement(iterated) => {
                    parts.type_annotation = iterated_element_type(iterated, source);
                }
            }
        }
        out.value_decls.push(parts);
    });
}

/// Register the JSDoc `@typedef {T} Name` declaration named `name` into
/// `env`, applying the same TS-decl precedence as the whole-env walk: a
/// name a TS declaration already claimed in `env` is skipped. Returns
/// the registered typedef's TRANSIENT lowered body (`None` when nothing
/// registered) so the demanding producer can derive body-sensitive facts
/// (dependency roots, the decl-body content fingerprint) from the same
/// lowering that registered the facts — a fact-production intermediate,
/// never a persisted body.
///
/// The selective counterpart to the whole-env typedef registration inside
/// [`build_eval_env`] — a demanded symbol that exists only as a `@typedef`
/// lowers exactly its own `{T}` payload.
pub fn lower_jsdoc_typedef_named(
    comments: &[oxc_ast::Comment],
    source: &str,
    name: &str,
    ctx: &BuildEvalEnvContext,
    env: &mut EvalEnv,
) -> Option<crate::analysis::jsdoc::JsdocTypedef> {
    lower_jsdoc_typedef_named_matching(
        comments,
        source,
        name,
        TopLevelOwnerId::ordinary_file(),
        None,
        ctx,
        env,
    )
}

/// Lower one exact owner-qualified JSDoc typedef comment.
pub fn lower_jsdoc_typedef_at_comment(
    comments: &[oxc_ast::Comment],
    source: &str,
    name: &str,
    owner: TopLevelOwnerId,
    comment_start: u32,
    ctx: &BuildEvalEnvContext,
    env: &mut EvalEnv,
) -> Option<crate::analysis::jsdoc::JsdocTypedef> {
    lower_jsdoc_typedef_named_matching(comments, source, name, owner, Some(comment_start), ctx, env)
}

fn lower_jsdoc_typedef_named_matching(
    comments: &[oxc_ast::Comment],
    source: &str,
    name: &str,
    owner: TopLevelOwnerId,
    comment_start: Option<u32>,
    ctx: &BuildEvalEnvContext,
    env: &mut EvalEnv,
) -> Option<crate::analysis::jsdoc::JsdocTypedef> {
    if env.type_group_in(owner, name).is_some() {
        return None;
    }
    for typedef in crate::analysis::jsdoc::collect_jsdoc_typedefs(comments, source) {
        if typedef.name != name
            || comment_start.is_some_and(|start| typedef.comment_span.start != start)
        {
            continue;
        }
        let parts = LoweredTypeDeclParts {
            name: typedef.name.clone(),
            kind: TypeDeclKind::Alias,
            type_parameters: Vec::new(),
            type_parameter_variances: Vec::new(),
            body: typedef.body.clone(),
            unique_symbol_members: Vec::new(),
            intrinsic: false,
        };
        env.add_type(mint_type_decl(&parts, &ctx.canonical_id, owner));
        return Some(typedef);
    }
    None
}

/// Register each JSDoc `@typedef {T} Name` from the program's comments as a
/// `TypeDeclInfo` alias, skipping any name a TS declaration already claimed
/// (TS-decl precedence).
fn register_jsdoc_typedefs(
    program: &Program<'_>,
    source: &str,
    ctx: &BuildEvalEnvContext,
    owners: &TopLevelOwnerTable,
    env: &mut EvalEnv,
) {
    for typedef in crate::analysis::jsdoc::collect_jsdoc_typedefs(&program.comments, source) {
        let Some(attached_owner) = owners.resolve_comment_owner(
            typedef.attached_to,
            typedef.comment_span,
            program.body.iter().map(|statement| statement.span().start),
        ) else {
            continue;
        };
        if env
            .type_group_in(attached_owner.owner, &typedef.name)
            .is_some()
        {
            // A real TS `type`/`interface`/`class` of this name was registered
            // during the statement walk; it is authoritative.
            continue;
        }
        let parts = LoweredTypeDeclParts {
            name: typedef.name,
            kind: TypeDeclKind::Alias,
            type_parameters: Vec::new(),
            type_parameter_variances: Vec::new(),
            body: typedef.body,
            unique_symbol_members: Vec::new(),
            intrinsic: false,
        };
        env.add_type(mint_type_decl(
            &parts,
            &ctx.canonical_id,
            attached_owner.owner,
        ));
    }
}

fn collect_from_declaration(
    decl: &Declaration<'_>,
    source: &str,
    declaration_file: bool,
    out: &mut LoweredStatementParts,
) {
    match decl {
        Declaration::TSTypeAliasDeclaration(alias) => {
            out.type_decls.push(lower_named_type_alias_parts(
                alias,
                source,
                alias.id.name.to_string(),
            ));
        }
        Declaration::TSInterfaceDeclaration(iface) => {
            out.type_decls.push(lower_named_interface_parts(
                iface,
                source,
                iface.id.name.to_string(),
            ));
        }
        Declaration::TSNamespaceDeclaration(module) => {
            collect_module_declaration(module, source, out, None, declaration_file);
        }
        Declaration::TSExternalModuleDeclaration(module) => {
            collect_external_module_declaration(module, source, out);
        }
        Declaration::TSGlobalDeclaration(global) => {
            collect_augmentation_block(&global.body, source, out, AugmentationScopeKind::Global);
        }
        Declaration::ClassDeclaration(cls) => {
            collect_class(cls, source, out);
        }
        Declaration::TSEnumDeclaration(decl) => {
            collect_enum(decl, decl.id.name.to_string(), declaration_file, out);
        }
        Declaration::FunctionDeclaration(func) => {
            if let Some(parts) = lower_function_parts(func, source) {
                out.value_decls.push(parts);
            }
        }
        Declaration::VariableDeclaration(var_decl) => {
            for d in &var_decl.declarations {
                for parts in lower_variable_parts(d, var_decl.kind, source, None) {
                    out.value_decls.push(parts);
                }
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Fact / locator minting (transient parts → stored inventory)
// ---------------------------------------------------------------------------

/// The content-free anchor of a declared symbol's authored positions.
fn decl_anchor(
    canonical_id: &Arc<str>,
    owner: TopLevelOwnerId,
    name: &str,
    space: LocatorSymbolSpace,
) -> AuthoredAnchor {
    AuthoredAnchor {
        canonical_id: verter_type_expr::OwnedStr::from(canonical_id.clone()),
        owner,
        symbol: verter_type_expr::OwnedStr::from(name),
        space,
    }
}

/// A body slot at `anchor` with the given path.
fn anchored_slot(anchor: &AuthoredAnchor, path: Vec<TypeBodyPathStep>) -> TypeBodySlot {
    TypeBodySlot {
        anchor: anchor.clone(),
        path: path.into(),
    }
}

/// Narrow a lowered decl-header type-parameter list to its header facts: each
/// parameter's name + ordinal, plus the content-free locators of its AUTHORED
/// constraint / default bound positions (`[TypeParamBound { ordinal, position }]`
/// rooted at the declaration header — the one placement the closed path
/// vocabulary defines for type-parameter bounds).
/// The authored variance annotation of each parameter of a declaration's
/// type-parameter list (`in T`, `out T`, `in out T`), by ordinal.
fn type_param_variances(params: Option<&TSTypeParameterDeclaration<'_>>) -> Vec<TypeParamVariance> {
    params
        .map(|params| {
            params
                .params
                .iter()
                .map(|param| match (param.r#in, param.r#out) {
                    (true, true) => TypeParamVariance::InOut,
                    (true, false) => TypeParamVariance::In,
                    (false, true) => TypeParamVariance::Out,
                    (false, false) => TypeParamVariance::Unannotated,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn narrow_decl_header_type_params(
    params: &[TypeParam],
    variances: &[TypeParamVariance],
    anchor: &AuthoredAnchor,
) -> TypeParamDeclFact {
    TypeParamDeclFact {
        params: params
            .iter()
            .enumerate()
            .filter_map(|(index, param)| {
                let ordinal = u32::try_from(index).ok()?;
                let bound_slot = |position: TypeParamBoundPosition| {
                    anchored_slot(
                        anchor,
                        vec![TypeBodyPathStep::TypeParamBound { ordinal, position }],
                    )
                };
                Some(NarrowTypeParam {
                    name: param.name.clone(),
                    ordinal,
                    constraint: param
                        .constraint
                        .is_some()
                        .then(|| bound_slot(TypeParamBoundPosition::Constraint)),
                    default: param
                        .default
                        .is_some()
                        .then(|| bound_slot(TypeParamBoundPosition::Default)),
                    is_const: param.is_const,
                    variance: variances.get(index).copied().unwrap_or_default(),
                })
            })
            .collect(),
    }
}

/// Mint the stored [`TypeDeclInfo`] from transient type-decl parts: the
/// whole-body slot locator, the type-parameter header facts, and the direct
/// member-header facts — the body typed IR is derived from and discarded.
fn mint_type_decl(
    parts: &LoweredTypeDeclParts,
    canonical_id: &Arc<str>,
    owner: TopLevelOwnerId,
) -> TypeDeclInfo {
    let anchor = decl_anchor(canonical_id, owner, &parts.name, LocatorSymbolSpace::Type);
    TypeDeclInfo {
        name: parts.name.clone(),
        owner,
        declaration_id: 0,
        kind: parts.kind,
        type_parameters: narrow_decl_header_type_params(
            &parts.type_parameters,
            &parts.type_parameter_variances,
            &anchor,
        ),
        direct_member_headers: member_header_facts_from_body(&parts.body),
        unique_symbol_members: Arc::from(parts.unique_symbol_members.clone().into_boxed_slice()),
        body: anchored_slot(&anchor, Vec::new()),
        intrinsic: parts.intrinsic,
    }
}

/// The annotation SOURCE for a value declaration's annotation fact:
///
/// - an AUTHORED annotation (TS annotation / JSDoc `@type`) → its decl-body
///   locator (the value-space whole-decl slot addresses exactly the annotation
///   position);
/// - an INFERRED annotation that is a trivially-closed leaf (primitive /
///   literal) → the closed leaf fact;
/// - any other INFERRED annotation → `None`: no authored `TSType` node exists
///   to address and the shape is not closed-representable, so the type is
///   recovered by demanding the declaration (never a fabricated locator).
fn annotation_source(
    annotation: Option<&TypeExpr>,
    annotation_is_authored: bool,
    anchor: &AuthoredAnchor,
) -> Option<SemanticTypeSource> {
    let annotation = annotation?;
    if annotation_is_authored {
        return Some(SemanticTypeSource::Authored(AuthoredBodyLocator::DeclBody(
            anchored_slot(anchor, Vec::new()),
        )));
    }
    let leaf = match annotation {
        TypeExpr::Primitive(name) => LeafTypeFact::Primitive(*name),
        TypeExpr::Literal(LiteralValue::String(value)) => {
            LeafTypeFact::StringLiteral(value.clone())
        }
        TypeExpr::Literal(LiteralValue::Number(value)) => {
            LeafTypeFact::NumberLiteral(format_enum_number(*value))
        }
        TypeExpr::Literal(LiteralValue::Boolean(value)) => LeafTypeFact::BooleanLiteral(*value),
        _ => return None,
    };
    Some(SemanticTypeSource::Closed(ClosedTypeFact::Leaf(leaf)))
}

/// The span-recovery origin of one shape member at `ordinal`, under the owning
/// declaration's authored contributor statement.
fn shape_member_span_origin(contributor: DeclContributorAnchor, ordinal: u32) -> MemberSpansOrigin {
    MemberSpansOrigin::Authored {
        anchor: contributor,
        member_path: From::from(vec![ordinal]),
    }
}

/// The [`FunctionSpansOrigin`] for a transient signature, under the owning
/// declaration's contributor statement.
fn signature_spans_origin(
    origin: LoweredSignatureOrigin,
    contributor: DeclContributorAnchor,
) -> FunctionSpansOrigin {
    match origin {
        LoweredSignatureOrigin::DeclBody => FunctionSpansOrigin::AliasBody {
            anchor: contributor,
        },
        LoweredSignatureOrigin::ShapeMember { ordinal } => FunctionSpansOrigin::Member {
            anchor: contributor,
            member_path: From::from(vec![ordinal]),
        },
        LoweredSignatureOrigin::Synthetic => FunctionSpansOrigin::Synthetic(SourceSynthetic),
    }
}

/// Mint one [`FunctionSignatureFact`] from transient signature parts.
///
/// `first_step` roots every parameter / return locator at the signature's
/// authored position (`ValueSignature { ordinal }` for a value declaration's
/// own overload-group member; `Member { ordinal }` for an object-shape member
/// signature). A parameter slot mints ONLY for an authored positional TS
/// annotation — the one position the `FunctionParam` step derefs
/// (`params.items[ordinal].type_annotation`). An UNANNOTATED parameter has no
/// authored `TSType` to address, and a REST parameter lives past `params.items`
/// (its annotation, if any, is recovered whole-signature); both store
/// `ty: None` — the typed miss, never a fabricated slot. The rest span
/// selector still carries the honest `Rest` marker.
fn signature_fact(
    sig: &LoweredSignatureParts,
    anchor: &AuthoredAnchor,
    first_step: TypeBodyPathStep,
    contributor: DeclContributorAnchor,
    flow_identity: Option<(FunctionPartIdentity, u32)>,
) -> FunctionSignatureFact {
    let spans_origin = signature_spans_origin(sig.origin, contributor);
    FunctionSignatureFact {
        type_parameters: narrow_signature_type_params(&sig.type_parameters),
        parameters: sig
            .parameters
            .iter()
            .enumerate()
            .filter_map(|(index, param)| {
                let ordinal = u32::try_from(index).ok()?;
                Some(FunctionParamFact {
                    name: param.name.clone(),
                    optional: param.optional,
                    rest: param.rest,
                    has_ts_annotation: param.has_ts_annotation,
                    ty: (!param.rest && param.has_ts_annotation).then(|| {
                        anchored_slot(
                            anchor,
                            vec![first_step, TypeBodyPathStep::FunctionParam { ordinal }],
                        )
                    }),
                    span_origin: FunctionParamSpanOrigin {
                        function: spans_origin.clone(),
                        param: if param.rest {
                            FunctionParamSelector::Rest
                        } else {
                            FunctionParamSelector::Positional { ordinal }
                        },
                    },
                })
            })
            .collect(),
        // The return SOURCE: an authored TS annotation or a JSDoc `@returns`
        // recovery is a DECLARED carrier replayed through its content-free
        // slot; a body-derived return names the served function position the
        // whole-function producer answers; a bodiless / synthesized position
        // has no recoverable carrier. A member's authored return (the
        // transient IR does not record `has_authored_return` at member
        // positions) is the `NotInferred` + present-carrier case; a
        // synthesized constructor's self-type backfill is the same declared
        // replay. `spans_origin` remains the independent source-span
        // authority and therefore never fabricates an authored return span
        // for a body-derived position.
        return_source: if sig.has_authored_return {
            FunctionReturnSource::Declared(FunctionReturnLocator::Authored(anchored_slot(
                anchor,
                vec![first_step, TypeBodyPathStep::FunctionReturn],
            )))
        } else if let Some((function_part, overload_ordinal)) = flow_identity {
            FunctionReturnSource::Flow(FlowFunctionReturnIdentity {
                anchor: anchor.clone(),
                function_part,
                overload_ordinal,
            })
        } else if sig.jsdoc_return {
            FunctionReturnSource::Declared(FunctionReturnLocator::Jsdoc(anchored_slot(
                anchor,
                vec![first_step, TypeBodyPathStep::FunctionReturn],
            )))
        } else if sig.return_type.is_some() {
            // A declared-recovery carrier without an authored span (a
            // member's authored return — the transient IR does not record
            // `has_authored_return` at member positions — or a synthesized
            // constructor's self-type backfill) replays through the same
            // declared slot.
            FunctionReturnSource::Declared(FunctionReturnLocator::Authored(anchored_slot(
                anchor,
                vec![first_step, TypeBodyPathStep::FunctionReturn],
            )))
        } else {
            FunctionReturnSource::Absent
        },
        // The AUTHORSHIP GATE. The `return_source` above names a body-derived
        // return through `Flow(...)` too, so minting the head from that same
        // carrier without the gate would publish authored route evidence for a
        // return the author never wrote (an inferred `return x as Ref<number>`
        // lowers to literally `Ref<number>`). Every non-authored return
        // position — body-derived returns, object-shape member signatures
        // ([`member_signature_fact`] passes `has_authored_return: false`),
        // synthesized constructors — publishes the typed `Unavailable`.
        return_reference_head: match (sig.has_authored_return, sig.return_type.as_ref()) {
            (true, Some(annotation)) => {
                signature_return_reference_head_fact(annotation, anchor, first_step)
            }
            _ => AuthoredReferenceHeadFact::Unavailable,
        },
        has_implementation_body: sig.has_implementation_body,
        spans_origin,
    }
}

/// Mint one member-position [`FunctionSignatureFact`] from a transient
/// [`FunctionExpr`] (an object-shape method / call / construct signature).
/// `has_implementation_body` is inert at member positions (overload-group
/// visibility is a value-space concern), so it carries the caller-known flag —
/// `false` where the transient IR does not record one.
fn member_signature_fact(
    function: &FunctionExpr,
    anchor: &AuthoredAnchor,
    member_ordinal: u32,
    contributor: DeclContributorAnchor,
    has_implementation_body: bool,
) -> FunctionSignatureFact {
    let sig = LoweredSignatureParts {
        parameters: function.parameters.clone(),
        return_type: function.return_type.as_deref().cloned(),
        predicate: function.predicate.clone(),
        type_parameters: function.type_parameters.clone(),
        has_implementation_body,
        // A member signature's authored return position is part of the member
        // body; the transient `FunctionExpr` does not record whether it was
        // authored, so no independent return locator is minted (recovered
        // whole-member on demand).
        has_authored_return: false,
        jsdoc_return: false,
        origin: LoweredSignatureOrigin::ShapeMember {
            ordinal: member_ordinal,
        },
    };
    // A body-derived member carries its exact served position on the
    // transient IR (the raw authored member path and the per-(name, static)
    // overload ordinal) — the extractor's mark is the body-derived
    // authority.
    let flow_identity = function
        .flow_return
        .as_ref()
        .map(|identity| (identity.function_part.clone(), identity.overload_ordinal));
    signature_fact(
        &sig,
        anchor,
        TypeBodyPathStep::Member {
            ordinal: member_ordinal,
        },
        contributor,
        flow_identity,
    )
}

/// Mint the [`ObjectShapeFact`] from a transient object shape. `Member`
/// ordinals index THIS produced shape surface in source order (raw member
/// index — the shape is recovered by re-lowering the declaration on demand).
fn object_shape_fact(
    shape: &ObjectExpr,
    anchor: &AuthoredAnchor,
    contributor: DeclContributorAnchor,
    declared_ctor: Option<bool>,
) -> ObjectShapeFact {
    let members = shape
        .properties
        .iter()
        .enumerate()
        .filter_map(|(index, member)| {
            let ordinal = u32::try_from(index).ok()?;
            Some(match member {
                ObjectMember::Property(prop) => ObjectMemberFact::Property(ObjectPropertyFact {
                    key: fact_property_key(&prop.key, anchor, ordinal),
                    optional: prop.optional,
                    readonly: prop.readonly,
                    visibility: prop.visibility,
                    ty: anchored_slot(
                        anchor,
                        vec![
                            TypeBodyPathStep::Member { ordinal },
                            TypeBodyPathStep::MemberValue,
                        ],
                    ),
                    span_origin: shape_member_span_origin(contributor, ordinal),
                }),
                ObjectMember::Method(method) => ObjectMemberFact::Method(ObjectMethodFact {
                    key: fact_property_key(&method.key, anchor, ordinal),
                    optional: method.optional,
                    method_kind: method.method_kind,
                    visibility: method.visibility,
                    function: member_signature_fact(
                        &method.function,
                        anchor,
                        ordinal,
                        contributor,
                        method.has_implementation_body,
                    ),
                    span_origin: shape_member_span_origin(contributor, ordinal),
                }),
                ObjectMember::CallSignature(function) => ObjectMemberFact::CallSignature(
                    member_signature_fact(function, anchor, ordinal, contributor, false),
                ),
                ObjectMember::ConstructSignature(function) => {
                    // A class's construct signature is authored exactly when a
                    // constructor was declared; a synthesized default carries
                    // the honest synthetic origin instead of a fabricated
                    // member position.
                    let fact = if declared_ctor == Some(false) {
                        let sig = LoweredSignatureParts {
                            parameters: function.parameters.clone(),
                            return_type: function.return_type.as_deref().cloned(),
                            predicate: function.predicate.clone(),
                            type_parameters: function.type_parameters.clone(),
                            has_implementation_body: true,
                            has_authored_return: false,
                            jsdoc_return: false,
                            origin: LoweredSignatureOrigin::Synthetic,
                        };
                        signature_fact(
                            &sig,
                            anchor,
                            TypeBodyPathStep::Member { ordinal },
                            contributor,
                            None,
                        )
                    } else {
                        member_signature_fact(function, anchor, ordinal, contributor, true)
                    };
                    ObjectMemberFact::ConstructSignature(fact)
                }
                ObjectMember::IndexSignature(index_sig) => {
                    ObjectMemberFact::IndexSignature(IndexSignatureFact {
                        key_name: index_sig.key_name.clone(),
                        key_type: match &index_sig.key_type {
                            TypeExpr::Primitive(PrimitiveName::String) => KeyTypeShape::String,
                            TypeExpr::Primitive(PrimitiveName::Number) => KeyTypeShape::Number,
                            TypeExpr::Primitive(PrimitiveName::Symbol) => KeyTypeShape::Symbol,
                            _ => KeyTypeShape::Other(anchored_slot(
                                anchor,
                                vec![
                                    TypeBodyPathStep::Member { ordinal },
                                    TypeBodyPathStep::IndexSignatureKey,
                                ],
                            )),
                        },
                        value_type: anchored_slot(
                            anchor,
                            vec![
                                TypeBodyPathStep::Member { ordinal },
                                TypeBodyPathStep::IndexSignatureValue,
                            ],
                        ),
                        readonly: index_sig.readonly,
                        span_origin: IndexSignatureSpansOrigin::Authored {
                            anchor: contributor,
                            member_path: From::from(vec![ordinal]),
                        },
                    })
                }
                ObjectMember::Spread(_) => ObjectMemberFact::Spread(SpreadMemberFact {
                    // The spread OPERAND is the member's value slot: the deref
                    // of `Member { ordinal } / MemberValue` over the re-lowered
                    // shape yields the operand's type.
                    ty: anchored_slot(
                        anchor,
                        vec![
                            TypeBodyPathStep::Member { ordinal },
                            TypeBodyPathStep::MemberValue,
                        ],
                    ),
                }),
            })
        })
        .collect();
    ObjectShapeFact { members }
}

fn fact_property_key(
    key: &TypeAuthoredPropertyKey,
    anchor: &AuthoredAnchor,
    ordinal: u32,
) -> verter_type_expr::facts::FactAuthoredPropertyKey {
    match key {
        AuthoredPropertyKey::String(value) => AuthoredPropertyKey::String(value.clone()),
        AuthoredPropertyKey::Number(value) => AuthoredPropertyKey::Number(*value),
        AuthoredPropertyKey::UniqueSymbol(identity) => {
            AuthoredPropertyKey::UniqueSymbol(identity.clone())
        }
        AuthoredPropertyKey::Computed(_) => AuthoredPropertyKey::Computed(anchored_slot(
            anchor,
            vec![
                TypeBodyPathStep::Member { ordinal },
                TypeBodyPathStep::MemberKey,
            ],
        )),
    }
}

/// Mint the stored [`ValueDeclInfo`] from transient value-decl parts. Signature
/// locators are rooted at their LOCAL overload ordinal here; group-level
/// rebasing happens at registration ([`EvalEnv::add_value`]).
fn mint_value_decl(
    parts: &LoweredValueDeclParts,
    canonical_id: &Arc<str>,
    ctx: StatementLowerCtx<'_>,
) -> ValueDeclInfo {
    let owner = ctx.statement_owner.owner;
    let anchor = decl_anchor(canonical_id, owner, &parts.name, LocatorSymbolSpace::Value);
    let contributor = DeclContributorAnchor {
        contributor_index: ctx.contributor_index,
        owner,
        owner_local_ordinal: ctx.statement_owner.owner_local_ordinal,
    };
    let mut type_annotation = value_type_annotation_fact(
        parts.type_annotation.as_ref(),
        parts.is_unique_symbol,
        &parts.unique_symbol_members,
        &parts.name,
        canonical_id,
        owner,
        annotation_source(
            parts.type_annotation.as_ref(),
            parts.annotation_is_authored,
            &anchor,
        ),
        parts.expression_source_offset.map(|offset| {
            verter_type_expr::facts::SemanticExpressionSource::ProgramExpression(
                verter_type_expr::facts::ProgramExpressionIdentity {
                    canonical_id: Arc::clone(canonical_id),
                    offset,
                },
            )
        }),
        parts.inference_unavailable,
    );
    type_annotation.literal_freshness = parts.literal_freshness.clone();
    type_annotation.defers_read_widening = parts.read_provenance.is_some();
    let signatures = parts
        .signatures
        .iter()
        .enumerate()
        .filter_map(|(index, sig)| {
            let ordinal = u32::try_from(index).ok()?;
            // A body-derived value signature is served by the whole-function
            // producer at its declaration-body / initializer position; the
            // ordinal is the LOCAL group index (rebased to the merged group
            // at registration). Declared (authored / JSDoc) and
            // non-body-derived positions carry no flow identity.
            let flow_identity = if sig.has_implementation_body
                && !sig.has_authored_return
                && !sig.jsdoc_return
                // A class's value signature is the CONSTRUCTOR — never a
                // served function position (the index skips constructors);
                // its return is the declared instance backfill.
                && !matches!(parts.kind, ValueDeclKind::Class)
            {
                Some((
                    if matches!(
                        parts.kind,
                        ValueDeclKind::Function | ValueDeclKind::AsyncFunction
                    ) {
                        FunctionPartIdentity::DeclarationBody
                    } else {
                        FunctionPartIdentity::Initializer
                    },
                    ordinal,
                ))
            } else {
                None
            };
            Some(signature_fact(
                sig,
                &anchor,
                TypeBodyPathStep::ValueSignature { ordinal },
                contributor,
                flow_identity,
            ))
        })
        .collect();
    // A class value decl's constructor-shape ConstructSignature member is
    // authored exactly when the class declared a constructor; the flag is
    // derived from the transient signature's origin.
    let declared_ctor = (parts.kind == ValueDeclKind::Class).then(|| {
        parts
            .signatures
            .first()
            .is_some_and(|sig| sig.origin != LoweredSignatureOrigin::Synthetic)
    });
    let object_shape = parts
        .object_shape
        .as_ref()
        .map(|shape| object_shape_fact(shape, &anchor, contributor, declared_ctor));
    let enum_members = parts.enum_members.as_ref().map(|members| EnumMemberFact {
        members: members
            .iter()
            .map(|(name, value)| EnumMemberEntry {
                name: name.clone(),
                value: value.projected_scalar(),
                initializer: value.pending_initializer().cloned(),
            })
            .collect(),
    });
    ValueDeclInfo {
        name: parts.name.clone(),
        owner,
        declaration_id: 0,
        kind: parts.kind,
        type_annotation,
        signatures,
        object_shape,
        enum_members,
        enum_member_names: parts.enum_member_names.clone(),
    }
}

/// Exact-repr formatting of a folded numeric enum scalar / literal (Rust's
/// minimal `f64` display: `1.0` → `"1"`, `-1.0` → `"-1"`, `0.5` → `"0.5"`).
fn format_enum_number(value: f64) -> String {
    format!("{value}")
}

/// Whether an authored type is exactly `unique symbol` — TypeScript's one
/// nominal type. The lowered [`TypeExpr`] models both `symbol` and
/// `unique symbol` as the same primitive, so the authored distinction is
/// preserved as declaration facts (root and member) instead. The AUTHORED
/// annotation is the only spelling that certifies: an `as unique symbol` /
/// `<unique symbol>` assertion is a TS1335 error in every position, so a
/// program carrying one is ill-typed and must not mint nominal identity.
fn ts_type_is_unique_symbol(ty: &TSType<'_>) -> bool {
    matches!(
        ty,
        TSType::TSTypeOperatorType(operator)
            if operator.operator == TSTypeOperatorOperator::Unique
                && matches!(&operator.type_annotation, TSType::TSSymbolKeyword(_))
    )
}

/// The statically-named members of an authored type whose annotations are
/// exactly `unique symbol`. Walks object literals, parenthesized types, and
/// intersection arms; a type reference is resolved later against same-file
/// aliases. Only plain property members with static keys qualify.
///
/// READONLY members only: tsc widens a mutable `K: unique symbol` member to
/// the bare `symbol` primitive (with an error at the declaration site), so a
/// mutable annotation never denotes a nominal member type.
fn unique_symbol_members_of_ts_type(ty: &TSType<'_>) -> Vec<String> {
    let mut members = Vec::new();
    collect_unique_symbol_members_of_ts_type(ty, &mut members);
    members
}

fn collect_unique_symbol_members_of_ts_type(ty: &TSType<'_>, out: &mut Vec<String>) {
    match ty {
        TSType::TSTypeLiteral(literal) => {
            for member in &literal.members {
                let TSSignature::TSPropertySignature(property) = member else {
                    continue;
                };
                let Some(key) =
                    crate::analysis::function_program::static_property_key_name(&property.key)
                else {
                    continue;
                };
                if property.readonly
                    && property.type_annotation.as_ref().is_some_and(|annotation| {
                        ts_type_is_unique_symbol(&annotation.type_annotation)
                    })
                    && !out.iter().any(|existing| existing == &key)
                {
                    out.push(key);
                }
            }
        }
        TSType::TSParenthesizedType(parenthesized) => {
            collect_unique_symbol_members_of_ts_type(&parenthesized.type_annotation, out);
        }
        TSType::TSIntersectionType(intersection) => {
            for arm in &intersection.types {
                collect_unique_symbol_members_of_ts_type(arm, out);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Type declarations
// ---------------------------------------------------------------------------

/// Mint the DIRECT member-header FACT inventory from a freshly-lowered decl
/// body: its own object members, descending intersection / parenthesized arms
/// (a heritage `Ref` arm carries no direct member and contributes nothing).
/// First-seen dedup by name, matching the production header index's member
/// union. This is a PRODUCER-time transform over the producing value (the body
/// this same lowering just built) — consumers read the stored facts, never
/// re-walk a body.
fn member_header_facts_from_body(body: &TypeExpr) -> Arc<[MemberHeaderFact]> {
    /// The first header of each key, in member order; `seen` holds the keys
    /// already taken, so a body of `n` members costs `n` lookups.
    fn collect(
        body: &TypeExpr,
        out: &mut Vec<MemberHeaderFact>,
        seen: &mut rustc_hash::FxHashSet<verter_type_expr::facts::FactPropertyKey>,
    ) {
        match body {
            TypeExpr::Object(object) => {
                for member in &object.properties {
                    let fact = match member {
                        ObjectMember::Property(prop) => {
                            let Some(key) = prop.key.cloned_known() else {
                                continue;
                            };
                            MemberHeaderFact {
                                key,
                                method_kind: None,
                                has_implementation_body: false,
                                optional: prop.optional,
                                readonly: prop.readonly,
                                visibility: prop.visibility,
                            }
                        }
                        ObjectMember::Method(method) => {
                            let Some(key) = method.key.cloned_known() else {
                                continue;
                            };
                            MemberHeaderFact {
                                key,
                                method_kind: Some(method.method_kind),
                                has_implementation_body: method.has_implementation_body,
                                optional: method.optional,
                                readonly: false,
                                visibility: method.visibility,
                            }
                        }
                        // Call / construct / index signatures are nameless —
                        // they are not member HEADERS.
                        _ => continue,
                    };
                    if seen.insert(fact.key.clone()) {
                        out.push(fact);
                    }
                }
            }
            TypeExpr::Intersection(parts) => {
                for part in parts.iter() {
                    collect(part, out, seen);
                }
            }
            TypeExpr::Parenthesized(inner) => collect(inner, out, seen),
            _ => {}
        }
    }

    let mut out = Vec::new();
    collect(body, &mut out, &mut rustc_hash::FxHashSet::default());
    out.into()
}

fn lower_named_type_alias_parts(
    decl: &TSTypeAliasDeclaration<'_>,
    source: &str,
    name: String,
) -> LoweredTypeDeclParts {
    let type_parameters = decl
        .type_parameters
        .as_ref()
        .map(|tp| lower_type_param_decls(tp, source))
        .unwrap_or_default();
    let body = lower_ts_type(&decl.type_annotation, source);

    LoweredTypeDeclParts {
        name,
        kind: TypeDeclKind::Alias,
        type_parameters,
        type_parameter_variances: type_param_variances(decl.type_parameters.as_deref()),
        body,
        unique_symbol_members: unique_symbol_members_of_ts_type(&decl.type_annotation),
        intrinsic: matches!(decl.type_annotation, TSType::TSIntrinsicKeyword(_)),
    }
}

/// A class's `extends` base as the `Ref` its body's heritage arm carries:
/// the base name with the clause's lowered type arguments.
fn class_heritage_ref(decl: &Class<'_>, source: &str, base_name: String) -> TypeExpr {
    let base_args: Vec<TypeExpr> = decl
        .heritage
        .as_ref()
        .and_then(|heritage| heritage.type_arguments.as_ref())
        .map(|tp| tp.params.iter().map(|p| lower_ts_type(p, source)).collect())
        .unwrap_or_default();
    if base_args.is_empty() {
        TypeExpr::named(base_name)
    } else {
        TypeExpr::named_with_args(base_name, base_args)
    }
}

/// What one class declaration's body selection reads.
#[derive(Debug, Clone, Copy)]
pub enum ClassBodySelect {
    /// The instance members whose static name hashes to the given
    /// `class_member_name_hash`.
    MembersNamed(u64),
    /// The `extends` base reference.
    Heritage,
}

/// The selected position of a class declaration's body, lowered without the
/// class's other members.
#[derive(Debug, Clone)]
pub struct ClassBodySelection {
    /// The class's header type parameters.
    pub type_parameters: Vec<TypeParam>,
    /// An object of the selected elements' members in source order, or the
    /// `extends` base reference.
    pub body: TypeExpr,
    /// The class elements this selection lowered (zero for the `extends`
    /// reference): the work count of the selective path.
    pub elements_lowered: usize,
}

/// The static names of the instance members a class element declares: a
/// field's or method's own key, a constructor's property parameters. A
/// static member, a `#private` name and a computed key declare none.
fn instance_element_names(element: &ClassElement<'_>, source: &str) -> std::vec::IntoIter<String> {
    let names: Vec<String> = match element {
        ClassElement::PropertyDefinition(prop) if !prop.r#static => {
            class_member_spelling(&prop.key, source)
        }
        ClassElement::AccessorProperty(property) if !property.r#static => {
            class_member_spelling(&property.key, source)
        }
        ClassElement::MethodDefinition(method)
            if method.kind == MethodDefinitionKind::Constructor =>
        {
            method
                .value
                .params
                .items
                .iter()
                .filter(|parameter| {
                    parameter.accessibility.is_some() || parameter.readonly || parameter.r#override
                })
                .filter_map(|parameter| match &parameter.pattern {
                    BindingPattern::BindingIdentifier(identifier) => {
                        Some(identifier.name.to_string())
                    }
                    _ => None,
                })
                .collect()
        }
        ClassElement::MethodDefinition(method) if !method.r#static => {
            class_member_spelling(&method.key, source)
        }
        _ => Vec::new(),
    };
    names.into_iter()
}

/// The string spelling of a class member's key (`#p` for a private name),
/// as the lowered member carries it; none for a computed or numeric key.
fn class_member_spelling(key: &PropertyKey<'_>, source: &str) -> Vec<String> {
    class_member_key(key, source)
        .as_string()
        .map(str::to_owned)
        .into_iter()
        .collect()
}

/// The class declaration the top-level `stmt` declares under `class_name`
/// (its own name, or `default` for an `export default class`).
fn statement_class<'s, 'a>(stmt: &'s Statement<'a>, class_name: &str) -> Option<&'s Class<'a>> {
    let class = match stmt {
        Statement::ClassDeclaration(class) => class,
        Statement::ExportDeclaration(export) => match &export.declaration {
            oxc_ast::ast::Declaration::ClassDeclaration(class) => class,
            _ => return None,
        },
        Statement::ExportDefaultDeclaration(export) => match &export.declaration {
            oxc_ast::ast::ExportDefaultDeclarationKind::ClassDeclaration(class) => class,
            _ => return None,
        },
        _ => return None,
    };
    let named = class.id.as_ref().is_some_and(|id| id.name == class_name);
    let default_export =
        class_name == "default" && matches!(stmt, Statement::ExportDefaultDeclaration(_));
    (named || default_export).then_some(class)
}

/// The class a namespace statement declares under the qualified name
/// `qualified` (`N.C`, `A.B.C`), walking the dotted and nested namespaces
/// the name's leading segments spell.
fn namespaced_class<'s, 'a>(stmt: &'s Statement<'a>, qualified: &str) -> Option<&'s Class<'a>> {
    use crate::analysis::namespace_walk::nested_namespace;
    let (class_name, namespaces) = {
        let mut segments: Vec<&str> = qualified.split('.').collect();
        let class_name = segments.pop()?;
        (class_name, segments)
    };
    if namespaces.is_empty() {
        return None;
    }
    let (mut decl, _) = nested_namespace(stmt)?;
    let mut depth = 0;
    loop {
        if namespaces.get(depth).copied() != Some(decl.id.name.as_str()) {
            return None;
        }
        depth += 1;
        match &decl.body {
            TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => decl = inner,
            TSNamespaceDeclarationBody::TSModuleBlock(block) => {
                if depth == namespaces.len() {
                    return block
                        .body
                        .iter()
                        .find_map(|statement| statement_class(statement, class_name));
                }
                decl = block
                    .body
                    .iter()
                    .filter_map(|statement| nested_namespace(statement))
                    .map(|(module, _)| module)
                    .find(|module| {
                        namespaces.get(depth).copied() == Some(module.id.name.as_str())
                    })?;
            }
        }
    }
}

/// Lower one selected position of the class declaration `class_name` that
/// the top-level statement `stmt` declares — the demanded members, or the
/// `extends` reference — leaving every other member unlowered. `None` when
/// the statement declares no such class or the class has no `extends`
/// clause for [`ClassBodySelect::Heritage`].
pub fn lower_class_body_selection(
    stmt: &Statement<'_>,
    source: &str,
    class_name: &str,
    class_fields: &Arc<ClassFieldValues>,
    select: ClassBodySelect,
) -> Option<ClassBodySelection> {
    let class = statement_class(stmt, class_name).or_else(|| namespaced_class(stmt, class_name))?;
    // An `export default class C` serves the name `default` too: the class
    // lowers under its own name, as the whole declaration does. A namespaced
    // class keeps its qualified name, which its field values register under.
    let class_name = match class.id.as_ref() {
        Some(id) if class_name == "default" => id.name.as_str(),
        _ => class_name,
    };
    let type_parameters = class
        .type_parameters
        .as_ref()
        .map(|tp| lower_type_param_decls(tp, source))
        .unwrap_or_default();
    let mut elements_lowered = 0;
    let body = match select {
        ClassBodySelect::Heritage => {
            let heritage = class.heritage.as_ref()?;
            let base_name = heritage_expression_name(&heritage.expression)
                .unwrap_or_else(|| class_heritage_value_name(class_name));
            class_heritage_ref(class, source, base_name)
        }
        ClassBodySelect::MembersNamed(name_hash) => {
            let elements: Vec<u32> = class
                .body
                .body
                .iter()
                .enumerate()
                .filter(|(_, element)| {
                    instance_element_names(element, source).any(|name| {
                        verter_type_expr::locators::class_member_name_hash(&name) == name_hash
                    })
                })
                .map(|(ordinal, _)| u32::try_from(ordinal).unwrap_or(u32::MAX))
                .collect();
            let mut selection = ClassElementSelection {
                elements: &elements,
                members: Vec::new(),
                lowered: 0,
            };
            let mut scratch = LoweredStatementParts::reading(class_fields);
            collect_named_class_selecting(
                class,
                source,
                &mut scratch,
                class_name.to_string(),
                Some(&mut selection),
            );
            elements_lowered = selection.lowered;
            TypeExpr::Object(Arc::new(ObjectExpr {
                empty_literal: false,
                properties: selection.members,
            }))
        }
    };
    Some(ClassBodySelection {
        type_parameters,
        body,
        elements_lowered,
    })
}

/// The value a class declaration's `extends` EXPRESSION registers under
/// (`K:extends` for `class K extends Mixin(Base)`): not an authorable
/// name, so it never collides with a declaration, and the class's heritage
/// arm reads the expression's value through it — the value route every
/// value-only base takes.
pub(crate) fn class_heritage_value_name(class_name: &str) -> String {
    format!("{class_name}:extends")
}

/// The name of the synthetic value declaration a class field reads its type
/// through (`C:field:x`, `C:static:x`), when its initializer's type derives
/// from a call (`static origin = new Pt()`: the indexed program expression
/// at the initializer, as a declarator initializer's) or it reads `this`
/// (`b = this.a + 1`: the initializer's served position, whose frame reads
/// the receiver). Which fields those are is the one classification
/// [`ClassFieldValues`] records; this is only the name, `None` for a field
/// without a static name.
pub(crate) fn class_field_value_name(
    class_name: &str,
    field: crate::analysis::class_field_value::ClassField<'_, '_>,
) -> Option<String> {
    let key = crate::analysis::function_program::static_property_key_name(field.key)?;
    let side = if field.r#static { "static" } else { "field" };
    Some(format!("{class_name}:{side}:{key}"))
}

/// [`heritage_expression_name`] for an interface heritage clause's type name
/// (`A`, `A.B.C`); a `this`-rooted name has none.
pub(crate) fn heritage_type_name(name: &TSTypeName<'_>) -> Option<String> {
    match name {
        TSTypeName::IdentifierReference(identifier) => Some(identifier.name.to_string()),
        TSTypeName::QualifiedName(qualified) => {
            let left = heritage_type_name(&qualified.left)?;
            Some(format!("{left}.{}", qualified.right.name))
        }
        TSTypeName::ThisExpression(_) => None,
    }
}

pub(crate) fn heritage_expression_name(expression: &Expression<'_>) -> Option<String> {
    match expression {
        Expression::Identifier(identifier) => Some(identifier.name.to_string()),
        Expression::StaticMemberExpression(member) => {
            let mut path = Vec::new();
            collect_static_member_path(member, &mut path);
            (!path.is_empty()).then(|| path.join("."))
        }
        _ => None,
    }
}

fn lower_named_interface_parts(
    decl: &TSInterfaceDeclaration<'_>,
    source: &str,
    name: String,
) -> LoweredTypeDeclParts {
    let type_parameters = decl
        .type_parameters
        .as_ref()
        .map(|tp| lower_type_param_decls(tp, source))
        .unwrap_or_default();

    // Build the body from the interface members. Pre-sized to the AST
    // member count — a tight upper bound (only unloweable members drop).
    let mut members = Vec::with_capacity(decl.body.body.len());
    for sig in &decl.body.body {
        if let Some(m) = lower_interface_member(sig, source) {
            members.push(m);
        }
    }

    // Handle extends clauses — merge inherited properties
    let mut body = TypeExpr::Object(Arc::new(ObjectExpr {
        empty_literal: false,
        properties: members,
    }));

    if !decl.extends.is_empty() {
        // One part per heritage clause (non-identifier clauses drop) plus
        // the own-member object pushed after the loop.
        let mut parts = Vec::with_capacity(decl.extends.len() + 1);
        for heritage in &decl.extends {
            let Some(base_name) = heritage_type_name(&heritage.type_name) else {
                continue;
            };
            let base_args: Vec<TypeExpr> = heritage
                .type_arguments
                .as_ref()
                .map(|tp| tp.params.iter().map(|p| lower_ts_type(p, source)).collect())
                .unwrap_or_default();
            parts.push(if base_args.is_empty() {
                TypeExpr::named(base_name)
            } else {
                TypeExpr::named_with_args(base_name, base_args)
            });
        }
        parts.push(body);
        body = TypeExpr::intersection(parts);
    }

    LoweredTypeDeclParts {
        name,
        kind: TypeDeclKind::Interface,
        type_parameters,
        type_parameter_variances: type_param_variances(decl.type_parameters.as_deref()),
        body,
        unique_symbol_members: unique_symbol_members_of_interface_body(decl),
        intrinsic: false,
    }
}

/// The READONLY interface members whose annotations are exactly
/// `unique symbol` — the same mutable-member widening rule
/// [`unique_symbol_members_of_ts_type`] applies to object-literal members.
fn unique_symbol_members_of_interface_body(decl: &TSInterfaceDeclaration<'_>) -> Vec<String> {
    decl.body
        .body
        .iter()
        .filter_map(|member| {
            let TSSignature::TSPropertySignature(property) = member else {
                return None;
            };
            if !property.readonly {
                return None;
            }
            let key = crate::analysis::function_program::static_property_key_name(&property.key)?;
            property
                .type_annotation
                .as_ref()
                .filter(|annotation| ts_type_is_unique_symbol(&annotation.type_annotation))
                .map(|_| key)
        })
        .collect()
}

/// `ambient` is whether the namespace sits in an ambient context: a
/// declaration file, or inside a `declare namespace`. An ambient namespace
/// body without an export declaration is an export context — it exports each
/// member, written `export` or not.
fn collect_external_module_declaration(
    decl: &TSExternalModuleDeclaration<'_>,
    source: &str,
    out: &mut LoweredStatementParts,
) {
    // `declare module "<specifier>" { ... }` — an AMBIENT MODULE AUGMENTATION,
    // NOT a file-scope namespace. Its inner declarations augment the surface of
    // the module reached by `<specifier>` (the canonical Vue/Vite `declare
    // module "vue"` pattern, or a relative `declare module "./base"`), so they
    // are retained in the augmentation-scope inventory keyed by the raw
    // specifier — never the file's top-level `type_symbols`. (A string-literal
    // name only ever wraps a single `TSModuleBlock`, never a nested module.)
    if let Some(block) = decl.body.as_ref() {
        collect_augmentation_block(
            block,
            source,
            out,
            AugmentationScopeKind::Module(decl.id.value.to_string()),
        );
    }
}

/// The identifier-named half of [`collect_external_module_declaration`]:
/// the namespace and every namespace nested in it, walked from an explicit
/// stack ([`for_each_namespace`]).
fn collect_module_declaration(
    decl: &TSNamespaceDeclaration<'_>,
    source: &str,
    out: &mut LoweredStatementParts,
    prefix: Option<&str>,
    ambient: bool,
) {
    for_each_namespace(
        decl,
        &mut CollectedNamespaces {
            source,
            out,
            path: crate::analysis::namespace_walk::QualifiedPath::under(prefix),
            ambient,
            scope: None,
        },
    );
}

/// [`collect_module_declaration`]'s walk, and
/// [`collect_augmentation_module_declaration`]'s under its `scope`.
struct CollectedNamespaces<'o, 'x> {
    source: &'o str,
    out: &'o mut LoweredStatementParts,
    /// The qualified name of the namespace being walked.
    path: crate::analysis::namespace_walk::QualifiedPath,
    /// Whether the root namespace is in an ambient context.
    ambient: bool,
    /// The augmentation scope the members register in, or none for the
    /// file scope.
    scope: Option<&'x AugmentationScopeKind>,
}

/// One namespace being collected.
struct CollectedNamespace {
    /// The qualified path's length before it was entered.
    enclosing: usize,
    ambient: bool,
    implicit_export: bool,
}

impl<'s, 'a> crate::analysis::namespace_walk::NamespaceVisitor<'s, 'a>
    for CollectedNamespaces<'_, '_>
{
    type Frame = CollectedNamespace;

    fn enter(
        &mut self,
        decl: &'s TSNamespaceDeclaration<'a>,
        parent: Option<&CollectedNamespace>,
        _nesting: crate::analysis::namespace_walk::Nesting,
    ) -> CollectedNamespace {
        let ambient = parent.map_or(self.ambient, |parent| parent.ambient) || decl.declare;
        let enclosing = self.path.enter(decl.id.name.as_str());
        // An augmentation block is ambient, so a namespace body inside it
        // without an export declaration exports every member.
        let implicit_export = match &decl.body {
            TSNamespaceDeclarationBody::TSNamespaceDeclaration(_) => false,
            TSNamespaceDeclarationBody::TSModuleBlock(block) => {
                (ambient || self.scope.is_some())
                    && !statements_have_export_declarations(&block.body)
            }
        };
        CollectedNamespace {
            enclosing,
            ambient,
            implicit_export,
        }
    }

    fn exit(&mut self, frame: CollectedNamespace, _parent: Option<&mut CollectedNamespace>) {
        self.path.leave(frame.enclosing);
    }

    fn statement(&mut self, frame: &mut CollectedNamespace, statement: &'s Statement<'a>) {
        match self.scope {
            None => collect_namespaced_statement(
                statement,
                self.source,
                self.out,
                self.path.name(),
                frame.ambient,
            ),
            Some(scope) => collect_namespaced_statement_into_augmentation(
                statement,
                self.source,
                self.out,
                self.path.name(),
                scope,
                frame.implicit_export,
            ),
        }
    }
}

/// Retain the inner declarations of an ambient augmentation block
/// (`declare module "X" { ... }` or `declare global { ... }`) into the scoped
/// augmentation parts under `scope`. Inner interfaces/type-aliases keep
/// their UNQUALIFIED names (an augmenter contributes `interface Config`, not
/// `external-spec.Config`) and never enter file-scope `type_symbols`.
fn collect_augmentation_block(
    block: &TSModuleBlock<'_>,
    source: &str,
    out: &mut LoweredStatementParts,
    scope: AugmentationScopeKind,
) {
    for stmt in &block.body {
        match stmt {
            Statement::TSInterfaceDeclaration(iface) => {
                let name = iface.id.name.to_string();
                out.aug_type_decls.push((
                    scope.clone(),
                    lower_named_interface_parts(iface, source, name),
                ));
            }
            Statement::TSTypeAliasDeclaration(alias) => {
                let name = alias.id.name.to_string();
                out.aug_type_decls.push((
                    scope.clone(),
                    lower_named_type_alias_parts(alias, source, name),
                ));
            }
            Statement::ExportDeclaration(export) => {
                let decl = &export.declaration;
                collect_augmentation_declaration(decl, source, out, &scope);
            }
            // An ambient block's enum is a block of the enum of that name
            // its scope augments, both a type and a value of the block's
            // scope; the block is ambient.
            Statement::TSEnumDeclaration(decl) => {
                collect_enum_into_augmentation(decl, decl.id.name.to_string(), out, &scope);
            }
            // Value-space declarations (`const`/`let`/`var`, `function`,
            // `class`) augment the target module's VALUE surface. Reuse the
            // file-scope lowering so the full retained parts are built exactly
            // as for a top-level declaration, routed into the augmentation
            // value scope (never file-scope `value_symbols`).
            Statement::VariableDeclaration(_)
            | Statement::FunctionDeclaration(_)
            | Statement::ClassDeclaration(_)
            | Statement::ExportDefaultDeclaration(_) => {
                collect_value_statement_into_augmentation(stmt, source, out, &scope);
            }
            // A namespace nested inside an ambient augmentation block
            // (`declare global { namespace JSX { ... } }` /
            // `declare module "X" { namespace N { ... } }`) contributes its
            // inner type/value members under their QUALIFIED `Ns.Member` names
            // into the SAME augmentation scope. Because
            // [`EvalEnv::add_augmentation_type`] keys on `(scope, qualified
            // name)` and APPENDS, a repeated `declare global { namespace JSX {
            // ... } }` block folds into the same ordered group and the existing
            // `MergedDecl` peer-merge stitch unions the surfaces.
            Statement::TSNamespaceDeclaration(module) => {
                collect_augmentation_module_declaration(module, source, out, &scope, None);
            }
            _ => {}
        }
    }
}

/// Route a `Declaration` inside an ambient augmentation block to the correct
/// augmentation parts: interfaces / type-aliases to the type scope, value
/// declarations to the value scope.
fn collect_augmentation_declaration(
    decl: &Declaration<'_>,
    source: &str,
    out: &mut LoweredStatementParts,
    scope: &AugmentationScopeKind,
) {
    match decl {
        Declaration::TSInterfaceDeclaration(iface) => {
            let name = iface.id.name.to_string();
            out.aug_type_decls.push((
                scope.clone(),
                lower_named_interface_parts(iface, source, name),
            ));
        }
        Declaration::TSTypeAliasDeclaration(alias) => {
            let name = alias.id.name.to_string();
            out.aug_type_decls.push((
                scope.clone(),
                lower_named_type_alias_parts(alias, source, name),
            ));
        }
        Declaration::VariableDeclaration(_)
        | Declaration::FunctionDeclaration(_)
        | Declaration::ClassDeclaration(_) => {
            let mut inner = LoweredStatementParts::reading(&out.class_fields);
            collect_from_declaration(decl, source, true, &mut inner);
            move_value_parts_into_augmentation(inner, out, scope);
        }
        Declaration::TSEnumDeclaration(decl) => {
            collect_enum_into_augmentation(decl, decl.id.name.to_string(), out, scope);
        }
        Declaration::TSNamespaceDeclaration(module) => {
            collect_augmentation_module_declaration(module, source, out, scope, None);
        }
        _ => {}
    }
}

/// Retain a `namespace N { ... }` nested inside an ambient augmentation block
/// (`declare global { namespace JSX { ... } }` /
/// `declare module "X" { namespace N { ... } }`) into the scoped augmentation
/// parts. Inner interfaces / type-aliases register under their QUALIFIED
/// `Ns.Member` name (`JSX.IntrinsicElements`) — a consumer references the member
/// as `JSX.IntrinsicElements`, never a bare `IntrinsicElements` — and never
/// enter file-scope `type_symbols`. Because [`EvalEnv::add_augmentation_type`]
/// keys on `(scope, qualified name)` and APPENDS, a repeated `declare global {
/// namespace JSX { ... } }` block folds its members into the same ordered
/// `TypeDeclGroup`, so the existing `MergedDecl` peer-merge stitch unions the
/// surfaces.
///
/// This is the augmentation-scope mirror of [`collect_module_declaration`]'s
/// identifier-name branch (which routes a file-scope namespace's members to
/// the file-scope parts under the same qualified names).
fn collect_augmentation_module_declaration(
    decl: &TSNamespaceDeclaration<'_>,
    source: &str,
    out: &mut LoweredStatementParts,
    scope: &AugmentationScopeKind,
    prefix: Option<&str>,
) {
    // A string-literal module name (`declare module "X"`) nested inside another
    // augmentation block is not a namespace-member contributor; only
    // identifier-named namespaces (`namespace JSX`) qualify members here.
    // The namespace and every namespace nested in it are walked from an
    // explicit stack ([`for_each_namespace`]).
    for_each_namespace(
        decl,
        &mut CollectedNamespaces {
            source,
            out,
            path: crate::analysis::namespace_walk::QualifiedPath::under(prefix),
            ambient: true,
            scope: Some(scope),
        },
    );
}

/// Augmentation-scope mirror of [`collect_namespaced_statement`]: register a
/// namespace member nested inside an ambient augmentation block under its
/// qualified `Ns.Member` name in the augmentation parts (never file scope).
fn collect_namespaced_statement_into_augmentation(
    stmt: &Statement<'_>,
    source: &str,
    out: &mut LoweredStatementParts,
    namespace: &str,
    scope: &AugmentationScopeKind,
    implicit_export: bool,
) {
    match stmt {
        Statement::TSTypeAliasDeclaration(alias) => {
            out.aug_type_decls.push((
                scope.clone(),
                lower_named_type_alias_parts(
                    alias,
                    source,
                    qualified_name(namespace, &alias.id.name),
                ),
            ));
        }
        Statement::TSInterfaceDeclaration(iface) => {
            out.aug_type_decls.push((
                scope.clone(),
                lower_named_interface_parts(
                    iface,
                    source,
                    qualified_name(namespace, &iface.id.name),
                ),
            ));
        }
        // A nested namespace is a frame of
        // [`collect_augmentation_module_declaration`]'s walk.
        Statement::TSNamespaceDeclaration(_) => {}
        // An augmentation block is ambient, so a namespace body inside it
        // without an export declaration exports every member, written
        // `export` or not (an ambient namespace in
        // `collect_namespaced_statement`).
        Statement::ExportDeclaration(export) => {
            let decl = &export.declaration;
            collect_namespaced_declaration_into_augmentation(decl, source, out, namespace, scope);
        }
        Statement::VariableDeclaration(var_decl) if implicit_export => {
            for declarator in &var_decl.declarations {
                for parts in
                    lower_variable_parts(declarator, var_decl.kind, source, Some(namespace))
                {
                    out.aug_value_decls.push((scope.clone(), parts));
                }
            }
        }
        Statement::FunctionDeclaration(func) if implicit_export => {
            if let Some(parts) = lower_function_parts_in(func, source, Some(namespace)) {
                out.aug_value_decls.push((scope.clone(), parts));
            }
        }
        Statement::ClassDeclaration(class) if implicit_export => {
            collect_class_into_augmentation(class, source, out, namespace, scope);
        }
        Statement::TSEnumDeclaration(decl) if implicit_export => {
            collect_enum_into_augmentation(
                decl,
                qualified_name(namespace, &decl.id.name),
                out,
                scope,
            );
        }
        _ => {}
    }
}

/// Augmentation-scope mirror of [`collect_namespaced_declaration`]: an exported
/// namespace member nested in an ambient augmentation block registers under its
/// qualified `Ns.Member` name (types into the type scope, values into the value
/// scope).
fn collect_namespaced_declaration_into_augmentation(
    decl: &Declaration<'_>,
    source: &str,
    out: &mut LoweredStatementParts,
    namespace: &str,
    scope: &AugmentationScopeKind,
) {
    match decl {
        Declaration::TSTypeAliasDeclaration(alias) => {
            out.aug_type_decls.push((
                scope.clone(),
                lower_named_type_alias_parts(
                    alias,
                    source,
                    qualified_name(namespace, &alias.id.name),
                ),
            ));
        }
        Declaration::TSInterfaceDeclaration(iface) => {
            out.aug_type_decls.push((
                scope.clone(),
                lower_named_interface_parts(
                    iface,
                    source,
                    qualified_name(namespace, &iface.id.name),
                ),
            ));
        }
        // A nested namespace is a frame of
        // [`collect_augmentation_module_declaration`]'s walk.
        Declaration::TSNamespaceDeclaration(_) => {}
        Declaration::VariableDeclaration(var_decl) => {
            // A namespaced value member registers under its qualified `NS.M`
            // name into the augmentation VALUE scope (lowered exactly as the
            // file-scope namespaced-value path does).
            for declarator in &var_decl.declarations {
                for parts in
                    lower_variable_parts(declarator, var_decl.kind, source, Some(namespace))
                {
                    out.aug_value_decls.push((scope.clone(), parts));
                }
            }
        }
        Declaration::FunctionDeclaration(func) => {
            if let Some(parts) = lower_function_parts_in(func, source, Some(namespace)) {
                out.aug_value_decls.push((scope.clone(), parts));
            }
        }
        Declaration::ClassDeclaration(class) => {
            collect_class_into_augmentation(class, source, out, namespace, scope);
        }
        Declaration::TSEnumDeclaration(decl) => {
            collect_enum_into_augmentation(
                decl,
                qualified_name(namespace, &decl.id.name),
                out,
                scope,
            );
        }
        _ => {}
    }
}

fn collect_class_into_augmentation(
    class: &Class<'_>,
    source: &str,
    out: &mut LoweredStatementParts,
    namespace: &str,
    scope: &AugmentationScopeKind,
) {
    let Some(id) = &class.id else {
        return;
    };
    let mut inner = LoweredStatementParts::reading(&out.class_fields);
    collect_named_class(
        class,
        source,
        &mut inner,
        qualified_name(namespace, &id.name),
    );
    move_value_parts_into_augmentation(inner, out, scope);
}

/// An enum an ambient augmentation block declares, under `name` (qualified
/// by the namespaces it is nested in): lowered as a file-scope enum is,
/// ambient, into the block's scope.
fn collect_enum_into_augmentation(
    decl: &TSEnumDeclaration<'_>,
    name: String,
    out: &mut LoweredStatementParts,
    scope: &AugmentationScopeKind,
) {
    let mut inner = LoweredStatementParts::reading(&out.class_fields);
    collect_enum(decl, name, true, &mut inner);
    move_value_parts_into_augmentation(inner, out, scope);
}

/// Reuse the file-scope lowering to build the full retained value parts for a
/// value-space statement, then route them into the augmentation value scope.
fn collect_value_statement_into_augmentation(
    stmt: &Statement<'_>,
    source: &str,
    out: &mut LoweredStatementParts,
    scope: &AugmentationScopeKind,
) {
    let mut inner = LoweredStatementParts::reading(&out.class_fields);
    match stmt {
        Statement::ClassDeclaration(decl) => collect_class(decl, source, &mut inner),
        Statement::FunctionDeclaration(func) => {
            if let Some(parts) = lower_function_parts(func, source) {
                inner.value_decls.push(parts);
            }
        }
        Statement::VariableDeclaration(var_decl) => {
            for decl in &var_decl.declarations {
                for parts in lower_variable_parts(decl, var_decl.kind, source, None) {
                    inner.value_decls.push(parts);
                }
            }
        }
        // `export default function / class Name` declares `Name` in the
        // block, as the unexported declaration does.
        Statement::ExportDefaultDeclaration(export) => match &export.declaration {
            oxc_ast::ast::ExportDefaultDeclarationKind::FunctionDeclaration(func)
                if func.id.is_some() =>
            {
                if let Some(parts) = lower_function_parts(func, source) {
                    inner.value_decls.push(parts);
                }
            }
            oxc_ast::ast::ExportDefaultDeclarationKind::ClassDeclaration(decl)
                if decl.id.is_some() =>
            {
                collect_class(decl, source, &mut inner);
            }
            _ => {}
        },
        _ => {}
    }
    move_value_parts_into_augmentation(inner, out, scope);
}

/// Route the parts an inner collection produced into the augmentation
/// scope: its values into the value scope, and the instance type a `class`
/// declares into the type scope, where the block's own references to the
/// class name find it.
fn move_value_parts_into_augmentation(
    inner: LoweredStatementParts,
    out: &mut LoweredStatementParts,
    scope: &AugmentationScopeKind,
) {
    for parts in inner.value_decls {
        out.aug_value_decls.push((scope.clone(), parts));
    }
    for parts in inner.type_decls {
        out.aug_type_decls.push((scope.clone(), parts));
    }
}

fn collect_namespaced_statement(
    stmt: &Statement<'_>,
    source: &str,
    out: &mut LoweredStatementParts,
    namespace: &str,
    ambient: bool,
) {
    match stmt {
        Statement::TSTypeAliasDeclaration(alias) => {
            out.type_decls.push(lower_named_type_alias_parts(
                alias,
                source,
                qualified_name(namespace, &alias.id.name),
            ));
        }
        Statement::TSInterfaceDeclaration(iface) => {
            out.type_decls.push(lower_named_interface_parts(
                iface,
                source,
                qualified_name(namespace, &iface.id.name),
            ));
        }
        Statement::ClassDeclaration(class) => {
            if let Some(identifier) = &class.id {
                collect_named_class(
                    class,
                    source,
                    out,
                    qualified_name(namespace, &identifier.name),
                );
            }
        }
        // A nested namespace is a frame of [`collect_module_declaration`]'s
        // walk.
        Statement::TSNamespaceDeclaration(_) => {}
        Statement::TSExternalModuleDeclaration(module) => {
            collect_external_module_declaration(module, source, out);
        }
        // A namespace's enum registers under its qualified name, exported
        // or not, as a class does: the header index records which a
        // reference from outside the body may name.
        Statement::TSEnumDeclaration(enum_decl) => {
            collect_enum(
                enum_decl,
                qualified_name(namespace, &enum_decl.id.name),
                ambient,
                out,
            );
        }
        // A namespace's values register under their qualified names: the
        // exported path below (`export const VERSION = …` →
        // `collect_namespaced_declaration`) and a direct declaration alike.
        // A non-exported `namespace N { const hidden = … }` is private to
        // its block (TS: `N.hidden` does not exist on `typeof N`); the
        // header index records it private, so only a reference inside the
        // block names it.
        Statement::ExportDeclaration(export) => {
            let decl = &export.declaration;
            collect_namespaced_declaration(decl, source, out, namespace, ambient);
        }
        Statement::VariableDeclaration(var_decl) => {
            for declarator in &var_decl.declarations {
                for parts in
                    lower_variable_parts(declarator, var_decl.kind, source, Some(namespace))
                {
                    out.value_decls.push(parts);
                }
            }
        }
        Statement::FunctionDeclaration(func) => {
            if let Some(parts) = lower_function_parts_in(func, source, Some(namespace)) {
                out.value_decls.push(parts);
            }
        }
        _ => {}
    }
}

fn collect_namespaced_declaration(
    decl: &Declaration<'_>,
    source: &str,
    out: &mut LoweredStatementParts,
    namespace: &str,
    ambient: bool,
) {
    match decl {
        Declaration::TSTypeAliasDeclaration(alias) => {
            out.type_decls.push(lower_named_type_alias_parts(
                alias,
                source,
                qualified_name(namespace, &alias.id.name),
            ));
        }
        Declaration::TSInterfaceDeclaration(iface) => {
            out.type_decls.push(lower_named_interface_parts(
                iface,
                source,
                qualified_name(namespace, &iface.id.name),
            ));
        }
        Declaration::ClassDeclaration(class) => {
            if let Some(identifier) = &class.id {
                collect_named_class(
                    class,
                    source,
                    out,
                    qualified_name(namespace, &identifier.name),
                );
            }
        }
        // A nested namespace is a frame of [`collect_module_declaration`]'s
        // walk.
        Declaration::TSNamespaceDeclaration(_) => {}
        Declaration::TSExternalModuleDeclaration(module) => {
            collect_external_module_declaration(module, source, out);
        }
        Declaration::TSEnumDeclaration(enum_decl) => {
            collect_enum(
                enum_decl,
                qualified_name(namespace, &enum_decl.id.name),
                ambient,
                out,
            );
        }
        // A namespaced value member (`namespace NS { export const M = … }`,
        // `export function f()`) registers under its QUALIFIED name `NS.M`
        // so `typeof NS.M` binds.
        Declaration::VariableDeclaration(var_decl) => {
            for declarator in &var_decl.declarations {
                for parts in
                    lower_variable_parts(declarator, var_decl.kind, source, Some(namespace))
                {
                    out.value_decls.push(parts);
                }
            }
        }
        Declaration::FunctionDeclaration(func) => {
            if let Some(parts) = lower_function_parts_in(func, source, Some(namespace)) {
                out.value_decls.push(parts);
            }
        }
        _ => {}
    }
}

fn qualified_name(prefix: &str, name: &str) -> String {
    format!("{prefix}.{name}")
}

/// The declared name of a default-exported class/function declaration,
/// when it carries one (`export default class Props` → `Some("Props")`;
/// an anonymous `export default class {}` → `None`).
fn class_or_function_default_name(
    id: &Option<oxc_ast::ast::BindingIdentifier<'_>>,
) -> Option<String> {
    id.as_ref().map(|id| id.name.to_string())
}

/// Mirror a default-exported named type symbol (`export default class Props` /
/// `export default interface Foo`) under the `default` export name. The default
/// export route resolves to `(canonical, "default")`, so the prepared-decl
/// lookup must find the declaration body there as well as under its declared
/// name. The cloned [`TypeDeclInfo`] carries the SAME body slot / params (only
/// the `name` key changes to `default` — the body slot keeps the DECLARED
/// symbol anchor, which is where the authored body genuinely lives); it is a
/// no-op when the declared symbol was not registered (e.g. an empty class body
/// produced no type symbol).
fn alias_default_export_type_symbol(
    env: &mut EvalEnv,
    owner: TopLevelOwnerId,
    declared_name: &str,
) {
    if env.type_group_in(owner, "default").is_some() {
        return;
    }
    let Some(group) = env.type_group_in(owner, declared_name) else {
        return;
    };
    let decl = group.primary();
    let aliased = TypeDeclInfo {
        name: "default".to_string(),
        owner,
        declaration_id: 0,
        kind: decl.kind,
        type_parameters: decl.type_parameters.clone(),
        body: decl.body.clone(),
        direct_member_headers: decl.direct_member_headers.clone(),
        unique_symbol_members: Arc::clone(&decl.unique_symbol_members),
        intrinsic: decl.intrinsic,
    };
    env.add_type(aliased);
}

/// Lower an OXC `TSAccessibility` token to the shared-IR [`MemberVisibility`].
/// `None` (no modifier) and `Some(Public)` map to [`MemberVisibility::Public`];
/// `Some(Protected)` / `Some(Private)` carry the declared accessibility. This
/// lowers the OXC token directly — it does NOT text-scan the source
/// (Typed-IR-Only).
/// A class member's key. An ECMAScript private name `#name` keeps its `#`
/// and is recorded as a private member ([`class_member_visibility`]), so it
/// relates only to its own declaration, as the checker relates it.
fn class_member_key(key: &PropertyKey<'_>, source: &str) -> TypeAuthoredPropertyKey {
    match key {
        PropertyKey::PrivateIdentifier(name) => {
            AuthoredPropertyKey::string(format!("#{}", name.name).as_str())
        }
        _ => lower_property_key(key, source),
    }
}

/// A class member's accessibility: an ECMAScript private name is private
/// whatever modifier it carries.
fn class_member_visibility(
    key: &PropertyKey<'_>,
    acc: Option<TSAccessibility>,
) -> MemberVisibility {
    if matches!(key, PropertyKey::PrivateIdentifier(_)) {
        MemberVisibility::Private
    } else {
        visibility_from_ts_accessibility(acc)
    }
}

fn visibility_from_ts_accessibility(acc: Option<TSAccessibility>) -> MemberVisibility {
    match acc {
        None | Some(TSAccessibility::Public) => MemberVisibility::Public,
        Some(TSAccessibility::Protected) => MemberVisibility::Protected,
        Some(TSAccessibility::Private) => MemberVisibility::Private,
    }
}

fn object_method_kind(kind: MethodDefinitionKind) -> verter_type_expr::ObjectMethodKind {
    match kind {
        MethodDefinitionKind::Get => verter_type_expr::ObjectMethodKind::Get,
        MethodDefinitionKind::Set => verter_type_expr::ObjectMethodKind::Set,
        MethodDefinitionKind::Method | MethodDefinitionKind::Constructor => {
            verter_type_expr::ObjectMethodKind::Method
        }
    }
}

fn collect_class(decl: &Class<'_>, source: &str, out: &mut LoweredStatementParts) {
    let name = match &decl.id {
        Some(id) => id.name.to_string(),
        None => return,
    };
    collect_named_class(decl, source, out, name);
}

/// The served function position of a body-derived class method's return:
/// the raw `ClassBody.body` member path and the per-(name, static) overload
/// ordinal (counted for every named method in source order, exactly the
/// index's discovery accounting; constructors and computed-name methods are
/// never served positions). The anchor is producer-local — the class NAME
/// is authored here; canonical / owner fill at the lowering scope.
fn class_method_flow_identity(
    method: &MethodDefinition<'_>,
    class_name: &str,
    raw_member_ordinal: u32,
    overload_ordinals: &mut rustc_hash::FxHashMap<(String, bool), u32>,
) -> Option<FlowFunctionReturnIdentity> {
    let member_name = static_property_key_name(&method.key)?;
    let overload_ordinal = {
        let count = overload_ordinals
            .entry((member_name, method.r#static))
            .or_insert(0);
        let ordinal = *count;
        *count += 1;
        ordinal
    };
    if method.value.body.is_none() || method.value.return_type.is_some() {
        return None;
    }
    Some(FlowFunctionReturnIdentity {
        anchor: AuthoredAnchor {
            canonical_id: verter_type_expr::OwnedStr::from(""),
            owner: TopLevelOwnerId::ordinary_file(),
            symbol: verter_type_expr::OwnedStr::from(class_name),
            space: LocatorSymbolSpace::Value,
        },
        function_part: FunctionPartIdentity::Member {
            member_path: verter_type_expr::OwnedSlice::from(
                vec![raw_member_ordinal].into_boxed_slice(),
            ),
        },
        overload_ordinal,
    })
}

/// Mark the body-derived methods of a VARIABLE-DECLARATOR object literal
/// with their served function positions: the produced-shape ordinal IS the
/// raw property index (the extractor pushes exactly one member per authored
/// property, spreads included), and the declaration name is the merged
/// symbol the index discovers them under. Only the literal's DIRECT method
/// members are served positions — nested literals and `export default`
/// objects are never marked (their returns stay unrecovered once the
/// body-return producer answers only served positions). The anchor is
/// producer-local: canonical / owner fill at the lowering scope.
fn mark_variable_object_flow_returns(shape: &mut ObjectExpr, name: &str) {
    for (ordinal, member) in shape.properties.iter_mut().enumerate() {
        let ObjectMember::Method(method) = member else {
            continue;
        };
        if !method.has_implementation_body || method.function.spans.return_type.is_some() {
            continue;
        }
        // The index discovers string-keyed members only (a static identifier
        // or string literal); numeric / unique-symbol / computed keys are not
        // served positions.
        if !matches!(method.key, AuthoredPropertyKey::String(_)) {
            continue;
        }
        let Ok(ordinal) = u32::try_from(ordinal) else {
            continue;
        };
        method.function.flow_return = Some(Box::new(FlowFunctionReturnIdentity {
            anchor: AuthoredAnchor {
                canonical_id: verter_type_expr::OwnedStr::from(""),
                owner: TopLevelOwnerId::ordinary_file(),
                symbol: verter_type_expr::OwnedStr::from(name),
                space: LocatorSymbolSpace::Value,
            },
            function_part: FunctionPartIdentity::Member {
                member_path: verter_type_expr::OwnedSlice::from(vec![ordinal].into_boxed_slice()),
            },
            overload_ordinal: 0,
        }));
    }
}

/// Mark the body-derived methods of an object-typed ANNOTATION (the
/// inferred `const o = { … }` / `export default { … }` type): the same
/// served member positions the object-shape marker covers — the annotation
/// rail precedes the shape rail at `typeof`, so both surfaces of the same
/// declaration carry the identity.
fn mark_object_annotation_flow_returns(annotation: &mut TypeExpr, name: &str) {
    if let TypeExpr::Object(shape) = annotation {
        mark_variable_object_flow_returns(Arc::make_mut(shape), name);
    }
}

fn collect_named_class(
    decl: &Class<'_>,
    source: &str,
    out: &mut LoweredStatementParts,
    name: String,
) {
    collect_named_class_selecting(decl, source, out, name, None);
}

/// The instance members of the listed raw elements of one class body, as
/// selective class lowering delivers them.
struct ClassElementSelection<'a> {
    elements: &'a [u32],
    members: Vec<ObjectMember>,
    /// The listed elements lowered.
    lowered: usize,
}

/// The type a class field's initializer gives it through a served
/// position, when one does, for a property definition and an `accessor`
/// field alike. A function-valued initializer with NO authored annotation
/// is a served class-member position (the index discovers it as
/// `Member{[raw ordinal]}`); an initializer whose type derives from a call
/// or reads `this` is read through a synthetic value declaration
/// ([`class_field_value_name`]). `None` for a field its annotation or
/// syntactic inference types.
fn class_field_initializer_type(
    decl: &Class<'_>,
    field: ClassField<'_, '_>,
    class_name: &str,
    raw_member_ordinal: u32,
    source: &str,
    out: &mut LoweredStatementParts,
) -> Option<TypeExpr> {
    // A function-valued field initializer with NO authored
    // annotation is a served class-member position (the index
    // discovers it as `Member{[raw ordinal]}`): its body-derived
    // return is demanded through the whole-function producer
    // exactly like a method's. An authored TS annotation — on
    // the field or on the function itself — stays the declared
    // carrier.
    let function_value = match field.value {
        Some(Expression::ArrowFunctionExpression(arrow))
            if field.type_annotation.is_none() && arrow.return_type.is_none() =>
        {
            let sig = extract_arrow_signature(arrow, source);
            let mut function_expr = FunctionExpr::with_spans(
                sig.parameters,
                sig.return_type.map(Arc::new),
                sig.type_parameters,
                FunctionSpans {
                    signature: Some(verter_span::Span::new(arrow.span.start, arrow.span.end)),
                    return_type: None,
                },
            );
            function_expr.flow_return = static_property_key_name(field.key).map(|_| {
                Box::new(FlowFunctionReturnIdentity {
                    anchor: AuthoredAnchor {
                        canonical_id: verter_type_expr::OwnedStr::from(""),
                        owner: TopLevelOwnerId::ordinary_file(),
                        symbol: verter_type_expr::OwnedStr::from(class_name),
                        space: LocatorSymbolSpace::Value,
                    },
                    function_part: FunctionPartIdentity::Member {
                        member_path: verter_type_expr::OwnedSlice::from(
                            vec![raw_member_ordinal].into_boxed_slice(),
                        ),
                    },
                    overload_ordinal: 0,
                })
            });
            Some(TypeExpr::Function(Arc::new(function_expr)))
        }
        Some(Expression::FunctionExpression(func))
            if field.type_annotation.is_none() && func.return_type.is_none() =>
        {
            let sig = extract_function_signature(func, source);
            let mut function_expr = FunctionExpr::with_spans(
                sig.parameters,
                sig.return_type.map(Arc::new),
                sig.type_parameters,
                FunctionSpans {
                    signature: Some(verter_span::Span::new(func.span.start, func.span.end)),
                    return_type: None,
                },
            );
            function_expr.flow_return = static_property_key_name(field.key).map(|_| {
                Box::new(FlowFunctionReturnIdentity {
                    anchor: AuthoredAnchor {
                        canonical_id: verter_type_expr::OwnedStr::from(""),
                        owner: TopLevelOwnerId::ordinary_file(),
                        symbol: verter_type_expr::OwnedStr::from(class_name),
                        space: LocatorSymbolSpace::Value,
                    },
                    function_part: FunctionPartIdentity::Member {
                        member_path: verter_type_expr::OwnedSlice::from(
                            vec![raw_member_ordinal].into_boxed_slice(),
                        ),
                    },
                    overload_ordinal: 0,
                })
            });
            Some(TypeExpr::Function(Arc::new(function_expr)))
        }
        _ => None,
    };
    // A field whose initializer's type derives from a call reads
    // it through a synthetic value declaration indexed at the
    // initializer; a mutable field widens a fresh result as a
    // `let` does.
    let field_value = function_value
        .is_none()
        .then(|| {
            crate::analysis::class_field_value::class_field_value(
                &out.class_fields,
                decl,
                field,
                source,
            )
        })
        .flatten()
        .and_then(|_| class_field_value_name(class_name, field))
        .map(|field_name| {
            out.value_decls.push(LoweredValueDeclParts {
                name: field_name.clone(),
                kind: if field.readonly {
                    ValueDeclKind::Const
                } else {
                    ValueDeclKind::Let
                },
                is_unique_symbol: false,
                unique_symbol_members: Vec::new(),
                type_annotation: None,
                annotation_is_authored: false,
                inference_unavailable: None,
                expression_source_offset: field.value.map(|value| value.span().start),
                signatures: Vec::new(),
                object_shape: None,
                enum_members: None,
                enum_member_names: None,
                literal_freshness: DeclaredLiteralFreshness::Regular,
                read_provenance: None,
            });
            TypeExpr::TypeOf(ValueRef {
                path: vec![field_name],
                type_args: Vec::new(),
            })
        });
    field_value.or(function_value)
}

/// [`collect_named_class`], or — with `selection` — only the instance
/// members the listed raw `ClassBody.body` elements declare, delivered to
/// the selection's member list. An element outside the list lowers nothing
/// (no member type, no signature) and the class's value side is not built;
/// a skipped method still counts toward its name's overload ordinal, so a
/// selected overload carries the same served-function identity the whole
/// class gives it.
fn collect_named_class_selecting(
    decl: &Class<'_>,
    source: &str,
    out: &mut LoweredStatementParts,
    name: String,
    mut selection: Option<&mut ClassElementSelection<'_>>,
) {
    // Extract the public instance shape AND the value-side static surface
    // from the class body. Instance members go to the TYPE-space body;
    // static members ride INSIDE the value-side constructor-shape
    // `ObjectExpr` (the `typeof C` constructor-object model) next to the
    // `ConstructSignature` — never a separate field.
    let mut members = Vec::new();
    let mut static_members = Vec::new();
    // Statically-named statics whose authored annotations are exactly
    // `unique symbol` — the member-level nominal fact for `typeof C.A`.
    let mut static_unique_symbol_members = Vec::new();
    let mut static_widening_members: Vec<String> = Vec::new();
    let mut instance_widening_members: Vec<String> = Vec::new();
    // Every public constructor declaration with its spans and whether it
    // has a body: the overloads, then the implementation.
    let mut ctor_sigs: Vec<(LoweredSignatureParts, FunctionSpans, bool)> = Vec::new();
    let mut inference_unavailable = None;
    // The served function position of a body-derived member return is keyed
    // by the RAW `ClassBody.body` index (the produced shape interleaves
    // fields and static members) and the per-(name, static) overload
    // ordinal; a `#private` method serves none.
    let mut member_overload_ordinals: rustc_hash::FxHashMap<(String, bool), u32> =
        rustc_hash::FxHashMap::default();

    for (raw_member_ordinal, element) in decl.body.body.iter().enumerate() {
        let raw_member_ordinal = u32::try_from(raw_member_ordinal).unwrap_or(u32::MAX);
        if let Some(selection) = selection.as_mut() {
            if !selection.elements.contains(&raw_member_ordinal) {
                if let ClassElement::MethodDefinition(method) = element {
                    if !(method.r#static && matches!(method.key, PropertyKey::PrivateIdentifier(_)))
                    {
                        let _ = class_method_flow_identity(
                            method,
                            &name,
                            raw_member_ordinal,
                            &mut member_overload_ordinals,
                        );
                    }
                }
                continue;
            }
            selection.lowered += 1;
        }
        match element {
            ClassElement::PropertyDefinition(prop) => {
                // Record every class field WITH its declared accessibility
                // (a `private` / `protected` member is RECORDED; the
                // published-prop projection re-applies a Public-only filter
                // at the publication boundary). `static` selects the surface:
                // instance body vs constructor shape. A `#private` instance
                // field is a private member ([`class_member_key`]); a static
                // one never lands on the constructor shape.
                if prop.r#static && matches!(prop.key, PropertyKey::PrivateIdentifier(_)) {
                    continue;
                }
                let prop_key = class_member_key(&prop.key, source);
                let field =
                    ClassField::of(element).expect("a property definition is a class field");
                let ty = class_field_initializer_type(
                    decl,
                    field,
                    &name,
                    raw_member_ordinal,
                    source,
                    out,
                )
                .unwrap_or_else(|| {
                    prop.type_annotation
                        .as_ref()
                        .map(|ta| lower_ts_type(&ta.type_annotation, source))
                        .or_else(|| {
                            prop.value.as_ref().map(|value| {
                                infer_declaration_or_unknown(
                                    value,
                                    source,
                                    if prop.readonly {
                                        TopLevelLiteralPolicy::Preserve
                                    } else {
                                        TopLevelLiteralPolicy::Widen
                                    },
                                    &mut inference_unavailable,
                                )
                            })
                        })
                        .unwrap_or_else(|| {
                            implicit_property_type(
                                decl,
                                &prop.key,
                                prop.r#static,
                                prop.declare,
                                prop.span,
                                source,
                            )
                        })
                });
                let spans = MemberSpans {
                    declaration: Some(verter_span::Span::new(prop.span.start, prop.span.end)),
                    name: Some(verter_span::Span::new(
                        prop.key.span().start,
                        prop.key.span().end,
                    )),
                    type_annotation: prop.type_annotation.as_ref().map(|ta| {
                        verter_span::Span::new(
                            ta.type_annotation.span().start,
                            ta.type_annotation.span().end,
                        )
                    }),
                    shared: false,
                };
                let member =
                    ObjectMember::Property(verter_type_expr::ObjectProperty::with_key_visibility(
                        prop_key,
                        ty,
                        prop.optional,
                        prop.readonly,
                        class_member_visibility(&prop.key, prop.accessibility),
                        spans,
                    ));
                // A `readonly` property without an annotation declares the
                // fresh literal type of its literal initializer, instance and
                // static alike.
                let widening = prop.readonly
                    && prop.type_annotation.is_none()
                    && prop.value.as_ref().is_some_and(|value| {
                        initializer_literal_freshness(value) == DeclaredLiteralFreshness::Widening
                    });
                if widening && !prop.r#static {
                    if let Some(key) = static_property_key_name(&prop.key) {
                        instance_widening_members.push(key);
                    }
                }
                if prop.r#static {
                    if widening {
                        if let Some(key) = static_property_key_name(&prop.key) {
                            static_widening_members.push(key);
                        }
                    }
                    // `static readonly K: unique symbol` is tsc's one member
                    // spelling of a nominal unique-symbol member: a mutable
                    // static widens (with an error), and an assertion
                    // initializer is a TS1335 error in every position.
                    let annotated_unique = prop.readonly
                        && prop
                            .type_annotation
                            .as_ref()
                            .is_some_and(|ta| ts_type_is_unique_symbol(&ta.type_annotation));
                    if annotated_unique {
                        if let Some(key) = static_property_key_name(&prop.key) {
                            static_unique_symbol_members.push(key);
                        }
                    }
                    static_members.push(member);
                } else {
                    members.push(member);
                }
            }
            ClassElement::MethodDefinition(method) => {
                if method.r#static && matches!(method.key, PropertyKey::PrivateIdentifier(_)) {
                    // A static `#private` method or accessor never lands on
                    // the constructor shape.
                    continue;
                }
                if method.r#static {
                    // Static method → constructor-shape member with its
                    // declared accessibility (a static can never be the
                    // constructor — `static constructor` is invalid TS).
                    let method_key = class_member_key(&method.key, source);
                    let func = extract_function_signature(&method.value, source);
                    let flow_identity = class_method_flow_identity(
                        method,
                        &name,
                        raw_member_ordinal,
                        &mut member_overload_ordinals,
                    );
                    let fn_spans = FunctionSpans {
                        signature: Some(verter_span::Span::new(
                            method.value.span.start,
                            method.value.span.end,
                        )),
                        return_type: method.value.return_type.as_ref().map(|rt| {
                            verter_span::Span::new(
                                rt.type_annotation.span().start,
                                rt.type_annotation.span().end,
                            )
                        }),
                    };
                    let member_spans = MemberSpans {
                        declaration: Some(verter_span::Span::new(
                            method.span.start,
                            method.span.end,
                        )),
                        name: Some(verter_span::Span::new(
                            method.key.span().start,
                            method.key.span().end,
                        )),
                        type_annotation: None,
                        shared: false,
                    };
                    let mut function_expr = FunctionExpr::with_spans(
                        func.parameters,
                        func.return_type.map(Arc::new),
                        func.type_parameters,
                        fn_spans,
                    )
                    .with_predicate(func.predicate);
                    function_expr.flow_return = flow_identity.map(Box::new);
                    let mut signature = MethodSignature::with_key_visibility(
                        method_key,
                        function_expr,
                        method.optional,
                        class_member_visibility(&method.key, method.accessibility),
                        member_spans,
                    );
                    signature.method_kind = object_method_kind(method.kind);
                    signature.has_implementation_body = method.value.body.is_some();
                    static_members.push(ObjectMember::Method(signature));
                } else if method.kind == MethodDefinitionKind::Constructor {
                    for parameter in &method.value.params.items {
                        if parameter.accessibility.is_none()
                            && !parameter.readonly
                            && !parameter.r#override
                        {
                            continue;
                        }
                        let BindingPattern::BindingIdentifier(identifier) = &parameter.pattern
                        else {
                            continue;
                        };
                        let ty = parameter
                            .type_annotation
                            .as_ref()
                            .map(|annotation| lower_ts_type(&annotation.type_annotation, source))
                            .or_else(|| {
                                parameter.initializer.as_ref().map(|initializer| {
                                    infer_declaration_or_unknown(
                                        initializer,
                                        source,
                                        TopLevelLiteralPolicy::Widen,
                                        &mut inference_unavailable,
                                    )
                                })
                            })
                            .unwrap_or(TypeExpr::Primitive(PrimitiveName::Unknown));
                        members.push(ObjectMember::Property(
                            verter_type_expr::ObjectProperty::with_key_visibility(
                                AuthoredPropertyKey::string(identifier.name.as_str()),
                                ty,
                                parameter.optional,
                                parameter.readonly,
                                visibility_from_ts_accessibility(parameter.accessibility),
                                MemberSpans {
                                    declaration: Some(verter_span::Span::new(
                                        parameter.span.start,
                                        parameter.span.end,
                                    )),
                                    name: Some(verter_span::Span::new(
                                        identifier.span.start,
                                        identifier.span.end,
                                    )),
                                    type_annotation: parameter.type_annotation.as_ref().map(
                                        |annotation| {
                                            verter_span::Span::new(
                                                annotation.type_annotation.span().start,
                                                annotation.type_annotation.span().end,
                                            )
                                        },
                                    ),
                                    shared: false,
                                },
                            ),
                        ));
                    }
                    // The constructor is NOT an instance surface member; it
                    // feeds the VALUE-side `ConstructSignature` (for
                    // `typeof ClassName` / `InstanceType`). Its value-side
                    // extraction is unchanged by the visibility flip — a
                    // non-public constructor still does not contribute a
                    // call signature to the consuming surface.
                    if matches!(method.accessibility, None | Some(TSAccessibility::Public)) {
                        ctor_sigs.push((
                            extract_function_signature(&method.value, source),
                            FunctionSpans {
                                signature: Some(verter_span::Span::new(
                                    method.span.start,
                                    method.span.end,
                                )),
                                return_type: method.value.return_type.as_ref().map(|rt| {
                                    verter_span::Span::new(
                                        rt.type_annotation.span().start,
                                        rt.type_annotation.span().end,
                                    )
                                }),
                            },
                            method.value.body.is_some(),
                        ));
                    }
                } else {
                    // Record every NON-static instance method with its
                    // declared accessibility (no longer an exclusion).
                    let func = extract_function_signature(&method.value, source);
                    let flow_identity = class_method_flow_identity(
                        method,
                        &name,
                        raw_member_ordinal,
                        &mut member_overload_ordinals,
                    );
                    let fn_spans = FunctionSpans {
                        signature: Some(verter_span::Span::new(
                            method.value.span.start,
                            method.value.span.end,
                        )),
                        return_type: method.value.return_type.as_ref().map(|rt| {
                            verter_span::Span::new(
                                rt.type_annotation.span().start,
                                rt.type_annotation.span().end,
                            )
                        }),
                    };
                    let member_spans = MemberSpans {
                        declaration: Some(verter_span::Span::new(
                            method.span.start,
                            method.span.end,
                        )),
                        name: Some(verter_span::Span::new(
                            method.key.span().start,
                            method.key.span().end,
                        )),
                        type_annotation: None,
                        shared: false,
                    };
                    let mut function_expr = FunctionExpr::with_spans(
                        func.parameters,
                        func.return_type.map(Arc::new),
                        func.type_parameters,
                        fn_spans,
                    )
                    .with_predicate(func.predicate);
                    function_expr.flow_return = flow_identity.map(Box::new);
                    let mut signature = MethodSignature::with_key_visibility(
                        class_member_key(&method.key, source),
                        function_expr,
                        method.optional,
                        class_member_visibility(&method.key, method.accessibility),
                        member_spans,
                    );
                    signature.method_kind = object_method_kind(method.kind);
                    signature.has_implementation_body = method.value.body.is_some();
                    members.push(ObjectMember::Method(signature));
                }
            }
            ClassElement::AccessorProperty(property) => {
                // An `accessor` field declares a get / set pair over private
                // storage: to every reader it is one mutable PROPERTY of its
                // annotated type, else its initializer's widened type, else
                // the implicit type a property without either has, its
                // initializer typed as a mutable field's is.
                // `static` selects the constructor shape; a `#private` one
                // is a private member, never a static one.
                if property.r#static && matches!(property.key, PropertyKey::PrivateIdentifier(_)) {
                    continue;
                }
                let field = ClassField::of(element).expect("an `accessor` field is a class field");
                let ty = class_field_initializer_type(
                    decl,
                    field,
                    &name,
                    raw_member_ordinal,
                    source,
                    out,
                )
                .or_else(|| {
                    property
                        .type_annotation
                        .as_ref()
                        .map(|ta| lower_ts_type(&ta.type_annotation, source))
                })
                .or_else(|| {
                    property.value.as_ref().map(|value| {
                        infer_declaration_or_unknown(
                            value,
                            source,
                            TopLevelLiteralPolicy::Widen,
                            &mut inference_unavailable,
                        )
                    })
                })
                .unwrap_or_else(|| {
                    implicit_property_type(
                        decl,
                        &property.key,
                        property.r#static,
                        // An `accessor` field cannot be `declare`.
                        false,
                        property.span,
                        source,
                    )
                });
                let spans = MemberSpans {
                    declaration: Some(verter_span::Span::new(
                        property.span.start,
                        property.span.end,
                    )),
                    name: Some(verter_span::Span::new(
                        property.key.span().start,
                        property.key.span().end,
                    )),
                    type_annotation: property.type_annotation.as_ref().map(|ta| {
                        verter_span::Span::new(
                            ta.type_annotation.span().start,
                            ta.type_annotation.span().end,
                        )
                    }),
                    shared: false,
                };
                let member =
                    ObjectMember::Property(verter_type_expr::ObjectProperty::with_key_visibility(
                        class_member_key(&property.key, source),
                        ty,
                        false,
                        false,
                        class_member_visibility(&property.key, property.accessibility),
                        spans,
                    ));
                if property.r#static {
                    static_members.push(member);
                } else {
                    members.push(member);
                }
            }
            _ => {}
        }
    }
    if let Some(selection) = selection {
        selection.members = members;
        return;
    }

    let type_parameters = decl
        .type_parameters
        .as_ref()
        .map(|tp| lower_type_param_decls(tp, source))
        .unwrap_or_default();

    // Fold `extends BaseClass` heritage into the body as an
    // `Intersection`, mirroring `extract_named_interface`. A subclass
    // inherits the public instance shape of its base: `class Props extends
    // BaseProps { own }` exposes both `BaseProps`'s members and `own`. The
    // base is lowered as a `Ref` (resolved later through the shared
    // resolver), with its `super_type_arguments` lowered as generic args
    // (`class C extends Base<string>`). Without this fold the class body
    // carried only its own members and every body-driven surface reader
    // dropped the cross-file heritage. Folding it here gives every terminal
    // projection the same typed-IR declaration shape.
    let own_body = TypeExpr::Object(Arc::new(ObjectExpr {
        empty_literal: false,
        properties: members,
    }));
    // A heritage EXPRESSION the facts cannot name reads its value through a
    // synthetic value declaration indexed at the expression.
    let heritage_expression = decl
        .heritage
        .as_ref()
        .map(|heritage| &heritage.expression)
        .filter(|heritage| heritage_expression_name(heritage).is_none());
    if let Some(heritage) = heritage_expression {
        out.value_decls.push(LoweredValueDeclParts {
            name: class_heritage_value_name(&name),
            kind: ValueDeclKind::Const,
            is_unique_symbol: false,
            unique_symbol_members: Vec::new(),
            type_annotation: None,
            annotation_is_authored: false,
            inference_unavailable: None,
            expression_source_offset: Some(heritage.span().start),
            signatures: Vec::new(),
            object_shape: None,
            enum_members: None,
            enum_member_names: None,
            literal_freshness: DeclaredLiteralFreshness::Regular,
            read_provenance: None,
        });
    }
    let base_name = match decl.heritage.as_ref().map(|heritage| &heritage.expression) {
        Some(heritage) => {
            heritage_expression_name(heritage).or_else(|| Some(class_heritage_value_name(&name)))
        }
        None => None,
    };
    let body = match base_name {
        Some(base_name) => {
            let base_ref = class_heritage_ref(decl, source, base_name);
            // Heritage base first, own body last — matches the interface
            // fold order (`parts.push(base); parts.push(body)`), so the
            // first-writer-wins member precedence in downstream surface
            // readers keeps own-body members shadowing inherited ones.
            TypeExpr::intersection(vec![base_ref, own_body])
        }
        _ => own_body,
    };

    out.type_decls.push(LoweredTypeDeclParts {
        name: name.clone(),
        kind: TypeDeclKind::Class,
        type_parameters,
        type_parameter_variances: type_param_variances(decl.type_parameters.as_deref()),
        body,
        unique_symbol_members: Vec::new(),
        intrinsic: false,
    });

    // Also register as a value (for typeof ClassName / InstanceType). An
    // overloaded constructor's construct signatures are its overloads; the
    // implementation signature is not part of the type.
    if ctor_sigs.iter().any(|(_, _, has_body)| !has_body) {
        ctor_sigs.retain(|(_, _, has_body)| !has_body);
    }
    let ctor_declared = !ctor_sigs.is_empty();
    let mut constructors: Vec<(LoweredSignatureParts, FunctionSpans)> = if ctor_declared {
        ctor_sigs
            .into_iter()
            .map(|(signature, spans, _)| (signature, spans))
            .collect()
    } else {
        vec![(
            LoweredSignatureParts {
                parameters: Vec::new(),
                return_type: Some(TypeExpr::named(name.clone())),
                predicate: None,
                type_parameters: Vec::new(),
                has_implementation_body: true,
                has_authored_return: false,
                jsdoc_return: false,
                origin: LoweredSignatureOrigin::Synthetic,
            },
            FunctionSpans::default(),
        )]
    };
    for (ordinal, (constructor_signature, _)) in constructors.iter_mut().enumerate() {
        // A DECLARED constructor carries no return annotation — its construct
        // "return" IS the class instance. Backfill the instance reference so
        // `InstanceType<typeof C>` reads the instance type from the construct
        // signature exactly as it does from the synthesized default. (The
        // backfilled reference is transient inference, never an authored
        // return position — `has_authored_return` stays false for
        // constructors.)
        if constructor_signature.return_type.is_none() {
            constructor_signature.return_type = Some(TypeExpr::named(name.clone()));
        }
        // A declared constructor's authored function node is the construct
        // signature at its shape ordinal of the produced `typeof C`
        // constructor shape (a class with no declared constructor keeps the
        // honest Synthetic origin instead).
        if ctor_declared {
            constructor_signature.origin = LoweredSignatureOrigin::ShapeMember {
                ordinal: u32::try_from(ordinal).unwrap_or(u32::MAX),
            };
        }
    }
    // The constructor shape is the `typeof C` constructor-object model: the
    // construct signatures first, then the class's OWN static members (with
    // their declared visibility). Base statics are NOT folded here — static
    // heritage composes at query time through the shared class-surface
    // reducer, never eagerly at the producer.
    let mut constructor_properties: Vec<ObjectMember> = constructors
        .iter()
        .map(|(constructor_signature, spans)| {
            // An abstract class's construct signatures are abstract.
            ObjectMember::ConstructSignature(
                FunctionExpr::with_spans(
                    constructor_signature.parameters.clone(),
                    constructor_signature.return_type.clone().map(Arc::new),
                    constructor_signature.type_parameters.clone(),
                    *spans,
                )
                .with_abstract(decl.r#abstract),
            )
        })
        .collect();
    constructor_properties.extend(static_members);
    let constructor_shape = ObjectExpr {
        empty_literal: false,
        properties: constructor_properties,
    };

    out.value_decls.push(LoweredValueDeclParts {
        name,
        kind: ValueDeclKind::Class,
        is_unique_symbol: false,
        unique_symbol_members: static_unique_symbol_members,
        type_annotation: None,
        annotation_is_authored: false,
        inference_unavailable,
        expression_source_offset: None,
        signatures: constructors
            .into_iter()
            .map(|(signature, _)| signature)
            .collect(),
        object_shape: Some(constructor_shape),
        enum_members: None,
        enum_member_names: None,
        literal_freshness: if static_widening_members.is_empty()
            && instance_widening_members.is_empty()
        {
            DeclaredLiteralFreshness::Regular
        } else {
            DeclaredLiteralFreshness::WideningMembers {
                statics: Arc::from(static_widening_members.into_boxed_slice()),
                instance: Arc::from(instance_widening_members.into_boxed_slice()),
            }
        },
        read_provenance: None,
    });
}

fn infer_declaration_or_unknown(
    expression: &Expression<'_>,
    source: &str,
    policy: TopLevelLiteralPolicy,
    unavailable: &mut Option<InferenceUnavailableReason>,
) -> TypeExpr {
    match infer_declaration_expression_type(expression, source, policy) {
        Ok(inferred) => inferred,
        Err(reason) => {
            unavailable.get_or_insert(reason);
            TypeExpr::Primitive(PrimitiveName::Unknown)
        }
    }
}

// ---------------------------------------------------------------------------
// Value declarations
// ---------------------------------------------------------------------------

/// Register a TypeScript `enum` as the dual-space symbol it is: a VALUE
/// binding carrying the ordered member inventory (NAME → [`EnumMemberValue`];
/// drives `typeof Enum` — an object keyed by the member NAMES — and the
/// `Enum.Member` member projection) AND a TYPE binding for the enum used as
/// a type. The type body — the union of the members' literal types — is NOT
/// computed here: a per-declaration walk cannot see same-name merged
/// contributors, so the type binding gets a non-served placeholder body and
/// the members are read from the MERGED value members on demand.
///
/// Member NAMES are resolved for EVERY member via the SAME `static_name` helper
/// the production `index_enum` header walk uses (all four `TSEnumMemberName`
/// variants — `Identifier`, `String`, `ComputedString`, `ComputedTemplateString`
/// — carry a static identity), so the eval-env member-NAME set always matches
/// the header walk. A computed string/template member name (`["A"]`, `` [`A`] ``)
/// is recorded, NOT dropped.
///
/// Member VALUES follow the checker's enum member value computation: an
/// initializer is read into the constant evaluator's program
/// ([`enum_constant_expr`]) and evaluated against the members of this
/// declaration by position ([`own_references_read`]); a member without one
/// takes the previous member's
/// numeric value plus one (0 for the first member) — except in an AMBIENT
/// non-`const` enum (a `declare enum`, or any enum of a declaration file or
/// an ambient namespace), where a member without an initializer is
/// computed. A program naming a value this declaration does not declare is
/// PENDING (the session evaluates it once it reads that value); a member
/// whose value is no constant is COMPUTED ([`EnumMemberValue::Deferred`]
/// over `number`, the domain the checker gives every computed member).
/// Members are evaluated in SOURCE order; the enum's full member set across
/// same-name merged declarations is unioned by the `merged_enum_*`
/// accessors.
fn collect_enum(
    decl: &TSEnumDeclaration<'_>,
    name: String,
    ambient: bool,
    out: &mut LoweredStatementParts,
) {
    use crate::analysis::enum_constant::{
        enum_constant_expr, enum_first_member_expr, enum_increment_expr,
    };
    use verter_session_query::enum_constant::evaluate_enum_constant;
    let enum_name = decl.id.name.as_str();
    let ambient = ambient || decl.declare;
    // Where each member name is first declared in this body: a reference
    // to a member of the body reads it by position, as the checker's
    // declared-before-use rule reads it.
    let mut declared: rustc_hash::FxHashMap<String, usize> = rustc_hash::FxHashMap::default();
    for (position, member) in decl.body.members.iter().enumerate() {
        declared
            .entry(member.id.static_name().to_string())
            .or_insert(position);
    }
    let mut members: Vec<(String, EnumMemberValue)> = Vec::new();
    let mut member_slot: rustc_hash::FxHashMap<String, usize> = rustc_hash::FxHashMap::default();
    for (position, member) in decl.body.members.iter().enumerate() {
        // Member NAME resolution is SHARED with `index_enum`'s header walk.
        let member_name = member.id.static_name().to_string();
        let program = match &member.initializer {
            Some(initializer) => enum_constant_expr(initializer),
            None if ambient && !decl.r#const => None,
            None => Some(match members.last() {
                Some((previous, _)) => enum_increment_expr(previous),
                None => enum_first_member_expr(),
            }),
        };
        let value = match program {
            None => EnumMemberValue::Deferred(EnumPrimitiveDomain::Number),
            Some(program) => match own_references_read(
                &program,
                enum_name,
                position,
                ambient,
                &declared,
                |name| member_slot.get(name).map(|&slot| &members[slot].1),
            ) {
                // A reference this declaration cannot answer — another
                // declaration's value, or an earlier member that is itself
                // pending — leaves the program for the session to evaluate.
                OwnReferences::Open(program) => EnumMemberValue::Pending(program),
                OwnReferences::Closed(program) => {
                    match evaluate_enum_constant(&program, |_| None) {
                        Some(constant) => EnumMemberValue::Folded(constant.to_scalar()),
                        None => EnumMemberValue::Deferred(EnumPrimitiveDomain::Number),
                    }
                }
                OwnReferences::NotConstant => {
                    EnumMemberValue::Deferred(EnumPrimitiveDomain::Number)
                }
            },
        };
        // Members are unique within a single enum body (TS forbids a repeated
        // member name); dedup defensively so a malformed repeat does not
        // double-count, keeping the first occurrence's entry.
        if !member_slot.contains_key(&member_name) {
            member_slot.insert(member_name.clone(), members.len());
            members.push((member_name, value));
        }
    }

    // Value-space: the enum binding carries the ordered member inventory —
    // each member NAME with an `EnumMemberValue` (a folded value literal, or a
    // degraded sound primitive for a value that is not statically foldable).
    // The member-NAME fact is minted from the SAME walk (one derivation
    // point), so the presence rail and the value inventory cannot diverge.
    let enum_member_names = EnumMemberNamesFact {
        names: members
            .iter()
            .map(|(member_name, _)| member_name.clone())
            .collect(),
    };
    out.value_decls.push(LoweredValueDeclParts {
        name: name.clone(),
        kind: ValueDeclKind::Enum,
        unique_symbol_members: Vec::new(),
        is_unique_symbol: false,
        type_annotation: None,
        annotation_is_authored: false,
        inference_unavailable: None,
        expression_source_offset: None,
        signatures: Vec::new(),
        object_shape: None,
        enum_members: Some(members),
        enum_member_names: Some(enum_member_names),
        literal_freshness: DeclaredLiteralFreshness::Regular,
        read_provenance: None,
    });

    // Type-space: the enum used AS A TYPE is the union of its members'
    // projected scalars (folded literals plus degraded primitive arms for
    // unfoldable members) — but that union is DERIVED from the MERGED value
    // members by `ValueDeclGroup::enum_type_union` (the single source of
    // truth), because a per-declaration walk here cannot see same-name merged
    // contributors (an eager union would be last-wins and drop earlier
    // declarations' members). So this registers only the dual-space TYPE
    // binding (kind `Alias` — there is no dedicated enum `TypeDeclKind`, and a
    // union carries no nominal identity Verter models) whose body slot
    // addresses the enum declaration itself; the demand-driven body service
    // serves the derived union. The transient `never` body below exists only
    // to derive the (empty) member-header inventory — the enum TYPE is a
    // member union, never an object surface, so it has no direct member
    // headers (member NAMES live on the value decl's `enum_member_names`
    // fact).
    out.type_decls.push(LoweredTypeDeclParts {
        name,
        kind: TypeDeclKind::Alias,
        type_parameters: Vec::new(),
        type_parameter_variances: Vec::new(),
        body: TypeExpr::Primitive(PrimitiveName::Never),
        unique_symbol_members: Vec::new(),
        intrinsic: false,
    });
}

/// A member's program once the references its own declaration answers are
/// read.
enum OwnReferences {
    /// No constant: it names the member itself, a computed member, or (in
    /// an ambient enum) a member declared after it.
    NotConstant,
    /// Every reference read: the program evaluates alone.
    Closed(verter_type_expr::facts::EnumConstantExpr),
    /// References another declaration, or a pending earlier member, answers.
    Open(verter_type_expr::facts::EnumConstantExpr),
}

/// Read the references `program` — the initializer of the member at
/// `position` of the enum body named `enum_name` — makes to members of that
/// body (a bare `A`, or `E.A` through the enum's own name), as the checker's
/// evaluator reads an enum member reference: an earlier member stands for
/// its value; the member itself is used before it is assigned, and is no
/// constant; a member declared after it reads `0`, the value the checker
/// gives a member referenced before its declaration — except in an ambient
/// enum, whose later members are not yet computed and so are no constant.
/// `earlier` reads the value of a member already lowered.
fn own_references_read<'m>(
    program: &verter_type_expr::facts::EnumConstantExpr,
    enum_name: &str,
    position: usize,
    ambient: bool,
    declared: &rustc_hash::FxHashMap<String, usize>,
    earlier: impl Fn(&str) -> Option<&'m EnumMemberValue>,
) -> OwnReferences {
    use verter_session_query::enum_constant::EnumConstant;
    use verter_type_expr::facts::{EnumConstantExpr, EnumConstantStep, EnumScalar};
    let literal = |constant: EnumConstant| match constant.to_scalar() {
        EnumScalar::Number(text) => EnumConstantStep::Number(text),
        EnumScalar::String(text) => EnumConstantStep::String(text),
        EnumScalar::Primitive(_) => unreachable!("a constant stores a literal scalar"),
    };
    let mut open = false;
    let mut steps = Vec::with_capacity(program.steps.len());
    for step in program.steps.iter() {
        let EnumConstantStep::Reference(path) = step else {
            steps.push(step.clone());
            continue;
        };
        let own = match &path[..] {
            [member] => Some(member),
            [owner, member] if owner == enum_name => Some(member),
            _ => None,
        };
        let Some((member, at)) =
            own.and_then(|member| declared.get(member.as_str()).map(|&at| (member, at)))
        else {
            open = true;
            steps.push(step.clone());
            continue;
        };
        if at == position || (at > position && ambient) {
            return OwnReferences::NotConstant;
        }
        if at > position {
            steps.push(literal(EnumConstant::Number(0.0)));
            continue;
        }
        match earlier(member) {
            Some(EnumMemberValue::Folded(scalar)) => match EnumConstant::from_scalar(scalar) {
                Some(constant) => steps.push(literal(constant)),
                None => return OwnReferences::NotConstant,
            },
            Some(EnumMemberValue::Deferred(_)) => return OwnReferences::NotConstant,
            Some(EnumMemberValue::Pending(_)) | None => {
                open = true;
                steps.push(step.clone());
            }
        }
    }
    let program = EnumConstantExpr {
        steps: Arc::from(steps.into_boxed_slice()),
    };
    if open {
        OwnReferences::Open(program)
    } else {
        OwnReferences::Closed(program)
    }
}

fn lower_function_parts(func: &Function<'_>, source: &str) -> Option<LoweredValueDeclParts> {
    lower_function_parts_in(func, source, None)
}

/// [`lower_function_parts`] for a function declared in `namespace`: it is
/// added under its QUALIFIED name (`NS.f`), as a namespaced variable is.
fn lower_function_parts_in(
    func: &Function<'_>,
    source: &str,
    namespace: Option<&str>,
) -> Option<LoweredValueDeclParts> {
    let (name, name_offset) = {
        let id = func.id.as_ref()?;
        let name = match namespace {
            Some(ns) => qualified_name(ns, &id.name),
            None => id.name.to_string(),
        };
        (name, id.span.start)
    };

    let mut sig = extract_function_signature(func, source);
    // A JSDoc-documented function's `@param {T} name` / `@returns {T}` tags ARE
    // the parameter / return type annotations when the TS annotation is absent
    // (JSDoc-typed JS is first-class). Backfill them through the SAME lowering a
    // TS annotation uses so the function type resolves through the shared
    // dispatch with no JSDoc-specific path. TS annotations always win (we only
    // touch params/return that lacked one).
    enrich_function_signature_with_jsdoc(&mut sig, source, name_offset, func.return_type.is_some());
    let kind = if func.r#async {
        ValueDeclKind::AsyncFunction
    } else {
        ValueDeclKind::Function
    };

    Some(LoweredValueDeclParts {
        name,
        unique_symbol_members: Vec::new(),
        kind,
        is_unique_symbol: false,
        type_annotation: None,
        annotation_is_authored: false,
        inference_unavailable: None,
        expression_source_offset: None,
        signatures: vec![sig],
        object_shape: None,
        enum_members: None,
        enum_member_names: None,
        literal_freshness: DeclaredLiteralFreshness::Regular,
        read_provenance: None,
    })
}

/// Backfill a function signature's parameter / return types from a leading
/// JSDoc block, for the parameters / return that carried NO TS annotation.
///
/// `has_ts_return` records whether the function had an explicit TS return
/// annotation; when it did, the JSDoc `@returns` is ignored (the TS annotation
/// is authoritative). Each backfilled type is the lowered `{T}` payload from
/// [`crate::analysis::jsdoc`], stored on the same `FunctionParam.ty` /
/// `FunctionSignature.return_type` carrier a TS annotation would populate.
fn enrich_function_signature_with_jsdoc(
    sig: &mut LoweredSignatureParts,
    source: &str,
    name_offset: u32,
    has_ts_return: bool,
) {
    if enrich_params_and_return_with_jsdoc(
        &mut sig.parameters,
        &mut sig.return_type,
        source,
        name_offset,
        has_ts_return,
    ) {
        // An explicit JSDoc return is authored intent, not body inference.
        sig.jsdoc_return = true;
    }
}

/// Backfill a parameter list + return type from a leading JSDoc block, for the
/// parameters / return that carried NO TS annotation. The shared core both
/// [`LoweredSignatureParts`] (function declarations / initializer signatures)
/// and an inferred [`FunctionExpr`] `type_annotation` (an arrow / function-
/// expression value's inferred type) enrich through.
///
/// `has_ts_return` records whether the function had an explicit TS return
/// annotation; when it did, the JSDoc `@returns` is ignored (the TS annotation
/// is authoritative). Each backfilled type is the lowered `{T}` payload from
/// [`crate::analysis::jsdoc`].
fn enrich_params_and_return_with_jsdoc(
    parameters: &mut [FunctionParam],
    return_type: &mut Option<TypeExpr>,
    source: &str,
    name_offset: u32,
    has_ts_return: bool,
) -> bool {
    let param_types =
        crate::analysis::jsdoc::extract_jsdoc_param_types_at_offset(source, name_offset);
    if !param_types.is_empty() {
        for param in parameters.iter_mut() {
            // Only fill a parameter that carried NO explicit TS annotation at its
            // declaration site. `has_ts_annotation` is the OXC structural fact
            // captured by `lower_function_params`; it is the correct authority
            // here because an explicit `: any` lowers to `Primitive(Any)` exactly
            // like a missing annotation — testing the lowered `ty` would wrongly
            // overwrite an explicit `: any` (TS never lets JSDoc override an
            // explicit annotation).
            if param.has_ts_annotation {
                continue;
            }
            let Some(param_name) = param.name.as_deref() else {
                continue;
            };
            if let Some((_, jsdoc_ty)) = param_types.iter().find(|(n, _)| n == param_name) {
                param.ty = jsdoc_ty.clone();
            }
        }
    }

    // A TS return annotation is authoritative; only consult `@returns` when the
    // function declared no TS return type. The signature may have body-inferred
    // a return type, but an explicit JSDoc `@returns` is a stated annotation and
    // takes priority over body inference.
    if !has_ts_return {
        if let Some(jsdoc_return) =
            crate::analysis::jsdoc::extract_jsdoc_return_type_at_offset(source, name_offset)
        {
            *return_type = Some(jsdoc_return);
            return true;
        }
    }
    false
}

/// Enrich an inferred [`FunctionExpr`] `type_annotation` (built by the
/// shared per-expression lowering from a function-expression initializer) with the
/// declaration's JSDoc `@param`/`@returns`, bridging the `Arc<TypeExpr>` return
/// carrier to the shared [`enrich_params_and_return_with_jsdoc`] core.
fn enrich_function_expr_with_jsdoc(
    function: &mut Arc<FunctionExpr>,
    source: &str,
    name_offset: u32,
    has_ts_return: bool,
) -> bool {
    let function = Arc::make_mut(function);
    let mut return_type = function.return_type.as_ref().map(|rt| (**rt).clone());
    let filled = enrich_params_and_return_with_jsdoc(
        &mut function.parameters,
        &mut return_type,
        source,
        name_offset,
        has_ts_return,
    );
    function.return_type = return_type.map(Arc::new);
    filled
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SvelteRuneInitializer {
    State { allows_omitted_initial: bool },
    Derived,
    DerivedBy,
}

fn apply_svelte_rune_initializer_inference(
    stmt: &Statement<'_>,
    source: &str,
    lowered: &mut [LoweredValueDeclParts],
) {
    let variable = match stmt {
        Statement::VariableDeclaration(variable) => Some(variable.as_ref()),
        Statement::ExportDeclaration(export) => match &export.declaration {
            Declaration::VariableDeclaration(variable) => Some(variable.as_ref()),
            _ => None,
        },
        _ => None,
    };
    let Some(variable) = variable else {
        return;
    };

    for declarator in &variable.declarations {
        let BindingPattern::BindingIdentifier(identifier) = &declarator.id else {
            continue;
        };
        let Some(initializer) = declarator.init.as_ref() else {
            continue;
        };
        let Some(parts) = lowered
            .iter_mut()
            .find(|parts| parts.name == identifier.name.as_str())
        else {
            continue;
        };
        if !parts.annotation_is_authored {
            if has_authoritative_value_assertion(initializer) {
                continue;
            }
            if let Some(callback_point) = inline_svelte_derived_by_callback_point(initializer) {
                parts.type_annotation = None;
                parts.expression_source_offset = Some(callback_point);
                parts.inference_unavailable = None;
                continue;
            }
            if svelte_rune_value_argument_contains_call(initializer, source) {
                // Preserve the declaration initializer's indexed call source;
                // rune inference never re-derives its nested call as a value
                // type of its own.
                continue;
            }
        }
        let inferred = match infer_svelte_rune_initializer(initializer, source) {
            Ok(Some(inferred)) => inferred,
            Ok(None) => continue,
            Err(reason) => {
                if !parts.annotation_is_authored {
                    parts.type_annotation = None;
                    parts.inference_unavailable = Some(reason);
                }
                continue;
            }
        };
        let inferred = if matches!(
            variable.kind,
            VariableDeclarationKind::Let | VariableDeclarationKind::Var
        ) {
            shallow::widen_literal_type(inferred)
        } else {
            inferred
        };
        if !parts.annotation_is_authored {
            parts.type_annotation = Some(inferred);
            parts.expression_source_offset = None;
            parts.inference_unavailable = None;
        }
    }
}

fn svelte_rune_value_argument_contains_call(expr: &Expression<'_>, source: &str) -> bool {
    let Expression::CallExpression(call) = unwrap_expression_wrappers(expr) else {
        return false;
    };
    if classify_svelte_rune_initializer(&call.callee).is_none() {
        return false;
    }
    call.arguments
        .first()
        .and_then(|argument| argument.as_expression())
        .is_some_and(|argument| value_type_derives_from_a_call(argument, source))
}

fn inline_svelte_derived_by_callback_point(expr: &Expression<'_>) -> Option<u32> {
    let Expression::CallExpression(call) = unwrap_expression_wrappers(expr) else {
        return None;
    };
    if !matches!(
        classify_svelte_rune_initializer(&call.callee),
        Some(SvelteRuneInitializer::DerivedBy)
    ) {
        return None;
    }
    let callback = call.arguments.first()?.as_expression()?;
    matches!(
        unwrap_expression_wrappers(callback),
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
    )
    .then(|| callback.span().start)
}

fn infer_svelte_rune_initializer(
    expr: &Expression<'_>,
    source: &str,
) -> InferenceResult<Option<TypeExpr>> {
    let mut budget = InferenceState::default();
    infer_svelte_rune_initializer_with_budget(expr, source, &mut budget)
}

fn infer_svelte_rune_initializer_with_budget(
    expr: &Expression<'_>,
    source: &str,
    budget: &mut InferenceState,
) -> InferenceResult<Option<TypeExpr>> {
    let expr = unwrap_expression_wrappers(expr);
    let Expression::CallExpression(call) = expr else {
        return Ok(None);
    };
    let Some(kind) = classify_svelte_rune_initializer(&call.callee) else {
        return Ok(None);
    };

    let explicit = call
        .type_arguments
        .as_ref()
        .and_then(|arguments| arguments.params.first())
        .map(|argument| lower_ts_type(argument, source));
    if let Some(explicit) = explicit {
        return Ok(match kind {
            SvelteRuneInitializer::State {
                allows_omitted_initial: true,
            } if call.arguments.is_empty() => Some(TypeExpr::union(vec![
                explicit,
                TypeExpr::Primitive(PrimitiveName::Undefined),
            ])),
            _ => Some(explicit),
        });
    }

    let first_argument = call
        .arguments
        .first()
        .and_then(|argument| argument.as_expression());
    match kind {
        SvelteRuneInitializer::State {
            allows_omitted_initial: true,
        } if first_argument.is_none() => Ok(Some(TypeExpr::union(vec![
            TypeExpr::Primitive(PrimitiveName::Unknown),
            TypeExpr::Primitive(PrimitiveName::Undefined),
        ]))),
        SvelteRuneInitializer::State { .. } | SvelteRuneInitializer::Derived => first_argument
            .map(|argument| {
                infer_expression_type_ctx(argument, source, MemberLiteralPolicy::Widen, budget)
            })
            .transpose(),
        SvelteRuneInitializer::DerivedBy => {
            // Inline callbacks are consumed by `apply_svelte_rune_initializer_inference`
            // through their indexed FunctionReturnSource. A non-inline callback
            // remains the initializer's indexed semantic call source.
            Ok(None)
        }
    }
}

fn classify_svelte_rune_initializer(callee: &Expression<'_>) -> Option<SvelteRuneInitializer> {
    match unwrap_expression_wrappers(callee) {
        Expression::Identifier(identifier) => match identifier.name.as_str() {
            "$state" => Some(SvelteRuneInitializer::State {
                allows_omitted_initial: true,
            }),
            "$derived" => Some(SvelteRuneInitializer::Derived),
            _ => None,
        },
        Expression::StaticMemberExpression(member) => {
            let Expression::Identifier(root) = unwrap_expression_wrappers(&member.object) else {
                return None;
            };
            match (root.name.as_str(), member.property.name.as_str()) {
                ("$state", "raw") => Some(SvelteRuneInitializer::State {
                    allows_omitted_initial: true,
                }),
                ("$state", "snapshot" | "eager") => Some(SvelteRuneInitializer::State {
                    allows_omitted_initial: false,
                }),
                ("$derived", "by") => Some(SvelteRuneInitializer::DerivedBy),
                _ => None,
            }
        }
        _ => None,
    }
}

fn unwrap_expression_wrappers<'a>(mut expr: &'a Expression<'a>) -> &'a Expression<'a> {
    loop {
        expr = match expr {
            Expression::ParenthesizedExpression(parenthesized) => &parenthesized.expression,
            Expression::TSAsExpression(assertion) => &assertion.expression,
            Expression::TSSatisfiesExpression(satisfies) => &satisfies.expression,
            Expression::TSNonNullExpression(non_null) => &non_null.expression,
            _ => return expr,
        };
    }
}

pub(crate) fn has_authoritative_value_assertion(mut expr: &Expression<'_>) -> bool {
    loop {
        match expr {
            Expression::ParenthesizedExpression(parenthesized) => {
                expr = &parenthesized.expression;
            }
            Expression::TSNonNullExpression(non_null) => expr = &non_null.expression,
            Expression::TSAsExpression(assertion) => {
                return !verter_type_expr_oxc::is_const_assertion_type(&assertion.type_annotation);
            }
            _ => return false,
        }
    }
}

/// The indexed producer's existing assertion/unwrap precedence. Shallow
/// input facts use this same disposition without lowering an annotation.
enum IndexedValueDisposition<'a> {
    Asserted(&'a Expression<'a>),
    Inferred(&'a Expression<'a>),
}

fn indexed_value_disposition<'a>(expr: &'a Expression<'a>) -> IndexedValueDisposition<'a> {
    if has_authoritative_value_assertion(expr) {
        IndexedValueDisposition::Asserted(expr)
    } else {
        IndexedValueDisposition::Inferred(unwrap_expression_wrappers(expr))
    }
}

enum ValueInferenceCarrier<'a> {
    Parenthesized(&'a Expression<'a>),
    Satisfies(&'a Expression<'a>),
    Assertion {
        operand: &'a Expression<'a>,
        annotation: &'a oxc_ast::ast::TSType<'a>,
    },
    Value,
}

fn value_inference_carrier<'a>(expr: &'a Expression<'a>) -> ValueInferenceCarrier<'a> {
    match expr {
        Expression::ParenthesizedExpression(paren) => {
            ValueInferenceCarrier::Parenthesized(&paren.expression)
        }
        Expression::TSSatisfiesExpression(satisfies) => {
            ValueInferenceCarrier::Satisfies(&satisfies.expression)
        }
        Expression::TSAsExpression(assertion) => ValueInferenceCarrier::Assertion {
            operand: &assertion.expression,
            annotation: &assertion.type_annotation,
        },
        Expression::TSTypeAssertion(assertion) => ValueInferenceCarrier::Assertion {
            operand: &assertion.expression,
            annotation: &assertion.type_annotation,
        },
        _ => ValueInferenceCarrier::Value,
    }
}

fn indexed_source_type_query<'a>(
    expr: &'a Expression<'a>,
) -> Option<&'a oxc_ast::ast::IdentifierReference<'a>> {
    let (IndexedValueDisposition::Asserted(mut expr) | IndexedValueDisposition::Inferred(mut expr)) =
        indexed_value_disposition(expr);
    loop {
        expr = match value_inference_carrier(expr) {
            ValueInferenceCarrier::Parenthesized(inner)
            | ValueInferenceCarrier::Satisfies(inner) => inner,
            ValueInferenceCarrier::Assertion {
                operand,
                annotation,
            } => {
                if verter_type_expr_oxc::is_const_assertion_type(annotation) {
                    operand
                } else {
                    return verter_type_expr_oxc::whole_type_query_identifier(annotation);
                }
            }
            ValueInferenceCarrier::Value => return None,
        };
    }
}

fn indexed_call_receiver<'a>(callee: &'a Expression<'a>) -> Option<&'a Expression<'a>> {
    match unwrap_expression_wrappers(callee) {
        Expression::StaticMemberExpression(member) => Some(&member.object),
        Expression::ComputedMemberExpression(member) => Some(&member.object),
        _ => None,
    }
}

/// Content-free query facts for direct indexed call inputs. Uses the actual
/// producer's carrier policy, with no annotation lowering or additional
/// whole-function traversal.
pub(crate) fn for_each_indexed_call_source_type_query<'a>(
    call: &'a oxc_ast::ast::CallExpression<'a>,
    mut observe: impl FnMut(&'a oxc_ast::ast::IdentifierReference<'a>),
) {
    for argument in &call.arguments {
        let expression = match argument {
            oxc_ast::ast::Argument::SpreadElement(spread) => Some(&spread.argument),
            argument => argument.as_expression(),
        };
        if let Some(query) = expression.and_then(indexed_source_type_query) {
            observe(query);
        }
    }
    if let Some(query) = indexed_call_receiver(&call.callee).and_then(indexed_source_type_query) {
        observe(query);
    }
}

/// The class expression a declarator's initializer is, through
/// parentheses.
pub(crate) fn initializer_class_expression<'a>(init: &'a Expression<'a>) -> Option<&'a Class<'a>> {
    match init {
        Expression::ClassExpression(class) => Some(class),
        Expression::ParenthesizedExpression(inner) => {
            initializer_class_expression(&inner.expression)
        }
        _ => None,
    }
}

/// A variable initialized with a CLASS EXPRESSION (`const C = class { … }`)
/// holds the class's constructor: the class lowers as a class declaration
/// does, and its construct signatures return the class's instance shape
/// itself — the class declares no type, so nothing else names that instance
/// (`C` is a value only). A generic class, or one whose `extends` is an
/// expression, is left to initializer inference.
fn lower_class_expression_value(
    class: &Class<'_>,
    source: &str,
    name: &str,
    kind: ValueDeclKind,
) -> Option<LoweredValueDeclParts> {
    if class.type_parameters.is_some()
        || class
            .heritage
            .as_ref()
            .is_some_and(|heritage| heritage_expression_name(&heritage.expression).is_none())
    {
        return None;
    }
    let mut parts = LoweredStatementParts::default();
    collect_named_class(class, source, &mut parts, name.to_string());
    let instance = parts
        .type_decls
        .into_iter()
        .find(|decl| decl.name == name)?
        .body;
    let mut value = parts
        .value_decls
        .into_iter()
        .find(|decl| decl.name == name)?;
    let named_instance = TypeExpr::named(name.to_string());
    let retarget = |return_type: &mut Option<Arc<TypeExpr>>| {
        if return_type.as_deref() == Some(&named_instance) {
            *return_type = Some(Arc::new(instance.clone()));
        }
    };
    for member in value.object_shape.as_mut()?.properties.iter_mut() {
        if let ObjectMember::ConstructSignature(signature) = member {
            retarget(&mut signature.return_type);
        }
    }
    value.kind = kind;
    value.signatures = Vec::new();
    Some(value)
}

/// The value declarations one declarator makes: the binding identifier's,
/// or — for a destructuring pattern — one per element binding
/// ([`lower_destructured_variable_parts`]).
fn lower_variable_parts(
    decl: &VariableDeclarator<'_>,
    kind: VariableDeclarationKind,
    source: &str,
    namespace: Option<&str>,
) -> Vec<LoweredValueDeclParts> {
    match &decl.id {
        BindingPattern::BindingIdentifier(_) => {
            lower_identifier_variable_parts(decl, kind, source, namespace)
                .into_iter()
                .collect()
        }
        _ => lower_destructured_variable_parts(decl, kind, source, namespace),
    }
}

/// The value declarations a DESTRUCTURING declarator makes: each element
/// binding is typed as its parent's member — the checker's
/// `getTypeForBindingElement` spelled as an indexed access of the parent by
/// the element's property name or position, a default replacing the
/// member's `undefined` (`Exclude<T, undefined> | D`). The parent is the
/// declarator's annotation, else its initializer's type — an array literal
/// under an array pattern read as the tuple of its widened elements (the
/// literal's type in the pattern's tuple context); any other initializer's
/// fresh literals widen. A `let` / `var` element also widens its
/// default's fresh literal. A rest element, or a key that is not a static
/// name or literal, declares nothing here.
fn lower_destructured_variable_parts(
    decl: &VariableDeclarator<'_>,
    kind: VariableDeclarationKind,
    source: &str,
    namespace: Option<&str>,
) -> Vec<LoweredValueDeclParts> {
    let var_kind = match kind {
        VariableDeclarationKind::Const
        | VariableDeclarationKind::Using
        | VariableDeclarationKind::AwaitUsing => ValueDeclKind::Const,
        VariableDeclarationKind::Let => ValueDeclKind::Let,
        VariableDeclarationKind::Var => ValueDeclKind::Var,
    };
    let mutable = matches!(var_kind, ValueDeclKind::Let | ValueDeclKind::Var);
    let parent = match (decl.type_annotation.as_ref(), decl.init.as_ref()) {
        (Some(annotation), _) => Ok(lower_ts_type(&annotation.type_annotation, source)),
        (None, Some(init)) => match (&decl.id, init.without_parentheses()) {
            (BindingPattern::ArrayPattern(_), Expression::ArrayExpression(array))
                if array.elements.iter().all(|element| {
                    !matches!(
                        element,
                        oxc_ast::ast::ArrayExpressionElement::SpreadElement(_)
                            | oxc_ast::ast::ArrayExpressionElement::Elision(_)
                    )
                }) =>
            {
                array
                    .elements
                    .iter()
                    .filter_map(|element| element.as_expression())
                    .map(|element| {
                        infer_declaration_expression_type(
                            element,
                            source,
                            TopLevelLiteralPolicy::Preserve,
                        )
                        .map(shallow::widen_literal_type)
                        .map(|ty| TupleElement {
                            label: None,
                            ty,
                            optional: false,
                            rest: false,
                        })
                    })
                    .collect::<InferenceResult<Vec<_>>>()
                    .map(|elements| TypeExpr::Tuple {
                        elements: Arc::from(elements.into_boxed_slice()),
                        readonly: false,
                    })
            }
            (_, _) => infer_declaration_expression_type(init, source, TopLevelLiteralPolicy::Widen),
        },
        (None, None) => Ok(TypeExpr::Primitive(PrimitiveName::Any)),
    };
    let Ok(parent) = parent else {
        return Vec::new();
    };
    let mut leaves: Vec<(String, TypeExpr)> = Vec::new();
    collect_destructured_leaf_types(&decl.id, parent, source, mutable, &mut leaves);
    leaves
        .into_iter()
        .map(|(name, ty)| LoweredValueDeclParts {
            name: match namespace {
                Some(ns) => qualified_name(ns, &name),
                None => name,
            },
            kind: var_kind,
            is_unique_symbol: false,
            unique_symbol_members: Vec::new(),
            type_annotation: Some(ty),
            annotation_is_authored: false,
            inference_unavailable: None,
            expression_source_offset: None,
            signatures: Vec::new(),
            object_shape: None,
            enum_members: None,
            enum_member_names: None,
            literal_freshness: DeclaredLiteralFreshness::Regular,
            read_provenance: None,
        })
        .collect()
}

/// The type of `parent`'s member `key`: read off an authored tuple or
/// object literal type directly (an optional member with its `undefined`),
/// else the indexed access `parent[key]`.
fn destructured_member_type(parent: &TypeExpr, key: TypeExpr) -> TypeExpr {
    let direct = match (parent, &key) {
        (
            TypeExpr::Tuple { elements, .. },
            TypeExpr::Literal(verter_type_expr::LiteralValue::Number(index)),
        ) if index.fract() == 0.0 && *index >= 0.0 => {
            let index = *index as usize;
            (index < elements.len()
                && elements[..=index]
                    .iter()
                    .all(|element| !element.rest && !element.optional))
            .then(|| elements[index].ty.clone())
        }
        (
            TypeExpr::Object(object),
            TypeExpr::Literal(verter_type_expr::LiteralValue::String(name)),
        ) => object.properties.iter().find_map(|member| match member {
            ObjectMember::Property(property) if property.key.as_string() == Some(name.as_str()) => {
                Some(if property.optional {
                    TypeExpr::union(vec![
                        property.ty.clone(),
                        TypeExpr::Primitive(PrimitiveName::Undefined),
                    ])
                } else {
                    property.ty.clone()
                })
            }
            _ => None,
        }),
        _ => None,
    };
    direct.unwrap_or_else(|| TypeExpr::IndexedAccess {
        object: Arc::new(parent.clone()),
        index: Arc::new(key),
    })
}

/// `getNonUndefinedType`: a union without its `undefined` members, a
/// type that is not `undefined` itself unchanged; any other form as
/// `Exclude<T, undefined>`.
fn without_undefined(ty: TypeExpr) -> TypeExpr {
    let undefined = TypeExpr::Primitive(PrimitiveName::Undefined);
    match &ty {
        TypeExpr::Union(members) => {
            let kept: Vec<TypeExpr> = members
                .iter()
                .filter(|member| **member != undefined)
                .cloned()
                .collect();
            match kept.len() {
                0 => TypeExpr::Primitive(PrimitiveName::Never),
                1 => kept.into_iter().next().expect("one member"),
                _ => TypeExpr::union(kept),
            }
        }
        TypeExpr::Primitive(_)
        | TypeExpr::Literal(_)
        | TypeExpr::Tuple { .. }
        | TypeExpr::Array { .. }
        | TypeExpr::Object(_)
            if ty != undefined =>
        {
            ty
        }
        _ => TypeExpr::Ref {
            name: Arc::from("Exclude"),
            type_arguments: Arc::from(vec![ty, undefined].into_boxed_slice()),
        },
    }
}

/// Every element binding of `pattern` with its type over `parent`.
fn collect_destructured_leaf_types(
    pattern: &BindingPattern<'_>,
    parent: TypeExpr,
    source: &str,
    mutable: bool,
    out: &mut Vec<(String, TypeExpr)>,
) {
    let member = |parent: &TypeExpr, key: TypeExpr| destructured_member_type(parent, key);
    let element =
        |pattern: &BindingPattern<'_>, ty: TypeExpr, out: &mut Vec<(String, TypeExpr)>| {
            match pattern {
                BindingPattern::AssignmentPattern(assignment) => {
                    // A `let` / `var` element widens its default's fresh
                    // literal; a `const` element keeps it.
                    let policy = if mutable {
                        TopLevelLiteralPolicy::Widen
                    } else {
                        TopLevelLiteralPolicy::Preserve
                    };
                    let Ok(default) =
                        infer_declaration_expression_type(&assignment.right, source, policy)
                    else {
                        return;
                    };
                    let defined = without_undefined(ty);
                    collect_destructured_leaf_types(
                        &assignment.left,
                        TypeExpr::union(vec![defined, default]),
                        source,
                        mutable,
                        out,
                    );
                }
                other => collect_destructured_leaf_types(other, ty, source, mutable, out),
            }
        };
    match pattern {
        BindingPattern::BindingIdentifier(id) => out.push((id.name.to_string(), parent)),
        BindingPattern::ObjectPattern(object) => {
            for property in &object.properties {
                let key = match &property.key {
                    oxc_ast::ast::PropertyKey::StaticIdentifier(id) if !property.computed => {
                        TypeExpr::string_literal(id.name.as_str())
                    }
                    oxc_ast::ast::PropertyKey::StringLiteral(literal) => {
                        TypeExpr::string_literal(literal.value.as_str())
                    }
                    oxc_ast::ast::PropertyKey::NumericLiteral(literal) => {
                        TypeExpr::number_literal(literal.value)
                    }
                    _ => continue,
                };
                element(&property.value, member(&parent, key), out);
            }
        }
        BindingPattern::ArrayPattern(array) => {
            for (index, item) in array.elements.iter().enumerate() {
                let Some(item) = item else {
                    continue;
                };
                element(
                    item,
                    member(&parent, TypeExpr::number_literal(index as f64)),
                    out,
                );
            }
        }
        BindingPattern::AssignmentPattern(_) => {}
    }
}

fn lower_identifier_variable_parts(
    decl: &VariableDeclarator<'_>,
    kind: VariableDeclarationKind,
    source: &str,
    namespace: Option<&str>,
) -> Option<LoweredValueDeclParts> {
    let (name, name_offset) = match &decl.id {
        // A namespaced value member is added under its QUALIFIED name
        // (`NS.M`), mirroring the qualified TYPE member registration, so
        // `typeof NS.M` binds the value root. The JSDoc `@type` offset stays
        // the real declaration-site offset (used for source lookups).
        BindingPattern::BindingIdentifier(id) => {
            let name = match namespace {
                Some(ns) => qualified_name(ns, &id.name),
                None => id.name.to_string(),
            };
            (name, id.span.start)
        }
        _ => return None,
    };

    let var_kind = match kind {
        VariableDeclarationKind::Const
        | VariableDeclarationKind::Using
        | VariableDeclarationKind::AwaitUsing => ValueDeclKind::Const,
        VariableDeclarationKind::Let => ValueDeclKind::Let,
        VariableDeclarationKind::Var => ValueDeclKind::Var,
    };

    // The AUTHORED annotation alone certifies: tsc allows `unique symbol`
    // only as an annotated `declare const`/const annotation, and every
    // assertion spelling (`as unique symbol`) is a TS1335 error. The fact is
    // therefore annotation-only: an inferred or asserted initializer never
    // sets it.
    let is_unique_symbol = decl
        .type_annotation
        .as_ref()
        .is_some_and(|annotation| ts_type_is_unique_symbol(&annotation.type_annotation));

    if decl.type_annotation.is_none() {
        if let Some(class) = decl.init.as_ref().and_then(initializer_class_expression) {
            if let Some(parts) = lower_class_expression_value(class, source, &name, var_kind) {
                return Some(parts);
            }
        }
    }

    // Extract type annotation from the variable declarator
    let mut type_annotation = decl
        .type_annotation
        .as_ref()
        .map(|ta| lower_ts_type(&ta.type_annotation, source));

    // No TS annotation → a leading JSDoc `@type {T}` IS the explicit type
    // annotation (TS treats `/** @type {Foo} */ const x = ...` exactly like
    // `const x: Foo`). Lower it through the JSDoc-private OXC bridge into the
    // SAME `type_annotation` carrier a TS annotation populates, so it resolves
    // through the shared dispatch with no JSDoc-specific resolution path. The
    // JSDoc `@type` takes priority over initializer inference below, matching
    // TS's explicit-annotation precedence.
    if type_annotation.is_none() {
        type_annotation = crate::analysis::jsdoc::extract_jsdoc_type_at_offset(source, name_offset);
    }
    // Both the TS annotation and the JSDoc `@type` payload are AUTHORED
    // annotations; anything filled by initializer inference below is not.
    let annotation_is_authored = type_annotation.is_some();

    // Extract function signature from arrow functions or function expressions
    let mut function_signature = None;
    let mut object_shape = None;
    let mut inference_unavailable = None;
    let mut expression_source_offset = None;
    let mut read_provenance = None;

    if let Some(ref init) = decl.init {
        function_signature = extract_initializer_function_signature(init, source);
        match extract_initializer_object_shape(init, source, MemberLiteralPolicy::Widen) {
            Ok(shape) => {
                object_shape = shape;
                if let Some(shape) = object_shape.as_mut() {
                    mark_variable_object_flow_returns(shape, &name);
                }
            }
            Err(reason) => inference_unavailable = Some(reason),
        }

        // An arrow / function-expression VALUE documents its parameter / return
        // types the same way a `function` declaration does: a leading JSDoc
        // `@param {T} name` / `@returns {T}` IS the annotation when no TS
        // annotation is present (JSDoc-typed JS is first-class). Enrich the
        // initializer signature through the SAME lowering a TS annotation uses,
        // preserving TS precedence — a parameter that carried a TS annotation
        // keeps it, and a TS return annotation on the initializer suppresses
        // `@returns`.
        let has_ts_return = initializer_has_ts_return_annotation(init);
        if let Some(sig) = function_signature.as_mut() {
            enrich_function_signature_with_jsdoc(sig, source, name_offset, has_ts_return);
        }

        if type_annotation.is_none()
            && (value_type_derives_from_a_call(init, source)
                || contextual_object_initializer(init)
                || literal_holds_block_bodied_function(init)
                || flow_typed_member_read(init))
            && !has_authoritative_value_assertion(init)
        {
            expression_source_offset = Some(init.span().start);
            inference_unavailable = None;
        } else if type_annotation.is_none() {
            let inferred = infer_declarator_initializer_type(
                init,
                source,
                matches!(var_kind, ValueDeclKind::Let | ValueDeclKind::Var),
            );
            let mut inferred = match inferred {
                Ok((inferred, provenance)) => {
                    read_provenance = provenance;
                    inferred
                }
                Err(reason) => {
                    inference_unavailable = Some(reason);
                    TypeExpr::Primitive(PrimitiveName::Any)
                }
            };
            // The inferred `type_annotation` is the carrier query-time projection
            // consumes first (it precedes `function_signature`). When inference
            // produced a function type from a function-expression initializer,
            // enrich THAT function's params/return from the same JSDoc so the
            // projected signature is JSDoc-typed (not the un-enriched inference).
            if let TypeExpr::Function(function) = &mut inferred {
                let jsdoc_return =
                    enrich_function_expr_with_jsdoc(function, source, name_offset, has_ts_return);
                // A body-derived initializer arrow / function expression is
                // served by the whole-function producer at its Initializer
                // position; an authored TS annotation or a JSDoc `@returns`
                // recovery is a DECLARED carrier and never marks.
                if !has_ts_return && !jsdoc_return {
                    Arc::make_mut(function).flow_return =
                        Some(Box::new(FlowFunctionReturnIdentity {
                            anchor: AuthoredAnchor {
                                canonical_id: verter_type_expr::OwnedStr::from(""),
                                owner: TopLevelOwnerId::ordinary_file(),
                                symbol: verter_type_expr::OwnedStr::from(name.as_str()),
                                space: LocatorSymbolSpace::Value,
                            },
                            function_part: FunctionPartIdentity::Initializer,
                            overload_ordinal: 0,
                        }));
                }
            }
            if inference_unavailable.is_none()
                && !matches!(inferred, TypeExpr::Primitive(PrimitiveName::Any))
            {
                mark_object_annotation_flow_returns(&mut inferred, &name);
                type_annotation = Some(inferred);
            }
        }
    }

    // A declaration with neither an annotation nor an initializer declares
    // the implicit `any` (the checker's TS7005 under `noImplicitAny`).
    if type_annotation.is_none() && decl.init.is_none() {
        type_annotation = Some(TypeExpr::Primitive(PrimitiveName::Any));
    }

    // A `const` without an annotation declares the fresh literal type of
    // its initializer; every other declaration declares a regular type.
    // The positions are the inferred annotation's.
    let read_provenance =
        read_provenance.filter(|_| !annotation_is_authored && type_annotation.is_some());
    let literal_freshness = match (&decl.init, var_kind, annotation_is_authored) {
        (Some(init), _, false) if expr_is_widening_nullish(init) => {
            DeclaredLiteralFreshness::WideningNullish
        }
        (Some(init), ValueDeclKind::Const, false) => initializer_literal_freshness(init),
        _ => DeclaredLiteralFreshness::Regular,
    };

    Some(LoweredValueDeclParts {
        name,
        kind: var_kind,
        is_unique_symbol,
        // INLINE annotation members only: a value's own object-literal
        // annotation is its own member type. A member reached through a named
        // type reference is certified at consumption (see the NOTE at
        // [`build_eval_env_with_owners`]) and anchors on the type declaration.
        unique_symbol_members: decl
            .type_annotation
            .as_ref()
            .map(|ta| unique_symbol_members_of_ts_type(&ta.type_annotation))
            .unwrap_or_default(),
        type_annotation,
        annotation_is_authored,
        inference_unavailable: if annotation_is_authored {
            None
        } else {
            inference_unavailable
        },
        expression_source_offset: if annotation_is_authored {
            None
        } else {
            expression_source_offset
        },
        signatures: function_signature.into_iter().collect(),
        object_shape,
        enum_members: None,
        enum_member_names: None,
        literal_freshness,
        read_provenance,
    })
}

/// The freshness of the literal type a `const` initializer declares (see
/// [`DeclaredLiteralFreshness`]). A literal — a signed number, a bigint, a
/// substitution-free template — is fresh, seen through the wrappers that
/// keep freshness (parentheses, `satisfies`, a non-null assertion); a
/// conditional is fresh when both of its branches are; a read of another
/// value follows that value; an assertion and every other form are regular.
/// The declared type of a class property written with neither a type nor
/// an initializer (the checker's `getWidenedTypeForVariableLikeDeclaration`).
/// The implicit `any`, except where the checker reads the property's type
/// off control flow under `noImplicitAny`: an instance property the
/// constructor assigns (`getFlowTypeInConstructor`) and a static property
/// of a class with a static block (`getFlowTypeInStaticBlocks`). That flow
/// type is not modelled here, so the property is the unrepresented
/// authored type there, never a guessed one. An ambient (`declare`)
/// property is the implicit `any`. An `accessor` field is a property
/// declaration to the checker, typed the same way.
fn implicit_property_type(
    class: &Class<'_>,
    key: &PropertyKey<'_>,
    is_static: bool,
    declare: bool,
    span: oxc_span::Span,
    source: &str,
) -> TypeExpr {
    let flow_typed = !declare
        && if is_static {
            class
                .body
                .body
                .iter()
                .any(|element| matches!(element, ClassElement::StaticBlock(_)))
        } else {
            static_property_key_name(key).is_some_and(|name| {
                class.body.body.iter().any(|element| match element {
                    ClassElement::MethodDefinition(method)
                        if method.kind == MethodDefinitionKind::Constructor =>
                    {
                        method.value.body.as_ref().is_some_and(|body| {
                            constructor_assigns_this_member(body, &name, source)
                        })
                    }
                    _ => false,
                })
            })
        };
    if flow_typed {
        TypeExpr::Unknown(verter_type_expr::UnknownValue::unsupported_syntax(
            &source[span.start as usize..span.end as usize],
        ))
    } else {
        TypeExpr::Primitive(PrimitiveName::Any)
    }
}

/// Whether a constructor body assigns `this.<name>` in its own control
/// flow: an assignment inside a nested function, arrow or class is not on
/// the constructor's flow.
fn constructor_assigns_this_member(
    body: &oxc_ast::ast::FunctionBody<'_>,
    name: &str,
    source: &str,
) -> bool {
    struct Assigns<'n> {
        name: &'n str,
        found: bool,
    }
    impl<'a> Visit<'a> for Assigns<'_> {
        fn visit_assignment_expression(&mut self, it: &oxc_ast::ast::AssignmentExpression<'a>) {
            if let oxc_ast::ast::AssignmentTarget::StaticMemberExpression(member) = &it.left {
                if matches!(member.object, Expression::ThisExpression(_))
                    && member.property.name.as_str() == self.name
                {
                    self.found = true;
                }
            }
            oxc_ast_visit::walk::walk_assignment_expression(self, it);
        }
        fn visit_function(
            &mut self,
            _: &oxc_ast::ast::Function<'a>,
            _: oxc_syntax::scope::ScopeFlags,
        ) {
        }
        fn visit_arrow_function_expression(
            &mut self,
            _: &oxc_ast::ast::ArrowFunctionExpression<'a>,
        ) {
        }
        fn visit_class(&mut self, _: &Class<'a>) {}
    }
    let mut assigns = Assigns { name, found: false };
    verter_parser::oxc_parse::with_span_stack(source, body.span, || {
        assigns.visit_function_body(body)
    });
    assigns.found
}

fn initializer_literal_freshness(init: &Expression<'_>) -> DeclaredLiteralFreshness {
    match init {
        Expression::ParenthesizedExpression(paren) => {
            initializer_literal_freshness(&paren.expression)
        }
        Expression::TSSatisfiesExpression(satisfies) => {
            initializer_literal_freshness(&satisfies.expression)
        }
        Expression::TSNonNullExpression(non_null) => {
            initializer_literal_freshness(&non_null.expression)
        }
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::BigIntLiteral(_) => DeclaredLiteralFreshness::Widening,
        Expression::TemplateLiteral(template) if template.expressions.is_empty() => {
            DeclaredLiteralFreshness::Widening
        }
        Expression::UnaryExpression(unary) if signed_literal(unary) => {
            DeclaredLiteralFreshness::Widening
        }
        Expression::ConditionalExpression(conditional) => {
            match (
                initializer_literal_freshness(&conditional.consequent),
                initializer_literal_freshness(&conditional.alternate),
            ) {
                (DeclaredLiteralFreshness::Widening, DeclaredLiteralFreshness::Widening) => {
                    DeclaredLiteralFreshness::Widening
                }
                _ => DeclaredLiteralFreshness::Regular,
            }
        }
        Expression::Identifier(identifier) => {
            DeclaredLiteralFreshness::Follows(Arc::from([identifier.name.to_string()]))
        }
        Expression::StaticMemberExpression(_) => {
            let mut path = Vec::new();
            let mut cursor = init;
            loop {
                match cursor {
                    Expression::StaticMemberExpression(member) => {
                        path.push(member.property.name.to_string());
                        cursor = &member.object;
                    }
                    Expression::Identifier(identifier) => {
                        path.push(identifier.name.to_string());
                        break;
                    }
                    _ => return DeclaredLiteralFreshness::Regular,
                }
            }
            path.reverse();
            DeclaredLiteralFreshness::Follows(Arc::from(path.into_boxed_slice()))
        }
        _ => DeclaredLiteralFreshness::Regular,
    }
}

fn lower_default_expression_parts(expr: &Expression<'_>, source: &str) -> LoweredValueDeclParts {
    let function_signature = extract_initializer_function_signature(expr, source);
    let mut inference_unavailable = None;
    let mut object_shape =
        match extract_initializer_object_shape(expr, source, MemberLiteralPolicy::Widen) {
            Ok(shape) => shape,
            Err(reason) => {
                inference_unavailable = Some(reason);
                None
            }
        };
    // `export default { … }` object methods are served member positions of
    // the `default` declaration — mark their body-derived returns exactly
    // like a variable-declarator object literal's.
    if let Some(shape) = object_shape.as_mut() {
        mark_variable_object_flow_returns(shape, "default");
    }
    let mut type_annotation = match lower_value_expression(expr, source, MemberLiteralPolicy::Widen)
    {
        Ok(annotation) => Some(annotation),
        Err(reason) => {
            inference_unavailable = Some(reason);
            None
        }
    };
    if let Some(annotation) = type_annotation.as_mut() {
        mark_object_annotation_flow_returns(annotation, "default");
    }

    LoweredValueDeclParts {
        unique_symbol_members: Vec::new(),
        name: "default".to_string(),
        kind: ValueDeclKind::Const,
        is_unique_symbol: false,
        type_annotation,
        // The default-export expression's type is INFERRED from the exported
        // value (there is no authored annotation position on an
        // `export default <expr>`).
        annotation_is_authored: false,
        inference_unavailable,
        expression_source_offset: None,
        signatures: function_signature.into_iter().collect(),
        object_shape,
        enum_members: None,
        enum_member_names: None,
        literal_freshness: DeclaredLiteralFreshness::Regular,
        read_provenance: None,
    }
}

fn extract_initializer_function_signature(
    expr: &Expression<'_>,
    source: &str,
) -> Option<LoweredSignatureParts> {
    match unwrap_expression_wrappers(expr) {
        Expression::ArrowFunctionExpression(arrow) => Some(extract_arrow_signature(arrow, source)),
        Expression::FunctionExpression(func) => Some(extract_function_signature(func, source)),
        _ => None,
    }
}

/// Whether an arrow / function-expression initializer carries an explicit TS
/// return annotation (`(x) => T` / `function (): T`). Mirrors the unwrap chain
/// of [`extract_initializer_function_signature`] so a wrapped initializer
/// (`as` / `satisfies` / parenthesized) is seen through. Used to suppress a
/// JSDoc `@returns` when the value already states a TS return type.
fn initializer_has_ts_return_annotation(expr: &Expression<'_>) -> bool {
    match expr {
        Expression::ArrowFunctionExpression(arrow) => arrow.return_type.is_some(),
        Expression::FunctionExpression(func) => func.return_type.is_some(),
        Expression::TSAsExpression(ts_as) => {
            initializer_has_ts_return_annotation(&ts_as.expression)
        }
        Expression::TSSatisfiesExpression(sat) => {
            initializer_has_ts_return_annotation(&sat.expression)
        }
        Expression::ParenthesizedExpression(paren) => {
            initializer_has_ts_return_annotation(&paren.expression)
        }
        _ => false,
    }
}

fn extract_initializer_object_shape(
    expr: &Expression<'_>,
    source: &str,
    policy: MemberLiteralPolicy,
) -> InferenceResult<Option<ObjectExpr>> {
    let mut budget = InferenceState::default();
    extract_initializer_object_shape_with_budget(expr, source, policy, &mut budget)
}

/// The object literal an initializer is, through parentheses, `as` and
/// `satisfies`, extracted under the policy they establish: `… as const`
/// is a const context (properties keep literals and become `readonly`);
/// `satisfies` preserves members without widening, unless an enclosing
/// `as const` already pinned the readonly context. `None` for any other
/// initializer.
fn extract_initializer_object_shape_with_budget(
    mut expr: &Expression<'_>,
    source: &str,
    mut policy: MemberLiteralPolicy,
    budget: &mut InferenceState,
) -> InferenceResult<Option<ObjectExpr>> {
    loop {
        match expr {
            Expression::ObjectExpression(object) => {
                let frame = shallow::ObjectFrame::new(object, policy, false);
                return shallow::run(shallow::Task::Object(frame), source, budget, None)
                    .map(|value| Some(value.into_object()));
            }
            Expression::TSAsExpression(ts_as) => {
                if is_const_assertion_type_expr(&lower_ts_type(&ts_as.type_annotation, source)) {
                    policy = policy.const_asserted();
                }
                expr = &ts_as.expression;
            }
            Expression::TSSatisfiesExpression(sat) => {
                policy = if policy.is_const() {
                    MemberLiteralPolicy::ConstAssert { contextual: true }
                } else {
                    MemberLiteralPolicy::Preserve
                };
                expr = &sat.expression;
            }
            Expression::ParenthesizedExpression(paren) => expr = &paren.expression,
            _ => return Ok(None),
        }
    }
}

// ---------------------------------------------------------------------------
// Extraction helpers
// ---------------------------------------------------------------------------

fn extract_function_signature(func: &Function<'_>, source: &str) -> LoweredSignatureParts {
    let mut budget = InferenceState::default();
    match extract_function_signature_with_budget(func, source, &mut budget) {
        Ok(signature) => signature,
        Err(_reason) => unavailable_function_signature(
            &func.params,
            func.this_param.as_deref(),
            source,
            func.return_type.is_some(),
            func.body.is_some(),
            func.type_parameters
                .as_ref()
                .map(|parameters| lower_type_param_decls(parameters, source))
                .unwrap_or_default(),
        ),
    }
}

/// A function's signature (see [`shallow::FunctionFrame`]).
fn extract_function_signature_with_budget(
    func: &Function<'_>,
    source: &str,
    budget: &mut InferenceState,
) -> InferenceResult<LoweredSignatureParts> {
    let frame = shallow::FunctionFrame::new(func);
    shallow::run(shallow::Task::Function(frame), source, budget, None)
        .map(shallow::Value::into_signature)
}

fn extract_arrow_signature(
    arrow: &ArrowFunctionExpression<'_>,
    source: &str,
) -> LoweredSignatureParts {
    let mut budget = InferenceState::default();
    match extract_arrow_signature_with_budget(arrow, source, &mut budget) {
        Ok(signature) => signature,
        Err(_reason) => unavailable_function_signature(
            &arrow.params,
            None,
            source,
            arrow.return_type.is_some(),
            true,
            arrow
                .type_parameters
                .as_ref()
                .map(|parameters| lower_type_param_decls(parameters, source))
                .unwrap_or_default(),
        ),
    }
}

/// An arrow's signature (see [`shallow::ArrowFrame`]).
fn extract_arrow_signature_with_budget(
    arrow: &ArrowFunctionExpression<'_>,
    source: &str,
    budget: &mut InferenceState,
) -> InferenceResult<LoweredSignatureParts> {
    let frame = shallow::ArrowFrame::new(arrow, false);
    shallow::run(shallow::Task::Arrow(frame), source, budget, None)
        .map(shallow::Value::into_signature)
}

fn unavailable_function_signature(
    params: &FormalParameters<'_>,
    this_param: Option<&TSThisParameter<'_>>,
    source: &str,
    has_authored_return: bool,
    has_implementation_body: bool,
    type_parameters: Vec<TypeParam>,
) -> LoweredSignatureParts {
    LoweredSignatureParts {
        parameters: lower_function_params_without_initializer_inference(params, this_param, source),
        return_type: None,
        predicate: None,
        type_parameters,
        has_implementation_body,
        has_authored_return,
        jsdoc_return: false,
        origin: LoweredSignatureOrigin::DeclBody,
    }
}

use crate::analysis::function_program::static_property_key_name;

/// Infer a simple type from an expression literal.
/// How fresh literal content inside an expression is treated during value
/// inference. The four states are the only literal-widening contexts:
///
/// - [`Widen`](MemberLiteralPolicy::Widen): a plain object literal — a fresh
///   literal member widens to its primitive (`{ count: 0 }` → `{ count: number }`);
///   an array literal is its element-union array.
/// - [`Preserve`](MemberLiteralPolicy::Preserve): a `satisfies`-constrained
///   object — members keep their literal types and are NOT `readonly`; an
///   array literal is its element-union array. A `satisfies` object
///   declarator's declared type is not this syntactic shape but its
///   evaluated initializer ([`contextual_object_initializer`]), whose
///   contextual type decides which member literals widen.
/// - [`ConstAssert`](MemberLiteralPolicy::ConstAssert): an `as const` object —
///   members keep their literals AND are `readonly`; an array literal is a
///   `readonly` tuple of its element types. `contextual` records whether the
///   asserted expression has a contextual type (a call argument, a
///   `satisfies` operand or a member of either), which alone keeps the lone
///   literal a member arrow returns (`{ f: () => "s" } as const` is
///   `{ readonly f: () => string }`, `obj({ f: () => "s" } as const)` keeps
///   `() => "s"`).
/// - [`Argument`](MemberLiteralPolicy::Argument): a call-argument position —
///   the fresh AUTHORED form. Members keep their literals and are NOT
///   `readonly`; an array literal is a mutable tuple of its element types.
///   Widening happens later, at the inference deposit, under the inferring
///   parameter's own const policy.
///
/// A per-property `as const` (`{ tag: "x" as const }`) overrides the enclosing
/// policy to `ConstAssert` for that one member.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MemberLiteralPolicy {
    Widen,
    Preserve,
    ConstAssert { contextual: bool },
    Argument,
}

impl MemberLiteralPolicy {
    /// Whether an array literal lowered under this policy keeps its
    /// element-wise TUPLE structure (and, for `as const`, its `readonly`).
    fn array_literal_is_tuple(self) -> Option<bool> {
        match self {
            MemberLiteralPolicy::ConstAssert { .. } => Some(true),
            MemberLiteralPolicy::Argument => Some(false),
            MemberLiteralPolicy::Widen | MemberLiteralPolicy::Preserve => None,
        }
    }

    /// Whether this is a const context (`as const`).
    fn is_const(self) -> bool {
        matches!(self, MemberLiteralPolicy::ConstAssert { .. })
    }

    /// Whether an expression lowered under this policy has a contextual
    /// type: a call argument, a `satisfies` operand, or a member of either.
    fn is_contextual(self) -> bool {
        match self {
            MemberLiteralPolicy::Widen => false,
            MemberLiteralPolicy::Preserve | MemberLiteralPolicy::Argument => true,
            MemberLiteralPolicy::ConstAssert { contextual } => contextual,
        }
    }

    /// The policy an `as const` written under this policy gives its
    /// operand: a const context, contextually typed as the assertion is.
    fn const_asserted(self) -> Self {
        MemberLiteralPolicy::ConstAssert {
            contextual: self.is_contextual(),
        }
    }
}

type InferenceResult<T> = Result<T, InferenceUnavailableReason>;

/// The state one value inference carries across the expressions it visits.
/// The inference runs from explicit stacks, so nesting costs it no native
/// level, and a finite expression is always inferred whole: there is no
/// work cap.
#[derive(Debug)]
struct InferenceState {
    used_unmodeled_fallback: bool,
    /// How a bare nullish value nested in an object- or array-literal
    /// position is typed for this whole inference (see
    /// [`NestedNullishLiterals`]).
    nested_nullish: NestedNullishLiterals,
    /// Whether every position this inference closes — an object member,
    /// an array element, an arrow's expression body — is a mutable
    /// location that widens the fresh literals it holds: the initializer
    /// of a `let` / `var` declaration.
    widen_fresh_positions: bool,
    /// Whether a position this inference closes in a mutable location
    /// leaves the widening of what it reads to the bindings' resolution:
    /// the type of a variable declaration's initializer, whose
    /// [`verter_type_expr::DeclaredReadProvenance`] its `typeof` reads.
    defer_read_widening: bool,
}

impl Default for InferenceState {
    fn default() -> Self {
        Self {
            used_unmodeled_fallback: false,
            nested_nullish: NestedNullishLiterals::Keep,
            widen_fresh_positions: false,
            defer_read_widening: false,
        }
    }
}

/// How a bare `null` / `undefined` / `void` value NESTED in an object
/// member or an array element is typed — the program's `strictNullChecks`.
///
/// With `strictNullChecks` off such a value has the checker's WIDENING
/// nullable type, and widening the enclosing literal's type (every
/// position a flow evaluation publishes: a return, a yield, a variable's
/// declared type, an inference candidate) turns it into `any`: `{ a: null
/// }` is `{ a: any }`, `[null]` is `any[]`. An array's element union never
/// keeps a nullable element beside another element (`[null, 1]` is
/// `number[]`). A standalone top-level value is not a nested position and
/// is never affected: its widening depends on the enclosing join, which
/// only the consumer knows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NestedNullishLiterals {
    /// `strictNullChecks` on: the value is `null` / `undefined`.
    Keep,
    /// `strictNullChecks` off: the value widens to `any`, and an element
    /// union drops it beside any other element.
    WidenToAny,
}

/// Whether a `typeof` operand is only read: a name, `this`, a literal, or a
/// member read of one by a name or a literal key, seen through
/// parentheses. Any other operand may write or call, and the flow that
/// evaluates it owns its value.
fn typeof_operand_only_reads(expression: &Expression<'_>) -> bool {
    let mut current = expression;
    loop {
        match current {
            Expression::ParenthesizedExpression(parenthesized) => {
                current = &parenthesized.expression;
            }
            Expression::StaticMemberExpression(member) => current = &member.object,
            Expression::ComputedMemberExpression(member)
                if matches!(
                    member.expression,
                    Expression::StringLiteral(_) | Expression::NumericLiteral(_)
                ) =>
            {
                current = &member.object;
            }
            Expression::Identifier(_)
            | Expression::ThisExpression(_)
            | Expression::StringLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::BigIntLiteral(_) => return true,
            _ => return false,
        }
    }
}

/// Whether a value expression is a bare `null` / `undefined` / `void`
/// value, seen through parentheses and `satisfies` — the checker's
/// WIDENING nullable type. A conditional is one when both arms are. A type
/// assertion (`null as null`) and a read of a declared `null` binding are
/// not: their nullable type is the regular one.
#[must_use]
pub fn expr_is_widening_nullish(expression: &Expression<'_>) -> bool {
    match expression {
        Expression::ParenthesizedExpression(parenthesized) => {
            expr_is_widening_nullish(&parenthesized.expression)
        }
        Expression::TSSatisfiesExpression(satisfies) => {
            expr_is_widening_nullish(&satisfies.expression)
        }
        Expression::ConditionalExpression(conditional) => {
            expr_is_widening_nullish(&conditional.consequent)
                && expr_is_widening_nullish(&conditional.alternate)
        }
        Expression::NullLiteral(_) => true,
        Expression::Identifier(identifier) => identifier.name.as_str() == "undefined",
        Expression::UnaryExpression(unary) => unary.operator == UnaryOperator::Void,
        _ => false,
    }
}

/// How the TOP-LEVEL fresh literal of a declaration-position expression is
/// treated. This axis governs ONLY the standalone literal at the
/// expression's own top level.
///
/// STRUCTURAL widening — an array literal's element type, an object
/// literal's member types — is a PRODUCER rule and is deliberately NOT on
/// this axis: it applies unconditionally, in every position. It has to.
/// The decision is not aggregate-dependent (`if (c) return [1]; return
/// [0]` is `number[]` with TWO arms, exactly as `return [1]` is with one),
/// and the interned structural node carries no freshness bit, so no later
/// consumer could reconstruct whether an element came from `[1]`
/// (widening) or `[1 as const]` (pinned).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TopLevelLiteralPolicy {
    /// Keep a standalone top-level literal PINNED. Used by `const`
    /// initializers, arrow expression bodies, and RETURN arguments — the
    /// return JOIN owns the aggregate widening decision, because it is a
    /// property of the deduplicated contributor set (`if (c) return 1;
    /// return 0` is `0 | 1`; `if (c) return 1; return 1` is `number`)
    /// that no per-expression producer can compute.
    Preserve,
    /// Widen a fresh standalone top-level literal to its primitive. Used
    /// by unannotated `let` / `var` initializers.
    Widen,
}

/// The shallow pass's carrier for a CALL's VALUE — `ReturnType<callee>`.
///
/// Minted here and nowhere else, so the shape has ONE producer and one
/// name; [`embeds_call_return_carrier`] is the matching reader.
fn call_return_carrier(callee: TypeExpr) -> TypeExpr {
    TypeExpr::Ref {
        name: Arc::from(CALL_RETURN_CARRIER),
        type_arguments: Arc::from(vec![callee]),
    }
}

/// The name [`call_return_carrier`] mints. Private: the identity of this
/// pass's own carrier is not a string other modules may spell.
const CALL_RETURN_CARRIER: &str = "ReturnType";

/// Whether `ty` EMBEDS a call-return carrier this pass minted.
///
/// The shallow pass has no frame and no resolver: when it meets a CALL it
/// answers with an UNREDUCED `ReturnType<callee>` carrier. That carrier is
/// an honest answer for a declaration initializer, which is re-resolved
/// through the shared engine later — and a WRONG one for any consumer that
/// publishes the leaf answer as a value, because nothing has instantiated
/// the callee's own type-parameter clause and nothing has consulted the
/// callee's overload group. The demand-sliced flow content asks here so a
/// call reached through a COMPOSITE expression (a ternary arm, an array
/// element, a member base) fails closed instead of publishing the callee's
/// binders warm.
///
/// The read is the shared exhaustive `referenced_names` walk, not a
/// hand-rolled traversal: a partial walk is exactly how one carrier
/// position gets missed. A userland `ReturnType` alias reads as a hit; the
/// consequence is a conservative fail-close, never a wrong answer.
#[must_use]
pub fn embeds_call_return_carrier(ty: &TypeExpr) -> bool {
    verter_type_expr::referenced_names(ty)
        .type_names
        .iter()
        .any(|reference| !reference.qualified && reference.head == CALL_RETURN_CARRIER)
}

/// Infer the type of a CALL-ARGUMENT expression with a FRESH inference
/// budget: the authored form, preserved. Standalone and member literals keep
/// their literal types and an array literal keeps its positional tuple
/// structure, without the `readonly` an `as const` adds. Widening is not a
/// property of the argument position — it happens at the inference deposit,
/// under the inferring parameter's own const policy — so applicability can
/// relate the argument's actual type.
pub fn infer_call_argument_expression_type(
    expr: &Expression<'_>,
    source: &str,
) -> InferenceResult<TypeExpr> {
    let mut budget = InferenceState::default();
    infer_expression_type_ctx(expr, source, MemberLiteralPolicy::Argument, &mut budget)
}

/// Infer the type of a declaration-position expression with a FRESH
/// inference budget — the ONE shared shallow-pass per-expression lowering
/// entry. Also the expression lowering the demand-sliced flow content
/// reuses for its selected leaf positions. See
/// [`TopLevelLiteralPolicy`] for the one axis this entry takes, and for
/// why structural widening is not on it.
pub fn infer_declaration_expression_type(
    expr: &Expression<'_>,
    source: &str,
    policy: TopLevelLiteralPolicy,
) -> InferenceResult<TypeExpr> {
    let mut budget = InferenceState::default();
    infer_declaration_expression_type_with_budget(expr, source, policy, &mut budget)
}

/// The type of a variable declaration's initializer, and the positions it
/// closes in a mutable location whose widening waits on the bindings they
/// read. A `let` / `var` initializer (`mutable`) widens every fresh
/// literal it writes where its position closes — the top level, an object
/// member, an array element, an arrow's expression body — while an
/// asserted or const-context literal keeps its type (`let x = { v: "a" as
/// "a", w: "b" }` is `{ v: "a"; w: string }`); a `const` initializer
/// keeps its top level as written.
fn infer_declarator_initializer_type(
    expr: &Expression<'_>,
    source: &str,
    mutable: bool,
) -> InferenceResult<(
    TypeExpr,
    Option<Arc<verter_type_expr::DeclaredReadProvenance>>,
)> {
    let mut budget = InferenceState {
        widen_fresh_positions: mutable,
        defer_read_widening: true,
        ..InferenceState::default()
    };
    let policy = if mutable {
        TopLevelLiteralPolicy::Widen
    } else {
        TopLevelLiteralPolicy::Preserve
    };
    let (ty, positions) = shallow::run(
        shallow::Task::Declaration(expr, policy),
        source,
        &mut budget,
        None,
    )?
    .into_typed()
    .into_declared();
    Ok((
        ty,
        (!positions.is_empty()).then(|| {
            Arc::new(verter_type_expr::DeclaredReadProvenance {
                positions: Arc::from(positions.into_boxed_slice()),
            })
        }),
    ))
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpressionInferenceCompleteness {
    Complete,
    Unmodeled,
}

pub struct DeclarationExpressionInference {
    pub ty: TypeExpr,
    pub completeness: ExpressionInferenceCompleteness,
}

pub fn infer_declaration_expression_type_with_completeness(
    expr: &Expression<'_>,
    source: &str,
    policy: TopLevelLiteralPolicy,
) -> Result<DeclarationExpressionInference, InferenceUnavailableReason> {
    infer_declaration_expression_type_with_nested_nullish(
        expr,
        source,
        policy,
        NestedNullishLiterals::Keep,
    )
}

/// [`infer_declaration_expression_type_with_completeness`] with the
/// program's typing of nested bare nullish values
/// ([`NestedNullishLiterals`]).
pub fn infer_declaration_expression_type_with_nested_nullish(
    expr: &Expression<'_>,
    source: &str,
    policy: TopLevelLiteralPolicy,
    nested_nullish: NestedNullishLiterals,
) -> Result<DeclarationExpressionInference, InferenceUnavailableReason> {
    let mut budget = InferenceState {
        nested_nullish,
        ..InferenceState::default()
    };
    let ty = infer_declaration_expression_type_with_budget(expr, source, policy, &mut budget)?;
    Ok(DeclarationExpressionInference {
        ty,
        completeness: if budget.used_unmodeled_fallback {
            ExpressionInferenceCompleteness::Unmodeled
        } else {
            ExpressionInferenceCompleteness::Complete
        },
    })
}

/// A declaration-position expression under its top-level literal `policy`
/// (see [`shallow`]): a const assertion pins its whole operand, a type
/// assertion's type is not a fresh literal, each branch of a conditional is
/// a top level under the same policy, and an array literal's elements
/// always widen — structural widening is a producer rule, independent of
/// the caller's top-level policy.
fn infer_declaration_expression_type_with_budget(
    expr: &Expression<'_>,
    source: &str,
    policy: TopLevelLiteralPolicy,
    budget: &mut InferenceState,
) -> InferenceResult<TypeExpr> {
    shallow::run(
        shallow::Task::Declaration(expr, policy),
        source,
        budget,
        None,
    )
    .map(shallow::Value::into_type)
}

/// Whether an expression is a `… as const` assertion (seen through a
/// parenthesised wrapper). Drives object-literal property widening: an
/// `as const`-asserted property keeps its literal type and is `readonly`; a
/// bare-literal property widens to its primitive.
pub fn expr_is_const_asserted(expr: &Expression<'_>, source: &str) -> bool {
    let mut expr = expr;
    loop {
        match expr {
            Expression::TSAsExpression(ts_as) => {
                return is_const_assertion_type_expr(&lower_ts_type(
                    &ts_as.type_annotation,
                    source,
                ));
            }
            Expression::ParenthesizedExpression(paren) => expr = &paren.expression,
            _ => return false,
        }
    }
}

/// Widen a TOP-LEVEL fresh literal (`"x"` / `1` / `true` / `1n`) to its
/// primitive — the TS object-literal property widening rule applied to one
/// member-value position. Objects / arrays / refs pass through unchanged
/// (their own members were already widened recursively at their own
/// inference level), so an `as const` member nested inside a widened object
/// is never re-widened.
pub fn widen_shallow_literal(ty: TypeExpr) -> TypeExpr {
    match ty {
        TypeExpr::Literal(verter_type_expr::LiteralValue::String(_)) => {
            TypeExpr::Primitive(PrimitiveName::String)
        }
        TypeExpr::Literal(verter_type_expr::LiteralValue::Number(_)) => {
            TypeExpr::Primitive(PrimitiveName::Number)
        }
        TypeExpr::Literal(verter_type_expr::LiteralValue::Boolean(_)) => {
            TypeExpr::Primitive(PrimitiveName::Boolean)
        }
        TypeExpr::Literal(verter_type_expr::LiteralValue::BigInt(_)) => {
            TypeExpr::Primitive(PrimitiveName::BigInt)
        }
        other => other,
    }
}

/// Infer the type of a value expression. `policy` governs how fresh
/// object-literal MEMBER values are treated (see [`MemberLiteralPolicy`]):
/// a plain object literal widens its members, a `satisfies`-constrained one
/// preserves them, an `as const` one preserves + marks them `readonly`.
/// Standalone literals never widen (a `const x = 0` is `0`); only
/// OBJECT-PROPERTY positions are affected.
fn infer_expression_type_ctx(
    expr: &Expression<'_>,
    source: &str,
    policy: MemberLiteralPolicy,
    budget: &mut InferenceState,
) -> InferenceResult<TypeExpr> {
    shallow::run(shallow::Task::Value(expr, policy), source, budget, None)
        .map(shallow::Value::into_type)
}

/// [`infer_expression_type_ctx`], reporting to `read_root` the whole
/// identifier read or authored type query the value is, through its
/// parentheses, `satisfies` and assertions.
fn infer_expression_type_ctx_with_read_root(
    expr: &Expression<'_>,
    source: &str,
    policy: MemberLiteralPolicy,
    budget: &mut InferenceState,
    read_root: Option<&mut IndexedValueReadRoot>,
) -> InferenceResult<TypeExpr> {
    shallow::run(
        shallow::Task::RootValue(expr, policy),
        source,
        budget,
        read_root,
    )
    .map(shallow::Value::into_type)
}

/// Whether a binary operator is a comparison — the operators whose result
/// the checker types `boolean` whatever the operands: equality (strict and
/// loose), relational, `instanceof` and `in`.
fn binary_operator_is_comparison(operator: BinaryOperator) -> bool {
    matches!(
        operator,
        BinaryOperator::Equality
            | BinaryOperator::Inequality
            | BinaryOperator::StrictEquality
            | BinaryOperator::StrictInequality
            | BinaryOperator::LessThan
            | BinaryOperator::LessEqualThan
            | BinaryOperator::GreaterThan
            | BinaryOperator::GreaterEqualThan
            | BinaryOperator::Instanceof
            | BinaryOperator::In
    )
}

/// `boolean` when every operand is exactly `boolean`; otherwise the
/// unmodeled fallback.
fn boolean_or_unmodeled(operands: &[TypeExpr], budget: &mut InferenceState) -> TypeExpr {
    if operands
        .iter()
        .all(|operand| matches!(operand, TypeExpr::Primitive(PrimitiveName::Boolean)))
    {
        TypeExpr::Primitive(PrimitiveName::Boolean)
    } else {
        budget.used_unmodeled_fallback = true;
        TypeExpr::Primitive(PrimitiveName::Any)
    }
}

/// Collect a dotted member path from a static member expression chain.
/// `a.b.c` → `["a", "b", "c"]` (in order). Non-identifier roots abort (clear path).
fn collect_static_member_path(
    member: &oxc_ast::ast::StaticMemberExpression<'_>,
    path: &mut Vec<String>,
) {
    let mut properties = Vec::new();
    let mut current = member;
    loop {
        properties.push(current.property.name.as_str().to_string());
        match &current.object {
            Expression::Identifier(identifier) => {
                path.push(identifier.name.as_str().to_string());
                break;
            }
            Expression::StaticMemberExpression(parent) => current = parent,
            _ => {
                path.clear();
                return;
            }
        }
    }
    properties.reverse();
    path.extend(properties);
}

fn collect_array_element_types_from_type(ty: &TypeExpr) -> Option<Vec<TypeExpr>> {
    match ty {
        TypeExpr::Array { element, .. } => {
            let mut members = Vec::new();
            append_union_members(&mut members, element.as_ref().clone());
            Some(members)
        }
        TypeExpr::Tuple { elements, .. } => {
            let mut members = Vec::new();
            for element in elements.iter() {
                append_union_members(&mut members, element.ty.clone());
            }
            Some(members)
        }
        TypeExpr::Union(members) => {
            let mut collected = Vec::new();
            for member in members.iter() {
                let nested = collect_array_element_types_from_type(member)?;
                collected.extend(nested);
            }
            Some(collected)
        }
        _ => None,
    }
}

fn append_union_members(into: &mut Vec<TypeExpr>, ty: TypeExpr) {
    // `TypeExpr` implements `Drop`; flatten a union by borrowing + cloning
    // its (refcounted) members, otherwise push the whole value by move.
    if let TypeExpr::Union(members) = &ty {
        into.extend(members.iter().cloned());
    } else {
        into.push(ty);
    }
}

/// `members` without each literal its primitive also among them holds
/// (`"a" | string` is `string`): the checker's literal union reduction,
/// which a union a widening built must apply itself.
fn absorb_literals_into_primitives(members: Vec<TypeExpr>) -> Vec<TypeExpr> {
    let holds = |primitive: PrimitiveName| {
        members
            .iter()
            .any(|member| matches!(member, TypeExpr::Primitive(name) if *name == primitive))
    };
    let absorbed = |member: &TypeExpr| match member {
        TypeExpr::Literal(LiteralValue::String(_)) => holds(PrimitiveName::String),
        TypeExpr::Literal(LiteralValue::Number(_)) => holds(PrimitiveName::Number),
        TypeExpr::Literal(LiteralValue::Boolean(_)) => holds(PrimitiveName::Boolean),
        TypeExpr::Literal(LiteralValue::BigInt(_)) => holds(PrimitiveName::BigInt),
        _ => false,
    };
    if !members.iter().any(absorbed) {
        return members;
    }
    let keep: Vec<bool> = members.iter().map(|member| !absorbed(member)).collect();
    members
        .into_iter()
        .zip(keep)
        .filter_map(|(member, keep)| keep.then_some(member))
        .collect()
}

fn dedupe_type_exprs(types: Vec<TypeExpr>) -> Vec<TypeExpr> {
    let mut unique = Vec::new();
    for ty in types {
        if !unique.contains(&ty) {
            unique.push(ty);
        }
    }
    unique
}

fn is_const_assertion_type_expr(expr: &TypeExpr) -> bool {
    matches!(expr, TypeExpr::Unknown(value) if value.is_const_assertion_syntax())
        || matches!(
            expr,
            TypeExpr::Ref { name, type_arguments } if name.as_ref() == "const" && type_arguments.is_empty()
        )
}

fn lower_interface_member(sig: &TSSignature<'_>, source: &str) -> Option<ObjectMember> {
    match sig {
        TSSignature::TSPropertySignature(prop) => {
            let key = lower_property_key(&prop.key, source);
            let ty = prop
                .type_annotation
                .as_ref()
                .map(|ta| lower_ts_type(&ta.type_annotation, source))
                .unwrap_or(TypeExpr::Primitive(PrimitiveName::Any));
            let spans = MemberSpans {
                declaration: Some(verter_span::Span::new(prop.span.start, prop.span.end)),
                name: Some(verter_span::Span::new(
                    prop.key.span().start,
                    prop.key.span().end,
                )),
                type_annotation: prop.type_annotation.as_ref().map(|ta| {
                    verter_span::Span::new(
                        ta.type_annotation.span().start,
                        ta.type_annotation.span().end,
                    )
                }),
                shared: false,
            };
            Some(ObjectMember::Property(
                verter_type_expr::ObjectProperty::with_key_spans_public(
                    key,
                    ty,
                    prop.optional,
                    prop.readonly,
                    spans,
                ),
            ))
        }
        TSSignature::TSMethodSignature(method) => {
            let key = lower_property_key(&method.key, source);
            let params =
                lower_function_params(&method.params, method.this_param.as_deref(), source);
            let (return_type, predicate) = match method.return_type.as_ref() {
                Some(rt) => {
                    let (return_type, predicate) =
                        lower_return_annotation(&rt.type_annotation, source);
                    (Some(return_type), predicate)
                }
                None => (None, None),
            };
            let type_parameters = method
                .type_parameters
                .as_ref()
                .map(|tp| lower_type_param_decls(tp, source))
                .unwrap_or_default();
            let fn_spans = FunctionSpans {
                signature: Some(verter_span::Span::new(method.span.start, method.span.end)),
                return_type: method.return_type.as_ref().map(|rt| {
                    verter_span::Span::new(
                        rt.type_annotation.span().start,
                        rt.type_annotation.span().end,
                    )
                }),
            };
            let member_spans = MemberSpans {
                declaration: Some(verter_span::Span::new(method.span.start, method.span.end)),
                name: Some(verter_span::Span::new(
                    method.key.span().start,
                    method.key.span().end,
                )),
                type_annotation: None,
                shared: false,
            };
            let mut signature = MethodSignature::with_key_spans_public(
                key,
                FunctionExpr::with_spans(
                    params,
                    return_type.map(Arc::new),
                    type_parameters,
                    fn_spans,
                )
                .with_predicate(predicate),
                method.optional,
                member_spans,
            );
            signature.method_kind = verter_type_expr_oxc::interface_method_kind(method.kind);
            Some(ObjectMember::Method(signature))
        }
        TSSignature::TSCallSignatureDeclaration(call) => {
            let params = lower_function_params(&call.params, call.this_param.as_deref(), source);
            let (return_type, predicate) = match call.return_type.as_ref() {
                Some(rt) => {
                    let (return_type, predicate) =
                        lower_return_annotation(&rt.type_annotation, source);
                    (Some(return_type), predicate)
                }
                None => (None, None),
            };
            let type_parameters = call
                .type_parameters
                .as_ref()
                .map(|tp| lower_type_param_decls(tp, source))
                .unwrap_or_default();
            let fn_spans = FunctionSpans {
                signature: Some(verter_span::Span::new(call.span.start, call.span.end)),
                return_type: call.return_type.as_ref().map(|rt| {
                    verter_span::Span::new(
                        rt.type_annotation.span().start,
                        rt.type_annotation.span().end,
                    )
                }),
            };
            Some(ObjectMember::CallSignature(
                FunctionExpr::with_spans(
                    params,
                    return_type.map(Arc::new),
                    type_parameters,
                    fn_spans,
                )
                .with_predicate(predicate),
            ))
        }
        TSSignature::TSIndexSignature(idx) => {
            let param = &idx.parameter;
            let (key_name, key_type, key_span) = (
                param.name.to_string(),
                lower_ts_type(&param.type_annotation.type_annotation, source),
                Some(verter_span::Span::new(param.span.start, param.span.end)),
            );
            let value_type = lower_ts_type(&idx.type_annotation.type_annotation, source);
            let spans = IndexSignatureSpans {
                declaration: Some(verter_span::Span::new(idx.span.start, idx.span.end)),
                key: key_span,
                value: Some(verter_span::Span::new(
                    idx.type_annotation.type_annotation.span().start,
                    idx.type_annotation.type_annotation.span().end,
                )),
            };
            Some(ObjectMember::IndexSignature(IndexSignature::with_spans(
                key_name,
                key_type,
                value_type,
                idx.readonly,
                spans,
            )))
        }
        TSSignature::TSConstructSignatureDeclaration(ctor) => {
            let params = lower_function_params(&ctor.params, None, source);
            let return_type = ctor
                .return_type
                .as_ref()
                .map(|rt| lower_ts_type(&rt.type_annotation, source));
            let type_parameters = ctor
                .type_parameters
                .as_ref()
                .map(|tp| lower_type_param_decls(tp, source))
                .unwrap_or_default();
            let fn_spans = FunctionSpans {
                signature: Some(verter_span::Span::new(ctor.span.start, ctor.span.end)),
                return_type: ctor.return_type.as_ref().map(|rt| {
                    verter_span::Span::new(
                        rt.type_annotation.span().start,
                        rt.type_annotation.span().end,
                    )
                }),
            };
            Some(ObjectMember::ConstructSignature(FunctionExpr::with_spans(
                params,
                return_type.map(Arc::new),
                type_parameters,
                fn_spans,
            )))
        }
    }
}

/// Lower an authored `this` receiver into the LEADING parameter named `this`
/// — the representation applicability splits off before ordinary arity, and
/// the one `ThisParameterType` / `OmitThisParameter` read. OXC carries it
/// outside `FormalParameters`, so callers pass it explicitly; a node that
/// cannot author one (an arrow, a constructor) passes `None`.
fn lower_this_param(this: &TSThisParameter<'_>, source: &str) -> FunctionParam {
    FunctionParam::with_span(
        Some("this".to_string()),
        this.type_annotation
            .as_ref()
            .map(|annotation| lower_ts_type(&annotation.type_annotation, source))
            .unwrap_or(TypeExpr::Primitive(PrimitiveName::Any)),
        false,
        false,
        Some(verter_span::Span::new(this.span.start, this.span.end)),
        this.type_annotation.is_some(),
    )
}

fn lower_function_params(
    params: &FormalParameters<'_>,
    this_param: Option<&TSThisParameter<'_>>,
    source: &str,
) -> Vec<FunctionParam> {
    let mut budget = InferenceState::default();
    lower_function_params_with_budget(params, this_param, source, &mut budget).unwrap_or_else(
        |_| lower_function_params_without_initializer_inference(params, this_param, source),
    )
}

/// A parameter list lowered (see [`shallow::ParamsFrame`]).
fn lower_function_params_with_budget(
    params: &FormalParameters<'_>,
    this_param: Option<&TSThisParameter<'_>>,
    source: &str,
    budget: &mut InferenceState,
) -> InferenceResult<Vec<FunctionParam>> {
    let frame = shallow::ParamsFrame::new(params, this_param, source);
    shallow::run(shallow::Task::Params(frame), source, budget, None)
        .map(shallow::Value::into_params)
}

fn lower_function_params_without_initializer_inference(
    params: &FormalParameters<'_>,
    this_param: Option<&TSThisParameter<'_>>,
    source: &str,
) -> Vec<FunctionParam> {
    let mut lowered = Vec::with_capacity(
        params.items.len() + usize::from(params.rest.is_some()) + usize::from(this_param.is_some()),
    );
    if let Some(this) = this_param {
        lowered.push(lower_this_param(this, source));
    }
    for param in &params.items {
        let name = match &param.pattern {
            BindingPattern::BindingIdentifier(identifier) => Some(identifier.name.to_string()),
            _ => None,
        };
        let has_ts_annotation = param.type_annotation.is_some();
        let ty = param
            .type_annotation
            .as_ref()
            .map(|annotation| lower_ts_type(&annotation.type_annotation, source))
            .unwrap_or(TypeExpr::Primitive(PrimitiveName::Any));
        let mut parameter = FunctionParam::with_span(
            name,
            ty,
            param.optional || param.initializer.is_some(),
            false,
            Some(verter_span::Span::new(param.span.start, param.span.end)),
            has_ts_annotation,
        );
        parameter.is_parameter_property =
            param.accessibility.is_some() || param.readonly || param.r#override;
        lowered.push(parameter);
    }
    if let Some(rest) = &params.rest {
        let name = match &rest.rest.argument {
            BindingPattern::BindingIdentifier(identifier) => Some(identifier.name.to_string()),
            _ => None,
        };
        let has_ts_annotation = rest.type_annotation.is_some();
        let ty = rest
            .type_annotation
            .as_ref()
            .map(|annotation| lower_ts_type(&annotation.type_annotation, source))
            .unwrap_or(TypeExpr::Primitive(PrimitiveName::Any));
        lowered.push(FunctionParam::with_span(
            name,
            ty,
            false,
            true,
            Some(verter_span::Span::new(rest.span.start, rest.span.end)),
            has_ts_annotation,
        ));
    }
    lowered
}

fn lower_type_param_decls(
    type_params: &TSTypeParameterDeclaration<'_>,
    source: &str,
) -> Vec<TypeParam> {
    type_params
        .params
        .iter()
        .map(|p| TypeParam {
            name: p.name.to_string(),
            constraint: p
                .constraint
                .as_ref()
                .map(|c| Arc::new(lower_ts_type(c, source))),
            default: p
                .default
                .as_ref()
                .map(|d| Arc::new(lower_ts_type(d, source))),
            is_const: p.r#const,
        })
        .collect()
}

pub fn parse_type_parameter_clause(clause: &str) -> Vec<TypeParam> {
    use oxc_allocator::Allocator;
    use oxc_ast::ast::Statement;
    use oxc_span::SourceType;
    use verter_parser::oxc_parse::Parser;

    let wrapped = format!("type __VerterGeneric__<{clause}> = void");
    let allocator = Allocator::default();
    let ret = Parser::new(&allocator, &wrapped, SourceType::ts()).parse();
    let Some(Statement::TSTypeAliasDeclaration(alias)) = ret.program.body.first() else {
        return Vec::new();
    };
    alias
        .type_parameters
        .as_ref()
        .map(|params| lower_type_param_decls(params, &wrapped))
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Expansion-based macro type evaluation
// ---------------------------------------------------------------------------

/// Scope hint for `expand_macro_types_impl_with_expander` — full component
/// meta uses `Full`, fallthrough resolution uses `Fallthrough` to skip work
/// the fallthrough pipeline doesn't need.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacroExpansionScope {
    Full,
    Fallthrough,
}

/// Field kind discriminator threaded into the closure passed to
/// [`expand_macro_types_impl_with_expander`].
///
/// The closure receives the [`TypeExpr`] alongside this discriminator;
/// session-side surface-id capture (sidecar propagation) needs to know
/// which output vector the result is destined for so the captured
/// `SemanticNodeId` lands in the correct `SurfaceNodeIdentities`
/// slot. Threading the discriminator at the closure-call boundary
/// keeps the verter_semantic API scope-aware without exposing
/// session-layer types upstream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FieldKind {
    /// `defineProps<T>()` field — populates `ExpandedComponentTypes.props`.
    Prop,
    /// `defineEmits<T>()` field — populates `ExpandedComponentTypes.emits`.
    Emit,
    /// `defineSlots<T>()` slot binding — populates
    /// `ExpandedComponentTypes.slot_bindings`.
    SlotBinding,
    /// `defineExpose<T>()` binding — populates
    /// `ExpandedComponentTypes.bindings`.
    Binding,
}

/// Exact local value declaration selected for a requested `defineExpose`
/// binding. The declaration owner is carried separately from the published
/// name so same-name module/setup bindings cannot alias during expansion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingExpansionEntry {
    pub name: String,
    pub owner: TopLevelOwnerId,
}

/// Closure invocation context for
/// [`expand_macro_types_impl_with_expander`]'s `expand_field_expr`
/// callback (plan Step 1 / D1.1).
///
/// Replaces the previous bare `FieldKind` parameter so the closure has
/// enough context to drive a dispatch-mediated projection of the
/// macro's parent shell rather than re-resolving the field-level
/// `TypeExpr` in isolation:
///
/// - `kind` — destination output vector (Prop / Emit / SlotBinding / Binding).
/// - `macro_index` — index into the surrounding `AnalyzedFileSnapshot::macros`
///   slice. The closure consumes `macro.parsed_type_argument` (cached
///   shallow analysis output, plan D1.2) at this index to obtain the
///   parent shell as a [`TypeExpr`] without re-parsing.
/// - `output_path` — path from the parent shell to the field's value.
///   For props/emits this is `[Member(field_name)]`; for slot bindings
///   it is `[Member(slot_name), Member(binding_name)]`. The closure
///   passes the path through dispatch's `ProjectPath` query after
///   lowering the parent shell.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FieldExpansionContext {
    pub kind: FieldKind,
    pub macro_index: usize,
    pub scope_owner: TopLevelOwnerId,
    pub output_path: std::sync::Arc<[PathSegment]>,
}

fn publication_exactness(
    exactness: verter_session_query::analysis::type_expand::ExpansionExactness,
) -> verter_type_expr::ResolutionExactness {
    match exactness {
        verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete => {
            verter_type_expr::ResolutionExactness::ExactConcrete
        }
        verter_session_query::analysis::type_expand::ExpansionExactness::ExactSymbolic => {
            verter_type_expr::ResolutionExactness::ExactSymbolic
        }
        verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete => {
            verter_type_expr::ResolutionExactness::Incomplete
        }
    }
}

fn publication_diagnostic_kind(
    reason: verter_session_query::analysis::type_expand::ExpansionStopReason,
) -> verter_type_expr::ResolutionDiagnosticKind {
    use verter_session_query::analysis::type_expand::ExpansionStopReason as Source;
    use verter_type_expr::ResolutionDiagnosticKind as Target;
    match reason {
        Source::BudgetExceeded => Target::BudgetExceeded,
        Source::ProjectionWorkLimit => Target::ProjectionWorkLimit,
        Source::ConnectedQueryDepthLimit => Target::ConnectedQueryDepthLimit,
        Source::ConnectedMemoryLimit => Target::ConnectedMemoryLimit,
        Source::MappedDepthExceeded => Target::MappedDepthExceeded,
        Source::UnresolvedReference => Target::UnresolvedReference,
        Source::IndeterminateConditional => Target::IndeterminateConditional,
        Source::InfiniteKeySpace => Target::InfiniteKeySpace,
        Source::UnsupportedOperator => Target::UnsupportedOperator,
        Source::ConditionalContextTruncated => Target::ConditionalContextTruncated,
        Source::IdempotentArm => Target::IdempotentArm,
        Source::CyclicReference => Target::CyclicReference,
        Source::CyclicInstantiation => Target::CyclicInstantiation,
        Source::InstantiationError => Target::InstantiationError,
        Source::EmptyUnionArm => Target::EmptyUnionArm,
    }
}

fn expanded_field_authority(
    source: SemanticTypeSource,
    exactness: verter_session_query::analysis::type_expand::ExpansionExactness,
    diagnostics: &[verter_session_query::analysis::type_expand::ExpansionDiagnostic],
) -> verter_type_expr::ResolvedTypeAuthority {
    let diagnostics: verter_type_expr::ResolutionDiagnostics = diagnostics
        .iter()
        .map(|diagnostic| verter_type_expr::ResolutionDiagnostic {
            kind: publication_diagnostic_kind(diagnostic.reason),
            context: diagnostic.context.as_str().into(),
            property_name: diagnostic.property_name.as_deref().map(Into::into),
        })
        .collect();
    verter_type_expr::ResolvedTypeAuthority::present(
        source,
        publication_exactness(exactness),
        verter_type_expr::ResolutionProvenance::SemanticEvaluator,
        diagnostics,
    )
}

pub fn expand_macro_types_impl_with_expander<F>(
    macros: &[verter_session_query::analysis::types::AnalyzedMacro],
    source: Option<&str>,
    binding_entries: &[BindingExpansionEntry],
    debug_env: Option<&mut EvalEnv>,
    scope: MacroExpansionScope,
    mut expand_field_expr: F,
) -> verter_session_query::analysis::type_expand::ExpandedComponentTypes
where
    F: FnMut(
        FieldExpansionContext,
        Option<&verter_type_expr::locators::MacroPayloadLocator>,
    ) -> verter_session_query::analysis::type_expand::ExpansionResult<
        verter_session_query::analysis::type_expand::ExpandedNormalizedExpr,
    >,
{
    use verter_session_query::analysis::type_expand::{ExpandedComponentTypes, ExpandedField};

    let mut result = ExpandedComponentTypes::default();
    let started = Instant::now();
    let start_steps = debug_env.as_deref().map(EvalEnv::steps).unwrap_or(0);

    type_expand_debug(|| {
        format!(
            "expand_macro_types:start macros={} source_present={} local_binding_filter={} steps={}",
            macros.len(),
            source.is_some(),
            binding_entries.len(),
            start_steps,
        )
    });

    // SAFETY: this is the evaluator's analyzer-row producer loop; every
    // evidence row joins a payload locator and text from the same field.
    let authored_source_mint = unsafe { verter_type_expr::AuthoredSourceMint::new_unchecked() };
    for (macro_index, m) in macros.iter().enumerate() {
        // Expand prop field type annotations.
        //
        // The analyzer stamps a content-free `MacroPayloadLocator` on
        // `AnalyzedPropField.payload: Option<MacroPayloadLocator>` when the
        // field has an authored annotation (scope pairing present); consumers
        // demand the typed body through the shared dispatch from that locator
        // — display `type_annotation` is never re-parsed.
        for field in &m.prop_fields {
            if let Some(ref payload) = field.payload {
                {
                    let item_started = Instant::now();
                    let stage_log = ExpandStageLog {
                        macro_index,
                        macro_kind: m.kind,
                        stage: "prop_field",
                        target: field.name.as_str(),
                        started: item_started,
                        start_steps: debug_env.as_deref().map(EvalEnv::steps).unwrap_or(0),
                    };
                    log_expand_stage_start(&stage_log);
                    let ctx = FieldExpansionContext {
                        kind: FieldKind::Prop,
                        macro_index,
                        scope_owner: m.owner,
                        output_path: std::sync::Arc::from(vec![PathSegment::Member(
                            std::sync::Arc::from(field.name.as_str()),
                        )]),
                    };
                    let expanded = expand_field_expr(ctx, Some(payload));
                    log_expand_stage(
                        stage_log,
                        expanded.exactness,
                        expanded.execution_status,
                        &expanded.diagnostics,
                        debug_env.as_deref(),
                    );
                    result.props.push(ExpandedField {
                        name: field.name.clone(),
                        owner: m.owner,
                        authority: expanded_field_authority(
                            expanded.value.expr.clone(),
                            expanded.exactness,
                            &expanded.diagnostics,
                        ),
                        authored_evidence: field.type_annotation.as_deref().map(|text| {
                            verter_type_expr::AuthoredTypeEvidence::from_macro_payload(
                                &authored_source_mint,
                                payload,
                                Arc::from(text),
                            )
                        }),
                        optional: field.is_optional,
                        exactness: expanded.exactness,
                        execution_status: expanded.execution_status,
                        diagnostics: expanded.diagnostics,
                        declared_in_macro_type_arg: field.declared_in_macro_type_arg,
                    });
                }
            }
        }

        // NOTE: defineProps<T>(), defineEmits<T>(), defineSlots<T>() object-shape
        // production is owned by the query-engine phase in meta_resolve.rs.
        // This function handles field-level work only.

        // Expand emit payload types from the content-free `MacroPayloadLocator`
        // stamped on `AnalyzedEmitField.payload` (when scope pairing is present);
        // consumers demand the typed body through the shared dispatch — display
        // `payload_type` is never re-parsed.
        for field in &m.emit_fields {
            if let Some(ref payload) = field.payload {
                {
                    let item_started = Instant::now();
                    let stage_log = ExpandStageLog {
                        macro_index,
                        macro_kind: m.kind,
                        stage: "emit_field",
                        target: field.name.as_str(),
                        started: item_started,
                        start_steps: debug_env.as_deref().map(EvalEnv::steps).unwrap_or(0),
                    };
                    log_expand_stage_start(&stage_log);
                    let ctx = FieldExpansionContext {
                        kind: FieldKind::Emit,
                        macro_index,
                        scope_owner: m.owner,
                        output_path: std::sync::Arc::from(vec![PathSegment::Member(
                            std::sync::Arc::from(field.name.as_str()),
                        )]),
                    };
                    let expanded = expand_field_expr(ctx, Some(payload));
                    log_expand_stage(
                        stage_log,
                        expanded.exactness,
                        expanded.execution_status,
                        &expanded.diagnostics,
                        debug_env.as_deref(),
                    );
                    result.emits.push(ExpandedField {
                        name: field.name.clone(),
                        owner: m.owner,
                        authority: expanded_field_authority(
                            expanded.value.expr.clone(),
                            expanded.exactness,
                            &expanded.diagnostics,
                        ),
                        authored_evidence: field.payload_type.as_deref().map(|text| {
                            verter_type_expr::AuthoredTypeEvidence::from_macro_payload(
                                &authored_source_mint,
                                payload,
                                Arc::from(text),
                            )
                        }),
                        optional: false,
                        exactness: expanded.exactness,
                        execution_status: expanded.execution_status,
                        diagnostics: expanded.diagnostics,
                        // `AnalyzedEmitField` is the upstream type at this
                        // layer. It carries `name`, `payload_type`, and
                        // `payload: Option<MacroPayloadLocator>` — not
                        // own-body-vs-heritage provenance. The published-
                        // surface policies (`Refined` etc.) consult the bit
                        // only on the `props` axis; the emit surface does
                        // not gate on it. `false` is the structural truth
                        // at the emit ExpandedField layer because the
                        // producer type does not encode the distinction.
                        declared_in_macro_type_arg: false,
                    });
                }
            }
        }

        // Slot binding expansion is not needed for fallthrough-only meta.
        // Analyzer assembly leaves `AnalyzedSlotFieldBinding.payload` as `None`
        // — `stamp_macro_payload_locators` only addresses flat field-index
        // positions, and the flat vocabulary cannot address nested
        // `(slot, binding)` positions. Typed binding demand is host-raised;
        // this branch is defensive only if a locator is ever present.
        if scope == MacroExpansionScope::Full {
            for slot in &m.slot_fields {
                for binding in &slot.bindings {
                    if let Some(ref payload) = binding.payload {
                        {
                            let item_started = Instant::now();
                            let slot_binding_target = format!("{}.{}", slot.name, binding.name);
                            let stage_log = ExpandStageLog {
                                macro_index,
                                macro_kind: m.kind,
                                stage: "slot_binding",
                                target: slot_binding_target.as_str(),
                                started: item_started,
                                start_steps: debug_env.as_deref().map(EvalEnv::steps).unwrap_or(0),
                            };
                            log_expand_stage_start(&stage_log);
                            let ctx = FieldExpansionContext {
                                kind: FieldKind::SlotBinding,
                                macro_index,
                                scope_owner: m.owner,
                                output_path: std::sync::Arc::from(vec![
                                    PathSegment::Member(std::sync::Arc::from(slot.name.as_str())),
                                    PathSegment::Member(std::sync::Arc::from(
                                        binding.name.as_str(),
                                    )),
                                ]),
                            };
                            let expanded = expand_field_expr(ctx, Some(payload));
                            log_expand_stage(
                                stage_log,
                                expanded.exactness,
                                expanded.execution_status,
                                &expanded.diagnostics,
                                debug_env.as_deref(),
                            );
                            result.slot_bindings.push(ExpandedField {
                                name: slot_binding_target,
                                owner: m.owner,
                                authority: expanded_field_authority(
                                    expanded.value.expr.clone(),
                                    expanded.exactness,
                                    &expanded.diagnostics,
                                ),
                                authored_evidence: binding.type_annotation.as_deref().map(|text| {
                                    verter_type_expr::AuthoredTypeEvidence::from_macro_payload(
                                        &authored_source_mint,
                                        payload,
                                        Arc::from(text),
                                    )
                                }),
                                optional: false,
                                exactness: expanded.exactness,
                                execution_status: expanded.execution_status,
                                diagnostics: expanded.diagnostics,
                                // SAFETY: slot bindings are positional
                                // parameters of a slot's function signature
                                // (not declared members of the macro T's own
                                // body). The fact is meaningful at the slot
                                // level, not the binding level — defining
                                // `declared_in_macro_type_arg = false` here
                                // is the structural truth.
                                declared_in_macro_type_arg: false,
                            });
                        }
                    }
                }
            }
        }
    }

    // Expose/value binding expansion is not needed for fallthrough-only meta.
    if scope == MacroExpansionScope::Full {
        for entry in binding_entries {
            let name = &entry.name;
            let item_started = Instant::now();
            let stage_log = ExpandStageLog {
                macro_index: usize::MAX,
                macro_kind: verter_session_query::analysis::types::AnalyzedMacroKind::DefineExpose,
                stage: "binding",
                target: name.as_str(),
                started: item_started,
                start_steps: debug_env.as_deref().map(EvalEnv::steps).unwrap_or(0),
            };
            log_expand_stage_start(&stage_log);
            // `defineExpose` binding entries are top-level value bindings
            // in the script-setup scope — there is no parent macro shell and
            // no authored macro-payload locator (the payload argument is
            // `None`). `kind: Binding` plus the binding NAME on `output_path`
            // tell the closure to resolve the top-level value binding by
            // name. `macro_index` carries the sentinel `usize::MAX` used
            // elsewhere for non-macro-anchored expose entries.
            let ctx = FieldExpansionContext {
                kind: FieldKind::Binding,
                macro_index: usize::MAX,
                scope_owner: entry.owner,
                output_path: std::sync::Arc::from(vec![PathSegment::Member(std::sync::Arc::from(
                    name.as_str(),
                ))]),
            };
            let expanded = expand_field_expr(ctx, None);
            log_expand_stage(
                stage_log,
                expanded.exactness,
                expanded.execution_status,
                &expanded.diagnostics,
                debug_env.as_deref(),
            );
            // `defineExpose` binding entries are top-level value bindings
            // outside any macro T (no declared/heritage distinction applies,
            // and no analyzer-side authored shallow source exists).
            result.bindings.push(ExpandedField {
                name: name.clone(),
                owner: entry.owner,
                authority: expanded_field_authority(
                    expanded.value.expr.clone(),
                    expanded.exactness,
                    &expanded.diagnostics,
                ),
                authored_evidence: None,
                optional: false,
                exactness: expanded.exactness,
                execution_status: expanded.execution_status,
                diagnostics: expanded.diagnostics,
                declared_in_macro_type_arg: false,
            });
        }
    }

    type_expand_debug(|| {
        format!(
            "expand_macro_types:end props={} define_props={} define_emits={} emits={} define_slots={} slot_bindings={} bindings={} steps_delta={} budget_exhausted={} took {:?}",
            result.props.len(),
            result.define_props.len(),
            result.define_emits.len(),
            result.emits.len(),
            result.define_slots.len(),
            result.slot_bindings.len(),
            result.bindings.len(),
            debug_env
                .as_deref()
                .map(|env| env.steps().saturating_sub(start_steps))
                .unwrap_or(0),
            debug_env
                .as_deref()
                .map(EvalEnv::budget_exhausted)
                .unwrap_or(false),
            started.elapsed(),
        )
    });

    result
}

pub fn has_named_shape_surface(
    shape: &verter_session_query::analysis::type_expand::ExpandedObjectShape,
) -> bool {
    !shape.properties.is_empty() || !shape.call_signatures.is_empty()
}

// ---------------------------------------------------------------------------
// Public convenience: parse source and build env
// ---------------------------------------------------------------------------

/// Parse a TypeScript source string and build an inventory environment.
///
/// This is a convenience function for tests and standalone usage.
/// In production, use `build_eval_env` with a pre-parsed OXC program and the
/// producing file's real canonical id; this convenience anchors at a
/// deterministic inline-fixture canonical.
pub fn parse_and_build_env(source: &str) -> EvalEnv {
    use oxc_allocator::Allocator;
    use oxc_span::SourceType;
    use verter_parser::oxc_parse::Parser;

    let allocator = Allocator::default();
    let source_type = SourceType::ts();
    let ret = Parser::new(&allocator, source, source_type).parse();
    build_eval_env(
        &ret.program,
        source,
        &BuildEvalEnvContext::new("inline:parse-and-build-env"),
    )
}

/// The TRANSIENT per-file lowering view: every declaration's fully-lowered
/// typed-IR parts, in registration order, BEFORE fact minting. Produced by the
/// SAME statement lowering [`build_eval_env`] registers through
/// ([`lower_statement_parts`]), so lowering tests characterize exactly the
/// typed IR the fact minting consumes. Never stored on any cache or inventory.
#[derive(Debug, Clone, Default)]
pub struct LoweredFileParts {
    pub type_decls: Vec<LoweredTypeDeclParts>,
    pub value_decls: Vec<LoweredValueDeclParts>,
    pub aug_type_decls: Vec<(AugmentationScopeKind, LoweredTypeDeclParts)>,
    pub aug_value_decls: Vec<(AugmentationScopeKind, LoweredValueDeclParts)>,
}

impl LoweredFileParts {
    /// The LAST registered file-scope type decl parts named `name` — the
    /// last-wins representative, mirroring `TypeDeclGroup::primary`.
    pub fn type_decl(&self, name: &str) -> Option<&LoweredTypeDeclParts> {
        self.type_decls
            .iter()
            .rev()
            .find(|parts| parts.name == name)
    }

    /// Every file-scope type contributor named `name`, in registration order.
    pub fn type_contributors(&self, name: &str) -> Vec<&LoweredTypeDeclParts> {
        self.type_decls
            .iter()
            .filter(|parts| parts.name == name)
            .collect()
    }

    /// The LAST registered file-scope value decl parts named `name`.
    pub fn value_decl(&self, name: &str) -> Option<&LoweredValueDeclParts> {
        self.value_decls
            .iter()
            .rev()
            .find(|parts| parts.name == name)
    }

    /// The LAST registered augmentation-scoped type decl parts under
    /// `(scope, name)`.
    pub fn aug_type_decl(
        &self,
        scope: &AugmentationScopeKind,
        name: &str,
    ) -> Option<&LoweredTypeDeclParts> {
        self.aug_type_decls
            .iter()
            .rev()
            .find(|(s, parts)| s == scope && parts.name == name)
            .map(|(_, parts)| parts)
    }

    /// Every augmentation-scoped type contributor under `(scope, name)`, in
    /// registration order.
    pub fn aug_type_contributors(
        &self,
        scope: &AugmentationScopeKind,
        name: &str,
    ) -> Vec<&LoweredTypeDeclParts> {
        self.aug_type_decls
            .iter()
            .filter(|(s, parts)| s == scope && parts.name == name)
            .map(|(_, parts)| parts)
            .collect()
    }

    /// The LAST registered augmentation-scoped value decl parts under
    /// `(scope, name)`.
    pub fn aug_value_decl(
        &self,
        scope: &AugmentationScopeKind,
        name: &str,
    ) -> Option<&LoweredValueDeclParts> {
        self.aug_value_decls
            .iter()
            .rev()
            .find(|(s, parts)| s == scope && parts.name == name)
            .map(|(_, parts)| parts)
    }
}

/// Parse a TypeScript source string and lower every declaration to its
/// TRANSIENT typed-IR parts through the SAME statement arms
/// [`parse_and_build_env`] registers through — including the JSDoc `@typedef`
/// registration under TS-decl precedence. In-crate lowering-test support; the
/// returned parts are the pre-fact-minting view and are never stored.
pub fn parse_and_lower_parts(source: &str) -> LoweredFileParts {
    use oxc_allocator::Allocator;
    use oxc_span::SourceType;
    use verter_parser::oxc_parse::Parser;

    let allocator = Allocator::default();
    let ret = Parser::new(&allocator, source, SourceType::ts()).parse();

    let mut out = LoweredFileParts::default();
    for stmt in &ret.program.body {
        let parts = lower_statement_parts(
            stmt,
            source,
            ret.program.source_type.is_typescript_definition(),
            &Arc::default(),
        );
        out.type_decls.extend(parts.type_decls);
        out.value_decls.extend(parts.value_decls);
        out.aug_type_decls.extend(parts.aug_type_decls);
        out.aug_value_decls.extend(parts.aug_value_decls);
    }
    // JSDoc `@typedef {T} Name` registration mirrors `build_eval_env`: after
    // the statement walk, under TS-decl precedence (a name a TS declaration
    // already claimed is skipped).
    for typedef in crate::analysis::jsdoc::collect_jsdoc_typedefs(&ret.program.comments, source) {
        if out
            .type_decls
            .iter()
            .any(|parts| parts.name == typedef.name)
        {
            continue;
        }
        out.type_decls.push(LoweredTypeDeclParts {
            name: typedef.name,
            kind: TypeDeclKind::Alias,
            type_parameters: Vec::new(),
            type_parameter_variances: Vec::new(),
            body: typedef.body,
            unique_symbol_members: Vec::new(),
            intrinsic: false,
        });
    }
    out
}

fn lower_value_expression(
    expr: &Expression<'_>,
    source: &str,
    policy: MemberLiteralPolicy,
) -> InferenceResult<TypeExpr> {
    lower_value_expression_with_read_root(expr, source, policy, None)
}

fn lower_value_expression_with_read_root(
    expr: &Expression<'_>,
    source: &str,
    policy: MemberLiteralPolicy,
    read_root: Option<&mut IndexedValueReadRoot>,
) -> InferenceResult<TypeExpr> {
    let mut budget = InferenceState::default();
    infer_expression_type_ctx_with_read_root(expr, source, policy, &mut budget, read_root)
}

/// Lower an already-parsed value expression into indexed typed IR.
///
/// Direct calls, constructs and tagged templates are explicit records. A
/// call-free expression keeps the established value-inference result. A
/// compound that contains a call but is not itself a direct call fails
/// typed — value-expression inference carries no call authority at all.
pub fn lower_indexed_value_expression(
    expr: &Expression<'_>,
    source: &str,
) -> IndexedValueExpression {
    lower_indexed_value_expression_with_policy(expr, source, MemberLiteralPolicy::Widen)
}

fn lower_indexed_value_expression_with_policy(
    expr: &Expression<'_>,
    source: &str,
    policy: MemberLiteralPolicy,
) -> IndexedValueExpression {
    lower_indexed_value_expression_with_policy_and_read_root(expr, source, policy, None)
}

fn lower_indexed_value_expression_with_policy_and_read_root(
    expr: &Expression<'_>,
    source: &str,
    policy: MemberLiteralPolicy,
    read_root: Option<&mut IndexedValueReadRoot>,
) -> IndexedValueExpression {
    match indexed_value_step(expr, source, policy, read_root) {
        IndexedValueStep::Lowered(lowered) => lowered,
        IndexedValueStep::Call(call) => lower_nested_indexed_calls(IndexedNode::Call(call), source),
        IndexedValueStep::Member(object, name) => {
            lower_nested_indexed_calls(IndexedNode::Member(object, name), source)
        }
    }
}

/// A direct call, construct or tagged template whose indexed record lowers
/// its callee, receiver and arguments.
#[derive(Clone, Copy)]
enum IndexedCallNode<'a> {
    Call(&'a oxc_ast::ast::CallExpression<'a>),
    New(&'a oxc_ast::ast::NewExpression<'a>),
    Tagged(&'a oxc_ast::ast::TaggedTemplateExpression<'a>),
}

/// One value expression's indexed lowering: done, a direct call-like
/// record to build over its children, or a member read off an evaluated
/// value to build over its object.
enum IndexedValueStep<'a> {
    Lowered(IndexedValueExpression),
    Call(IndexedCallNode<'a>),
    Member(&'a Expression<'a>, &'a str),
}

/// A record [`lower_nested_indexed_calls`] builds over its lowered
/// children.
#[derive(Clone, Copy)]
enum IndexedNode<'a> {
    Call(IndexedCallNode<'a>),
    Member(&'a Expression<'a>, &'a str),
}

/// The receiver a call-like record lowers: its callee's object, unless the
/// callee is a member read off an evaluated value, whose object the
/// callee's record already holds.
fn indexed_record_receiver<'a>(callee: &'a Expression<'a>) -> Option<&'a Expression<'a>> {
    if member_of_evaluated_value(callee).is_some() {
        return None;
    }
    indexed_call_receiver(callee)
}

/// Lower a direct call-like expression, and every direct call-like
/// expression nested in its callee, receiver and arguments, from an
/// explicit stack: a call nested in an argument of a call (`f(f(f(1)))`) or
/// in a receiver (`a.m().m()`) costs no native level, nor does a member
/// read off a call's result (`f().a.b`). The nested records report no read
/// roots, exactly as their recursive lowering did.
fn lower_nested_indexed_calls(first: IndexedNode<'_>, source: &str) -> IndexedValueExpression {
    enum Task<'a> {
        Value(&'a Expression<'a>, MemberLiteralPolicy),
        /// A member read's object: an array literal there is the
        /// checker's array literal expression, whose fresh elements widen
        /// (`[1, "a"].filter` reads `(string | number)[]`'s `filter`).
        Object(&'a Expression<'a>),
        Build(IndexedCallNode<'a>),
        BuildMember(&'a str),
    }
    fn push_member<'a>(object: &'a Expression<'a>, name: &'a str, tasks: &mut Vec<Task<'a>>) {
        tasks.push(Task::BuildMember(name));
        tasks.push(Task::Object(object));
    }
    fn push_node<'a>(node: IndexedCallNode<'a>, tasks: &mut Vec<Task<'a>>) {
        tasks.push(Task::Build(node));
        let (callee, arguments): (Option<&'a Expression<'a>>, Vec<&'a Expression<'a>>) = match node
        {
            IndexedCallNode::Call(call) => (
                Some(&call.callee),
                call.arguments
                    .iter()
                    .map(indexed_argument_expression)
                    .collect(),
            ),
            IndexedCallNode::New(call) => (
                Some(&call.callee),
                call.arguments
                    .iter()
                    .map(indexed_argument_expression)
                    .collect(),
            ),
            IndexedCallNode::Tagged(tagged) => {
                (Some(&tagged.tag), tagged.quasi.expressions.iter().collect())
            }
        };
        for argument in arguments.into_iter().rev() {
            tasks.push(Task::Value(argument, MemberLiteralPolicy::Argument));
        }
        if let Some(callee) = callee {
            tasks.push(Task::Value(callee, MemberLiteralPolicy::Widen));
            if !matches!(node, IndexedCallNode::New(_)) {
                if let Some(receiver) = indexed_record_receiver(callee) {
                    tasks.push(Task::Value(receiver, MemberLiteralPolicy::Widen));
                }
            }
        }
    }
    let mut tasks = Vec::new();
    let mut values: Vec<IndexedValueExpression> = Vec::new();
    match first {
        IndexedNode::Call(node) => push_node(node, &mut tasks),
        IndexedNode::Member(object, name) => push_member(object, name, &mut tasks),
    }
    while let Some(task) = tasks.pop() {
        let (expr, policy) = match task {
            Task::Value(expr, policy) => (expr, policy),
            Task::Object(expr) => {
                if matches!(
                    unwrap_expression_wrappers(expr),
                    Expression::ArrayExpression(_)
                ) {
                    values.push(lowered_or_unsupported(
                        infer_declaration_expression_type(
                            expr,
                            source,
                            TopLevelLiteralPolicy::Preserve,
                        ),
                        expr,
                    ));
                    continue;
                }
                (expr, MemberLiteralPolicy::Widen)
            }
            Task::Build(node) => {
                let call = build_indexed_call(node, &mut values, source);
                values.push(IndexedValueExpression::Call(call));
                continue;
            }
            Task::BuildMember(name) => {
                let object = values.pop().expect("the member's object");
                values.push(IndexedValueExpression::Member {
                    object: Box::new(object),
                    name: Arc::from(name),
                });
                continue;
            }
        };
        match indexed_value_step(expr, source, policy, None) {
            IndexedValueStep::Lowered(lowered) => values.push(lowered),
            IndexedValueStep::Call(node) => push_node(node, &mut tasks),
            IndexedValueStep::Member(object, name) => push_member(object, name, &mut tasks),
        }
    }
    values
        .pop()
        .expect("the outermost record is the one value left")
}

/// The expression one call or `new` argument passes (a spread's operand).
fn indexed_argument_expression<'a>(argument: &'a oxc_ast::ast::Argument<'a>) -> &'a Expression<'a> {
    match argument {
        oxc_ast::ast::Argument::SpreadElement(spread) => &spread.argument,
        argument => argument.to_expression(),
    }
}

/// The indexed record of `node` over its lowered children, which
/// [`lower_nested_indexed_calls`] left on `values` in order: the receiver
/// (a call or tagged template whose callee has one), the callee, then the
/// arguments.
fn build_indexed_call(
    node: IndexedCallNode<'_>,
    values: &mut Vec<IndexedValueExpression>,
    source: &str,
) -> IndexedValueCall {
    let argument_count = match node {
        IndexedCallNode::Call(call) => call.arguments.len(),
        IndexedCallNode::New(call) => call.arguments.len(),
        IndexedCallNode::Tagged(tagged) => tagged.quasi.expressions.len(),
    };
    let lowered_arguments = values.split_off(values.len() - argument_count);
    let callee = values.pop().expect("the callee's record");
    let receiver = match node {
        IndexedCallNode::Call(call) => indexed_record_receiver(&call.callee),
        IndexedCallNode::Tagged(tagged) => indexed_record_receiver(&tagged.tag),
        IndexedCallNode::New(_) => None,
    }
    .map(|_| Box::new(values.pop().expect("the receiver's record")));
    let argument = |expression: &Expression<'_>, lowered, spread, report| IndexedValueCallArg {
        expression: lowered,
        point: expression.span().start,
        spread,
        literal_mode: indexed_literal_mode(Some(expression)),
        literal_provenance: indexed_literal_provenance(expression, source),
        context_sensitive: indexed_context_sensitive(Some(expression)),
        function_return_source: None,
        report,
    };
    let call_arguments = |arguments: &[oxc_ast::ast::Argument<'_>], lowered: Vec<_>| {
        let args: Vec<IndexedValueCallArg> = arguments
            .iter()
            .zip(lowered)
            .map(|(authored, lowered)| {
                argument(
                    indexed_argument_expression(authored),
                    lowered,
                    matches!(authored, oxc_ast::ast::Argument::SpreadElement(_)),
                    indexed_argument_report_site(authored),
                )
            })
            .collect();
        Arc::from(args.into_boxed_slice())
    };
    match node {
        IndexedCallNode::Call(call) => IndexedValueCall {
            point: call.span.start,
            report_point: indexed_call_report_span(&call.callee).0,
            report_end: indexed_call_report_span(&call.callee).1,
            kind: IndexedValueCallKind::Call,
            callee: Box::new(callee),
            receiver,
            args: call_arguments(&call.arguments, lowered_arguments),
            explicit_type_args: lower_indexed_explicit_type_arguments(
                call.type_arguments.as_deref(),
                source,
            ),
        },
        IndexedCallNode::New(call) => IndexedValueCall {
            point: call.span.start,
            report_point: call.span.start,
            report_end: call.span.end,
            kind: IndexedValueCallKind::Construct,
            callee: Box::new(callee),
            receiver: None,
            args: call_arguments(&call.arguments, lowered_arguments),
            explicit_type_args: lower_indexed_explicit_type_arguments(
                call.type_arguments.as_deref(),
                source,
            ),
        },
        IndexedCallNode::Tagged(tagged) => {
            let mut args = Vec::with_capacity(argument_count + 1);
            args.push(IndexedValueCallArg {
                expression: IndexedValueExpression::TemplateStrings {
                    point: tagged.quasi.span.start,
                },
                point: tagged.quasi.span.start,
                spread: false,
                literal_mode: IndexedValueLiteralMode::Literal,
                literal_provenance: None,
                context_sensitive: false,
                function_return_source: None,
                report: IndexedReportSite {
                    point: tagged.quasi.span.start,
                    end: tagged.quasi.span.end,
                    form: None,
                },
            });
            args.extend(tagged.quasi.expressions.iter().zip(lowered_arguments).map(
                |(expression, lowered)| {
                    argument(expression, lowered, false, indexed_report_site(expression))
                },
            ));
            IndexedValueCall {
                point: tagged.span.start,
                report_point: tagged.span.start,
                report_end: tagged.span.end,
                kind: IndexedValueCallKind::Call,
                callee: Box::new(callee),
                receiver,
                args: Arc::from(args.into_boxed_slice()),
                explicit_type_args: lower_indexed_explicit_type_arguments(
                    tagged.type_arguments.as_deref(),
                    source,
                ),
            }
        }
    }
}

/// One value expression's indexed lowering up to a direct call-like
/// record, whose children [`lower_nested_indexed_calls`] lowers.
fn indexed_value_step<'a>(
    expr: &'a Expression<'a>,
    source: &str,
    policy: MemberLiteralPolicy,
    mut read_root: Option<&mut IndexedValueReadRoot>,
) -> IndexedValueStep<'a> {
    if let Some(read_root) = read_root.as_deref_mut() {
        *read_root = IndexedValueReadRoot::NonBinding;
    }
    let input = match indexed_value_disposition(expr) {
        IndexedValueDisposition::Asserted(input) => {
            // The assertion supplies the result; its operand's binding does not.
            return IndexedValueStep::Lowered(lowered_or_unsupported(
                lower_value_expression_with_read_root(input, source, policy, read_root),
                expr,
            ));
        }
        // `… as const` over a literal keeps the literal it spells, readonly:
        // the operand is inferred in the const context the assertion opens.
        IndexedValueDisposition::Inferred(
            Expression::ArrayExpression(_)
            | Expression::ObjectExpression(_)
            | Expression::StringLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::TemplateLiteral(_),
        ) if expr_is_const_asserted(expr, source) => {
            return IndexedValueStep::Lowered(lowered_or_unsupported(
                lower_value_expression_with_read_root(expr, source, policy, read_root),
                expr,
            ));
        }
        IndexedValueDisposition::Inferred(input) => input,
    };
    IndexedValueStep::Lowered(match input {
        Expression::CallExpression(call) => {
            return IndexedValueStep::Call(IndexedCallNode::Call(call));
        }
        Expression::NewExpression(call) => {
            return IndexedValueStep::Call(IndexedCallNode::New(call));
        }
        Expression::TaggedTemplateExpression(tagged) => {
            return IndexedValueStep::Call(IndexedCallNode::Tagged(tagged));
        }
        Expression::FunctionExpression(function) => {
            let signature = extract_function_signature(function, source);
            IndexedValueExpression::Value(TypeExpr::Function(Arc::new(
                FunctionExpr::with_spans(
                    signature.parameters,
                    signature.return_type.map(Arc::new),
                    signature.type_parameters,
                    FunctionSpans {
                        signature: Some(verter_span::Span::new(
                            function.span.start,
                            function.span.end,
                        )),
                        return_type: function.return_type.as_ref().map(|annotation| {
                            verter_span::Span::new(
                                annotation.type_annotation.span().start,
                                annotation.type_annotation.span().end,
                            )
                        }),
                    },
                )
                .with_predicate(signature.predicate),
            )))
        }
        unwrapped if member_of_evaluated_value(unwrapped).is_some() => {
            let (object, name) = member_of_evaluated_value(unwrapped).expect("the member read");
            return IndexedValueStep::Member(object, name);
        }
        unwrapped if value_type_derives_from_a_call(unwrapped, source) => {
            IndexedValueExpression::UnsupportedCall {
                point: unwrapped.span().start,
            }
        }
        unwrapped => lowered_or_unsupported(
            lower_value_expression_with_read_root(unwrapped, source, policy, read_root),
            unwrapped,
        ),
    })
}

/// A value expression's lowering, or — when value inference failed typed —
/// the typed refusal of an expression outside the indexed domain. A typed
/// failure is unfinished inference, never an `any` the expression has: a
/// fabricated `any` argument would complete its call's inference with no
/// candidate.
fn lowered_or_unsupported(
    lowered: InferenceResult<TypeExpr>,
    expr: &Expression<'_>,
) -> IndexedValueExpression {
    lowered
        .map(IndexedValueExpression::Value)
        .unwrap_or(IndexedValueExpression::UnsupportedCall {
            point: expr.span().start,
        })
}

/// The authored literal shape of one argument position — the ONE
/// classification every indexed call record and the flow IR's call
/// arguments share.
///
/// An argument written as a bare literal expression (a scalar literal, a
/// template with no substitutions, an object literal, an array literal) is
/// a FRESH literal: its literal content is subject to the parameter's
/// widening rule, so it reports [`IndexedValueLiteralMode::Widened`]. Every
/// other authored form already pins its own type — a type assertion (`as
/// T` / `as const`), a `satisfies` narrowing, a non-null assertion, a
/// reference, a call, a function value — and reports
/// [`IndexedValueLiteralMode::Literal`]: its literal content is preserved
/// exactly as authored. Only a parenthesised wrapper is transparent. A
/// conditional whose arms are both bare literal expressions is one too:
/// the checker types each arm as its own fresh literal
/// (`c ? { v: "a" } : { v: "b" }`).
pub fn indexed_literal_mode(expr: Option<&Expression<'_>>) -> IndexedValueLiteralMode {
    let mut expr = expr;
    while let Some(Expression::ParenthesizedExpression(parenthesized)) = expr {
        expr = Some(&parenthesized.expression);
    }
    if let Some(Expression::ConditionalExpression(conditional)) = expr {
        let mut pending = vec![&conditional.consequent, &conditional.alternate];
        while let Some(arm) = pending.pop() {
            match arm {
                Expression::ParenthesizedExpression(parenthesized) => {
                    pending.push(&parenthesized.expression);
                }
                Expression::ConditionalExpression(conditional) => {
                    pending.push(&conditional.consequent);
                    pending.push(&conditional.alternate);
                }
                arm if bare_literal_expression(arm) => {}
                _ => return IndexedValueLiteralMode::Literal,
            }
        }
        return IndexedValueLiteralMode::Widened;
    }
    match expr {
        Some(expr) if bare_literal_expression(expr) => IndexedValueLiteralMode::Widened,
        _ => IndexedValueLiteralMode::Literal,
    }
}

/// Whether one unwrapped expression is a bare literal — a scalar literal
/// (a signed numeric or negated bigint literal among them), a template, an
/// object literal or an array literal.
fn bare_literal_expression(expr: &Expression<'_>) -> bool {
    match expr {
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::TemplateLiteral(_)
        | Expression::ObjectExpression(_)
        | Expression::ArrayExpression(_) => true,
        Expression::UnaryExpression(unary) => signed_literal(unary),
        _ => false,
    }
}

/// Whether a unary expression spells a literal of its own value: a signed
/// numeric literal (`-1`, `+1`) or a negated bigint literal (`-1n`). The
/// checker types it as the fresh literal it spells
/// (`checkPrefixUnaryExpression`).
fn signed_literal(unary: &UnaryExpression<'_>) -> bool {
    matches!(
        (unary.operator, &unary.argument),
        (
            UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus,
            Expression::NumericLiteral(_)
        ) | (UnaryOperator::UnaryNegation, Expression::BigIntLiteral(_))
    )
}

/// The type of a scalar literal expression a const context keeps as
/// written: a string, numeric, boolean or bigint literal, a template with
/// no holes, or a signed numeric or negated bigint literal.
fn scalar_literal_type(expr: &Expression<'_>) -> Option<TypeExpr> {
    Some(match expr {
        Expression::StringLiteral(s) => TypeExpr::string_literal(s.value.as_str()),
        Expression::NumericLiteral(n) => TypeExpr::number_literal(n.value),
        Expression::BooleanLiteral(b) => TypeExpr::boolean_literal(b.value),
        Expression::BigIntLiteral(b) => TypeExpr::bigint_literal(false, &b.value),
        Expression::TemplateLiteral(tpl) if tpl.expressions.is_empty() => TypeExpr::string_literal(
            tpl.quasis
                .iter()
                .map(|quasi| verter_type_expr_oxc::template_element_text(&quasi.value))
                .collect::<String>(),
        ),
        Expression::UnaryExpression(unary) if signed_literal(unary) => match &unary.argument {
            Expression::NumericLiteral(n) if unary.operator == UnaryOperator::UnaryNegation => {
                TypeExpr::number_literal(-n.value)
            }
            Expression::NumericLiteral(n) => TypeExpr::number_literal(n.value),
            Expression::BigIntLiteral(b) => TypeExpr::bigint_literal(true, &b.value),
            _ => return None,
        },
        _ => return None,
    })
}

/// The regular literals a call argument nests at its authored positions:
/// each object-literal member and array-literal element (reached through
/// parentheses, `satisfies`, non-null assertions and the branches of a
/// conditional) whose value is, or has a branch that is, a type assertion,
/// a literal or composite inside a const assertion, or a read of a value
/// binding. The
/// checker types such a contributor as the literal it already is, so a
/// mutable location keeps it where it widens a fresh literal
/// (`pu({ v: "a" as "a" })` infers `"a"`, `pu({ v: "a" })` `string`). The
/// argument's own top level is its [`indexed_literal_mode`]'s. Each object
/// or array literal a position's conditional holds is an arm of its own
/// at the positions it nests: the checker types each arm, widening its
/// fresh literals, before the arms join (`c ? { v: "a" as "a" } : { v: "b"
/// }` writes `v` regular in one arm and fresh in the other).
pub fn indexed_literal_provenance(
    expr: &Expression<'_>,
    source: &str,
) -> Option<Arc<verter_type_expr::IndexedLiteralProvenance>> {
    use verter_type_expr::{IndexedLiteralStep, IndexedRegularLiteralSource};
    /// One arm's expression at a position, and whether it is inside a
    /// const assertion, whose literals are written as they are.
    type Arm<'a> = (&'a Expression<'a>, bool);
    struct Pending<'a> {
        path: Vec<IndexedLiteralStep>,
        arms: Vec<Arm<'a>>,
    }
    let mut positions = Vec::new();
    let mut pending = vec![Pending {
        path: Vec::new(),
        arms: vec![(expr, false)],
    }];
    while let Some(Pending { path, arms }) = pending.pop() {
        let mut written = Vec::with_capacity(arms.len());
        let mut composites: Vec<Arm<'_>> = Vec::new();
        for arm in arms {
            let mut regular = Vec::new();
            let mut fresh = Vec::new();
            let mut mixed = false;
            let mut branches = vec![arm];
            while let Some((branch, pinned)) = branches.pop() {
                match branch {
                    Expression::ParenthesizedExpression(parenthesized) => {
                        branches.push((&parenthesized.expression, pinned));
                    }
                    Expression::TSSatisfiesExpression(satisfies) => {
                        branches.push((&satisfies.expression, pinned));
                    }
                    Expression::TSNonNullExpression(non_null) => {
                        branches.push((&non_null.expression, pinned));
                    }
                    Expression::ConditionalExpression(conditional) => {
                        branches.push((&conditional.alternate, pinned));
                        branches.push((&conditional.consequent, pinned));
                    }
                    Expression::TSAsExpression(assertion)
                        if verter_type_expr_oxc::is_const_assertion_type(
                            &assertion.type_annotation,
                        ) =>
                    {
                        branches.push((&assertion.expression, true));
                    }
                    Expression::TSTypeAssertion(assertion)
                        if verter_type_expr_oxc::is_const_assertion_type(
                            &assertion.type_annotation,
                        ) =>
                    {
                        branches.push((&assertion.expression, true));
                    }
                    Expression::TSAsExpression(assertion) => {
                        regular.push(IndexedRegularLiteralSource::Pinned(lower_ts_type(
                            &assertion.type_annotation,
                            source,
                        )))
                    }
                    Expression::TSTypeAssertion(assertion) => {
                        regular.push(IndexedRegularLiteralSource::Pinned(lower_ts_type(
                            &assertion.type_annotation,
                            source,
                        )))
                    }
                    Expression::ObjectExpression(_) | Expression::ArrayExpression(_) => {
                        if pinned {
                            regular.push(IndexedRegularLiteralSource::PinnedComposite);
                        } else {
                            // A composite outside a const context is a fresh
                            // contributor: its nested positions decide their
                            // own literals.
                            mixed = true;
                        }
                        composites.push((branch, pinned));
                    }
                    Expression::Identifier(identifier) if identifier.name == "undefined" => {}
                    Expression::NullLiteral(_)
                    | Expression::FunctionExpression(_)
                    | Expression::ArrowFunctionExpression(_) => {}
                    Expression::Identifier(_) | Expression::StaticMemberExpression(_) => {
                        match indexed_read_path(branch) {
                            Some((path, root)) => regular.push(IndexedRegularLiteralSource::Read {
                                value: ValueRef {
                                    path,
                                    type_args: Vec::new(),
                                },
                                root,
                            }),
                            None => mixed = true,
                        }
                    }
                    branch => match scalar_literal_type(branch) {
                        Some(literal) if pinned => {
                            regular.push(IndexedRegularLiteralSource::Pinned(literal));
                        }
                        Some(literal) => {
                            if let TypeExpr::Literal(literal) = &literal {
                                fresh.push(literal.clone());
                            }
                            mixed = true;
                        }
                        None => mixed = true,
                    },
                }
            }
            written.push(verter_type_expr::IndexedLiteralArm {
                regular: Arc::from(regular.into_boxed_slice()),
                mixed,
                fresh: Arc::from(fresh.into_boxed_slice()),
            });
        }
        if !path.is_empty() && written.iter().any(|arm| !arm.regular.is_empty()) {
            positions.push(verter_type_expr::IndexedLiteralPosition {
                path: Arc::from(path.as_slice()),
                arms: Arc::from(written.into_boxed_slice()),
            });
        }
        // The positions the composites nest, each written by every
        // composite that holds it, in source order.
        let mut nested: Vec<(IndexedLiteralStep, Vec<Arm<'_>>)> = Vec::new();
        let mut nested_at: rustc_hash::FxHashMap<IndexedLiteralStep, usize> =
            rustc_hash::FxHashMap::default();
        for (composite, pinned) in composites {
            let mut held: Vec<(IndexedLiteralStep, &Expression<'_>)> = Vec::new();
            let mut held_at: rustc_hash::FxHashMap<IndexedLiteralStep, usize> =
                rustc_hash::FxHashMap::default();
            match composite {
                Expression::ObjectExpression(object) => {
                    for property in &object.properties {
                        let ObjectPropertyKind::ObjectProperty(property) = property else {
                            continue;
                        };
                        if property.method || !matches!(property.kind, PropertyKind::Init) {
                            continue;
                        }
                        let Some(key) = lower_property_key(&property.key, source).cloned_known()
                        else {
                            continue;
                        };
                        let step = IndexedLiteralStep::Member(key);
                        // A later member of the same key is the one the
                        // object holds.
                        match held_at.get(&step) {
                            Some(&at) => held[at].1 = &property.value,
                            None => {
                                held_at.insert(step.clone(), held.len());
                                held.push((step, &property.value));
                            }
                        }
                    }
                }
                // A spread or an elision makes the literal no tuple: its
                // elements, and those of each array literal a spread
                // spreads, are the arms of its one element type.
                Expression::ArrayExpression(array)
                    if array.elements.iter().any(|element| {
                        matches!(
                            element,
                            oxc_ast::ast::ArrayExpressionElement::SpreadElement(_)
                                | oxc_ast::ast::ArrayExpressionElement::Elision(_)
                        )
                    }) =>
                {
                    let mut spread = vec![array];
                    while let Some(array) = spread.pop() {
                        for element in &array.elements {
                            let element = match element {
                                oxc_ast::ast::ArrayExpressionElement::SpreadElement(element) => {
                                    if let Expression::ArrayExpression(source) =
                                        element.argument.without_parentheses()
                                    {
                                        spread.push(source);
                                        continue;
                                    }
                                    &element.argument
                                }
                                element => match element.as_expression() {
                                    Some(element) => element,
                                    None => continue,
                                },
                            };
                            held.push((IndexedLiteralStep::Elements, element));
                        }
                    }
                }
                Expression::ArrayExpression(array) => {
                    for (index, element) in array.elements.iter().enumerate() {
                        if let (Some(element), Ok(index)) =
                            (element.as_expression(), u32::try_from(index))
                        {
                            held.push((IndexedLiteralStep::Element(index), element));
                        }
                    }
                }
                _ => {}
            }
            for (step, expr) in held {
                match nested_at.get(&step) {
                    Some(&at) => nested[at].1.push((expr, pinned)),
                    None => {
                        nested_at.insert(step.clone(), nested.len());
                        nested.push((step, vec![(expr, pinned)]));
                    }
                }
            }
        }
        for (step, arms) in nested.into_iter().rev() {
            let mut path = path.clone();
            path.push(step);
            pending.push(Pending { path, arms });
        }
    }
    (!positions.is_empty()).then(|| {
        Arc::new(verter_type_expr::IndexedLiteralProvenance {
            positions: Arc::from(positions.into_boxed_slice()),
        })
    })
}

/// The dotted path of an identifier read (`o`) or a member read off a
/// chain of identifiers (`o.a.b`), and the span of the identifier it
/// starts from.
fn indexed_read_path(expr: &Expression<'_>) -> Option<(Vec<String>, verter_span::Span)> {
    let mut path = Vec::new();
    let mut cursor = expr;
    loop {
        match cursor {
            Expression::StaticMemberExpression(member) => {
                path.push(member.property.name.to_string());
                cursor = &member.object;
            }
            Expression::Identifier(identifier) => {
                path.push(identifier.name.to_string());
                path.reverse();
                return Some((
                    path,
                    verter_span::Span::new(identifier.span.start, identifier.span.end),
                ));
            }
            _ => return None,
        }
    }
}

/// Whether an object or array literal holds, as a property value or an
/// element at any depth of literal nesting, a function value whose return
/// derives from a statement block: an arrow function with a block body or a
/// function expression, without a return annotation, or a `get` / `set`
/// accessor, whose property is its read type. The value inference
/// types an expression body directly, but a block body's return is the flow
/// evaluator's, so such a literal is typed where it is written by the flow
/// evaluator. Facts and function discovery use this same classification.
pub(super) fn literal_holds_block_bodied_function(mut expression: &Expression<'_>) -> bool {
    loop {
        expression = match expression {
            Expression::ParenthesizedExpression(parenthesized) => &parenthesized.expression,
            Expression::TSSatisfiesExpression(satisfies) => &satisfies.expression,
            Expression::TSNonNullExpression(non_null) => &non_null.expression,
            Expression::TSAsExpression(assertion)
                if verter_type_expr_oxc::is_const_assertion_type(&assertion.type_annotation) =>
            {
                &assertion.expression
            }
            Expression::ObjectExpression(_) | Expression::ArrayExpression(_) => break,
            _ => return false,
        };
    }
    let mut pending = vec![expression];
    while let Some(expression) = pending.pop() {
        match expression {
            Expression::ParenthesizedExpression(parenthesized) => {
                pending.push(&parenthesized.expression);
            }
            Expression::TSSatisfiesExpression(satisfies) => pending.push(&satisfies.expression),
            Expression::TSNonNullExpression(non_null) => pending.push(&non_null.expression),
            Expression::TSAsExpression(assertion)
                if verter_type_expr_oxc::is_const_assertion_type(&assertion.type_annotation) =>
            {
                pending.push(&assertion.expression);
            }
            Expression::ObjectExpression(object) => {
                // An accessor's body is a statement block, and the literal's
                // property is the accessor's read type, which the flow
                // evaluator derives from that body (or the annotation).
                if object.properties.iter().any(|property| {
                    matches!(property, ObjectPropertyKind::ObjectProperty(property)
                        if matches!(property.kind, PropertyKind::Get | PropertyKind::Set))
                }) {
                    return true;
                }
                pending.extend(
                    object
                        .properties
                        .iter()
                        .filter_map(|property| match property {
                            ObjectPropertyKind::ObjectProperty(property)
                                if matches!(property.kind, PropertyKind::Init)
                                    && !property.method =>
                            {
                                Some(&property.value)
                            }
                            _ => None,
                        }),
                );
            }
            Expression::ArrayExpression(array) => {
                pending.extend(
                    array
                        .elements
                        .iter()
                        .filter_map(|element| element.as_expression()),
                );
            }
            Expression::ArrowFunctionExpression(arrow)
                if arrow.get_expression().is_none() && arrow.return_type.is_none() =>
            {
                return true;
            }
            Expression::FunctionExpression(function)
                if function.body.is_some() && function.return_type.is_none() =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// A declarator whose object literal is contextually typed by a `satisfies`
/// type, so its value needs the initializer's flow evaluation: the
/// contextual type types its method bodies, and decides which member
/// literals widen (`{ a: 1 } satisfies { a: number }` is `{ a: number }`,
/// `{ a: 1 } satisfies { a: 1 }` keeps `{ a: 1 }`). Facts and function
/// discovery use this same classification.
pub(super) fn contextual_object_initializer(mut expression: &Expression<'_>) -> bool {
    let mut contextual = false;
    loop {
        expression = match expression {
            Expression::ParenthesizedExpression(parenthesized) => &parenthesized.expression,
            Expression::TSSatisfiesExpression(satisfies) => {
                contextual = true;
                &satisfies.expression
            }
            _ => return contextual && matches!(expression, Expression::ObjectExpression(_)),
        };
    }
}

/// A declarator initializer reading a member through a computed key
/// (`d["data-foo"]`) or an optional chain (`o.a?.b`): the flow evaluator
/// reads such a member — the index signature a key matches, the `undefined`
/// a short-circuiting chain adds — where value inference has no member path
/// for it. Facts and function discovery use this same classification.
pub(super) fn flow_typed_member_read(mut expression: &Expression<'_>) -> bool {
    loop {
        expression = match expression {
            Expression::ParenthesizedExpression(parenthesized) => &parenthesized.expression,
            Expression::TSNonNullExpression(non_null) => &non_null.expression,
            Expression::StaticMemberExpression(member) => &member.object,
            Expression::PrivateFieldExpression(member) => &member.object,
            Expression::ComputedMemberExpression(_) | Expression::ChainExpression(_) => {
                return true
            }
            _ => return false,
        };
    }
}

/// Whether one argument position is CONTEXT-SENSITIVE — the ONE
/// classification every indexed call record and the flow IR's call arguments
/// share.
///
/// A function-valued argument (arrow or function expression) at least one of
/// whose parameters carries no authored type annotation has no self-contained
/// type: TypeScript withholds such an argument from the first inference pass
/// so the eager arguments fix the call's type arguments first. The
/// classification is purely structural over the authored parameter list — the
/// lowered parameter type cannot express it, because an explicit `: any`
/// lowers exactly like a missing annotation. A function expression or an
/// object literal method without an explicit `this` parameter is context
/// sensitive whatever its parameters (its `this` is contextually typed),
/// and a generic function never is.
///
/// The checker's `isContextSensitive` reaches through the expressions that
/// hand their context on: an object literal is context sensitive when a
/// property's value or a method is, an array literal when an element is,
/// a conditional when a branch is, and `a || b` / `a ?? b` when an
/// operand is. A parenthesised wrapper is transparent. Read from an
/// explicit stack.
pub fn indexed_context_sensitive(expr: Option<&Expression<'_>>) -> bool {
    let mut pending: Vec<&Expression<'_>> = expr.into_iter().collect();
    while let Some(expr) = pending.pop() {
        let params = match expr {
            Expression::ParenthesizedExpression(parenthesized) => {
                pending.push(&parenthesized.expression);
                continue;
            }
            // A generic function is not context sensitive
            // (`hasContextSensitiveParameters`).
            Expression::ArrowFunctionExpression(arrow) if arrow.type_parameters.is_some() => {
                continue;
            }
            Expression::FunctionExpression(function) if function.type_parameters.is_some() => {
                continue;
            }
            // An arrow function whose expression body is context sensitive
            // is (`hasContextSensitiveReturnExpression`).
            Expression::ArrowFunctionExpression(arrow) => {
                if arrow.return_type.is_none() {
                    if let Some(body) = arrow.get_expression() {
                        pending.push(body);
                    }
                }
                &arrow.params
            }
            // A function expression or method with no explicit `this`
            // parameter has an implicit one its context types.
            Expression::FunctionExpression(function) if function.this_param.is_none() => {
                return true;
            }
            Expression::FunctionExpression(function) => &function.params,
            Expression::ObjectExpression(object) => {
                for property in &object.properties {
                    if let ObjectPropertyKind::ObjectProperty(property) = property {
                        // An accessor is no context-sensitive member.
                        if matches!(property.kind, PropertyKind::Init) {
                            pending.push(&property.value);
                        }
                    }
                }
                continue;
            }
            Expression::ArrayExpression(array) => {
                pending.extend(
                    array
                        .elements
                        .iter()
                        .filter_map(|element| element.as_expression()),
                );
                continue;
            }
            Expression::ConditionalExpression(conditional) => {
                pending.push(&conditional.consequent);
                pending.push(&conditional.alternate);
                continue;
            }
            Expression::LogicalExpression(logical)
                if matches!(
                    logical.operator,
                    oxc_syntax::operator::LogicalOperator::Or
                        | oxc_syntax::operator::LogicalOperator::Coalesce
                ) =>
            {
                pending.push(&logical.left);
                pending.push(&logical.right);
                continue;
            }
            _ => continue,
        };
        if params
            .items
            .iter()
            .any(|param| param.type_annotation.is_none())
            || params
                .rest
                .as_ref()
                .is_some_and(|rest| rest.type_annotation.is_none())
        {
            return true;
        }
    }
    false
}

fn indexed_callee_and_receiver(
    callee: &Expression<'_>,
    source: &str,
    observe: &mut Option<&mut dyn FnMut(IndexedCallReadSite, IndexedValueReadRoot)>,
) -> (IndexedValueExpression, Option<Box<IndexedValueExpression>>) {
    let receiver = indexed_record_receiver(callee).map(|receiver| {
        let mut read_root = IndexedValueReadRoot::NonBinding;
        let lowered = lower_indexed_value_expression_with_policy_and_read_root(
            receiver,
            source,
            MemberLiteralPolicy::Widen,
            observe.as_ref().map(|_| &mut read_root),
        );
        if let Some(observe) = observe {
            observe(IndexedCallReadSite::Receiver, read_root);
        }
        Box::new(lowered)
    });
    (lower_indexed_value_expression(callee, source), receiver)
}

pub fn lower_indexed_call_expression(
    call: &oxc_ast::ast::CallExpression<'_>,
    source: &str,
) -> IndexedValueCall {
    match lower_nested_indexed_calls(IndexedNode::Call(IndexedCallNode::Call(call)), source) {
        IndexedValueExpression::Call(call) => call,
        _ => unreachable!("a call lowers to its call record"),
    }
}

/// Lower one call while reporting exact direct-input source provenance.
/// Each argument ordinal, including a spread, is reported once. A receiver
/// is reported exactly when the lowered call contains one. Nested calls use
/// their ordinary lowering and do not report into this observer.
/// Authored whole type queries are distinct from runtime operand reads.
///
/// `frame_lowered` names, by ordinal, the arguments the caller lowers and
/// evaluates itself (a flow frame's frame-lowered arguments): such an
/// argument that is a direct call keeps no record of its own
/// ([`IndexedValueExpression::UnsupportedCall`] at its point), so a nest of
/// calls read call by call is not lowered again at every level.
pub fn lower_indexed_call_expression_with_read_roots(
    call: &oxc_ast::ast::CallExpression<'_>,
    source: &str,
    observe: &mut dyn FnMut(IndexedCallReadSite, IndexedValueReadRoot),
    frame_lowered: &[bool],
) -> IndexedValueCall {
    lower_indexed_call_expression_observed(call, source, Some(observe), frame_lowered)
}

fn lower_indexed_call_expression_observed(
    call: &oxc_ast::ast::CallExpression<'_>,
    source: &str,
    mut observe: Option<&mut dyn FnMut(IndexedCallReadSite, IndexedValueReadRoot)>,
    frame_lowered: &[bool],
) -> IndexedValueCall {
    let (callee, receiver) = indexed_callee_and_receiver(&call.callee, source, &mut observe);
    IndexedValueCall {
        point: call.span.start,
        report_point: indexed_call_report_span(&call.callee).0,
        report_end: indexed_call_report_span(&call.callee).1,
        kind: IndexedValueCallKind::Call,
        callee: Box::new(callee),
        receiver,
        args: lower_indexed_call_arguments(&call.arguments, source, observe, frame_lowered),
        explicit_type_args: lower_indexed_explicit_type_arguments(
            call.type_arguments.as_deref(),
            source,
        ),
    }
}

/// The construct twin of [`lower_indexed_call_expression_with_read_roots`]:
/// a `new` expression reports its argument ordinals the same way. It has no
/// receiver, so only arguments are reported.
pub fn lower_indexed_new_expression_with_read_roots(
    call: &oxc_ast::ast::NewExpression<'_>,
    source: &str,
    observe: &mut dyn FnMut(IndexedCallReadSite, IndexedValueReadRoot),
    frame_lowered: &[bool],
) -> IndexedValueCall {
    lower_indexed_new_expression_observed(call, source, Some(observe), frame_lowered)
}

fn lower_indexed_new_expression_observed(
    call: &oxc_ast::ast::NewExpression<'_>,
    source: &str,
    observe: Option<&mut dyn FnMut(IndexedCallReadSite, IndexedValueReadRoot)>,
    frame_lowered: &[bool],
) -> IndexedValueCall {
    IndexedValueCall {
        point: call.span.start,
        report_point: call.span.start,
        report_end: call.span.end,
        kind: IndexedValueCallKind::Construct,
        callee: Box::new(lower_indexed_value_expression(&call.callee, source)),
        receiver: None,
        args: lower_indexed_call_arguments(&call.arguments, source, observe, frame_lowered),
        explicit_type_args: lower_indexed_explicit_type_arguments(
            call.type_arguments.as_deref(),
            source,
        ),
    }
}

/// The tagged-template twin of
/// [`lower_indexed_call_expression_with_read_roots`]: `` tag`a${x}b` `` is
/// a call of `tag` whose first argument is the template strings (a
/// non-binding read) and whose remaining arguments are the substitutions,
/// in order. Every ordinal and the tag's receiver are reported exactly as
/// a call's are.
pub fn lower_indexed_tagged_template_expression_with_read_roots(
    tagged: &oxc_ast::ast::TaggedTemplateExpression<'_>,
    source: &str,
    observe: &mut dyn FnMut(IndexedCallReadSite, IndexedValueReadRoot),
) -> IndexedValueCall {
    lower_indexed_tagged_template_expression_observed(tagged, source, Some(observe))
}

fn lower_indexed_tagged_template_expression_observed(
    tagged: &oxc_ast::ast::TaggedTemplateExpression<'_>,
    source: &str,
    mut observe: Option<&mut dyn FnMut(IndexedCallReadSite, IndexedValueReadRoot)>,
) -> IndexedValueCall {
    let (callee, receiver) = indexed_callee_and_receiver(&tagged.tag, source, &mut observe);
    let mut args = Vec::with_capacity(tagged.quasi.expressions.len() + 1);
    if let Some(observe) = observe.as_mut() {
        observe(
            IndexedCallReadSite::Argument(0),
            IndexedValueReadRoot::NonBinding,
        );
    }
    args.push(IndexedValueCallArg {
        expression: IndexedValueExpression::TemplateStrings {
            point: tagged.quasi.span.start,
        },
        point: tagged.quasi.span.start,
        spread: false,
        literal_mode: IndexedValueLiteralMode::Literal,
        literal_provenance: None,
        context_sensitive: false,
        function_return_source: None,
        report: IndexedReportSite {
            point: tagged.quasi.span.start,
            end: tagged.quasi.span.end,
            form: None,
        },
    });
    for (index, expression) in tagged.quasi.expressions.iter().enumerate() {
        args.push(lower_indexed_call_argument(
            expression,
            indexed_report_site(expression),
            false,
            index + 1,
            source,
            &mut observe,
            false,
        ));
    }
    IndexedValueCall {
        point: tagged.span.start,
        report_point: tagged.span.start,
        report_end: tagged.span.end,
        kind: IndexedValueCallKind::Call,
        callee: Box::new(callee),
        receiver,
        args: Arc::from(args.into_boxed_slice()),
        explicit_type_args: lower_indexed_explicit_type_arguments(
            tagged.type_arguments.as_deref(),
            source,
        ),
    }
}

/// The argument list of one call or `new` expression, each ordinal
/// (including a spread) reported to `observe` exactly once.
fn lower_indexed_call_arguments(
    arguments: &[oxc_ast::ast::Argument<'_>],
    source: &str,
    mut observe: Option<&mut dyn FnMut(IndexedCallReadSite, IndexedValueReadRoot)>,
    frame_lowered: &[bool],
) -> Arc<[IndexedValueCallArg]> {
    let args = arguments
        .iter()
        .enumerate()
        .map(|(ordinal, argument)| {
            let frame_lowered = frame_lowered.get(ordinal).copied().unwrap_or(false);
            match argument {
                oxc_ast::ast::Argument::SpreadElement(spread) => lower_indexed_call_argument(
                    &spread.argument,
                    indexed_argument_report_site(argument),
                    true,
                    ordinal,
                    source,
                    &mut observe,
                    frame_lowered,
                ),
                argument => lower_indexed_call_argument(
                    argument.to_expression(),
                    indexed_argument_report_site(argument),
                    false,
                    ordinal,
                    source,
                    &mut observe,
                    frame_lowered,
                ),
            }
        })
        .collect::<Vec<_>>();
    Arc::from(args.into_boxed_slice())
}

/// One argument position, reported to `observe` at `ordinal` exactly once.
fn lower_indexed_call_argument(
    expression: &Expression<'_>,
    report: IndexedReportSite,
    spread: bool,
    ordinal: usize,
    source: &str,
    observe: &mut Option<&mut dyn FnMut(IndexedCallReadSite, IndexedValueReadRoot)>,
    frame_lowered: bool,
) -> IndexedValueCallArg {
    let mut read_root = IndexedValueReadRoot::NonBinding;
    let lowered = match indexed_value_step(
        expression,
        source,
        MemberLiteralPolicy::Argument,
        observe.as_ref().map(|_| &mut read_root),
    ) {
        IndexedValueStep::Lowered(lowered) => lowered,
        // A direct call the caller lowers and evaluates itself.
        IndexedValueStep::Call(IndexedCallNode::Call(_)) if frame_lowered => {
            IndexedValueExpression::UnsupportedCall {
                point: expression.span().start,
            }
        }
        IndexedValueStep::Call(node) => lower_nested_indexed_calls(IndexedNode::Call(node), source),
        IndexedValueStep::Member(object, name) => {
            lower_nested_indexed_calls(IndexedNode::Member(object, name), source)
        }
    };
    if let Some(observe) = observe.as_mut() {
        observe(IndexedCallReadSite::Argument(ordinal), read_root);
    }
    IndexedValueCallArg {
        expression: lowered,
        point: expression.span().start,
        spread,
        literal_mode: indexed_literal_mode(Some(expression)),
        literal_provenance: indexed_literal_provenance(expression, source),
        context_sensitive: indexed_context_sensitive(Some(expression)),
        function_return_source: None,
        report,
    }
}

/// Where the checker reports a diagnostic about a whole call whose callee
/// is `callee` (`getDiagnosticSpanForCallNode`): a property access's name,
/// otherwise the callee expression.
fn indexed_call_report_span(callee: &Expression<'_>) -> (u32, u32) {
    let span = match callee {
        Expression::StaticMemberExpression(member) => member.property.span,
        Expression::PrivateFieldExpression(member) => member.field.span,
        callee => callee.span(),
    };
    (span.start, span.end)
}

/// Where the checker reports a relation failure of one call argument: the
/// argument node's start — a spread's `...` — and, for an argument that is
/// not a spread, its expression's elaborated form.
fn indexed_argument_report_site(argument: &oxc_ast::ast::Argument<'_>) -> IndexedReportSite {
    match argument {
        oxc_ast::ast::Argument::SpreadElement(spread) => IndexedReportSite {
            point: spread.span.start,
            end: spread.span.end,
            form: None,
        },
        argument => indexed_report_site(argument.to_expression()),
    }
}

/// Where the checker reports a relation failure of `expression`'s value,
/// and the authored form it elaborates the failure into (`elaborateError`):
/// an arrow function whose body is an expression and none of whose
/// parameters is annotated (`elaborateArrowFunction`), an object literal
/// (`elaborateObjectLiteral`) or an array literal (`elaborateArrayLiteral`),
/// through parentheses. Nested forms are walked from an explicit stack, so
/// source nesting never costs native stack.
fn indexed_report_site(expression: &Expression<'_>) -> IndexedReportSite {
    /// One site's elaborated shape; children are named by their index in the
    /// node list, always allocated after their parent.
    enum Shape {
        Whole,
        Unmodelled,
        Arrow(usize),
        Object(Vec<(Arc<str>, u32, u32, Option<usize>)>),
        Array(Vec<usize>),
    }
    fn child<'a, 'b>(
        expression: &'a Expression<'b>,
        nodes: &mut Vec<(u32, u32, Shape)>,
        pending: &mut Vec<(usize, &'a Expression<'b>)>,
    ) -> usize {
        nodes.push((expression.span().start, expression.span().end, Shape::Whole));
        pending.push((nodes.len() - 1, expression));
        nodes.len() - 1
    }

    let mut nodes: Vec<(u32, u32, Shape)> = Vec::new();
    let mut pending = Vec::new();
    child(expression, &mut nodes, &mut pending);
    while let Some((index, mut expression)) = pending.pop() {
        while let Expression::ParenthesizedExpression(parenthesized) = expression {
            expression = &parenthesized.expression;
        }
        nodes[index].2 = match expression {
            Expression::ArrowFunctionExpression(arrow) => {
                let annotated = arrow
                    .params
                    .items
                    .iter()
                    .any(|param| param.type_annotation.is_some())
                    || arrow
                        .params
                        .rest
                        .as_ref()
                        .is_some_and(|rest| rest.type_annotation.is_some());
                match arrow.get_expression() {
                    Some(body) if !annotated => Shape::Arrow(child(body, &mut nodes, &mut pending)),
                    _ => Shape::Whole,
                }
            }
            Expression::ObjectExpression(object) => {
                let mut properties = Vec::with_capacity(object.properties.len());
                let mut modelled = true;
                for property in &object.properties {
                    let oxc_ast::ast::ObjectPropertyKind::ObjectProperty(property) = property
                    else {
                        modelled = false;
                        break;
                    };
                    let name: Arc<str> = match &property.key {
                        oxc_ast::ast::PropertyKey::StaticIdentifier(identifier) => {
                            Arc::from(identifier.name.as_str())
                        }
                        oxc_ast::ast::PropertyKey::StringLiteral(literal) if !property.computed => {
                            Arc::from(literal.value.as_str())
                        }
                        _ => {
                            modelled = false;
                            break;
                        }
                    };
                    let value = (property.kind == oxc_ast::ast::PropertyKind::Init
                        && !property.method
                        && !property.shorthand)
                        .then(|| child(&property.value, &mut nodes, &mut pending));
                    properties.push((
                        name,
                        property.key.span().start,
                        property.key.span().end,
                        value,
                    ));
                }
                if modelled {
                    Shape::Object(properties)
                } else {
                    Shape::Unmodelled
                }
            }
            Expression::ArrayExpression(array) => {
                let mut elements = Vec::with_capacity(array.elements.len());
                let mut modelled = true;
                for element in &array.elements {
                    match element {
                        oxc_ast::ast::ArrayExpressionElement::SpreadElement(_)
                        | oxc_ast::ast::ArrayExpressionElement::Elision(_) => {
                            modelled = false;
                            break;
                        }
                        element => {
                            elements.push(child(element.to_expression(), &mut nodes, &mut pending))
                        }
                    }
                }
                if modelled {
                    Shape::Array(elements)
                } else {
                    Shape::Unmodelled
                }
            }
            Expression::TSAsExpression(assertion)
                if matches!(
                    &assertion.type_annotation,
                    oxc_ast::ast::TSType::TSTypeReference(reference)
                        if matches!(&reference.type_name, oxc_ast::ast::TSTypeName::IdentifierReference(name) if name.name == "const")
                ) =>
            {
                Shape::Unmodelled
            }
            Expression::AssignmentExpression(_) | Expression::SequenceExpression(_) => {
                Shape::Unmodelled
            }
            _ => Shape::Whole,
        };
    }

    let mut sites: Vec<Option<IndexedReportSite>> = (0..nodes.len()).map(|_| None).collect();
    let take = |sites: &mut Vec<Option<IndexedReportSite>>, child: usize| {
        sites[child]
            .take()
            .expect("a child site is built before its parent")
    };
    for (index, (point, end, shape)) in nodes.into_iter().enumerate().rev() {
        let form = match shape {
            Shape::Whole => None,
            Shape::Unmodelled => Some(IndexedElaborationForm::Unmodelled),
            Shape::Arrow(body) => Some(IndexedElaborationForm::Arrow(Box::new(take(
                &mut sites, body,
            )))),
            Shape::Object(properties) => Some(IndexedElaborationForm::Object(Arc::from(
                properties
                    .into_iter()
                    .map(|(name, point, end, value)| IndexedElaboratedProperty {
                        name,
                        point,
                        end,
                        value: value.map(|value| take(&mut sites, value)),
                    })
                    .collect::<Vec<_>>(),
            ))),
            Shape::Array(elements) => Some(IndexedElaborationForm::Array(Arc::from(
                elements
                    .into_iter()
                    .map(|element| take(&mut sites, element))
                    .collect::<Vec<_>>(),
            ))),
        };
        sites[index] = Some(IndexedReportSite { point, end, form });
    }
    sites[0].take().expect("the root site is built")
}

fn lower_indexed_explicit_type_arguments(
    type_arguments: Option<&oxc_ast::ast::TSTypeParameterInstantiation<'_>>,
    source: &str,
) -> Arc<[TypeExpr]> {
    let explicit_type_args = type_arguments
        .map(|arguments| {
            arguments
                .params
                .iter()
                .map(|argument| lower_ts_type(argument, source))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Arc::from(explicit_type_args.into_boxed_slice())
}

/// Whether lowering `expr` as a VALUE would fabricate a type for a call it
/// has no authority over.
///
/// Value-expression inference carries no call authority: a call position
/// lowers to `any`. At the top level that `any` is the honest
/// "unrepresentable" answer, but NESTED inside an otherwise typed shape
/// (`{ v: f() }` folded through a spread, `[f(), ...xs]`) it publishes as a
/// real member/element type the engine never resolved. An authoritative
/// `as T` assertion pins the whole expression's type, so a call underneath
/// one is not fabricated.
///
/// The question is whether the expression's own type DERIVES from a call,
/// not whether a call appears anywhere inside it: a form whose type this
/// lowering fixes syntactically answers the same thing however its
/// sub-expressions evaluate, so a call underneath one is not fabricated
/// either.
pub fn value_inference_fabricates_a_call(expr: &Expression<'_>, source: &str) -> bool {
    !has_authoritative_value_assertion(expr) && value_type_derives_from_a_call(expr, source)
}

fn value_type_derives_from_a_call(expr: &Expression<'_>, source: &str) -> bool {
    #[derive(Default)]
    struct CallProbe(bool);

    impl<'a> Visit<'a> for CallProbe {
        fn visit_call_expression(&mut self, _call: &oxc_ast::ast::CallExpression<'a>) {
            self.0 = true;
        }

        fn visit_new_expression(&mut self, _call: &oxc_ast::ast::NewExpression<'a>) {
            self.0 = true;
        }

        // A tagged template CALLS its tag: its type is the tag's return.
        fn visit_tagged_template_expression(
            &mut self,
            _tagged: &oxc_ast::ast::TaggedTemplateExpression<'a>,
        ) {
            self.0 = true;
        }

        fn visit_function(
            &mut self,
            _function: &oxc_ast::ast::Function<'a>,
            _flags: oxc_syntax::scope::ScopeFlags,
        ) {
        }

        fn visit_arrow_function_expression(
            &mut self,
            _arrow: &oxc_ast::ast::ArrowFunctionExpression<'a>,
        ) {
        }

        // A template literal is `string` whatever its interpolations
        // evaluate to (an EMPTY one is its own string literal), so an
        // interpolated call contributes nothing to the answer.
        fn visit_template_literal(&mut self, _template: &oxc_ast::ast::TemplateLiteral<'a>) {}

        // A conditional's value is one of its branches; a call in its test
        // decides which, never what either branch is.
        fn visit_conditional_expression(
            &mut self,
            conditional: &oxc_ast::ast::ConditionalExpression<'a>,
        ) {
            self.visit_expression(&conditional.consequent);
            self.visit_expression(&conditional.alternate);
        }
    }

    // A member read, a parenthesis or a non-null assertion is what its
    // object is (the probe walks nothing else of it): the object answers,
    // read down the chain here. A member of a call (`b.m().m().m`, the
    // callee of a receiver chain) answers at once, not after a
    // containment scan of the whole chain's text for every link.
    let mut expr = expr;
    loop {
        expr = match expr {
            Expression::StaticMemberExpression(member) => &member.object,
            Expression::PrivateFieldExpression(member) => &member.object,
            Expression::ParenthesizedExpression(paren) => &paren.expression,
            Expression::TSNonNullExpression(non_null) => &non_null.expression,
            Expression::CallExpression(_)
            | Expression::NewExpression(_)
            | Expression::TaggedTemplateExpression(_) => return true,
            // A function value is its own frame, which the probe never
            // enters: it answers at once, not after a containment scan of
            // the body it skips (a callback nest's every level scanned the
            // whole nest below it).
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => {
                return false
            }
            _ => break,
        };
    }
    let mut probe = CallProbe::default();
    #[cfg(test)]
    CALL_PROBE_SCANNED.with(|scanned| scanned.set(scanned.get() + expr.span().size() as usize));
    // A walk refused its stack is taken as a call, the conservative answer;
    // the operation around it is refused with the refusal.
    verter_parser::oxc_parse::leased_span_walk(source, expr.span(), || probe.visit_expression(expr))
        .map_or(true, |()| probe.0)
}

#[cfg(test)]
thread_local! {
    /// The source bytes [`value_type_derives_from_a_call`]'s containment
    /// scans read on this thread; test-only.
    static CALL_PROBE_SCANNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The source bytes the call probe's containment scans read on this
/// thread so far (test-only).
#[cfg(test)]
pub(crate) fn call_probe_scanned_bytes_for_tests() -> usize {
    CALL_PROBE_SCANNED.with(std::cell::Cell::get)
}
