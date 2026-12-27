use oxc_ast::ast::*;
use oxc_ast::Comment;

use oxc_span::GetSpan;
use verter_analyzer_mint::MemberListAnchorMint;
use verter_type_expr::{TopLevelOwnerId, TypeExpr};

use rustc_hash::{FxHashMap, FxHashSet};
use verter_session_query::analysis::top_level_owners::TopLevelOwnerTable;

use verter_session_query::analysis::types::{
    AnalyzedDefaultValue, AnalyzedEmitField, AnalyzedExposeField, AnalyzedMacro, AnalyzedMacroKind,
    AnalyzedOptionsField, AnalyzedPropField, AnalyzedSlotField, AnalyzedSlotFieldBinding, JsdocTag,
    MacroAnchor, MacroAnchorUnsupported, MacroEditAnchors, MacroTypeDepUsage, MemberListAnchor,
    ResolvedLocalType, TypeResolutionSource,
};

/// Classify a callee name as a Vue compiler macro.
fn classify_macro(name: &str) -> Option<AnalyzedMacroKind> {
    match name {
        "defineProps" => Some(AnalyzedMacroKind::DefineProps),
        "defineEmits" => Some(AnalyzedMacroKind::DefineEmits),
        "defineModel" => Some(AnalyzedMacroKind::DefineModel),
        "defineExpose" => Some(AnalyzedMacroKind::DefineExpose),
        "defineOptions" => Some(AnalyzedMacroKind::DefineOptions),
        "defineSlots" => Some(AnalyzedMacroKind::DefineSlots),
        "withDefaults" => Some(AnalyzedMacroKind::WithDefaults),
        _ => None,
    }
}

/// Collect all type reference names from a TypeScript type annotation.
///
/// Walks recursively through the type AST and collects every `TSTypeReference`
/// identifier name. This includes both user-defined types and built-in generics
/// like `Partial`, `Required`, etc.
///
/// # Examples
/// - `{foo: MyType}` → `["MyType"]`
/// - `MyType` → `["MyType"]`
/// - `MyType & OtherType` → `["MyType", "OtherType"]`
/// - `{foo: string, bar: number}` → `[]`
/// - `Partial<MyType>` → `["Partial", "MyType"]`
pub fn collect_type_references(ts_type: &TSType<'_>) -> Vec<String> {
    let mut refs = Vec::new();
    collect_type_references_recursive(ts_type, &mut refs);
    refs
}

/// The type references in `ts_type`, in source order, collected from an
/// explicit stack of pending types, so a deeply nested type costs heap, not
/// native stack.
fn collect_type_references_recursive(ts_type: &TSType<'_>, refs: &mut Vec<String>) {
    let mut pending = vec![ts_type];
    while let Some(ts_type) = pending.pop() {
        // Types are pushed in order, then reversed, so they pop in order.
        let from = pending.len();
        match ts_type {
            TSType::TSTypeReference(type_ref) => {
                // Collect the type name
                match &type_ref.type_name {
                    TSTypeName::IdentifierReference(id) => {
                        refs.push(id.name.to_string());
                    }
                    TSTypeName::QualifiedName(qualified) => {
                        refs.extend(type_ref_root_name(&qualified.left));
                    }
                    _ => {}
                }
                // Also recurse into type arguments: e.g., Partial<MyType>
                if let Some(params) = &type_ref.type_arguments {
                    for param in &params.params {
                        pending.push(param);
                    }
                }
            }
            TSType::TSUnionType(union_type) => {
                for ty in &union_type.types {
                    pending.push(ty);
                }
            }
            TSType::TSIntersectionType(intersection) => {
                for ty in &intersection.types {
                    pending.push(ty);
                }
            }
            TSType::TSTypeLiteral(literal) => {
                for member in &literal.members {
                    match member {
                        TSSignature::TSPropertySignature(prop) => {
                            if let Some(ref ta) = prop.type_annotation {
                                pending.push(&ta.type_annotation);
                            }
                        }
                        TSSignature::TSMethodSignature(method) => {
                            if let Some(ref ret) = method.return_type {
                                pending.push(&ret.type_annotation);
                            }
                            // In OXC 0.112, type annotations are on FormalParameter, not BindingPattern
                            for param in &method.params.items {
                                if let Some(ref ta) = param.type_annotation {
                                    pending.push(&ta.type_annotation);
                                }
                            }
                        }
                        TSSignature::TSCallSignatureDeclaration(call) => {
                            if let Some(ref ret) = call.return_type {
                                pending.push(&ret.type_annotation);
                            }
                            for param in &call.params.items {
                                if let Some(ref ta) = param.type_annotation {
                                    pending.push(&ta.type_annotation);
                                }
                            }
                        }
                        TSSignature::TSIndexSignature(idx) => {
                            pending.push(&idx.type_annotation.type_annotation);
                        }
                        TSSignature::TSConstructSignatureDeclaration(_) => {}
                    }
                }
            }
            TSType::TSArrayType(arr) => {
                pending.push(&arr.element_type);
            }
            TSType::TSTupleType(tuple) => {
                for elem in &tuple.element_types {
                    match elem {
                        TSTupleElement::TSOptionalType(opt) => {
                            pending.push(&opt.type_annotation);
                        }
                        TSTupleElement::TSRestType(rest) => {
                            pending.push(&rest.type_annotation);
                        }
                        TSTupleElement::TSNamedTupleMember(named) => {
                            if let Some(t) = named.element_type.as_ts_type() {
                                pending.push(t);
                            }
                        }
                        _ => {
                            if let Some(t) = elem.as_ts_type() {
                                pending.push(t);
                            }
                        }
                    }
                }
            }
            TSType::TSConditionalType(cond) => {
                pending.push(&cond.check_type);
                pending.push(&cond.extends_type);
                pending.push(&cond.true_type);
                pending.push(&cond.false_type);
            }
            TSType::TSMappedType(mapped) => {
                // In OXC 0.112, constraint is directly on TSMappedType (not optional)
                pending.push(&mapped.constraint);
                if let Some(ref type_annotation) = mapped.type_annotation {
                    pending.push(type_annotation);
                }
            }
            TSType::TSIndexedAccessType(idx) => {
                pending.push(&idx.object_type);
                pending.push(&idx.index_type);
            }
            TSType::TSTypeOperatorType(op) => {
                pending.push(&op.type_annotation);
            }
            TSType::TSParenthesizedType(paren) => {
                pending.push(&paren.type_annotation);
            }
            TSType::TSTemplateLiteralType(tpl) => {
                for ty in &tpl.types {
                    pending.push(ty);
                }
            }
            TSType::TSFunctionType(func) => {
                // return_type is Box<TSTypeAnnotation>, not optional
                pending.push(&func.return_type.type_annotation);
                for param in &func.params.items {
                    if let Some(ref ta) = param.type_annotation {
                        pending.push(&ta.type_annotation);
                    }
                }
            }
            TSType::TSConstructorType(ctor) => {
                // return_type is Box<TSTypeAnnotation>, not optional
                pending.push(&ctor.return_type.type_annotation);
            }
            TSType::TSInferType(_) => {}
            TSType::TSTypeQuery(query) => {
                if let Some(root) = type_query_root_name(&query.expr_name) {
                    refs.push(root);
                }
            }
            TSType::TSImportType(_) => {}
            // Primitives and literals — no type references
            _ => {}
        }
        pending[from..].reverse();
    }
}

/// Root identifier of a `TSTypeName` (`Ns.Inner` → `Ns`).
fn type_ref_root_name(type_name: &TSTypeName<'_>) -> Option<String> {
    let mut current = type_name;
    loop {
        match current {
            TSTypeName::IdentifierReference(id) => return Some(id.name.to_string()),
            TSTypeName::QualifiedName(qualified) => current = &qualified.left,
            _ => return None,
        }
    }
}

fn type_query_root_name(type_name: &TSTypeQueryExprName<'_>) -> Option<String> {
    match type_name {
        TSTypeQueryExprName::IdentifierReference(identifier) => Some(identifier.name.to_string()),
        TSTypeQueryExprName::QualifiedName(qualified) => type_ref_root_name(&qualified.left),
        TSTypeQueryExprName::ThisExpression(_) | TSTypeQueryExprName::TSImportType(_) => None,
    }
}

/// Classify every type reference of each type-based macro's TYPE ARGUMENT by
/// structural position (the [`MacroTypeDepUsage`] tier):
///
/// - **Surface** — enumerates the macro's top-level runtime surface: the
///   argument root, intersection/union arms, `extends` heritage chains,
///   alias-chain hops, and (conservatively) every reference inside argument
///   shapes whose surface cannot be enumerated syntactically (indexed
///   access, conditionals, `keyof`, generic instantiations, …).
/// - **Member** — a top-level member's value annotation root
///   (`defineProps<{ foo: X }>()` → `X`), including through local alias
///   chains and union/intersection arms of the annotation.
/// - references nested deeper are NOT collected: runtime codegen never needs
///   them (`defineProps<{ foo: { test: X } }>()` → `foo` is `Object`
///   regardless of `X`).
///
/// Returns one `(name, strongest role)` list per macro, in first-occurrence
/// order (index-aligned with `macros`; `Surface` outranks `Member`). The
/// deterministic order keeps the derived `macro_type_deps` payload stable.
pub(crate) fn classify_macro_type_reference_roles_with_owners(
    program: &Program<'_>,
    macros: &[AnalyzedMacro],
    owners: &TopLevelOwnerTable,
) -> Vec<Vec<(String, MacroTypeDepUsage)>> {
    let registries = build_local_type_registries(program, owners);
    macros
        .iter()
        .map(|mac| {
            if !mac.is_type_based {
                return Vec::new();
            }
            let Some(type_arg) = find_macro_call_at_span(program, mac.span)
                .and_then(|call| call.type_arguments.as_ref())
                .and_then(|args| args.params.first())
            else {
                return Vec::new();
            };
            let registry = LocalTypeRegistryView::new(&registries, owners, mac.owner);
            let mut walk = RoleWalk {
                registry,
                roles: Vec::new(),
                role_index: FxHashMap::default(),
                visited: FxHashSet::default(),
            };
            walk.surface_type(type_arg);
            walk.roles
        })
        .collect()
}

/// Role-classifying walker over a macro type argument (see
/// [`classify_macro_type_reference_roles_with_owners`]).
struct RoleWalk<'program, 'registry> {
    registry: LocalTypeRegistryView<'program, 'registry>,
    /// First-occurrence-ordered `(name, strongest role)` results.
    roles: Vec<(String, MacroTypeDepUsage)>,
    role_index: FxHashMap<String, usize>,
    /// Local-chain cycle guard, keyed per role so a name reached first
    /// through a member chain still gets its surface chain walked.
    visited: FxHashSet<(TopLevelOwnerId, String, MacroTypeDepUsage)>,
}

impl<'program, 'registry> RoleWalk<'program, 'registry> {
    fn record(&mut self, name: String, role: MacroTypeDepUsage) {
        if let Some(&at) = self.role_index.get(&name) {
            let existing = self.roles[at].1;
            self.roles[at].1 = match (
                existing.is_surface() || role.is_surface(),
                existing.is_value_query() || role.is_value_query(),
            ) {
                (true, true) => MacroTypeDepUsage::ValueQuerySurface,
                (true, false) => MacroTypeDepUsage::Surface,
                (false, true) => MacroTypeDepUsage::ValueQueryMember,
                (false, false) => MacroTypeDepUsage::Member,
            };
        } else {
            self.role_index.insert(name.clone(), self.roles.len());
            self.roles.push((name, role));
        }
    }

    /// Walk a type in a SURFACE position (the argument root or a
    /// composition arm of it). The walk runs from an explicit stack of
    /// steps: each step does what it does at once and pushes the steps
    /// after it in order, so the steps run in the order the recursive walk
    /// made them, and a deeply nested type costs heap, not native stack.
    fn surface_type(&mut self, ts_type: &TSType<'program>) {
        let mut pending = vec![RoleStep::Surface(self.registry, ts_type)];
        while let Some(step) = pending.pop() {
            let from = pending.len();
            match step {
                RoleStep::Surface(registry, ts_type) => {
                    self.surface_type_in(registry, ts_type, &mut pending);
                }
                RoleStep::Flat(registry, ts_type) => {
                    self.surface_flat_in(registry, ts_type, &mut pending);
                }
                RoleStep::FollowSurface(registry, name) => {
                    self.follow_local_surface_in(registry, &name, &mut pending);
                }
                RoleStep::Members(registry, members) => {
                    Self::literal_members_in(registry, members, &mut pending);
                }
                RoleStep::Member(registry, ts_type) => {
                    self.member_type_in(registry, ts_type, &mut pending);
                }
                RoleStep::FollowMember(registry, name) => {
                    self.follow_local_member_in(registry, &name, &mut pending);
                }
                RoleStep::Record(name, role) => self.record(name, role),
            }
            pending[from..].reverse();
        }
    }

    /// Conservative flat collection: every reference inside `ts_type` is
    /// recorded as SURFACE and its local chain followed — used for argument
    /// shapes whose surface cannot be enumerated syntactically.
    fn surface_flat_in<'t>(
        &mut self,
        registry: LocalTypeRegistryView<'program, 'registry>,
        ts_type: &'t TSType<'program>,
        pending: &mut Vec<RoleStep<'t, 'program, 'registry>>,
    ) {
        if let TSType::TSTypeQuery(query) = ts_type {
            if let Some(root) = type_query_root_name(&query.expr_name) {
                self.record(root, MacroTypeDepUsage::ValueQuerySurface);
                return;
            }
        }
        for name in collect_type_references(ts_type) {
            pending.push(RoleStep::Record(name.clone(), MacroTypeDepUsage::Surface));
            pending.push(RoleStep::FollowSurface(registry, name));
        }
    }

    fn surface_type_in<'t>(
        &mut self,
        registry: LocalTypeRegistryView<'program, 'registry>,
        ts_type: &'t TSType<'program>,
        pending: &mut Vec<RoleStep<'t, 'program, 'registry>>,
    ) {
        match ts_type {
            TSType::TSTypeReference(type_ref) => {
                let Some(name) = type_ref_root_name(&type_ref.type_name) else {
                    return;
                };
                self.record(name.clone(), MacroTypeDepUsage::Surface);
                // Type arguments in a surface position stay SURFACE —
                // conservative: a generic instantiation's argument can shape
                // the surface (utility pass-throughs such as
                // `Partial<T>` / `Pick<T, K>`, local generic aliases).
                if let Some(args) = &type_ref.type_arguments {
                    for param in &args.params {
                        pending.push(RoleStep::Surface(registry, param));
                    }
                }
                pending.push(RoleStep::FollowSurface(registry, name));
            }
            TSType::TSIntersectionType(intersection) => {
                for arm in &intersection.types {
                    pending.push(RoleStep::Surface(registry, arm));
                }
            }
            TSType::TSUnionType(union) => {
                for arm in &union.types {
                    pending.push(RoleStep::Surface(registry, arm));
                }
            }
            TSType::TSParenthesizedType(paren) => {
                pending.push(RoleStep::Surface(registry, &paren.type_annotation));
            }
            TSType::TSTypeLiteral(literal) => {
                pending.push(RoleStep::Members(registry, &literal.members));
            }
            TSType::TSTypeQuery(query) => {
                if let Some(root) = type_query_root_name(&query.expr_name) {
                    self.record(root, MacroTypeDepUsage::ValueQuerySurface);
                }
            }
            TSType::TSMappedType(mapped) => {
                // The key domain enumerates the surface; the value is a
                // per-member annotation.
                pending.push(RoleStep::Surface(registry, &mapped.constraint));
                if let Some(value) = &mapped.type_annotation {
                    pending.push(RoleStep::Member(registry, value));
                }
            }
            // Indexed access, conditionals, `keyof`, template literals, …:
            // the surface cannot be enumerated syntactically — every inner
            // reference is required — the conservative fatal tier.
            other => self.surface_flat_in(registry, other, pending),
        }
    }

    /// Follow a LOCAL declaration's surface chain: `extends` heritage stays
    /// SURFACE (an unresolvable parent hides members), alias bodies re-enter
    /// the surface walk, and the declaration's own literal members classify
    /// as member annotations.
    fn follow_local_surface_in<'t>(
        &mut self,
        registry: LocalTypeRegistryView<'program, 'registry>,
        name: &str,
        pending: &mut Vec<RoleStep<'t, 'program, 'registry>>,
    ) where
        'program: 't,
    {
        let Some((declaration_registry, declaration)) = registry.resolve(name) else {
            return;
        };
        if !self.visited.insert((
            declaration_registry.scope_owner,
            name.to_string(),
            MacroTypeDepUsage::Surface,
        )) {
            return;
        }
        match declaration {
            LocalTypeDecl::Interface { body, extends } => {
                for heritage in extends.iter() {
                    if let Some(parent) = heritage_name(&heritage.type_name) {
                        pending.push(RoleStep::Record(parent.clone(), MacroTypeDepUsage::Surface));
                        pending.push(RoleStep::FollowSurface(declaration_registry, parent));
                    }
                    // Heritage type arguments (`extends Base<X>`,
                    // `extends Pick<X, K>`) stay SURFACE — conservative:
                    // they can shape the inherited member set.
                    if let Some(args) = &heritage.type_arguments {
                        for param in &args.params {
                            pending.push(RoleStep::Surface(declaration_registry, param));
                        }
                    }
                }
                pending.push(RoleStep::Members(declaration_registry, &body.body));
            }
            LocalTypeDecl::Alias(aliased) => {
                let aliased = *aliased;
                pending.push(RoleStep::Surface(declaration_registry, aliased));
            }
            LocalTypeDecl::Class => {}
        }
    }

    /// Classify the member annotations of a type-literal / interface body in
    /// a surface position.
    fn literal_members_in<'t>(
        registry: LocalTypeRegistryView<'program, 'registry>,
        members: &'t [TSSignature<'program>],
        pending: &mut Vec<RoleStep<'t, 'program, 'registry>>,
    ) {
        for member in members {
            match member {
                TSSignature::TSPropertySignature(prop) => {
                    if let Some(annotation) = &prop.type_annotation {
                        pending.push(RoleStep::Member(registry, &annotation.type_annotation));
                    }
                }
                TSSignature::TSCallSignatureDeclaration(call_sig) => {
                    // Emits call-signature form: the FIRST parameter is the
                    // event-name domain (surface); later parameters are the
                    // payload, which runtime codegen never reads.
                    if let Some(first) = call_sig.params.items.first() {
                        if let Some(annotation) = &first.type_annotation {
                            pending.push(RoleStep::Flat(registry, &annotation.type_annotation));
                        }
                    }
                }
                // Method signatures (function-typed props), index
                // signatures, construct signatures: value positions runtime
                // codegen never reads.
                _ => {}
            }
        }
    }

    /// Walk a top-level member's value annotation: its root references are
    /// MEMBER tier (constructor inference), local alias chains stay
    /// transparent, and anything deeper is nested (not collected).
    fn member_type_in<'t>(
        &mut self,
        registry: LocalTypeRegistryView<'program, 'registry>,
        ts_type: &'t TSType<'program>,
        pending: &mut Vec<RoleStep<'t, 'program, 'registry>>,
    ) {
        match ts_type {
            TSType::TSTypeReference(type_ref) => {
                let Some(name) = type_ref_root_name(&type_ref.type_name) else {
                    return;
                };
                self.record(name.clone(), MacroTypeDepUsage::Member);
                // Type arguments are nested (`foo: Array<X>` — the
                // constructor derives from the head).
                pending.push(RoleStep::FollowMember(registry, name));
            }
            TSType::TSUnionType(union) => {
                for arm in &union.types {
                    pending.push(RoleStep::Member(registry, arm));
                }
            }
            TSType::TSIntersectionType(intersection) => {
                for arm in &intersection.types {
                    pending.push(RoleStep::Member(registry, arm));
                }
            }
            TSType::TSParenthesizedType(paren) => {
                pending.push(RoleStep::Member(registry, &paren.type_annotation));
            }
            TSType::TSTypeQuery(query) => {
                if let Some(root) = type_query_root_name(&query.expr_name) {
                    self.record(root, MacroTypeDepUsage::ValueQueryMember);
                }
            }
            // Arrays, tuples, function types, literals, inline objects, …:
            // the constructor is derivable syntactically; inner references
            // are nested.
            _ => {}
        }
    }

    /// A local ALIAS is transparent for constructor inference; a local
    /// interface / class is an `Object` constructor regardless of its body.
    fn follow_local_member_in<'t>(
        &mut self,
        registry: LocalTypeRegistryView<'program, 'registry>,
        name: &str,
        pending: &mut Vec<RoleStep<'t, 'program, 'registry>>,
    ) where
        'program: 't,
    {
        let Some((declaration_registry, declaration)) = registry.resolve(name) else {
            return;
        };
        if !self.visited.insert((
            declaration_registry.scope_owner,
            name.to_string(),
            MacroTypeDepUsage::Member,
        )) {
            return;
        }
        if let LocalTypeDecl::Alias(aliased) = declaration {
            let aliased = *aliased;
            pending.push(RoleStep::Member(declaration_registry, aliased));
        }
    }
}

