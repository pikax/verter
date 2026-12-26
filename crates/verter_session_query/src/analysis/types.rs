//! Owned analysis records shared by the parser front-end, the semantic engine and the session:
//! hashes, declaration identities, binding and macro records, module references and the
//! per-file analysis carriers built from them.

use sha2::{Digest, Sha256};
use verter_analyzer_mint::MemberListAnchorMint;
use verter_span::Span;
use verter_type_expr::facts::ResolvedLocalShape;
use verter_type_expr::locators::MacroPayloadLocator;
use verter_type_expr::{DeclBindingKey, TopLevelOwnerId, TopLevelOwnerKind, TypeExprScope};

/// Truncated SHA-256 hash (first 16 bytes). Used for content-based change detection.
pub type Hash16 = [u8; 16];

/// A globally unique, deterministic identifier for a type or value declaration.
///
/// Composed of a canonical file ID and a declaration name, making it stable
/// across re-analyses of the same source and unique across the workspace.
///
/// Used as `symbol_id` in `ResolutionNodeKey` for the resolver's node cache.
///
/// # Format
///
/// String representation: `{canonical_id}#{name}`
///
/// For file-level references (e.g., default export of a Vue SFC):
/// `{canonical_id}#*`
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StableDeclarationId {
    canonical_id: String,
    owner: TopLevelOwnerId,
    name: String,
}

impl StableDeclarationId {
    /// Create a stable declaration ID for a named declaration in a file.
    pub fn new(canonical_id: &str, name: &str) -> Self {
        Self::new_in_owner(canonical_id, TopLevelOwnerId::ordinary_file(), name)
    }

    /// Create a stable declaration ID in an explicit top-level lexical owner.
    pub fn new_in_owner(canonical_id: &str, owner: TopLevelOwnerId, name: &str) -> Self {
        Self {
            canonical_id: canonical_id.to_string(),
            owner,
            name: name.to_string(),
        }
    }

    /// Create a stable declaration ID for a file-level reference (e.g., default export).
    pub fn for_file(canonical_id: &str) -> Self {
        Self {
            canonical_id: canonical_id.to_string(),
            owner: TopLevelOwnerId::ordinary_file(),
            name: "*".to_string(),
        }
    }

    /// The canonical file path.
    pub fn canonical_id(&self) -> &str {
        &self.canonical_id
    }

    /// The declaration name within the file (`"*"` for file-level references).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Top-level lexical owner within the canonical file.
    pub const fn owner(&self) -> TopLevelOwnerId {
        self.owner
    }

    /// Whether this is a file-level reference rather than a named declaration.
    pub fn is_file_level(&self) -> bool {
        self.name == "*"
    }

    /// Convert to the string representation used as `ResolutionNodeKey.symbol_id`.
    pub fn to_symbol_id(&self) -> String {
        if self.owner == TopLevelOwnerId::ordinary_file() {
            return format!("{}#{}", self.canonical_id, self.name);
        }
        let kind = match self.owner.kind() {
            TopLevelOwnerKind::Module => 'm',
            TopLevelOwnerKind::Instance => 'i',
            TopLevelOwnerKind::Frontmatter => 'f',
        };
        format!(
            "{}#@{}{:x}#{}",
            self.canonical_id,
            kind,
            self.owner.ordinal(),
            self.name
        )
    }

    /// Parse a `symbol_id` string back into a `StableDeclarationId`.
    ///
    /// Returns `None` if the string doesn't contain `#`.
    pub fn from_symbol_id(symbol_id: &str) -> Option<Self> {
        if let Some((canonical_id, encoded)) = symbol_id.rsplit_once("#@") {
            let (owner, name) = encoded.split_once('#')?;
            let kind = owner.get(..1)?;
            let ordinal = owner.get(1..)?;
            let ordinal = u32::from_str_radix(ordinal, 16).ok()?;
            let owner = match kind {
                "m" => TopLevelOwnerId::module(ordinal),
                "i" => TopLevelOwnerId::instance(ordinal),
                "f" => TopLevelOwnerId::frontmatter(ordinal),
                _ => return None,
            };
            return Some(Self::new_in_owner(canonical_id, owner, name));
        }
        let (canonical_id, name) = symbol_id.rsplit_once('#')?;
        Some(Self::new(canonical_id, name))
    }
}

impl std::fmt::Display for StableDeclarationId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_symbol_id())
    }
}

/// Kind of declaration in the local namespace.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub enum LocalDeclarationKind {
    /// Type-only: `interface Foo`, `type Foo = ...`
    Type,
    /// Value-only: `const foo`, `function foo()`, `let foo`
    Value,
    /// Both type and value: `class Foo {}`, `enum Foo {}`
    TypeAndValue,
}

/// A local declaration entry in the analysis snapshot.
///
/// Represents a single type or value declaration in a file's top-level scope.
/// Used by the resolver to construct stable cross-file declaration identifiers
/// and to detect when a declaration's content has changed.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct LocalDeclarationEntry {
    /// Declaration name.
    pub name: String,
    /// Top-level lexical owner of the declaration.
    #[serde(default)]
    pub owner: TopLevelOwnerId,
    /// Whether this is a type, value, or both.
    pub kind: LocalDeclarationKind,
    /// Content hash of the declaration body. Changes when the declaration text changes.
    pub content_hash: Hash16,
    /// SFC-absolute span of the full declaration.
    pub span: Span,
    /// SFC-absolute span of the declared name.
    #[serde(default)]
    pub name_span: Span,
}

/// Compute a truncated SHA-256 hash (first 16 bytes).
///
/// Used for export signature fingerprinting (cross-file change detection).
/// SHA-256 provides deterministic, collision-resistant hashes across builds.
pub fn hash_16(data: &[u8]) -> Hash16 {
    let digest = Sha256::digest(data);
    let mut out = [0u8; 16];
    out.copy_from_slice(&digest[..16]);
    out
}

bitflags::bitflags! {
    /// Bitwise flags for O(1) queries on analysis results.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub struct AnalysisFlags: u32 {
        const ASYNC_SETUP             = 1 << 0;
        const HAS_DEFINE_PROPS        = 1 << 1;
        const HAS_DEFINE_EMITS        = 1 << 2;
        const HAS_DEFINE_MODEL        = 1 << 3;
        const HAS_DEFINE_EXPOSE       = 1 << 4;
        const HAS_DEFINE_OPTIONS      = 1 << 5;
        const HAS_DEFINE_SLOTS        = 1 << 6;
        const HAS_WITH_DEFAULTS       = 1 << 7;
        const HAS_TYPE_BASED_PROPS    = 1 << 8;
        const HAS_TYPE_BASED_EMITS    = 1 << 9;
        const HAS_TYPE_BASED_MODEL    = 1 << 10;
        const HAS_REACTIVE_STATE      = 1 << 11;
        const HAS_COMPUTED            = 1 << 12;
        const HAS_WATCHERS            = 1 << 13;
        const HAS_LIFECYCLE_HOOKS     = 1 << 14;
        const HAS_PROVIDE             = 1 << 15;
        const HAS_INJECT              = 1 << 16;
        const HAS_EXTERNAL_TYPE_DEPS  = 1 << 17;
        const HAS_INHERIT_ATTRS_FALSE = 1 << 18;
        const HAS_OPTIONS_API         = 1 << 19;
        const HAS_STORE_USAGE         = 1 << 20;
        const HAS_STORE_DEFINITION    = 1 << 21;
        /// Set when the analyzed file declares a `TSInterfaceDeclaration`
        /// named exactly `AppConfig`. Covers top-level, exported,
        /// default-exported, and nested-inside-`declare module`/`declare
        /// global` cases. Used by the `AppConfigNoOverrideProofDb`
        /// production producer (Track 2.4) to short-circuit the proof
        /// for files that cannot contribute an override.
        const DECLARES_INTERFACE_APP_CONFIG = 1 << 22;
    }
}

/// A Vue compiler macro call found inside a nested scope (not at the root level of `<script setup>`).
/// These are invalid — macros like `defineProps`, `defineEmits`, etc. must be at the top level.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct NestedMacroCall {
    /// The macro name as written in source (e.g., `"defineProps"`).
    pub name: String,
    /// SFC-absolute byte span of the call expression.
    pub span: Span,
}

/// A single import declaration extracted from a script block.
#[derive(Debug, Clone, PartialEq, Eq, verter_retention::heap_size::HeapSize)]
pub struct AnalyzedImport {
    /// The import source specifier (e.g., "./types", "vue", "@/utils").
    pub source: String,
    /// Top-level lexical owner of the import declaration.
    pub owner: TopLevelOwnerId,
    /// Whether this is `import type { ... }` (declaration-level type-only).
    pub is_type_only: bool,
    /// Individual bindings imported.
    pub bindings: Vec<AnalyzedImportBinding>,
    /// SFC-absolute byte span of the import declaration.
    pub span: Span,
    /// Canonical file ID resolved by the host (None during standalone analysis).
    /// Populated by verter_session after path resolution for cross-file go-to-definition.
    pub resolved_canonical_id: Option<String>,
}

/// Syntax form that introduced a module reference.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
pub enum ModuleReferenceSyntax {
    StaticImport,
    ExportFrom,
    DynamicImport,
    RequireCall,
}

/// Runtime resolution semantics for a module reference.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
pub enum ModuleReferenceSemantics {
    Import,
    Require,
}

/// Whether the module reference can be resolved statically.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
pub enum ModuleReferenceAnalyzability {
    Exact,
    FiniteSet,
    UnknownDynamic,
}

/// A module reference extracted from script content.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzedModuleReference {
    /// Syntax form that introduced the reference.
    pub syntax: ModuleReferenceSyntax,
    /// Runtime resolution semantics (`import` vs `require`).
    pub semantics: ModuleReferenceSemantics,
    /// Whether the site was declaration-level type-only.
    pub is_type_only: bool,
    /// SFC-absolute span of the containing statement or call expression.
    pub span: Span,
    /// SFC-absolute span of the module specifier expression.
    pub expr_span: Span,
    /// Raw source text for the specifier expression.
    pub raw_text: String,
    /// Exact resolved literal when statically known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub literal_specifier: Option<String>,
    /// Finite set of candidate literals when the site can be narrowed to a union.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub finite_specifiers: Vec<String>,
    /// Static prefix, if any, for dynamic sites such as ``import(`foo-${bar}`)``.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub static_prefix: Option<String>,
    /// Static analyzability classification.
    pub analyzability: ModuleReferenceAnalyzability,
}

