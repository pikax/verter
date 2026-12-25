//! Vue public constructor and instance contract.
//!
//! A Vue SFC's default export is constructor-shaped: consumers write
//! `InstanceType<typeof Comp>`, `ref<InstanceType<typeof Comp> | null>`,
//! `Comp<number>` and `new Comp({ test: 0 })`, and every one of those must
//! keep working without casts, factory wrappers or permissive overloads. This
//! module derives that public contract from the authored script blocks by
//! syntax and provenance only; TypeScript stays the type-answer owner and
//! checks the rendered declaration.
//!
//! Three products:
//!
//! - [`VuePublicConstructorContract`] — the authored generic binder
//!   (constraints, defaults and `const` modifiers), the props / events /
//!   models / slots / exposed / static-options surface, each kept as the
//!   authored type text, plus the one rendered public declaration.
//! - [`PublicInstanceProjection`] — the members `InstanceType<typeof Comp>`
//!   publishes (`$props`, `$emit`, `$slots` and exposed members over Vue's
//!   `ComponentPublicInstance` base) and the setup bindings that stay private.
//! - [`ConstructorCompatibilityReceipt`] — what the rendered constructor
//!   guarantees: exactly one generic construct signature, no call signature,
//!   the props-parameter optionality, and which surfaces the binder reaches.
//!
//! Rendering rules, and why:
//!
//! - One construct signature carries the authored binder, `const` included,
//!   so an explicit `Comp<boolean>` that violates a constraint is a real
//!   diagnostic rather than a fallback overload match, and `new Comp({...})`
//!   infers the binder from the props argument.
//! - Props and instance surfaces are type aliases over the same binder
//!   (without `const`, which aliases cannot carry), so the arguments a use
//!   selects stay observable in every public member.
//! - The props parameter is required exactly when an authored prop or model
//!   is required at the constructor: a `withDefaults` default makes its prop
//!   omissible, every same-name interface declaration contributes, and a
//!   `required` flag is read through `as const` / `satisfies` / parentheses.
//!   When the syntax cannot decide (a props type named from another module,
//!   a non-literal `required`), the parameter is the conditional rest tuple
//!   so TypeScript decides — never a blanket optional parameter.
//! - `withDefaults` makes a prop omissible only through a statically named
//!   default key. Defaults whose key set is open (a spread, a computed key,
//!   a non-literal argument) are merged at runtime and leave every authored
//!   `required` in place, as Vue's compiled props do.
//! - Runtime values Vue hoists out of setup (runtime props / emits options,
//!   a model options value or `required` the syntax cannot read) are
//!   rendered as module-scope constants; one that names a binder parameter
//!   is rendered as a function over the binder and read through an
//!   instantiation expression, so the selected arguments reach it. A setup
//!   literal constant a hoisted value references is rendered ahead of it,
//!   because Vue hoists that declaration to module scope too; beside a
//!   normal script it is rendered all the same, so the value never reads as
//!   an unbound name.
//! - Exposed members come from the expose provider ([`EXPOSE_PROVIDER`]),
//!   rendered in the same declaration as the one generic function over the
//!   setup statements that returns the `defineExpose` argument, instantiated
//!   with the binder, so TypeScript types the exposed members from the
//!   authored bindings, private setup bindings never reach the instance and
//!   generic-dependent exposed members stay specialized.
//! - Authored `any` and framework-legal open domains (runtime prop names,
//!   an untyped `defineModel()`, a component without declared events) keep
//!   Vue's own typing; nothing else is widened.
//!
//! A carrier without `<script setup>` keeps its authored constructor. A plain
//! Options object receives the shared `defineComponent` adaptation before its
//! instance is read; a carrier with no default receives an empty constructor.

#[cfg(test)]
use std::cell::Cell;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    ArrayExpressionElement, ArrowFunctionExpression, BindingPattern, CallExpression, Class,
    Declaration, ExportDefaultDeclarationKind, Expression, Function, IdentifierReference,
    ObjectExpression, ObjectPropertyKind, Program, PropertyKey, Statement, TSSignature, TSType,
    TSTypeName, VariableDeclarationKind,
};
use oxc_ast_visit::{walk, Visit};
use oxc_semantic::SemanticBuilder;
use oxc_span::GetSpan;
use oxc_syntax::scope::ScopeFlags;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::{FxHashMap, FxHashSet};
use verter_macro_dto::{model_modifiers_prop_name, model_modifiers_record, TscSpliceText};
use verter_parser::oxc_parse::Parser;
use verter_span::SourceByteOffset;

use super::checking_module::{delete, LayoutOp};
use super::generated_text::{construct, GeneratedText, Mark};
use super::generic_interop::ForeignComponentContractAdapter;
use super::script_setup::{
    binder_product_from, grammar_of, macro_positions, project_script_pair, range, value_bindings,
    vue_runtime_macro_imports, MacroContext, ScriptBlockInput, SetupProjectionRefusal, SourceRange,
};
use crate::ide::constructs::{ConstructKind, StandsFor};
use crate::ide::template::emit::{EmitOp, EmitText};
use crate::tsc::script::render_model_modifiers_member;
use crate::utils::oxc::vue::{
    parse_generic, parse_script, DefaultExportType, ImportSpecifierKind, ScriptItem, ScriptMode,
};
use verter_parser::utils::oxc::script::export_parts::NamedExportParts;

/// The shared Options wrapping decision, read from the existing script facts.
/// Both public surfaces use this decision; neither reclassifies exports.
pub(crate) struct OptionsApiWrap {
    pub object_span: Option<crate::common::Span>,
    pub default_export_start: Option<usize>,
    pub needs_import: bool,
}

pub(crate) fn options_api_wrap(program: &Program<'_>, content: &str) -> OptionsApiWrap {
    let parsed = parse_script(program, ScriptMode::Options, 0, content, &[]);
    let object_span = parsed.items.iter().find_map(|item| {
        if let ScriptItem::DefaultExport(default) = item {
            if default.export_type == DefaultExportType::Object {
                return default.object_span;
            }
        }
        None
    });
    let default_export_start = parsed.items.iter().find_map(|item| {
        if let ScriptItem::DefaultExport(default) = item {
            return Some(default.span.start as usize);
        }
        None
    });
    let needs_import = object_span.is_some()
        && !parsed.items.iter().any(|item| {
            if let ScriptItem::Import(import) = item {
                import.source == "vue"
                    && import.bindings.iter().any(|binding| {
                        binding.name == "defineComponent"
                            && binding.import_kind == Some(ImportSpecifierKind::Named)
                    })
            } else {
                false
            }
        });
    OptionsApiWrap {
        object_span,
        default_export_start,
        needs_import,
    }
}

/// Module binding that retains the authored Options constructor's full type.
const OPTIONS_COMPONENT: &str = "__VerterOptionsComponent";
const AUTHORED_DEFAULT: &str = "__VerterAuthoredDefault";
const OPTIONS_CONSTRUCTOR: &str = "__VerterOptionsConstructor";
const DEFINE_COMPONENT: &str = "__VerterDefineComponent";

#[derive(Debug, Clone, PartialEq, Eq)]
struct NormalDefaultProjection {
    prefix: SourceRange,
    additional_prefixes: Vec<SourceRange>,
    anonymous_name_sites: Vec<u32>,
    object: Option<SourceRange>,
    end: u32,
    named_declaration: Option<String>,
    pending_overload: bool,
    specifier: Option<DefaultSpecifierProjection>,
}

impl NormalDefaultProjection {
    /// The authored default export: its statement, or the name an export list
    /// gives it.
    fn range(&self) -> SourceRange {
        match &self.specifier {
            None => SourceRange {
                start: self.prefix.start,
                end: self.end,
            },
            Some(DefaultSpecifierProjection::Local { value }) => value.0,
            Some(DefaultSpecifierProjection::Reexport { imported, .. }) => imported.0,
            Some(DefaultSpecifierProjection::Namespace { .. }) => self.prefix,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DefaultSpecifierProjection {
    Local {
        value: (SourceRange, String),
    },
    Reexport {
        statement_start: u32,
        imported: (SourceRange, String),
        source: (SourceRange, String),
    },
    Namespace {
        statement_start: u32,
        source: (SourceRange, String),
    },
}

/// Name of the rendered public component value (the default export).
pub const PUBLIC_COMPONENT: &str = "__VerterPublicComponent";
/// Name of the rendered props alias.
pub const PUBLIC_PROPS: &str = "__VerterPublicProps";
/// Name of the rendered instance alias.
pub const PUBLIC_INSTANCE: &str = "__VerterPublicInstance";
/// The props the template context reads when the public props read the
/// setup scope's return: the declared props alone.
pub const TEMPLATE_PROPS: &str = "__VerterTemplateProps";
/// The instance the template context reads when the public props read the
/// setup scope's return: the public instance without that return.
pub const TEMPLATE_INSTANCE: &str = "__VerterTemplateInstance";
/// The setup scope function whose return a component root's surface and the
/// exposed members are read from.
const SETUP_SCOPE_PROVIDER: &str = "__VerterSetupScope";
/// The expose provider: a function over the authored binder whose body is
/// the setup statements and which returns the `defineExpose` argument.
/// Rendered in the public declaration whenever setup exposes members.
pub const EXPOSE_PROVIDER: &str = "__VerterExpose";
/// Hoisted runtime props options (Vue hoists `defineProps({...})` out of
/// setup, so it may only reference module scope).
pub const RUNTIME_PROPS: &str = "__VerterRuntimeProps";
/// Hoisted runtime emits options.
pub const RUNTIME_EMITS: &str = "__VerterRuntimeEmits";
/// Prefix of a hoisted non-literal `defineModel` `required` value; the model
/// ordinal follows.
pub const MODEL_REQUIRED: &str = "__VerterModelRequired";
/// Prefix of a hoisted `defineModel` options value whose `required` the
/// syntax cannot read (options that are not an object literal, or a spread
/// that may set `required`); the model ordinal follows.
pub const MODEL_OPTIONS: &str = "__VerterModelOptions";
/// Props with defaulted keys made omissible for the external argument.
pub const PROPS_WITH_DEFAULTS: &str = "__VerterPropsWithDefaults";

/// The declarations behind `__VerterTypeEmitsToOptions`: Vue's own conversion of
/// a type argument (call signatures or named tuples) into emits options, the
/// one `defineComponent` applies to `__typeEmits`. Vue 3.5 declares that
/// conversion without exporting it, so the declaration carries its own copy
/// and hands the result only to exported Vue types (`EmitFn`, `EmitsToProps`).
/// It names no global utility type: the declaration shares its module scope
/// with the authored types it captures, which may declare `Parameters`,
/// `Pick` or `Exclude` themselves.
pub(crate) const TYPE_EMITS_DECLARATIONS: &str = concat!(
    "type __VerterTypeEmitsToOptions<T> = { [K in keyof T & string]: T[K] extends [...args: infer A] ? (...args: A) => any : () => any } & (T extends (...args: any[]) => any ? __VerterTypeEmitsFns<__VerterTypeEmitsParameters<__VerterTypeEmitsOverloads<T>>> : {});\n",
    "type __VerterTypeEmitsFns<T extends any[]> = { [K in T[0]]: K extends string ? (string extends K ? never : (...args: T extends [e: infer E, ...args: infer P] ? K extends E ? P : never : never) => any) : never };\n",
    "type __VerterTypeEmitsParameters<F> = F extends (...args: infer P) => any ? P : never;\n",
    "type __VerterTypeEmitsOverloadStep<T, Seen = unknown> = T extends (...args: infer A) => infer R ? Seen extends T ? never : __VerterTypeEmitsOverloadStep<Seen & T, Seen & ((...args: A) => R) & { [K in keyof T]: T[K] }> | ((...args: A) => R) : never;\n",
    "type __VerterTypeEmitsOverloads<T> = __VerterTypeEmitsWithout<__VerterTypeEmitsOverloadStep<(() => never) & T>, T extends () => never ? never : () => never>;\n",
    "type __VerterTypeEmitsWithout<U, E> = U extends E ? never : U;\n",
);

/// Where the public constructor comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConstructorSource {
    /// `<script setup>`: the constructor is generated from this contract.
    ScriptSetup,
    /// No setup block: retain the authored default after shared Options wrapping.
    AuthoredDefault,
}

/// One authored `generic` parameter, in authored order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicBinderParam {
    /// Parameter name.
    pub name: String,
    /// The whole parameter, in the `generic` attribute value.
    pub span: SourceRange,
    /// Authored `const` modifier.
    pub is_const: bool,
    /// Constraint text.
    pub constraint: Option<String>,
    /// Default text.
    pub default: Option<String>,
}

/// Whether callers must pass the props argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropsRequirement {
    /// At least one authored prop or model is required.
    Required,
    /// Every authored prop and model is optional.
    Optional,
    /// The syntax cannot decide; TypeScript decides via a conditional rest.
    Undetermined,
}