/// A step of [`RoleWalk`]'s walk.
enum RoleStep<'t, 'program, 'registry> {
    /// Walk a type in a SURFACE position.
    Surface(
        LocalTypeRegistryView<'program, 'registry>,
        &'t TSType<'program>,
    ),
    /// Collect every reference inside a type as SURFACE.
    Flat(
        LocalTypeRegistryView<'program, 'registry>,
        &'t TSType<'program>,
    ),
    /// Follow a local declaration's surface chain.
    FollowSurface(LocalTypeRegistryView<'program, 'registry>, String),
    /// Classify a type-literal / interface body's members.
    Members(
        LocalTypeRegistryView<'program, 'registry>,
        &'t [TSSignature<'program>],
    ),
    /// Walk a top-level member's value annotation.
    Member(
        LocalTypeRegistryView<'program, 'registry>,
        &'t TSType<'program>,
    ),
    /// Follow a local alias for constructor inference.
    FollowMember(LocalTypeRegistryView<'program, 'registry>, String),
    /// Record a reference's role.
    Record(String, MacroTypeDepUsage),
}

/// Detect Vue macros from a parsed program's body.
/// Returns analyzed macros with type reference information.
///
/// This is the analyzer's OWN macro assembly (statement-order walk +
/// local-type-reference resolution + final-index locator stamping) — the one
/// macro-ordinal / field-ordinal addressing engine. The deref-side field
/// replay ([`lower_macro_field_payload_at`]) calls it over the retained
/// snapshot so the mint side and the deref side cannot drift.
///
/// `binding_index` is the outer analysis driver's ONE per-parse index.
/// Replay passes `None`: constructor-binding extraction is skipped,
/// locators still stamp, and the index is never rebuilt.
#[cfg(test)]
fn analyze_macros_from_program(program: &Program<'_>, source: &str) -> Vec<AnalyzedMacro> {
    let owners = TopLevelOwnerTable::ordinary_file(program.body.len());
    // Full-analysis test helper: ONE build, passed in. Locator replay
    // (`lower_macro_field_payload_at*`) still passes `None`.
    let binding_index =
        crate::analysis::root_binding_index::RootBindingIndex::build(program, &owners, false);
    analyze_macros_from_program_with_owners(program, source, &owners, Some(&binding_index))
}

fn analyze_macros_from_program_with_owners(
    program: &Program<'_>,
    source: &str,
    owners: &TopLevelOwnerTable,
    binding_index: Option<&crate::analysis::root_binding_index::RootBindingIndex>,
) -> Vec<AnalyzedMacro> {
    let mut macros = Vec::new();

    for (statement_index, stmt) in program.body.iter().enumerate() {
        let owner = owners.statement(statement_index).owner;
        match stmt {
            Statement::ExpressionStatement(expr_stmt) => {
                try_extract_macro_from_expr(
                    &expr_stmt.expression,
                    &mut macros,
                    source,
                    &program.comments,
                    owner,
                    binding_index,
                );
            }
            Statement::VariableDeclaration(var_decl) => {
                for decl in &var_decl.declarations {
                    try_extract_macro_from_var_decl(
                        decl,
                        &mut macros,
                        source,
                        &program.comments,
                        owner,
                        binding_index,
                    );
                }
            }
            _ => {}
        }
    }

    // Post-processing: resolve local type references in prop fields
    resolve_macro_type_references_with_owners(program, &mut macros, source, owners);

    // Final normalization: stamp the authored macro-payload locators at each
    // macro's final index. Constructor sites record authored-annotation
    // presence via the scope pairing fields; the content-free POSITION (macro
    // index + field index) is only known once the macro list is final.
    for (macro_index, mac) in macros.iter_mut().enumerate() {
        let Ok(macro_index) = u32::try_from(macro_index) else {
            break;
        };
        stamp_macro_payload_locators(mac, macro_index);
    }

    macros
}

/// Lower the authored generic TYPE ARGUMENT of the macro call whose
/// SFC-absolute span is `macro_span`, replaying the analyzer's own
/// statement-position walk over the retained `program` (the span comes from
/// the analyzer's `AnalyzedMacro.span`, so the mint side and the deref side
/// share one address) and lowering `type_arguments.params[0]` through the
/// same `lower_ts_type` producer the analyzer fingerprints. `None` when no
/// macro-shaped call sits at that span or it carries no type argument.
///
/// The walk covers exactly the analyzer's macro positions: a top-level
/// expression statement, a variable declarator initializer, and the INNER
/// call of a `withDefaults(defineProps<T>(), …)` wrapper.
#[must_use]
pub fn lower_macro_type_argument_at_span(
    program: &Program<'_>,
    source: &str,
    macro_span: verter_span::Span,
) -> Option<verter_type_expr::TypeExpr> {
    fn from_call<'a>(
        call: &'a oxc_ast::ast::CallExpression<'a>,
        source: &str,
        macro_span: verter_span::Span,
    ) -> Option<verter_type_expr::TypeExpr> {
        let call_span: verter_span::Span = verter_span::Span::new(call.span.start, call.span.end);
        if call_span == macro_span {
            let type_args = call.type_arguments.as_ref()?;
            let first = type_args.params.first()?;
            return Some(verter_type_expr_oxc::lower_ts_type(first, source));
        }
        // `withDefaults(defineProps<T>(), …)` — the INNER macro call is a
        // distinct analyzer macro at the inner call's span.
        for argument in &call.arguments {
            if let Some(inner) = argument.as_expression().and_then(wrapped_call) {
                if let Some(lowered) = from_call(inner, source, macro_span) {
                    return Some(lowered);
                }
            }
        }
        None
    }
    fn from_expression(
        expr: &Expression<'_>,
        source: &str,
        macro_span: verter_span::Span,
    ) -> Option<verter_type_expr::TypeExpr> {
        from_call(wrapped_call(expr)?, source, macro_span)
    }

    for stmt in &program.body {
        let lowered = match stmt {
            Statement::ExpressionStatement(expr_stmt) => {
                from_expression(&expr_stmt.expression, source, macro_span)
            }
            Statement::VariableDeclaration(var_decl) => {
                var_decl.declarations.iter().find_map(|decl| {
                    decl.init
                        .as_ref()
                        .and_then(|init| from_expression(init, source, macro_span))
                })
            }
            _ => None,
        };
        if lowered.is_some() {
            return lowered;
        }
    }
    None
}

/// Outcome of [`lower_macro_field_payload_at`] — the deref-side re-derivation
/// of one authored per-field macro payload. Every non-body arm is a typed
/// absence, never a fabricated body.
#[derive(Debug, Clone)]
pub enum MacroFieldPayloadLowering {
    /// The addressed field carries an authored payload position, lowered to
    /// owned typed IR (a prop's type annotation, an emit's payload type / the
    /// call-signature payload tuple, a slot's return type, a `defineModel`
    /// type argument).
    Payload(TypeExpr),
    /// The addressed field exists but authors NO payload at its position —
    /// there is no authored TYPE body there.
    Unauthored,
    /// `(macro_index, field_index)` addresses no analyzer field at all (an
    /// out-of-range / drifted ordinal, a macro kind without a field
    /// vocabulary, or a field whose authored node no longer sits at the
    /// recorded position).
    NoField,
    /// The macro ordinal exists, but belongs to a different exact lexical
    /// owner than the locator requested. Owner-qualified replay must fail
    /// closed instead of reading the same ordinal from a sibling script.
    OwnerMismatch,
}

/// The analyzer's macro / field ADDRESS table for one retained program: each
/// macro's ordinal, owner, kind and call span, and, per field ordinal, where
/// its authored payload node sits. Built ONCE per retained parse snapshot by
/// replaying the analyzer's OWN macro assembly
/// ([`analyze_macros_from_program_with_owners`], no binding index —
/// constructor outcomes are not recomputed), so the mint side and the deref
/// side cannot drift; every per-field payload demand then reads its address
/// here instead of replaying the whole assembly again. A component with `N`
/// fields therefore costs one assembly plus `N` constant-work lowerings, not
/// `N` assemblies of `N` fields each.
///
/// Content-free: spans, ordinals and kinds only — no names, no type text, no
/// AST borrows — so a host may keep it beside the retained snapshot it was
/// built from (the table is valid exactly as long as that program is).
#[derive(Debug, Default, verter_retention::heap_size::HeapSize)]
pub struct MacroFieldAddressTable {
    macros: Vec<MacroAddress>,
    /// Every member list a field addresses, shared by the macros that
    /// draw fields from it.
    lists: Vec<MemberListAddress>,
}

#[derive(Debug, verter_retention::heap_size::HeapSize)]
struct MacroAddress {
    owner: TopLevelOwnerId,
    kind: AnalyzedMacroKind,
    span: verter_span::Span,
    /// `None` when no macro-shaped call sits at `span`.
    call: Option<MacroCallAddress>,
    fields: Vec<FieldAddress>,
}

/// Where a macro call sits: the analyzer's statement positions (a top-level
/// expression statement, a variable declarator initializer) and the nested
/// call arguments of a `withDefaults(defineProps<T>(), …)` wrapper.
#[derive(Debug, Clone, verter_retention::heap_size::HeapSize)]
struct MacroCallAddress {
    statement: u32,
    /// The declarator of a variable-declaration statement; zero otherwise.
    declarator: u32,
    /// The argument ordinal of each nested call, outermost first.
    arguments: Vec<u32>,
}

/// Where one `TSSignature` member list sits: a root node, then the
/// intersection arm taken at each nested intersection.
#[derive(Debug, verter_retention::heap_size::HeapSize)]
struct MemberListAddress {
    root: MemberListRoot,
    arms: Vec<u32>,
}

#[derive(Debug, Clone, Copy, verter_retention::heap_size::HeapSize)]
enum MemberListRoot {
    /// The first type argument of the `macro_index`-th macro's call.
    MacroTypeArgument { macro_index: u32 },
    /// The interface body or alias annotation at a top-level statement.
    Declaration { statement: u32 },
}

/// Where one field's authored payload node sits in the retained program.
#[derive(Debug, Clone, Copy, verter_retention::heap_size::HeapSize)]
enum FieldAddress {
    /// The analyzer recorded no authored payload for the field.
    Unauthored,
    /// The analyzer recorded an authored payload, but no node of the
    /// field's family sits at the recorded span.
    Unlocated,
    /// The `defineModel` value field replays the first type argument.
    ModelTypeArgument,
    /// Vue's modifiers record, derived from the model's second type argument.
    ModelModifiersType,
    /// The `member`-th signature of the table's `list`-th member list,
    /// whose family span is `span`.
    Member {
        list: u32,
        member: u32,
        span: verter_span::Span,
    },
    /// The `property`-th property of the macro's runtime object argument,
    /// keyed at `span`.
    RuntimeProperty {
        property: u32,
        span: verter_span::Span,
    },
}

/// The member families a field payload can live in: a prop's key, an emit's
/// key or call-signature event name, a slot's key or method name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum MemberFamily {
    Prop,
    Emit,
    Slot,
}

impl MemberFamily {
    /// The span the analyzer records for a field authored by `member`, or
    /// `None` when `member` cannot author a field of this family.
    fn address_span(self, member: &TSSignature<'_>) -> Option<verter_span::Span> {
        let span = |s: oxc_span::Span| verter_span::Span::new(s.start, s.end);
        match (self, member) {
            (_, TSSignature::TSPropertySignature(prop)) => Some(span(prop.key.span())),
            (Self::Emit, TSSignature::TSCallSignatureDeclaration(call_sig)) => {
                let ta = call_sig.params.items.first()?.type_annotation.as_ref()?;
                let TSType::TSLiteralType(lit) = &ta.type_annotation else {
                    return None;
                };
                let TSLiteral::StringLiteral(s) = &lit.literal else {
                    return None;
                };
                Some(span(s.span))
            }
            (Self::Slot, TSSignature::TSMethodSignature(method)) => Some(span(method.key.span())),
            _ => None,
        }
    }

    /// Lower the authored payload of `member`, the node a field of this
    /// family addresses.
    fn lower(self, member: &TSSignature<'_>, source: &str) -> MacroFieldPayloadLowering {
        match (self, member) {
            (Self::Prop | Self::Emit, TSSignature::TSPropertySignature(prop)) => {
                match prop.type_annotation.as_ref() {
                    Some(ta) => MacroFieldPayloadLowering::Payload(
                        verter_type_expr_oxc::lower_ts_type(&ta.type_annotation, source),
                    ),
                    None => MacroFieldPayloadLowering::Unauthored,
                }
            }
            (Self::Emit, TSSignature::TSCallSignatureDeclaration(call_sig)) => {
                let elements: Vec<verter_type_expr::TupleElement> = call_sig
                    .params
                    .items
                    .iter()
                    .skip(1)
                    .map(|param| verter_type_expr::TupleElement {
                        label: match &param.pattern {
                            BindingPattern::BindingIdentifier(id) => Some(id.name.to_string()),
                            _ => None,
                        },
                        ty: param
                            .type_annotation
                            .as_ref()
                            .map(|ta| {
                                verter_type_expr_oxc::lower_ts_type(&ta.type_annotation, source)
                            })
                            .unwrap_or(TypeExpr::Primitive(verter_type_expr::PrimitiveName::Any)),
                        optional: param.optional,
                        rest: false,
                    })
                    .collect();
                MacroFieldPayloadLowering::Payload(TypeExpr::Tuple {
                    elements: std::sync::Arc::from(elements),
                    readonly: false,
                })
            }
            (Self::Slot, TSSignature::TSPropertySignature(prop)) => {
                let Some(ta) = prop.type_annotation.as_ref() else {
                    return MacroFieldPayloadLowering::Unauthored;
                };
                let TSType::TSFunctionType(fn_type) = &ta.type_annotation else {
                    return MacroFieldPayloadLowering::Unauthored;
                };
                MacroFieldPayloadLowering::Payload(verter_type_expr_oxc::lower_ts_type(
                    &fn_type.return_type.type_annotation,
                    source,
                ))
            }
            (Self::Slot, TSSignature::TSMethodSignature(method)) => {
                match method.return_type.as_ref() {
                    Some(rt) => MacroFieldPayloadLowering::Payload(
                        verter_type_expr_oxc::lower_ts_type(&rt.type_annotation, source),
                    ),
                    None => MacroFieldPayloadLowering::Unauthored,
                }
            }
            _ => MacroFieldPayloadLowering::NoField,
        }
    }
}

impl MacroFieldAddressTable {
    /// Replay the analyzer's macro assembly over `program` once and record
    /// every macro's and field's address. `work` receives one unit per
    /// statement, declarator, call, member list, member, runtime property
    /// and field visited: linear in the program's macro surface. Fields held
    /// in a macro's own arguments never touch unrelated declarations; the
    /// first field resolved through a named declaration indexes every visible
    /// declaration's members once, each charged here.
    #[must_use]
    pub fn build(
        program: &Program<'_>,
        source: &str,
        owners: &TopLevelOwnerTable,
        work: &verter_audit::observe::ObservedU64,
    ) -> Self {
        let macros = analyze_macros_from_program_with_owners(program, source, owners, None);
        let calls = locate_macro_calls(program, &macros, work);
        let mut builder = AddressBuilder {
            program,
            owners,
            work,
            registries: None,
            declaration_members: FxHashMap::default(),
            lists: Vec::new(),
        };
        let macros = macros
            .iter()
            .enumerate()
            .map(|(index, mac)| builder.address(index as u32, mac, calls.get(&mac.span).cloned()))
            .collect();
        Self {
            macros,
            lists: builder.lists,
        }
    }

    /// The call of `mac`. The span check fails a table built from another
    /// program closed.
    fn macro_call<'a>(
        mac: &MacroAddress,
        program: &'a Program<'a>,
        work: &verter_audit::observe::ObservedU64,
    ) -> Option<&'a CallExpression<'a>> {
        let call = mac.call.as_ref()?.locate(program, work)?;
        (verter_span::Span::new(call.span.start, call.span.end) == mac.span).then_some(call)
    }

    /// The table's `list`-th member list, reached directly from its address.
    fn member_list<'a>(
        &self,
        program: &'a Program<'a>,
        list: u32,
        work: &verter_audit::observe::ObservedU64,
    ) -> Option<&'a [TSSignature<'a>]> {
        let address = self.lists.get(list as usize)?;
        let mut ts_type = match address.root {
            MemberListRoot::MacroTypeArgument { macro_index } => macro_type_argument(
                Self::macro_call(self.macros.get(macro_index as usize)?, program, work)?,
            )?,
            MemberListRoot::Declaration { statement } => {
                work.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                match declared_members(program.body.get(statement as usize)?)? {
                    DeclaredMembers::Interface(body) => {
                        return address.arms.is_empty().then_some(&body.body);
                    }
                    DeclaredMembers::Alias(ts_type) => ts_type,
                }
            }
        };
        for &arm in &address.arms {
            work.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let TSType::TSIntersectionType(intersection) = ts_type else {
                return None;
            };
            ts_type = intersection.types.get(arm as usize)?;
        }
        match ts_type {
            TSType::TSTypeLiteral(literal) => Some(&literal.members),
            _ => None,
        }
    }
}

/// Assembles one [`MacroFieldAddressTable`]: the declaration registries and
/// each visible declaration index are built at most once, and only for a
/// field its macro's own arguments do not author.
struct AddressBuilder<'a, 'w> {
    program: &'a Program<'a>,
    owners: &'w TopLevelOwnerTable,
    work: &'w verter_audit::observe::ObservedU64,
    registries: Option<FxHashMap<TopLevelOwnerId, FxHashMap<String, LocalTypeDecl<'a>>>>,
    declaration_members:
        FxHashMap<(TopLevelOwnerId, MemberFamily), FxHashMap<verter_span::Span, (u32, u32)>>,
    lists: Vec<MemberListAddress>,
}