impl serde::Serialize for AnalyzedImport {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let count = 6 + usize::from(self.resolved_canonical_id.is_some());
        let mut s = serializer.serialize_struct("AnalyzedImport", count)?;
        s.serialize_field("source", &self.source)?;
        s.serialize_field("owner", &self.owner)?;
        s.serialize_field("isTypeOnly", &self.is_type_only)?;
        s.serialize_field("bindings", &self.bindings)?;
        s.serialize_field("spanStart", &self.span.start)?;
        s.serialize_field("spanEnd", &self.span.end)?;
        if self.resolved_canonical_id.is_some() {
            s.serialize_field("resolvedCanonicalId", &self.resolved_canonical_id)?;
        }
        s.end()
    }
}

impl<'de> serde::Deserialize<'de> for AnalyzedImport {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Wire {
            source: String,
            #[serde(default)]
            owner: TopLevelOwnerId,
            is_type_only: bool,
            bindings: Vec<AnalyzedImportBinding>,
            #[serde(default)]
            span_start: u32,
            #[serde(default)]
            span_end: u32,
            #[serde(default)]
            resolved_canonical_id: Option<String>,
        }
        let w = Wire::deserialize(deserializer)?;
        Ok(Self {
            source: w.source,
            owner: w.owner,
            is_type_only: w.is_type_only,
            bindings: w.bindings,
            span: Span::new(w.span_start, w.span_end),
            resolved_canonical_id: w.resolved_canonical_id,
        })
    }
}

/// A single specifier within an import declaration (e.g., `Foo` in `import { Foo } from "bar"`).
#[derive(Debug, Clone, PartialEq, Eq, verter_retention::heap_size::HeapSize)]
pub struct AnalyzedImportBinding {
    /// Local binding name as used in the script.
    pub name: String,
    /// Import syntax kind (`named`, `default`, `namespace`).
    pub kind: ImportBindingKind,
    /// Imported/exported name for this binding when applicable.
    /// For default imports this is `"default"`.
    pub imported_name: Option<String>,
    /// Whether this specifier is type-only (`import { type Foo }`).
    pub is_type_only: bool,
    /// Vue API classification if the import source is 'vue'.
    pub vue_api: Option<VueApiClassification>,
    /// SFC-absolute byte span of the specifier name.
    pub span: Span,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub enum ImportBindingKind {
    Named,
    Default,
    Namespace,
}

impl serde::Serialize for AnalyzedImportBinding {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut s = serializer.serialize_struct("AnalyzedImportBinding", 7)?;
        s.serialize_field("name", &self.name)?;
        s.serialize_field("kind", &self.kind)?;
        s.serialize_field("importedName", &self.imported_name)?;
        s.serialize_field("isTypeOnly", &self.is_type_only)?;
        s.serialize_field("vueApi", &self.vue_api)?;
        s.serialize_field("spanStart", &self.span.start)?;
        s.serialize_field("spanEnd", &self.span.end)?;
        s.end()
    }
}

impl<'de> serde::Deserialize<'de> for AnalyzedImportBinding {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Wire {
            name: String,
            #[serde(default)]
            kind: Option<ImportBindingKind>,
            #[serde(default)]
            imported_name: Option<String>,
            is_type_only: bool,
            vue_api: Option<VueApiClassification>,
            #[serde(default)]
            span_start: u32,
            #[serde(default)]
            span_end: u32,
        }
        let w = Wire::deserialize(deserializer)?;
        Ok(Self {
            name: w.name,
            kind: w.kind.unwrap_or(ImportBindingKind::Named),
            imported_name: w.imported_name,
            is_type_only: w.is_type_only,
            vue_api: w.vue_api,
            span: Span::new(w.span_start, w.span_end),
        })
    }
}

/// Rich classification of Vue imports.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
pub enum VueApiClassification {
    // Reactivity
    Ref,
    ShallowRef,
    Reactive,
    ShallowReactive,
    Computed,
    ToRef,
    ToRefs,
    CustomRef,
    TriggerRef,
    Readonly,
    ShallowReadonly,
    // Lifecycle
    OnMounted,
    OnUnmounted,
    OnBeforeMount,
    OnBeforeUnmount,
    OnUpdated,
    OnBeforeUpdate,
    OnActivated,
    OnDeactivated,
    OnErrorCaptured,
    OnRenderTracked,
    OnRenderTriggered,
    OnServerPrefetch,
    // Watchers
    Watch,
    WatchEffect,
    WatchPostEffect,
    WatchSyncEffect,
    // Dependency injection
    Provide,
    Inject,
    // Template utils
    UseSlots,
    UseAttrs,
    UseTemplateRef,
    UseId,
    // Instance
    GetCurrentInstance,
    NextTick,
    // Model helper (Vue 3.4+)
    UseModel,
    // Watcher cleanup (Vue 3.5+)
    OnWatcherCleanup,
    // DI utility (Vue 3.3+)
    HasInjectionContext,
    // Macros
    DefineProps,
    DefineEmits,
    DefineModel,
    DefineExpose,
    DefineOptions,
    DefineSlots,
    WithDefaults,
    // Component helpers
    DefineComponent,
    DefineAsyncComponent,
    // Other known APIs
    H,
    CreateApp,
    CreateSSRApp,
    // Unknown Vue export
    Other,
}

/// A Vue API function call site found in the script.
/// Tracks calls like `onMounted(cb)`, `watch(source, cb)`, `provide(key, val)`, etc.
#[derive(Debug, Clone, PartialEq, Eq, verter_retention::heap_size::HeapSize)]
pub struct VueApiCallSite {
    /// Which Vue API was called.
    pub api: VueApiClassification,
    /// SFC-absolute byte span of the call expression.
    pub span: Span,
    /// First string argument value, if available (e.g., for `useTemplateRef('foo')`).
    pub arg_value: Option<String>,
    /// Whether the call has type parameters (e.g., `ref<string>()`).
    pub has_type_params: bool,
    /// Whether the first function argument is an async function/arrow.
    /// Used by `no-async-in-computed` rule.
    pub is_async_callback: bool,
    /// Callback parameters with inferred types (e.g., `watch(x, (val) => ...)` → `val: number`).
    pub callback_params: Vec<VueApiCallbackParam>,
}

/// A parameter from a Vue API callback function, with an optionally inferred type.
///
/// Examples:
/// - `watch(countRef, (val, old) => ...)` → `val: number`, `old: number`
/// - `onMounted(() => ...)` → no params
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct VueApiCallbackParam {
    /// Parameter name.
    pub name: String,
    /// SFC-absolute byte span of the parameter name.
    pub span: Span,
    /// Inferred type string (e.g., "number" from unwrapping `Ref<number>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inferred_type: Option<String>,
}

impl serde::Serialize for VueApiCallSite {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let count = 3
            + usize::from(self.arg_value.is_some())
            + usize::from(self.has_type_params)
            + usize::from(self.is_async_callback)
            + usize::from(!self.callback_params.is_empty());
        let mut s = serializer.serialize_struct("VueApiCallSite", count)?;
        s.serialize_field("api", &self.api)?;
        s.serialize_field("spanStart", &self.span.start)?;
        s.serialize_field("spanEnd", &self.span.end)?;
        if self.arg_value.is_some() {
            s.serialize_field("argValue", &self.arg_value)?;
        }
        if self.has_type_params {
            s.serialize_field("hasTypeParams", &self.has_type_params)?;
        }
        if self.is_async_callback {
            s.serialize_field("isAsyncCallback", &self.is_async_callback)?;
        }
        if !self.callback_params.is_empty() {
            s.serialize_field("callbackParams", &self.callback_params)?;
        }
        s.end()
    }
}

impl<'de> serde::Deserialize<'de> for VueApiCallSite {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Wire {
            api: VueApiClassification,
            span_start: u32,
            span_end: u32,
            #[serde(default)]
            arg_value: Option<String>,
            #[serde(default)]
            has_type_params: bool,
            #[serde(default)]
            is_async_callback: bool,
            #[serde(default)]
            callback_params: Vec<VueApiCallbackParam>,
        }
        let w = Wire::deserialize(deserializer)?;
        Ok(Self {
            api: w.api,
            span: Span::new(w.span_start, w.span_end),
            arg_value: w.arg_value,
            has_type_params: w.has_type_params,
            is_async_callback: w.is_async_callback,
            callback_params: w.callback_params,
        })
    }
}

/// Discriminant for DOM query API types.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
pub enum DomQueryKind {
    QuerySelector,
    QuerySelectorAll,
    GetElementById,
    GetElementsByClassName,
}

impl DomQueryKind {
    /// Closed universe of independently selectable DOM-query routes.
    pub const ALL: [Self; 4] = [
        Self::QuerySelector,
        Self::QuerySelectorAll,
        Self::GetElementById,
        Self::GetElementsByClassName,
    ];

    /// Get the JavaScript method name.
    pub const fn display_name(&self) -> &'static str {
        match self {
            Self::QuerySelector => "querySelector",
            Self::QuerySelectorAll => "querySelectorAll",
            Self::GetElementById => "getElementById",
            Self::GetElementsByClassName => "getElementsByClassName",
        }
    }
}

impl VueApiClassification {
    /// Check if this API is a lifecycle hook.
    pub const fn is_lifecycle(&self) -> bool {
        matches!(
            self,
            Self::OnMounted
                | Self::OnUnmounted
                | Self::OnBeforeMount
                | Self::OnBeforeUnmount
                | Self::OnUpdated
                | Self::OnBeforeUpdate
                | Self::OnActivated
                | Self::OnDeactivated
                | Self::OnErrorCaptured
                | Self::OnRenderTracked
                | Self::OnRenderTriggered
                | Self::OnServerPrefetch
        )
    }