impl PropsRequirement {
    fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Required, _) | (_, Self::Required) => Self::Required,
            (Self::Undetermined, _) | (_, Self::Undetermined) => Self::Undetermined,
            _ => Self::Optional,
        }
    }
}

/// How a macro declared its public type.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DeclaredSurface {
    /// Not declared.
    None,
    /// `define*<T>()`: the authored type argument.
    TypeArgument {
        /// Type argument range in the carrier.
        expression: SourceRange,
        /// Authored text.
        text: String,
    },
    /// `define*(['a', 'b'])`: runtime names.
    RuntimeNames {
        /// Names in authored order.
        names: Vec<String>,
        /// The range of each name in the carrier.
        ranges: Vec<SourceRange>,
    },
    /// `define*({ ... })` or another runtime value.
    RuntimeOptions {
        /// Argument range in the carrier.
        expression: SourceRange,
        /// Authored text.
        text: String,
    },
}

/// One `defineModel` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicModel {
    /// Model name (`modelValue` when unnamed).
    pub name: String,
    /// Authored value type text; `None` is Vue's open `any`.
    pub value_type: Option<String>,
    /// Range of the authored value type in the carrier.
    pub value_type_range: Option<SourceRange>,
    /// The type of Vue's modifiers prop, over the authored modifier key
    /// type when one is supplied.
    pub modifiers_type: TscSpliceText,
    /// `required` option: `Required` for a literal `true` (also through
    /// `as const` / `satisfies` / parentheses, on the value or the options
    /// object), `Optional` when absent or literally false, `Undetermined`
    /// when TypeScript decides from the hoisted value's or options' type.
    pub required: PropsRequirement,
    /// Call range in the carrier.
    pub call: SourceRange,
}

impl PublicModel {
    /// The member `name: type` of the model, optional when `optional`.
    fn write_member(&self, optional: bool, out: &mut GeneratedText) {
        out.restate(&quote(&self.name), self.call);
        out.push_str(if optional { "?: " } else { ": " });
        self.write_value_type(out);
    }

    fn write_value_type(&self, out: &mut GeneratedText) {
        match (&self.value_type, self.value_type_range) {
            (Some(text), Some(source)) => out.restate(text, source),
            (Some(text), None) => out.push_str(text),
            (None, _) => out.push_str("any"),
        }
    }
}

/// The `withDefaults` defaults of a type-declared `defineProps`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropsDefaults {
    /// Defaults argument range in the carrier.
    pub expression: SourceRange,
    /// Statically named default keys, which become omissible; `None` when a
    /// spread, a computed key or a non-literal argument leaves the key set
    /// open, so Vue merges the defaults at runtime and every authored
    /// `required` prop stays required.
    pub keys: Option<Vec<String>>,
}

/// A runtime value Vue hoists out of setup, rendered at module scope.
#[derive(Debug, Clone, PartialEq, Eq)]
struct HoistedValue {
    name: String,
    text: String,
    /// The authored parts of `text`.
    authored: Vec<Mark>,
    /// The macro the value is an argument of.
    stands_for: StandsFor,
    /// Names a binder parameter: rendered as a function over the binder.
    generic: bool,
}

/// Where the macros that declare one surface each are called, in the carrier.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct MacroCalls {
    props: Option<SourceRange>,
    emits: Option<SourceRange>,
    slots: Option<SourceRange>,
}

/// A setup constant with a literal value.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LiteralConst {
    /// The declared name, in the carrier.
    name: SourceRange,
    /// The declaration.
    text: String,
}

/// The carrier ranges a marked declaration names beside the macros' own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ComponentRanges {
    /// The whole component.
    pub(crate) component: SourceRange,
    /// Where the `generic` attribute value starts.
    pub(crate) generic: u32,
}

/// One exposed member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExposedMember {
    /// Member name.
    pub name: String,
    /// Key range in the carrier.
    pub span: SourceRange,
}

/// The `defineExpose` surface.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExposeSurface {
    /// `defineExpose` call range; `None` keeps the instance closed.
    pub call: Option<SourceRange>,
    /// Statically named members.
    pub members: Vec<ExposedMember>,
    /// A spread, computed key or non-literal argument: the provider's type
    /// decides the member set.
    pub open: bool,
}

/// Literal static options (`defineOptions` or the normal default export).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StaticOptions {
    /// Literal `name`.
    pub name: Option<String>,
    /// Literal `inheritAttrs`.
    pub inherit_attrs: Option<bool>,
}

/// A public surface the construct signature publishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PublicSurface {
    /// `$props` and the constructor argument.
    Props,
    /// `$emit` and the listener props.
    Events,
    /// Model props, listeners and events.
    Models,
    /// `$slots`.
    Slots,
    /// Exposed members.
    Expose,
}

impl PublicSurface {
    /// What a declaration of this surface stands for when `call` declares it.
    fn construct(self, call: SourceRange) -> StandsFor {
        let kind = match self {
            Self::Props => ConstructKind::Props,
            Self::Events => ConstructKind::Emits,
            Self::Models => ConstructKind::Model,
            Self::Slots => ConstructKind::Slots,
            Self::Expose => ConstructKind::Exposed,
        };
        construct(kind, call)
    }
}

/// Origin of one public instance member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstanceMemberOrigin {
    /// A Vue public-instance member the contract types (`$props`, `$emit`,
    /// `$slots`).
    Framework,
    /// A `defineExpose` member.
    Exposed,
}

/// One member `InstanceType<typeof Comp>` publishes beyond Vue's base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicInstanceMember {
    /// Member name.
    pub name: String,
    /// Where it comes from.
    pub origin: InstanceMemberOrigin,
}

/// The public instance: Vue's `ComponentPublicInstance` base with the typed
/// `$props` / `$emit` / `$slots` and the exposed members; nothing else.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PublicInstanceProjection {
    /// Typed members, framework members first.
    pub members: Vec<PublicInstanceMember>,
    /// Setup bindings that stay off the instance, in source order.
    pub private_bindings: Vec<String>,
}

impl PublicInstanceProjection {
    /// Whether `name` is published on the instance.
    #[must_use]
    pub fn publishes(&self, name: &str) -> bool {
        self.members.iter().any(|member| member.name == name)
    }
}

/// What the rendered constructor guarantees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConstructorCompatibilityReceipt {
    /// Construct signatures on the rendered default export.
    pub construct_signatures: usize,
    /// Call signatures on the rendered default export.
    pub call_signatures: usize,
    /// Props-parameter optionality.
    pub props_parameter: PropsRequirement,
    /// Binder parameter names the construct signature declares.
    pub binder_params: Vec<String>,
    /// Surfaces whose authored type references a binder parameter.
    pub binder_dependent_surfaces: Vec<PublicSurface>,
    /// Surfaces typed by a framework-legal open domain rather than an
    /// authored type.
    pub open_domains: Vec<PublicSurface>,
}

/// The source-backed public constructor contract of one carrier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VuePublicConstructorContract {
    /// Constructor origin.
    pub source: ConstructorSource,
    /// Authored binder.
    pub binder: Vec<PublicBinderParam>,
    /// Props declaration.
    pub props: DeclaredSurface,
    /// `withDefaults` defaults of the props declaration.
    pub props_defaults: Option<PropsDefaults>,
    /// Events declaration.
    pub emits: DeclaredSurface,
    /// Models, in source order.
    pub models: Vec<PublicModel>,
    /// `defineSlots` type text.
    pub slots: Option<String>,
    /// Range of the `defineSlots` type in the carrier.
    slots_range: Option<SourceRange>,
    /// The `defineProps`, `defineEmits` and `defineSlots` calls.
    calls: MacroCalls,
    /// Exposed surface.
    pub expose: ExposeSurface,
    /// Static options.
    pub options: StaticOptions,
    /// Props-parameter optionality.
    pub props_requirement: PropsRequirement,
    /// The public instance.
    pub instance: PublicInstanceProjection,
    binder_dependent: Vec<PublicSurface>,
    /// Setup literal-constant declarations a hoisted value references, in
    /// source order; rendered at module scope ahead of the hoisted values.
    hoisted_consts: Vec<LiteralConst>,
    hoisted: Vec<HoistedValue>,
    /// Setup statements (imports excluded, `export` modifiers dropped) in
    /// source order: the expose provider's body.
    setup_statements: Vec<String>,
    /// Setup awaits at top level, so the provider is `async`.
    setup_is_async: bool,
    /// The `defineExpose` argument text the provider returns.
    expose_argument: Option<String>,
    /// The authored `defineExpose` callee in the carrier.
    expose_callee: Option<SourceRange>,
    /// Adaptation of the normal script's default, with authored bytes retained.
    normal_default: Option<NormalDefaultProjection>,
    /// Runtime values from the normal script's existing scoping pass, sorted.
    normal_values: Vec<String>,
}

impl VuePublicConstructorContract {
    /// The compatibility receipt for the rendered constructor.
    #[must_use]
    pub fn receipt(&self) -> ConstructorCompatibilityReceipt {
        let mut open_domains = Vec::new();
        if matches!(self.props, DeclaredSurface::RuntimeNames { .. }) {
            open_domains.push(PublicSurface::Props);
        }
        if matches!(self.emits, DeclaredSurface::None) && self.models.is_empty() {
            open_domains.push(PublicSurface::Events);
        }
        if self.models.iter().any(|model| model.value_type.is_none()) {
            open_domains.push(PublicSurface::Models);
        }
        if self.slots.is_none() {
            open_domains.push(PublicSurface::Slots);
        }
        let generated =
            self.source == ConstructorSource::ScriptSetup || self.normal_default.is_none();
        ConstructorCompatibilityReceipt {
            construct_signatures: usize::from(generated),
            call_signatures: 0,
            props_parameter: self.props_requirement,
            binder_params: self.binder.iter().map(|p| p.name.clone()).collect(),
            binder_dependent_surfaces: self.binder_dependent.clone(),
            open_domains: if generated { open_domains } else { Vec::new() },
        }
    }

    /// The rendered public declaration: the hoisted runtime values, the
    /// expose provider, the props and instance aliases, the constructor
    /// value, and its default export. `None` when the authored default export
    /// is the constructor.
    #[must_use]
    pub fn declaration(&self) -> Option<String> {
        (self.source == ConstructorSource::ScriptSetup || self.normal_default.is_none()).then(
            || {
                self.render(
                    ExposeProvider::Rendered,
                    &PublicDeclarationExtras::default(),
                    ComponentRanges::default(),
                    GeneratedText::unmarked(),
                )
                .into_string()
            },
        )
    }

    /// The declared caller surface, shared with products that subtract consumed
    /// prop/event keys. It excludes every template-derived contribution.
    pub(crate) fn declared_props_type(&self) -> GeneratedText {
        let mut out = GeneratedText::marked();
        self.write_declared_props(&mut out);
        out
    }

    /// Write the declared caller surface. It stands in several declarations, so
    /// each macro's part says itself what it stands for.
    fn write_declared_props(&self, out: &mut GeneratedText) {
        out.push_str("import(\"vue\").PublicProps");
        if self.normal_default.is_some() && self.inherits_normal_props() {
            out.push_str(&format!(
                " & InstanceType<typeof {OPTIONS_CONSTRUCTOR}>[\"$props\"]"
            ));
        }
        let start = out.len();
        match &self.props {
            DeclaredSurface::None => {}
            DeclaredSurface::TypeArgument { expression, text } => {
                out.push_str(" & ");
                self.write_defaulted(text, *expression, out);
            }
            DeclaredSurface::RuntimeNames { names, ranges } => {
                out.push_str(" & { ");
                for (index, (name, source)) in names.iter().zip(ranges).enumerate() {
                    if index > 0 {
                        out.push_str("; ");
                    }
                    out.push_str("readonly ");
                    out.restate(&quote(name), *source);
                    out.push_str("?: any");
                }
                out.push_str(" }");
            }
            DeclaredSurface::RuntimeOptions { .. } => out.push_str(&format!(
                " & import(\"vue\").ExtractPublicPropTypes<{}>",
                self.hoisted_type(RUNTIME_PROPS)
            )),
        }
        if let Some(call) = self.calls.props {
            out.stands_for_since(start, PublicSurface::Props.construct(call));
        }
        if !self.models.is_empty() {
            self.write_model_props(out);
        }
        if let Some(options) = self.emit_options(out) {
            out.push_str(" & import(\"vue\").EmitsToProps<");
            out.push(&options);
            out.push_str(">");
        }
    }