impl<'a> AddressBuilder<'a, '_> {
    fn address(
        &mut self,
        macro_index: u32,
        mac: &AnalyzedMacro,
        call: Option<MacroCallAddress>,
    ) -> MacroAddress {
        let (family, authored): (Option<MemberFamily>, Vec<bool>) = match mac.kind {
            AnalyzedMacroKind::DefineProps | AnalyzedMacroKind::WithDefaults => (
                Some(MemberFamily::Prop),
                mac.prop_fields
                    .iter()
                    .map(|f| f.type_expr_scope.is_some())
                    .collect(),
            ),
            AnalyzedMacroKind::DefineModel => (
                None,
                mac.prop_fields
                    .iter()
                    .map(|f| f.type_expr_scope.is_some())
                    .collect(),
            ),
            AnalyzedMacroKind::DefineEmits => (
                Some(MemberFamily::Emit),
                mac.emit_fields
                    .iter()
                    .map(|f| f.payload_expr_scope.is_some())
                    .collect(),
            ),
            AnalyzedMacroKind::DefineSlots => (
                Some(MemberFamily::Slot),
                mac.slot_fields
                    .iter()
                    .map(|f| f.return_expr_scope.is_some())
                    .collect(),
            ),
            // `defineExpose` / `defineOptions` fields never stamp a payload
            // position (their inventories are runtime object forms).
            AnalyzedMacroKind::DefineExpose | AnalyzedMacroKind::DefineOptions => {
                (None, Vec::new())
            }
        };
        let spans: Vec<verter_span::Span> = match mac.kind {
            AnalyzedMacroKind::DefineEmits => mac.emit_fields.iter().map(|f| f.span).collect(),
            AnalyzedMacroKind::DefineSlots => mac.slot_fields.iter().map(|f| f.span).collect(),
            _ => mac.prop_fields.iter().map(|f| f.span).collect(),
        };
        // The macro's own arguments are indexed first; a field they author
        // never reaches the declaration index.
        let mut members: FxHashMap<verter_span::Span, (u32, u32)> = FxHashMap::default();
        let mut runtime: FxHashMap<verter_span::Span, u32> = FxHashMap::default();
        if let Some(family) = family.filter(|_| authored.iter().any(|a| *a)) {
            let call = call
                .as_ref()
                .and_then(|address| address.locate(self.program, self.work));
            if let Some(type_argument) = call.and_then(macro_type_argument) {
                self.index_member_lists(
                    type_argument,
                    MemberListRoot::MacroTypeArgument { macro_index },
                    family,
                    &mut members,
                );
            }
            // Runtime object argument: `name: { type: X as PropType<T> }`.
            if matches!(family, MemberFamily::Prop) {
                if let Some(obj) = call.and_then(runtime_props_object) {
                    for (property_index, prop) in obj.properties.iter().enumerate() {
                        self.work.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if let ObjectPropertyKind::ObjectProperty(p) = prop {
                            let key = verter_span::Span::new(p.key.span().start, p.key.span().end);
                            runtime.entry(key).or_insert(property_index as u32);
                        }
                    }
                }
            }
        }
        let fields = authored
            .iter()
            .zip(&spans)
            .enumerate()
            .map(|(field_index, (authored, span))| {
                self.work.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if !authored {
                    return FieldAddress::Unauthored;
                }
                let Some(family) = family else {
                    return if field_index == 1 {
                        FieldAddress::ModelModifiersType
                    } else {
                        FieldAddress::ModelTypeArgument
                    };
                };
                if let Some(&(list, member)) = members.get(span) {
                    return FieldAddress::Member {
                        list,
                        member,
                        span: *span,
                    };
                }
                if let Some(&property) = runtime.get(span) {
                    return FieldAddress::RuntimeProperty {
                        property,
                        span: *span,
                    };
                }
                match self.declaration_member(mac.owner, family, *span) {
                    Some((list, member)) => FieldAddress::Member {
                        list,
                        member,
                        span: *span,
                    },
                    None => FieldAddress::Unlocated,
                }
            })
            .collect();
        MacroAddress {
            owner: mac.owner,
            kind: mac.kind,
            span: mac.span,
            call,
            fields,
        }
    }

    /// Record every member list of `ts_type` (a type literal, or the literal
    /// arms of an intersection, nested intersections included) in source
    /// order, and index its family spans into `members`. First occurrence
    /// wins.
    fn index_member_lists(
        &mut self,
        ts_type: &'a TSType<'a>,
        root: MemberListRoot,
        family: MemberFamily,
        members: &mut FxHashMap<verter_span::Span, (u32, u32)>,
    ) {
        let mut pending = vec![(ts_type, Vec::new())];
        while let Some((ts_type, arms)) = pending.pop() {
            match ts_type {
                TSType::TSTypeLiteral(literal) => {
                    self.index_member_list(&literal.members, root, arms, family, members);
                }
                // Arms are pushed in reverse, so they pop in source order.
                TSType::TSIntersectionType(intersection) => {
                    pending.extend(intersection.types.iter().enumerate().rev().map(
                        |(arm, ts_type)| {
                            let mut arms = arms.clone();
                            arms.push(arm as u32);
                            (ts_type, arms)
                        },
                    ));
                }
                _ => {}
            }
        }
    }

    fn index_member_list(
        &mut self,
        list: &'a [TSSignature<'a>],
        root: MemberListRoot,
        arms: Vec<u32>,
        family: MemberFamily,
        members: &mut FxHashMap<verter_span::Span, (u32, u32)>,
    ) {
        self.work.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let list_index = self.lists.len() as u32;
        self.lists.push(MemberListAddress { root, arms });
        for (member_index, member) in list.iter().enumerate() {
            self.work.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if let Some(span) = family.address_span(member) {
                members
                    .entry(span)
                    .or_insert((list_index, member_index as u32));
            }
        }
    }

    /// The member of a declaration visible to `owner` at `span`. The first
    /// demand for an owner and family indexes the visible declarations
    /// (interface bodies and alias object literals — the bodies
    /// `resolve_macro_type_references_with_owners` draws fields from).
    fn declaration_member(
        &mut self,
        owner: TopLevelOwnerId,
        family: MemberFamily,
        span: verter_span::Span,
    ) -> Option<(u32, u32)> {
        if !self.declaration_members.contains_key(&(owner, family)) {
            let index = self.index_declarations(owner, family);
            self.declaration_members.insert((owner, family), index);
        }
        self.declaration_members
            .get(&(owner, family))?
            .get(&span)
            .copied()
    }

    fn index_declarations(
        &mut self,
        owner: TopLevelOwnerId,
        family: MemberFamily,
    ) -> FxHashMap<verter_span::Span, (u32, u32)> {
        let (program, owners) = (self.program, self.owners);
        let registries = self
            .registries
            .get_or_insert_with(|| build_local_type_registries(program, owners));
        let mut visible: FxHashSet<verter_span::Span> = FxHashSet::default();
        LocalTypeRegistryView::new(registries, owners, owner).for_each_visible(|decl| {
            let span = match decl {
                LocalTypeDecl::Interface { body, .. } => body.span,
                LocalTypeDecl::Alias(ts_type) => ts_type.span(),
                LocalTypeDecl::Class => return,
            };
            visible.insert(verter_span::Span::new(span.start, span.end));
        });
        let mut members = FxHashMap::default();
        for (statement, stmt) in program.body.iter().enumerate() {
            self.work.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(declared) = declared_members(stmt) else {
                continue;
            };
            let span = declared.span();
            if !visible.contains(&verter_span::Span::new(span.start, span.end)) {
                continue;
            }
            let root = MemberListRoot::Declaration {
                statement: statement as u32,
            };
            match declared {
                DeclaredMembers::Interface(body) => {
                    self.index_member_list(&body.body, root, Vec::new(), family, &mut members);
                }
                DeclaredMembers::Alias(ts_type) => {
                    self.index_member_lists(ts_type, root, family, &mut members);
                }
            }
        }
        members
    }
}

/// The member-bearing body a top-level statement declares.
#[derive(Clone, Copy)]
enum DeclaredMembers<'a> {
    Interface(&'a TSInterfaceBody<'a>),
    Alias(&'a TSType<'a>),
}

impl DeclaredMembers<'_> {
    fn span(self) -> oxc_span::Span {
        match self {
            Self::Interface(body) => body.span,
            Self::Alias(ts_type) => ts_type.span(),
        }
    }
}

fn declared_members<'a>(stmt: &'a Statement<'a>) -> Option<DeclaredMembers<'a>> {
    match stmt {
        Statement::TSInterfaceDeclaration(decl) => Some(DeclaredMembers::Interface(&decl.body)),
        Statement::TSTypeAliasDeclaration(decl) => {
            Some(DeclaredMembers::Alias(&decl.type_annotation))
        }
        Statement::ExportDeclaration(export) => match &export.declaration {
            Declaration::TSInterfaceDeclaration(decl) => {
                Some(DeclaredMembers::Interface(&decl.body))
            }
            Declaration::TSTypeAliasDeclaration(decl) => {
                Some(DeclaredMembers::Alias(&decl.type_annotation))
            }
            _ => None,
        },
        _ => None,
    }
}

impl MacroCallAddress {
    /// The call at this address: one hop per nesting level.
    fn locate<'a>(
        &self,
        program: &'a Program<'a>,
        work: &verter_audit::observe::ObservedU64,
    ) -> Option<&'a CallExpression<'a>> {
        work.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let top = match program.body.get(self.statement as usize)? {
            Statement::ExpressionStatement(statement) => Some(&statement.expression),
            Statement::VariableDeclaration(declaration) => declaration
                .declarations
                .get(self.declarator as usize)?
                .init
                .as_ref(),
            _ => None,
        };
        let mut call: &'a CallExpression<'a> = wrapped_call(top?)?;
        for &argument in &self.arguments {
            work.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            call = wrapped_call(call.arguments.get(argument as usize)?.as_expression()?)?;
        }
        Some(call)
    }
}

/// Every call of `macros` in one pass over the program, replaying the
/// analyzer's statement-position walk (see [`find_macro_call_at_span`]).
fn locate_macro_calls(
    program: &Program<'_>,
    macros: &[AnalyzedMacro],
    work: &verter_audit::observe::ObservedU64,
) -> FxHashMap<verter_span::Span, MacroCallAddress> {
    fn visit(
        root: &CallExpression<'_>,
        wanted: &FxHashSet<verter_span::Span>,
        address: &mut MacroCallAddress,
        found: &mut FxHashMap<verter_span::Span, MacroCallAddress>,
        work: &verter_audit::observe::ObservedU64,
    ) {
        let mut enter = |call: &CallExpression<'_>, address: &MacroCallAddress| {
            work.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let span = verter_span::Span::new(call.span.start, call.span.end);
            if wanted.contains(&span) {
                found.entry(span).or_insert_with(|| address.clone());
            }
        };
        enter(root, address);
        // One frame per nesting level: the arguments of the call open there.
        let mut open = vec![root.arguments.iter().enumerate()];
        while let Some(arguments) = open.last_mut() {
            let Some((ordinal, argument)) = arguments.next() else {
                open.pop();
                address.arguments.pop();
                continue;
            };
            if let Some(inner) = argument.as_expression().and_then(wrapped_call) {
                address.arguments.push(ordinal as u32);
                enter(inner, address);
                open.push(inner.arguments.iter().enumerate());
            }
        }
    }

    let wanted: FxHashSet<verter_span::Span> = macros.iter().map(|mac| mac.span).collect();
    let mut found = FxHashMap::default();
    for (statement, stmt) in program.body.iter().enumerate() {
        work.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut address = MacroCallAddress {
            statement: statement as u32,
            declarator: 0,
            arguments: Vec::new(),
        };
        match stmt {
            Statement::ExpressionStatement(expr_stmt) => {
                if let Some(call) = wrapped_call(&expr_stmt.expression) {
                    visit(call, &wanted, &mut address, &mut found, work);
                }
            }
            Statement::VariableDeclaration(var_decl) => {
                for (declarator, decl) in var_decl.declarations.iter().enumerate() {
                    work.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if let Some(call) = decl.init.as_ref().and_then(wrapped_call) {
                        address.declarator = declarator as u32;
                        visit(call, &wanted, &mut address, &mut found, work);
                    }
                }
            }
            _ => {}
        }
    }
    found
}

impl MacroAddress {
    fn family(&self) -> Option<MemberFamily> {
        match self.kind {
            AnalyzedMacroKind::DefineProps | AnalyzedMacroKind::WithDefaults => {
                Some(MemberFamily::Prop)
            }
            AnalyzedMacroKind::DefineEmits => Some(MemberFamily::Emit),
            AnalyzedMacroKind::DefineSlots => Some(MemberFamily::Slot),
            _ => None,
        }
    }
}

/// The runtime object argument of a macro call, if any.
fn runtime_props_object<'a>(call: &'a CallExpression<'a>) -> Option<&'a ObjectExpression<'a>> {
    match call.arguments.first()?.as_expression()? {
        Expression::ObjectExpression(obj) => Some(obj),
        _ => None,
    }
}

/// The lowered authored PER-FIELD payload of the macro at ordinal
/// `macro_index`, field ordinal `field_index` — the deref-side re-derivation
/// of the position a [`MacroPayloadPosition::Field`] payload locator
/// addresses — for a one-shot caller that holds no address table. Builds the
/// table and reads one field: a caller lowering several fields of one
/// program builds a [`MacroFieldAddressTable`] once and calls
/// [`lower_macro_field_payload_at_with_owners`] per field.
///
/// The field family follows the macro's kind (props for `defineProps` /
/// `defineModel`, emits, slots):
/// - a PROP field's span is the property KEY span — on a `TSPropertySignature`
///   (the macro type-argument literal or intersection arm, an interface /
///   alias body the analyzer resolved through its local registry) or on the
///   runtime object argument's authored `as PropType<T>` / function-type
///   assertion;
/// - `defineModel` Field(0) replays the value type argument; Field(1) derives
///   the modifiers record from the retained call's second type argument,
///   or Vue's default key type when absent;
/// - an EMIT property-signature field's payload is the member value type; a
///   call-signature field's payload is the tuple synthesised from the
///   parameters after the event name (the same shape the analyzer displays);
/// - a SLOT field's payload is the slot function's RETURN type (property or
///   method signature form).
///
/// [`MacroPayloadPosition::Field`]: verter_type_expr::locators::MacroPayloadPosition::Field
#[must_use]
pub fn lower_macro_field_payload_at(
    program: &Program<'_>,
    source: &str,
    macro_index: u32,
    field_index: u32,
) -> MacroFieldPayloadLowering {
    let owners = TopLevelOwnerTable::ordinary_file(program.body.len());
    let work = verter_audit::observe::ObservedU64::default();
    let addresses = MacroFieldAddressTable::build(program, source, &owners, &work);
    lower_macro_field_payload_at_with_owners(
        program,
        source,
        &addresses,
        TopLevelOwnerId::ordinary_file(),
        macro_index,
        field_index,
        &work,
    )
}

/// [`lower_macro_field_payload_at`] against `addresses`, the address table
/// built once from the SAME `program`: the field's node is reached directly
/// from its address, so a field's work is independent of how many statements,
/// members and member lists surround it. `work` receives one unit per hop.
#[must_use]
pub fn lower_macro_field_payload_at_with_owners(
    program: &Program<'_>,
    source: &str,
    addresses: &MacroFieldAddressTable,
    expected_owner: TopLevelOwnerId,
    macro_index: u32,
    field_index: u32,
    work: &verter_audit::observe::ObservedU64,
) -> MacroFieldPayloadLowering {
    let Some(mac) = addresses.macros.get(macro_index as usize) else {
        return MacroFieldPayloadLowering::NoField;
    };
    if mac.owner != expected_owner {
        return MacroFieldPayloadLowering::OwnerMismatch;
    }
    let Some(address) = mac.fields.get(field_index as usize) else {
        return MacroFieldPayloadLowering::NoField;
    };
    match *address {
        FieldAddress::Unauthored => MacroFieldPayloadLowering::Unauthored,
        FieldAddress::Unlocated => MacroFieldPayloadLowering::NoField,
        FieldAddress::ModelTypeArgument => {
            match MacroFieldAddressTable::macro_call(mac, program, work)
                .and_then(macro_type_argument)
            {
                Some(ts_type) => MacroFieldPayloadLowering::Payload(
                    verter_type_expr_oxc::lower_ts_type(ts_type, source),
                ),
                None => MacroFieldPayloadLowering::NoField,
            }
        }
        FieldAddress::ModelModifiersType => {
            match MacroFieldAddressTable::macro_call(mac, program, work) {
                Some(call) => {
                    MacroFieldPayloadLowering::Payload(lower_model_modifiers_type(call, source))
                }
                None => MacroFieldPayloadLowering::NoField,
            }
        }
        FieldAddress::Member { list, member, span } => {
            let Some(family) = mac.family() else {
                return MacroFieldPayloadLowering::NoField;
            };
            match addresses
                .member_list(program, list, work)
                .and_then(|members| members.get(member as usize))
            {
                // The member must still author the recorded span: a table
                // built from another program fails closed.
                Some(node) if family.address_span(node) == Some(span) => family.lower(node, source),
                _ => MacroFieldPayloadLowering::NoField,
            }
        }
        FieldAddress::RuntimeProperty { property, span } => {
            let Some(ObjectPropertyKind::ObjectProperty(p)) =
                MacroFieldAddressTable::macro_call(mac, program, work)
                    .and_then(runtime_props_object)
                    .and_then(|obj| obj.properties.get(property as usize))
            else {
                return MacroFieldPayloadLowering::NoField;
            };
            if verter_span::Span::new(p.key.span().start, p.key.span().end) != span {
                return MacroFieldPayloadLowering::NoField;
            }
            lower_runtime_prop_assertion(&p.value, source)
        }
    }
}

/// The macro call's authored type argument.
fn macro_type_argument<'a>(call: &'a CallExpression<'a>) -> Option<&'a TSType<'a>> {
    call.type_arguments.as_ref()?.params.first()
}

/// Find the macro CALL node at `macro_span`, replaying the analyzer's own
/// statement-position walk (top-level expression statement, variable
/// declarator initializer, and the INNER call of a
/// `withDefaults(defineProps<T>(), …)` wrapper).
fn find_macro_call_at_span<'a>(
    program: &'a Program<'a>,
    macro_span: verter_span::Span,
) -> Option<&'a CallExpression<'a>> {
    fn from_call<'a>(
        call: &'a CallExpression<'a>,
        macro_span: verter_span::Span,
    ) -> Option<&'a CallExpression<'a>> {
        let call_span: verter_span::Span = verter_span::Span::new(call.span.start, call.span.end);
        if call_span == macro_span {
            return Some(call);
        }
        for argument in &call.arguments {
            if let Some(inner) = argument.as_expression().and_then(wrapped_call) {
                if let Some(found) = from_call(inner, macro_span) {
                    return Some(found);
                }
            }
        }
        None
    }
    fn from_expression<'a>(
        expr: &'a Expression<'a>,
        macro_span: verter_span::Span,
    ) -> Option<&'a CallExpression<'a>> {
        from_call(wrapped_call(expr)?, macro_span)
    }
    for stmt in &program.body {
        let found = match stmt {
            Statement::ExpressionStatement(expr_stmt) => {
                from_expression(&expr_stmt.expression, macro_span)
            }
            Statement::VariableDeclaration(var_decl) => {
                var_decl.declarations.iter().find_map(|decl| {
                    decl.init
                        .as_ref()
                        .and_then(|init| from_expression(init, macro_span))
                })
            }
            _ => None,
        };
        if found.is_some() {
            return found;
        }
    }
    None
}

/// Lower the authored type of one runtime prop VALUE (the expanded object
/// form's `type:` sub-property carrying an `as PropType<T>` / `as () => T` /
/// `as new () => T` assertion — the exact shapes the mint stamps a payload
/// position for).
fn lower_runtime_prop_assertion(value: &Expression<'_>, source: &str) -> MacroFieldPayloadLowering {
    let Expression::ObjectExpression(val_obj) = value else {
        return MacroFieldPayloadLowering::Unauthored;
    };
    for sub_prop in &val_obj.properties {
        let ObjectPropertyKind::ObjectProperty(sp) = sub_prop else {
            continue;
        };
        let PropertyKey::StaticIdentifier(id) = &sp.key else {
            continue;
        };
        if id.name != "type" {
            continue;
        }
        let Expression::TSAsExpression(ts_as) = &sp.value else {
            continue;
        };
        if !has_authored_prop_type_assertion(ts_as) {
            continue;
        }
        let node = match &ts_as.type_annotation {
            TSType::TSTypeReference(type_ref) => type_ref
                .type_arguments
                .as_ref()
                .and_then(|args| args.params.first()),
            TSType::TSFunctionType(fn_type) => Some(&fn_type.return_type.type_annotation),
            TSType::TSConstructorType(ctor) => Some(&ctor.return_type.type_annotation),
            _ => None,
        };
        return match node {
            Some(node) => MacroFieldPayloadLowering::Payload(verter_type_expr_oxc::lower_ts_type(
                node, source,
            )),
            None => MacroFieldPayloadLowering::Unauthored,
        };
    }
    MacroFieldPayloadLowering::Unauthored
}

/// Stamp the content-free authored payload locators onto a fully-assembled
/// macro at its FINAL index. A locator addresses the analyzer's replayable
/// field positions (`macros[macro_index].<fields>[field_index]`); the anchor
/// mirrors the analyzer's local-file scope convention (empty producing
/// canonical = the local file; the owning declaration is the component's
/// `default` value symbol). A field whose scope pairing is absent has no
/// authored annotation and keeps `payload: None` — never a fabricated
/// position. Slot BINDING payloads stay `None`: the flat field-position
/// vocabulary cannot address a nested (slot, binding) position honestly, so
/// typed binding demand is host-raised.
pub(crate) fn stamp_macro_payload_locators(mac: &mut AnalyzedMacro, macro_index: u32) {
    use verter_type_expr::locators::{
        AuthoredAnchor, LocatorSymbolSpace, MacroPayloadLocator, MacroPayloadPosition,
    };

    fn local_default_anchor(owner: TopLevelOwnerId) -> AuthoredAnchor {
        AuthoredAnchor {
            canonical_id: verter_type_expr::OwnedStr::from(""),
            owner,
            symbol: verter_type_expr::OwnedStr::from("default"),
            space: LocatorSymbolSpace::Value,
        }
    }
    let owner = mac.owner;
    let field_locator = |macro_index: u32, field_index: usize| {
        Some(MacroPayloadLocator {
            anchor: local_default_anchor(owner),
            macro_index,
            payload: MacroPayloadPosition::Field {
                field_index: u32::try_from(field_index).ok()?,
            },
        })
    };

    if mac.parsed_type_argument_scope.is_some() {
        mac.parsed_type_argument = Some(MacroPayloadLocator {
            anchor: local_default_anchor(owner),
            macro_index,
            payload: MacroPayloadPosition::TypeArgument,
        });
    }
    for (field_index, field) in mac.prop_fields.iter_mut().enumerate() {
        if field.type_expr_scope.is_some() {
            field.payload = field_locator(macro_index, field_index);
        }
    }
    for (field_index, field) in mac.emit_fields.iter_mut().enumerate() {
        if field.payload_expr_scope.is_some() {
            field.payload = field_locator(macro_index, field_index);
        }
    }
    for (field_index, field) in mac.slot_fields.iter_mut().enumerate() {
        if field.return_expr_scope.is_some() {
            field.payload = field_locator(macro_index, field_index);
        }
    }
    for (field_index, field) in mac.expose_fields.iter_mut().enumerate() {
        if field.type_expr_scope.is_some() {
            field.payload = field_locator(macro_index, field_index);
        }
    }
}

// ── Local type registry for resolving TSTypeReference in defineProps ──

/// A local type declaration found in the same script block.
enum LocalTypeDecl<'a> {
    Interface {
        body: &'a TSInterfaceBody<'a>,
        extends: &'a [TSInterfaceHeritage<'a>],
    },
    Alias(&'a TSType<'a>),
    Class,
}