    /// Check if this API is a watcher.
    pub const fn is_watcher(&self) -> bool {
        matches!(
            self,
            Self::Watch | Self::WatchEffect | Self::WatchPostEffect | Self::WatchSyncEffect
        )
    }

    /// Check if this API requires synchronous setup context.
    pub const fn requires_sync_context(&self) -> bool {
        self.is_lifecycle() || self.is_watcher() || matches!(self, Self::Provide | Self::Inject)
    }

    /// Get the Vue API function name as it appears in source code.
    pub const fn display_name(&self) -> &'static str {
        match self {
            Self::Ref => "ref",
            Self::ShallowRef => "shallowRef",
            Self::Reactive => "reactive",
            Self::ShallowReactive => "shallowReactive",
            Self::Computed => "computed",
            Self::ToRef => "toRef",
            Self::ToRefs => "toRefs",
            Self::CustomRef => "customRef",
            Self::TriggerRef => "triggerRef",
            Self::Readonly => "readonly",
            Self::ShallowReadonly => "shallowReadonly",
            Self::OnMounted => "onMounted",
            Self::OnUnmounted => "onUnmounted",
            Self::OnBeforeMount => "onBeforeMount",
            Self::OnBeforeUnmount => "onBeforeUnmount",
            Self::OnUpdated => "onUpdated",
            Self::OnBeforeUpdate => "onBeforeUpdate",
            Self::OnActivated => "onActivated",
            Self::OnDeactivated => "onDeactivated",
            Self::OnErrorCaptured => "onErrorCaptured",
            Self::OnRenderTracked => "onRenderTracked",
            Self::OnRenderTriggered => "onRenderTriggered",
            Self::OnServerPrefetch => "onServerPrefetch",
            Self::Watch => "watch",
            Self::WatchEffect => "watchEffect",
            Self::WatchPostEffect => "watchPostEffect",
            Self::WatchSyncEffect => "watchSyncEffect",
            Self::Provide => "provide",
            Self::Inject => "inject",
            Self::UseSlots => "useSlots",
            Self::UseAttrs => "useAttrs",
            Self::UseTemplateRef => "useTemplateRef",
            Self::UseId => "useId",
            Self::GetCurrentInstance => "getCurrentInstance",
            Self::NextTick => "nextTick",
            Self::UseModel => "useModel",
            Self::OnWatcherCleanup => "onWatcherCleanup",
            Self::HasInjectionContext => "hasInjectionContext",
            Self::DefineProps => "defineProps",
            Self::DefineEmits => "defineEmits",
            Self::DefineModel => "defineModel",
            Self::DefineExpose => "defineExpose",
            Self::DefineOptions => "defineOptions",
            Self::DefineSlots => "defineSlots",
            Self::WithDefaults => "withDefaults",
            Self::DefineComponent => "defineComponent",
            Self::DefineAsyncComponent => "defineAsyncComponent",
            Self::H => "h",
            Self::CreateApp => "createApp",
            Self::CreateSSRApp => "createSSRApp",
            Self::Other => "unknown",
        }
    }
}

/// Granular reactivity classification of a binding.
/// Distinguishes ref-like (needs `.value`) from reactive-like (direct property access).
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub enum ReactivityKind {
    /// Not reactive: const literal, function, class, plain const.
    #[default]
    None,
    /// Ref-like: `ref()`, `shallowRef()`, `customRef()`, `toRef()` — needs `.value` unwrap.
    Ref,
    /// Computed: `computed()` — needs `.value` unwrap, read-only.
    Computed,
    /// Reactive-like: `reactive()`, `shallowReactive()` — direct property access.
    Reactive,
    /// Composable return: `useSomething()` — may or may not be ref.
    MaybeRef,
    /// Mutable: `let` binding — reassignable.
    Mutable,
}

/// A top-level variable, function, or class binding declared in the script block.
#[derive(Debug, Clone, PartialEq, Eq, verter_retention::heap_size::HeapSize)]
pub struct AnalyzedBinding {
    /// Binding name as declared in source.
    pub name: String,
    /// Declaration kind (`const`, `let`, `function`, etc.).
    pub kind: AnalyzedBindingKind,
    /// Whether the binding holds reactive state (e.g., initialized via `ref()` or `reactive()`).
    pub is_reactive: bool,
    /// Granular reactivity classification (replaces `is_reactive` semantically).
    pub reactivity_kind: ReactivityKind,
    /// TypeScript type annotation from the AST (e.g., `"Ref<number>"`).
    pub type_annotation: Option<String>,
    /// What expression created this binding, if classifiable.
    pub initializer: Option<BindingInitializer>,
    /// SFC-absolute byte span of the binding name.
    pub span: Span,
    /// Whether this binding is referenced elsewhere in the script body
    /// (not counting its own declaration).
    pub used_in_script: bool,
    /// Whether this binding is referenced in a style block's `v-bind()`.
    pub used_in_style: bool,
}

impl serde::Serialize for AnalyzedBinding {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let count = 9 + usize::from(self.type_annotation.is_some());
        let mut s = serializer.serialize_struct("AnalyzedBinding", count)?;
        s.serialize_field("name", &self.name)?;
        s.serialize_field("kind", &self.kind)?;
        s.serialize_field("isReactive", &self.is_reactive)?;
        s.serialize_field("reactivityKind", &self.reactivity_kind)?;
        if self.type_annotation.is_some() {
            s.serialize_field("typeAnnotation", &self.type_annotation)?;
        }
        s.serialize_field("initializer", &self.initializer)?;
        s.serialize_field("spanStart", &self.span.start)?;
        s.serialize_field("spanEnd", &self.span.end)?;
        s.serialize_field("usedInScript", &self.used_in_script)?;
        s.serialize_field("usedInStyle", &self.used_in_style)?;
        s.end()
    }
}

impl<'de> serde::Deserialize<'de> for AnalyzedBinding {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Wire {
            name: String,
            kind: AnalyzedBindingKind,
            is_reactive: bool,
            #[serde(default)]
            reactivity_kind: ReactivityKind,
            #[serde(default)]
            type_annotation: Option<String>,
            initializer: Option<BindingInitializer>,
            #[serde(default)]
            span_start: u32,
            #[serde(default)]
            span_end: u32,
            #[serde(default)]
            used_in_script: bool,
            #[serde(default)]
            used_in_style: bool,
        }
        let w = Wire::deserialize(deserializer)?;
        Ok(Self {
            name: w.name,
            kind: w.kind,
            is_reactive: w.is_reactive,
            reactivity_kind: w.reactivity_kind,
            type_annotation: w.type_annotation,
            initializer: w.initializer,
            span: Span::new(w.span_start, w.span_end),
            used_in_script: w.used_in_script,
            used_in_style: w.used_in_style,
        })
    }
}

/// Tracks what function/expression created a binding.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub enum BindingInitializer {
    /// Created by a function call: `const x = foo()`
    FunctionCall {
        callee: String,
        callee_import_source: Option<String>,
        vue_api: Option<VueApiClassification>,
        /// When the call is `defineAsyncComponent(() => import('./X.vue'))`
        /// (`vue_api == DefineAsyncComponent`), the statically-resolvable
        /// dynamic-import specifier of the wrapped component carrier
        /// (`"./X.vue"`). `None` for every other call, and for an async
        /// component whose import target is not a single static literal.
        /// Carries the carrier-linkage source so the template converter can
        /// link a `<X>` tag bound to this binding to its `.vue` carrier.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        async_component_source: Option<String>,
        /// Whether THIS binding name is bound to the call's WHOLE result
        /// (`const c = useCounter()`), as opposed to one destructured member of
        /// it (`const { count } = useCounter()`).
        ///
        /// Every destructured leaf name clones the same declarator initializer,
        /// so without this flag the two forms are indistinguishable downstream.
        /// A whole-return type answer (the callee's authored return
        /// annotation) describes the whole call result and says nothing about
        /// an individual member, so a consumer that refines a binding from the
        /// callee's return type must gate on it. `false` is the fail-closed
        /// value: no refinement.
        #[serde(default)]
        binds_whole_call_result: bool,
    },
    /// Created by calling a member of a named value: `const x = ns.foo()`.
    MemberCall {
        object: String,
        property: String,
        /// Whether this binding name is bound to the call's whole result;
        /// see [`BindingInitializer::FunctionCall`]'s field of the same name.
        #[serde(default)]
        binds_whole_call_result: bool,
    },
    /// Created by a literal: `const x = 42`
    Literal { kind: LiteralKind },
    /// Created by an identifier reference: `const x = importedValue`
    Reference { name: String },
    /// A destructured member of a named value: `c` in `const { b: c } = ns`
    /// reads property `b` of `ns`.
    MemberReference { object: String, property: String },
    /// Created by something we can't classify
    Other,
}

/// The kind of literal value used to initialize a binding.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
pub enum LiteralKind {
    String,
    Number,
    Boolean,
    Null,
    Undefined,
    Array,
    Object,
    Template,
}

/// Declaration kind for a top-level binding.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
pub enum AnalyzedBindingKind {
    Const,
    Let,
    Var,
    Function,
    AsyncFunction,
    Class,
}

/// A name an `export <declaration>` binds to a value.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct ExportedBinding {
    /// Binding name as declared in source.
    pub name: String,
    /// Declaration kind (`const`, `let`, `function`, etc.).
    pub kind: AnalyzedBindingKind,
    /// SFC-absolute byte span of the name.
    pub span: Span,
}