    fn write_model_props(&self, out: &mut GeneratedText) {
        let mut members: Vec<GeneratedText> = Vec::new();
        let mut undetermined = Vec::new();
        for (ordinal, model) in self.models.iter().enumerate() {
            let stands_for = PublicSurface::Models.construct(model.call);
            let member = |optional: bool| {
                let mut member = out.like();
                model.write_member(optional, &mut member);
                member.stands_for_since(0, stands_for);
                member
            };
            match model.required {
                PropsRequirement::Required => members.push(member(false)),
                PropsRequirement::Optional => members.push(member(true)),
                // Vue's `required` is read from the hoisted value's or
                // options' type, exactly as the runtime props options are.
                PropsRequirement::Undetermined => {
                    let required = format!("{MODEL_REQUIRED}{ordinal}");
                    let (hoisted, test) = if self.hoisted.iter().any(|h| h.name == required) {
                        (required, "true")
                    } else {
                        (format!("{MODEL_OPTIONS}{ordinal}"), "{ required: true }")
                    };
                    let mut conditional = out.like();
                    conditional.push_str(&format!(
                        "({} extends {test} ? {{ ",
                        self.hoisted_type(&hoisted)
                    ));
                    conditional.push(&member(false));
                    conditional.push_str(" } : { ");
                    conditional.push(&member(true));
                    conditional.push_str(" })");
                    undetermined.push(conditional);
                }
            }
            let mut modifiers = out.like();
            modifiers.push_for(
                &render_model_modifiers_member(
                    &model_modifiers_prop_name(&model.name),
                    &model.modifiers_type,
                ),
                stands_for,
            );
            members.push(modifiers);
            let mut update = out.like();
            update.push_str(&quote(&format!("onUpdate:{}", model.name)));
            update.push_str("?: (value: ");
            model.write_value_type(&mut update);
            update.push_str(") => void");
            update.stands_for_since(0, stands_for);
            members.push(update);
        }
        out.push_str(" & { ");
        out.push_joined(&members, "; ");
        out.push_str(" }");
        for conditional in &undetermined {
            out.push_str(" & ");
            out.push(conditional);
        }
    }

    fn inherits_normal_props(&self) -> bool {
        matches!(self.props, DeclaredSurface::None) && self.models.is_empty()
    }

    /// Write the declaration after what `out` already holds.
    fn render(
        &self,
        provider: ExposeProvider<'_>,
        extras: &PublicDeclarationExtras,
        ranges: ComponentRanges,
        mut out: GeneratedText,
    ) -> GeneratedText {
        let inherits_props = self.inherits_normal_props();
        let binder_list = |site: BinderSite, out: &mut GeneratedText| {
            write_binder_list(&self.binder, site, ranges.generic, out);
        };
        let component = construct(ConstructKind::Component, ranges.component);
        // A surface no macro declares is the component's own.
        let declared = |surface: PublicSurface, call: Option<SourceRange>| {
            call.map_or(component, |call| surface.construct(call))
        };
        let props = declared(PublicSurface::Props, self.calls.props);
        let args = self.binder_args();
        for declaration in &self.hoisted_consts {
            out.push_for(
                &declaration.text,
                construct(ConstructKind::ScriptBinding, declaration.name),
            );
            out.push_str("\n");
        }
        for value in &self.hoisted {
            let start = out.len();
            out.push_str(&format!("const {} = ", value.name));
            if value.generic {
                binder_list(BinderSite::Arrow, &mut out);
                out.push_str("() => ");
            }
            out.push_str("(");
            out.push_authored(&value.text, &value.authored);
            out.push_str(");\n");
            out.stands_for_since(start, value.stands_for);
        }
        let start = out.len();
        let provider = match provider {
            ExposeProvider::Rendered => self
                .render_expose_provider(&mut out)
                .then_some(EXPOSE_PROVIDER),
            ExposeProvider::Named(name) => self.provides_exposed().then_some(name),
        };
        out.stands_for_since(start, declared(PublicSurface::Expose, self.expose.call));
        if self.defaults_apply() {
            // Key-remapped mapped types over `keyof P` keep each member's
            // authored modifiers; a defaulted key only gains `?`.
            out.push_for(
                &format!(
                    "type {PROPS_WITH_DEFAULTS}<P, K extends PropertyKey> = {{ [Q in keyof P as Q extends K ? never : Q]: P[Q] }} & {{ [Q in keyof P as Q extends K ? Q : never]?: P[Q] }};\n"
                ),
                StandsFor::Helper,
            );
        }
        if matches!(self.emits, DeclaredSurface::TypeArgument { .. }) {
            out.push_for(TYPE_EMITS_DECLARATIONS, StandsFor::Helper);
        }

        let start = out.len();
        out.push_str(&format!("type {PUBLIC_PROPS}"));
        binder_list(BinderSite::Alias, &mut out);
        out.push_str(" = ");
        self.write_declared_props(&mut out);
        if let Some(intersection) = &extras.props_intersection {
            // What falls through to the root is the component's own.
            let start = out.len();
            out.push_str(" & (");
            out.push(intersection);
            out.push_str(")");
            out.stands_for_since(start, component);
        }
        out.push_str(";\n");
        out.stands_for_since(start, props);

        let emit = self.emit_type(&out);
        let slots = self.slots_type(&out);
        let attrs_key = if extras.attrs_type.is_some() {
            " | \"$attrs\""
        } else {
            ""
        };
        let exposed_reads_setup = provider == Some(SETUP_SCOPE_PROVIDER);
        let exposed = provider.map(|provider| {
            let returned = format!("ReturnType<typeof {provider}{args}>");
            let returned = if self.setup_is_async {
                format!("Awaited<{returned}>")
            } else {
                returned
            };
            // Only a setup scope that returns component root arms needs them
            // filtered out of its exposed surface.
            let returned = if provider == SETUP_SCOPE_PROVIDER && extras.reads_setup_return {
                format!("Exclude<{returned}, {{ readonly __verterRootArm: unknown }}>")
            } else {
                returned
            };
            format!("import(\"vue\").ShallowUnwrapRef<{returned}>")
        });
        let emits_macro = declared(PublicSurface::Events, self.calls.emits);
        let slots_macro = declared(PublicSurface::Slots, self.calls.slots);
        let write_instance = |alias: &str, exposed: Option<&String>, out: &mut GeneratedText| {
            out.push_str(&format!(
                "Omit<import(\"vue\").ComponentPublicInstance, \"$props\" | \"$emit\" | \"$slots\"{attrs_key}> & {{\n  "
            ));
            out.push_for(&format!("readonly $props: {alias}{args};"), props);
            out.push_str("\n  ");
            let start = out.len();
            out.push_str("$emit: ");
            out.push(&emit);
            out.push_str(";");
            out.stands_for_since(start, emits_macro);
            out.push_str("\n  ");
            let start = out.len();
            out.push_str("readonly $slots: ");
            out.push(&slots);
            out.push_str(";");
            out.stands_for_since(start, slots_macro);
            out.push_str("\n");
            if let Some(attrs) = &extras.attrs_type {
                out.push_str("  readonly $attrs: ");
                out.push(attrs);
                out.push_str(";\n");
            }
            out.push_str("}");
            if self.normal_default.is_some() {
                let mut omitted = format!("\"$props\" | \"$emit\" | \"$slots\"{attrs_key}");
                if !inherits_props {
                    omitted.push_str(&format!(
                        " | keyof InstanceType<typeof {OPTIONS_CONSTRUCTOR}>[\"$props\"]"
                    ));
                }
                if let Some(exposed) = exposed {
                    omitted.push_str(&format!(" | keyof {exposed}"));
                }
                out.push_str(&format!(
                    " & Omit<InstanceType<typeof {OPTIONS_CONSTRUCTOR}>, {omitted}>"
                ));
            }
            if let Some(exposed) = exposed {
                out.push_str(&format!(" & {exposed}"));
            }
        };
        let start = out.len();
        out.push_str(&format!("type {PUBLIC_INSTANCE}"));
        binder_list(BinderSite::Alias, &mut out);
        out.push_str(" = ");
        write_instance(PUBLIC_PROPS, exposed.as_ref(), &mut out);
        out.push_str(";\n");
        out.stands_for_since(start, component);
        if extras.reads_setup_return {
            // The setup scope's return is inferred from the template context,
            // so that context reads neither the return's bridge nor the
            // surface the setup scope exposes.
            let exposed = exposed.as_ref().filter(|_| !exposed_reads_setup);
            let start = out.len();
            out.push_str(&format!("type {TEMPLATE_PROPS}"));
            binder_list(BinderSite::Alias, &mut out);
            out.push_str(" = ");
            self.write_declared_props(&mut out);
            out.push_str(";\n");
            out.stands_for_since(start, props);
            let start = out.len();
            out.push_str(&format!("type {TEMPLATE_INSTANCE}"));
            binder_list(BinderSite::Alias, &mut out);
            out.push_str(" = ");
            write_instance(TEMPLATE_PROPS, exposed, &mut out);
            out.push_str(";\n");
            out.stands_for_since(start, component);
        }

        let parameter = match self.props_requirement {
            PropsRequirement::Required => format!("props: {PUBLIC_PROPS}{args}"),
            PropsRequirement::Optional => format!("props?: {PUBLIC_PROPS}{args}"),
            PropsRequirement::Undetermined => format!(
                "...args: {{}} extends {PUBLIC_PROPS}{args} ? [props?: {PUBLIC_PROPS}{args}] : [props: {PUBLIC_PROPS}{args}]"
            ),
        };
        let start = out.len();
        out.push_str(&format!("declare const {PUBLIC_COMPONENT}: {{\n  new "));
        binder_list(BinderSite::Construct, &mut out);
        out.push_str("(");
        out.push_for(&parameter, props);
        out.push_str(&format!("): {PUBLIC_INSTANCE}{args};\n"));
        if let Some(name) = &self.options.name {
            out.push_str(&format!("  readonly name: {};\n", quote(name)));
        }
        if let Some(inherit) = self.options.inherit_attrs {
            out.push_str(&format!("  readonly inheritAttrs: {inherit};\n"));
        }
        out.push_str(&format!("}};\nexport default {PUBLIC_COMPONENT};\n"));
        out.stands_for_since(start, component);
        out
    }

    /// The type of the instance's `$emit`, recorded as `out` is.
    fn emit_type(&self, out: &GeneratedText) -> GeneratedText {
        let mut parts: Vec<GeneratedText> = Vec::new();
        if self.normal_default.is_some()
            && matches!(self.emits, DeclaredSurface::None)
            && self.models.is_empty()
        {
            parts.push(format!("InstanceType<typeof {OPTIONS_CONSTRUCTOR}>[\"$emit\"]").into());
        }
        if let Some(options) = self.emit_options(out) {
            let mut part = out.like();
            part.push_str("import(\"vue\").EmitFn<");
            part.push(&options);
            part.push_str(">");
            parts.push(part);
        }
        for model in &self.models {
            let mut part = out.like();
            part.push_str(&format!(
                "((event: {}, value: ",
                quote(&format!("update:{}", model.name))
            ));
            model.write_value_type(&mut part);
            part.push_str(") => void)");
            part.stands_for_since(0, PublicSurface::Models.construct(model.call));
            parts.push(part);
        }
        if parts.is_empty() {
            parts.push("import(\"vue\").EmitFn<{}>".into());
        }
        let mut emit = out.like();
        emit.push_joined(&parts, " & ");
        emit
    }