/// Read-only lexical view over exact-owner local type registries.
///
/// The owner maps remain disjoint. Lookup checks the exact owner first, then
/// the sole validated module parent for an instance owner. An ambiguous parent
/// produces no second layer, and module/frontmatter owners never see instance
/// declarations.
#[derive(Clone, Copy)]
struct LocalTypeRegistryView<'program, 'registry> {
    registries: &'registry FxHashMap<TopLevelOwnerId, FxHashMap<String, LocalTypeDecl<'program>>>,
    owners: &'registry TopLevelOwnerTable,
    scope_owner: TopLevelOwnerId,
}

impl<'program, 'registry> LocalTypeRegistryView<'program, 'registry> {
    fn new(
        registries: &'registry FxHashMap<
            TopLevelOwnerId,
            FxHashMap<String, LocalTypeDecl<'program>>,
        >,
        owners: &'registry TopLevelOwnerTable,
        owner: TopLevelOwnerId,
    ) -> Self {
        Self {
            registries,
            owners,
            scope_owner: owner,
        }
    }

    fn resolve(self, name: &str) -> Option<(Self, &'registry LocalTypeDecl<'program>)> {
        for owner in std::iter::once(self.scope_owner)
            .chain(self.owners.validated_lexical_parent_owner(self.scope_owner))
        {
            if let Some(declaration) = self
                .registries
                .get(&owner)
                .and_then(|registry| registry.get(name))
            {
                return Some((Self::new(self.registries, self.owners, owner), declaration));
            }
        }
        None
    }

    fn contains_key(&self, name: &str) -> bool {
        self.resolve(name).is_some()
    }

    fn is_empty(&self) -> bool {
        std::iter::once(self.scope_owner)
            .chain(self.owners.validated_lexical_parent_owner(self.scope_owner))
            .all(|owner| self.registries.get(&owner).is_none_or(FxHashMap::is_empty))
    }

    fn for_each_visible(self, mut visit: impl FnMut(&LocalTypeDecl<'program>)) {
        let local = self.registries.get(&self.scope_owner);
        if let Some(local) = local {
            for declaration in local.values() {
                visit(declaration);
            }
        }
        let parent = self
            .owners
            .validated_lexical_parent_owner(self.scope_owner)
            .and_then(|owner| self.registries.get(&owner));
        if let Some(parent) = parent {
            for (name, declaration) in parent {
                if local.is_none_or(|local| !local.contains_key(name)) {
                    visit(declaration);
                }
            }
        }
    }
}

fn insert_local_type_decl_from_declaration<'a>(
    registry: &mut FxHashMap<String, LocalTypeDecl<'a>>,
    decl: &'a Declaration<'a>,
) {
    match decl {
        Declaration::TSInterfaceDeclaration(decl) => {
            let extends: &[TSInterfaceHeritage<'_>] = &decl.extends;
            registry.insert(
                decl.id.name.to_string(),
                LocalTypeDecl::Interface {
                    body: &decl.body,
                    extends,
                },
            );
        }
        Declaration::TSTypeAliasDeclaration(decl) => {
            registry.insert(
                decl.id.name.to_string(),
                LocalTypeDecl::Alias(&decl.type_annotation),
            );
        }
        Declaration::ClassDeclaration(decl) => {
            if let Some(ref id) = decl.id {
                registry.insert(id.name.to_string(), LocalTypeDecl::Class);
            }
        }
        _ => {}
    }
}

fn build_local_type_registries<'a>(
    program: &'a Program<'a>,
    owners: &TopLevelOwnerTable,
) -> FxHashMap<TopLevelOwnerId, FxHashMap<String, LocalTypeDecl<'a>>> {
    // Each top-level statement contributes at most one registry entry, so
    // the statement count is a tight capacity bound — sized up front
    // instead of growing by doubling (type-decl-dominated files, the hot
    // case, land close to exact).
    let mut registries = FxHashMap::default();
    for (statement_index, stmt) in program.body.iter().enumerate() {
        let owner = owners.statement(statement_index).owner;
        let registry = registries.entry(owner).or_insert_with(|| {
            FxHashMap::with_capacity_and_hasher(program.body.len(), Default::default())
        });
        match stmt {
            Statement::TSInterfaceDeclaration(decl) => {
                let extends: &[TSInterfaceHeritage<'_>] = &decl.extends;
                registry.insert(
                    decl.id.name.to_string(),
                    LocalTypeDecl::Interface {
                        body: &decl.body,
                        extends,
                    },
                );
            }
            Statement::TSTypeAliasDeclaration(decl) => {
                registry.insert(
                    decl.id.name.to_string(),
                    LocalTypeDecl::Alias(&decl.type_annotation),
                );
            }
            Statement::ClassDeclaration(decl) => {
                if let Some(ref id) = decl.id {
                    registry.insert(id.name.to_string(), LocalTypeDecl::Class);
                }
            }
            Statement::ExportDeclaration(export) => {
                let decl = &export.declaration;
                insert_local_type_decl_from_declaration(registry, decl);
            }
            _ => {}
        }
    }
    registries
}

/// Extract prop fields from an interface body. The `declared_in_macro_type_arg`
/// argument is propagated unchanged — callers know the contextual provenance
/// of the body being walked.
fn extract_fields_from_interface_body(
    body: &TSInterfaceBody<'_>,
    source: &str,
    comments: &[Comment],
    declared_in_macro_type_arg: bool,
) -> Vec<AnalyzedPropField> {
    extract_fields_from_interface_body_like(
        &body.body,
        source,
        comments,
        declared_in_macro_type_arg,
    )
}

/// Resolve prop fields from a TSType using the local type registry.
/// Returns `None` if the type cannot be resolved locally (triggers TS fallback).
///
/// `declared_in_macro_type_arg` is the provenance fact for every member
/// extracted from this type's own body. The recursive walk preserves it
/// through utility-type unwraps (`Partial`, `Required`), inline-literal arms
/// of intersections, and inline `TSTypeLiteral` direct expansions. When the
/// walker enters a `TSTypeReference` to a local interface, its heritage
/// (`extends`) parents are resolved with `declared_in_macro_type_arg = false`
/// (those names arrive via inheritance), while the referenced interface's own
/// body inherits the caller's provenance (the author wrote the name in their
/// declared shape, even if via a local-alias chain).
fn resolve_type_to_prop_fields(
    ts_type: &TSType<'_>,
    registry: LocalTypeRegistryView<'_, '_>,
    source: &str,
    comments: &[Comment],
    visited: &mut FxHashSet<String>,
    declared_in_macro_type_arg: bool,
) -> Option<Vec<AnalyzedPropField>> {
    match ts_type {
        TSType::TSTypeLiteral(literal) => Some(extract_fields_from_interface_body_like(
            &literal.members,
            source,
            comments,
            declared_in_macro_type_arg,
        )),
        TSType::TSTypeReference(ref_type) => {
            let name = type_name_to_string(&ref_type.type_name);

            // Recursion guard
            if visited.contains(&name) {
                return Some(Vec::new());
            }

            // Check for known utility types
            if let Some(ref type_args) = ref_type.type_arguments {
                match name.as_str() {
                    "Partial" => {
                        if let Some(first) = type_args.params.first() {
                            visited.insert(name.clone());
                            let result = resolve_type_to_prop_fields(
                                first,
                                registry,
                                source,
                                comments,
                                visited,
                                declared_in_macro_type_arg,
                            );
                            visited.remove(&name);
                            return result.map(|fields| {
                                fields
                                    .into_iter()
                                    .map(|mut f| {
                                        f.is_optional = true;
                                        f
                                    })
                                    .collect()
                            });
                        }
                    }
                    "Required" => {
                        if let Some(first) = type_args.params.first() {
                            visited.insert(name.clone());
                            let result = resolve_type_to_prop_fields(
                                first,
                                registry,
                                source,
                                comments,
                                visited,
                                declared_in_macro_type_arg,
                            );
                            visited.remove(&name);
                            return result.map(|fields| {
                                fields
                                    .into_iter()
                                    .map(|mut f| {
                                        f.is_optional = false;
                                        f
                                    })
                                    .collect()
                            });
                        }
                    }
                    "Pick" | "Omit" | "ReturnType" | "InstanceType" | "Record" | "Extract"
                    | "Exclude" | "NonNullable" => {
                        return None; // Unresolvable by Rust
                    }
                    _ => {}
                }
            }

            // Look up in local registry
            visited.insert(name.clone());
            let result = match registry.resolve(&name) {
                Some((declaration_registry, LocalTypeDecl::Interface { body, extends })) => {
                    // Resolve extends chain via direct registry lookup.
                    // Skip unresolvable heritage clauses rather than aborting,
                    // so that successfully-resolved parents and own fields
                    // are still returned. Heritage members are NOT declared
                    // in the macro type arg.
                    let mut all_fields = Vec::new();
                    let mut seen_names = FxHashSet::default();
                    for heritage in *extends {
                        let Some(parent_name) = heritage_name(&heritage.type_name) else {
                            continue;
                        };
                        let Some((parent_registry, parent_decl)) =
                            declaration_registry.resolve(&parent_name)
                        else {
                            continue;
                        };
                        let Some(parent_fields) = resolve_interface_decl(
                            &parent_name,
                            parent_decl,
                            parent_registry,
                            source,
                            comments,
                            visited,
                            false,
                        ) else {
                            continue;
                        };
                        for field in parent_fields {
                            if seen_names.insert(field.name.clone()) {
                                all_fields.push(field);
                            }
                        }
                    }
                    // Add own fields (child overrides parent). The interface's own
                    // body members preserve the caller's provenance — they are
                    // members the author wrote in the type they referenced from
                    // the macro's T argument.
                    let own_fields = extract_fields_from_interface_body(
                        body,
                        source,
                        comments,
                        declared_in_macro_type_arg,
                    );
                    for field in own_fields {
                        if seen_names.insert(field.name.clone()) {
                            all_fields.push(field);
                        }
                    }
                    Some(all_fields)
                }
                Some((declaration_registry, LocalTypeDecl::Alias(aliased_type))) => {
                    resolve_type_to_prop_fields(
                        aliased_type,
                        declaration_registry,
                        source,
                        comments,
                        visited,
                        declared_in_macro_type_arg,
                    )
                }
                Some((_, LocalTypeDecl::Class)) => None, // Unresolvable
                None => None,                            // Not found locally
            };
            visited.remove(&name);
            result
        }
        TSType::TSIntersectionType(intersection) => {
            // TypeScript intersection semantics: `A & B` publishes the
            // union of A's and B's members. An arm we cannot resolve
            // locally (`None`) contributes nothing but MUST NOT
            // invalidate the contributions of resolvable arms — the
            // same non-fatal-unsupported merge the prepared-surface
            // projector applies on the cross-file path.
            let mut all_fields = Vec::new();
            let mut seen_names = FxHashSet::default();
            let mut any_resolved = false;
            for t in &intersection.types {
                if let Some(fields) = resolve_type_to_prop_fields(
                    t,
                    registry,
                    source,
                    comments,
                    visited,
                    declared_in_macro_type_arg,
                ) {
                    any_resolved = true;
                    for field in fields {
                        if seen_names.insert(field.name.clone()) {
                            all_fields.push(field);
                        }
                    }
                }
            }
            if any_resolved {
                Some(all_fields)
            } else {
                None
            }
        }
        TSType::TSUnionType(_) => None, // Union types aren't prop field sources
        _ => None,
    }
}