/// A single JSDoc tag extracted from a `/** ... */` comment.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct JsdocTag {
    /// Tag name without the `@` prefix (e.g., `"param"`, `"deprecated"`, `"default"`).
    pub name: String,
    /// Tag text after the tag name, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// An individual prop field from `defineProps`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzedPropField {
    /// Prop name as declared (e.g., `"count"` from `defineProps<{ count: number }>()`).
    pub name: String,
    /// Whether the prop is optional. For type-based props: `true` when declared with `?`.
    /// For runtime props: `true` unless `required: true` is explicitly set (Vue default).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_optional: bool,
    /// SFC-absolute byte span of the prop name in the declaration.
    pub span: Span,
    /// TypeScript type annotation text (e.g., `"'primary' | 'secondary'"` from
    /// `defineProps<{ variant: 'primary' | 'secondary' }>()`).
    /// Only populated for type-based `defineProps` with inline type literals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_annotation: Option<String>,
    /// Content-free locator of the prop's authored type-annotation payload.
    /// Emitted by the producer that has the OXC `TSType<'_>` AST node in scope
    /// (analyzer or cross-file external resolver); consumers demand the typed
    /// body through the shared dispatch from this locator — `type_annotation`
    /// is display-only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<MacroPayloadLocator>,
    /// Resolution scope of the published type: canonical_id of the file whose
    /// OXC parse produced the authored annotation (the producing canonical
    /// the locator anchor mirrors; the analyzer's local-file convention is
    /// the empty scope) when `payload` carries a locator, or the file the
    /// display `type_annotation`'s references resolve in (the member's
    /// VALUE-NODE file) for a resolver-published display-only value. Pairing
    /// invariant: `payload.is_some() => type_expr_scope.is_some()`, and a
    /// published display value is paired with its scope
    /// (`type_annotation.is_some() <=> type_expr_scope.is_some()` on
    /// resolver-published fields).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_expr_scope: Option<TypeExprScope>,
    /// JSDoc description extracted from the leading `/** ... */` comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// JSDoc tags (e.g., `@default`, `@deprecated`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<JsdocTag>,
    /// How this prop's type was resolved.
    #[serde(default, skip_serializing_if = "is_rust_resolution")]
    pub resolution_source: TypeResolutionSource,
    /// If `resolution_source` is `Unresolved`, explains why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution_error: Option<String>,
    /// True iff the SFC author explicitly wrote this prop name as a member of
    /// the `defineProps<T>()` type argument's own body (inline `TSTypeLiteral`,
    /// the directly-referenced interface's own body, an explicit Object arm of
    /// an intersection literal, or the runtime object / array form). False
    /// when the prop only reaches the surface via heritage (`extends`),
    /// utility-type expansion (`Omit`, `Pick`, etc.), or intersection arms
    /// resolved through external references. Consumed by
    /// `verter_audit::PublishedSurfacePolicy::Refined` to distinguish "author
    /// asked for this name" from "this name arrived via inheritance".
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub declared_in_macro_type_arg: bool,
    /// Owner-aware binding resolution of each runtime-constructor spelling
    /// at this prop's value position (`RootBindingIndex`-gated), in
    /// authored order: empty for a type-based prop (no runtime-constructor
    /// position at all), one entry for a single constructor identifier
    /// (`name: String`), one entry per element for a constructor array
    /// (`name: [String, Number]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constructor_bindings: Vec<verter_type_expr::ConstructorBindingEntry>,
}

fn is_rust_resolution(src: &TypeResolutionSource) -> bool {
    matches!(src, TypeResolutionSource::Rust)
}

pub fn is_false(v: &bool) -> bool {
    !v
}

/// An individual emit field from `defineEmits`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzedEmitField {
    /// Event name as declared (e.g., `"custom"` from `defineEmits<{ custom: [payload: string] }>()`).
    pub name: String,
    /// SFC-absolute byte span of the event name in the declaration.
    pub span: Span,
    /// SFC-absolute byte span of the owning call-signature declaration.
    /// `None` for property-style and runtime emits. The event-name [`span`]
    /// remains the locator-dereference identity for authored payload replay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_signature_span: Option<Span>,
    /// Payload type text extracted from the type declaration.
    /// For property signatures: the value type (e.g., `"[id: number]"`).
    /// For call signatures: params after event name as tuple (e.g., `"[id: number]"`).
    /// `None` for runtime emits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload_type: Option<String>,
    /// Content-free locator of the emit's authored payload type. Emitted by
    /// the producer that has the OXC `TSType<'_>` AST node in scope (analyzer
    /// or cross-file external resolver); consumers demand the typed body
    /// through the shared dispatch — `payload_type` is display-only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<MacroPayloadLocator>,
    /// Resolution scope of the published payload: canonical_id of the file
    /// whose OXC parse produced the authored payload (when `payload` carries a
    /// locator), or the file the display `payload_type`'s references resolve
    /// in (a call signature's declaration-origin file, a property member's
    /// value-node file) for a resolver-published display-only value. Pairing
    /// invariant: `payload.is_some() => payload_expr_scope.is_some()`, and a
    /// published display value is paired with its scope
    /// (`payload_type.is_some() <=> payload_expr_scope.is_some()` on
    /// resolver-published fields).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload_expr_scope: Option<TypeExprScope>,
    /// JSDoc description extracted from the leading `/** ... */` comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// JSDoc tags (e.g., `@deprecated`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<JsdocTag>,
}

/// Serialized form of a member-list anchor: the closing-delimiter offset of an
/// authored member list and whether that list is empty.
///
/// This is plain wire data. Decoding it yields no edit capability: a decoded
/// anchor is [`MacroAnchor::Decoded`], which [`MacroAnchor::available`] never
/// returns as an editable position.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct MemberListAnchorData {
    /// SFC-absolute byte offset of the member list's closing delimiter.
    pub insert_offset: u32,
    /// Whether the member list had no members when the anchor was recorded.
    pub is_empty: bool,
}

/// The position at which a new member may be appended to an authored member
/// list, plus whether that list is currently empty — the edit capability the
/// language server's macro edit paths accept.
///
/// The offset is SFC-ABSOLUTE and always the byte offset of the list's closing
/// delimiter, so an insertion at this offset lands as the list's LAST member.
///
/// The guarantee is RESTRICTED CONSTRUCTOR ACCESS, not proof of syntax-tree
/// provenance. The fields are private, and the only constructor demands the
/// [`MemberListAnchorMint`] authority, which a crate can name only through a
/// direct dependency on its crate; the analyzer is the production holder. A
/// consumer that wanted to derive an anchor from `span.end - N` arithmetic
/// cannot obtain the authority, and the type implements no value-producing
/// trait (`Default`, `Deserialize`) that would bypass the constructor:
/// serialized anchors decode to [`MemberListAnchorData`] only. A holder of the
/// authority can still pass any offset, so the analyzer's own derivation from
/// a member-list node is what makes the offset correct.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct MemberListAnchor {
    insert_offset: u32,
    is_empty: bool,
}

impl MemberListAnchor {
    /// Construct an anchor. Requires the restricted mint authority (see the
    /// type docs).
    pub fn new(_mint: MemberListAnchorMint, insert_offset: u32, is_empty: bool) -> Self {
        Self {
            insert_offset,
            is_empty,
        }
    }

    /// SFC-absolute byte offset of the member list's closing delimiter.
    pub fn insert_offset(&self) -> u32 {
        self.insert_offset
    }

    /// Whether the member list currently has no members (drives the separator
    /// a consumer must emit).
    pub fn is_empty(&self) -> bool {
        self.is_empty
    }

    /// The anchor's serialized form.
    pub fn data(&self) -> MemberListAnchorData {
        MemberListAnchorData {
            insert_offset: self.insert_offset,
            is_empty: self.is_empty,
        }
    }
}

/// Why a macro member list has no appendable position.
///
/// One variant per verified authored shape — reasons never collapse into a
/// single "unavailable" value.
///
/// `Default` is [`Self::NoTypeArgument`]: an anchor that was never published is
/// indistinguishable from a macro that carries no anchorable type argument, and
/// both must yield zero actions.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    serde::Serialize,
    serde::Deserialize,
    Hash,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub enum MacroAnchorUnsupported {
    /// The macro carries no type argument at all (`defineSlots<>()`), or no
    /// anchor was published for this position.
    #[default]
    NoTypeArgument,
    /// The macro is not type-based, so it has no type-argument member list.
    NotTypeBased,
    /// The type argument is a bare type reference (`defineSlots<S>()`): the
    /// member list lives in another declaration, not at this position.
    NamedTypeArgument,
    /// The type argument is an intersection: a merged member list has no single
    /// closing delimiter.
    IntersectionTypeArgument,
    /// The authored shape at this position carries no appendable member list —
    /// a `Pick<Object, Keys>` props surface, a runtime object argument where an
    /// array element list was required, or any other non-literal shape.
    NoMemberList,
}

/// A macro edit position: an analyzer-minted anchor, or the typed reason there
/// is none.
///
/// Deliberately NOT `Option<u32>`: absence carries a reason, and a consumer
/// must never substitute an arithmetic fallback for it.
///
/// Serialization is lossless on the wire but not on the capability: both
/// [`Self::Available`] and [`Self::Decoded`] encode as the same `available`
/// arm, and decoding that arm always yields [`Self::Decoded`]. Deserialized
/// analysis therefore never carries an edit capability.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(from = "MacroAnchorWire", into = "MacroAnchorWire")]
pub enum MacroAnchor {
    /// The member list is appendable at this constructor-restricted anchor.
    Available(MemberListAnchor),
    /// Anchor data read back from serialized analysis. It records where the
    /// anchor was, but is not an edit capability: [`Self::available`] returns
    /// `None` for it.
    Decoded(MemberListAnchorData),
    /// No appendable position exists, for this reason.
    Unsupported(MacroAnchorUnsupported),
}

/// The serialized shape of [`MacroAnchor`].
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
enum MacroAnchorWire {
    Available(MemberListAnchorData),
    Unsupported(MacroAnchorUnsupported),
}

impl From<MacroAnchorWire> for MacroAnchor {
    fn from(wire: MacroAnchorWire) -> Self {
        match wire {
            MacroAnchorWire::Available(data) => Self::Decoded(data),
            MacroAnchorWire::Unsupported(reason) => Self::Unsupported(reason),
        }
    }
}