    /// The type of the instance's `$slots`, recorded as `out` is.
    fn slots_type(&self, out: &GeneratedText) -> GeneratedText {
        let mut slots = out.like();
        match (&self.slots, self.slots_range) {
            (Some(text), Some(source)) => {
                slots.push_str("Readonly<");
                slots.restate(text, source);
                slots.push_str(">");
            }
            _ if self.normal_default.is_some() => slots.push_str(&format!(
                "InstanceType<typeof {OPTIONS_CONSTRUCTOR}>[\"$slots\"]"
            )),
            _ => slots.push_str("import(\"vue\").Slots"),
        }
        slots
    }

    /// The expose provider: the setup statements inside one function over
    /// the binder, returning the `defineExpose` argument, so TypeScript types
    /// the exposed members from the authored bindings. Returns whether it was
    /// rendered.
    fn render_expose_provider(&self, out: &mut GeneratedText) -> bool {
        self.render_provider(EXPOSE_PROVIDER, &self.setup_statements, out)
    }

    /// The expose provider without the setup statements: one function over
    /// the binder returning the `defineExpose` argument, for a module scope
    /// that already declares the bindings the argument names. `None` when
    /// nothing is exposed through a provider.
    #[must_use]
    pub(crate) fn argument_expose_provider(&self, name: &str) -> Option<String> {
        let mut out = GeneratedText::unmarked();
        self.render_provider(name, &[], &mut out)
            .then(|| out.into_string())
    }

    fn render_provider(&self, name: &str, statements: &[String], out: &mut GeneratedText) -> bool {
        let Some(argument) = self
            .expose_argument
            .as_ref()
            .filter(|_| self.provides_exposed())
        else {
            return false;
        };
        let asyncness = if self.setup_is_async { "async " } else { "" };
        out.push_str(&format!(
            "{asyncness}function {name}{}() {{\n",
            self.binder_list(BinderSite::Construct)
        ));
        for statement in statements {
            out.push_str(statement);
            out.push_str("\n");
        }
        out.push_str(&format!("return ({argument});\n}}\n"));
        true
    }

    /// Whether setup exposes members through a provider: a `defineExpose`
    /// argument with named members or an open member set.
    fn provides_exposed(&self) -> bool {
        self.expose_argument.is_some() && (self.expose.open || !self.expose.members.is_empty())
    }

    /// The statically named `withDefaults` keys that make props of the
    /// type-declared props omissible; empty when none apply.
    fn defaulted_keys(&self) -> &[String] {
        match (&self.props, &self.props_defaults) {
            (
                DeclaredSurface::TypeArgument { .. },
                Some(PropsDefaults {
                    keys: Some(keys), ..
                }),
            ) => keys,
            _ => &[],
        }
    }

    /// Whether `withDefaults` makes any key of the type-declared props
    /// omissible.
    fn defaults_apply(&self) -> bool {
        !self.defaulted_keys().is_empty()
    }

    /// The authored props type, with `withDefaults` keys made omissible.
    fn write_defaulted(&self, text: &str, source: SourceRange, out: &mut GeneratedText) {
        let keys = self.defaulted_keys();
        if !keys.is_empty() {
            out.push_str(&format!("{PROPS_WITH_DEFAULTS}<"));
        }
        out.push_str("(");
        out.restate(text, source);
        out.push_str(")");
        if !keys.is_empty() {
            let keys: Vec<String> = keys.iter().map(|key| quote(key)).collect();
            out.push_str(&format!(", {}>", keys.join(" | ")));
        }
    }

    /// The type of one hoisted value, instantiated with the binder when it
    /// names a binder parameter.
    fn hoisted_type(&self, name: &str) -> String {
        match self.hoisted.iter().find(|value| value.name == name) {
            Some(value) if value.generic => {
                format!("ReturnType<typeof {name}{}>", self.binder_args())
            }
            _ => format!("typeof {name}"),
        }
    }

    /// The declared events as emits options, recorded as `out` is.
    fn emit_options(&self, out: &GeneratedText) -> Option<GeneratedText> {
        let mut options = out.like();
        match &self.emits {
            DeclaredSurface::None => return None,
            DeclaredSurface::TypeArgument { expression, text } => {
                options.push_str("__VerterTypeEmitsToOptions<(");
                options.restate(text, *expression);
                options.push_str(")>");
            }
            // Named events become one union, which declares none of them.
            DeclaredSurface::RuntimeNames { names, .. } => {
                let names: Vec<String> = names.iter().map(|name| quote(name)).collect();
                options.push_str(&format!("({})[]", names.join(" | ")));
            }
            DeclaredSurface::RuntimeOptions { .. } => {
                options.push_str(&self.hoisted_type(RUNTIME_EMITS));
            }
        }
        // They stand in the props as well as in `$emit`.
        if let Some(call) = self.calls.emits {
            options.stands_for_since(0, PublicSurface::Events.construct(call));
        }
        Some(options)
    }

    /// `<T, U>`: the binder parameter names as type arguments.
    pub(super) fn binder_args(&self) -> String {
        if self.binder.is_empty() {
            return String::new();
        }
        let names: Vec<&str> = self.binder.iter().map(|p| p.name.as_str()).collect();
        format!("<{}>", names.join(", "))
    }

    fn binder_list(&self, site: BinderSite) -> String {
        render_binder_list(&self.binder, site)
    }
}

/// Type contributions other products add to the public declaration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PublicDeclarationExtras {
    /// Intersected into the props parameter (typed fallthrough).
    pub(crate) props_intersection: Option<GeneratedText>,
    /// Replaces the `$attrs` member type.
    pub(crate) attrs_type: Option<GeneratedText>,
    /// The props intersection reads the setup scope's return (a component
    /// root's specialized surface). That return is inferred from the
    /// template context, so the context then reads [`TEMPLATE_INSTANCE`] and
    /// [`TEMPLATE_PROPS`] instead of the public aliases.
    pub reads_setup_return: bool,
}

impl VuePublicConstructorContract {
    /// The public declaration without the expose provider function: hoisted
    /// values, the props and instance aliases, the constructor and the
    /// default export. `provider` names the function whose return type is
    /// the exposed surface; the composer passes its own setup scope.
    /// `declaration()` stays as is for existing callers.
    #[must_use]
    pub fn declaration_over(
        &self,
        provider: &str,
        extras: &PublicDeclarationExtras,
    ) -> Option<String> {
        self.declaration_in(
            provider,
            extras,
            ComponentRanges::default(),
            GeneratedText::unmarked(),
        )
        .map(GeneratedText::into_string)
    }

    /// [`Self::declaration_over`] for a checking module, with the parts that
    /// repeat what the author wrote and what the others stand for.
    pub(crate) fn checking_declaration(
        &self,
        provider: &str,
        extras: &PublicDeclarationExtras,
        ranges: ComponentRanges,
    ) -> Option<GeneratedText> {
        self.declaration_in(provider, extras, ranges, GeneratedText::marked())
    }

    fn declaration_in(
        &self,
        provider: &str,
        extras: &PublicDeclarationExtras,
        ranges: ComponentRanges,
        mut out: GeneratedText,
    ) -> Option<GeneratedText> {
        if let (ConstructorSource::AuthoredDefault, Some(default)) =
            (self.source, &self.normal_default)
        {
            let component = construct(ConstructKind::Component, default.range());
            // Keep the authored constructor, including its statics and overloads.
            // The aliases only give the checking scope names for its instance.
            if extras.props_intersection.is_some() || extras.attrs_type.is_some() {
                let declared = self.declared_props_type().into_string();
                let props = extras.props_intersection.as_ref().map_or_else(
                    || declared.clone(),
                    |extra| format!("{declared} & ({})", extra.as_str()),
                );
                let attrs = extras
                    .attrs_type
                    .as_ref()
                    .map(|attrs| format!(" readonly $attrs: {};", attrs.as_str()))
                    .unwrap_or_default();
                let omit = if extras.attrs_type.is_some() {
                    "\"$props\" | \"$attrs\""
                } else {
                    "\"$props\""
                };
                let template = if extras.reads_setup_return {
                    format!(
                        "type {TEMPLATE_PROPS} = {declared};\ntype {TEMPLATE_INSTANCE} = Omit<InstanceType<typeof {OPTIONS_CONSTRUCTOR}>, {omit}> & {{ readonly $props: {TEMPLATE_PROPS};{attrs} }};\n"
                    )
                } else {
                    String::new()
                };
                out.push_for(&format!(
                    "type {PUBLIC_PROPS} = {props};\ntype {PUBLIC_INSTANCE} = Omit<InstanceType<typeof {OPTIONS_CONSTRUCTOR}>, {omit}> & {{ readonly $props: {PUBLIC_PROPS};{attrs} }};\n{template}declare const {PUBLIC_COMPONENT}: (typeof {OPTIONS_COMPONENT} extends abstract new (...args: any[]) => unknown ? __VerterUseContract<typeof {OPTIONS_COMPONENT}> : typeof {OPTIONS_COMPONENT}) & {{ new (...args: {{}} extends {PUBLIC_PROPS} ? [props?: {PUBLIC_PROPS}] : [props: {PUBLIC_PROPS}]): {PUBLIC_INSTANCE}; }};\nexport default {PUBLIC_COMPONENT};\n"
                ), component);
                return Some(out);
            }
            out.push_for(&format!(
                "type {PUBLIC_INSTANCE} = InstanceType<typeof {OPTIONS_CONSTRUCTOR}>;\ntype {PUBLIC_PROPS} = {PUBLIC_INSTANCE}[\"$props\"];\nvoid (null! as {PUBLIC_PROPS});\nconst {PUBLIC_COMPONENT} = {OPTIONS_COMPONENT};\nexport default {PUBLIC_COMPONENT};\n"
            ), component);
            return Some(out);
        }
        Some(self.render(ExposeProvider::Named(provider), extras, ranges, out))
    }

    pub(crate) fn uses_foreign_constructor(&self) -> bool {
        self.normal_default.is_some()
    }

    pub(crate) fn is_normal_value_binding(&self, name: &str) -> bool {
        self.normal_values
            .binary_search_by(|value| value.as_str().cmp(name))
            .is_ok()
    }

    /// Edits that bind the authored default once and apply the shared Options
    /// wrapping decision. All object/member bytes keep their original mapping.
    #[must_use]
    pub(super) fn normal_script_edits(&self) -> Vec<LayoutOp> {
        let Some(default) = &self.normal_default else {
            return Vec::new();
        };
        let component = construct(ConstructKind::Component, default.range());
        let inserted = |at: u32, text: String| {
            let mut inserted = GeneratedText::marked();
            inserted.push_for(&text, component);
            LayoutOp::Insert { at, text: inserted }
        };
        let mut prefix = GeneratedText::marked();
        if default.named_declaration.is_none()
            && default.anonymous_name_sites.is_empty()
            && default.specifier.is_none()
        {
            if default.object.is_some() {
                prefix.push_for(
                    &format!("import {{ defineComponent as {DEFINE_COMPONENT} }} from \"vue\";\n"),
                    StandsFor::Helper,
                );
                prefix.push_for(&format!("const {OPTIONS_COMPONENT} = "), component);
            } else {
                prefix.push_for(&format!("const {AUTHORED_DEFAULT} = "), component);
            }
        }
        let mut ops = vec![if prefix.as_str().is_empty() {
            delete(default.prefix).into()
        } else {
            LayoutOp::Replace {
                range: default.prefix,
                text: prefix,
            }
        }];
        ops.extend(
            default
                .additional_prefixes
                .iter()
                .map(|prefix| LayoutOp::from(delete(*prefix))),
        );
        let binding = default
            .named_declaration
            .as_deref()
            .unwrap_or(AUTHORED_DEFAULT);
        ops.extend(
            default
                .anonymous_name_sites
                .iter()
                .map(|at| inserted(*at, format!(" {binding}"))),
        );
        if let Some(object) = default.object {
            ops.push(inserted(object.start, format!("{DEFINE_COMPONENT}(")));
            ops.push(inserted(object.end, ")".to_string()));
        }
        let mut tail = String::from(";\n");
        if let Some(name) = &default.named_declaration {
            tail.push_str(&format!("const {AUTHORED_DEFAULT} = {name};\n"));
        }
        if let Some(specifier) = &default.specifier {
            let mapped = |at: u32, source: SourceRange, text: String| {
                LayoutOp::from(EmitOp::InsertMapped {
                    at: SourceByteOffset(at),
                    text: EmitText::Owned(text),
                    source_start: SourceByteOffset(source.start),
                    content_offset: verter_span::GeneratedByteLen(0),
                })
            };
            let import_source = match specifier {
                DefaultSpecifierProjection::Local { value } => {
                    // A named export can precede its declaration. Capture the value
                    // only after the complete normal script has initialized it.
                    ops.push(inserted(
                        default.end,
                        format!(";\nconst {AUTHORED_DEFAULT} = "),
                    ));
                    ops.push(mapped(default.end, value.0, value.1.clone()));
                    None
                }
                DefaultSpecifierProjection::Reexport {
                    statement_start,
                    imported,
                    source,
                } => {
                    let at = *statement_start;
                    ops.push(inserted(at, "import { ".to_string()));
                    ops.push(mapped(at, imported.0, imported.1.clone()));
                    ops.push(inserted(at, format!(" as {AUTHORED_DEFAULT} }} from ")));
                    Some((at, source))
                }
                DefaultSpecifierProjection::Namespace {
                    statement_start,
                    source,
                } => {
                    let at = *statement_start;
                    ops.push(inserted(
                        at,
                        format!("import * as {AUTHORED_DEFAULT} from "),
                    ));
                    Some((at, source))
                }
            };
            if let Some((at, (source, text))) = import_source {
                ops.push(mapped(at, *source, text.clone()));
                ops.push(inserted(at, ";\n".to_string()));
            }
        }
        if default.object.is_none() {
            let facade = ForeignComponentContractAdapter.public_default(AUTHORED_DEFAULT);
            tail.push_str(&format!("const {OPTIONS_COMPONENT} = {facade};\n"));
        }
        tail.push_str(&format!(
            "const {OPTIONS_CONSTRUCTOR} = __VerterUseConstructor({OPTIONS_COMPONENT});\n"
        ));
        ops.push(inserted(default.end, tail));
        ops
    }