/// Extract prop fields from TSSignature members (shared between TSTypeLiteral and interface bodies).
///
/// `declared_in_macro_type_arg` is propagated to every constructed
/// `AnalyzedPropField` — callers know whether the members belong to the SFC
/// author's own `defineProps<T>()` body shape (`true`) or to inherited /
/// heritage / utility-expansion code (`false`).
fn extract_fields_from_interface_body_like(
    members: &[TSSignature<'_>],
    source: &str,
    comments: &[Comment],
    declared_in_macro_type_arg: bool,
) -> Vec<AnalyzedPropField> {
    members
        .iter()
        .filter_map(|member| {
            if let TSSignature::TSPropertySignature(prop) = member {
                let key_name = match &prop.key {
                    PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
                    PropertyKey::StringLiteral(lit) => Some(lit.value.to_string()),
                    _ => None,
                };
                // Lower the OXC `TSType<'_>` AST node directly. Source slicing is
                // display-only.
                let (type_annotation, has_authored_annotation) = match prop.type_annotation.as_ref()
                {
                    Some(ta) => {
                        let start = ta.type_annotation.span().start as usize;
                        let end = ta.type_annotation.span().end as usize;
                        let display = if end <= source.len() {
                            let text = source[start..end].trim();
                            (!text.is_empty()).then(|| text.to_string())
                        } else {
                            None
                        };
                        (display, true)
                    }
                    None => (None, false),
                };
                // The scope pairing records authored-annotation PRESENCE (the
                // local-file empty scope); the payload position is stamped at
                // the macro's final index by `stamp_macro_payload_locators`.
                let type_expr_scope =
                    has_authored_annotation.then(|| verter_type_expr::TypeExprScope::new(""));
                let (description, tags) = extract_jsdoc_for(comments, prop.span().start, source);
                key_name.map(|name| AnalyzedPropField {
                    name,
                    is_optional: prop.optional,
                    span: verter_span::Span::new(prop.key.span().start, prop.key.span().end),
                    type_annotation,
                    description,
                    tags,
                    resolution_source: TypeResolutionSource::Rust,
                    resolution_error: None,
                    payload: None,
                    type_expr_scope,
                    declared_in_macro_type_arg,
                    constructor_bindings: Vec::new(),
                })
            } else {
                None
            }
        })
        .collect()
}

/// Convert a `TSTypeName` to a string.
fn type_name_to_string(type_name: &TSTypeName<'_>) -> String {
    match type_name {
        TSTypeName::IdentifierReference(id) => id.name.to_string(),
        TSTypeName::QualifiedName(qualified) => {
            format!(
                "{}.{}",
                type_name_to_string(&qualified.left),
                qualified.right.name
            )
        }
        _ => String::new(),
    }
}

/// Extract an identifier name from an interface `extends` heritage type name.
fn heritage_name(name: &TSTypeName<'_>) -> Option<String> {
    match name {
        TSTypeName::IdentifierReference(id) => Some(id.name.to_string()),
        _ => None,
    }
}

/// Post-process macros to resolve local type references in prop fields.
///
/// For `defineProps<Props>()` where `Props` is a local interface, this resolves
/// the interface members into prop fields. Also populates `resolved_local_types`
/// for the schema layer.
pub(crate) fn resolve_macro_type_references_with_owners(
    program: &Program<'_>,
    macros: &mut [AnalyzedMacro],
    source: &str,
    owners: &TopLevelOwnerTable,
) {
    let registries = build_local_type_registries(program, owners);
    if registries.is_empty() {
        return;
    }

    // Collect type param AST nodes for each macro by matching spans
    let props_type_params = collect_macro_call_type_params(program, "defineProps");
    let emits_type_params = collect_macro_call_type_params(program, "defineEmits");
    let slots_type_params = collect_macro_call_type_params(program, "defineSlots");

    for mac in macros.iter_mut() {
        if !mac.is_type_based || mac.type_references.is_empty() {
            continue;
        }
        let registry = LocalTypeRegistryView::new(&registries, owners, mac.owner);
        if registry.is_empty() {
            continue;
        }

        // Check if any type references are in our registry (need resolution)
        let has_local_refs = mac
            .type_references
            .iter()
            .any(|r| registry.contains_key(r.as_str()));
        if !has_local_refs {
            continue;
        }

        match mac.kind {
            AnalyzedMacroKind::DefineProps => {
                resolve_local_define_props(
                    mac,
                    &props_type_params,
                    registry,
                    source,
                    &program.comments,
                );
            }
            AnalyzedMacroKind::DefineEmits => {
                resolve_local_define_emits(
                    mac,
                    &emits_type_params,
                    registry,
                    source,
                    &program.comments,
                );
            }
            AnalyzedMacroKind::DefineSlots => {
                resolve_local_define_slots(
                    mac,
                    &slots_type_params,
                    registry,
                    source,
                    &program.comments,
                );
            }
            _ => continue,
        }
    }
}

/// Resolve local types for a defineProps macro.
fn resolve_local_define_props(
    mac: &mut AnalyzedMacro,
    type_params: &[(u32, &TSType<'_>)],
    registry: LocalTypeRegistryView<'_, '_>,
    source: &str,
    comments: &[Comment],
) {
    let mut visited = FxHashSet::default();
    let mut resolved_types = Vec::new();

    let mac_start = mac.span.start;
    if let Some(type_param) = type_params.iter().find(|tp| tp.0 == mac_start) {
        let direct_local_root_names = collect_direct_local_macro_root_names(type_param.1);
        if let Some(fields) = resolve_type_to_prop_fields(
            type_param.1,
            registry,
            source,
            comments,
            &mut visited,
            true,
        ) {
            for type_ref in &direct_local_root_names {
                if let Some((declaration_registry, decl)) = registry.resolve(type_ref.as_str()) {
                    visited.clear();
                    if let Some(ref_fields) = resolve_interface_decl(
                        type_ref,
                        decl,
                        declaration_registry,
                        source,
                        comments,
                        &mut visited,
                        true,
                    ) {
                        let expanded = build_expanded_type_text(&ref_fields);
                        let span = match decl {
                            LocalTypeDecl::Interface { body, .. } => {
                                verter_span::Span::new(body.span.start, body.span.end)
                            }
                            LocalTypeDecl::Alias(t) => {
                                verter_span::Span::new(t.span().start, t.span().end)
                            }
                            LocalTypeDecl::Class => verter_span::Span::default(),
                        };
                        resolved_types.push(ResolvedLocalType {
                            name: type_ref.clone(),
                            owner: declaration_registry.scope_owner,
                            expanded,
                            shape: local_type_ref_shape(type_ref, declaration_registry.scope_owner),
                            span,
                        });
                    }
                }
            }
            mac.prop_fields = fields;
        } else {
            visited.clear();
            if let Some(fields) = resolve_type_to_local_own_prop_fields(
                type_param.1,
                registry,
                source,
                comments,
                &mut visited,
                true,
            ) {
                mac.prop_fields = fields;
            }
        }
    } else {
        // Fallback: resolve individual type references (single ref case)
        visited.clear();
        if mac.type_references.len() == 1 {
            let type_ref = &mac.type_references[0];
            if let Some((declaration_registry, decl)) = registry.resolve(type_ref.as_str()) {
                if let Some(fields) = resolve_interface_decl(
                    type_ref,
                    decl,
                    declaration_registry,
                    source,
                    comments,
                    &mut visited,
                    true,
                ) {
                    let expanded = build_expanded_type_text(&fields);
                    let span = match decl {
                        LocalTypeDecl::Interface { body, .. } => {
                            verter_span::Span::new(body.span.start, body.span.end)
                        }
                        LocalTypeDecl::Alias(t) => {
                            verter_span::Span::new(t.span().start, t.span().end)
                        }
                        LocalTypeDecl::Class => verter_span::Span::default(),
                    };
                    resolved_types.push(ResolvedLocalType {
                        name: type_ref.clone(),
                        owner: declaration_registry.scope_owner,
                        expanded,
                        shape: local_type_ref_shape(type_ref, declaration_registry.scope_owner),
                        span,
                    });
                    mac.prop_fields = fields;
                } else {
                    visited.clear();
                    if let Some(fields) = resolve_local_decl_own_prop_fields(
                        decl,
                        declaration_registry,
                        source,
                        comments,
                        &mut visited,
                        true,
                    ) {
                        mac.prop_fields = fields;
                    }
                }
            }
        }
    }

    mac.resolved_local_types = resolved_types;
}

fn collect_direct_local_macro_root_names(ts_type: &TSType<'_>) -> Vec<String> {
    fn collect(ts_type: &TSType<'_>, direct_roots: &mut Vec<String>) -> bool {
        match ts_type {
            TSType::TSParenthesizedType(parenthesized) => {
                collect(&parenthesized.type_annotation, direct_roots)
            }
            TSType::TSTypeReference(type_ref) => {
                let name = type_name_to_string(&type_ref.type_name);
                if name.is_empty() {
                    return false;
                }
                direct_roots.push(name);
                true
            }
            TSType::TSIntersectionType(intersection) => {
                let start_len = direct_roots.len();
                if intersection
                    .types
                    .iter()
                    .all(|inner| collect(inner, direct_roots))
                {
                    true
                } else {
                    direct_roots.truncate(start_len);
                    false
                }
            }
            _ => false,
        }
    }

    let mut direct_roots = Vec::new();
    if !collect(ts_type, &mut direct_roots) {
        return Vec::new();
    }

    let mut seen = FxHashSet::default();
    direct_roots
        .into_iter()
        .filter(|name| seen.insert(name.clone()))
        .collect()
}

fn resolve_local_decl_own_prop_fields(
    decl: &LocalTypeDecl<'_>,
    registry: LocalTypeRegistryView<'_, '_>,
    source: &str,
    comments: &[Comment],
    visited: &mut FxHashSet<String>,
    declared_in_macro_type_arg: bool,
) -> Option<Vec<AnalyzedPropField>> {
    match decl {
        LocalTypeDecl::Interface { body, .. } => Some(extract_fields_from_interface_body(
            body,
            source,
            comments,
            declared_in_macro_type_arg,
        )),
        LocalTypeDecl::Alias(aliased_type) => resolve_type_to_local_own_prop_fields(
            aliased_type,
            registry,
            source,
            comments,
            visited,
            declared_in_macro_type_arg,
        ),
        LocalTypeDecl::Class => None,
    }
}

fn resolve_type_to_local_own_prop_fields(
    ts_type: &TSType<'_>,
    registry: LocalTypeRegistryView<'_, '_>,
    source: &str,
    comments: &[Comment],
    visited: &mut FxHashSet<String>,
    declared_in_macro_type_arg: bool,
) -> Option<Vec<AnalyzedPropField>> {
    match ts_type {
        TSType::TSTypeLiteral(literal) => Some(extract_fields_from_interface_body_like(
            &literal.members,
            source,
            comments,
            declared_in_macro_type_arg,
        )),
        TSType::TSParenthesizedType(parenthesized) => resolve_type_to_local_own_prop_fields(
            &parenthesized.type_annotation,
            registry,
            source,
            comments,
            visited,
            declared_in_macro_type_arg,
        ),
        TSType::TSTypeReference(type_ref) => {
            let name = type_name_to_string(&type_ref.type_name);
            if name.is_empty() || !visited.insert(name.clone()) {
                return None;
            }
            let result = match registry.resolve(&name) {
                Some((_, LocalTypeDecl::Interface { body, .. })) => {
                    Some(extract_fields_from_interface_body(
                        body,
                        source,
                        comments,
                        declared_in_macro_type_arg,
                    ))
                }
                Some((declaration_registry, LocalTypeDecl::Alias(aliased_type))) => {
                    resolve_type_to_local_own_prop_fields(
                        aliased_type,
                        declaration_registry,
                        source,
                        comments,
                        visited,
                        declared_in_macro_type_arg,
                    )
                }
                Some((_, LocalTypeDecl::Class)) | None => None,
            };
            visited.remove(&name);
            result
        }
        TSType::TSIntersectionType(intersection) => {
            let mut all_fields = Vec::new();
            let mut seen_names = FxHashSet::default();
            for ty in &intersection.types {
                if let Some(fields) = resolve_type_to_local_own_prop_fields(
                    ty,
                    registry,
                    source,
                    comments,
                    visited,
                    declared_in_macro_type_arg,
                ) {
                    for field in fields {
                        if seen_names.insert(field.name.clone()) {
                            all_fields.push(field);
                        }
                    }
                }
            }
            (!all_fields.is_empty()).then_some(all_fields)
        }
        _ => None,
    }
}

/// Resolve local types for a defineEmits macro.
fn resolve_local_define_emits(
    mac: &mut AnalyzedMacro,
    type_params: &[(u32, &TSType<'_>)],
    registry: LocalTypeRegistryView<'_, '_>,
    source: &str,
    comments: &[Comment],
) {
    let mut visited = FxHashSet::default();
    let mac_start = mac.span.start;

    if let Some(type_param) = type_params.iter().find(|tp| tp.0 == mac_start) {
        if let Some(fields) =
            resolve_type_to_emit_fields(type_param.1, registry, source, comments, &mut visited)
        {
            mac.emit_fields = fields;
        }
    } else if mac.type_references.len() == 1 {
        let type_ref = &mac.type_references[0];
        if let Some((declaration_registry, decl)) = registry.resolve(type_ref.as_str()) {
            let mut emit_state = ();
            if let Some(fields) = resolve_interface_decl_generic(
                type_ref,
                decl,
                declaration_registry,
                source,
                comments,
                &mut visited,
                &mut emit_state,
                &extract_emit_fields_from_members_at,
            ) {
                mac.emit_fields = fields;
            }
        }
    }
}

/// Resolve local types for a defineSlots macro.
fn resolve_local_define_slots(
    mac: &mut AnalyzedMacro,
    type_params: &[(u32, &TSType<'_>)],
    registry: LocalTypeRegistryView<'_, '_>,
    source: &str,
    comments: &[Comment],
) {
    let mut visited = FxHashSet::default();
    let mac_start = mac.span.start;

    if let Some(type_param) = type_params.iter().find(|tp| tp.0 == mac_start) {
        if let Some(fields) =
            resolve_type_to_slot_fields(type_param.1, registry, source, comments, &mut visited)
        {
            mac.slot_fields = fields;
        }
    } else if mac.type_references.len() == 1 {
        let type_ref = &mac.type_references[0];
        if let Some((declaration_registry, decl)) = registry.resolve(type_ref.as_str()) {
            let mut state = ();
            if let Some(fields) = resolve_interface_decl_generic(
                type_ref,
                decl,
                declaration_registry,
                source,
                comments,
                &mut visited,
                &mut state,
                &|members, source, comments, _state| {
                    extract_slot_fields_from_members(members, source, comments)
                },
            ) {
                mac.slot_fields = fields;
            }
        }
    }
}

/// Collect the type parameter AST nodes for all calls to `callee_name<T>()` in the program.
/// Returns `(call_span_start, &TSType)` pairs.
fn collect_macro_call_type_params<'a>(
    program: &'a Program<'a>,
    callee_name: &str,
) -> Vec<(u32, &'a TSType<'a>)> {
    let mut result = Vec::new();
    for stmt in &program.body {
        collect_macro_call_from_stmt(stmt, callee_name, &mut result);
    }
    result
}

fn collect_macro_call_from_stmt<'a>(
    stmt: &'a Statement<'a>,
    callee_name: &str,
    result: &mut Vec<(u32, &'a TSType<'a>)>,
) {
    match stmt {
        Statement::ExpressionStatement(es) => {
            collect_macro_call_from_expr(&es.expression, callee_name, result);
        }
        Statement::VariableDeclaration(decl) => {
            for d in &decl.declarations {
                if let Some(init) = &d.init {
                    collect_macro_call_from_expr(init, callee_name, result);
                }
            }
        }
        _ => {}
    }
}

/// The macro call `expr` is, and for `defineProps` the ones under it as a
/// first argument (`withDefaults(defineProps<T>(), …)`), walked down those
/// first arguments in a loop.
fn collect_macro_call_from_expr<'a>(
    expr: &'a Expression<'a>,
    callee_name: &str,
    result: &mut Vec<(u32, &'a TSType<'a>)>,
) {
    let mut expr = expr;
    while let Some(call) = wrapped_call(expr) {
        let is_target =
            matches!(&call.callee, Expression::Identifier(id) if id.name == callee_name);
        if is_target {
            if let Some(ref type_args) = call.type_arguments {
                if let Some(first) = type_args.params.first() {
                    result.push((call.span.start, first));
                }
            }
        }
        // Also check for withDefaults(defineProps<T>(), ...) — only relevant for defineProps
        match call.arguments.first().and_then(|arg| arg.as_expression()) {
            Some(inner_expr) if callee_name == "defineProps" => expr = inner_expr,
            _ => return,
        }
    }
}

/// Resolve an interface declaration to prop fields (recursive helper).
///
/// `declared_in_macro_type_arg` flows to the interface's own body members.
/// Heritage (`extends`) parents are always resolved with `false` — their
/// members arrived via inheritance, not via the SFC author's declared shape.
fn resolve_interface_decl(
    name: &str,
    decl: &LocalTypeDecl<'_>,
    registry: LocalTypeRegistryView<'_, '_>,
    source: &str,
    comments: &[Comment],
    visited: &mut FxHashSet<String>,
    declared_in_macro_type_arg: bool,
) -> Option<Vec<AnalyzedPropField>> {
    if visited.contains(name) {
        return Some(Vec::new());
    }
    visited.insert(name.to_string());
    let result = match decl {
        LocalTypeDecl::Interface { body, extends } => {
            let mut fields = Vec::new();
            let mut seen_names = FxHashSet::default();

            // resolve_interface_decl is strict: require ALL heritage to resolve.
            // This is used for publishing complete type expansions to
            // resolved_local_types, where partial expansions would be misleading.
            // (In contrast, resolve_type_to_prop_fields is tolerant and skips
            // unresolvable heritage to preserve own fields.)
            for heritage in *extends {
                let parent_name = heritage_name(&heritage.type_name)?;
                let (parent_registry, parent_decl) = registry.resolve(&parent_name)?;
                let parent_fields = resolve_interface_decl(
                    &parent_name,
                    parent_decl,
                    parent_registry,
                    source,
                    comments,
                    visited,
                    false,
                )?;
                for field in parent_fields {
                    if seen_names.insert(field.name.clone()) {
                        fields.push(field);
                    }
                }
            }

            let own_fields = extract_fields_from_interface_body(
                body,
                source,
                comments,
                declared_in_macro_type_arg,
            );
            for field in own_fields {
                if seen_names.insert(field.name.clone()) {
                    fields.push(field);
                }
            }
            Some(fields)
        }
        LocalTypeDecl::Alias(aliased_type) => resolve_type_to_prop_fields(
            aliased_type,
            registry,
            source,
            comments,
            visited,
            declared_in_macro_type_arg,
        ),
        LocalTypeDecl::Class => None,
    };
    visited.remove(name);
    result
}

// ── Generic local type resolution for emit/slot fields ──
// Single resolver shared by emits and slots. The field policy keeps their
// distinct interface ordering semantics inside this shared traversal.

/// Trait for extracting a dedup key from a resolved field.
trait NamedField: Sized {
    fn field_name(&self) -> &str;

    /// Reconcile interface-body precedence with any producer coordinate space.
    fn order_interface_fields(own_fields: Vec<Self>, heritage_fields: Vec<Self>) -> Vec<Self>;
}

impl NamedField for AnalyzedEmitField {
    fn field_name(&self) -> &str {
        &self.name
    }

    fn order_interface_fields(mut own_fields: Vec<Self>, heritage_fields: Vec<Self>) -> Vec<Self> {
        own_fields.extend(heritage_fields);
        own_fields
    }
}

impl NamedField for AnalyzedSlotField {
    fn field_name(&self) -> &str {
        &self.name
    }

    fn order_interface_fields(mut own_fields: Vec<Self>, heritage_fields: Vec<Self>) -> Vec<Self> {
        own_fields.extend(heritage_fields);
        own_fields
    }
}

fn append_unique_named_fields<T: NamedField>(
    target: &mut Vec<T>,
    seen_names: &mut FxHashSet<String>,
    fields: impl IntoIterator<Item = T>,
) {
    for field in fields {
        if seen_names.insert(field.field_name().to_string()) {
            target.push(field);
        }
    }
}

/// Generic type-to-fields resolver. Shared walker for emit/slot fields.
/// Returns `None` if the type cannot be resolved locally (triggers host fallback).
///
/// Termination behavior: does not emit partial/guessed fields, does not fall back
/// to host resolution. Leaves the branch empty for unresolvable types.
#[allow(clippy::type_complexity)]
fn resolve_type_to_fields<T: NamedField + Clone, S>(
    ts_type: &TSType<'_>,
    registry: LocalTypeRegistryView<'_, '_>,
    source: &str,
    comments: &[Comment],
    visited: &mut FxHashSet<String>,
    state: &mut S,
    extract_from_members: &dyn Fn(&[TSSignature<'_>], &str, &[Comment], &mut S) -> Vec<T>,
) -> Option<Vec<T>> {
    match ts_type {
        TSType::TSTypeLiteral(literal) => Some(extract_from_members(
            &literal.members,
            source,
            comments,
            state,
        )),
        TSType::TSTypeReference(ref_type) => {
            let name = type_name_to_string(&ref_type.type_name);
            if visited.contains(&name) {
                return Some(Vec::new());
            }
            // Utility types are unresolvable locally — stop without inventing fields
            if ref_type.type_arguments.is_some() {
                match name.as_str() {
                    "Partial" | "Required" | "Pick" | "Omit" | "ReturnType" | "InstanceType"
                    | "Record" | "Extract" | "Exclude" | "NonNullable" => {
                        return None;
                    }
                    _ => {}
                }
            }
            visited.insert(name.clone());
            let result = match registry.resolve(&name) {
                Some((declaration_registry, LocalTypeDecl::Interface { body, extends })) => {
                    let mut all_fields = Vec::new();
                    let mut seen_names = FxHashSet::default();
                    let mut heritage_fields = Vec::new();
                    for heritage in *extends {
                        let Some(parent_name) = heritage_name(&heritage.type_name) else {
                            continue;
                        };
                        let Some((parent_registry, parent_decl)) =
                            declaration_registry.resolve(&parent_name)
                        else {
                            continue;
                        };
                        let Some(parent_fields) = resolve_interface_decl_generic(
                            &parent_name,
                            parent_decl,
                            parent_registry,
                            source,
                            comments,
                            visited,
                            state,
                            extract_from_members,
                        ) else {
                            continue;
                        };
                        heritage_fields.extend(parent_fields);
                    }
                    let own_fields = extract_from_members(&body.body, source, comments, state);
                    append_unique_named_fields(
                        &mut all_fields,
                        &mut seen_names,
                        T::order_interface_fields(own_fields, heritage_fields),
                    );
                    Some(all_fields)
                }
                Some((declaration_registry, LocalTypeDecl::Alias(aliased_type))) => {
                    resolve_type_to_fields(
                        aliased_type,
                        declaration_registry,
                        source,
                        comments,
                        visited,
                        state,
                        extract_from_members,
                    )
                }
                Some((_, LocalTypeDecl::Class)) | None => None,
            };
            visited.remove(&name);
            result
        }
        TSType::TSIntersectionType(intersection) => {
            let mut all_fields = Vec::new();
            let mut seen_names = FxHashSet::default();
            for t in &intersection.types {
                if let Some(fields) = resolve_type_to_fields(
                    t,
                    registry,
                    source,
                    comments,
                    visited,
                    state,
                    extract_from_members,
                ) {
                    for field in fields {
                        if seen_names.insert(field.field_name().to_string()) {
                            all_fields.push(field);
                        }
                    }
                }
            }
            Some(all_fields)
        }
        _ => None,
    }
}

/// Generic interface declaration resolver. Shared by emit/slot resolution.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn resolve_interface_decl_generic<T: NamedField + Clone, S>(
    name: &str,
    decl: &LocalTypeDecl<'_>,
    registry: LocalTypeRegistryView<'_, '_>,
    source: &str,
    comments: &[Comment],
    visited: &mut FxHashSet<String>,
    state: &mut S,
    extract_from_members: &dyn Fn(&[TSSignature<'_>], &str, &[Comment], &mut S) -> Vec<T>,
) -> Option<Vec<T>> {
    if visited.contains(name) {
        return Some(Vec::new());
    }
    visited.insert(name.to_string());
    let result = match decl {
        LocalTypeDecl::Interface { body, extends } => {
            let mut fields = Vec::new();
            let mut seen_names = FxHashSet::default();
            let mut heritage_fields = Vec::new();
            for heritage in *extends {
                let Some(parent_name) = heritage_name(&heritage.type_name) else {
                    continue;
                };
                let Some((parent_registry, parent_decl)) = registry.resolve(&parent_name) else {
                    continue;
                };
                let Some(parent_fields) = resolve_interface_decl_generic(
                    &parent_name,
                    parent_decl,
                    parent_registry,
                    source,
                    comments,
                    visited,
                    state,
                    extract_from_members,
                ) else {
                    continue;
                };
                heritage_fields.extend(parent_fields);
            }
            let own_fields = extract_from_members(&body.body, source, comments, state);
            append_unique_named_fields(
                &mut fields,
                &mut seen_names,
                T::order_interface_fields(own_fields, heritage_fields),
            );
            Some(fields)
        }
        LocalTypeDecl::Alias(aliased_type) => resolve_type_to_fields(
            aliased_type,
            registry,
            source,
            comments,
            visited,
            state,
            extract_from_members,
        ),
        LocalTypeDecl::Class => None,
    };
    visited.remove(name);
    result
}

/// Resolve emit fields from a TSType using the shared generic resolver.
fn resolve_type_to_emit_fields(
    ts_type: &TSType<'_>,
    registry: LocalTypeRegistryView<'_, '_>,
    source: &str,
    comments: &[Comment],
    visited: &mut FxHashSet<String>,
) -> Option<Vec<AnalyzedEmitField>> {
    let mut emit_state = ();
    resolve_type_to_fields(
        ts_type,
        registry,
        source,
        comments,
        visited,
        &mut emit_state,
        &extract_emit_fields_from_members_at,
    )
}

/// Resolve slot fields from a TSType using the shared generic resolver.
fn resolve_type_to_slot_fields(
    ts_type: &TSType<'_>,
    registry: LocalTypeRegistryView<'_, '_>,
    source: &str,
    comments: &[Comment],
    visited: &mut FxHashSet<String>,
) -> Option<Vec<AnalyzedSlotField>> {
    let mut state = ();
    resolve_type_to_fields(
        ts_type,
        registry,
        source,
        comments,
        visited,
        &mut state,
        &|members, source, comments, _state| {
            extract_slot_fields_from_members(members, source, comments)
        },
    )
}

/// Build an expanded type text like `"{ title: string; isbn: string }"` from prop fields.
fn build_expanded_type_text(fields: &[AnalyzedPropField]) -> String {
    let mut parts = Vec::new();
    for f in fields {
        let opt = if f.is_optional { "?" } else { "" };
        let ty = f.type_annotation.as_deref().unwrap_or("unknown");
        parts.push(format!("{}{}: {}", f.name, opt, ty));
    }
    format!("{{ {} }}", parts.join("; "))
}

/// Try to extract macros from an expression statement.
/// Called per-statement from the single-pass AST walk.
pub(crate) fn try_extract_macro_from_expr(
    expression: &Expression<'_>,
    macros: &mut Vec<AnalyzedMacro>,
    source: &str,
    comments: &[Comment],
    owner: TopLevelOwnerId,
    binding_index: Option<&crate::analysis::root_binding_index::RootBindingIndex>,
) {
    if let Some(m) = try_extract_macro(expression, None, source, comments, owner, binding_index) {
        if m.kind == AnalyzedMacroKind::WithDefaults {
            try_extract_inner_macro(expression, macros, source, comments, owner, binding_index);
        }
        macros.push(m);
    }
}

/// Try to extract macros from a variable declarator.
/// Called per-declaration from the single-pass AST walk.
pub(crate) fn try_extract_macro_from_var_decl(
    decl: &VariableDeclarator<'_>,
    macros: &mut Vec<AnalyzedMacro>,
    source: &str,
    comments: &[Comment],
    owner: TopLevelOwnerId,
    binding_index: Option<&crate::analysis::root_binding_index::RootBindingIndex>,
) {
    if let Some(ref init) = decl.init {
        let binding_name = if let BindingPattern::BindingIdentifier(id) = &decl.id {
            Some(id.name.to_string())
        } else {
            None
        };
        if let Some(mut m) =
            try_extract_macro(init, binding_name, source, comments, owner, binding_index)
        {
            if m.kind == AnalyzedMacroKind::WithDefaults {
                try_extract_inner_macro(init, macros, source, comments, owner, binding_index);
            }
            if m.kind == AnalyzedMacroKind::DefineProps {
                if let BindingPattern::ObjectPattern(pattern) = &decl.id {
                    append_destructure_defaults(pattern, source, &mut m);
                }
            }
            macros.push(m);
        }
    }
}

/// Record the reactive props destructure initializers of
/// `const { count = 1, label: text = 'x' } = defineProps(...)` as prop
/// defaults, keyed by the destructured PROP name (never the local alias).
///
/// Mirrors Vue's destructure contract: only a static identifier or string
/// key whose value is `local = default` with an identifier `local` declares a
/// default; the value carries the verbatim source text of the initializer,
/// exactly like `withDefaults()` defaults. Vue merges destructure defaults
/// over the declaration (`mergeDefaults(decl, defaults)`), so an initializer
/// replaces an authored runtime `default:` for the same key, which keeps a
/// single entry.
fn append_destructure_defaults(pattern: &ObjectPattern<'_>, source: &str, m: &mut AnalyzedMacro) {
    for prop in &pattern.properties {
        let BindingPattern::AssignmentPattern(assign) = &prop.value else {
            continue;
        };
        if !matches!(assign.left, BindingPattern::BindingIdentifier(_)) {
            continue;
        }
        let key = match &prop.key {
            PropertyKey::StaticIdentifier(id) => id.name.to_string(),
            PropertyKey::StringLiteral(lit) => lit.value.to_string(),
            _ => continue,
        };
        let entry = AnalyzedDefaultValue {
            key: key.clone(),
            value: default_value_source_text(&assign.right, source).unwrap_or_default(),
            span: verter_span::Span::new(assign.right.span().start, assign.right.span().end),
        };
        if let Some(existing) = m.default_values.iter_mut().find(|d| d.key == key) {
            *existing = entry;
        } else {
            m.default_values.push(entry);
        }
        if !m.default_keys.contains(&key) {
            m.default_keys.push(key);
        }
    }
}

/// For `withDefaults(defineProps<...>(), {...})`, extract the inner macro
/// (e.g. `defineProps`) from the first argument.
fn try_extract_inner_macro(
    expr: &Expression<'_>,
    macros: &mut Vec<AnalyzedMacro>,
    source: &str,
    comments: &[Comment],
    owner: TopLevelOwnerId,
    binding_index: Option<&crate::analysis::root_binding_index::RootBindingIndex>,
) {
    if let Some(call) = wrapped_call(expr) {
        if let Some(first_arg) = call.arguments.first() {
            if let Some(inner_expr) = first_arg.as_expression() {
                if let Some(m) =
                    try_extract_macro(inner_expr, None, source, comments, owner, binding_index)
                {
                    macros.push(m);
                }
            }
        }
    }
}

/// The synthesized closed shape of a locally-resolved type reference: an
/// object expansion is never a primitive, so it stays a shallow named
/// reference resolved on demand (the analyzer's local-file scope convention is
/// the empty producing canonical).
fn local_type_ref_shape(
    type_ref: &str,
    owner: TopLevelOwnerId,
) -> verter_type_expr::facts::ResolvedLocalShape {
    verter_type_expr::facts::ResolvedLocalShape::Ref(
        verter_type_expr::locators::SymbolBodyLocator {
            anchor: verter_type_expr::locators::AuthoredAnchor {
                canonical_id: verter_type_expr::OwnedStr::from(""),
                owner,
                symbol: verter_type_expr::OwnedStr::from(type_ref),
                space: verter_type_expr::locators::LocatorSymbolSpace::Type,
            },
        },
    )
}

/// The call `expr` is, seen through the parentheses and the type wrappers
/// around it. The parser recognizes a macro the same way, and the two number
/// the macros of a script together.
fn wrapped_call<'b, 'a>(expr: &'b Expression<'a>) -> Option<&'b CallExpression<'a>> {
    match expr.get_inner_expression() {
        Expression::CallExpression(call) => Some(call),
        _ => None,
    }
}

/// Try to extract a macro call from an expression.
fn try_extract_macro(
    expr: &Expression<'_>,
    binding_name: Option<String>,
    source: &str,
    comments: &[Comment],
    owner: TopLevelOwnerId,
    binding_index: Option<&crate::analysis::root_binding_index::RootBindingIndex>,
) -> Option<AnalyzedMacro> {
    match expr.get_inner_expression() {
        Expression::CallExpression(call) => {
            let callee_name = match &call.callee {
                Expression::Identifier(id) => Some(id.name.as_str()),
                _ => None,
            }?;

            let kind = classify_macro(callee_name)?;

            // In OXC 0.112, type parameters on call expressions are `.type_arguments`
            let (is_type_based, type_references, has_parsed_type_argument) =
                if let Some(ref type_args) = call.type_arguments {
                    if let Some(first) = type_args.params.first() {
                        // Capture the parent shell's authored POSITION once
                        // during shallow analysis: the scope pairing records
                        // presence; the payload locator is stamped at the
                        // macro's final index. The host-side closure demands
                        // the typed body through the shared dispatch.
                        let mut references = collect_type_references(first);
                        if kind == AnalyzedMacroKind::DefineModel {
                            if let Some(modifiers) = type_args.params.get(1) {
                                for name in collect_type_references(modifiers) {
                                    if !references.contains(&name) {
                                        references.push(name);
                                    }
                                }
                            }
                        }
                        (true, references, true)
                    } else {
                        (true, Vec::new(), false)
                    }
                } else {
                    (false, Vec::new(), false)
                };
            let parsed_type_argument = None;
            let parsed_type_argument_scope =
                has_parsed_type_argument.then(|| verter_type_expr::TypeExprScope::new(""));

            // Extract model name from defineModel('name') first string argument
            let model_name = if kind == AnalyzedMacroKind::DefineModel {
                call.arguments.first().and_then(|arg| {
                    if let Some(Expression::StringLiteral(lit)) = arg.as_expression() {
                        Some(lit.value.to_string())
                    } else {
                        None
                    }
                })
            } else {
                None
            };

            let options = if kind == AnalyzedMacroKind::DefineOptions {
                extract_define_options(call)
            } else {
                DefineOptionsFacts::default()
            };

            let prop_extraction = if kind == AnalyzedMacroKind::DefineProps {
                extract_prop_fields(call, source, comments, binding_index)
            } else if kind == AnalyzedMacroKind::DefineModel {
                PropFieldExtraction {
                    fully_enumerated: false,
                    fields: extract_define_model_type(call, source, &model_name, binding_index),
                    default_keys: Vec::new(),
                    default_values: Vec::new(),
                }
            } else {
                PropFieldExtraction {
                    fully_enumerated: false,
                    fields: Vec::new(),
                    default_keys: Vec::new(),
                    default_values: Vec::new(),
                }
            };
            let prop_fields = prop_extraction.fields;

            let (emit_fields, emits_fully_enumerated) = if kind == AnalyzedMacroKind::DefineEmits {
                extract_emit_fields(call, comments, source)
            } else {
                (Vec::new(), false)
            };

            let slot_fields = if kind == AnalyzedMacroKind::DefineSlots {
                extract_slot_fields(call, source, comments)
            } else {
                Vec::new()
            };

            let default_keys = if kind == AnalyzedMacroKind::WithDefaults {
                extract_with_defaults_keys(call)
            } else if kind == AnalyzedMacroKind::DefineProps {
                prop_extraction.default_keys
            } else if kind == AnalyzedMacroKind::DefineModel {
                extract_define_model_default_keys(call, &model_name)
            } else {
                Vec::new()
            };
            let default_values = if kind == AnalyzedMacroKind::WithDefaults {
                extract_with_defaults_values(call, source)
            } else if kind == AnalyzedMacroKind::DefineProps {
                prop_extraction.default_values
            } else if kind == AnalyzedMacroKind::DefineModel {
                extract_define_model_default_values(call, &model_name, source)
            } else {
                Vec::new()
            };

            let (expose_fields, runtime_members_fully_enumerated) =
                if kind == AnalyzedMacroKind::DefineExpose {
                    extract_expose_fields(call, comments, source, binding_index)
                } else {
                    (Vec::new(), false)
                };

            // Edit anchors: one shared derivation for every macro kind, minted
            // in place from the OXC nodes already in scope here. A pure `match`
            // — no traversal, no locator deref, no resolution.
            let edit_anchors = MacroEditAnchors {
                type_literal: type_argument_member_list_anchor(call),
                runtime_array: runtime_argument_array_anchor(call),
            };

            Some(AnalyzedMacro {
                kind,
                owner,
                is_type_based,
                type_references,
                binding_name,
                model_name,
                has_inherit_attrs_false: options.has_inherit_attrs_false,
                component_name: options.component_name,
                prop_fields,
                emit_fields,
                slot_fields,
                default_keys,
                expose_fields,
                runtime_members_fully_enumerated: match kind {
                    AnalyzedMacroKind::DefineProps
                    | AnalyzedMacroKind::DefineEmits
                    | AnalyzedMacroKind::DefineExpose
                        if !is_type_based && call.arguments.is_empty() =>
                    {
                        true
                    }
                    AnalyzedMacroKind::DefineProps => prop_extraction.fully_enumerated,
                    AnalyzedMacroKind::DefineEmits => emits_fully_enumerated,
                    AnalyzedMacroKind::DefineExpose => runtime_members_fully_enumerated,
                    AnalyzedMacroKind::DefineOptions => options.member_free,
                    _ => false,
                },
                default_values,
                resolved_local_types: Vec::new(),
                parsed_type_argument,
                parsed_type_argument_scope,
                edit_anchors,
                span: verter_span::Span::new(call.span.start, call.span.end),
            })
        }
        _ => None,
    }
}

fn extract_define_model_type(
    call: &CallExpression<'_>,
    source: &str,
    model_name: &Option<String>,
    binding_index: Option<&crate::analysis::root_binding_index::RootBindingIndex>,
) -> Vec<AnalyzedPropField> {
    let first = call
        .type_arguments
        .as_ref()
        .and_then(|args| args.params.first());
    let type_text = first.and_then(|ty| {
        source
            .get(ty.span().start as usize..ty.span().end as usize)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    });
    if first.is_some() && type_text.is_none() {
        return Vec::new();
    }
    let name = model_name.as_deref().unwrap_or("modelValue").to_string();
    let is_optional = !define_model_is_required(call);
    let modifiers_name = verter_macro_dto::model_modifiers_prop_name(&name);
    let value_span = first.map(|ty| ty.span()).unwrap_or(call.span);
    let modifiers_span = call
        .type_arguments
        .as_ref()
        .and_then(|args| args.params.get(1))
        .map(|ty| ty.span())
        .unwrap_or(call.span);
    // Both rows are indexed without lowering a type body. Field(0) replays
    // the authored value annotation when present; Field(1) derives Vue's
    // modifier record on demand from the retained call.
    vec![
        AnalyzedPropField {
            name,
            is_optional,
            span: verter_span::Span::new(value_span.start, value_span.end),
            type_annotation: type_text.map(str::to_owned),
            description: None,
            tags: Vec::new(),
            resolution_source: TypeResolutionSource::Rust,
            resolution_error: None,
            payload: None,
            type_expr_scope: first.map(|_| verter_type_expr::TypeExprScope::new("")),
            // `defineModel<T>()` declares the model prop name explicitly at the
            // macro site.
            declared_in_macro_type_arg: true,
            // A type argument is the model's type; the runtime `type` option
            // beside it only restates it.
            constructor_bindings: match (first, binding_index) {
                (None, Some(index)) => define_model_runtime_type(call, index),
                _ => Vec::new(),
            },
        },
        AnalyzedPropField {
            name: modifiers_name,
            is_optional: true,
            span: verter_span::Span::new(modifiers_span.start, modifiers_span.end),
            // The record wrapper is framework-derived, not authored type text.
            type_annotation: None,
            description: None,
            tags: Vec::new(),
            resolution_source: TypeResolutionSource::Rust,
            resolution_error: None,
            payload: None,
            type_expr_scope: Some(verter_type_expr::TypeExprScope::new("")),
            declared_in_macro_type_arg: false,
            constructor_bindings: Vec::new(),
        },
    ]
}

/// The single typed derivation of Vue's model modifiers prop. Consumers
/// replay this field through the shared retained-payload lowering route.
fn lower_model_modifiers_type(call: &CallExpression<'_>, source: &str) -> TypeExpr {
    use verter_type_expr::PrimitiveName;

    let explicit_keys = call
        .type_arguments
        .as_ref()
        .and_then(|args| args.params.get(1));
    if let Some(keys) = explicit_keys {
        TypeExpr::named_with_args(
            "Partial",
            vec![TypeExpr::named_with_args(
                "Record",
                vec![
                    verter_type_expr_oxc::lower_ts_type(keys, source),
                    TypeExpr::boolean_literal(true),
                ],
            )],
        )
    } else {
        TypeExpr::named_with_args(
            "Record",
            vec![
                TypeExpr::Primitive(PrimitiveName::String),
                TypeExpr::union(vec![
                    TypeExpr::boolean_literal(true),
                    TypeExpr::Primitive(PrimitiveName::Undefined),
                ]),
            ],
        )
    }
}

/// Check if a `defineModel()` call has a `default` key in its options object.
///
/// Handles:
/// - `defineModel<T>({ default: ... })` — options as first arg
/// - `defineModel<T>('name', { default: ... })` — options as second arg
///
/// Returns a vec containing the model name if `default` is present, empty otherwise.
fn extract_define_model_default_keys(
    call: &CallExpression<'_>,
    model_name: &Option<String>,
) -> Vec<String> {
    let name = model_name.as_deref().unwrap_or("modelValue").to_string();

    // Find the options object argument (skip string literal name argument)
    let options_obj = call.arguments.iter().find_map(|arg| {
        if let Argument::ObjectExpression(obj) = arg {
            Some(obj)
        } else {
            None
        }
    });

    let Some(obj) = options_obj else {
        return Vec::new();
    };

    // Check if the object has a "default" property
    let has_default = obj.properties.iter().any(|prop| {
        if let ObjectPropertyKind::ObjectProperty(p) = prop {
            matches!(&p.key, PropertyKey::StaticIdentifier(id) if id.name == "default")
        } else {
            false
        }
    });

    if has_default {
        vec![name]
    } else {
        Vec::new()
    }
}

/// Extract the authored `default` value from a `defineModel()` options object.
///
/// Handles:
/// - `defineModel<T>({ default: ... })` — options as first arg
/// - `defineModel<T>('name', { default: ... })` — options as second arg
///
/// Mirrors [`extract_define_model_default_keys`]: the value entry comes from
/// the same `default` property that marks the model as defaulted, keyed by
/// the model name, so a present default key always pairs with a present
/// default value entry. The value carries the verbatim source text of the
/// default expression, exactly like `withDefaults()` defaults.
fn extract_define_model_default_values(
    call: &CallExpression<'_>,
    model_name: &Option<String>,
    source: &str,
) -> Vec<AnalyzedDefaultValue> {
    let name = model_name.as_deref().unwrap_or("modelValue");

    // Find the options object argument (skip string literal name argument)
    let options_obj = call.arguments.iter().find_map(|arg| {
        if let Argument::ObjectExpression(obj) = arg {
            Some(obj)
        } else {
            None
        }
    });

    let Some(obj) = options_obj else {
        return Vec::new();
    };

    obj.properties
        .iter()
        .filter_map(|prop| {
            let ObjectPropertyKind::ObjectProperty(p) = prop else {
                return None;
            };
            if !matches!(&p.key, PropertyKey::StaticIdentifier(id) if id.name == "default") {
                return None;
            }
            let value = default_value_source_text(&p.value, source).unwrap_or_default();
            Some(AnalyzedDefaultValue {
                key: name.to_string(),
                value,
                span: verter_span::Span::new(p.value.span().start, p.value.span().end),
            })
        })
        .collect()
}

/// The options object of a `defineModel` call, after its optional name.
fn define_model_options<'c, 'a>(call: &'c CallExpression<'a>) -> Option<&'c ObjectExpression<'a>> {
    call.arguments.iter().find_map(|arg| match arg {
        Argument::ObjectExpression(obj) => Some(&**obj),
        _ => None,
    })
}

/// The constructors of `defineModel({ type: … })`, in authored order.
fn define_model_runtime_type(
    call: &CallExpression<'_>,
    binding_index: &crate::analysis::root_binding_index::RootBindingIndex,
) -> Vec<verter_type_expr::ConstructorBindingEntry> {
    let value = define_model_options(call).and_then(|options| {
        options.properties.iter().find_map(|prop| match prop {
            ObjectPropertyKind::ObjectProperty(p)
                if matches!(&p.key, PropertyKey::StaticIdentifier(id) if id.name == "type") =>
            {
                Some(&p.value)
            }
            _ => None,
        })
    });
    match value {
        Some(Expression::Identifier(id)) => {
            vec![resolve_runtime_constructor_identifier(id, binding_index).1]
        }
        Some(Expression::ArrayExpression(arr)) => {
            resolve_runtime_constructor_array(arr, binding_index)
        }
        _ => Vec::new(),
    }
}

fn define_model_is_required(call: &CallExpression<'_>) -> bool {
    let Some(obj) = define_model_options(call) else {
        return false;
    };

    obj.properties.iter().any(|prop| {
        let ObjectPropertyKind::ObjectProperty(p) = prop else {
            return false;
        };
        let is_required_key =
            matches!(&p.key, PropertyKey::StaticIdentifier(id) if id.name == "required");
        let is_true = matches!(
            &p.value,
            Expression::BooleanLiteral(lit) if lit.value
        );
        is_required_key && is_true
    })
}

/// Result of extracting prop fields from a `defineProps` call.
struct PropFieldExtraction {
    fully_enumerated: bool,
    fields: Vec<AnalyzedPropField>,
    default_keys: Vec<String>,
    default_values: Vec<AnalyzedDefaultValue>,
}

/// Extract individual prop field names and spans from a `defineProps` call.
///
/// Handles:
/// - Type-based: `defineProps<{ count: number, name: string }>()`
/// - Runtime object: `defineProps({ count: { type: Number }, name: String })`
/// - Runtime array: `defineProps(['count', 'name'])`
fn extract_prop_fields(
    call: &CallExpression<'_>,
    source: &str,
    comments: &[Comment],
    binding_index: Option<&crate::analysis::root_binding_index::RootBindingIndex>,
) -> PropFieldExtraction {
    // Type-based: extract from type parameters
    if let Some(ref type_args) = call.type_arguments {
        if let Some(first) = type_args.params.first() {
            return PropFieldExtraction {
                fully_enumerated: false,
                fields: extract_prop_fields_from_type(first, source, comments),
                default_keys: Vec::new(),
                default_values: Vec::new(),
            };
        }
    }

    // Runtime: extract from first argument
    if let Some(first_arg) = call.arguments.first() {
        if let Some(expr) = first_arg.as_expression() {
            let rt = extract_prop_fields_from_runtime(expr, source, comments, binding_index);
            return PropFieldExtraction {
                fully_enumerated: rt.fully_enumerated,
                fields: rt.fields,
                default_keys: rt.default_keys,
                default_values: rt.default_values,
            };
        }
    }

    PropFieldExtraction {
        fully_enumerated: false,
        fields: Vec::new(),
        default_keys: Vec::new(),
        default_values: Vec::new(),
    }
}

/// Extract prop fields from a TypeScript type parameter (e.g., `{ count: number }`).
fn extract_prop_fields_from_type(
    ts_type: &TSType<'_>,
    source: &str,
    comments: &[Comment],
) -> Vec<AnalyzedPropField> {
    match ts_type {
        // Inline `defineProps<{ count: number; ... }>()` — delegate to the
        // shared interface-body-like extractor so every prop carries the
        // typed `*_expr` form lowered via `lower_ts_type`. Members of an
        // inline literal at the macro type arg are declared by the author.
        TSType::TSTypeLiteral(literal) => {
            extract_fields_from_interface_body_like(&literal.members, source, comments, true)
        }
        TSType::TSTypeReference(_) => {
            // Interface reference — can't resolve inline, leave empty
            Vec::new()
        }
        TSType::TSIntersectionType(intersection) => {
            // Merge fields from all branches. Inline literal arms (`{ ... }`)
            // contribute author-declared members; reference arms return empty
            // here and are resolved later by `resolve_macro_type_references_with_owners`,
            // where their provenance is preserved based on whether the
            // referenced declaration is local-author-declared or external.
            intersection
                .types
                .iter()
                .flat_map(|t| extract_prop_fields_from_type(t, source, comments))
                .collect()
        }
        _ => Vec::new(),
    }
}

/// Result of extracting prop fields from a runtime defineProps argument.
struct RuntimePropExtraction {
    fully_enumerated: bool,
    fields: Vec<AnalyzedPropField>,
    default_keys: Vec<String>,
    default_values: Vec<AnalyzedDefaultValue>,
}

/// Whether a runtime prop's `as` assertion carries an authored payload TYPE
/// position. Presence-only — the payload position is stamped at the macro's
/// final index; the typed body is demanded through the shared dispatch on read.
///
/// Rules:
/// - `X as PropType<T>` → the `T` argument position
/// - `X as () => T` / `X as new () => T` → the return-type position
/// - Other assertions → no authored payload (caller falls back to
///   the identity-owned display mapping)
fn has_authored_prop_type_assertion(ts_as: &TSAsExpression<'_>) -> bool {
    match &ts_as.type_annotation {
        TSType::TSTypeReference(type_ref) => {
            if let TSTypeName::IdentifierReference(id) = &type_ref.type_name {
                id.name == "PropType"
                    && type_ref
                        .type_arguments
                        .as_ref()
                        .is_some_and(|args| !args.params.is_empty())
            } else {
                false
            }
        }
        TSType::TSFunctionType(_) | TSType::TSConstructorType(_) => true,
        _ => false,
    }
}

/// Resolve one runtime-constructor-position identifier against the shared
/// owner-aware binding index: the gate (`Global`/`Local`/`Indeterminate`)
/// plus the identity-owned display-text mapping
/// ([`verter_type_expr::RuntimeConstructorIdentity::display_ts_type`]),
/// applied ONLY when the gate answers `Global` — a `Local`/`Indeterminate`
/// identifier is never folded to a runtime-constructor display string, so
/// its type resolves through the general authored-value-reference route
/// instead.
pub(crate) fn resolve_runtime_constructor_identifier(
    id: &IdentifierReference<'_>,
    binding_index: &crate::analysis::root_binding_index::RootBindingIndex,
) -> (Option<String>, verter_type_expr::ConstructorBindingEntry) {
    let entry = crate::analysis::root_binding_index::resolve_constructor_binding(binding_index, id);
    let display = matches!(
        entry.resolution,
        verter_type_expr::ConstructorBindingOutcome::Global
    )
    .then(|| entry.identity.display_ts_type())
    .flatten()
    .map(str::to_string);
    (display, entry)
}

/// Resolve a constructor-array position (`name: [String, Number]`), one
/// element per authored array entry. A `null` element is a LITERAL, never an
/// identifier — it cannot be locally shadowed, so it is never gated through
/// `binding_index` at all, and it always resolves `Global` with spelling
/// `"null"`. This is confirmed directly against `@vue/runtime-core`'s own
/// prop-validation source (`getType`/`assertType` in
/// `packages/runtime-core/src/componentProps.ts`): `getType(null)` returns
/// the string `"null"`, and `assertType` special-cases
/// `expectedType === "null"` as `valid = value === null` — i.e. `[String,
/// null]` means "this prop accepts a `String`-typed value OR the literal
/// value `null`", the ordinary nullable-constructor idiom. The fold below
/// ([`verter_type_expr::RuntimeConstructorIdentity::primitive`]) publishes it as
/// `PrimitiveName::Null` alongside any other `Global`-resolved spelling in
/// the same array.
pub(crate) fn resolve_runtime_constructor_array(
    arr: &ArrayExpression<'_>,
    binding_index: &crate::analysis::root_binding_index::RootBindingIndex,
) -> Vec<verter_type_expr::ConstructorBindingEntry> {
    // ONE entry per authored array element, in order — never a shrunk vec.
    // An element this gate cannot classify as an identifier or `null` (a
    // spread, a computed expression, an elision) fails closed as
    // `Indeterminate` rather than silently dropping out of the array: a
    // shrunk vec would let a partial array be published as if it were the
    // author's complete constructor list.
    arr.elements
        .iter()
        .map(|elem| match elem {
            ArrayExpressionElement::Identifier(id) => {
                crate::analysis::root_binding_index::resolve_constructor_binding(binding_index, id)
            }
            ArrayExpressionElement::NullLiteral(_) => verter_type_expr::ConstructorBindingEntry {
                identity: verter_type_expr::RuntimeConstructorIdentity::NullLiteral,
                resolution: verter_type_expr::ConstructorBindingOutcome::Global,
            },
            _ => verter_type_expr::ConstructorBindingEntry {
                identity: verter_type_expr::RuntimeConstructorIdentity::Unclassifiable,
                resolution: verter_type_expr::ConstructorBindingOutcome::Indeterminate,
            },
        })
        .collect()
}

/// Extract prop fields from a runtime argument (object or array).
///
/// For object form, detects both shorthand (`name: String`) and expanded
/// (`name: { type: String, default: 'Hello' }`) property definitions.
fn extract_prop_fields_from_runtime(
    expr: &Expression<'_>,
    source: &str,
    comments: &[Comment],
    binding_index: Option<&crate::analysis::root_binding_index::RootBindingIndex>,
) -> RuntimePropExtraction {
    match expr {
        Expression::ObjectExpression(obj) => {
            let mut fully_enumerated = true;
            let mut fields = Vec::new();
            let mut default_keys = Vec::new();
            let mut default_values = Vec::new();

            for prop in &obj.properties {
                let ObjectPropertyKind::ObjectProperty(p) = prop else {
                    fully_enumerated = false;
                    continue;
                };
                if p.computed {
                    fully_enumerated = false;
                    continue;
                }
                let key_name = match &p.key {
                    PropertyKey::StaticIdentifier(id) => id.name.to_string(),
                    PropertyKey::StringLiteral(lit) => lit.value.to_string(),
                    _ => {
                        fully_enumerated = false;
                        continue;
                    }
                };

                let mut type_annotation: Option<String> = None;
                // Whether an authored `PropType<T>`-style assertion exists (the
                // payload position is stamped at the macro's final index).
                let mut has_authored_prop_type = false;
                // Vue semantics: props are optional by default unless `required: true` is set.
                let mut is_optional = true;
                let mut constructor_bindings: Vec<verter_type_expr::ConstructorBindingEntry> =
                    Vec::new();

                // Check if value is a constructor (shorthand: `name: String`)
                if let (Some(index), Expression::Identifier(id)) = (binding_index, &p.value) {
                    let (display, entry) = resolve_runtime_constructor_identifier(id, index);
                    type_annotation = display;
                    constructor_bindings.push(entry);
                }

                // Shorthand constructor array: `name: [String, Number]`.
                if let (Some(index), Expression::ArrayExpression(arr)) = (binding_index, &p.value) {
                    constructor_bindings = resolve_runtime_constructor_array(arr, index);
                }

                // Check if value is an expanded object: `name: { type: String, default: 'Hello' }`
                if let Expression::ObjectExpression(val_obj) = &p.value {
                    for sub_prop in &val_obj.properties {
                        let ObjectPropertyKind::ObjectProperty(sp) = sub_prop else {
                            continue;
                        };
                        let sub_key = match &sp.key {
                            PropertyKey::StaticIdentifier(id) => id.name.as_str(),
                            _ => continue,
                        };
                        match sub_key {
                            "type" => {
                                // Try to extract an explicit type assertion first (`X as PropType<T>`,
                                // `X as () => T`, `X as new () => T`), then fall back to mapping the
                                // base constructor identifier via the typed identity, gated by
                                // the owner-aware binding index.
                                if let Expression::TSAsExpression(ts_as) = &sp.value {
                                    if has_authored_prop_type_assertion(ts_as) {
                                        // Display: slice the source span of the inner type-arg / return-type
                                        // so the wire payload still carries human-readable text.
                                        let display_span = match &ts_as.type_annotation {
                                            TSType::TSTypeReference(tr) => tr
                                                .type_arguments
                                                .as_ref()
                                                .and_then(|args| args.params.first())
                                                .map(|first| first.span()),
                                            TSType::TSFunctionType(ft) => {
                                                Some(ft.return_type.type_annotation.span())
                                            }
                                            TSType::TSConstructorType(ct) => {
                                                Some(ct.return_type.type_annotation.span())
                                            }
                                            _ => None,
                                        };
                                        type_annotation = display_span.and_then(|sp_| {
                                            let s = sp_.start as usize;
                                            let e = sp_.end as usize;
                                            (e <= source.len())
                                                .then(|| source[s..e].trim().to_string())
                                                .filter(|t| !t.is_empty())
                                        });
                                        has_authored_prop_type = true;
                                    } else if let (Some(index), Expression::Identifier(id)) =
                                        (binding_index, &ts_as.expression)
                                    {
                                        let (display, entry) =
                                            resolve_runtime_constructor_identifier(id, index);
                                        type_annotation = display;
                                        constructor_bindings = vec![entry];
                                    }
                                } else if let (Some(index), Expression::Identifier(id)) =
                                    (binding_index, &sp.value)
                                {
                                    let (display, entry) =
                                        resolve_runtime_constructor_identifier(id, index);
                                    type_annotation = display;
                                    constructor_bindings = vec![entry];
                                } else if let (Some(index), Expression::ArrayExpression(arr)) =
                                    (binding_index, &sp.value)
                                {
                                    constructor_bindings =
                                        resolve_runtime_constructor_array(arr, index);
                                }
                            }
                            "required" => {
                                // `required: true` makes the prop required (not optional).
                                if let Expression::BooleanLiteral(b) = &sp.value {
                                    is_optional = !b.value;
                                }
                            }
                            "default" => {
                                let val_text = default_value_source_text(&sp.value, source)
                                    .unwrap_or_default();
                                default_keys.push(key_name.clone());
                                default_values.push(AnalyzedDefaultValue {
                                    key: key_name.clone(),
                                    value: val_text,
                                    span: verter_span::Span::new(
                                        sp.value.span().start,
                                        sp.value.span().end,
                                    ),
                                });
                            }
                            _ => {}
                        }
                    }
                }

                let (description, tags) = extract_jsdoc_for(comments, p.key.span().start, source);

                let type_expr_scope =
                    has_authored_prop_type.then(|| verter_type_expr::TypeExprScope::new(""));
                fields.push(AnalyzedPropField {
                    name: key_name,
                    is_optional,
                    span: verter_span::Span::new(p.key.span().start, p.key.span().end),
                    type_annotation,
                    description,
                    tags,
                    resolution_source: TypeResolutionSource::Rust,
                    resolution_error: None,
                    payload: None,
                    type_expr_scope,
                    // Runtime object form — the author wrote this prop name
                    // directly as a key in `defineProps({ ... })`.
                    declared_in_macro_type_arg: true,
                    constructor_bindings,
                });
            }

            RuntimePropExtraction {
                fully_enumerated,
                fields,
                default_keys,
                default_values,
            }
        }
        Expression::ArrayExpression(arr) => {
            let mut fully_enumerated = true;
            let fields = arr
                .elements
                .iter()
                .filter_map(|elem| {
                    if let ArrayExpressionElement::StringLiteral(lit) = elem {
                        Some(AnalyzedPropField {
                            name: lit.value.to_string(),
                            // Array form has no type or required info — optional by Vue default.
                            is_optional: true,
                            span: verter_span::Span::new(lit.span.start, lit.span.end),
                            type_annotation: None,
                            description: None,
                            tags: Vec::new(),
                            resolution_source: TypeResolutionSource::Rust,
                            resolution_error: None,
                            payload: None,
                            type_expr_scope: None,
                            // Runtime array form — the author wrote the name
                            // directly as an array entry in `defineProps([...])`.
                            declared_in_macro_type_arg: true,
                            // Prop-NAME array form (`defineProps(['count'])`)
                            // — no runtime-constructor position at all.
                            constructor_bindings: Vec::new(),
                        })
                    } else {
                        fully_enumerated = false;
                        None
                    }
                })
                .collect();
            RuntimePropExtraction {
                fully_enumerated,
                fields,
                default_keys: Vec::new(),
                default_values: Vec::new(),
            }
        }
        _ => RuntimePropExtraction {
            fully_enumerated: false,
            fields: Vec::new(),
            default_keys: Vec::new(),
            default_values: Vec::new(),
        },
    }
}

/// Extract individual emit field names and spans from a `defineEmits` call.
///
/// Handles:
/// - Type-based property-signature: `defineEmits<{ custom: [payload: string]; click: [] }>()`
/// - Type-based call-signature: `defineEmits<{ (e: 'change', id: number): void }>()`
/// - Runtime array: `defineEmits(['custom', 'click'])`
/// - Runtime object: `defineEmits({ custom: null })`
fn extract_emit_fields(
    call: &CallExpression<'_>,
    comments: &[Comment],
    source: &str,
) -> (Vec<AnalyzedEmitField>, bool) {
    // Type-based: extract from type parameters
    if let Some(ref type_args) = call.type_arguments {
        if let Some(first) = type_args.params.first() {
            return (
                extract_emit_fields_from_type(first, comments, source),
                false,
            );
        }
    }

    // Runtime: extract from first argument
    if let Some(first_arg) = call.arguments.first() {
        if let Some(expr) = first_arg.as_expression() {
            return extract_emit_fields_from_runtime(expr);
        }
    }

    (Vec::new(), false)
}

/// Extract emit fields from a TypeScript type parameter.
///
/// Handles two TSTypeLiteral member shapes:
/// 1. `TSPropertySignature` — key name is the event name (e.g., `custom: [payload: string]`)
/// 2. `TSCallSignatureDeclaration` — first param's string literal type is the event name
fn extract_emit_fields_from_type(
    ts_type: &TSType<'_>,
    comments: &[Comment],
    source: &str,
) -> Vec<AnalyzedEmitField> {
    extract_emit_fields_from_type_at(ts_type, comments, source)
}

fn extract_emit_fields_from_type_at(
    ts_type: &TSType<'_>,
    comments: &[Comment],
    source: &str,
) -> Vec<AnalyzedEmitField> {
    match ts_type {
        TSType::TSTypeLiteral(literal) => {
            extract_emit_fields_from_members_at(&literal.members, source, comments, &mut ())
        }
        TSType::TSTypeReference(_) => Vec::new(),
        TSType::TSIntersectionType(intersection) => {
            let mut fields = Vec::new();
            for ty in &intersection.types {
                fields.extend(extract_emit_fields_from_type_at(ty, comments, source));
            }
            fields
        }
        _ => Vec::new(),
    }
}

/// Extract emit fields from TSSignature members (shared between TSTypeLiteral and interface bodies).
fn extract_emit_fields_from_members_at(
    members: &[TSSignature<'_>],
    source: &str,
    comments: &[Comment],
    _state: &mut (),
) -> Vec<AnalyzedEmitField> {
    members
        .iter()
        .filter_map(|member| match member {
            // Property signature: `custom: [payload: string]`
            TSSignature::TSPropertySignature(prop) => {
                let key_name = match &prop.key {
                    PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
                    PropertyKey::StringLiteral(lit) => Some(lit.value.to_string()),
                    _ => None,
                };
                let (payload_type, has_authored_payload) = match prop.type_annotation.as_ref() {
                    Some(ta) => {
                        let start = ta.type_annotation.span().start as usize;
                        let end = ta.type_annotation.span().end as usize;
                        let display = if end <= source.len() {
                            let text = source[start..end].trim();
                            (!text.is_empty()).then(|| text.to_string())
                        } else {
                            None
                        };
                        (display, true)
                    }
                    None => (None, false),
                };
                let payload_expr_scope =
                    has_authored_payload.then(|| verter_type_expr::TypeExprScope::new(""));
                let (description, tags) = extract_jsdoc_for(comments, prop.span().start, source);
                key_name.map(|name| AnalyzedEmitField {
                    name,
                    span: verter_span::Span::new(prop.key.span().start, prop.key.span().end),
                    call_signature_span: None,
                    payload_type,
                    description,
                    tags,
                    payload: None,
                    payload_expr_scope,
                })
            }
            // Call signature: `(e: 'change', id: number): void`
            TSSignature::TSCallSignatureDeclaration(call_sig) => {
                let first_param = call_sig.params.items.first()?;
                let type_ann = first_param.type_annotation.as_ref()?;
                if let TSType::TSLiteralType(lit) = &type_ann.type_annotation {
                    if let TSLiteral::StringLiteral(s) = &lit.literal {
                        // Display: `[id: number]` formed from the source slices of the
                        // remaining params.
                        let extra_params_text: Vec<String> = call_sig
                            .params
                            .items
                            .iter()
                            .skip(1)
                            .map(|p| {
                                let start = p.span().start as usize;
                                let end = p.span().end as usize;
                                if end <= source.len() {
                                    source[start..end].to_string()
                                } else {
                                    "unknown".to_string()
                                }
                            })
                            .collect();
                        let payload_type = Some(format!("[{}]", extra_params_text.join(", ")));
                        // The call-signature payload tuple is an authored
                        // structure at this emit position: the scope pairing
                        // records presence, the payload locator is stamped at
                        // the macro's final index, and the tuple materializes
                        // through the shared dispatch on demand.
                        let payload_expr_scope = Some(verter_type_expr::TypeExprScope::new(""));
                        let (description, tags) =
                            extract_jsdoc_for(comments, call_sig.span().start, source);
                        return Some(AnalyzedEmitField {
                            name: s.value.to_string(),
                            span: verter_span::Span::new(s.span.start, s.span.end),
                            call_signature_span: Some(verter_span::Span::new(
                                call_sig.span().start,
                                call_sig.span().end,
                            )),
                            payload_type,
                            description,
                            tags,
                            payload: None,
                            payload_expr_scope,
                        });
                    }
                }
                None
            }
            _ => None,
        })
        .collect()
}

/// Extract emit fields from a runtime argument (object keys or array string elements).
fn extract_emit_fields_from_runtime(expr: &Expression<'_>) -> (Vec<AnalyzedEmitField>, bool) {
    let mut fully_enumerated = true;
    let fields = match expr {
        Expression::ObjectExpression(obj) => obj
            .properties
            .iter()
            .filter_map(|prop| {
                if let ObjectPropertyKind::ObjectProperty(p) = prop {
                    if p.computed {
                        fully_enumerated = false;
                        return None;
                    }
                    let key_name = match &p.key {
                        PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
                        PropertyKey::StringLiteral(lit) => Some(lit.value.to_string()),
                        _ => {
                            fully_enumerated = false;
                            None
                        }
                    };
                    key_name.map(|name| AnalyzedEmitField {
                        name,
                        span: verter_span::Span::new(p.key.span().start, p.key.span().end),
                        call_signature_span: None,
                        payload_type: None,
                        description: None,
                        tags: Vec::new(),
                        payload: None,
                        payload_expr_scope: None,
                    })
                } else {
                    fully_enumerated = false;
                    None
                }
            })
            .collect(),
        Expression::ArrayExpression(arr) => arr
            .elements
            .iter()
            .filter_map(|elem| {
                if let ArrayExpressionElement::StringLiteral(lit) = elem {
                    Some(AnalyzedEmitField {
                        name: lit.value.to_string(),
                        span: verter_span::Span::new(lit.span.start, lit.span.end),
                        call_signature_span: None,
                        payload_type: None,
                        description: None,
                        tags: Vec::new(),
                        payload: None,
                        payload_expr_scope: None,
                    })
                } else {
                    fully_enumerated = false;
                    None
                }
            })
            .collect(),
        _ => {
            fully_enumerated = false;
            Vec::new()
        }
    };
    (fields, fully_enumerated)
}

/// Extract object property key names from the second argument of `withDefaults()`.
///
/// `withDefaults(defineProps<{...}>(), { foo: 'bar', baz: 42 })` → `["foo", "baz"]`
fn extract_with_defaults_keys(call: &CallExpression<'_>) -> Vec<String> {
    let Some(second_arg) = call.arguments.get(1) else {
        return Vec::new();
    };
    let Some(Expression::ObjectExpression(obj)) = second_arg.as_expression() else {
        return Vec::new();
    };
    obj.properties
        .iter()
        .filter_map(|prop| {
            if let ObjectPropertyKind::ObjectProperty(p) = prop {
                match &p.key {
                    PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
                    PropertyKey::StringLiteral(lit) => Some(lit.value.to_string()),
                    _ => None,
                }
            } else {
                None
            }
        })
        .collect()
}

/// Extract default value key-value pairs from `withDefaults(defineProps<T>(), { key: value })`.
fn extract_with_defaults_values(
    call: &CallExpression<'_>,
    source: &str,
) -> Vec<AnalyzedDefaultValue> {
    let Some(second_arg) = call.arguments.get(1) else {
        return Vec::new();
    };
    let Some(Expression::ObjectExpression(obj)) = second_arg.as_expression() else {
        return Vec::new();
    };
    obj.properties
        .iter()
        .filter_map(|prop| {
            if let ObjectPropertyKind::ObjectProperty(p) = prop {
                let key = match &p.key {
                    PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
                    PropertyKey::StringLiteral(lit) => Some(lit.value.to_string()),
                    _ => None,
                }?;
                let value = default_value_source_text(&p.value, source).unwrap_or_default();
                Some(AnalyzedDefaultValue {
                    key,
                    value,
                    span: verter_span::Span::new(p.value.span().start, p.value.span().end),
                })
            } else {
                None
            }
        })
        .collect()
}

/// Extract the verbatim source text of a default-value expression.
///
/// Every expression kind — including string literals — yields the exact
/// source slice (`default: 'vertical'` publishes `'vertical'`, quotes
/// included), so display layers never re-infer quoting from the surrounding
/// type. Shared by the script-setup macro analyzer and the Options-API
/// analyzer; returns `None` when the span is out of range.
pub(crate) fn default_value_source_text(expr: &Expression<'_>, source: &str) -> Option<String> {
    let span = expr.span();
    source
        .get(span.start as usize..span.end as usize)
        .map(str::to_string)
}

/// Extract exposed field names and their leading JSDoc from
/// `defineExpose({ foo, bar })`.
///
/// Only parses object literal arguments. Identifier args (e.g., `defineExpose(myObj)`)
/// return empty without an enumeration certificate. An absent argument is
/// positively empty. Each field's
/// leading `/** ... */` block is captured at the field key span, exactly like
/// runtime prop fields.
fn extract_expose_fields(
    call: &CallExpression<'_>,
    comments: &[Comment],
    source: &str,
    binding_index: Option<&crate::analysis::root_binding_index::RootBindingIndex>,
) -> (Vec<AnalyzedExposeField>, bool) {
    let Some(first_arg) = call.arguments.first() else {
        return (Vec::new(), true);
    };
    let Some(Expression::ObjectExpression(obj)) = first_arg.as_expression() else {
        return (Vec::new(), false);
    };
    let mut fully_enumerated = true;
    let fields = obj
        .properties
        .iter()
        .filter_map(|prop| {
            if let ObjectPropertyKind::ObjectProperty(p) = prop {
                if p.computed {
                    fully_enumerated = false;
                    return None;
                }
                let key_name = match &p.key {
                    PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
                    PropertyKey::StringLiteral(lit) => Some(lit.value.to_string()),
                    _ => {
                        fully_enumerated = false;
                        None
                    }
                };
                let (description, tags) = extract_jsdoc_for(comments, p.key.span().start, source);
                // Structural: read the OXC value node directly, never slice
                // source text or pattern-match a name. Shorthand (`{ foo }`)
                // and explicit-identifier (`{ myVal: val }`) members both
                // carry an `Expression::Identifier` value node in OXC — a
                // method (`p.method`) or any other expression shape yields
                // `None`, the honest "nothing structurally recoverable" case.
                // A captured identifier is then resolved at
                // `OwnerNaturalScope`: only a `Local` outcome stores a
                // `DeclBindingKey`. `Global` and `Indeterminate` store
                // `None` — they are not local declarations, and a
                // name-only fallback would first-name-join an unrelated
                // same-spelling `.bindings` row.
                let referenced_binding = if p.method {
                    None
                } else {
                    match (binding_index, &p.value) {
                        (Some(index), Expression::Identifier(ident)) => {
                            use crate::analysis::root_binding_index::{
                                BindingResolution, StartScope,
                            };
                            match index.resolve_value_identifier(
                                verter_span::Span::new(ident.span.start, ident.span.end),
                                StartScope::OwnerNaturalScope,
                            ) {
                                BindingResolution::Local(key) => Some(key),
                                BindingResolution::Global | BindingResolution::Indeterminate => {
                                    None
                                }
                            }
                        }
                        _ => None,
                    }
                };
                key_name.map(|name| AnalyzedExposeField {
                    name,
                    span: Some(verter_span::Span::new(p.key.span().start, p.key.span().end)),
                    payload: None,
                    type_expr_scope: None,
                    referenced_binding,
                    description,
                    tags,
                })
            } else {
                fully_enumerated = false;
                None
            }
        })
        .collect();
    (fields, fully_enumerated)
}

/// Extract individual slot field names, required status, bindings, and spans from a `defineSlots` call.
///
/// Handles:
/// - Type-based: `defineSlots<{ default(props: { item: string }): any; header?(props: {}): any }>()`
/// - Empty / no type params → empty vec
fn extract_slot_fields(
    call: &CallExpression<'_>,
    source: &str,
    comments: &[Comment],
) -> Vec<AnalyzedSlotField> {
    if let Some(ref type_args) = call.type_arguments {
        if let Some(first) = type_args.params.first() {
            return extract_slot_fields_from_type(first, source, comments);
        }
    }
    Vec::new()
}

/// Extract slot fields from a TypeScript type parameter.
///
/// Handles:
/// - `TSPropertySignature`: `default: (props: { row: MyItem }) => any`
/// - `TSMethodSignature`: `default(props: { item: string }): any`
/// - `TSIntersectionType`: merges fields from all branches
fn extract_slot_fields_from_type(
    ts_type: &TSType<'_>,
    source: &str,
    comments: &[Comment],
) -> Vec<AnalyzedSlotField> {
    match ts_type {
        TSType::TSTypeLiteral(literal) => {
            extract_slot_fields_from_members(&literal.members, source, comments)
        }
        TSType::TSTypeReference(_) => Vec::new(),
        TSType::TSIntersectionType(intersection) => intersection
            .types
            .iter()
            .flat_map(|t| extract_slot_fields_from_type(t, source, comments))
            .collect(),
        _ => Vec::new(),
    }
}

/// Extract slot fields from TSSignature members (shared between TSTypeLiteral and interface bodies).
fn extract_slot_fields_from_members(
    members: &[TSSignature<'_>],
    source: &str,
    comments: &[Comment],
) -> Vec<AnalyzedSlotField> {
    members
        .iter()
        .filter_map(|member| match member {
            TSSignature::TSPropertySignature(prop) => {
                let key_name = match &prop.key {
                    PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
                    PropertyKey::StringLiteral(lit) => Some(lit.value.to_string()),
                    _ => None,
                };
                let (bindings, props_anchor) = prop
                    .type_annotation
                    .as_ref()
                    .map(|ta| extract_slot_bindings_from_fn_type(&ta.type_annotation, source))
                    .unwrap_or((
                        Vec::new(),
                        MacroAnchor::Unsupported(MacroAnchorUnsupported::NoMemberList),
                    ));
                let (return_type, has_authored_return) = prop
                    .type_annotation
                    .as_ref()
                    .map(|ta| extract_slot_return_from_fn(&ta.type_annotation, source))
                    .unwrap_or((None, false));
                let return_expr_scope =
                    has_authored_return.then(|| verter_type_expr::TypeExprScope::new(""));
                let (description, tags) = extract_jsdoc_for(comments, prop.span().start, source);
                key_name.map(|name| AnalyzedSlotField {
                    name,
                    is_required: !prop.optional,
                    span: verter_span::Span::new(prop.key.span().start, prop.key.span().end),
                    bindings,
                    props_anchor,
                    return_type,
                    description,
                    tags,
                    payload: None,
                    return_expr_scope,
                })
            }
            TSSignature::TSMethodSignature(method) => {
                let key_name = match &method.key {
                    PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
                    PropertyKey::StringLiteral(lit) => Some(lit.value.to_string()),
                    _ => None,
                };
                let (bindings, props_anchor) =
                    extract_slot_bindings_from_params(&method.params, source);
                let (return_type, has_authored_return) = match method.return_type.as_ref() {
                    Some(rt) => {
                        let start = rt.type_annotation.span().start as usize;
                        let end = rt.type_annotation.span().end as usize;
                        let display = if end <= source.len() {
                            let text = source[start..end].trim();
                            (!text.is_empty()).then(|| text.to_string())
                        } else {
                            None
                        };
                        (display, true)
                    }
                    None => (None, false),
                };
                let return_expr_scope =
                    has_authored_return.then(|| verter_type_expr::TypeExprScope::new(""));
                let (description, tags) = extract_jsdoc_for(comments, method.span().start, source);
                key_name.map(|name| AnalyzedSlotField {
                    name,
                    is_required: !method.optional,
                    span: verter_span::Span::new(method.key.span().start, method.key.span().end),
                    bindings,
                    props_anchor,
                    return_type,
                    description,
                    tags,
                    payload: None,
                    return_expr_scope,
                })
            }
            _ => None,
        })
        .collect()
}

/// Extract the display text of a `TSFunctionType`'s return type plus whether
/// an authored return position exists. Returns `(None, false)` for
/// non-function-type inputs. The return payload position is stamped at the
/// macro's final index; the typed body is demanded through the shared
/// dispatch on read.
///
/// Handles: `(props: { row: MyItem }) => VNode[]` → (`"VNode[]"`, true).
fn extract_slot_return_from_fn(ts_type: &TSType<'_>, source: &str) -> (Option<String>, bool) {
    if let TSType::TSFunctionType(fn_type) = ts_type {
        let start = fn_type.return_type.type_annotation.span().start as usize;
        let end = fn_type.return_type.type_annotation.span().end as usize;
        let display = if end <= source.len() {
            let text = source[start..end].trim();
            (!text.is_empty()).then(|| text.to_string())
        } else {
            None
        };
        return (display, true);
    }
    (None, false)
}

/// Extract binding types from a `TSFunctionType` annotation on a property signature.
///
/// Handles: `default: (props: { row: MyItem }) => any`
fn extract_slot_bindings_from_fn_type(
    ts_type: &TSType<'_>,
    source: &str,
) -> (Vec<AnalyzedSlotFieldBinding>, MacroAnchor) {
    if let TSType::TSFunctionType(fn_type) = ts_type {
        extract_slot_bindings_from_params(&fn_type.params, source)
    } else {
        (
            Vec::new(),
            MacroAnchor::Unsupported(MacroAnchorUnsupported::NoMemberList),
        )
    }
}

/// Extract slot binding names and types from a function's first parameter type
/// annotation, plus that parameter's props-object member-list anchor.
///
/// Given `(props: { item: string, index: number })`, extracts:
/// `[{name: "item", type_annotation: Some("string")}, {name: "index", type_annotation: Some("number")}]`
fn extract_slot_bindings_from_params(
    params: &FormalParameters<'_>,
    source: &str,
) -> (Vec<AnalyzedSlotFieldBinding>, MacroAnchor) {
    let no_member_list = MacroAnchor::Unsupported(MacroAnchorUnsupported::NoMemberList);
    let Some(first_param) = params.items.first() else {
        return (Vec::new(), no_member_list);
    };
    let Some(ref ta) = first_param.type_annotation else {
        return (Vec::new(), no_member_list);
    };
    let anchor = object_member_list_anchor(&ta.type_annotation);
    let bindings = extract_slot_bindings_from_type_literal(&ta.type_annotation, source);
    if !bindings.is_empty() {
        return (bindings, anchor);
    }
    // Fall back to recovering bindings from a `Pick<Object, Keys>` AST shape.
    // That surface has no appendable member list, so the anchor stays the
    // typed `NoMemberList` this helper already computed.
    (
        extract_slot_bindings_from_pick_ast(&ta.type_annotation, source),
        anchor,
    )
}

/// Mint a member-list anchor from a live OXC node whose span ENDS with the
/// list's single closing delimiter (`}` for an object type / object literal,
/// `]` for an array literal).
fn closing_delimiter_anchor(span: oxc_span::Span, is_empty: bool) -> MacroAnchor {
    if span.end <= span.start {
        return MacroAnchor::Unsupported(MacroAnchorUnsupported::NoMemberList);
    }
    MacroAnchor::Available(MemberListAnchor::new(
        MemberListAnchorMint::grant(),
        span.end - 1,
        is_empty,
    ))
}

/// The appendable member-list anchor of an object TYPE at this position.
///
/// Every other shape — a `Pick<Object, Keys>` reference, a mapped type, a
/// union — carries no single appendable member list and is an honest typed
/// miss, never a guessed offset.
fn object_member_list_anchor(ts_type: &TSType<'_>) -> MacroAnchor {
    match ts_type {
        TSType::TSTypeLiteral(literal) => {
            closing_delimiter_anchor(literal.span, literal.members.is_empty())
        }
        _ => MacroAnchor::Unsupported(MacroAnchorUnsupported::NoMemberList),
    }
}

/// The macro call's TYPE-ARGUMENT member-list anchor.
///
/// One shared derivation for every macro kind — `defineProps`, `defineEmits`,
/// `defineSlots` alike. A pure `match` on the OXC node already in scope at the
/// single `AnalyzedMacro` construction site: no traversal, no resolution.
fn type_argument_member_list_anchor(call: &CallExpression<'_>) -> MacroAnchor {
    let Some(ref type_args) = call.type_arguments else {
        return MacroAnchor::Unsupported(MacroAnchorUnsupported::NotTypeBased);
    };
    let Some(first) = type_args.params.first() else {
        return MacroAnchor::Unsupported(MacroAnchorUnsupported::NoTypeArgument);
    };
    match first {
        TSType::TSTypeLiteral(literal) => {
            closing_delimiter_anchor(literal.span, literal.members.is_empty())
        }
        // The member list lives in another declaration, not at this position.
        TSType::TSTypeReference(_) => {
            MacroAnchor::Unsupported(MacroAnchorUnsupported::NamedTypeArgument)
        }
        // A merged member list has no single closing delimiter.
        TSType::TSIntersectionType(_) => {
            MacroAnchor::Unsupported(MacroAnchorUnsupported::IntersectionTypeArgument)
        }
        _ => MacroAnchor::Unsupported(MacroAnchorUnsupported::NoMemberList),
    }
}

/// The macro call's runtime ARRAY-argument element-list anchor
/// (`defineEmits(['a'])`).
///
/// A runtime OBJECT argument (`defineEmits({ a: null })`) has no array element
/// list: appending an array entry there would emit invalid code, so it is an
/// honest typed miss.
fn runtime_argument_array_anchor(call: &CallExpression<'_>) -> MacroAnchor {
    let no_member_list = MacroAnchor::Unsupported(MacroAnchorUnsupported::NoMemberList);
    if call.type_arguments.is_some() {
        return no_member_list;
    }
    match call.arguments.first().and_then(|arg| arg.as_expression()) {
        Some(Expression::ArrayExpression(arr)) => {
            closing_delimiter_anchor(arr.span, arr.elements.is_empty())
        }
        _ => no_member_list,
    }
}

/// Extract binding names and types from a `TSTypeLiteral` (object type).
fn extract_slot_bindings_from_type_literal(
    ts_type: &TSType<'_>,
    source: &str,
) -> Vec<AnalyzedSlotFieldBinding> {
    let TSType::TSTypeLiteral(literal) = ts_type else {
        return Vec::new();
    };
    literal
        .members
        .iter()
        .filter_map(|member| {
            if let TSSignature::TSPropertySignature(prop) = member {
                let key_name = match &prop.key {
                    PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
                    PropertyKey::StringLiteral(lit) => Some(lit.value.to_string()),
                    _ => None,
                };
                let type_annotation = match prop.type_annotation.as_ref() {
                    Some(ta) => {
                        let start = ta.type_annotation.span().start as usize;
                        let end = ta.type_annotation.span().end as usize;
                        if end <= source.len() {
                            let text = source[start..end].trim();
                            (!text.is_empty()).then(|| text.to_string())
                        } else {
                            None
                        }
                    }
                    None => None,
                };
                // A nested (slot, binding) position is not addressable by the
                // flat field-position vocabulary — the typed binding channel
                // is host-raised; the binding carries display text only.
                key_name.map(|name| AnalyzedSlotFieldBinding {
                    name,
                    type_annotation,
                    span: verter_span::Span::new(prop.key.span().start, prop.key.span().end),
                    payload: None,
                    binding_expr_scope: None,
                })
            } else {
                None
            }
        })
        .collect()
}

/// Recover slot bindings from an AST `Pick<Object, Keys>` type reference.
///
/// Walks the OXC `TSType` directly for the key inventory. A nested
/// (slot, binding) position is not addressable by the flat field-position
/// payload vocabulary, so each emitted binding carries DISPLAY TEXT only
/// (`type_annotation = "Object[Key]"`, sliced from the authored spans) with
/// `payload: None` — no stored typed shape; the typed binding channel is
/// host-raised on demand. For each key in the keys union (or a single key
/// reference):
/// - String-literal keys (`"name"`) emit one binding named after the literal.
/// - Userland alias keys (`type BindingKey = "name" | "value"`) emit ONE
///   binding named after the alias. Alias resolution is NOT analyzer scope —
///   enumerating the literal-union members happens downstream through the
///   host-raised typed binding channel.
///
/// Other shapes (non-Pick references, missing arguments, non-literal/non-ref keys)
/// return an empty vec.
fn extract_slot_bindings_from_pick_ast(
    ts_type: &TSType<'_>,
    source: &str,
) -> Vec<AnalyzedSlotFieldBinding> {
    let TSType::TSTypeReference(type_ref) = ts_type else {
        return Vec::new();
    };
    // Match `Pick<...>` by AST shape.
    let is_pick = matches!(
        &type_ref.type_name,
        TSTypeName::IdentifierReference(id) if id.name == "Pick"
    );
    if !is_pick {
        return Vec::new();
    }
    let Some(type_args) = type_ref.type_arguments.as_ref() else {
        return Vec::new();
    };
    if type_args.params.len() != 2 {
        return Vec::new();
    }
    let object_ts = &type_args.params[0];
    let keys_ts = &type_args.params[1];

    // Collect each key as either a literal-string key, or a userland alias Ref.
    let mut bindings = Vec::new();

    let push_for_key = |key_ts: &TSType<'_>, bindings: &mut Vec<AnalyzedSlotFieldBinding>| {
        match key_ts {
            // Literal string-key: `"name"`
            TSType::TSLiteralType(lit) => {
                if let TSLiteral::StringLiteral(s) = &lit.literal {
                    let key_name = s.value.to_string();
                    let key_text = {
                        let span = lit.span();
                        let st = span.start as usize;
                        let en = span.end as usize;
                        if en <= source.len() {
                            source[st..en].trim().to_string()
                        } else {
                            format!("\"{key_name}\"")
                        }
                    };
                    let object_text = {
                        let span = object_ts.span();
                        let st = span.start as usize;
                        let en = span.end as usize;
                        if en <= source.len() {
                            source[st..en].trim().to_string()
                        } else {
                            String::new()
                        }
                    };
                    let display =
                        (!object_text.is_empty()).then(|| format!("{object_text}[{key_text}]"));
                    // A nested (slot, binding) position is not addressable by
                    // the flat field-position vocabulary — the typed binding
                    // channel is host-raised; display text only.
                    bindings.push(AnalyzedSlotFieldBinding {
                        name: key_name,
                        type_annotation: display,
                        span: verter_span::Span::default(),
                        payload: None,
                        binding_expr_scope: None,
                    });
                }
            }
            // Userland alias: `type BindingKey = "name" | "value"` referenced
            // by name. The analyzer emits one display-text binding named after
            // the alias; resolving the alias to its literal-union body happens
            // downstream through the host-raised typed binding channel.
            TSType::TSTypeReference(key_ref) => {
                let alias_name = match &key_ref.type_name {
                    TSTypeName::IdentifierReference(id) => Some(id.name.to_string()),
                    _ => None,
                };
                if let Some(alias_name) = alias_name {
                    let key_text = {
                        let span = key_ts.span();
                        let st = span.start as usize;
                        let en = span.end as usize;
                        if en <= source.len() {
                            source[st..en].trim().to_string()
                        } else {
                            alias_name.clone()
                        }
                    };
                    let object_text = {
                        let span = object_ts.span();
                        let st = span.start as usize;
                        let en = span.end as usize;
                        if en <= source.len() {
                            source[st..en].trim().to_string()
                        } else {
                            String::new()
                        }
                    };
                    let display =
                        (!object_text.is_empty()).then(|| format!("{object_text}[{key_text}]"));
                    // A nested (slot, binding) position is not addressable by
                    // the flat field-position vocabulary — the typed binding
                    // channel is host-raised; display text only.
                    bindings.push(AnalyzedSlotFieldBinding {
                        // Bare alias reference: at analyzer scope we cannot
                        // enumerate the underlying literal-union members, and
                        // no typed shape is stored — a downstream consumer
                        // demands the typed surface through the host-raised
                        // binding channel and emits a per-binding entry for
                        // each resolved literal. The alias name stands in as
                        // the binding identifier; the consumer overrides it
                        // downstream.
                        name: alias_name,
                        type_annotation: display,
                        span: verter_span::Span::default(),
                        payload: None,
                        binding_expr_scope: None,
                    });
                }
            }
            _ => {}
        }
    };

    match keys_ts {
        // `Pick<X, "a" | "b">` — union of literal keys.
        TSType::TSUnionType(union) => {
            for arm in &union.types {
                push_for_key(arm, &mut bindings);
            }
        }
        // `Pick<X, "a">` or `Pick<X, BindingKey>` — single literal/ref key.
        single => push_for_key(single, &mut bindings),
    }

    bindings
}

/// Options that add no props, emits, exposed members or slots.
const MEMBER_FREE_DEFINE_OPTIONS_KEYS: &[&str] = &["name", "inheritAttrs"];

#[derive(Default)]
struct DefineOptionsFacts {
    has_inherit_attrs_false: bool,
    component_name: Option<AnalyzedOptionsField>,
    member_free: bool,
}

/// Extract the name and inheritance flag, and certify member-free options, in
/// one traversal.
fn extract_define_options(call: &CallExpression<'_>) -> DefineOptionsFacts {
    let mut has_inherit_attrs_false = None;
    let mut component_name = None;
    let mut member_free = true;
    for (index, arg) in call.arguments.iter().enumerate() {
        let Some(Expression::ObjectExpression(obj)) = arg.as_expression() else {
            member_free = false;
            continue;
        };
        for prop in &obj.properties {
            let ObjectPropertyKind::ObjectProperty(p) = prop else {
                member_free = false;
                continue;
            };
            let key = match &p.key {
                PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
                PropertyKey::StringLiteral(lit) => Some(lit.value.as_str()),
                _ => None,
            };
            member_free &= !p.computed
                && key.is_some_and(|key| MEMBER_FREE_DEFINE_OPTIONS_KEYS.contains(&key));
            if index == 0 && key == Some("inheritAttrs") && has_inherit_attrs_false.is_none() {
                if let Expression::BooleanLiteral(b) = &p.value {
                    has_inherit_attrs_false = Some(!b.value);
                }
            }
            if index == 0 && key == Some("name") && component_name.is_none() {
                component_name = crate::analysis::options::extract_string_as_field(&p.value);
            }
        }
    }
    DefineOptionsFacts {
        has_inherit_attrs_false: has_inherit_attrs_false.unwrap_or(false),
        component_name,
        member_free,
    }
}

// ── JSDoc extraction helpers ─────────────────────────────────────────

/// Find a leading JSDoc comment for a declaration at the given byte offset.
///
/// OXC's `Comment.attached_to` is the byte offset of the token the comment precedes.
/// Extract JSDoc description and tags for a given AST node position.
pub(crate) fn extract_jsdoc_for(
    comments: &[Comment],
    target_start: u32,
    source: &str,
) -> (Option<String>, Vec<JsdocTag>) {
    crate::analysis::jsdoc::extract_jsdoc_for_comments(comments, target_start, source)
}

#[cfg(test)]
#[path = "macros_tests.rs"]
mod macros_tests;