impl From<MacroAnchor> for MacroAnchorWire {
    fn from(anchor: MacroAnchor) -> Self {
        match anchor {
            MacroAnchor::Available(anchor) => Self::Available(anchor.data()),
            MacroAnchor::Decoded(data) => Self::Available(data),
            MacroAnchor::Unsupported(reason) => Self::Unsupported(reason),
        }
    }
}

impl Default for MacroAnchor {
    fn default() -> Self {
        Self::Unsupported(MacroAnchorUnsupported::default())
    }
}

impl MacroAnchor {
    /// The edit-capable anchor when one is available. A decoded anchor is not
    /// returned.
    pub fn available(&self) -> Option<&MemberListAnchor> {
        match self {
            Self::Available(anchor) => Some(anchor),
            Self::Decoded(_) | Self::Unsupported(_) => None,
        }
    }

    /// The anchor's recorded position, whether edit-capable or decoded.
    pub fn data(&self) -> Option<MemberListAnchorData> {
        match self {
            Self::Available(anchor) => Some(anchor.data()),
            Self::Decoded(data) => Some(*data),
            Self::Unsupported(_) => None,
        }
    }

    /// The typed reason no anchor is available.
    pub fn unsupported_reason(&self) -> Option<MacroAnchorUnsupported> {
        match self {
            Self::Available(_) | Self::Decoded(_) => None,
            Self::Unsupported(reason) => Some(*reason),
        }
    }

    /// Whether this position carries an edit-capable anchor.
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available(_))
    }

    /// Whether this is the `Default` typed absence (nothing was published).
    /// Drives populated-only serialization.
    pub fn is_absent(&self) -> bool {
        *self == Self::default()
    }
}

/// Edit anchors for a macro call's own authored member lists.
///
/// The sole authority for macro edit PLACEMENT. Per-slot props anchors live on
/// [`AnalyzedSlotField::props_anchor`], structurally paired with the member
/// they anchor rather than in a parallel array.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct MacroEditAnchors {
    /// The type argument's type-literal member list
    /// (`defineSlots<{ … }>()`, `defineEmits<{ … }>()`, `defineProps<{ … }>()`).
    pub type_literal: MacroAnchor,
    /// The runtime ARRAY argument's element list (`defineEmits(['a'])`).
    /// A runtime OBJECT argument is `Unsupported(NoMemberList)`: it has no
    /// array element list, and appending an array entry to it would emit
    /// invalid code.
    pub runtime_array: MacroAnchor,
}

impl MacroEditAnchors {
    /// Whether every position is a typed absence (the `Default` shape).
    pub fn is_absent(&self) -> bool {
        *self == Self::default()
    }
}

/// An individual slot field from `defineSlots`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzedSlotField {
    /// Slot name (e.g., `"default"`, `"header"`).
    pub name: String,
    /// Whether the slot is required (no `?` in type param).
    pub is_required: bool,
    /// SFC-absolute byte span of the slot name in the declaration.
    pub span: Span,
    /// Binding properties from the slot function's first parameter type.
    /// E.g., `default(props: { item: string })` → `[{name: "item", type_annotation: Some("string")}]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bindings: Vec<AnalyzedSlotFieldBinding>,
    /// Edit anchor for THIS slot's props-object member list — the position a
    /// new binding is appended at. Structurally paired with the slot it
    /// anchors, so no ordinal can drift. `Unsupported` when the props surface
    /// carries no appendable member list (a `Pick<…>` surface, a parameterless
    /// slot, a resolver-published slot with no authored position in this file).
    #[serde(default, skip_serializing_if = "MacroAnchor::is_absent")]
    pub props_anchor: MacroAnchor,
    /// Return type text of the slot function (e.g., `"VNode[]"`, `"any"`).
    /// Used by strict slots to validate slot children types.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_type: Option<String>,
    /// Content-free locator of the slot's authored return-type payload.
    /// Parser/analyzer producers emit the authored macro-payload position;
    /// resolver producers emit the defining component's payload position (an
    /// unraisable published value is an honest `None`, never a fabricated
    /// placeholder). Consumers demand the typed body through the shared
    /// dispatch — `return_type` is display-only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<MacroPayloadLocator>,
    /// Scope of `payload`: canonical_id of the file whose parse produced the
    /// authored return type. Pairing invariant:
    /// `payload.is_some() <=> return_expr_scope.is_some()`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_expr_scope: Option<TypeExprScope>,
    /// JSDoc description extracted from the leading `/** ... */` comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// JSDoc tags (e.g., `@deprecated`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<JsdocTag>,
}

/// A single binding property from a slot function parameter type.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzedSlotFieldBinding {
    /// Binding name (e.g., `"item"`, `"index"`).
    pub name: String,
    /// Type annotation text extracted from source (e.g., `"string"`, `"MyItem"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_annotation: Option<String>,
    /// Content-free locator of the binding's authored type payload, when one
    /// can be addressed. Analyzer assembly leaves this `None`: the live
    /// stamper (`stamp_macro_payload_locators`) only addresses flat
    /// field-index positions (`macros[i].slot_fields[j]`), and the flat
    /// vocabulary cannot address nested `(slot, binding)` positions. Typed
    /// binding demand is host-raised; `type_annotation` is display-only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<MacroPayloadLocator>,
    /// Resolution scope of the published binding: canonical_id of the file
    /// whose OXC parse produced the authored binding type (when `payload`
    /// carries a locator), or the file the display `type_annotation`'s
    /// references resolve in (the owning slot member's value-node file) for a
    /// resolver-published display-only value. Pairing invariant:
    /// `payload.is_some() => binding_expr_scope.is_some()`, and a published
    /// display value is paired with its scope
    /// (`type_annotation.is_some() <=> binding_expr_scope.is_some()` on
    /// resolver-published snippet bindings).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding_expr_scope: Option<TypeExprScope>,
    /// SFC-absolute byte span of the binding key in `defineSlots` type.
    /// Zero-span fallback for backward compat with older JSON.
    #[serde(default)]
    pub span: Span,
}

/// Full analysis of an Options API component (`export default { ... }` or
/// `export default defineComponent({ ... })`).
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Default,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzedOptionsApi {
    /// Whether the export is wrapped in `defineComponent()`.
    pub is_define_component: bool,
    /// SFC-absolute byte span of the options object.
    pub object_span: Span,
    /// The component name of `name: 'X'`, with the span of its string literal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<AnalyzedOptionsField>,
    /// Props declared via `props: [...]` or `props: { ... }`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub props: Vec<AnalyzedOptionsProp>,
    /// Emits declared via `emits: [...]` or `emits: { ... }`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub emits: Vec<AnalyzedEmitField>,
    /// Fields returned from `data()`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data_fields: Vec<AnalyzedOptionsField>,
    /// Fields of the object literal returned from `setup()`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub setup_fields: Vec<AnalyzedOptionsField>,
    /// Computed properties from `computed: { ... }`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub computed_fields: Vec<AnalyzedOptionsField>,
    /// Methods from `methods: { ... }`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub methods: Vec<AnalyzedOptionsField>,
    /// Fields from `expose: [...]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expose: Vec<AnalyzedOptionsField>,
    /// Keys from `provide: { ... }` or `provide()`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provide_keys: Vec<AnalyzedOptionsField>,
    /// Keys from `inject: [...]` or `inject: { ... }`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inject_keys: Vec<AnalyzedOptionsField>,
    /// Locally registered components from `components: { ... }`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<AnalyzedOptionsComponent>,
    /// Whether `inheritAttrs: false` is set.
    pub has_inherit_attrs_false: bool,
}

/// A single prop from the Options API `props` option.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzedOptionsProp {
    /// Prop name as declared.
    pub name: String,
    /// SFC-absolute byte span of the prop key.
    pub span: Span,
    /// Vue constructor name if provided (e.g., `"String"`, `"Number"`, `"Array"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_constructor: Option<String>,
    /// Whether `required: true` is set.
    pub is_required: bool,
    /// Whether a `default` value is provided.
    pub has_default: bool,
    /// Default value source text (e.g., `"'Hello'"` or `"42"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_value: Option<String>,
    /// Type annotation from `PropType<T>` (e.g., `"HTMLCanvasElement"`).
    /// Display-only — typed consumers MUST read the typed `payload` locator
    /// (below) and demand the body through the shared dispatch, never this text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_annotation: Option<String>,
    /// Content-free locator of the authored `PropType<T>` annotation payload.
    /// Emitted by the analyzer when an OXC `TSType<'_>` for `T` is in scope
    /// (i.e., the prop is defined as `{ type: <ctor> as PropType<T> }`);
    /// consumers demand the typed body through the shared dispatch —
    /// `type_annotation` is display-only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<MacroPayloadLocator>,
    /// Scope of `payload`: canonical_id of the file whose OXC parse produced
    /// the authored annotation. Pairing invariant:
    /// `payload.is_some() <=> type_expr_scope.is_some()`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_expr_scope: Option<TypeExprScope>,
    /// JSDoc description (e.g., `"The display label"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// JSDoc tags (e.g., `@default`, `@deprecated`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<JsdocTag>,
    /// Owner-aware binding resolution of each runtime-constructor spelling
    /// at this prop's `props:` value position (`RootBindingIndex`-gated),
    /// in authored order: empty for an annotation-only/no-constructor prop,
    /// one entry for a single constructor identifier, one entry per element
    /// for a constructor array (`foo: [String, Number]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constructor_bindings: Vec<verter_type_expr::ConstructorBindingEntry>,
}

/// A named field from an Options API option (data, computed, methods, etc.).
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzedOptionsField {
    /// Field name.
    pub name: String,
    /// SFC-absolute byte span of the field key.
    pub span: Span,
}

/// A locally registered component from the `components` option.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzedOptionsComponent {
    /// Component name as registered (e.g., `"MyComp"` or `"Alias"`).
    pub name: String,
    /// SFC-absolute byte span of the component key.
    pub span: Span,
    /// The name the value is (`MyComp` in `{ Alias: MyComp }`), if it is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<String>,
    /// Import source if the value is a known imported binding (e.g., `"./MyComp.vue"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import_source: Option<String>,
}