    /// The authored `defineExpose` call's callee span, when the provider is needed.
    #[must_use]
    pub fn expose_callee(&self) -> Option<crate::ide::vue_projection::script_setup::SourceRange> {
        self.expose_callee.filter(|_| self.provides_exposed())
    }

    /// True when setup awaits at top level.
    #[must_use]
    pub fn setup_is_async(&self) -> bool {
        self.setup_is_async
    }
}

/// Where the exposed surface of a rendered declaration comes from.
#[derive(Debug, Clone, Copy)]
enum ExposeProvider<'p> {
    /// The declaration renders its own provider function over a copy of the
    /// setup statements.
    Rendered,
    /// A function the caller emits elsewhere in the same module returns the
    /// exposed value.
    Named(&'p str),
}

/// The authored binder as a type parameter list for `site`: constraints and
/// defaults verbatim, `const` kept at every function site, empty for an
/// absent binder.
pub(super) fn render_binder_list(binder: &[PublicBinderParam], site: BinderSite) -> String {
    let mut out = GeneratedText::unmarked();
    write_binder_list(binder, site, 0, &mut out);
    out.into_string()
}

/// [`render_binder_list`] after what `out` already holds. `generic` is where
/// the `generic` attribute value starts in the carrier.
pub(super) fn write_binder_list(
    binder: &[PublicBinderParam],
    site: BinderSite,
    generic: u32,
    out: &mut GeneratedText,
) {
    if binder.is_empty() {
        return;
    }
    // Aliases cannot carry `const`; every function site keeps it.
    let with_const = site != BinderSite::Alias;
    out.push_str("<");
    for (index, param) in binder.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        let start = out.len();
        if with_const && param.is_const {
            out.push_str("const ");
        }
        out.push_str(&param.name);
        if let Some(constraint) = &param.constraint {
            out.push_str(" extends ");
            out.push_str(constraint);
        }
        if let Some(default) = &param.default {
            out.push_str(" = ");
            out.push_str(default);
        }
        out.stands_for_since(
            start,
            construct(
                ConstructKind::GenericParameter,
                SourceRange {
                    start: generic + param.span.start,
                    end: generic + param.span.end,
                },
            ),
        );
    }
    // An arrow's trailing comma keeps `<T,>() =>` a type parameter list
    // under the TSX grammar too.
    out.push_str(if site == BinderSite::Arrow { ",>" } else { ">" });
}

/// Where a binder parameter list is rendered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BinderSite {
    /// A type alias: no `const` modifiers.
    Alias,
    /// The construct signature or the expose provider.
    Construct,
    /// A hoisted binder-dependent value's arrow function.
    Arrow,
}

/// A JSON string literal, which is also a valid TypeScript string literal.
fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Script-block parses performed by [`parse_block`] on this thread.
#[cfg(test)]
pub(crate) fn script_block_parses() -> u32 {
    SCRIPT_BLOCK_PARSES.with(Cell::get)
}

/// Source reparses performed by [`super::props::ScriptPropFacts`] on this thread.
#[cfg(test)]
pub(crate) fn script_absorb_parses() -> u32 {
    SCRIPT_ABSORB_PARSES.with(Cell::get)
}

#[cfg(test)]
thread_local! {
    static SCRIPT_BLOCK_PARSES: Cell<u32> = const { Cell::new(0) };
    pub(super) static SCRIPT_ABSORB_PARSES: Cell<u32> = const { Cell::new(0) };
}

/// The public constructor and the script programs it was read from. The
/// programs borrow `allocator`; caller/setup facts walk them instead of
/// parsing the same blocks again.
pub(crate) struct ParsedPublicConstructor<'a> {
    /// Owned constructor contract.
    pub contract: VuePublicConstructorContract,
    /// Parsed normal script, when one was supplied.
    pub normal_program: Option<&'a Program<'a>>,
    /// Parsed setup script, when one was supplied.
    pub setup_program: Option<&'a Program<'a>>,
}

/// Derive the public constructor contract of one script pair. `generic` is
/// the authored `generic` attribute value.
///
/// # Errors
///
/// Refuses the inputs the statement-oriented projection refuses: a
/// non-TypeScript block, a `lang` conflict, a block with syntax errors, or a
/// `generic` attribute that does not parse.
pub fn project_public_constructor(
    normal: Option<ScriptBlockInput<'_>>,
    setup: Option<ScriptBlockInput<'_>>,
    generic: Option<&str>,
) -> Result<VuePublicConstructorContract, SetupProjectionRefusal> {
    let allocator = Allocator::default();
    project_public_constructor_in(&allocator, normal, setup, generic).map(|parsed| parsed.contract)
}

pub(crate) fn project_public_constructor_in<'a>(
    allocator: &'a Allocator,
    normal: Option<ScriptBlockInput<'_>>,
    setup: Option<ScriptBlockInput<'_>>,
    generic: Option<&str>,
) -> Result<ParsedPublicConstructor<'a>, SetupProjectionRefusal> {
    if let (Some(n), Some(s)) = (&normal, &setup) {
        if n.lang != s.lang {
            return Err(SetupProjectionRefusal::ScriptLangConflict);
        }
    }
    let binder = project_binder(allocator, generic)?;
    let normal_program = normal
        .map(|block| parse_block(allocator, block, false))
        .transpose()?;
    let setup_program = setup
        .map(|block| parse_block(allocator, block, true))
        .transpose()?;

    let normal_bindings = normal_program
        .map(|program| {
            value_bindings(
                verter_parser::oxc_parse::with_program_stack(program, || {
                    SemanticBuilder::new().build(program)
                })
                .semantic
                .scoping(),
            )
        })
        .unwrap_or_default();
    let mut normal_values: Vec<String> = normal_bindings.iter().cloned().collect();
    normal_values.sort_unstable();
    let (options, normal_default) = normal_program
        .zip(normal)
        .map(|(program, block)| normal_default_options(program, block.content_start))
        .unwrap_or_default();

    let mut contract = VuePublicConstructorContract {
        source: ConstructorSource::AuthoredDefault,
        binder,
        props: DeclaredSurface::None,
        props_defaults: None,
        emits: DeclaredSurface::None,
        models: Vec::new(),
        slots: None,
        slots_range: None,
        calls: MacroCalls::default(),
        expose: ExposeSurface::default(),
        options,
        props_requirement: PropsRequirement::Optional,
        instance: PublicInstanceProjection::default(),
        binder_dependent: Vec::new(),
        hoisted_consts: Vec::new(),
        hoisted: Vec::new(),
        setup_statements: Vec::new(),
        setup_is_async: false,
        expose_argument: None,
        expose_callee: None,
        normal_default,
        normal_values,
    };
    let (Some(program), Some(block)) = (setup_program, setup) else {
        return Ok(ParsedPublicConstructor {
            contract,
            normal_program,
            setup_program,
        });
    };
    contract.source = ConstructorSource::ScriptSetup;

    let semantic = verter_parser::oxc_parse::with_program_stack(program, || {
        SemanticBuilder::new().build(program)
    })
    .semantic;
    let module_bound: FxHashSet<&str> = normal_bindings.iter().map(String::as_str).collect();
    let vue_macro_imports = vue_runtime_macro_imports(program);
    let binder_owned: Vec<String> = contract.binder.iter().map(|p| p.name.clone()).collect();
    let binder_names: Vec<&str> = binder_owned.iter().map(String::as_str).collect();
    let locals = LocalTypes {
        programs: [normal_program, Some(program)],
    };
    // A hoisted value keeps every setup literal constant it references bound,
    // so its type is read rather than an unbound name. Vue hoists these only
    // beside no normal script (it rejects the reference otherwise), but the
    // declaration still renders them so a `required` flag keeps its meaning;
    // one that shadows a normal-script binding would redeclare it and is
    // left to that binding.
    let mut literal_consts = literal_consts(program, block.content, block.content_start);
    literal_consts
        .retain(|symbol, _| !module_bound.contains(semantic.scoping().symbol_name(*symbol)));
    let mut collector = PublicCollector {
        macros: MacroContext {
            scoping: semantic.scoping(),
            module_bound: &module_bound,
            vue_macro_imports: &vue_macro_imports,
            macro_positions: macro_positions(program),
        },
        content: block.content,
        base: block.content_start,
        depth: 0,
        binder_names: &binder_names,
        locals: &locals,
        contract: &mut contract,
        requirement: PropsRequirement::Optional,
        dependent: FxHashSet::default(),
        pending_defaults: None,
        literal_consts: &literal_consts,
        used_consts: FxHashSet::default(),
    };
    verter_parser::oxc_parse::with_program_stack(program, || collector.visit_program(program));
    let requirement = collector.requirement;
    let mut used_consts: Vec<LiteralConst> = collector
        .used_consts
        .iter()
        .filter_map(|symbol| literal_consts.get(symbol).cloned())
        .collect();
    let mut dependent: Vec<PublicSurface> = collector.dependent.into_iter().collect();
    dependent.sort_unstable();
    used_consts.sort_unstable_by_key(|declared| declared.name.start);
    contract.hoisted_consts = used_consts;
    contract.props_requirement = if contract.normal_default.is_some() {
        requirement.join(PropsRequirement::Undetermined)
    } else {
        requirement
    };
    // Top-level await is a setup-statement fact; its one owner also sees an
    // await in class heritage or a computed class key.
    let script = project_script_pair(normal, setup, generic)?;
    contract.setup_is_async = script
        .setup
        .as_ref()
        .is_some_and(|setup| setup.checking_wrapper_is_async());
    // The expose provider is instantiated with the whole binder, so a
    // generic component's exposed members follow the selected arguments.
    let exposes = !contract.expose.members.is_empty() || contract.expose.open;
    if exposes {
        contract.setup_statements = provider_statements(program, block.content);
        if !contract.binder.is_empty() {
            dependent.push(PublicSurface::Expose);
        }
    }
    contract.binder_dependent = dependent;
    contract.instance = instance_projection(&contract.expose, semantic.scoping());
    Ok(ParsedPublicConstructor {
        contract,
        normal_program,
        setup_program,
    })
}

fn parse_block<'a>(
    allocator: &'a Allocator,
    block: ScriptBlockInput<'_>,
    setup: bool,
) -> Result<&'a Program<'a>, SetupProjectionRefusal> {
    let grammar = grammar_of(block.lang)?;
    let content = allocator.alloc_str(block.content);
    #[cfg(test)]
    SCRIPT_BLOCK_PARSES.with(|count| count.set(count.get() + 1));
    let parsed = Parser::new(allocator, content, grammar.source_type()).parse();
    if parsed.fatal_error || !parsed.diagnostics.is_empty() {
        return Err(SetupProjectionRefusal::SyntaxErrors { setup });
    }
    Ok(allocator.alloc(parsed.program))
}