/// An individual exposed field from `defineExpose`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzedExposeField {
    /// Field name as declared (e.g., `"foo"` from `defineExpose({ foo })`).
    pub name: String,
    /// SFC-absolute byte span of the field key. `Some` only for fields the
    /// analyzer extracted from the SFC's own object-literal argument; `None`
    /// for fields normalized from a `defineExpose<T>()` type-argument
    /// surface, whose members live in their declaration file (their JSDoc
    /// arrives pre-sliced on `description`/`tags`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<Span>,
    /// Content-free locator of the exposed member's authored type payload.
    /// Emitted by the producer that resolved the member's type surface (the
    /// typeinfo macro DTO normalizer for the `defineExpose<T>()` surface);
    /// `None` for analyzer object-literal fields, whose type comes from
    /// binding / evaluation lookups downstream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<MacroPayloadLocator>,
    /// Scope of `payload`: canonical_id of the file whose parse produced the
    /// authored member type. Pairing invariant:
    /// `payload.is_some() <=> type_expr_scope.is_some()`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_expr_scope: Option<TypeExprScope>,
    /// The local binding this runtime-object member's value expression names,
    /// captured STRUCTURALLY from the OXC `Identifier` node and resolved
    /// through `RootBindingIndex` at `OwnerNaturalScope`. `Some(key)` only
    /// when that resolution is `Local` — the exact `(owner, name)` pair, so
    /// an instance exposure that names a module parent keeps that parent's
    /// owner rather than the `defineExpose` use-scope. `None` for a method
    /// (`focus() {}`), a non-identifier value, a `defineExpose<T>()`
    /// type-argument member, or an identifier whose resolution is `Global`
    /// or `Indeterminate` (neither is a local declaration; a name-only
    /// fallback would first-name-join an unrelated same-spelling row).
    /// Consumers resolve this key through the shared `TypeOf` dispatch;
    /// this field never carries a type itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referenced_binding: Option<DeclBindingKey>,
    /// JSDoc description from the leading `/** ... */` block on the field
    /// key, captured at extraction exactly like runtime prop fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// JSDoc tags from the same leading block.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<JsdocTag>,
}

impl AnalyzedExposeField {
    /// The resolved `(owner, name)` key of the local value binding this
    /// exposed field's type must resolve from, when the analyzer captured a
    /// `Local` identifier (a plain identifier value — shorthand `{ foo }`
    /// and explicit-identifier `{ public: local }` both capture it; OXC
    /// normalizes a shorthand property's `value` to the same identifier as
    /// its key, so `referenced_binding` is populated for both forms).
    ///
    /// This key is the join authority: consumers join `.bindings` or demand
    /// a value type through it. A name alone is ambiguous across owners.
    ///
    /// Returns `None` rather than falling back to `name` (the exposed
    /// property key): a method (`{ foo() {} }`) or any other non-identifier
    /// value expression (`{ public: local.foo }`) genuinely has no referenced
    /// local binding, and the property key is not itself a local declaration
    /// — substituting it would resolve an unrelated same-named binding, if
    /// one happens to exist in scope, rather than reporting the honest
    /// "no resolvable binding" outcome.
    #[must_use]
    pub fn resolved_binding_key(&self) -> Option<&DeclBindingKey> {
        self.referenced_binding.as_ref()
    }
}

/// How a prop type was resolved.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub enum TypeResolutionSource {
    /// Resolved entirely by the Rust analyzer (inline types, simple references).
    #[default]
    Rust,
    /// Resolved with help from the TypeScript type checker.
    TypeScript,
    /// Could not be resolved; see `resolution_error` for details.
    Unresolved,
}

/// A default value extracted from `withDefaults()` second argument.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_no_typeexpr::NoTypeExpr,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzedDefaultValue {
    /// The prop name this default applies to.
    pub key: String,
    /// The source text of the default value expression.
    pub value: String,
    /// SFC-absolute byte span of the value expression.
    pub span: Span,
}

/// A locally resolved type expansion referenced by macro type parameters.
#[derive(
    Debug, Clone, serde::Serialize, serde::Deserialize, verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedLocalType {
    /// The type name as referenced in the macro (e.g., `"Props"`).
    pub name: String,
    /// Top-level lexical owner of the resolved declaration.
    #[serde(default)]
    pub owner: TopLevelOwnerId,
    /// The expanded type text (e.g., `"{ count: number; label?: string }"`).
    pub expanded: String,
    /// The synthesized closed shape of the resolved local type: a primitive
    /// folds to a leaf fact; every other body stays a shallow named-reference
    /// locator resolved on demand (`expanded` is display-only text).
    pub shape: ResolvedLocalShape,
    /// SFC-absolute byte span of the type declaration.
    pub span: Span,
}

impl PartialEq for ResolvedLocalType {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.owner == other.owner
            && self.expanded == other.expanded
            && self.shape == other.shape
            && self.span == other.span
    }
}

impl Eq for ResolvedLocalType {}

/// A Vue compiler macro call found in `<script setup>` (e.g., `defineProps`, `defineEmits`).
#[derive(Debug, Clone, PartialEq, Eq, verter_retention::heap_size::HeapSize)]
pub struct AnalyzedMacro {
    /// Which macro was called.
    pub kind: AnalyzedMacroKind,
    /// Top-level lexical owner of the macro call.
    pub owner: TopLevelOwnerId,
    /// Whether the macro uses type params `<...>`.
    pub is_type_based: bool,
    /// Type names referenced in the type params.
    pub type_references: Vec<String>,
    /// The binding name if `const X = defineProps<...>()`.
    pub binding_name: Option<String>,
    /// For `defineModel('name')`: the model property name. `None` means default (`"modelValue"`).
    pub model_name: Option<String>,
    /// For `defineOptions({ inheritAttrs: false })`: whether `inheritAttrs` is set to `false`.
    pub has_inherit_attrs_false: bool,
    /// For `defineOptions({ name: 'X' })`: the declared component name, with
    /// the SFC-absolute span of its string literal.
    pub component_name: Option<AnalyzedOptionsField>,
    /// Individual prop fields from `defineProps` (type-based and runtime).
    /// Each field has the prop name and the SFC-absolute span of the property key.
    pub prop_fields: Vec<AnalyzedPropField>,
    /// Individual emit fields from `defineEmits` (type-based and runtime).
    /// Each field has the event name and the SFC-absolute span of the event name key.
    pub emit_fields: Vec<AnalyzedEmitField>,
    /// Individual slot fields from `defineSlots` (type-based).
    /// Each field has the slot name, whether it's required, and the SFC-absolute span.
    pub slot_fields: Vec<AnalyzedSlotField>,
    /// Object property key names from the `withDefaults()` second argument.
    /// Only populated for `WithDefaults` macros.
    pub default_keys: Vec<String>,
    /// Default values from `withDefaults()` second argument, with key-value pairs.
    pub default_values: Vec<AnalyzedDefaultValue>,
    /// Individual exposed fields from `defineExpose({ ... })`.
    /// Only populated for `DefineExpose` macros with an object literal argument.
    pub expose_fields: Vec<AnalyzedExposeField>,
    /// The runtime extractor positively enumerated every member. Type-based
    /// macros use the resolved surface producer's membership claim instead.
    /// For `DefineOptions`, certifies that every argument is member-free.
    pub runtime_members_fully_enumerated: bool,
    /// Locally resolved type expansions referenced by macro type parameters.
    pub resolved_local_types: Vec<ResolvedLocalType>,
    /// Content-free locator of the macro call's first authored type argument
    /// (the parent shell). For `defineProps<Props<T>>()` this addresses
    /// `Props<T>`; for `defineEmits<Emits>()` it addresses `Emits`. `None`
    /// when the macro has no type arguments.
    ///
    /// Captured once during shallow analysis (Shallow File Processing Core
    /// Invariant rule 1); the host-side closure demands the typed body
    /// through the shared dispatch from this locator to drive
    /// dispatch-mediated projection of macro fields.
    pub parsed_type_argument: Option<MacroPayloadLocator>,
    /// Scope of `parsed_type_argument`: canonical_id of the file whose
    /// OXC parse produced the typed expression. Pairing invariant:
    /// `parsed_type_argument.is_some() <=> parsed_type_argument_scope.is_some()`.
    /// Populated with the local SFC's canonical_id by the analyzer (the
    /// macro is always parsed in the local SFC's scope, but explicit
    /// pairing is required for the §3.1 invariant).
    pub parsed_type_argument_scope: Option<TypeExprScope>,
    /// Edit anchors for the macro's own authored member lists — the SOLE
    /// authority for macro edit placement. Minted in place during shallow
    /// analysis from the live OXC nodes already in scope at the extraction
    /// sites, so publication costs zero resolution.
    pub edit_anchors: MacroEditAnchors,
    /// SFC-absolute byte span of the macro call.
    pub span: Span,
}