/// The authored binder of a `generic` attribute value, parsed once under
/// the same rules the public constructor renders from.
///
/// # Errors
///
/// Refuses a `generic` attribute that does not parse.
pub(crate) fn public_binder(
    generic: Option<&str>,
) -> Result<Vec<PublicBinderParam>, SetupProjectionRefusal> {
    project_binder(&Allocator::default(), generic)
}

fn project_binder(
    allocator: &Allocator,
    generic: Option<&str>,
) -> Result<Vec<PublicBinderParam>, SetupProjectionRefusal> {
    let Some(original) = generic else {
        return Ok(Vec::new());
    };
    let text = original.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let leading_offset = (text.as_ptr() as usize - original.as_ptr() as usize) as u32;
    let result = parse_generic(allocator, text, 0);
    if !result.is_ok() {
        return Err(SetupProjectionRefusal::InvalidGeneric);
    }
    let product = binder_product_from(&result, text, leading_offset);
    let consts: Vec<bool> = result
        .type_parameters()
        .map(|declaration| declaration.params.iter().map(|p| p.r#const).collect())
        .unwrap_or_default();
    let slice = |r: SourceRange| original[r.start as usize..r.end as usize].to_string();
    Ok(product
        .params
        .into_iter()
        .enumerate()
        .map(|(ordinal, param)| PublicBinderParam {
            name: param.name,
            span: param.span,
            is_const: consts.get(ordinal).copied().unwrap_or(false),
            constraint: param.constraint.map(slice),
            default: param.default.map(slice),
        })
        .collect())
}

/// The expose provider's body: the setup statements in source order. Imports
/// and ambient `declare` statements live at module scope; an `export`
/// modifier is dropped so the declaration stays a function-local statement.
fn provider_statements(program: &Program<'_>, content: &str) -> Vec<String> {
    let text = |span: oxc_span::Span| content[span.start as usize..span.end as usize].to_string();
    program
        .body
        .iter()
        .filter_map(|statement| match statement {
            Statement::ImportDeclaration(_)
            | Statement::ExportAllDeclaration(_)
            | Statement::ExportDefaultDeclaration(_)
            | Statement::TSExportAssignment(_)
            | Statement::TSNamespaceExportDeclaration(_)
            | Statement::ExportNamedDeclaration(_)
            | Statement::ExportFromDeclaration(_) => None,
            Statement::ExportDeclaration(export) => Some(&export.declaration)
                .filter(|declaration| !declaration.declare())
                .map(|declaration| text(declaration.span())),
            other => match other.as_declaration() {
                Some(declaration) if declaration.declare() => None,
                Some(
                    Declaration::TSExternalModuleDeclaration(_)
                    | Declaration::TSNamespaceDeclaration(_)
                    | Declaration::TSGlobalDeclaration(_),
                ) => None,
                _ => Some(text(other.span())),
            },
        })
        .collect()
}

/// Top-level type declarations of both blocks, for syntactic prop
/// optionality only.
struct LocalTypes<'a> {
    programs: [Option<&'a Program<'a>>; 2],
}

impl<'a> LocalTypes<'a> {
    /// Joins every same-name declaration: interfaces merge across both
    /// blocks, so a required member in any of them is required.
    fn requirement_of_name(&self, name: &str, defaulted: &[String]) -> PropsRequirement {
        let mut found: Option<PropsRequirement> = None;
        for program in self.programs.iter().flatten() {
            for statement in &program.body {
                let declaration = match statement {
                    Statement::ExportDeclaration(export) => Some(&export.declaration),
                    other => other.as_declaration(),
                };
                let requirement = match declaration {
                    Some(Declaration::TSInterfaceDeclaration(interface))
                        if interface.id.name == name =>
                    {
                        if interface.extends.is_empty() {
                            members_requirement(&interface.body.body, defaulted)
                        } else {
                            PropsRequirement::Undetermined
                        }
                    }
                    Some(Declaration::TSTypeAliasDeclaration(alias)) if alias.id.name == name => {
                        match &alias.type_annotation {
                            TSType::TSTypeLiteral(literal) => {
                                members_requirement(&literal.members, defaulted)
                            }
                            _ => PropsRequirement::Undetermined,
                        }
                    }
                    _ => continue,
                };
                found = Some(found.map_or(requirement, |seen| seen.join(requirement)));
            }
        }
        found.unwrap_or(PropsRequirement::Undetermined)
    }

    fn requirement_of_type(&self, ty: &TSType<'_>, defaulted: &[String]) -> PropsRequirement {
        match ty {
            TSType::TSTypeLiteral(literal) => members_requirement(&literal.members, defaulted),
            TSType::TSParenthesizedType(inner) => {
                self.requirement_of_type(&inner.type_annotation, defaulted)
            }
            TSType::TSIntersectionType(intersection) => intersection
                .types
                .iter()
                .map(|ty| self.requirement_of_type(ty, defaulted))
                .fold(PropsRequirement::Optional, PropsRequirement::join),
            TSType::TSTypeReference(reference) => match &reference.type_name {
                TSTypeName::IdentifierReference(id) => {
                    self.requirement_of_name(&id.name, defaulted)
                }
                _ => PropsRequirement::Undetermined,
            },
            _ => PropsRequirement::Undetermined,
        }
    }
}

/// A member is required unless it is optional or has a `withDefaults`
/// default (`defaulted`), which makes it omissible for the caller.
fn members_requirement(members: &[TSSignature<'_>], defaulted: &[String]) -> PropsRequirement {
    let is_defaulted = |key: &PropertyKey<'_>, computed: bool| {
        !computed && static_key(key).is_some_and(|name| defaulted.contains(&name))
    };
    let mut requirement = PropsRequirement::Optional;
    for member in members {
        let next = match member {
            TSSignature::TSPropertySignature(signature)
                if !signature.optional && !is_defaulted(&signature.key, signature.computed) =>
            {
                PropsRequirement::Required
            }
            TSSignature::TSMethodSignature(signature)
                if !signature.optional && !is_defaulted(&signature.key, signature.computed) =>
            {
                PropsRequirement::Required
            }
            TSSignature::TSPropertySignature(_)
            | TSSignature::TSMethodSignature(_)
            | TSSignature::TSIndexSignature(_) => PropsRequirement::Optional,
            _ => PropsRequirement::Undetermined,
        };
        requirement = requirement.join(next);
    }
    requirement
}

/// Runtime props options: Vue's public props type requires exactly the
/// options whose `required` type is `true`; a value the syntax cannot read
/// leaves the decision to TypeScript over the hoisted options.
fn runtime_props_requirement(object: &ObjectExpression<'_>) -> PropsRequirement {
    let mut requirement = PropsRequirement::Optional;
    for property in &object.properties {
        let ObjectPropertyKind::ObjectProperty(property) = property else {
            return PropsRequirement::Undetermined;
        };
        let next = match &property.value {
            Expression::ObjectExpression(options) => required_option(options),
            // A constructor list or `null` declares the type only.
            Expression::ArrayExpression(_) | Expression::NullLiteral(_) => {
                PropsRequirement::Optional
            }
            _ => PropsRequirement::Undetermined,
        };
        requirement = requirement.join(next);
    }
    requirement
}

/// The `required` option of one prop options object. A spread that may set
/// it leaves the decision to TypeScript.
fn required_option(object: &ObjectExpression<'_>) -> PropsRequirement {
    match required_decider(object) {
        None => PropsRequirement::Optional,
        Some(ObjectPropertyKind::ObjectProperty(property)) => {
            match literal_boolean(&property.value) {
                Some(true) => PropsRequirement::Required,
                Some(false) => PropsRequirement::Optional,
                None => PropsRequirement::Undetermined,
            }
        }
        Some(ObjectPropertyKind::SpreadProperty(_)) => PropsRequirement::Undetermined,
    }
}

/// Whether an options member may set `required`: a spread or a `required`
/// property.
fn decides_required(property: &ObjectPropertyKind<'_>) -> bool {
    match property {
        ObjectPropertyKind::SpreadProperty(_) => true,
        ObjectPropertyKind::ObjectProperty(property) => {
            static_key(&property.key).as_deref() == Some("required")
        }
    }
}

/// The member whose value `required` takes: the last spread or `required`
/// property.
fn required_decider<'e, 'a>(
    object: &'e ObjectExpression<'a>,
) -> Option<&'e ObjectPropertyKind<'a>> {
    object
        .properties
        .iter()
        .rev()
        .find(|property| decides_required(property))
}

/// An options object literal through the wrappers that keep its literal
/// member types: parentheses, `as const` / `<const>`, `satisfies` and `!`.
fn options_object<'e, 'a>(expression: &'e Expression<'a>) -> Option<&'e ObjectExpression<'a>> {
    match expression {
        Expression::ObjectExpression(object) => Some(object),
        Expression::ParenthesizedExpression(inner) => options_object(&inner.expression),
        Expression::TSSatisfiesExpression(inner) => options_object(&inner.expression),
        Expression::TSNonNullExpression(inner) => options_object(&inner.expression),
        Expression::TSAsExpression(inner) if inner.type_annotation.is_const_type_reference() => {
            options_object(&inner.expression)
        }
        Expression::TSTypeAssertion(inner) if inner.type_annotation.is_const_type_reference() => {
            options_object(&inner.expression)
        }
        _ => None,
    }
}

/// Vue's static initializer (`isStaticNode`): literals and operators over
/// them, through parentheses and TypeScript expression wrappers.
fn is_static_node(expression: &Expression<'_>) -> bool {
    match expression {
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::BigIntLiteral(_) => true,
        Expression::ParenthesizedExpression(inner) => is_static_node(&inner.expression),
        Expression::TSAsExpression(inner) => is_static_node(&inner.expression),
        Expression::TSSatisfiesExpression(inner) => is_static_node(&inner.expression),
        Expression::TSNonNullExpression(inner) => is_static_node(&inner.expression),
        Expression::TSTypeAssertion(inner) => is_static_node(&inner.expression),
        Expression::TSInstantiationExpression(inner) => is_static_node(&inner.expression),
        Expression::UnaryExpression(inner) => is_static_node(&inner.argument),
        Expression::BinaryExpression(inner) => {
            is_static_node(&inner.left) && is_static_node(&inner.right)
        }
        Expression::LogicalExpression(inner) => {
            is_static_node(&inner.left) && is_static_node(&inner.right)
        }
        Expression::ConditionalExpression(inner) => {
            is_static_node(&inner.test)
                && is_static_node(&inner.consequent)
                && is_static_node(&inner.alternate)
        }
        Expression::SequenceExpression(inner) => inner.expressions.iter().all(is_static_node),
        Expression::TemplateLiteral(inner) => inner.expressions.iter().all(is_static_node),
        _ => false,
    }
}

/// Setup literal constants: each top-level `const` identifier with a static
/// initializer, which Vue hoists to module scope, keyed by symbol with its
/// source offset and its rendered declaration.
fn literal_consts(
    program: &Program<'_>,
    content: &str,
    base: u32,
) -> FxHashMap<SymbolId, LiteralConst> {
    let mut consts = FxHashMap::default();
    for statement in &program.body {
        let Statement::VariableDeclaration(declaration) = statement else {
            continue;
        };
        if declaration.kind != VariableDeclarationKind::Const || declaration.declare {
            continue;
        }
        for declarator in &declaration.declarations {
            let (BindingPattern::BindingIdentifier(id), Some(init)) =
                (&declarator.id, &declarator.init)
            else {
                continue;
            };
            let Some(symbol) = id.symbol_id.get().filter(|_| is_static_node(init)) else {
                continue;
            };
            let span = declarator.span;
            let text = &content[span.start as usize..span.end as usize];
            consts.insert(
                symbol,
                LiteralConst {
                    name: range(id.span, base),
                    text: format!("const {text};"),
                },
            );
        }
    }
    consts
}

/// A boolean literal whose TypeScript type stays that literal: parentheses,
/// `as const` / `<const>`, `satisfies` and `!` keep it; any other assertion
/// may widen it (`true as boolean`), so the syntax does not decide.
fn literal_boolean(expression: &Expression<'_>) -> Option<bool> {
    match expression {
        Expression::BooleanLiteral(literal) => Some(literal.value),
        Expression::ParenthesizedExpression(inner) => literal_boolean(&inner.expression),
        Expression::TSSatisfiesExpression(inner) => literal_boolean(&inner.expression),
        Expression::TSNonNullExpression(inner) => literal_boolean(&inner.expression),
        Expression::TSAsExpression(inner) if inner.type_annotation.is_const_type_reference() => {
            literal_boolean(&inner.expression)
        }
        Expression::TSTypeAssertion(inner) if inner.type_annotation.is_const_type_reference() => {
            literal_boolean(&inner.expression)
        }
        _ => None,
    }
}

fn static_key(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(identifier) => Some(identifier.name.to_string()),
        PropertyKey::StringLiteral(literal) => Some(literal.value.to_string()),
        _ => None,
    }
}