impl serde::Serialize for AnalyzedMacro {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let count = 8
            + usize::from(self.model_name.is_some())
            + usize::from(self.component_name.is_some())
            + usize::from(!self.prop_fields.is_empty())
            + usize::from(!self.emit_fields.is_empty())
            + usize::from(!self.slot_fields.is_empty())
            + usize::from(!self.default_keys.is_empty())
            + usize::from(!self.default_values.is_empty())
            + usize::from(!self.expose_fields.is_empty())
            + usize::from(self.runtime_members_fully_enumerated)
            + usize::from(!self.resolved_local_types.is_empty())
            + usize::from(self.parsed_type_argument.is_some())
            + usize::from(self.parsed_type_argument_scope.is_some())
            + usize::from(!self.edit_anchors.is_absent());
        let mut s = serializer.serialize_struct("AnalyzedMacro", count)?;
        s.serialize_field("kind", &self.kind)?;
        s.serialize_field("owner", &self.owner)?;
        s.serialize_field("isTypeBased", &self.is_type_based)?;
        s.serialize_field("typeReferences", &self.type_references)?;
        s.serialize_field("bindingName", &self.binding_name)?;
        if self.model_name.is_some() {
            s.serialize_field("modelName", &self.model_name)?;
        }
        s.serialize_field("hasInheritAttrsFalse", &self.has_inherit_attrs_false)?;
        if self.component_name.is_some() {
            s.serialize_field("componentName", &self.component_name)?;
        }
        if !self.prop_fields.is_empty() {
            s.serialize_field("propFields", &self.prop_fields)?;
        }
        if !self.emit_fields.is_empty() {
            s.serialize_field("emitFields", &self.emit_fields)?;
        }
        if !self.slot_fields.is_empty() {
            s.serialize_field("slotFields", &self.slot_fields)?;
        }
        if !self.default_keys.is_empty() {
            s.serialize_field("defaultKeys", &self.default_keys)?;
        }
        if !self.default_values.is_empty() {
            s.serialize_field("defaultValues", &self.default_values)?;
        }
        if !self.expose_fields.is_empty() {
            s.serialize_field("exposeFields", &self.expose_fields)?;
        }
        if self.runtime_members_fully_enumerated {
            s.serialize_field("runtimeMembersFullyEnumerated", &true)?;
        }
        if !self.resolved_local_types.is_empty() {
            s.serialize_field("resolvedLocalTypes", &self.resolved_local_types)?;
        }
        // D1.2: opt-in field — only serialised when populated (mirrors
        // the convention used for prop_fields / emit_fields above and
        // keeps wire payloads compact when the macro has no type
        // argument). Field name is camelCase to match the Wire struct's
        // `#[serde(rename_all = "camelCase")]` deserialization.
        if let Some(arg) = self.parsed_type_argument.as_ref() {
            s.serialize_field("parsedTypeArgument", arg)?;
        }
        if let Some(scope) = self.parsed_type_argument_scope.as_ref() {
            s.serialize_field("parsedTypeArgumentScope", scope)?;
        }
        // Populated-only: a macro with no anchorable member list adds no key,
        // so the hot payload does not grow for anchor-less macros.
        if !self.edit_anchors.is_absent() {
            s.serialize_field("editAnchors", &self.edit_anchors)?;
        }
        s.serialize_field("spanStart", &self.span.start)?;
        s.serialize_field("spanEnd", &self.span.end)?;
        s.end()
    }
}

impl<'de> serde::Deserialize<'de> for AnalyzedMacro {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Wire {
            kind: AnalyzedMacroKind,
            #[serde(default)]
            owner: TopLevelOwnerId,
            is_type_based: bool,
            type_references: Vec<String>,
            binding_name: Option<String>,
            #[serde(default)]
            model_name: Option<String>,
            #[serde(default)]
            has_inherit_attrs_false: bool,
            #[serde(default)]
            component_name: Option<AnalyzedOptionsField>,
            #[serde(default)]
            prop_fields: Vec<AnalyzedPropField>,
            #[serde(default)]
            emit_fields: Vec<AnalyzedEmitField>,
            #[serde(default)]
            slot_fields: Vec<AnalyzedSlotField>,
            #[serde(default)]
            default_keys: Vec<String>,
            #[serde(default)]
            default_values: Vec<AnalyzedDefaultValue>,
            #[serde(default)]
            expose_fields: Vec<AnalyzedExposeField>,
            #[serde(default)]
            runtime_members_fully_enumerated: bool,
            #[serde(default)]
            resolved_local_types: Vec<ResolvedLocalType>,
            // Absent-key back-compat: payloads with no parsedTypeArgument
            // key deserialize with `None`; manual-serde impls don't pick up
            // `#[serde(default)]` on the outer struct so the attribute lives
            // on the Wire deserialization helper.
            #[serde(default)]
            parsed_type_argument: Option<MacroPayloadLocator>,
            #[serde(default)]
            parsed_type_argument_scope: Option<TypeExprScope>,
            // Absent-key back-compat: a payload with no editAnchors key
            // deserializes to the typed unsupported default, matching the
            // parsedTypeArgument convention above.
            #[serde(default)]
            edit_anchors: MacroEditAnchors,
            #[serde(default)]
            span_start: u32,
            #[serde(default)]
            span_end: u32,
        }
        let w = Wire::deserialize(deserializer)?;
        Ok(Self {
            kind: w.kind,
            owner: w.owner,
            is_type_based: w.is_type_based,
            type_references: w.type_references,
            binding_name: w.binding_name,
            model_name: w.model_name,
            has_inherit_attrs_false: w.has_inherit_attrs_false,
            component_name: w.component_name,
            prop_fields: w.prop_fields,
            emit_fields: w.emit_fields,
            slot_fields: w.slot_fields,
            default_keys: w.default_keys,
            default_values: w.default_values,
            expose_fields: w.expose_fields,
            runtime_members_fully_enumerated: w.runtime_members_fully_enumerated,
            resolved_local_types: w.resolved_local_types,
            parsed_type_argument: w.parsed_type_argument,
            parsed_type_argument_scope: w.parsed_type_argument_scope,
            edit_anchors: w.edit_anchors,
            span: Span::new(w.span_start, w.span_end),
        })
    }
}

/// Identifies which Vue compiler macro was called.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
pub enum AnalyzedMacroKind {
    DefineProps,
    DefineEmits,
    DefineModel,
    DefineExpose,
    DefineOptions,
    DefineSlots,
    WithDefaults,
}

/// How a macro type argument references an imported type — the structural
/// position drives the missing-dependency diagnostic tier.
///
/// References nested DEEPER than a top-level member annotation (e.g.
/// `defineProps<{ foo: { test: X } }>()`) are never collected as deps at
/// all: runtime codegen does not need them (the member's constructor is
/// derivable without resolving them), so an unresolvable nested reference
/// is silent.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub enum MacroTypeDepUsage {
    /// The reference contributes the macro's top-level runtime SURFACE —
    /// the direct type argument, an intersection/union arm, an `extends`
    /// heritage parent, or an alias-chain hop. Unresolvable ⇒ the runtime
    /// surface cannot be enumerated ⇒ error.
    #[default]
    Surface,
    /// The reference is a top-level member's value annotation
    /// (`defineProps<{ foo: X }>()`): unresolvable ⇒ that member's runtime
    /// type degrades to `null` ⇒ warning.
    Member,
    /// Surface-tier dependency rooted in a value query (`typeof value`).
    ValueQuerySurface,
    /// Member-tier dependency rooted in a value query (`prop: typeof value`).
    ValueQueryMember,
}

impl MacroTypeDepUsage {
    #[must_use]
    pub const fn is_surface(self) -> bool {
        matches!(self, Self::Surface | Self::ValueQuerySurface)
    }

    #[must_use]
    pub const fn is_value_query(self) -> bool {
        matches!(self, Self::ValueQuerySurface | Self::ValueQueryMember)
    }
}

/// Which imported types are used by which macros.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct MacroTypeDep {
    /// The type name referenced in the macro's type parameter (e.g., `"BadgeProps"`).
    pub type_name: String,
    /// The import source where the type is declared (e.g., `"./types"`).
    pub import_source: String,
    /// Which macro references this type.
    pub macro_kind: AnalyzedMacroKind,
    /// Stable index of the originating macro in the raw snapshot.
    pub macro_index: usize,
    /// Stable identity of the originating macro in the raw snapshot.
    pub macro_span: verter_span::Span,
    /// Structural position of the reference inside the macro type argument
    /// (missing-dependency severity tier). Defaults to [`MacroTypeDepUsage::Surface`]
    /// — the conservative (fatal) tier — when the field is absent from a
    /// serialized payload.
    #[serde(default)]
    pub usage: MacroTypeDepUsage,
}

/// Per-export signature for dependency files.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct ExportSignature {
    /// Exported name (e.g., `"MyType"`, `"default"`).
    pub name: String,
    /// Content hash of the declaration body. Changes when the declaration's text changes.
    pub declaration_hash: Hash16,
    /// Whether this is a type-only export (`export type` or `export interface`).
    pub is_type: bool,
    /// SFC-absolute byte span of the export's identifier.
    /// Points to the identifier name (e.g., `foo` in `export function foo()`),
    /// or `default` keyword for anonymous default exports.
    pub span: Span,
    /// Source module for re-exports (e.g., `"./Popup.vue"`). None for local exports.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub reexport_source: Option<String>,
    /// Original name in source module (e.g., `"default"`). None for local exports.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub reexport_local: Option<String>,
    /// Byte span of the local name in aliased re-exports (e.g., `foo` in `export { foo as bar }`).
    /// `None` when local == exported (no alias) or for local/declaration exports.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub local_span: Option<Span>,
}

pub fn serialize_analysis_flags<S: serde::Serializer>(
    flags: &AnalysisFlags,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_u32(flags.bits())
}

pub fn deserialize_analysis_flags<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<AnalysisFlags, D::Error> {
    let bits = <u32 as serde::Deserialize>::deserialize(deserializer)?;
    Ok(AnalysisFlags::from_bits_truncate(bits))
}

/// Lightweight import info returned to callers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSourceInfo {
    /// The import specifier (e.g., "./types", "vue").
    pub source: String,
    /// Whether this is a type-only import.
    pub is_type_only: bool,
    /// Names imported from this source.
    pub bindings: Vec<String>,
}

/// Analyzed exported function from a non-SFC file.
/// Used for composable return type analysis and function parameter info.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzedExportedFunction {
    /// Function name.
    pub name: String,
    /// Whether this is a default export.
    pub is_default: bool,
    /// Parameters (name + optional type annotation string).
    pub params: Vec<FunctionParam>,
    /// Whether this is async.
    pub is_async: bool,
    /// Composable info (None if not a composable).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composable: Option<ComposableInfo>,
}

/// First-class composable info (functions following the `useXxx` convention).
/// Composables are Vue's primary code reuse pattern and warrant dedicated tracking.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct ComposableInfo {
    /// Composable name (e.g., `"useCounter"`, `"useFetch"`).
    pub name: String,
    /// Vue lifecycle hooks called inside (onMounted, onUnmounted, etc.).
    pub lifecycle_hooks: Vec<VueApiClassification>,
    /// Whether it calls `provide()`.
    pub has_provide: bool,
    /// Whether it calls `inject()`.
    pub has_inject: bool,
    /// Whether it calls `watch`/`watchEffect`.
    pub has_watchers: bool,
    /// Reactive state created inside (ref, reactive, computed).
    pub internal_reactive_state: Vec<(String, ReactivityKind)>,
    /// What it returns (structured).
    pub return_shape: ComposableReturn,
}

/// What a composable returns.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub enum ComposableReturn {
    /// Returns a single ref/reactive value.
    Single(ReactivityKind),
    /// Returns a destructurable object: `{ count, increment, reset }`.
    Object(Vec<ComposableReturnField>),
    /// Returns a tuple-like array: `[value, setValue]`.
    Tuple(Vec<ReactivityKind>),
    /// Cannot determine.
    Unknown,
}

/// A field in a composable return object.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct ComposableReturnField {
    /// Field name.
    pub name: String,
    /// Reactivity classification.
    pub reactivity: ReactivityKind,
    /// Whether this field is a function (method).
    pub is_function: bool,
}

/// A function parameter with optional type annotation.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct FunctionParam {
    /// Parameter name.
    pub name: String,
    /// TypeScript type annotation extracted directly from the AST.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_annotation: Option<String>,
    /// Whether this parameter is optional.
    pub is_optional: bool,
    /// Whether this parameter has a default value.
    pub has_default: bool,
    /// Script-relative byte span of the parameter name identifier.
    #[serde(default)]
    pub span: Span,
}

/// The VALUE-SPACE per-return-expression reactivity vocabulary.
///
/// Produced by the body walk (`collect_return_expressions` →
/// `classify_single_return_expr`), which classifies returned VALUE expressions
/// (`return ref(0)`, `return { count, doubled }`) through the file's import
/// bindings. Its only consumer is `detect_composable_return_shape`, which folds
/// it into [`ComposableReturn`].
///
/// This is deliberately NOT a type-space vocabulary: the reactive-wrapper
/// identity of a function's declared RETURN TYPE is a resolution decision
/// answered at demand time from the lowered typed IR plus a package-backed
/// route proof (`verter_type_expr::ReactiveWrapperRole`), never from annotation
/// text. That is why this enum is crate-private — a text-classified role is
/// unrepresentable on the public analyzer surface.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReturnReactivity {
    /// Returns a ref-like value (detected via return type annotation or `return ref(...)`).
    Ref,
    /// Returns a reactive object (detected via `return reactive(...)`).
    Reactive,
    /// Returns a plain object with known reactive properties.
    ObjectWithReactiveFields(Vec<(String, ReactivityKind)>),
    /// Returns a plain non-reactive value.
    Plain,
    /// Cannot determine (complex control flow, dynamic returns).
    #[default]
    Unknown,
}

/// TODO(type-provider): Script-level type enhancements.
/// Populated by external type providers (TS language service, TSGO, etc.).
/// Enhances `ScriptAnalysisSnapshot` with resolved type info.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct ScriptTypeEnhancements {
    /// Resolved return types for functions (keyed by function name).
    pub function_return_types: rustc_hash::FxHashMap<String, ResolvedTypeInfo>,
    /// Resolved types for bindings (keyed by binding name).
    pub binding_resolved_types: rustc_hash::FxHashMap<String, ResolvedTypeInfo>,
    /// Generic type parameter resolutions.
    pub generic_resolutions: rustc_hash::FxHashMap<String, Vec<ResolvedTypeInfo>>,
}

/// TODO(type-provider): Resolved type from TSGO or other type checker.
/// Initially empty — filled in by the type checker integration layer.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedTypeInfo {
    /// e.g., `"Ref<number>"`, `"string"`, `"() => void"`.
    pub type_string: String,
    /// Whether the type includes `null` or `undefined`.
    pub is_nullable: bool,
    /// Whether the type is `readonly`.
    pub is_readonly: bool,
    /// For object types: member name → type string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub members: Option<Vec<(String, String)>>,
    /// When the resolved type is a finite string literal union, list its values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub string_literal_union: Option<Vec<String>>,
}

/// How a binding is used at a particular site in script.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub enum ScriptUsageKind {
    /// Value read: `x` in an expression position.
    Read,
    /// Assignment target: `x = 1`.
    Write,
    /// Read-modify-write: `x += 1`, `x++`.
    ReadWrite,
    /// Call expression callee: `x()`.
    Call,
    /// Member access: `x.foo`, `x[0]`.
    MemberAccess,
    /// Typeof operand: `typeof x`.
    Typeof,
    /// Destructure source: `{ a } = x`.
    Destructure,
}

/// A single occurrence of a top-level binding in the script block body.
///
/// Tracks where each binding is referenced (excluding its own declaration).
/// Populated as a second pass gated by `AnalysisScope::SCRIPT_USAGES`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
#[serde(rename_all = "camelCase")]
pub struct ScriptBindingOccurrence {
    /// The binding name referenced.
    pub name: String,
    /// SFC-absolute byte span of the reference.
    pub span: Span,
    /// How the binding is used at this site.
    pub usage_kind: ScriptUsageKind,
}

/// A CSS variable manipulation via DOM style APIs in script.
///
/// Tracks calls like `el.style.setProperty('--color', val)`,
/// `getComputedStyle(el).getPropertyValue('--color')`, and
/// `el.style.removeProperty('--color')`.
#[derive(Debug, Clone, PartialEq, Eq, verter_retention::heap_size::HeapSize)]
pub struct CssVarManipulation {
    /// The kind of manipulation (set, get, remove).
    pub kind: CssVarManipulationKind,
    /// The CSS variable name (e.g., "--color").
    pub var_name: String,
    /// The value expression for setProperty (e.g., "val", "'red'").
    pub value_expr: Option<String>,
    /// SFC-absolute byte span of the entire call expression.
    pub span: verter_span::Span,
}

impl serde::Serialize for CssVarManipulation {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let count = 4 + usize::from(self.value_expr.is_some());
        let mut s = serializer.serialize_struct("CssVarManipulation", count)?;
        s.serialize_field("kind", &self.kind)?;
        s.serialize_field("varName", &self.var_name)?;
        if self.value_expr.is_some() {
            s.serialize_field("valueExpr", &self.value_expr)?;
        }
        s.serialize_field("spanStart", &self.span.start)?;
        s.serialize_field("spanEnd", &self.span.end)?;
        s.end()
    }
}

impl<'de> serde::Deserialize<'de> for CssVarManipulation {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Wire {
            kind: CssVarManipulationKind,
            var_name: String,
            #[serde(default)]
            value_expr: Option<String>,
            span_start: u32,
            span_end: u32,
        }
        let w = Wire::deserialize(deserializer)?;
        Ok(Self {
            kind: w.kind,
            var_name: w.var_name,
            value_expr: w.value_expr,
            span: verter_span::Span::new(w.span_start, w.span_end),
        })
    }
}

/// Discriminant for CSS variable DOM manipulation APIs.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
pub enum CssVarManipulationKind {
    /// `el.style.setProperty('--x', val)`
    SetProperty,
    /// `getComputedStyle(el).getPropertyValue('--x')`
    GetPropertyValue,
    /// `el.style.removeProperty('--x')`
    RemoveProperty,
}

/// Classification of store/state management APIs (Pinia, Vuex, convention-based).
///
/// Separate from `VueApiClassification` since stores are third-party, not Vue core.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
pub enum StoreApiClassification {
    // Pinia
    PiniaDefineStore,
    PiniaStoreToRefs,
    PiniaMapState,
    PiniaMapGetters,
    PiniaMapActions,
    PiniaMapWritableState,
    PiniaCreatePinia,
    // Vuex
    VuexCreateStore,
    VuexUseStore,
    VuexMapState,
    VuexMapGetters,
    VuexMapMutations,
    VuexMapActions,
    /// Convention-based: `useXxxStore` from `*/store*` paths.
    StoreComposable,
}

/// A store usage site in a script block.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
pub struct StoreUsage {
    /// The local binding name (e.g., `store`, `userStore`).
    pub binding_name: String,
    /// The callee function name (e.g., `useUserStore`, `defineStore`).
    pub callee: String,
    /// The import source (e.g., `"pinia"`, `"@/stores/user"`).
    pub import_source: String,
    /// How this store API is classified.
    pub store_api: StoreApiClassification,
    /// SFC-absolute byte span of the call expression.
    pub span: Span,
    /// Whether `storeToRefs()` was applied to this binding.
    pub has_store_to_refs: bool,
    /// Property names destructured from the store (e.g., `["count", "name"]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub destructured_props: Vec<String>,
    /// Whether the store was destructured without `storeToRefs()` (reactivity loss).
    pub destructured_without_store_to_refs: bool,
}

/// A store definition site (e.g., `defineStore('user', { ... })`).
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    verter_retention::heap_size::HeapSize,
)]
pub struct StoreDefinition {
    /// The store ID (first string arg to `defineStore`, e.g., `"user"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store_id: Option<String>,
    /// The export name (e.g., `useUserStore`).
    pub export_name: String,
    /// Which store API created this definition.
    pub store_api: StoreApiClassification,
    /// State property names extracted from the options object.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub state_properties: Vec<String>,
    /// Getter names extracted from the options object.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub getters: Vec<String>,
    /// Action names extracted from the options object.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<String>,
    /// Other stores called inside this store definition.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub store_dependencies: Vec<String>,
    /// SFC-absolute byte span of the definition.
    pub span: Span,
    /// Canonical file ID where this store is defined (populated by host).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_id: Option<String>,
}

impl CssVarManipulationKind {
    /// Get the JavaScript method name.
    pub const fn display_name(&self) -> &'static str {
        match self {
            Self::SetProperty => "setProperty",
            Self::GetPropertyValue => "getPropertyValue",
            Self::RemoveProperty => "removeProperty",
        }
    }
}