fn literal_property<'e, 'a>(
    object: &'e ObjectExpression<'a>,
    name: &str,
) -> Option<&'e Expression<'a>> {
    object
        .properties
        .iter()
        .find_map(|property| match property {
            ObjectPropertyKind::ObjectProperty(property)
                if !property.computed && static_key(&property.key).as_deref() == Some(name) =>
            {
                Some(&property.value)
            }
            _ => None,
        })
}

/// Statically named keys of a defaults object; `None` when a spread, a
/// non-literal computed key or a non-literal argument leaves the key set
/// open.
fn static_default_keys(expression: &Expression<'_>) -> Option<Vec<String>> {
    let Expression::ObjectExpression(object) = expression.without_parentheses() else {
        return None;
    };
    object
        .properties
        .iter()
        .map(|property| match property {
            ObjectPropertyKind::ObjectProperty(property) => static_key(&property.key),
            ObjectPropertyKind::SpreadProperty(_) => None,
        })
        .collect()
}

fn apply_static_options(object: &ObjectExpression<'_>, options: &mut StaticOptions) {
    if let Some(Expression::StringLiteral(name)) = literal_property(object, "name") {
        options.name = Some(name.value.to_string());
    }
    if let Some(Expression::BooleanLiteral(inherit)) = literal_property(object, "inheritAttrs") {
        options.inherit_attrs = Some(inherit.value);
    }
}

/// Literal static options of the normal script's default export
/// (`export default { ... }` or `export default defineComponent({ ... })`).
fn normal_default_options(
    program: &Program<'_>,
    base: u32,
) -> (StaticOptions, Option<NormalDefaultProjection>) {
    let mut options = StaticOptions::default();
    let wrapping = options_api_wrap(program, program.source_text);
    let mut default: Option<NormalDefaultProjection> = None;
    let located_text = |span: oxc_span::Span| {
        (
            range(span, base),
            program.source_text[span.start as usize..span.end as usize].to_string(),
        )
    };
    let module_source = |literal: oxc_span::Span, clause: Option<oxc_span::Span>| {
        located_text(oxc_span::Span::new(
            literal.start,
            clause.map_or(literal.end, |clause| clause.end),
        ))
    };
    let anonymous_name_site = |function: &oxc_ast::ast::Function<'_>| {
        base + function
            .type_parameters
            .as_ref()
            .map_or(function.params.span.start, |parameters| {
                parameters.span.start
            })
    };
    for statement in &program.body {
        let Statement::ExportDefaultDeclaration(export) = statement else {
            if default.is_none() {
                if let Statement::ExportAllDeclaration(export) = statement {
                    if !export.export_kind.is_type()
                        && export
                            .exported
                            .as_ref()
                            .is_some_and(|name| name.name() == "default")
                    {
                        default = Some(NormalDefaultProjection {
                            prefix: range(export.span, base),
                            additional_prefixes: Vec::new(),
                            anonymous_name_sites: Vec::new(),
                            object: None,
                            end: base + program.span.end,
                            named_declaration: None,
                            pending_overload: false,
                            specifier: Some(DefaultSpecifierProjection::Namespace {
                                statement_start: base + export.span.start,
                                source: module_source(
                                    export.source.span,
                                    export.with_clause.as_ref().map(|clause| clause.span),
                                ),
                            }),
                        });
                        continue;
                    }
                }
                if let Some(export) = NamedExportParts::of_statement(statement)
                    .filter(|export| !export.export_kind.is_type())
                {
                    if let Some((index, specifier)) =
                        export.specifiers.iter().enumerate().find(|(_, specifier)| {
                            !specifier.export_kind.is_type()
                                && specifier.exported.name() == "default"
                        })
                    {
                        // Remove just this specifier and one adjacent comma;
                        // all sibling type/value exports keep their source bytes.
                        let removed = if export.specifiers.len() == 1 {
                            export.span
                        } else if let Some(next) = export.specifiers.get(index + 1) {
                            oxc_span::Span::new(specifier.span.start, next.span.start)
                        } else {
                            oxc_span::Span::new(
                                export.specifiers[index - 1].span.end,
                                specifier.span.end,
                            )
                        };
                        let local = specifier.local.span();
                        let projection = match export.source {
                            Some(source) => DefaultSpecifierProjection::Reexport {
                                statement_start: base + export.span.start,
                                imported: located_text(local),
                                source: module_source(
                                    source.span,
                                    match statement {
                                        Statement::ExportFromDeclaration(export) => {
                                            export.with_clause.as_ref().map(|clause| clause.span)
                                        }
                                        _ => None,
                                    },
                                ),
                            },
                            None => DefaultSpecifierProjection::Local {
                                value: located_text(local),
                            },
                        };
                        default = Some(NormalDefaultProjection {
                            prefix: range(removed, base),
                            additional_prefixes: Vec::new(),
                            anonymous_name_sites: Vec::new(),
                            object: None,
                            end: base + program.span.end,
                            named_declaration: None,
                            pending_overload: false,
                            specifier: Some(projection),
                        });
                    }
                }
            }
            continue;
        };
        let prefix = SourceRange {
            start: base + export.span.start,
            end: base + export.declaration.span().start,
        };
        let function = match &export.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(function) => Some(&**function),
            _ => None,
        };
        if let Some(current) = &mut default {
            if current.pending_overload {
                if let Some(function) = function {
                    let name = function.id.as_ref().map(|id| id.name.as_str());
                    if name.is_none()
                        || current.named_declaration.is_none()
                        || current.named_declaration.as_deref() == name
                    {
                        // Keep the signatures and their implementation contiguous;
                        // only the implementation's end receives the capture.
                        if let Some(name) = name {
                            current
                                .named_declaration
                                .get_or_insert_with(|| name.to_string());
                        } else {
                            current
                                .anonymous_name_sites
                                .push(anonymous_name_site(function));
                        }
                        current.additional_prefixes.push(prefix);
                        current.end = base + export.span.end;
                        current.pending_overload = function.body.is_none();
                    }
                }
            }
        } else {
            default = Some(NormalDefaultProjection {
                prefix,
                additional_prefixes: Vec::new(),
                anonymous_name_sites: function
                    .filter(|function| function.id.is_none() && function.body.is_none())
                    .map(|function| vec![anonymous_name_site(function)])
                    .unwrap_or_default(),
                object: wrapping.object_span.map(|span| SourceRange {
                    start: base + span.start,
                    end: base + span.end,
                }),
                end: base + export.span.end,
                named_declaration: match &export.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                        function.id.as_ref().map(|id| id.name.to_string())
                    }
                    ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                        class.id.as_ref().map(|id| id.name.to_string())
                    }
                    _ => None,
                },
                pending_overload: function.is_some_and(|function| function.body.is_none()),
                specifier: None,
            });
        }
        let object = match &export.declaration {
            ExportDefaultDeclarationKind::ObjectExpression(object) => Some(&**object),
            ExportDefaultDeclarationKind::CallExpression(call) => {
                call.arguments
                    .first()
                    .and_then(|argument| match argument.as_expression() {
                        Some(Expression::ObjectExpression(object)) => Some(&**object),
                        _ => None,
                    })
            }
            _ => None,
        };
        if let Some(object) = object {
            apply_static_options(object, &mut options);
        }
    }
    (options, default)
}

/// Setup value bindings not exposed stay private; the instance publishes the
/// typed framework members plus the exposed members.
fn instance_projection(
    expose: &ExposeSurface,
    scoping: &oxc_semantic::Scoping,
) -> PublicInstanceProjection {
    let mut members: Vec<PublicInstanceMember> = ["$props", "$emit", "$slots"]
        .into_iter()
        .map(|name| PublicInstanceMember {
            name: name.to_string(),
            origin: InstanceMemberOrigin::Framework,
        })
        .collect();
    members.extend(expose.members.iter().map(|member| PublicInstanceMember {
        name: member.name.clone(),
        origin: InstanceMemberOrigin::Exposed,
    }));
    let exposed: FxHashSet<&str> = expose.members.iter().map(|m| m.name.as_str()).collect();
    let values = value_bindings(scoping);
    let mut private: Vec<(u32, String)> = scoping
        .get_bindings(scoping.root_scope_id())
        .iter()
        .map(|(name, &id)| (scoping.symbol_span(id).start, name.as_str().to_string()))
        .filter(|(_, name)| values.contains(name) && !exposed.contains(name.as_str()))
        .collect();
    private.sort();
    PublicInstanceProjection {
        members,
        private_bindings: private.into_iter().map(|(_, name)| name).collect(),
    }
}

/// Binder-parameter references inside one authored type or hoisted value.
struct BinderRefs<'n> {
    names: &'n [&'n str],
    found: bool,
}

impl<'a> Visit<'a> for BinderRefs<'_> {
    fn visit_ts_type_name(&mut self, it: &TSTypeName<'a>) {
        if let TSTypeName::IdentifierReference(id) = it {
            if self.names.contains(&id.name.as_str()) {
                self.found = true;
            }
        }
        walk::walk_ts_type_name(self, it);
    }
}

/// Binder-parameter and setup literal-constant references inside one hoisted
/// value.
struct ValueRefs<'n, 's> {
    binder_names: &'n [&'n str],
    scoping: &'s oxc_semantic::Scoping,
    literal_consts: &'s FxHashMap<SymbolId, LiteralConst>,
    /// Names a binder parameter.
    generic: bool,
    /// Referenced literal constants.
    consts: Vec<SymbolId>,
}

impl<'a> Visit<'a> for ValueRefs<'_, '_> {
    fn visit_ts_type_name(&mut self, it: &TSTypeName<'a>) {
        if let TSTypeName::IdentifierReference(id) = it {
            if self.binder_names.contains(&id.name.as_str()) {
                self.generic = true;
            }
        }
        walk::walk_ts_type_name(self, it);
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        let symbol = it
            .reference_id
            .get()
            .and_then(|reference| self.scoping.get_reference(reference).symbol_id());
        if let Some(symbol) = symbol.filter(|s| self.literal_consts.contains_key(s)) {
            self.consts.push(symbol);
        }
    }
}

struct PublicCollector<'m, 'c> {
    macros: MacroContext<'m>,
    content: &'c str,
    base: u32,
    depth: u32,
    binder_names: &'c [&'c str],
    locals: &'c LocalTypes<'c>,
    contract: &'c mut VuePublicConstructorContract,
    requirement: PropsRequirement,
    dependent: FxHashSet<PublicSurface>,
    /// `withDefaults` first-argument span and its defaults, awaiting the
    /// wrapped `defineProps` the walk visits next.
    pending_defaults: Option<(oxc_span::Span, PropsDefaults)>,
    /// Setup literal constants Vue hoists to module scope.
    literal_consts: &'c FxHashMap<SymbolId, LiteralConst>,
    /// Literal constants a hoisted value references.
    used_consts: FxHashSet<SymbolId>,
}

impl PublicCollector<'_, '_> {
    fn text(&self, span: oxc_span::Span) -> String {
        self.content[span.start as usize..span.end as usize].to_string()
    }

    fn names_binder_in_type(&self, ty: &TSType<'_>) -> bool {
        let mut refs = BinderRefs {
            names: self.binder_names,
            found: false,
        };
        verter_parser::oxc_parse::with_span_stack(self.content, ty.span(), || {
            refs.visit_ts_type(ty)
        });
        refs.found
    }

    fn note_binder(&mut self, surface: PublicSurface, ty: &TSType<'_>) {
        if self.names_binder_in_type(ty) {
            self.dependent.insert(surface);
        }
    }

    /// Hoist one runtime value Vue moves out of setup. A value naming a
    /// binder parameter is rendered over the binder and reaches `surface`.
    /// `contextual` is the type Vue checks the value against in place; the
    /// hoisted value `satisfies` it so its literal members (a `required:
    /// true`) keep their literal types instead of widening. `call` is the
    /// macro's call.
    fn hoist(
        &mut self,
        name: String,
        expression: &Expression<'_>,
        (surface, call): (PublicSurface, SourceRange),
        contextual: Option<&str>,
    ) {
        let text = self.text(expression.span());
        let authored = vec![Mark::repeats(
            0,
            text.len() as u32,
            range(expression.span(), self.base),
        )];
        let content = self.content;
        self.hoist_scanned(
            name,
            (text, authored),
            (surface, call),
            contextual,
            |refs| {
                verter_parser::oxc_parse::with_span_stack(content, expression.span(), || {
                    refs.visit_expression(expression)
                });
            },
        );
    }

    /// Hoist a text with its authored parts, whose binder and
    /// literal-constant references `scan` visits.
    fn hoist_scanned(
        &mut self,
        name: String,
        (text, authored): (String, Vec<Mark>),
        (surface, call): (PublicSurface, SourceRange),
        contextual: Option<&str>,
        scan: impl FnOnce(&mut ValueRefs<'_, '_>),
    ) {
        let mut refs = ValueRefs {
            binder_names: self.binder_names,
            scoping: self.macros.scoping,
            literal_consts: self.literal_consts,
            generic: false,
            consts: Vec::new(),
        };
        scan(&mut refs);
        let generic = refs.generic;
        self.used_consts.extend(refs.consts);
        if generic {
            self.dependent.insert(surface);
        }
        let (text, authored) = match contextual {
            Some(contextual) => (
                format!("({text}) satisfies {contextual}"),
                authored.into_iter().map(|mark| mark.shifted(1)).collect(),
            ),
            None => (text, authored),
        };
        self.contract.hoisted.retain(|value| value.name != name);
        self.contract.hoisted.push(HoistedValue {
            name,
            text,
            authored,
            stands_for: surface.construct(call),
            generic,
        });
    }

    fn declared(&mut self, call: &CallExpression<'_>, surface: PublicSurface) -> DeclaredSurface {
        let defaults = match self.pending_defaults.take() {
            Some((span, defaults))
                if surface == PublicSurface::Props
                    && span.start <= call.span.start
                    && call.span.end <= span.end =>
            {
                Some(defaults)
            }
            other => {
                self.pending_defaults = other;
                None
            }
        };
        if let Some(ty) = call.type_arguments.as_ref().and_then(|a| a.params.first()) {
            self.note_binder(surface, ty);
            if surface == PublicSurface::Props {
                let defaulted = defaults
                    .as_ref()
                    .and_then(|d| d.keys.clone())
                    .unwrap_or_default();
                // Open default keys make nothing omissible: Vue merges them
                // at runtime and keeps every authored `required`.
                let requirement = self.locals.requirement_of_type(ty, &defaulted);
                self.requirement = self.requirement.join(requirement);
                self.contract.props_defaults = defaults;
            }
            let expression = range(ty.span(), self.base);
            let text = self.text(ty.span());
            return DeclaredSurface::TypeArgument { expression, text };
        }
        let Some(argument) = call.arguments.first().and_then(|a| a.as_expression()) else {
            return DeclaredSurface::None;
        };
        if let Expression::ArrayExpression(array) = argument {
            let names: Option<Vec<String>> = array
                .elements
                .iter()
                .map(|element| match element {
                    ArrayExpressionElement::StringLiteral(literal) => {
                        Some(literal.value.to_string())
                    }
                    _ => None,
                })
                .collect();
            if let Some(names) = names {
                let ranges = array
                    .elements
                    .iter()
                    .map(|element| range(element.span(), self.base))
                    .collect();
                return DeclaredSurface::RuntimeNames { names, ranges };
            }
        }
        let (hoisted, contextual) = if surface == PublicSurface::Props {
            let requirement = match argument {
                Expression::ObjectExpression(object) => runtime_props_requirement(object),
                _ => PropsRequirement::Undetermined,
            };
            self.requirement = self.requirement.join(requirement);
            (
                RUNTIME_PROPS,
                Some("import(\"vue\").ComponentObjectPropsOptions"),
            )
        } else {
            (RUNTIME_EMITS, None)
        };
        let macro_call = range(call.span, self.base);
        self.hoist(
            hoisted.to_string(),
            argument,
            (surface, macro_call),
            contextual,
        );
        let expression = range(argument.span(), self.base);
        let text = self.text(argument.span());
        DeclaredSurface::RuntimeOptions { expression, text }
    }

    /// `withDefaults(defineProps<T>(), defaults)`: record the defaults for
    /// the wrapped `defineProps`.
    fn with_defaults(&mut self, call: &CallExpression<'_>) {
        let mut arguments = call.arguments.iter().filter_map(|a| a.as_expression());
        let (Some(props), Some(defaults)) = (arguments.next(), arguments.next()) else {
            return;
        };
        self.pending_defaults = Some((
            props.span(),
            PropsDefaults {
                expression: range(defaults.span(), self.base),
                keys: static_default_keys(defaults),
            },
        ));
    }

    fn model(&mut self, call: &CallExpression<'_>) {
        let ordinal = self.contract.models.len();
        let mut name = "modelValue".to_string();
        // Vue reads a leading string literal as the name; the next argument
        // is the options.
        let mut arguments = call.arguments.iter().filter_map(|a| a.as_expression());
        let mut options = arguments.next();
        if let Some(Expression::StringLiteral(literal)) = options {
            name = literal.value.to_string();
            options = arguments.next();
        }
        let macro_call = range(call.span, self.base);
        let required = options.map_or(PropsRequirement::Optional, |options| {
            self.model_required(ordinal, options, macro_call)
        });
        let type_arguments = call.type_arguments.as_ref().map(|a| &a.params);
        let mut authored_type = |index: usize| {
            type_arguments
                .and_then(|params| params.get(index))
                .map(|ty| {
                    self.note_binder(PublicSurface::Models, ty);
                    self.text(ty.span())
                })
        };
        let value_type = authored_type(0);
        let modifiers_type = model_modifiers_record(authored_type(1).as_deref());
        let value_type_range = type_arguments
            .and_then(|params| params.first())
            .map(|ty| range(ty.span(), self.base));
        self.requirement = self.requirement.join(required);
        self.contract.models.push(PublicModel {
            name,
            value_type,
            value_type_range,
            modifiers_type,
            required,
            call: macro_call,
        });
    }

    /// The `required` option of one model's options. A literal flag is read
    /// directly; otherwise the value, or the options members that decide it,
    /// are hoisted so TypeScript reads `required` from their type.
    fn model_required(
        &mut self,
        ordinal: usize,
        options: &Expression<'_>,
        call: SourceRange,
    ) -> PropsRequirement {
        let Some(object) = options_object(options) else {
            self.hoist(
                format!("{MODEL_OPTIONS}{ordinal}"),
                options,
                (PublicSurface::Models, call),
                None,
            );
            return PropsRequirement::Undetermined;
        };
        match required_decider(object) {
            None => PropsRequirement::Optional,
            Some(ObjectPropertyKind::ObjectProperty(property)) => {
                match literal_boolean(&property.value) {
                    Some(true) => PropsRequirement::Required,
                    Some(false) => PropsRequirement::Optional,
                    None => {
                        self.hoist(
                            format!("{MODEL_REQUIRED}{ordinal}"),
                            &property.value,
                            (PublicSurface::Models, call),
                            None,
                        );
                        PropsRequirement::Undetermined
                    }
                }
            }
            Some(ObjectPropertyKind::SpreadProperty(_)) => {
                // Only spreads and `required` members decide the flag; the
                // rest (`get` / `set` may close over setup) stay in setup.
                let deciding: Vec<&ObjectPropertyKind<'_>> = object
                    .properties
                    .iter()
                    .filter(|property| decides_required(property))
                    .collect();
                let mut members = "{ ".to_owned();
                let mut authored = Vec::new();
                for (index, property) in deciding.iter().enumerate() {
                    if index > 0 {
                        members.push_str(", ");
                    }
                    let start = members.len() as u32;
                    members.push_str(&self.text(property.span()));
                    authored.push(Mark::repeats(
                        start,
                        members.len() as u32,
                        range(property.span(), self.base),
                    ));
                }
                members.push_str(" }");
                let content = self.content;
                self.hoist_scanned(
                    format!("{MODEL_OPTIONS}{ordinal}"),
                    (members, authored),
                    (PublicSurface::Models, call),
                    Some("{ readonly required?: boolean; readonly [key: string]: unknown }"),
                    |refs| {
                        for property in deciding {
                            verter_parser::oxc_parse::with_span_stack(
                                content,
                                property.span(),
                                || refs.visit_object_property_kind(property),
                            );
                        }
                    },
                );
                PropsRequirement::Undetermined
            }
        }
    }

    fn expose(&mut self, call: &CallExpression<'_>) {
        let argument = call.arguments.first().and_then(|a| a.as_expression());
        self.contract.expose_argument = argument.map(|argument| self.text(argument.span()));
        self.contract.expose_callee = Some(range(call.callee.span(), self.base));
        let expose = &mut self.contract.expose;
        expose.call = Some(range(call.span, self.base));
        let Some(argument) = argument else {
            return;
        };
        let Expression::ObjectExpression(object) = argument else {
            expose.open = true;
            return;
        };
        for property in &object.properties {
            let named = match property {
                ObjectPropertyKind::ObjectProperty(property) if !property.computed => {
                    static_key(&property.key).map(|name| (name, property.key.span()))
                }
                _ => None,
            };
            match named {
                Some((name, span)) => {
                    if !expose.members.iter().any(|member| member.name == name) {
                        expose.members.push(ExposedMember {
                            name,
                            span: range(span, self.base),
                        });
                    }
                }
                None => expose.open = true,
            }
        }
    }

    fn capture(&mut self, call: &CallExpression<'_>, name: &str) {
        match name {
            "defineProps" => {
                self.contract.calls.props = Some(range(call.span, self.base));
                self.contract.props = self.declared(call, PublicSurface::Props);
            }
            "defineEmits" => {
                self.contract.calls.emits = Some(range(call.span, self.base));
                self.contract.emits = self.declared(call, PublicSurface::Events);
            }
            "defineSlots" => {
                self.contract.calls.slots = Some(range(call.span, self.base));
                if let Some(ty) = call.type_arguments.as_ref().and_then(|a| a.params.first()) {
                    self.note_binder(PublicSurface::Slots, ty);
                    self.contract.slots = Some(self.text(ty.span()));
                    self.contract.slots_range = Some(range(ty.span(), self.base));
                }
            }
            "defineModel" => self.model(call),
            "defineExpose" => self.expose(call),
            "withDefaults" => self.with_defaults(call),
            "defineOptions" => {
                if let Some(Expression::ObjectExpression(object)) =
                    call.arguments.first().and_then(|a| a.as_expression())
                {
                    apply_static_options(object, &mut self.contract.options);
                }
            }
            _ => {}
        }
    }
}

impl<'a> Visit<'a> for PublicCollector<'_, '_> {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.depth += 1;
        walk::walk_function(self, it, flags);
        self.depth -= 1;
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.depth += 1;
        walk::walk_arrow_function_expression(self, it);
        self.depth -= 1;
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        self.depth += 1;
        walk::walk_class(self, it);
        self.depth -= 1;
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Some(name) = self.macros.resolve(it, self.depth) {
            self.capture(it, name);
        }
        walk::walk_call_expression(self, it);
    }
}

impl crate::framework_common::vue_projection_backend::VueProjectionProduct
    for VuePublicConstructorContract
{
    fn project(
        backend: &crate::framework_common::vue_projection_backend::VueProjectionBackend,
        input: &crate::framework_common::vue_projection_backend::VueProductInput<'_>,
    ) -> Result<Self, super::script_setup::SetupProjectionRefusal> {
        backend.public_constructor(input.source, input.artifact)
    }
}
