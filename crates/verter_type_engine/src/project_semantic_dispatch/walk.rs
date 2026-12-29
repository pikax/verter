//! Path-walking helper for [`ProjectSemanticDispatch::build_project_path`]
//! plus the iterative shallow-mode terminal-surface synthesiser used by
//! `Instantiate` in `Shallow` mode (`context.projection_reduction.mode =
//! ProjectionMode::Shallow`) and by empty-path
//! `ProjectPath` projections in `Shallow` mode. The synthesiser is
//! deliberately non-recursive — it drives a heap-backed worklist so
//! 100-arm intersections / unions cannot overflow the Rust call stack.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::semantic_query::{
    DeclIdentity, QueryError, SemanticQueryApi, SemanticQueryOutput, SurfaceEntry, SurfaceMember,
    SurfaceView,
};

/// Applicability is decided before a batch runs. A started batch either
/// completes or returns its typed refusal; it never requests another route.
pub(super) enum FiniteMappedIndexValues {
    NotApplicable,
    Complete(Vec<SemanticNodeId>),
    Stopped(Box<QueryBuildOutput>),
}

/// Per-walk maximum frame-stack depth observed by
/// [`expand_empty_path_shallow_terminal_surface`]. Used by
/// [`probe_max_walker_frame_depth`] for the
/// `shallow_walker_stack_depth_bounded_for_100_intersection`
/// regression test that asserts the iterative-worklist invariant
/// (≤ 10 frames for a 100-arm input).
static LAST_SHALLOW_WALKER_MAX_FRAMES: AtomicUsize = AtomicUsize::new(0);

/// Probe the maximum frame-stack depth observed by the most recent
/// shallow-mode terminal-surface walker invocation triggered by
/// dispatching `key`. Drives a fresh dispatch (so the assertion stands
/// regardless of warm-cache state) and returns the depth observed.
///
/// Test-only entry point — the implementation is path-precise:
/// dispatching the same `key` re-runs the walker (subject to memo
/// admission), and the depth atomic is reset per walker invocation
/// before the worklist starts. Concurrent uses of this probe are not
/// thread-safe; call sites are unit tests on a single thread.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[must_use]
pub fn probe_max_walker_frame_depth<C: crate::resolver_core::ResolverCapabilities>(
    dispatch: &ProjectSemanticDispatch<'_, C>,
    key: &SemanticQueryKey,
) -> usize {
    LAST_SHALLOW_WALKER_MAX_FRAMES.store(0, Ordering::Relaxed);
    let _ = dispatch.execute_type_node(key.clone());
    LAST_SHALLOW_WALKER_MAX_FRAMES.load(Ordering::Relaxed)
}

// Test-only capture of the node the PathWalker's `TypeOf` carrier arm
// produces after resolving the value root, projecting the carrier's path,
// and applying its `type_args`. A `TypeOf` carrier reduced mid-walk to a
// `Function` is a non-projectable terminal, so a remaining path segment
// always misses and the walk's RETURN value cannot witness the
// args-application; this capture exposes the arm's resolved node so a unit
// test can assert the instantiation happened. Reset per probe invocation.
#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static LAST_WALK_TYPEOF_RESOLVED: std::cell::Cell<Option<SemanticNodeId>> =
        const { std::cell::Cell::new(None) };
}

// Test-only capture of the `ProjectionMode` the typeof query's INTERNAL
// remaining-path projection (`ProjectPath` inside `build_typeof`'s
// `project_typeof_path`) actually dispatched under. The intermediate-hop
// rule (matching `evaluate.rs` / `raise.rs`) requires that internal
// projection to run in `Navigate` regardless of the caller's outer mode;
// the capture is taken FROM THE KEY the build site constructed — never a
// constant written at the capture site — so a regression to caller-mode
// inheritance flips the captured value and the asserting test goes red.
// Reset per probe invocation.
#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static LAST_WALK_TYPEOF_INTERNAL_PATH_MODE: std::cell::Cell<Option<ProjectionMode>> =
        const { std::cell::Cell::new(None) };
}

/// Record the `ProjectionMode` an internal typeof-path projection's
/// `ProjectPath` key actually carried. Called from the build site that
/// constructs the key. Test-only.
#[cfg(any(test, feature = "test-support"))]
pub(super) fn observe_typeof_internal_path_mode(mode: ProjectionMode) {
    LAST_WALK_TYPEOF_INTERNAL_PATH_MODE.with(|c| c.set(Some(mode)));
}

/// Drive a `ProjectPath` over `base`/`path` and return the `ProjectionMode`
/// the typeof query's INTERNAL remaining-path projection actually
/// dispatched its `ProjectPath` read under (captured from the constructed
/// key inside `build_typeof`'s `project_typeof_path`), or `None` if no
/// internal path projection ran / the carrier had an empty internal path.
/// Test-only entry point.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[must_use]
pub fn probe_walk_typeof_internal_path_mode<C: crate::resolver_core::ResolverCapabilities>(
    dispatch: &ProjectSemanticDispatch<'_, C>,
    base: SemanticNodeId,
    path: verter_type_expr::OwnedSlice<PathSegment>,
    context: crate::semantic_query::ProjectionReductionContext,
) -> Option<ProjectionMode> {
    LAST_WALK_TYPEOF_INTERNAL_PATH_MODE.with(|c| c.set(None));
    let _ = dispatch.execute_type_node(SemanticQueryKey::ProjectPath {
        base,
        path,
        context,
    });
    LAST_WALK_TYPEOF_INTERNAL_PATH_MODE.with(std::cell::Cell::get)
}

/// Drive a `ProjectPath` over `base`/`path` and return the node the
/// PathWalker's `TypeOf` carrier arm produced after applying the carrier's
/// `type_args` (the post-resolution, post-projection, post-instantiation
/// node), or `None` if the arm did not fire. Test-only entry point mirroring
/// [`probe_max_walker_frame_depth`].
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[must_use]
pub fn probe_walk_typeof_resolved<C: crate::resolver_core::ResolverCapabilities>(
    dispatch: &ProjectSemanticDispatch<'_, C>,
    base: SemanticNodeId,
    path: verter_type_expr::OwnedSlice<PathSegment>,
    context: crate::semantic_query::ProjectionReductionContext,
) -> Option<SemanticNodeId> {
    LAST_WALK_TYPEOF_RESOLVED.with(|c| c.set(None));
    let _ = dispatch.execute_type_node(SemanticQueryKey::ProjectPath {
        base,
        path,
        context,
    });
    LAST_WALK_TYPEOF_RESOLVED.with(std::cell::Cell::get)
}

/// Diagnostic emitted by the shallow-mode terminal-surface walker. The
/// memo replays diagnostics on warm reads via `CacheRead.walker_diagnostics`.
/// Variants describe non-fatal observations (cycle short-circuits, open
/// conditionals, pathological-input cap) so consumers can render
/// human-readable messages without re-walking the graph.
#[derive(Debug, PartialEq, Eq, Hash)]
pub enum ShallowDiagnostic {
    /// The connected root demand exhausted its projection/evaluation work
    /// envelope while identities were still changing. This is operational
    /// partiality, not a semantic cycle or an unresolved-reference carrier.
    ProjectionWorkLimit { root: SemanticNodeId },
    /// The connected root demand exceeded the separate nested host-query
    /// boundary limit. Heap-owned structural traversal does not count toward
    /// this rail.
    ConnectedQueryDepthLimit { root: SemanticNodeId },
    /// The connected root demand exhausted its construction-byte allowance:
    /// operational partiality, like the work envelope.
    ConnectedMemoryLimit { root: SemanticNodeId },
    /// `T & T` — duplicate intersection arm short-circuited so the
    /// walker does not re-enter an arm that contributes nothing new.
    DuplicateArmShortCircuited { node: SemanticNodeId },
    /// True graph cycle detected during shallow-mode walk; the walker
    /// terminates the offending arm without contribution.
    CycleShortCircuited { node: SemanticNodeId },
    /// `Instantiate` in `Navigate` mode
    /// (`context.projection_reduction.mode = Navigate`) returned `Recursive`
    /// — the declaration referenced itself transitively. Carries the
    /// declaration identity for diagnostic context.
    CyclicInstantiation { decl: DeclIdentity },
    /// `Instantiate` returned an `Error(QueryError)` with a fatal
    /// query-level failure during shallow-mode synthesis. Carries the
    /// declaration identity and the underlying error so consumers can
    /// distinguish missing declarations from budget exhaustion.
    InstantiationError {
        decl: DeclIdentity,
        error: DiagnosticError,
    },
    /// Open conditional encountered at empty-path Shallow terminal —
    /// no branch was selected, so the walker yields the empty surface
    /// for the conditional's contribution.
    OpenConditional { node: SemanticNodeId },
    /// Pathological input — the walker's visited set exceeded the
    /// 10_000-node cap. `cache_suppress` is set so the result is not
    /// promoted to the memo.
    PathologicalInput { root: SemanticNodeId },
    /// One arm of a Union evaluated to a non-Object surface; the
    /// merged surface drops members for that arm per the union rule
    /// (member surface = members in ALL arms).
    UnionArmEmpty {
        union_node: SemanticNodeId,
        arm_index: usize,
    },
    /// Empty-path Shallow over an `ObjectSpreadProgram` root or arm whose
    /// correlated formula is OPEN (residual operand) or MULTI-ALTERNATIVE
    /// (correlated branches): `SurfaceView::closed()` is total, so no
    /// honest closed `Object` materialisation exists. The terminal returns
    /// the construction program itself as the typed open evidence with
    /// `result_is_partial` + `cache_suppress` set; consumers needing
    /// positive member names go through the correlated spread query.
    OpenSpreadProgram { node: SemanticNodeId },
    /// A SURFACE-COMPOSITION reference arm (a heritage `extends` parent,
    /// an intersection / union arm) failed to resolve during shallow-mode
    /// synthesis, so the walker dropped its contribution. Carries the
    /// reference's head name plus the canonical file whose declaration
    /// authored the arm, so consumers can classify the miss (import-backed
    /// vs ambient) without re-walking. Never emitted for the ROOT node —
    /// a root-level miss is the caller's missing-dependency channel and
    /// must not double-report.
    UnresolvedSurfaceArm {
        name: verter_session_query::retention::owned::OwnedStr,
        owner_canonical: verter_session_query::retention::owned::OwnedStr,
        owner: verter_type_expr::TopLevelOwnerId,
    },
    /// A flow-bearing root whose reducer is still pending
    /// (`FlowNarrowingAt` / `ContextualTypeAt`) answered with its
    /// OPERATION-SPECIFIC typed gap: the recorded reason the answer is
    /// absent, surfaced alongside the `Error(Miss)` + partial/ReturnOnly
    /// rails. Never a fabricated value.
    PendingFlowRoot {
        /// The operation-specific gap the pending root surfaces.
        gap: verter_session_query::flow::policy::FlowGap,
    },
    /// TS2859: one relation check recorded as many structured comparisons
    /// as its allowance holds and was refused. The relation recovers as
    /// false, a resource partial of the operation budget; this names the
    /// check's two subjects — the source and target the checker's message
    /// prints. An operation's refusal travels with every read composed
    /// over it ([`Self::is_operation_refusal`]).
    RelationTooComplex {
        /// The check's source.
        source: SemanticNodeId,
        /// The check's target.
        target: SemanticNodeId,
    },
}

impl ShallowDiagnostic {
    /// A fixture copy. Test builds only: production consumers borrow the
    /// carrier from the lease that owns its operands.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn copy_for_tests(&self) -> Self {
        self.clone()
    }

    /// Copy inside the owning crate. A consumer borrows this carrier from the lease that owns its graph operands; there is no public detached copy.
    #[allow(
        clippy::clone_on_copy,
        reason = "an exhaustive field copy, so a new field cannot be skipped"
    )]
    pub(crate) fn clone(&self) -> Self {
        match self {
            Self::ProjectionWorkLimit { root } => Self::ProjectionWorkLimit { root: root.clone() },
            Self::ConnectedQueryDepthLimit { root } => {
                Self::ConnectedQueryDepthLimit { root: root.clone() }
            }
            Self::ConnectedMemoryLimit { root } => {
                Self::ConnectedMemoryLimit { root: root.clone() }
            }
            Self::DuplicateArmShortCircuited { node } => {
                Self::DuplicateArmShortCircuited { node: node.clone() }
            }
            Self::CycleShortCircuited { node } => Self::CycleShortCircuited { node: node.clone() },
            Self::CyclicInstantiation { decl } => Self::CyclicInstantiation { decl: decl.clone() },
            Self::InstantiationError { decl, error } => Self::InstantiationError {
                decl: decl.clone(),
                error: error.clone(),
            },
            Self::OpenConditional { node } => Self::OpenConditional { node: node.clone() },
            Self::PathologicalInput { root } => Self::PathologicalInput { root: root.clone() },
            Self::UnionArmEmpty {
                union_node,
                arm_index,
            } => Self::UnionArmEmpty {
                union_node: union_node.clone(),
                arm_index: arm_index.clone(),
            },
            Self::OpenSpreadProgram { node } => Self::OpenSpreadProgram { node: node.clone() },
            Self::UnresolvedSurfaceArm {
                name,
                owner_canonical,
                owner,
            } => Self::UnresolvedSurfaceArm {
                name: name.clone(),
                owner_canonical: owner_canonical.clone(),
                owner: owner.clone(),
            },
            Self::PendingFlowRoot { gap } => Self::PendingFlowRoot { gap: gap.clone() },
            Self::RelationTooComplex { source, target } => Self::RelationTooComplex {
                source: source.clone(),
                target: target.clone(),
            },
        }
    }
}

/// The walker diagnostics a read delivers.
///
/// A sealed, self-charged list: clones share one allocation and its one
/// charge, released with the last handle, and the diagnostics are reachable
/// only by borrow. Every empty list is the one process-static empty list,
/// which no owner charges.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct WalkerDiagnostics(
    verter_session_query::retention::owned::Owned<Box<[ShallowDiagnostic]>>,
);

impl WalkerDiagnostics {
    /// A list of `diagnostics`, in order.
    #[must_use]
    pub fn new(diagnostics: impl Into<Vec<ShallowDiagnostic>>) -> Self {
        let diagnostics: Vec<ShallowDiagnostic> = diagnostics.into();
        if diagnostics.is_empty() {
            return crate::semantic_query_memo::empty_diagnostics();
        }
        Self(verter_session_query::retention::owned::Owned::new(
            diagnostics.into_boxed_slice(),
        ))
    }

    /// The process-static empty list. Only its static initialiser calls
    /// this.
    pub(crate) fn static_empty() -> Self {
        Self(verter_session_query::retention::owned::Owned::new(
            Box::new([]),
        ))
    }

    /// The owned allocation behind a nonempty list; `None` for the static
    /// empty list.
    pub(crate) fn owned(
        &self,
    ) -> Option<&verter_session_query::retention::owned::Owned<Box<[ShallowDiagnostic]>>> {
        (!self.is_empty()).then_some(&self.0)
    }

    /// Whether two lists share one allocation.
    #[must_use]
    pub fn ptr_eq(this: &Self, other: &Self) -> bool {
        verter_session_query::retention::owned::Owned::ptr_eq(&this.0, &other.0)
    }

    /// Bytes this list's charge holds; `None` while no owner charged it.
    #[must_use]
    pub fn charge_bytes(&self) -> Option<usize> {
        self.0.charge_bytes()
    }
}

impl std::ops::Deref for WalkerDiagnostics {
    type Target = [ShallowDiagnostic];
    fn deref(&self) -> &[ShallowDiagnostic] {
        &self.0
    }
}

impl std::fmt::Debug for WalkerDiagnostics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl Default for WalkerDiagnostics {
    fn default() -> Self {
        crate::semantic_query_memo::empty_diagnostics()
    }
}

impl From<Vec<ShallowDiagnostic>> for WalkerDiagnostics {
    fn from(diagnostics: Vec<ShallowDiagnostic>) -> Self {
        Self::new(diagnostics)
    }
}

impl verter_session_query::retention::owned::Measured for ShallowDiagnostic {
    fn heap_bytes(
        &self,
        aliases: &mut verter_session_query::retention::allocation::AliasSet,
    ) -> usize {
        crate::semantic_query::allocation_footprint::OwnedHeap::owned_heap_bytes(self, aliases)
    }
}

/// The query failure a diagnostic records. Consumers render it; its graph
/// operands (a recursive back-edge's arguments) stay with the read that
/// delivered the diagnostic, so the error has no public copy and no
/// borrowed `QueryError` view to copy from.
#[derive(PartialEq, Eq, Hash)]
pub struct DiagnosticError(pub(crate) QueryError);

impl DiagnosticError {
    /// Record a fixture failure. Production diagnostics are minted by the
    /// shallow walker.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn for_tests(error: QueryError) -> Self {
        Self(error)
    }

    /// Whether the recorded failure is a fatal query-level failure.
    #[must_use]
    pub fn is_fatal(&self) -> bool {
        is_fatal_query_error(&self.0)
    }

    pub(crate) fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl std::fmt::Debug for DiagnosticError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl ShallowDiagnostic {
    /// Whether this records an operation's own refusal at its allowance:
    /// a diagnostic the checker reports wherever the refused operation's
    /// recovery is consumed, so it rides out of the read that refused it
    /// into every enclosing build, warm and cold alike. Every other
    /// diagnostic describes only the read that emitted it.
    #[must_use]
    pub fn is_operation_refusal(&self) -> bool {
        matches!(self, Self::RelationTooComplex { .. })
    }
}

/// Build output threaded through `build_project_path` so the dispatch
/// build-closure layer can observe walker diagnostics + the
/// `cache_suppress` aggregation produced by the shallow-mode terminal-
/// surface synthesiser. For non-walker builds (`ResolveDecl`,
/// `Instantiate`, `KeyOf`, etc.), the existing `(QueryResult, DepSignature)`
/// shape coerces via `From` — those builds preserve their tuple
/// signature unchanged.
///
/// `observed_self_roots` carries every `(canonical, observed_hash)`
/// self-root the cold build captured at the value source — the keyed
/// canonical for `ResolveDecl` / `TypeOf` / `Instantiate` /
/// `ResolveMacroPayload`, or the file-derived origin of every input
/// node for the node kinds keyed by interned `SemanticNodeId`s. The
/// shared cold-build helper feeds these to
/// [`crate::semantic_query_memo::semantic_graph_read_set_signature`] so
/// the published memo entry is self-version-rooted: a warm read
/// validates each self-root `FileWholeHash` strictly. The hash is the
/// content version the builder *observed* — never re-read at
/// signature-build time.
///
/// `cache_suppress` (already on this struct) carries the
/// non-cacheable signal: a build that needs a self-root but cannot
/// observe it (an evicted / deleted scope artifact) sets `cache_suppress`
/// so the memo refuses admission while the value still flows to the
/// caller.
/// One deferred prefix-backfill record. Accumulated during a
/// `build_project_path` walk; published into the warm map AFTER the
/// shared cold-build helper finalises the fact tracer so each
/// backfilled entry's carrier holds the same path-precise fact
/// signature as the parent entry. See
/// [`crate::project_semantic_dispatch::build::backfill_prefixes`] for
/// the producer and the shared cold-build helper for the publication
/// point.
#[derive(Debug, Clone)]
pub struct PrefixBackfill {
    pub key: crate::semantic_query::SemanticQueryKey,
    pub node: SemanticNodeId,
    /// What computing the prefix cost: the hops up to it, sealed as the
    /// walk reached it. A prefix without one is never published.
    pub cost_receipt:
        Option<Arc<crate::project_semantic_dispatch::cost_receipt::DemandCostReceipt>>,
    /// The §3.4 materialised-record set for this prefix hop — a single
    /// `Demand::navigate(prefix_path)` point (intermediate hops run
    /// `Navigate`, §3.5). Recorded by the walk, NOT the nominal request:
    /// the prefix family's published entry self-satisfies a `Navigate`
    /// request at its own path, and a `Shallow`/`Expanded` request at that
    /// path misses (a deep terminal never expanded the prefix).
    pub satisfied_projection: crate::semantic_query::demand::MaterializedSet,
}

#[derive(Debug)]
pub struct QueryBuildOutput<T = SemanticNodeId> {
    pub result: QueryResult<T>,
    pub dep_signature: DepSignature,
    pub walker_diagnostics: Vec<ShallowDiagnostic>,
    /// **Inner-memo non-cacheability** — see
    /// [`crate::semantic_query::CacheRead::cache_suppress`]. Gates memo
    /// admission only; NOT the partial-result signal.
    pub cache_suppress: bool,
    /// **The completeness this build's read observed** — the stored
    /// authority for partiality and its classes (see
    /// [`crate::semantic_query::CacheRead::result_is_partial`] /
    /// [`crate::semantic_query::CacheRead::partial_reasons`]). Set at the
    /// budget exits and the walker fatal/pathological paths; folded
    /// through nested reads. Gates the component-meta + shape/materialize
    /// warm caches. The shared cold-build helper copies it onto the
    /// returned `CacheRead` so a partial's CLASS survives the query/build
    /// boundary. Memo settlement adopts the typed fact from this field and
    /// the producer's interpretation, never from a parallel quality flag.
    pub completeness: crate::semantic_query::ResultCompleteness,
    /// A bounded interpretation established by the producer's completed
    /// structural outcome. Causes and incidental markers cannot mint one.
    pub approximation: Option<super::projection_fact::ProjectionInterpretation>,
    /// The §18 provenance taint of this build's value: how trustworthy the
    /// inputs that produced it were. Defaults to
    /// [`ResultTaint::Clean`](crate::semantic_query::ResultTaint::Clean).
    /// `taint` is currently always `Clean`; non-`Clean` taint is produced by
    /// the §18.4 input-degradation producers (parser error-recovery, the
    /// resolver degrading an unresolved reference, the completion fence's
    /// torn-read detection), and the admission arms for it are exercised by
    /// the [`admit_decision`](crate::semantic_query::admit::admit_decision)
    /// unit tests. The shared cold-build helper feeds this field to
    /// `admit_decision`: the §18.2 non-admission rule gates `Warm` on the
    /// rooting FACT in the `ReadSetSignature`, narrowed by this taint class.
    /// A `Clean` taint over a soundly-rooted carrier publishes warm.
    pub taint: crate::semantic_query::ResultTaint,
    /// Every `(canonical, observed_hash)` self-root the cold build
    /// captured at the value source — the keyed canonical for
    /// `ResolveDecl` / `TypeOf` / `Instantiate` / `ResolveMacroPayload`,
    /// or the file-derived origin of every input node for the node
    /// kinds keyed by interned `SemanticNodeId`s. The shared cold-build
    /// helper feeds these to
    /// [`crate::semantic_query_memo::semantic_graph_read_set_signature`]
    /// so the published memo entry is self-version-rooted. Empty for
    /// builds whose result is fully structural (no file-derived
    /// dependency).
    ///
    /// A `Vec` (not an inline `SmallVec`) keeps `QueryBuildOutput`
    /// compact on the stack: this struct is moved through every
    /// `build_*` → `execute_cooperative` hop, and a deeply-nested type
    /// resolution carries one per recursion frame.
    pub observed_self_roots: Vec<crate::semantic_query_memo::ObservedGraphSelfRoot>,
    /// The completed self-version-rooted carrier for the published
    /// memo entry — built by the shared cold-build helper from
    /// [`Self::observed_self_roots`] and the traced fact set via
    /// [`crate::semantic_query_memo::semantic_graph_read_set_signature`].
    ///
    /// `None` BEFORE the shared cold-build helper post-processes the
    /// raw build output (the build closures never set it). After
    /// post-processing, **memo admission is decided by
    /// [`Self::cache_suppress`], not by the presence of this carrier**:
    /// a cacheable build carries the self-version-rooted carrier the
    /// memo publishes; a non-cacheable build whose self-rooting failed
    /// (`semantic_graph_read_set_signature` → `None`) still carries a
    /// NON-ADMITTED carrier holding its traced cross-file dep facts so
    /// the cooperative-admission winner can broadcast them to joiners.
    /// Only a mutation-unstable build (no fact list it can root) leaves
    /// this `None`. Whatever carrier is present, `warm_publish_one` / the
    /// in-flight joiner state / prefix-backfill publish or broadcast it
    /// verbatim — they NEVER reconstruct facts from the legacy fence.
    ///
    /// `Box`ed so the in-line `None` case (the raw build-closure
    /// output, on every recursion frame of a deep type resolution)
    /// costs one pointer rather than an inline `ReadSetSignature`.
    pub graph_carrier: Option<Box<verter_session_query::facts::fact_cache::ReadSetSignature>>,
    /// The self-root canonicals recorded on the published
    /// [`crate::semantic_query_memo::MemoEntry`] so a warm read
    /// validates each one's self-root `FileWholeHash` strictly. Derived
    /// by the shared cold-build helper from [`Self::observed_self_roots`].
    /// Empty before post-processing and for structural builds.
    pub self_root_canonicals: Arc<[Arc<str>]>,
    /// Pending prefix-backfill records. The walker pushes one entry
    /// per linear intermediate; the shared cold-build helper publishes
    /// them AFTER the fact tracer finalises so backfilled memo entries
    /// carry the parent's authoritative carrier (the same
    /// self-version-rooted [`Self::graph_carrier`]).
    pub pending_prefix_backfills: Vec<PrefixBackfill>,
    /// The §3.4 **materialised-record set** this build actually produced —
    /// for a path walk, the terminal point at the full path PLUS one
    /// `Demand::navigate(prefix)` per walked intermediate (§3.5); for a
    /// non-path build, left EMPTY here and defaulted to the single
    /// terminal point for the canonical key by the cold-build helper. NOT
    /// the nominal request demand. Recorded onto the published
    /// [`crate::semantic_query_memo::MemoEntry`] and consulted by the
    /// warm-hit `cached_satisfies` gate.
    pub satisfied_projection: crate::semantic_query::demand::MaterializedSet,
    /// The flow-completeness proof of a `FlowReturn` build: the sole
    /// warm-admission authority for the `FlowReturn` family. `Some` ONLY
    /// when the flow-solve finalizer minted a `Complete` outcome for this
    /// build's exact demand; `None` for every non-flow build (no
    /// allocation) and for every unproven flow build. The family memo
    /// REQUIRES it whenever the prepared key is `FlowReturn` — storage
    /// may veto a proof-bearing result, but never promotes a proofless
    /// one.
    pub flow_completion: Option<crate::project_semantic_dispatch::flow_solve::CompleteFlowResult>,
}

impl<T> From<(QueryResult<T>, DepSignature)> for QueryBuildOutput<T> {
    #[inline]
    fn from((result, dep_signature): (QueryResult<T>, DepSignature)) -> Self {
        Self {
            result,
            dep_signature,
            walker_diagnostics: Vec::new(),
            cache_suppress: false,
            completeness: crate::semantic_query::ResultCompleteness::Complete,
            approximation: None,
            taint: crate::semantic_query::ResultTaint::Clean,
            observed_self_roots: Vec::new(),
            graph_carrier: None,
            self_root_canonicals: Arc::from([]),
            pending_prefix_backfills: Vec::new(),
            satisfied_projection: crate::semantic_query::demand::MaterializedSet::empty(),
            flow_completion: None,
        }
    }
}

impl From<QueryBuildOutput<SemanticNodeId>>
    for QueryBuildOutput<crate::semantic_query::SemanticQueryValue>
{
    fn from(output: QueryBuildOutput<SemanticNodeId>) -> Self {
        let result = match output.result {
            QueryResult::Value(node) => {
                QueryResult::Value(crate::semantic_query::SemanticQueryValue::TypeNode(node))
            }
            QueryResult::Recursive(node) => QueryResult::Recursive(node),
            QueryResult::Error(error) => QueryResult::Error(error),
        };
        Self {
            result,
            dep_signature: output.dep_signature,
            walker_diagnostics: output.walker_diagnostics,
            cache_suppress: output.cache_suppress,
            completeness: output.completeness,
            approximation: output.approximation,
            taint: output.taint,
            observed_self_roots: output.observed_self_roots,
            graph_carrier: output.graph_carrier,
            self_root_canonicals: output.self_root_canonicals,
            pending_prefix_backfills: output.pending_prefix_backfills,
            satisfied_projection: output.satisfied_projection,
            flow_completion: output.flow_completion,
        }
    }
}

impl<T> QueryBuildOutput<T> {
    /// Whether this build's result is a partial.
    #[inline]
    #[must_use]
    pub fn result_is_partial(&self) -> bool {
        self.completeness.is_partial()
    }

    /// The classes behind a partial (empty when complete).
    #[inline]
    #[must_use]
    pub fn partial_reasons(&self) -> crate::semantic_query::PartialReasonSet {
        self.completeness.reasons()
    }

    /// The completeness this build observed.
    #[inline]
    #[must_use]
    pub fn completeness(&self) -> crate::semantic_query::ResultCompleteness {
        self.completeness
    }

    /// Mark the build partial without naming a class (a genuine
    /// unclassified partial). Existing classes are kept.
    #[inline]
    pub fn mark_partial(&mut self) {
        self.merge_completeness(crate::semantic_query::ResultCompleteness::Partial(
            crate::semantic_query::PartialReasonSet::empty(),
        ));
    }

    /// Mark the build partial and union `reasons` into its classes.
    #[inline]
    pub fn mark_partial_with(&mut self, reasons: crate::semantic_query::PartialReasonSet) {
        self.merge_completeness(crate::semantic_query::ResultCompleteness::Partial(reasons));
    }

    /// Fold another observed completeness in (`Partial` dominates).
    #[inline]
    pub fn merge_completeness(&mut self, other: crate::semantic_query::ResultCompleteness) {
        self.completeness = self.completeness.merge(other);
    }

    /// Fold a nested partiality flag in (never clears).
    #[inline]
    pub fn fold_partial(&mut self, partial: bool) {
        if partial {
            self.mark_partial();
        }
    }

    /// Union `reasons` into the classes; a non-empty set makes the build
    /// partial (a class exists only on a partial).
    #[inline]
    pub fn add_partial_reasons(&mut self, reasons: crate::semantic_query::PartialReasonSet) {
        if !reasons.is_empty() {
            self.mark_partial_with(reasons);
        }
    }

    pub fn map_result<U>(
        self,
        map: impl FnOnce(QueryResult<T>) -> QueryResult<U>,
    ) -> QueryBuildOutput<U> {
        QueryBuildOutput {
            result: map(self.result),
            dep_signature: self.dep_signature,
            walker_diagnostics: self.walker_diagnostics,
            cache_suppress: self.cache_suppress,
            completeness: self.completeness,
            approximation: self.approximation,
            taint: self.taint,
            observed_self_roots: self.observed_self_roots,
            graph_carrier: self.graph_carrier,
            self_root_canonicals: self.self_root_canonicals,
            pending_prefix_backfills: self.pending_prefix_backfills,
            satisfied_projection: self.satisfied_projection,
            flow_completion: self.flow_completion,
        }
    }

    /// Attach the cold build's observed self-roots and return `self`.
    ///
    /// Builders that produce a `(QueryResult, DepSignature)` tuple coerce
    /// via the [`From`] impl above (self-roots empty), then call this to
    /// record the `(canonical, observed_hash)` self-root pairs the build
    /// captured at the value source. The shared cold-build helper feeds
    /// these to
    /// [`crate::semantic_query_memo::semantic_graph_read_set_signature`].
    #[inline]
    #[must_use]
    pub fn with_observed_self_roots(
        mut self,
        roots: impl IntoIterator<Item = crate::semantic_query_memo::ObservedGraphSelfRoot>,
    ) -> Self {
        self.observed_self_roots.extend(roots);
        self
    }
}

/// Outcome of projecting an `ObjectSpreadProgram` at the empty-path
/// Shallow terminal (root or nested arm): only a single closed
/// alternative is an honest closed surface; every other shape is typed
/// open evidence.
enum ProgramShallowProjection {
    /// Exactly one closed alternative — the only completeness proof.
    SingleClosed(SurfaceView),
    /// Open residual or correlated multi-branch formula.
    OpenOrCorrelated(Vec<crate::semantic_query::ObjectProjectionAlternative>),
    /// The projection re-entered an in-flight query.
    Recursive,
    /// The projection failed with a query error.
    Failed,
}

/// Whether a NON-EMPTY projected path's terminal has a one-level surface
/// for the Shallow terminal to synthesise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProjectedTerminalSurface {
    /// An object-shaped terminal (object, intersection, merged
    /// declaration, spread program, or a union of those): synthesise its
    /// surface.
    Structural,
    /// A reference or deferred carrier (or a union reaching one, with no
    /// surfaceless arm): synthesise the surface its body contributes, and
    /// keep the carrier when that body contributes none.
    Carrier,
    /// A scalar, array, tuple, callable, binder or other surfaceless
    /// terminal, or a union with such an arm: the terminal IS the
    /// projection's answer.
    Surfaceless,
}

/// What the Shallow terminal synthesis returns when no arm of the walk
/// contributed a surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SurfacelessWalk {
    /// The empty whole-surface projection's contract: an empty `Object`.
    EmptySurface,
    /// A projected carrier terminal: the terminal itself.
    KeepTerminal,
}

/// Transient walker-internal surface representation. Not interned in the
/// semantic graph — only the final merged surface is interned via
/// `SemanticNodeData::Object` once synthesis completes.
///
/// Carries the COMPLETE one-level surface fact set so the empty-path Shallow
/// projection (`expand_empty_path_shallow_terminal_surface`) reconstructs a
/// full `SurfaceView` rather than dropping signatures (the load-bearing fix
/// for the type-resolution unification): named members PLUS call signatures,
/// construct signatures, index signatures, and the keyspace. Members stay
/// shallow — each `value` is a `SemanticNodeId`, never an expanded body.
#[derive(Debug, Default)]
pub struct ShallowSurface {
    /// Resolver-ordered stream. This is the only ordering authority; the
    /// kind-specific vectors below are derived indexes.
    pub entries: Vec<ShallowSurfaceEntry>,
    pub members: Vec<ShallowSurfaceMember>,
    /// Call signatures (`(args): ret`) carried verbatim from the contributing
    /// `SurfaceView`. Each id is a `Function`-shaped node.
    pub call_signatures: Vec<SemanticNodeId>,
    /// Construct signatures (`new (args): ret`) carried verbatim.
    pub construct_signatures: Vec<SemanticNodeId>,
    /// Index signatures (`[k: K]: V`) carried verbatim.
    pub index_signatures: Vec<crate::semantic_query::IndexSignature>,
    /// Keyspace node when the surface is a mapped/keyspace carrier; `None`
    /// for an ordinary object surface.
    pub keyspace: Option<SemanticNodeId>,
}

impl ShallowSurface {
    /// A fixture copy. Test builds only: production consumers borrow the
    /// carrier from the lease that owns its operands.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn copy_for_tests(&self) -> Self {
        self.clone()
    }

    /// Copy inside the owning crate; there is no public detached copy of the graph operands it carries.
    #[allow(
        clippy::clone_on_copy,
        reason = "an exhaustive field copy, so a new field cannot be skipped"
    )]
    pub(crate) fn clone(&self) -> Self {
        Self {
            entries: self
                .entries
                .iter()
                .map(ShallowSurfaceEntry::clone)
                .collect(),
            members: self
                .members
                .iter()
                .map(ShallowSurfaceMember::clone)
                .collect(),
            call_signatures: self.call_signatures.clone(),
            construct_signatures: self.construct_signatures.clone(),
            index_signatures: self
                .index_signatures
                .iter()
                .map(crate::semantic_query::IndexSignature::clone)
                .collect(),
            keyspace: self.keyspace.clone(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ShallowSurfaceEntry {
    Member(ShallowSurfaceMember),
    CallSignature(SemanticNodeId),
    ConstructSignature(SemanticNodeId),
    IndexSignature(crate::semantic_query::IndexSignature),
}

impl ShallowSurfaceEntry {
    /// Copy inside the owning crate; there is no public detached copy of the graph operands it carries.
    #[allow(
        clippy::clone_on_copy,
        reason = "an exhaustive field copy, so a new field cannot be skipped"
    )]
    pub(crate) fn clone(&self) -> Self {
        match self {
            Self::Member(v0) => Self::Member(v0.clone()),
            Self::CallSignature(v0) => Self::CallSignature(v0.clone()),
            Self::ConstructSignature(v0) => Self::ConstructSignature(v0.clone()),
            Self::IndexSignature(v0) => Self::IndexSignature(v0.clone()),
        }
    }
}

/// One member contribution while the walker is merging arms. Carries the
/// surface-level optionality / readonly bits so intersection/union merges
/// can implement the TS rules (intersection: required-wins +
/// readonly-OR; union: members in all arms).
///
/// `declared_in_macro_type_arg` propagates the macro own-body bit from
/// `SurfaceMember` through the dispatch walker's intermediate state so
/// `surface_view_from_shallow` can reconstruct an accurate `SurfaceView`.
/// `merge_role` propagates the surface-merge role (OwnBody / Heritage /
/// Authored) so the intersection merge can apply own-body-shadows-heritage
/// ONLY to real interface/class heritage (not authored intersections).
#[derive(Debug, PartialEq, Eq)]
pub struct ShallowSurfaceMember {
    pub key: crate::semantic_query::AuthoredPropertyKey,
    pub value: SemanticNodeId,
    pub optional: bool,
    pub readonly: bool,
    pub method_kind: Option<verter_type_expr::ObjectMethodKind>,
    pub has_implementation_body: bool,
    /// Declared accessibility, carried verbatim from the source
    /// [`SurfaceMember`] through the walker's intermediate state so the
    /// empty-path Shallow projection round-trip is lossless. A member produced
    /// by an intersection / union / inherited merge carries the MOST-RESTRICTIVE
    /// accessibility across its contributing arms (the shared merge rule): it is
    /// `Public` only when Public in EVERY contributor; a member non-public in
    /// any contributor stays non-public.
    pub visibility: verter_type_expr::MemberVisibility,
    pub declared_in_macro_type_arg: crate::semantic_query::MacroOwnBodyStamp,
    pub merge_role: crate::semantic_query::MergeRoleStamp,
    /// OXC declaration-site spans, carried verbatim from the source
    /// [`SurfaceMember`] through the walker's intermediate state so the
    /// empty-path Shallow projection round-trip is lossless for member
    /// provenance.
    pub spans: verter_type_expr::MemberSpans,
    /// Canonical declaration file of the source member, carried verbatim from
    /// [`SurfaceMember::declaration_origin`] so the Shallow round-trip pairs
    /// the member's spans with its real declaration file (not its value-node
    /// scope).
    pub declaration_origin: Option<verter_type_expr::OwnedStr>,
    /// Excess-property provenance, carried verbatim from
    /// [`SurfaceMember::excess_origin`] through the walker's intermediate
    /// state so shallow projections round-trip it losslessly. A member
    /// SYNTHESIZED from multiple contributors (union common-member,
    /// intersection merge) is `NonLiteral` — merge synthesis is not a literal
    /// materialization; a verbatim single-source carry preserves the source
    /// origin.
    pub excess_origin: verter_type_expr::ExcessPropertyOrigin,
}

impl ShallowSurfaceMember {
    /// Copy inside the owning crate; there is no public detached copy of the
    /// graph operands a member carries.
    pub(crate) fn clone(&self) -> Self {
        Self {
            key: self.key.clone(),
            value: self.value,
            optional: self.optional,
            readonly: self.readonly,
            method_kind: self.method_kind,
            has_implementation_body: self.has_implementation_body,
            visibility: self.visibility,
            declared_in_macro_type_arg: self.declared_in_macro_type_arg,
            merge_role: self.merge_role,
            spans: self.spans,
            declaration_origin: self.declaration_origin.clone(),
            excess_origin: self.excess_origin,
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl ShallowSurfaceMember {
    /// Ordinary string key for explicitly string-only surface consumers.
    #[must_use]
    pub fn string_name(&self) -> Option<&str> {
        self.key.as_string()
    }
}

impl ShallowSurface {
    #[must_use]
    pub fn from_entries(
        entries: Vec<ShallowSurfaceEntry>,
        keyspace: Option<SemanticNodeId>,
    ) -> Self {
        let mut members = Vec::new();
        let mut call_signatures = Vec::new();
        let mut construct_signatures = Vec::new();
        let mut index_signatures = Vec::new();
        for entry in &entries {
            match entry {
                ShallowSurfaceEntry::Member(member) => members.push(member.clone()),
                ShallowSurfaceEntry::CallSignature(node) => call_signatures.push(*node),
                ShallowSurfaceEntry::ConstructSignature(node) => {
                    construct_signatures.push(*node);
                }
                ShallowSurfaceEntry::IndexSignature(signature) => {
                    index_signatures.push(signature.clone());
                }
            }
        }
        Self {
            entries,
            members,
            call_signatures,
            construct_signatures,
            index_signatures,
            keyspace,
        }
    }

    /// Empty surface contribution — used when an arm cannot yield any
    /// members (open conditional, non-Object terminal, instantiation
    /// recursion).
    #[inline]
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// Build a `ShallowSurface` from a `SurfaceView`. The members are
    /// cloned shallowly — `value` is a `SemanticNodeId` (Copy), so the
    /// clone cost is the authored key carrier. `declared_in_macro_type_arg`
    /// and `merge_role` propagate from each `SurfaceMember` so the walker's
    /// intermediate state preserves the provenance bit AND the merge role
    /// through intersection / union merges. Call / construct / index
    /// signatures and the keyspace are carried verbatim so the empty-path
    /// Shallow projection no longer drops them.
    #[must_use]
    pub(crate) fn from_object(view: &SurfaceView) -> Self {
        let entries = view
            .entries
            .iter()
            .map(|entry| match entry {
                SurfaceEntry::Member(m) => {
                    ShallowSurfaceEntry::Member(shallow_member_from_surface(m))
                }
                SurfaceEntry::CallSignature(node) => ShallowSurfaceEntry::CallSignature(*node),
                SurfaceEntry::ConstructSignature(node) => {
                    ShallowSurfaceEntry::ConstructSignature(*node)
                }
                SurfaceEntry::IndexSignature(signature) => {
                    ShallowSurfaceEntry::IndexSignature(signature.clone())
                }
            })
            .collect();
        Self::from_entries(entries, view.keyspace)
    }
}

/// Convert a `SurfaceMember` into the walker's intermediate member form,
/// carrying every provenance field verbatim (lossless shallow round-trip).
fn shallow_member_from_surface(m: &crate::semantic_query::SurfaceMember) -> ShallowSurfaceMember {
    ShallowSurfaceMember {
        key: m.key.clone(),
        value: m.value,
        optional: m.optional,
        readonly: m.readonly,
        method_kind: m.method_kind,
        has_implementation_body: m.has_implementation_body,
        visibility: m.visibility,
        declared_in_macro_type_arg: m.declared_in_macro_type_arg,
        merge_role: m.merge_role,
        spans: m.spans,
        declaration_origin: m.declaration_origin.clone(),
        excess_origin: m.excess_origin,
    }
}

/// Presence-only member INTERSECTION for POSITIVE-member READERS
/// recursing open `Intersection` carriers — the intersection-rule twin of
/// [`presence_union_members`]: every arm's members accumulate
/// (intersections ADD members), a same-key collision INTERSECTS the
/// values, `optional` is required-wins (required when required in any
/// declaring arm), and `readonly` survives when any arm declares it —
/// the folds [`merge_intersection_surfaces_with_graph`] already
/// implements for the walker's own intersection synthesis. NEVER a
/// completeness claim: the caller owns the incompleteness signal. A
/// single arm bypasses the merge so member fidelity survives verbatim.
#[must_use]
pub(crate) fn presence_intersection_members<M: verter_audit::observe::ObserveExec>(
    graph: crate::semantic_query_memo::GraphIn<'_, M>,
    arm_members: &[Vec<crate::semantic_query::SurfaceMember>],
    meter: crate::project_semantic_dispatch::canonical_algebra::ConstructionMeter<'_>,
    evidence: &mut crate::project_semantic_dispatch::canonical_algebra::CanonicalEvidence,
) -> Vec<crate::semantic_query::SurfaceMember> {
    if let [only] = arm_members {
        return only
            .iter()
            .map(crate::semantic_query::SurfaceMember::clone)
            .collect();
    }
    let arm_surfaces: Vec<Option<ShallowSurface>> = arm_members
        .iter()
        .map(|members| {
            Some(ShallowSurface::from_entries(
                members
                    .iter()
                    .map(|member| ShallowSurfaceEntry::Member(shallow_member_from_surface(member)))
                    .collect(),
                None,
            ))
        })
        .collect();
    match merge_intersection_surfaces_with_graph(graph, &arm_surfaces, meter, evidence) {
        Some(merged) => surface_view_from_shallow(&merged)
            .positive_members()
            .iter()
            .map(crate::semantic_query::SurfaceMember::clone)
            .collect(),
        None => Vec::new(),
    }
}

/// Presence-only member union for POSITIVE-member READERS recursing open
/// carriers (`Union` / `Intersection` / `Conditional`) — the shared read
/// shape for open evidence: a member present in ANY arm is published
/// under the macro enumeration rule (value union on collision,
/// visibility most-restrictive, optional when not universal), NEVER a
/// completeness claim. Callers own the incompleteness signal (walker
/// partial flag, the open-presence resolution arm, or the macro
/// diagnostic envelope). A single arm bypasses the merge so member fidelity
/// (method kind, spans, origins) survives verbatim.
#[must_use]
pub(crate) fn presence_union_members<M: verter_audit::observe::ObserveExec>(
    graph: crate::semantic_query_memo::GraphIn<'_, M>,
    arm_members: &[Vec<crate::semantic_query::SurfaceMember>],
    meter: crate::project_semantic_dispatch::canonical_algebra::ConstructionMeter<'_>,
    evidence: &mut crate::project_semantic_dispatch::canonical_algebra::CanonicalEvidence,
) -> Vec<crate::semantic_query::SurfaceMember> {
    if let [only] = arm_members {
        return only
            .iter()
            .map(crate::semantic_query::SurfaceMember::clone)
            .collect();
    }
    let arm_surfaces: Vec<Option<ShallowSurface>> = arm_members
        .iter()
        .map(|members| {
            Some(ShallowSurface::from_entries(
                members
                    .iter()
                    .map(|member| ShallowSurfaceEntry::Member(shallow_member_from_surface(member)))
                    .collect(),
                None,
            ))
        })
        .collect();
    match merge_union_surfaces_for_macro(graph, &arm_surfaces, meter, evidence) {
        Some(merged) => surface_view_from_shallow(&merged)
            .positive_members()
            .iter()
            .map(crate::semantic_query::SurfaceMember::clone)
            .collect(),
        None => Vec::new(),
    }
}

/// Returns `true` for `QueryError` variants that must propagate through
/// `cache_suppress` so the memo refuses insertion (a pathological input
/// or a budget breach must not warm the shared cache).
#[inline]
fn is_fatal_query_error(err: &QueryError) -> bool {
    matches!(
        err,
        QueryError::BudgetExceeded(_) | QueryError::UnstableState { .. }
    )
}

/// Alias-cycle tracking identity. `(canonical_id, name)`.
type AliasCycleIdentity = (Arc<str>, Arc<str>);

/// The key an indexed access reads through an index signature: a property
/// name no property of the object carries, or a key type that names no
/// property at all (`number`, `string`, a template literal, `symbol`).
#[derive(Clone, Copy)]
enum IndexAccessKey<'a> {
    Name(&'a PropertyKey),
    Type(SemanticNodeId),
}

/// An owned [`IndexAccessKey`], read off a path segment.
enum OwnedIndexAccessKey {
    Name(PropertyKey),
    Type(SemanticNodeId),
}

impl OwnedIndexAccessKey {
    fn borrowed(&self) -> IndexAccessKey<'_> {
        match self {
            Self::Name(name) => IndexAccessKey::Name(name),
            Self::Type(node) => IndexAccessKey::Type(*node),
        }
    }
}

/// How an arm of a union or intersection split reads the segment the
/// composite was split at.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ArmMode {
    /// The arm's own properties only: an intersection's first read
    /// (`getPropertyOfType`'s pass that skips apparent members), since the
    /// composite's index signatures and apparent members are not any one
    /// arm's.
    Own,
    /// A union member's property (`createUnionOrIntersectionProperty`): its
    /// own, else its apparent member, else the index signature that
    /// applies to the name.
    Member,
}

/// The segment position an arm of a union or intersection split reads as
/// its composite decides, and the probe slot the arm reports the surface
/// it settled on to.
#[derive(Clone, Copy)]
struct ArmRead {
    at: usize,
    mode: ArmMode,
    /// `(slot, arm)` in [`PathWalker::arm_probes`].
    probe: Option<(usize, usize)>,
}

/// How an arm that declares no property for the segment its composite
/// was split at read it. An arm that reads its own property reports
/// nothing: its composite then keeps the arms' reads, which is the
/// checker's answer whenever an arm declares the key.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ArmHow {
    /// A member its apparent `Function` / `Object` type adds.
    Apparent,
    /// The index signature that applies to the name.
    Index,
    /// Nothing: the checker's `ReadPartial`.
    Nothing,
    /// An apparent surface its read needs did not settle.
    Undecided,
}

/// The surface one arm of a composite split settled on, and how it read
/// the split's segment — the facts the composite decides with at its join
/// ([`PathWalker::composite_hop`]).
struct ArmProbe {
    view: crate::semantic_query::SurfaceView,
    node: SemanticNodeId,
    how: ArmHow,
}

/// What one arm of a composite split reported.
enum ArmReport {
    /// The surface it settled on and how it read the segment.
    Settled(ArmProbe),
    /// It is itself a union or an intersection: the composite is rebuilt
    /// flat over it (the checker's union and intersection construction).
    Composite(SemanticNodeId),
}

/// The composite a join decides the segment for once its arms reported
/// ([`PathWalker::composite_hop`]).
struct CompositeJoin {
    slot: usize,
    node: SemanticNodeId,
    arms: Arc<[SemanticNodeId]>,
    path: verter_type_expr::OwnedSlice<PathSegment>,
    index: usize,
}

impl<C: crate::resolver_core::ResolverCapabilities> super::ProjectSemanticDispatch<'_, C> {
    /// Whether the program declares the global wrapper the primitive `node`
    /// reads its members from.
    pub(super) fn apparent_wrapper_settles(&self, node: SemanticNodeId, origin: &str) -> bool {
        use super::apparent_type::GlobalWrapper;
        let wrapper = match self.graph().node_data(node).as_deref() {
            Some(SemanticNodeData::Primitive(PrimitiveKind::String)) => "String",
            Some(SemanticNodeData::Primitive(PrimitiveKind::Number)) => "Number",
            Some(SemanticNodeData::Primitive(PrimitiveKind::Boolean)) => "Boolean",
            Some(SemanticNodeData::Primitive(PrimitiveKind::BigInt)) => "BigInt",
            Some(SemanticNodeData::Primitive(PrimitiveKind::Symbol)) => "Symbol",
            Some(SemanticNodeData::Literal(literal)) => match literal {
                verter_type_expr::LiteralValue::String(_) => "String",
                verter_type_expr::LiteralValue::Number(_) => "Number",
                verter_type_expr::LiteralValue::Boolean(_) => "Boolean",
                verter_type_expr::LiteralValue::BigInt(_) => "BigInt",
            },
            _ => return false,
        };
        matches!(
            self.global_wrapper_surface(wrapper, &[], origin),
            GlobalWrapper::Surface(_)
        )
    }

    /// Whether the global `Object` type every object reads declares `name`,
    /// or does not settle.
    pub(super) fn global_object_declares(&self, name: &str, origin: &str) -> bool {
        use super::apparent_type::GlobalWrapper;
        match self.global_wrapper_surface("Object", &[], origin) {
            GlobalWrapper::Absent => false,
            GlobalWrapper::Unsettled => true,
            GlobalWrapper::Surface(object) => {
                let Some(SemanticNodeData::Object(view)) = self
                    .graph()
                    .node_data(object)
                    .as_deref()
                    .map(SemanticNodeData::clone)
                else {
                    return true;
                };
                !matches!(
                    view.project_known_key(&PropertyKey::identifier(Arc::from(name))),
                    crate::semantic_query::SurfaceKeyProjection::AbsentProven
                )
            }
        }
    }
}

/// Whether an apparent type declares a member
/// ([`PathWalker::apparent_member_surface`]).
enum ApparentMember {
    /// The apparent surface that declares it.
    Found(SemanticNodeId),
    Absent,
    /// An apparent surface did not settle.
    Undecided,
}

/// What a union or intersection join reads the segment it was split at as
/// ([`PathWalker::composite_hop`]).
enum CompositeHop {
    /// The arms' reads: the join of their results.
    Arms,
    /// The composite's own read, the walk's next node.
    Value(SemanticNodeId),
    /// The apparent surfaces an intersection reads the member off, each for
    /// its own property.
    Apparent(Vec<SemanticNodeId>),
    /// The checker's error: no property and no index signature applies.
    Miss,
}

/// Worklist frame for the iterative `walk_path` driver (
/// "Iterative worklist").
///
/// `Step` advances a path segment linearly until an arm-splitting
/// variant is hit (`Union` / `Intersection`). When that happens, the
/// driver pushes a `Join*` frame **before** the per-arm `Step` frames
/// so LIFO pop order makes the join execute after every arm result has
/// been appended to the `results` stack.
enum WalkFrame {
    Step {
        node: SemanticNodeId,
        path: verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        /// The union or intersection split this step is an arm of, and how
        /// it reads the segment there.
        arm_read: Option<ArmRead>,
    },
    JoinUnion {
        arm_count: usize,
        composite: Option<CompositeJoin>,
    },
    JoinIntersection {
        arm_count: usize,
        composite: Option<CompositeJoin>,
    },
}

/// Where a path walk stands after it ran: complete, or at a dependency
/// read a hop named, which the walk resumes with
/// ([`PathWalker::resume_walk`], [`PathWalker::resume_lookup`]).
pub(super) enum WalkProgress {
    /// The walk's terminal node.
    Done(SemanticNodeId),
    /// The dependency the walk reads next, everything it computed retained.
    Read(WalkNeed),
}

/// A dependency a walk names — a path walk's hop, or a signature discovery
/// walk's settlement or apparent wrapper: a query, or — while a global
/// wrapper's declaration lookup steps — the resolver port or the file the
/// lookup reads next ([`WrapperStage::Lookup`], and the discovery walk's
/// wrapper lookup).
pub(super) enum WalkNeed {
    Query(SemanticQueryKey),
    /// The resolver port the lookup stands at ([`WalkState::port_read`], or
    /// the discovery walk's).
    Port,
    /// The file whose indexed input the lookup reads next.
    Load(Arc<str>),
    /// The pending contributor the lookup makes IndexedReady next, unread.
    Index(Arc<str>),
}

/// The answer a walk standing at its wrapper lookup's port or file resumes
/// with: a path walk ([`PathWalker::resume_lookup`]) or a signature
/// discovery walk.
pub(super) enum LookupAnswer {
    Port(super::port_continuations::PortAnswer),
    /// The file's indexed input (`None` when the live view serves none,
    /// and for a contributor only indexed).
    Source(Option<verter_session_query::inputs::indexed::IndexedInputServe>),
}

/// A dependency a hop stands at, and where the hop resumes with its answer.
pub(super) struct HopRead {
    key: WalkNeed,
    resume: HopResume,
}

/// A hop between its read and the read's answer: the node it stood at,
/// its place in the path, the composite arm it reads for, and what it
/// computed before the read ([`HopSite`]). The hop resumes here with the
/// answer — never from the step it is part of, and never by reading again.
pub(super) struct HopResume {
    current: SemanticNodeId,
    path: verter_type_expr::OwnedSlice<PathSegment>,
    index: usize,
    arm_read: Option<ArmRead>,
    site: HopSite,
}

/// The hop's own state at its read: which read it named, and what it
/// computed before naming it.
enum HopSite {
    /// A declaration placeholder expanded through its instantiation.
    Placeholder,
    /// A declaration reference or a generic application resolved
    /// through its declaration or its instantiation.
    Declaration,
    /// A deferred `keyof` reduced.
    KeyOf,
    /// A deferred indexed access reduced: its origin, operand and index
    /// answer a read the operand proves absent.
    IndexedAccess {
        origin: crate::semantic_query::IndexedAccessOrigin,
        object: SemanticNodeId,
        index: IndexKey,
    },
    /// A deferred indexed access whose object is itself deferred: the
    /// object's evaluation on the shared deferred evaluator, standing at the
    /// read it named, and the index the hop reads off the evaluated object.
    DeferredOperand {
        evaluation: Box<super::evaluate::DeferredRead>,
        index: crate::semantic_query::IndexKey,
        origin: crate::semantic_query::IndexedAccessOrigin,
    },
    /// An open conditional's true branch projected over the rest of the
    /// path; its false branch is projected next.
    ConditionalTrue {
        check: SemanticNodeId,
        extends: SemanticNodeId,
        distributive: bool,
        false_key: Box<SemanticQueryKey>,
    },
    /// Both branches projected, the true one's answer kept.
    ConditionalFalse {
        check: SemanticNodeId,
        extends: SemanticNodeId,
        distributive: bool,
        true_projection: QueryResult<SemanticNodeId>,
    },
    /// A `typeof` carrier's value read.
    TypeOf(Box<TypeOfHop>),
    /// A deferred `typeof` carrier's pending member read through its root.
    TypeOfMember,
    /// A homomorphic mapped type over an array or tuple mapped as a whole;
    /// the selected key's narrowing follows when it maps to itself.
    MappedHomomorphic {
        source: SemanticNodeId,
        mapper: Box<crate::semantic_query::MapperKey>,
    },
    /// An identity mapper's selected key read off its source
    /// ([`PathWalker::finish_mapped_key`]).
    MappedKey(Box<MappedKeyHop>),
    /// A computed mapper's selected key: its value's evaluation on
    /// the shared deferred evaluator, standing at the read it named
    /// ([`PathWalker::mapped_value_hop`]).
    MappedValue {
        evaluation: Box<super::evaluate::DeferredRead>,
        key: Box<MappedKeyHop>,
    },
    /// A mapped type's source carrier chain, standing at the read it named
    /// ([`PathWalker::mapped_source_hop`]).
    MappedSource(Box<MappedSourceHop>),
    /// A mapped type's primitive key space evaluated to admit a selected
    /// key, standing at the read it named
    /// ([`PathWalker::mapped_keyspace_hop`]).
    MappedKeySpace(Box<MappedKeySpaceHop>),
    /// A mapped type resolved as a whole surface.
    MappedWhole,
    /// A `BareRef` / `ImportType` carrier's head resolution, standing at the
    /// read it named: the resolution, the observation its earlier stages
    /// made (reopened for the next) and where the walk uses its subject.
    Carrier {
        read: Box<super::carrier::CarrierRead>,
        observed: super::flow_return_fact::ObservedRead<()>,
        at: CarrierAt,
    },
    /// The global wrapper interface whose members a segment reads.
    Wrapper(Box<WrapperHop>),
    /// The terminal carrier a non-empty `Expanded` path resolves one level.
    Terminal(Box<TerminalHop>),
    /// A spread program's member read: the projection of one of its
    /// candidate keys.
    Spread(Box<SpreadHop>),
    /// An `Expanded` terminal's expansion, standing at a frame's
    /// instantiation or mapped-type read.
    Expand(Box<Expansion>),
}

/// A spread program's member read ([`PathWalker::spread_candidate_hop`]):
/// the key and its element-access equivalent, and the one whose projection
/// is read.
struct SpreadHop {
    candidates: Vec<PropertyKey>,
    at: usize,
}

/// Where the walk uses a carrier subject it resolves
/// ([`HopSite::Carrier`]).
enum CarrierAt {
    /// Mid-walk: the walk goes on from the subject.
    Hop,
    /// A non-empty `Expanded` path's terminal, resolved one level and
    /// then finished as it says.
    ExpandedTerminal(TerminalThen),
    /// A non-empty `Navigate` path's terminal identity.
    NavigateTerminal,
}

/// A mapped hop's source carrier chain standing at its read: the chain,
/// what the hop does with the subject it settles on, and the mapping.
struct MappedSourceHop {
    read: Box<super::build::SourceCarrierRead>,
    using: MappedSourceUse,
    source: SemanticNodeId,
    mapper: crate::semantic_query::MapperKey,
}

/// A mapped hop's key-space admission check standing at its read: the
/// check, the selected key it admits, and the mapping.
struct MappedKeySpaceHop {
    read: Box<super::build::KeySpaceAdmissionRead>,
    key: LiteralKey,
    source: SemanticNodeId,
    mapper: crate::semantic_query::MapperKey,
}

/// What a mapped hop does with its source's resolved subject.
enum MappedSourceUse {
    /// Map a homomorphic array or tuple container as a whole.
    Homomorphic,
    /// Decide this selected key's admission.
    Admission(LiteralKey),
}

/// Where a mapped hop ([`PathWalker::mapped_hop`]) resumes.
enum MappedResume {
    /// From the start: the homomorphic container check first.
    Fresh,
    /// Past the homomorphic container check.
    PastHomomorphic,
    /// At the admission of the selected `key`, which the structural
    /// tiers left undecided, its source resolved to `subject`.
    Admission {
        subject: SemanticNodeId,
        key: LiteralKey,
    },
    /// Past the key-domain tiers for the selected `key`, the primitive key
    /// space's check having `admitted` it or not.
    KeySpace { admitted: bool, key: LiteralKey },
}

/// An identity mapper's selected key the hop reads off its source.
struct MappedKeyHop {
    source: SemanticNodeId,
    mapper: crate::semantic_query::MapperKey,
    key_arg: SemanticNodeId,
}

/// A global wrapper read ([`PathWalker::begin_wrapper_read`]): the
/// interface and its arguments, whether it is scoped by the walk's origin
/// file, whether a read left unsettled there is read again for the
/// demand's project, where the read stands and how the walk uses the
/// surface.
struct WrapperHop {
    name: &'static str,
    args: Vec<SemanticNodeId>,
    by_origin: bool,
    demand_fallback: bool,
    stage: WrapperStage,
    use_surface: WrapperUse,
}

/// Where a global wrapper read stands: its declaration lookup or its
/// instantiation.
enum WrapperStage {
    /// The lookup of the interface's first declaration in a project
    /// ([`super::port_continuations::GlobalLookup`]), standing at the port
    /// or the file it reads next — what the in-place lookup
    /// (`first_global_declaration`) answers where it stands.
    Lookup(super::port_continuations::GlobalLookup),
    /// The interface's instantiation, whose answer is the wrapper.
    Instantiate,
}

/// How a walk uses a global wrapper's surface.
enum WrapperUse {
    /// An array or tuple member read off its apparent wrapper.
    Member,
    /// A primitive's member, read off a wrapper other than itself.
    DistinctMember,
    /// A runtime nominal declaration's member, read off its global
    /// interface.
    RuntimeNominal,
    /// The surface a tuple or array arm of a composite split reports its
    /// key off ([`PathWalker::tuple_index_hop`],
    /// [`PathWalker::array_index_hop`]).
    ArmView,
    /// The global `Object` an object reads a member its own surface does not
    /// declare off ([`PathWalker::object_member_hop`]).
    ObjectMember(Box<ObjectMemberRead>),
    /// The global `Object` a composite join's arm reads the split's key
    /// off ([`PathWalker::advance_composite_decision`]).
    CompositeObject(Box<CompositeDecision>),
}

/// An object's member read past its own surface, standing at the global
/// `Object` read: the surface and the key.
struct ObjectMemberRead {
    surface: crate::semantic_query::SurfaceView,
    key: PropertyKey,
}

/// A composite join deciding its segment, standing at the global `Object`
/// read of the arm `at`: its arms' probes, the key and the apparent
/// surfaces the arms before `at` declared it on.
struct CompositeDecision {
    join: CompositeJoin,
    arm_count: usize,
    is_union: bool,
    probes: Vec<ArmProbe>,
    key: OwnedIndexAccessKey,
    at: usize,
    found: Vec<SemanticNodeId>,
}

/// The read resolving a non-empty `Expanded` path's terminal carrier one
/// level ([`PathWalker::begin_expanded_terminal_carrier`]), and how the
/// terminal finishes after it.
struct TerminalHop {
    then: TerminalThen,
    read: TerminalRead,
}

/// How a terminal resolved one level finishes.
enum TerminalThen {
    /// As the resolved node: an expansion step resolving it where it
    /// stands ([`PathWalker::run_expansion`]).
    Resolved,
    /// Expanded and presented as the path's terminal, unless a `typeof`
    /// read already projected it.
    Expanded { typeof_owns: bool },
    /// An expansion's carrier frame, resolved after a read: the expansion
    /// goes on from the resolved node.
    Expanding(Box<Expansion>),
}

/// An `Expanded` terminal's expansion ([`PathWalker::run_expansion`])
/// between two of its reads: the node it expands, the frames left, the
/// arms expanded so far, and the frame node whose read — an instantiation,
/// a mapped type or a carrier's resolution — it stands at.
struct Expansion {
    root: SemanticNodeId,
    work: Vec<ExpandFrame>,
    results: Vec<SemanticNodeId>,
    at: SemanticNodeId,
}

/// What an expansion frame reads before the expansion goes on.
enum ExpandRead {
    /// A declaration placeholder's instantiation or a mapped type's
    /// materialization, whose answer is expanded next.
    Query(SemanticQueryKey),
    /// A non-empty path's carrier resolved one level.
    Carrier,
}

/// Where a terminal stands in its path: the path, the walk's index in it
/// and the arm it reads for — what a terminal's read resumes with.
type TerminalAt<'p> = (
    &'p verter_type_expr::OwnedSlice<PathSegment>,
    usize,
    Option<ArmRead>,
);

enum TerminalRead {
    /// A `typeof` carrier's value, its instantiation arguments applied.
    TypeOf { type_args: Vec<SemanticNodeId> },
    /// A declaration reference's declaration.
    Declaration,
    /// A generic application's instantiation.
    Instantiate,
}

/// What a hop does next: walk on from a node at a segment, stop with the
/// result it pushed, or read.
enum HopFlow {
    Next(SemanticNodeId, usize),
    Stop,
    Read(Box<HopRead>),
}

/// A `typeof` carrier the hop reads: its root and path, the instantiation
/// arguments it applies to the value, and the context it reads under.
struct TypeOfHop {
    value_root: crate::semantic_query::ValueRootKey,
    typeof_path: verter_type_expr::OwnedSlice<verter_type_expr::OwnedStr>,
    type_args: Vec<SemanticNodeId>,
    context: crate::semantic_query::ProjectionReductionContext,
}

/// A path walk's owned state between two of its stages: everything a
/// [`PathWalker`] holds except its dispatcher, so a path build suspended at
/// a hop's read carries it to whichever thread resumes it.
pub(super) struct WalkState {
    context: crate::semantic_query::ProjectionReductionContext,
    fence: DepSignature,
    visited_aliases: smallvec::SmallVec<[AliasCycleIdentity; 8]>,
    visited_nodes: rustc_hash::FxHashSet<SemanticNodeId>,
    arm_probes: Vec<Vec<Option<ArmReport>>>,
    intermediate_nodes: Vec<Option<SemanticNodeId>>,
    prefixes: Option<WalkPrefixes>,
    walker_diagnostics: Vec<ShallowDiagnostic>,
    cache_suppress: bool,
    completeness: crate::semantic_query::ResultCompleteness,
    positional_child_terminal: Option<SemanticNodeId>,
    positional_children_supported: bool,
    open_spread_partial: bool,
    surface_failure: Option<QueryError>,
    original_path_non_empty: bool,
    origin_file: Option<verter_type_expr::OwnedStr>,
    filled_shallow_slots: Vec<BufferTarget>,
    frames: Vec<WalkFrame>,
    results: Vec<SemanticNodeId>,
    awaiting: Option<HopResume>,
}

/// A path projection's build between two of its stages: its walk, standing
/// at the read a hop named, and the plan its output is finished from.
pub(super) struct ProjectPathBuild {
    pub(super) walk: WalkState,
    pub(super) plan: PathPlan,
}

// A suspended walk is owned state its frame carries to whichever thread
// resumes it, advanced by value one stage at a time.
static_assertions::assert_impl_all!(ProjectPathBuild: Send);
static_assertions::assert_not_impl_any!(ProjectPathBuild: Clone, Copy);
// A mapped hop's suspended source carrier chain and key-space admission are
// owned state the walk carries to whichever thread resumes it.
static_assertions::assert_impl_all!(super::build::SourceCarrierRead: Send);
static_assertions::assert_impl_all!(super::build::KeySpaceAdmissionRead: Send);

/// What a path build decided before its walk began: the base and path it
/// projects (past any class `this` binders it reads through, outermost
/// first), the warm prefix it starts after, and its fence.
pub(super) struct PathPlan {
    pub(super) base: SemanticNodeId,
    pub(super) path: verter_type_expr::OwnedSlice<PathSegment>,
    pub(super) context: crate::semantic_query::ProjectionReductionContext,
    pub(super) this_binders: Vec<SemanticNodeId>,
    pub(super) start_base: SemanticNodeId,
    pub(super) start_index: usize,
    pub(super) walker_path: verter_type_expr::OwnedSlice<PathSegment>,
    pub(super) fence: DepSignature,
}

impl WalkState {
    /// Release what a walk released between its stages still holds: a hop's
    /// deferred evaluation standing at its read abandons its recordings,
    /// which sit above the build's own, and the walk's prefix recording puts
    /// back what its build charged before the first prefix on the build's
    /// recording, which its releaser then abandons.
    pub(super) fn release<C: crate::resolver_core::ResolverCapabilities>(
        &mut self,
        dispatch: &ProjectSemanticDispatch<'_, C>,
    ) {
        if matches!(
            &self.awaiting,
            Some(HopResume {
                site: HopSite::DeferredOperand { .. }
                    | HopSite::MappedValue { .. }
                    | HopSite::MappedSource(_)
                    | HopSite::MappedKeySpace(_)
                    | HopSite::Carrier { .. },
                ..
            })
        ) {
            match self.awaiting.take().map(|resume| resume.site) {
                Some(
                    HopSite::DeferredOperand { evaluation, .. }
                    | HopSite::MappedValue { evaluation, .. },
                ) => {
                    dispatch.abandon_deferred_read(*evaluation);
                }
                Some(HopSite::MappedSource(hop)) => dispatch.abandon_source_carrier_read(*hop.read),
                Some(HopSite::MappedKeySpace(hop)) => {
                    dispatch.abandon_keyspace_admission(*hop.read)
                }
                // A carrier standing between its stages leaves the
                // normalization record; what it observed is dropped unread.
                Some(HopSite::Carrier { read, .. }) => dispatch.abandon_carrier_read(*read),
                _ => {}
            }
        }
        if let Some(recording) = self
            .prefixes
            .as_mut()
            .and_then(|prefixes| prefixes.recording.take())
        {
            dispatch.connected_demand.end_prefixes(recording);
        }
    }

    /// The resolver port the walk stands at ([`WalkNeed::Port`]): its
    /// global wrapper read's lookup's.
    pub(super) fn port_read(&self) -> super::port_continuations::PortRead<'_> {
        match &self.awaiting {
            Some(HopResume {
                site: HopSite::Wrapper(hop),
                ..
            }) => match &hop.stage {
                WrapperStage::Lookup(lookup) => lookup.port(),
                WrapperStage::Instantiate => {
                    unreachable!("a wrapper read at its instantiation stands at no port")
                }
            },
            _ => unreachable!("only a wrapper's lookup reads a port"),
        }
    }

    /// Whether `key`, the read the walk stands at, is counted as the walk's
    /// own dispatch intent where a driver reads it in place: a carrier
    /// resolution's reads but its `typeof` value's, as the carrier's
    /// consumers always counted them.
    pub(super) fn counts_awaited_intent(&self, key: &SemanticQueryKey) -> bool {
        let carrier = match &self.awaiting {
            Some(HopResume {
                site:
                    HopSite::DeferredOperand { evaluation, .. }
                    | HopSite::MappedValue { evaluation, .. },
                ..
            }) => evaluation.reads_for_carrier(),
            Some(HopResume {
                site: HopSite::MappedSource(hop),
                ..
            }) => hop.read.reads_for_carrier(),
            Some(HopResume {
                site: HopSite::MappedKeySpace(hop),
                ..
            }) => hop.read.reads_for_carrier(),
            Some(HopResume {
                site: HopSite::Carrier { .. },
                ..
            }) => true,
            _ => false,
        };
        carrier && !matches!(key, SemanticQueryKey::TypeOf { .. })
    }
}

/// Literal key used by the Mapped operator-level narrowing path.
///
/// Carries both the literal value and its key-domain kind so the
/// substitution `K = Literal(...)` chooses the correct `LiteralValue`
/// variant (`String` vs `Number`). TypeScript's indexed access
/// `M['1']` (string literal) and `M[1]` (number literal) are
/// semantically distinct keys; reducing both to `String("1")` would
/// silently rewrite any value expression that depends on `K`
/// (identity mapping `K`, `K extends ...`, template literals, …).
///
/// String/number kind also drives the Tier 3 primitive-domain
/// admission check via the segment's `is_string_domain` flag — a
/// numeric segment is admitted only by a `number`-domain key_space
/// and vice versa.
///
/// The `Number` variant stores the literal as `f64` directly so it
/// can be interned into `LiteralValue::Number(f64)` without any
/// further conversion.
///
/// Integer-index convention (bounded): every `IndexKey::Number` producer
/// (source lowering at `lower::shallow_lower_type_expr`, node
/// normalisation at `evaluate::normalized_index_key_node`, generic
/// substitution at the substitution walk's index-key rebuild)
/// folds through the single `build::integer_convention_index_key`
/// predicate: a literal is admitted ONLY when the i64's `Display` IS
/// its canonical `js_number_to_string` spelling, which also forces
/// integer == source f64 exactly. Recovery here is therefore an
/// EXACT `i64 → f64` cast, symmetric with the raise at
/// `raise::raise_index_key_to_type_expr`. Numeric indices outside
/// the bound (`Foo[1.5]`, `Foo[1e21]`, big integers whose shortest
/// round-trip diverges from their exact digits) remain as
/// `IndexKey::Computed` references rather than entering this fast
/// path.
///
/// Computed-key completion: the `IndexKey::Computed(_)` consumer arm in the
/// Mapped narrowing path inspects the resolved node's data and
/// recovers an f64 `LiteralKey::Number` directly when the node is a
/// `SemanticNodeData::Literal(LiteralValue::Number(f))`. This closes
/// the soundness gap where `{ [K in number]: K }[1.5]` would have
/// fallen back to a deferred Mapped shell instead of substituting
/// `K = 1.5`.
#[derive(Clone)]
enum LiteralKey {
    String(verter_type_expr::OwnedStr),
    Number(f64),
}

/// Path-walking helper for [`ProjectSemanticDispatch::build_project_path`]
/// One walker per `build_project_path` invocation — carries
/// the caller's requested `mode`, per-hop fence, and the alias-cycle
/// `visited` set that prevents infinite recursion.
///
/// Emits per-hop origin edges (`ProjectMember`, `ProjectIndex`,
/// `AliasResolve`, `ConditionalSelect`) as the walker descends. The
/// caller emits the whole-path `ProjectPath` edge after the walk finishes.
/// Numeric demand a pending path segment places on a tuple / array
/// base: a concrete integer position, a negative integer key, or the broad
/// `number` key.
#[derive(Debug, Clone, Copy)]
enum NumericIndexDemand {
    Position(usize),
    /// A negative integer key (`T[-1]`): no tuple position. The checker
    /// reads it through the number index, except that an access written
    /// over a single tuple without a rest element recovers to `undefined`
    /// beside its TS2514 error — a context this walker cannot see.
    Negative,
    BroadNumber,
}

/// An intersection join's contributors split into their non-nullish parts
/// and the `null` / `undefined` arms all of them carry.
struct NullishSplit {
    cores: Option<Vec<SemanticNodeId>>,
    common_nullish: Vec<SemanticNodeId>,
}

/// Whether a string key is a CANONICAL non-negative integer key —
/// TS's numeric-key coercion rule `String(Number(s)) === s` restricted
/// to the integer positions a tuple can hold: nonempty, ASCII digits
/// only, and no leading zero unless the key is exactly `"0"`. `"01"`,
/// `"+1"`, `"1.0"`, `" 1"` all fail.
pub(super) fn is_canonical_index_digits(key: &str) -> bool {
    let bytes = key.as_bytes();
    match bytes {
        [] => false,
        [b'0'] => true,
        [b'0', ..] => false,
        _ => bytes.iter().all(|byte| byte.is_ascii_digit()),
    }
}

/// The prefix receipts a path walk seals as it materializes each linear
/// prefix ([`PathWalker::record_prefix_receipts`]).
struct WalkPrefixes {
    /// Open until the walk leaves its linear run; the receipts it sealed stay.
    recording: Option<crate::project_semantic_dispatch::connected_demand::PrefixRecording>,
    base: SemanticNodeId,
    path: verter_type_expr::OwnedSlice<PathSegment>,
    receipts: Vec<Arc<crate::project_semantic_dispatch::cost_receipt::DemandCostReceipt>>,
}

pub(crate) struct PathWalker<'a, 'b, C: crate::resolver_core::ResolverCapabilities> {
    dispatch: &'a ProjectSemanticDispatch<'b, C>,
    /// The walker carries the full [`ProjectionReductionContext`]
    /// from its constructing caller — the `mode` field is preserved
    /// as a derived accessor ([`Self::mode`]) so the existing call
    /// sites that consult `self.mode` remain unchanged. The demand
    /// axis flows through to per-key Mapped surface synthesis in
    /// `synthesise_mapped_surface` (gated on Published demand per the
    /// boundary constraint that StructuralTransit MUST NOT enumerate
    /// / materialise mapped members — transit is the non-publication
    /// rail).
    context: crate::semantic_query::ProjectionReductionContext,
    fence: DepSignature,
    /// Alias-cycle detection set. Records every
    /// declaration identity the walker has unwrapped on this single
    /// invocation. `SmallVec` because alias chains are overwhelmingly
    /// short; spills to heap only for pathological fixtures.
    visited_aliases: smallvec::SmallVec<[AliasCycleIdentity; 8]>,
    /// §5.3 per-call cycle-guard over visited
    /// [`SemanticNodeId`]s. Replaces the
    /// retired `max_depth = 64` rail — the set grows only on genuine
    /// re-entry, so linear-chain walks cost O(n) set inserts, not O(n^2)
    /// depth checks.
    visited_nodes: rustc_hash::FxHashSet<SemanticNodeId>,
    /// The surfaces the arms of each composite split settled on, one slot
    /// per split ([`ArmProbe`]). Owned by this walk and dropped with it.
    arm_probes: Vec<Vec<Option<ArmReport>>>,
    /// Per-step intermediate nodes for backfill.
    /// `intermediate_nodes[i]` = node reached after consuming path[..i+1].
    /// `Some(node)` only on linear `Object` member-step transitions.
    /// `None` marks Union/Intersection/Conditional arm-splits — backfill
    /// skips those positions because the per-arm result is not the
    /// canonical answer for `(base, path[..k], mode)`.
    pub(super) intermediate_nodes: Vec<Option<SemanticNodeId>>,
    /// The receipts of the linear prefixes this walk materializes, sealed
    /// as it reaches each one ([`Self::record_prefix_receipts`]). `None`
    /// when the walk records no prefixes.
    prefixes: Option<WalkPrefixes>,
    /// Diagnostics produced by the shallow-mode terminal-surface
    /// synthesiser. Empty for `Identity` / `Navigate` / `Expanded` /
    /// `Skeleton` walks. Drained by `build_project_path` into the
    /// [`QueryBuildOutput`] when the walker finishes.
    pub(super) walker_diagnostics: Vec<ShallowDiagnostic>,
    /// `true` when the walker hit the pathological-input cap or a
    /// nested Instantiate dispatch produced a fatal `QueryError`. The
    /// memo refuses insertion when this is true.
    pub(super) cache_suppress: bool,
    /// The completeness of the walker's result. A partial — the
    /// pathological-input cap fired or a nested Instantiate dispatch
    /// produced a fatal `QueryError` — is distinct from
    /// [`Self::cache_suppress`] (which is also set by benign
    /// non-cacheability upstream): this is the signal the component-meta +
    /// shape/materialize warm gates key on. Set in lock-step with
    /// `cache_suppress` at the walker fatal/pathological paths.
    ///
    /// The classes behind a partial: the walker's OWN fatal/pathological
    /// stops name no class (they are genuine unclassified partials and
    /// stay so); the classes accumulate from nested reads, so a named
    /// class is not laundered into the anonymous bridge on its way out of
    /// the walk. One field is the authority for both facts.
    pub(super) completeness: crate::semantic_query::ResultCompleteness,
    /// The value returned by an adopted child with a positional producer
    /// guarantee. Only returning this same terminal can forward that guarantee.
    positional_child_terminal: Option<SemanticNodeId>,
    /// Every incomplete dependency must supply its own positional guarantee.
    /// Local stops and unavailable reads invalidate terminal forwarding.
    positional_children_supported: bool,
    /// `true` when any nested contribution during this walk was an open /
    /// multi-alternative construction program (or a failed program
    /// projection) — see [`ShallowDiagnostic::OpenSpreadProgram`]. The
    /// empty-path Shallow terminal must NOT intern a closed `Object` over
    /// such evidence (`SurfaceView::closed()` is total and would prove
    /// absence of every omitted key); it returns the walk's root node as
    /// the typed open evidence instead.
    open_spread_partial: bool,
    /// A contributing root whose domain could not be evaluated. It is not an empty arm.
    surface_failure: Option<QueryError>,
    /// `true` when this walk projects a NON-EMPTY path (the caller
    /// requested `base[seg..]`), as opposed to an EMPTY whole-surface
    /// projection (`ProjectPath(base, [])`). Set in [`Self::begin_walk`].
    ///
    /// The path-precision rule distinguishes the two terminal cases: a
    /// non-empty path's terminal value is a PROJECTED segment result, so
    /// under `Expanded` it resolves a carrier (`DeclRef` /
    /// `InstantiationRef`) UNDER the caller's mode. The empty whole-
    /// surface projection KEEPS the carrier-preserving behaviour of
    /// [`Self::run_expansion`] (the slot-binding indexed-
    /// access preservation policy at the empty-path terminal expander).
    original_path_non_empty: bool,
    /// The file the walk's subject was declared in, when it was: an
    /// apparent-wrapper read on the way is scoped to that file's project, so
    /// the entry's key names the project it read
    /// ([`Self::begin_wrapper_read`]).
    origin_file: Option<verter_type_expr::OwnedStr>,
    /// The shallow-surface slots filled since the synthesiser last read
    /// them: each completes the visits that were to fill it.
    filled_shallow_slots: Vec<BufferTarget>,
    /// The walk's frames still to run ([`WalkFrame`]), retained across a
    /// read the walk waits on.
    frames: Vec<WalkFrame>,
    /// The results its completed frames pushed, for the joins still to run.
    results: Vec<SemanticNodeId>,
    /// The hop standing at the read the walk named last
    /// ([`WalkProgress::Read`]), resumed with that read's answer.
    awaiting: Option<HopResume>,
}

impl<'a, C: crate::resolver_core::ResolverCapabilities> super::ProjectSemanticDispatch<'a, C> {
    construction_ordinal_seam! {
        /// Reduce a [`SemanticNodeData::MergedDecl`] carrier to a single peer-merged
        /// `Object` node. Each contributor's surface is extracted (an interface
        /// body is an `Object`; an interface-with-`extends` body is an
        /// `Intersection` whose own/heritage arms reduce via the intersection
        /// merge first), then all contributors peer-merge via
        /// [`merge_declaration_surfaces`]. This is the single declaration-merge
        /// reducer every MergedDecl consumer (raise / expand / keyof / relation)
        /// routes through.
        fn reduce_merged_decl(&self, contributors: &[SemanticNodeId]) -> SemanticNodeId {
            reduce_merged_decl_with_graph(self.graph(), contributors)
        }
    }
}

/// The peer-merged OWN-body surface of a `MergedDecl` carrier, computed WITHOUT
/// interning any reduced node. This is the single shared output of
/// [`merge_declaration_surfaces_core`]: the graph reducer interns it into an
/// `Object`, the display projection renders it directly. Neither side
/// re-implements the peer-merge precedence.
#[derive(Debug, Default)]
pub(crate) struct MergedDeclSurface {
    pub(crate) members: crate::projection::aggregation::OrderedMemberAggregation<MergedDeclMember>,
    pub(crate) call_signatures: Vec<SemanticNodeId>,
    pub(crate) construct_signatures: Vec<SemanticNodeId>,
    pub(crate) index_signatures: Vec<crate::semantic_query::IndexSignature>,
    /// Keyspace node when a contributing surface is a mapped/keyspace carrier;
    /// the first contributor's keyspace wins (an ordinary object carries none).
    pub(crate) keyspace: Option<SemanticNodeId>,
}

/// One peer-merged member. `values` holds a single value for an ordinary member
/// and the ORDERED, deduplicated overload value list for an accumulated
/// same-name method group (length > 1 only for methods), with
/// `declarations` naming, per value, the contributor that declared it. The
/// graph reducer interns a multi-value method group into an overload group
/// `Intersection`; the display projection renders it as a property holding
/// that intersection — both yield the identical surface.
#[derive(Debug)]
pub(crate) struct MergedDeclMember {
    pub(crate) member: ShallowSurfaceMember,
    pub(crate) values: Vec<SemanticNodeId>,
    pub(crate) declarations: Vec<usize>,
}

/// The full display surface of a `MergedDecl` carrier: the preserved
/// `extends`/`implements` HERITAGE reference arms plus the peer-merged own-body
/// surface. Mirrors the graph reducer's `Intersection([heritage…, own_object])`
/// shape so the read-only display projection renders byte-identically.
#[derive(Debug, Default)]
pub(crate) struct MergedDeclDisplaySurface {
    pub(crate) heritage_arms: Vec<SemanticNodeId>,
    pub(crate) own_surface: MergedDeclSurface,
}

construction_ordinal_seam! {
    /// Reduce a [`SemanticNodeData::MergedDecl`] carrier to a single peer-merged
    /// node (graph-only entry point; the dispatch method delegates here).
    ///
    /// Each contributor body is split into its OWN-body surface(s) and its
    /// `extends`/`implements` HERITAGE arms:
    /// * an interface body with no heritage is a bare `Object` — its members are
    ///   own-body;
    /// * an interface-with-`extends` body is an `Intersection` whose `Object`
    ///   arm(s) are own-body and whose remaining (reference) arms are heritage.
    ///
    /// All contributors' own-body surfaces peer-merge via
    /// [`merge_declaration_surfaces`] (member union + ordered method overload
    /// accumulation). Heritage arms are PRESERVED, not flattened here: the reducer
    /// emits `Intersection([heritage…, peer_merged_own_Object])` so the existing
    /// consumer paths (raise / expand / walk-segment / relation) resolve the
    /// heritage references lazily and apply own-body-shadows-heritage precedence
    /// (the own `Object` arm is last). When a contributor has no heritage the
    /// result is the peer-merged `Object` directly. This keeps a single
    /// declaration-merge engine and a single heritage-resolution path — the reducer
    /// never eagerly expands a heritage `Ref`.
    fn reduce_merged_decl_with_graph<M: verter_audit::observe::ObserveExec>(
        graph: crate::semantic_query_memo::GraphIn<'_, M>,
        contributors: &[SemanticNodeId],
    ) -> SemanticNodeId {
        #[cfg(any(test, feature = "test-support", feature = "semantic-observe"))]
        crate::loop5_instrumentation::record_merged_decl_reduction(
            graph.store().operand_store_identity(),
            contributors,
        );
        let mut own_surfaces: Vec<ShallowSurface> = Vec::with_capacity(contributors.len());
        let mut heritage_arms: Vec<SemanticNodeId> = Vec::new();
        for contributor in contributors {
            collect_merged_contributor_arms(graph.store(), *contributor, &mut own_surfaces, &mut heritage_arms);
        }
        let merged = merge_declaration_surfaces(graph, &own_surfaces);
        let own_object =
            graph.intern_node(SemanticNodeData::Object(surface_view_from_shallow(&merged)));
        if heritage_arms.is_empty() {
            return own_object;
        }
        // Preserve heritage: own-body object LAST so the intersection heritage-shadow
        // reducer lets the merged own members shadow inherited same-name members.
        // A HERITAGE body: arm order is own-body-last topology and rendered
        // type-text fidelity — never the commutative canonical route — and its
        // signatures inherit by concatenation, own first.
        let mut arms = heritage_arms;
        arms.push(own_object);
        graph.intern_node(SemanticNodeData::Intersection(
            crate::semantic_query::composite::CompositeList::heritage(Arc::from(
                arms.into_boxed_slice(),
            )),
        ))
    }
}

/// Compute the peer-merged declaration surface for display without interning
/// the reduced `Object` / `Intersection` into the shared graph arena.
pub(crate) fn reduce_merged_decl_display_surface(
    graph: &SemanticGraphStore,
    contributors: &[SemanticNodeId],
) -> MergedDeclDisplaySurface {
    let mut own_surfaces: Vec<ShallowSurface> = Vec::with_capacity(contributors.len());
    let mut heritage_arms: Vec<SemanticNodeId> = Vec::new();
    for contributor in contributors {
        collect_merged_contributor_arms(graph, *contributor, &mut own_surfaces, &mut heritage_arms);
    }
    MergedDeclDisplaySurface {
        heritage_arms,
        own_surface: merge_declaration_surfaces_core(&own_surfaces),
    }
}

/// Split one merged-declaration contributor into its OWN-body surface(s) and
/// its `extends`/`implements` HERITAGE reference arms.
///
/// `Object` (and `Alias`-to-`Object`) bodies are pure own-body surfaces.
/// Nested `MergedDecl` groups contribute every body in declaration order.
/// `Intersection` bodies (interface/class with heritage) contribute their
/// object-surface arms as own-body and their remaining reference arms as
/// heritage (de-duplicated). Any other shape yields nothing.
pub(super) fn collect_merged_contributor_arms(
    graph: &SemanticGraphStore,
    node: SemanticNodeId,
    own_surfaces: &mut Vec<ShallowSurface>,
    heritage_arms: &mut Vec<SemanticNodeId>,
) {
    let mut pending: smallvec::SmallVec<[SemanticNodeId; 4]> = smallvec::smallvec![node];
    while let Some(node) = pending.pop() {
        let Some(data) = graph.node_data(node) else {
            continue;
        };
        match data.as_ref() {
            SemanticNodeData::Object(view) => own_surfaces.push(ShallowSurface::from_object(view)),
            SemanticNodeData::Intersection(arms) => {
                let arms = arms.members_arc();
                drop(data);
                for arm in arms.iter() {
                    if arm_is_object_surface(graph, *arm) {
                        if let Some(view) = object_surface_view(graph, *arm) {
                            own_surfaces.push(ShallowSurface::from_object(&view));
                        }
                    } else if !heritage_arms.contains(arm) {
                        heritage_arms.push(*arm);
                    }
                }
            }
            SemanticNodeData::Alias(target) => pending.push(*target),
            SemanticNodeData::MergedDecl { contributors } => {
                pending.extend(contributors.iter().rev().copied());
            }
            _ => {}
        }
    }
}

/// The `SurfaceView` of an object-surface node, following a single `Alias` hop
/// (an identity-alias wrapper of an own-body object). `None` for non-object
/// shapes.
fn object_surface_view(graph: &SemanticGraphStore, node: SemanticNodeId) -> Option<SurfaceView> {
    let data = graph.node_data(node)?;
    match data.as_ref() {
        SemanticNodeData::Object(view) => Some(view.clone()),
        SemanticNodeData::Alias(target) => {
            let target = *target;
            drop(data);
            object_surface_view(graph, target)
        }
        _ => None,
    }
}

/// Peer-merge contributor own-body surfaces WITHOUT interning — the single
/// declaration-merge engine shared by the graph reducer
/// ([`merge_declaration_surfaces`]) and the read-only display projection.
///
/// Precedence is exactly the declaration-merge rule: same-name members union;
/// a same-name METHOD in a later contributor accumulates its signature into one
/// ORDERED overload value list (identical values deduplicated); any non-method
/// conflict (or method-over-property) keeps the FIRST contributor
/// deterministically. The per-member `merge_role` axis is NOT consulted here —
/// own-body-shadows-heritage precedence is owned exclusively by the
/// intersection reducer over real `extends`/`implements` arms, never by the
/// own-surface peer-merge. Call / construct / index signatures union across
/// contributors; the first contributor's keyspace wins.
fn merge_declaration_surfaces_core(contributor_surfaces: &[ShallowSurface]) -> MergedDeclSurface {
    struct Accum {
        first: ShallowSurfaceMember,
        /// Ordered overload values when accumulating same-name methods.
        method_values: Vec<SemanticNodeId>,
        /// The contributor that declared each accumulated value.
        method_declarations: Vec<usize>,
        /// The accumulated values, for an O(1) identical-value check.
        seen_values: rustc_hash::FxHashSet<SemanticNodeId>,
    }

    let mut by_key = crate::projection::aggregation::OrderedMemberAggregation::with_index_capacity(
        contributor_surfaces
            .iter()
            .map(|surface| surface.members.len())
            .sum(),
    );
    for (declaration, surface) in contributor_surfaces.iter().enumerate() {
        for member in &surface.members {
            let accum = by_key.entry(&member.key, || Accum {
                first: member.clone(),
                method_values: vec![member.value],
                method_declarations: vec![declaration],
                seen_values: std::iter::once(member.value).collect(),
            });
            let in_one_file = accum.first.declaration_origin == member.declaration_origin;
            accum.first.spans.join(&member.spans, in_one_file);
            if member.method_kind == Some(verter_type_expr::ObjectMethodKind::Method)
                && accum.first.method_kind == Some(verter_type_expr::ObjectMethodKind::Method)
            {
                accum.first.has_implementation_body |= member.has_implementation_body;
                if accum.seen_values.insert(member.value) {
                    accum.method_values.push(member.value);
                    accum.method_declarations.push(declaration);
                }
            }
        }
    }

    let members = by_key.map(|_, accum| {
        let (values, declarations) =
            if accum.first.method_kind == Some(verter_type_expr::ObjectMethodKind::Method) {
                (accum.method_values, accum.method_declarations)
            } else {
                (vec![accum.first.value], vec![accum.method_declarations[0]])
            };
        MergedDeclMember {
            member: accum.first,
            values,
            declarations,
        }
    });

    // First-occurrence order, deduplicated by exact identity through a set
    // per bucket: an overload-heavy declaration stays linear in its
    // signatures.
    let mut call_signatures: Vec<SemanticNodeId> = Vec::new();
    let mut construct_signatures: Vec<SemanticNodeId> = Vec::new();
    let mut index_signatures: Vec<crate::semantic_query::IndexSignature> = Vec::new();
    let mut seen_calls = rustc_hash::FxHashSet::default();
    let mut seen_constructs = rustc_hash::FxHashSet::default();
    let mut seen_indexes = rustc_hash::FxHashSet::default();
    let mut keyspace: Option<SemanticNodeId> = None;
    for surface in contributor_surfaces {
        for sig in &surface.call_signatures {
            if seen_calls.insert(*sig) {
                call_signatures.push(*sig);
            }
        }
        for sig in &surface.construct_signatures {
            if seen_constructs.insert(*sig) {
                construct_signatures.push(*sig);
            }
        }
        for sig in &surface.index_signatures {
            if seen_indexes.insert(sig) {
                index_signatures.push(sig.clone());
            }
        }
        if keyspace.is_none() {
            keyspace = surface.keyspace;
        }
    }

    MergedDeclSurface {
        members,
        call_signatures,
        construct_signatures,
        index_signatures,
        keyspace,
    }
}

/// Outcome of narrowing a REMAPPING mapped type to one demanded produced
/// name — see [`PathWalker::narrow_remapped_mapped_key`].
///
/// `ProvenAbsent` is distinct from a decline (`None`): the closed key
/// domain PROVED no iteration key produces the demanded name, so the
/// walker publishes its key-absent sentinel directly instead of routing
/// through whole-surface mapped resolution, which would force every
/// surviving key's value operand only to reach the same miss.
enum RemappedKeyNarrowing {
    /// Exactly these producing keys' values, folded.
    Value(SemanticNodeId),
    /// The closed key domain produces no such name.
    ProvenAbsent,
}

/// Verdict of the path walker's mapped ITERATION-key admission for one
/// demanded literal segment.
///
/// Three states, not two, because "not admitted" conflates two very
/// different facts. A key domain that structurally PROVES the literal is
/// not one of its keys has already answered the demand — the member is
/// absent. A domain that simply could not decide has answered nothing,
/// and the coarse whole-surface route must own the result. Collapsing
/// them would either forge a miss for an undecidable domain or pay
/// width-scaled value forcing for a decision already made.
#[derive(Clone, Copy)]
enum MappedKeyAdmission {
    /// The key domain structurally contains the demanded literal.
    Admitted,
    /// The key domain is closed and structurally EXCLUDES the demanded
    /// literal — absence is proven without consulting any value operand.
    AbsentProven,
    /// Membership could not be decided without enumeration. Not a
    /// refutation: the caller must fall through, never forge a miss.
    Undecided,
}

impl<'a, 'b, C: crate::resolver_core::ResolverCapabilities> PathWalker<'a, 'b, C> {
    /// Mark the walk partial and union `reasons` into its classes (an
    /// empty set is a genuine unclassified partial).
    fn mark_partial_with(&mut self, reasons: crate::semantic_query::PartialReasonSet) {
        self.positional_children_supported = false;
        self.completeness = self
            .completeness
            .merge(crate::semantic_query::ResultCompleteness::Partial(reasons));
    }

    /// Seal a receipt for each linear prefix of `path` from `base` this
    /// walk materializes, as it reaches it: the prefix's receipt costs the
    /// hops up to it, with the previous prefix's as its prerequisite, so a
    /// prefix the walk backfills is charged what computing it alone would
    /// charge, never the whole walk. Recorded on the computation recording
    /// on top — the path build running this walk; nothing is recorded when
    /// none is, or when the path has no prefix shorter than itself.
    pub(super) fn record_prefix_receipts(
        &mut self,
        base: SemanticNodeId,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
    ) {
        if path.len() < 2 {
            return;
        }
        let ledger = &self.dispatch.connected_demand;
        self.prefixes = ledger
            .record_prefixes(ledger.recording_depth())
            .map(|recording| WalkPrefixes {
                recording: Some(recording),
                base,
                path: path.clone(),
                receipts: Vec::new(),
            });
    }

    /// The receipts of the prefixes this walk materialized, in path order,
    /// ending the recording: what the build charged outside the prefixes
    /// is its own again.
    pub(super) fn take_prefix_receipts(
        &mut self,
    ) -> Vec<Arc<crate::project_semantic_dispatch::cost_receipt::DemandCostReceipt>> {
        let Some(mut prefixes) = self.prefixes.take() else {
            return Vec::new();
        };
        if let Some(recording) = prefixes.recording.take() {
            self.dispatch.connected_demand.end_prefixes(recording);
        }
        prefixes.receipts
    }

    /// End the prefix recording while the walk is still on its linear run:
    /// what the build charged before its first prefix is its own again.
    fn end_prefix_recording(&mut self) {
        if let Some(recording) = self
            .prefixes
            .as_mut()
            .and_then(|prefixes| prefixes.recording.take())
        {
            self.dispatch.connected_demand.end_prefixes(recording);
        }
    }

    /// Record the node the walk reached after consuming one more segment
    /// (`None` at an arm split), sealing its prefix's receipt while the
    /// walk is still on its linear run.
    fn record_intermediate(&mut self, node: Option<SemanticNodeId>) {
        let index = self.intermediate_nodes.len();
        self.intermediate_nodes.push(node);
        let Some(prefixes) = self.prefixes.as_mut() else {
            return;
        };
        if prefixes.recording.is_none() {
            return;
        }
        // The linear run ends at the first arm split, and the terminal is
        // the build's own result, not a prefix.
        if node.is_none() || index + 1 >= prefixes.path.len() || prefixes.receipts.len() != index {
            self.end_prefix_recording();
            return;
        }
        let key = SemanticQueryKey::ProjectPath {
            base: prefixes.base,
            path: verter_type_expr::OwnedSlice::from(
                prefixes.path[..=index].to_vec().into_boxed_slice(),
            ),
            context: crate::semantic_query::ProjectionReductionContext::published(
                ProjectionMode::Navigate,
            ),
        };
        let identity = crate::project_semantic_dispatch::cost_receipt::CostIdentity::of_producer(
            self.dispatch
                .graph()
                .prepare_rooted_key(key)
                .as_task_producer(),
        );
        let request = crate::request_context::current_request_budget();
        let sealed = {
            let Some(prefixes) = self.prefixes.as_ref() else {
                return;
            };
            let Some(recording) = prefixes.recording.as_ref() else {
                return;
            };
            self.dispatch
                .connected_demand
                .seal_prefix(recording, identity, request.as_deref())
        };
        match sealed {
            Some(receipt) => {
                if let Some(prefixes) = self.prefixes.as_mut() {
                    prefixes.receipts.push(receipt);
                }
            }
            None => self.end_prefix_recording(),
        }
    }

    pub(super) fn new(
        dispatch: &'a ProjectSemanticDispatch<'b, C>,
        context: crate::semantic_query::ProjectionReductionContext,
        fence: &DepSignature,
    ) -> Self {
        Self {
            dispatch,
            context,
            fence: fence.clone(),
            visited_aliases: smallvec::SmallVec::new(),
            visited_nodes: rustc_hash::FxHashSet::default(),
            arm_probes: Vec::new(),
            intermediate_nodes: Vec::new(),
            prefixes: None,
            walker_diagnostics: Vec::new(),
            cache_suppress: false,
            completeness: crate::semantic_query::ResultCompleteness::Complete,
            positional_child_terminal: None,
            positional_children_supported: true,
            open_spread_partial: false,
            surface_failure: None,
            original_path_non_empty: false,
            origin_file: None,
            filled_shallow_slots: Vec::new(),
            frames: Vec::new(),
            results: Vec::new(),
            awaiting: None,
        }
    }

    /// The walk's owned state, its dispatcher let go: what a path build
    /// suspended at a read carries to the stage that resumes it.
    pub(super) fn into_state(self) -> WalkState {
        WalkState {
            context: self.context,
            fence: self.fence,
            visited_aliases: self.visited_aliases,
            visited_nodes: self.visited_nodes,
            arm_probes: self.arm_probes,
            intermediate_nodes: self.intermediate_nodes,
            prefixes: self.prefixes,
            walker_diagnostics: self.walker_diagnostics,
            cache_suppress: self.cache_suppress,
            completeness: self.completeness,
            positional_child_terminal: self.positional_child_terminal,
            positional_children_supported: self.positional_children_supported,
            open_spread_partial: self.open_spread_partial,
            surface_failure: self.surface_failure,
            original_path_non_empty: self.original_path_non_empty,
            origin_file: self.origin_file,
            filled_shallow_slots: self.filled_shallow_slots,
            frames: self.frames,
            results: self.results,
            awaiting: self.awaiting,
        }
    }

    /// The walk `state` retained, stepped again by `dispatch`.
    pub(super) fn from_state(
        dispatch: &'a ProjectSemanticDispatch<'b, C>,
        state: WalkState,
    ) -> Self {
        Self {
            dispatch,
            context: state.context,
            fence: state.fence,
            visited_aliases: state.visited_aliases,
            visited_nodes: state.visited_nodes,
            arm_probes: state.arm_probes,
            intermediate_nodes: state.intermediate_nodes,
            prefixes: state.prefixes,
            walker_diagnostics: state.walker_diagnostics,
            cache_suppress: state.cache_suppress,
            completeness: state.completeness,
            positional_child_terminal: state.positional_child_terminal,
            positional_children_supported: state.positional_children_supported,
            open_spread_partial: state.open_spread_partial,
            surface_failure: state.surface_failure,
            original_path_non_empty: state.original_path_non_empty,
            origin_file: state.origin_file,
            filled_shallow_slots: state.filled_shallow_slots,
            frames: state.frames,
            results: state.results,
            awaiting: state.awaiting,
        }
    }

    /// Begin the walk of `path` from `base`: run it until it completes or
    /// stands at a dependency read a hop names. Only the path build walks a
    /// path, through its stages: the walk is resumed with the answer to
    /// each read it names ([`Self::resume_walk`]).
    ///
    /// "Iterative worklist": the walker keeps an explicit stack of
    /// `WalkFrame`s and a `results` stack. Arm-splitting frames (`Union` /
    /// `Intersection`) push a `JoinUnion` / `JoinIntersection` frame
    /// followed by one `Step` frame per arm; the join combines the produced
    /// arm results per the contributor rule. Bounded by graph size (finite,
    /// interned). No stack recursion on arm descent. No depth cap.
    pub(super) fn begin_walk(
        &mut self,
        base: SemanticNodeId,
        path: &[PathSegment],
    ) -> WalkProgress {
        // Record whether this is a non-empty projected path vs an empty
        // whole-surface projection — the terminal expansion of a
        // non-empty path resolves a `DeclRef` / `InstantiationRef`
        // terminal under the caller's mode (path-precision), whereas the
        // empty whole-surface projection stays carrier-preserving.
        self.original_path_non_empty = !path.is_empty();
        self.origin_file = self
            .graph()
            .node_scope(base)
            .and_then(|scope| scope.canonical_file());
        let initial_path: verter_type_expr::OwnedSlice<PathSegment> =
            verter_type_expr::OwnedSlice::from(path.to_vec().into_boxed_slice());
        self.frames.push(WalkFrame::Step {
            node: base,
            path: initial_path,
            index: 0,
            arm_read: None,
        });
        self.run_frames()
    }

    /// Resume the walk at the hop that named its last read, with that
    /// read's answer: the hop continues from what it computed before the
    /// read, and nothing the walk completed runs again.
    ///
    /// `deliver` makes or delivers that read. A hop standing at a read its
    /// deferred operand's evaluation named has the read delivered inside the
    /// evaluation's stage, under the evaluation's own tracer and recording,
    /// where the in-place evaluation made it; any other hop folds the read
    /// into the walk first.
    pub(super) fn resume_walk(
        &mut self,
        deliver: &mut dyn FnMut() -> crate::semantic_query::CacheRead<
            QueryResult<crate::semantic_query::SemanticQueryValue>,
        >,
    ) -> WalkProgress {
        let resume = self
            .awaiting
            .take()
            .expect("a walk resumes at the hop that named its read");
        let mut frames = std::mem::take(&mut self.frames);
        let mut results = std::mem::take(&mut self.results);
        // Every read but a spread program's projection answers a node.
        let mut node_read = || super::narrow_value_cache_read(deliver());
        let next = match resume.site {
            HopSite::Spread(spread) => {
                let formula =
                    ProjectSemanticDispatch::<'_, C>::object_projection_of(deliver().value);
                let flow = self.spread_member_hop(
                    resume.current,
                    &resume.path,
                    resume.index,
                    resume.arm_read,
                    *spread,
                    formula,
                    &mut results,
                );
                self.continue_flow(
                    flow,
                    &resume.path,
                    resume.arm_read,
                    &mut frames,
                    &mut results,
                )
            }
            HopSite::MappedSource(hop) => {
                let MappedSourceHop {
                    read,
                    using,
                    source,
                    mapper,
                } = *hop;
                let step = self
                    .dispatch
                    .resume_source_carrier_read(*read, &mut node_read);
                let flow = self.mapped_source_hop(
                    step,
                    resume.current,
                    using,
                    (source, &mapper),
                    &resume.path,
                    resume.index,
                    resume.arm_read,
                    &mut results,
                );
                self.continue_flow(
                    flow,
                    &resume.path,
                    resume.arm_read,
                    &mut frames,
                    &mut results,
                )
            }
            HopSite::MappedKeySpace(hop) => {
                let MappedKeySpaceHop {
                    read,
                    key,
                    source,
                    mapper,
                } = *hop;
                let step = self
                    .dispatch
                    .resume_keyspace_admission(*read, &mut node_read);
                let flow = self.mapped_keyspace_hop(
                    step,
                    resume.current,
                    (source, &mapper),
                    key,
                    &resume.path,
                    resume.index,
                    resume.arm_read,
                    &mut results,
                );
                self.continue_flow(
                    flow,
                    &resume.path,
                    resume.arm_read,
                    &mut frames,
                    &mut results,
                )
            }
            HopSite::MappedValue { evaluation, key } => {
                let step = self
                    .dispatch
                    .resume_deferred_read(evaluation, &mut node_read);
                let flow = self.mapped_value_hop(
                    step,
                    resume.current,
                    *key,
                    &resume.path,
                    resume.index,
                    resume.arm_read,
                );
                self.continue_flow(
                    flow,
                    &resume.path,
                    resume.arm_read,
                    &mut frames,
                    &mut results,
                )
            }
            HopSite::DeferredOperand {
                evaluation,
                index,
                origin,
            } => {
                let step = self
                    .dispatch
                    .resume_deferred_read(evaluation, &mut node_read);
                self.deferred_operand_hop(
                    step,
                    resume.current,
                    &resume.path,
                    resume.index,
                    resume.arm_read,
                    origin,
                    index,
                    &mut results,
                )
            }
            site => self.resume_site(
                HopResume { site, ..resume },
                &mut node_read,
                &mut frames,
                &mut results,
            ),
        };
        self.frames = frames;
        self.results = results;
        match next {
            Some(read) => self.await_hop(read),
            None => self.run_frames(),
        }
    }

    /// Resume the hop `resume` stands at with `deliver`, its read: a
    /// carrier resolution, an apparent-type probe and a wrapper read
    /// consume the read as their in-place reads consume it; any other read
    /// folds into the walk first ([`Self::fold_read`]).
    fn resume_site(
        &mut self,
        resume: HopResume,
        deliver: &mut dyn FnMut() -> crate::semantic_query::CacheRead<QueryResult<SemanticNodeId>>,
        frames: &mut Vec<WalkFrame>,
        results: &mut Vec<SemanticNodeId>,
    ) -> Option<HopRead> {
        let HopResume {
            current,
            path,
            index,
            arm_read,
            site,
        } = resume;
        match site {
            HopSite::Carrier {
                read,
                observed,
                at: CarrierAt::Hop,
            } => match self.resume_carrier(*read, observed, deliver) {
                Err(pending) => {
                    let (key, read, observed) = *pending;
                    Some(HopRead {
                        key: WalkNeed::Query(key),
                        resume: HopResume {
                            current,
                            path,
                            index,
                            arm_read,
                            site: HopSite::Carrier {
                                read,
                                observed,
                                at: CarrierAt::Hop,
                            },
                        },
                    })
                }
                Ok(resolved) if resolved == current => {
                    // Genuinely-unresolvable carrier — honest terminal miss.
                    results.push(self.opaque_miss());
                    None
                }
                Ok(resolved) => self.walk_hops(resolved, &path, index, arm_read, frames, results),
            },
            site @ (HopSite::Carrier { .. } | HopSite::Terminal(_) | HopSite::Expand(_)) => {
                let resume = HopResume {
                    current,
                    path,
                    index,
                    arm_read,
                    site,
                };
                match self.resume_terminal(resume, deliver) {
                    Ok(terminal) => {
                        results.push(terminal);
                        None
                    }
                    Err(read) => Some(*read),
                }
            }
            HopSite::Wrapper(hop) => {
                let answer = super::apparent_type::GlobalWrapper::of_read(deliver().value);
                match self.wrapper_settled(*hop, answer) {
                    Err(pending) => Some(Self::wrapper_pending(
                        current, path, index, arm_read, *pending,
                    )),
                    Ok((use_surface, wrapper)) => self.wrapper_resumed(
                        current,
                        path,
                        index,
                        arm_read,
                        use_surface,
                        wrapper,
                        frames,
                        results,
                    ),
                }
            }
            site => {
                let value = self.fold_read(deliver());
                self.resume_hop(
                    HopResume {
                        current,
                        path,
                        index,
                        arm_read,
                        site,
                    },
                    value,
                    frames,
                    results,
                )
            }
        }
    }

    /// Begin resolving the carrier `node`'s head under the observation its
    /// in-place resolution makes ([`ProjectSemanticDispatch::resolve_carrier_subject_fact`]):
    /// its subject, or the read it names next with the resolution and what
    /// it observed so far retained.
    #[allow(clippy::type_complexity)]
    fn begin_carrier(
        &mut self,
        node: SemanticNodeId,
        context: crate::semantic_query::ProjectionReductionContext,
    ) -> Result<
        SemanticNodeId,
        Box<(
            SemanticQueryKey,
            Box<super::carrier::CarrierRead>,
            super::flow_return_fact::ObservedRead<()>,
        )>,
    > {
        let dispatch = self.dispatch;
        let scope = dispatch.begin_read_observation();
        match dispatch.begin_carrier_read(node, context) {
            super::carrier::CarrierStep::Done(resolved) => {
                Ok(self.carrier_settled(scope.finish(resolved)))
            }
            super::carrier::CarrierStep::Read(key, read) => {
                Err(Box::new((key, read, scope.finish(()))))
            }
        }
    }

    /// The next stage of a carrier resolution [`Self::begin_carrier`]
    /// began: its read delivered under the reopened observation.
    #[allow(clippy::type_complexity)]
    fn resume_carrier(
        &mut self,
        read: super::carrier::CarrierRead,
        observed: super::flow_return_fact::ObservedRead<()>,
        deliver: &mut dyn FnMut() -> crate::semantic_query::CacheRead<QueryResult<SemanticNodeId>>,
    ) -> Result<
        SemanticNodeId,
        Box<(
            SemanticQueryKey,
            Box<super::carrier::CarrierRead>,
            super::flow_return_fact::ObservedRead<()>,
        )>,
    > {
        let dispatch = self.dispatch;
        let scope = observed.resume(dispatch);
        let answer = dispatch.carrier_resolution_of(deliver());
        match dispatch.resume_carrier_read(read, answer) {
            super::carrier::CarrierStep::Done(resolved) => {
                Ok(self.carrier_settled(scope.finish(resolved)))
            }
            super::carrier::CarrierStep::Read(key, read) => {
                Err(Box::new((key, read, scope.finish(()))))
            }
        }
    }

    /// A settled carrier resolution adopted into the walk, as its in-place
    /// resolution is ([`Self::resolve_carrier_subject`]).
    fn carrier_settled(
        &mut self,
        observed: super::flow_return_fact::ObservedRead<super::carrier::CarrierResolution>,
    ) -> SemanticNodeId {
        let resolved = self.dispatch.adopt_carrier_observation(observed);
        self.adopt_carrier_resolution(resolved)
    }

    /// Begin the read of the global wrapper `name` over `args`: in the walk's
    /// origin file's project first, then — when `demand_fallback` and the
    /// origin's read did not settle — in the demand's. Each project's read
    /// looks the interface's first declaration up
    /// ([`WrapperStage::Lookup`]), each port and file the lookup reads a
    /// dependency of the walk, and then instantiates it.
    #[allow(clippy::type_complexity)]
    fn begin_wrapper_read(
        &mut self,
        name: &'static str,
        args: Vec<SemanticNodeId>,
        demand_fallback: bool,
        use_surface: WrapperUse,
    ) -> Result<(WrapperUse, super::apparent_type::GlobalWrapper), Box<(WalkNeed, WrapperHop)>>
    {
        let hop = WrapperHop {
            name,
            args,
            by_origin: true,
            demand_fallback,
            stage: WrapperStage::Instantiate,
            use_surface,
        };
        match self.origin_file.clone() {
            Some(origin) => self.wrapper_in(hop, origin.as_ref()),
            None => self.wrapper_settled(hop, super::apparent_type::GlobalWrapper::Unsettled),
        }
    }

    /// The wrapper read in `canonical`'s project: its declaration lookup
    /// begun and stepped as far as it goes without a port or a file.
    #[allow(clippy::type_complexity)]
    fn wrapper_in(
        &mut self,
        mut hop: WrapperHop,
        canonical: &str,
    ) -> Result<(WrapperUse, super::apparent_type::GlobalWrapper), Box<(WalkNeed, WrapperHop)>>
    {
        if self
            .dispatch
            .project_stable_key_for_canonical(canonical)
            .is_none()
        {
            return self.wrapper_settled(hop, super::apparent_type::GlobalWrapper::Unsettled);
        }
        let (lookup, step) = super::port_continuations::GlobalLookup::begin(
            Arc::from(canonical),
            Arc::from(hop.name),
        );
        hop.stage = WrapperStage::Lookup(lookup);
        self.advance_wrapper_lookup(hop, step)
    }

    /// Carry a wrapper read's lookup on from `step`: the port or file it
    /// reads next, or — the declaration found — the interface's
    /// instantiation; a project that declares no such interface settles
    /// the read.
    #[allow(clippy::type_complexity)]
    fn advance_wrapper_lookup(
        &mut self,
        mut hop: WrapperHop,
        step: super::port_continuations::GlobalStep,
    ) -> Result<(WrapperUse, super::apparent_type::GlobalWrapper), Box<(WalkNeed, WrapperHop)>>
    {
        use super::port_continuations::GlobalStep;
        let need = match step {
            GlobalStep::Found(None) => {
                return self.wrapper_settled(hop, super::apparent_type::GlobalWrapper::Absent);
            }
            GlobalStep::Found(Some(declaration)) => {
                hop.stage = WrapperStage::Instantiate;
                WalkNeed::Query(
                    self.dispatch
                        .global_wrapper_key(&declaration, hop.name, &hop.args),
                )
            }
            GlobalStep::Port => WalkNeed::Port,
            GlobalStep::Load(file) => WalkNeed::Load(file),
            GlobalStep::Index(file) => WalkNeed::Index(file),
        };
        Err(Box::new((need, hop)))
    }

    /// A wrapper read whose lookup stood at a port or a file, resumed with
    /// its answer.
    #[allow(clippy::type_complexity)]
    fn resume_wrapper_lookup(
        &mut self,
        mut hop: WrapperHop,
        answer: LookupAnswer,
    ) -> Result<(WrapperUse, super::apparent_type::GlobalWrapper), Box<(WalkNeed, WrapperHop)>>
    {
        let WrapperStage::Lookup(mut lookup) =
            std::mem::replace(&mut hop.stage, WrapperStage::Instantiate)
        else {
            unreachable!("a wrapper read resumed with a port or a file stands in its lookup")
        };
        let step = match answer {
            LookupAnswer::Port(answer) => lookup.resume_port(answer),
            LookupAnswer::Source(serve) => lookup.resume_source(serve),
        };
        hop.stage = WrapperStage::Lookup(lookup);
        self.advance_wrapper_lookup(hop, step)
    }

    /// A wrapper read answered `answer`: settled, or — unsettled in the
    /// origin file's project, when the read falls back — read again in the
    /// demand's.
    #[allow(clippy::type_complexity)]
    fn wrapper_settled(
        &mut self,
        hop: WrapperHop,
        answer: super::apparent_type::GlobalWrapper,
    ) -> Result<(WrapperUse, super::apparent_type::GlobalWrapper), Box<(WalkNeed, WrapperHop)>>
    {
        match answer {
            super::apparent_type::GlobalWrapper::Unsettled
                if hop.by_origin && hop.demand_fallback =>
            {
                self.wrapper_by_demand(hop)
            }
            settled => Ok((hop.use_surface, settled)),
        }
    }

    /// The wrapper read in the demand's project, which a read the origin
    /// file's project left unsettled falls back to.
    #[allow(clippy::type_complexity)]
    fn wrapper_by_demand(
        &mut self,
        mut hop: WrapperHop,
    ) -> Result<(WrapperUse, super::apparent_type::GlobalWrapper), Box<(WalkNeed, WrapperHop)>>
    {
        self.dispatch.fold_into_top_build_local_taint(false, true);
        let Some(demand) = self.dispatch.wrapper_demand_canonical() else {
            return Ok((
                hop.use_surface,
                super::apparent_type::GlobalWrapper::Unsettled,
            ));
        };
        hop.by_origin = false;
        self.wrapper_in(hop, demand.as_ref())
    }

    /// The hop standing at a wrapper read's next dependency `need`.
    fn wrapper_pending(
        current: SemanticNodeId,
        path: verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        arm_read: Option<ArmRead>,
        (need, hop): (WalkNeed, WrapperHop),
    ) -> HopRead {
        HopRead {
            key: need,
            resume: HopResume {
                current,
                path,
                index,
                arm_read,
                site: HopSite::Wrapper(Box::new(hop)),
            },
        }
    }

    /// The node a walk standing at `current` goes on from over the wrapper
    /// it read, for the member uses: `None` when it has none.
    fn wrapper_surface(
        current: SemanticNodeId,
        use_surface: &WrapperUse,
        wrapper: super::apparent_type::GlobalWrapper,
    ) -> Option<SemanticNodeId> {
        use super::apparent_type::GlobalWrapper;
        match (wrapper, use_surface) {
            (GlobalWrapper::Surface(surface), WrapperUse::Member) => Some(surface),
            (
                GlobalWrapper::Surface(surface),
                WrapperUse::DistinctMember | WrapperUse::RuntimeNominal,
            ) if surface != current => Some(surface),
            _ => None,
        }
    }

    /// The wrapper's surface and its view, when it settled on an object:
    /// what a tuple or array arm of a composite split reports its key off.
    fn wrapper_view_of(
        &self,
        wrapper: super::apparent_type::GlobalWrapper,
    ) -> Option<(crate::semantic_query::SurfaceView, SemanticNodeId)> {
        let super::apparent_type::GlobalWrapper::Surface(surface) = wrapper else {
            return None;
        };
        match self.graph().node_data(surface).as_deref() {
            Some(SemanticNodeData::Object(view)) => Some((view.clone(), surface)),
            _ => None,
        }
    }

    /// What a hop standing at `current` does with the wrapper it read, used
    /// as `use_surface` says — the same whether the wrapper settled where
    /// the hop stands or was delivered to it. A composite join's read is
    /// resumed by its join ([`Self::resume_composite_decision`]).
    #[allow(clippy::too_many_arguments)]
    fn use_wrapper(
        &mut self,
        current: SemanticNodeId,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        arm_read: Option<ArmRead>,
        use_surface: WrapperUse,
        wrapper: super::apparent_type::GlobalWrapper,
        results: &mut Vec<SemanticNodeId>,
    ) -> HopFlow {
        match use_surface {
            WrapperUse::ArmView => {
                let view = self.wrapper_view_of(wrapper);
                let tuple = matches!(
                    self.graph().node_data(current).as_deref(),
                    Some(SemanticNodeData::Tuple { .. })
                );
                if tuple {
                    self.tuple_index_hop(current, path, index, arm_read, Some(view), results)
                } else {
                    self.array_index_hop(current, path, index, arm_read, Some(view), results)
                }
            }
            WrapperUse::ObjectMember(read) => {
                let ObjectMemberRead { surface, key } = *read;
                let apparent = self.object_member_of(current, &key, wrapper);
                self.object_member_after(
                    current, &surface, &key, path, index, arm_read, apparent, results,
                )
            }
            WrapperUse::CompositeObject(_) => {
                unreachable!("a composite join's wrapper read is resumed by its join")
            }
            use_surface => match Self::wrapper_surface(current, &use_surface, wrapper) {
                Some(surface) => HopFlow::Next(surface, index),
                None => {
                    results.push(self.opaque_miss());
                    HopFlow::Stop
                }
            },
        }
    }

    /// A hop reading the global wrapper `name` over `args` as `use_surface`
    /// says: the hop goes on, stops, or stands at the read's next
    /// dependency.
    #[allow(clippy::too_many_arguments)]
    fn read_wrapper_hop(
        &mut self,
        current: SemanticNodeId,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        arm_read: Option<ArmRead>,
        (name, args): (&'static str, Vec<SemanticNodeId>),
        demand_fallback: bool,
        use_surface: WrapperUse,
        results: &mut Vec<SemanticNodeId>,
    ) -> HopFlow {
        match self.begin_wrapper_read(name, args, demand_fallback, use_surface) {
            Ok((use_surface, wrapper)) => self.use_wrapper(
                current,
                path,
                index,
                arm_read,
                use_surface,
                wrapper,
                results,
            ),
            Err(pending) => HopFlow::Read(Box::new(Self::wrapper_pending(
                current,
                path.clone(),
                index,
                arm_read,
                *pending,
            ))),
        }
    }

    /// A hop reading `current`'s members off its apparent wrapper: the hop
    /// goes on at the wrapper's surface, stops with a miss, or reads it.
    fn wrapper_hop(
        &mut self,
        current: SemanticNodeId,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        arm_read: Option<ArmRead>,
        use_surface: WrapperUse,
        results: &mut Vec<SemanticNodeId>,
    ) -> HopFlow {
        let Some(wrapper) = self.dispatch.apparent_wrapper_of(current) else {
            results.push(self.opaque_miss());
            return HopFlow::Stop;
        };
        self.read_wrapper_hop(
            current,
            path,
            index,
            arm_read,
            wrapper,
            true,
            use_surface,
            results,
        )
    }

    /// Carry a resumed hop on from `flow`: walk on, stop, or stand at the
    /// next dependency.
    fn continue_flow(
        &mut self,
        flow: HopFlow,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        arm_read: Option<ArmRead>,
        frames: &mut Vec<WalkFrame>,
        results: &mut Vec<SemanticNodeId>,
    ) -> Option<HopRead> {
        match flow {
            HopFlow::Next(node, index) => {
                self.walk_hops(node, path, index, arm_read, frames, results)
            }
            HopFlow::Stop => None,
            HopFlow::Read(read) => Some(*read),
        }
    }

    /// A hop whose wrapper read settled after a delivery, resumed: a
    /// composite join decides on, any other use goes on as
    /// [`Self::use_wrapper`] says.
    #[allow(clippy::too_many_arguments)]
    fn wrapper_resumed(
        &mut self,
        current: SemanticNodeId,
        path: verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        arm_read: Option<ArmRead>,
        use_surface: WrapperUse,
        wrapper: super::apparent_type::GlobalWrapper,
        frames: &mut Vec<WalkFrame>,
        results: &mut Vec<SemanticNodeId>,
    ) -> Option<HopRead> {
        if let WrapperUse::CompositeObject(decision) = use_surface {
            return self.resume_composite_decision(*decision, wrapper, frames, results);
        }
        let flow = self.use_wrapper(
            current,
            &path,
            index,
            arm_read,
            use_surface,
            wrapper,
            results,
        );
        self.continue_flow(flow, &path, arm_read, frames, results)
    }

    /// Resume the walk standing at its wrapper lookup's port or file with
    /// `answer`: the lookup goes on from where it stood, and nothing the
    /// walk completed runs again.
    pub(super) fn resume_lookup(&mut self, answer: LookupAnswer) -> WalkProgress {
        let HopResume {
            current,
            path,
            index,
            arm_read,
            site,
        } = self
            .awaiting
            .take()
            .expect("a walk resumes at the hop that named its read");
        let HopSite::Wrapper(hop) = site else {
            unreachable!("only a wrapper's lookup reads a port or a file")
        };
        let mut frames = std::mem::take(&mut self.frames);
        let mut results = std::mem::take(&mut self.results);
        let next = match self.resume_wrapper_lookup(*hop, answer) {
            Err(pending) => Some(Self::wrapper_pending(
                current, path, index, arm_read, *pending,
            )),
            Ok((use_surface, wrapper)) => self.wrapper_resumed(
                current,
                path,
                index,
                arm_read,
                use_surface,
                wrapper,
                &mut frames,
                &mut results,
            ),
        };
        self.frames = frames;
        self.results = results;
        match next {
            Some(read) => self.await_hop(read),
            None => self.run_frames(),
        }
    }

    /// Stand at `read`: the walk waits on its key, and resumes the hop with
    /// its answer.
    fn await_hop(&mut self, read: HopRead) -> WalkProgress {
        self.awaiting = Some(read.resume);
        WalkProgress::Read(read.key)
    }

    /// Run the walk's frames until they complete or a hop names a read.
    fn run_frames(&mut self) -> WalkProgress {
        let mut frames = std::mem::take(&mut self.frames);
        let mut results = std::mem::take(&mut self.results);
        let stopped = loop {
            let Some(frame) = frames.pop() else {
                break None;
            };
            match frame {
                WalkFrame::Step {
                    node,
                    path,
                    index,
                    arm_read,
                } => {
                    if let Some(read) =
                        self.advance_step(node, &path, index, arm_read, &mut frames, &mut results)
                    {
                        break Some(read);
                    }
                }
                WalkFrame::JoinUnion {
                    arm_count,
                    composite,
                } => {
                    if let Some(join) = composite {
                        match self.decide_composite_join(
                            join,
                            arm_count,
                            true,
                            &mut frames,
                            &mut results,
                        ) {
                            Ok(true) => continue,
                            Ok(false) => {}
                            Err(read) => break Some(*read),
                        }
                    }
                    self.join_union(arm_count, &mut results);
                }
                WalkFrame::JoinIntersection {
                    arm_count,
                    composite,
                } => {
                    if let Some(join) = composite {
                        match self.decide_composite_join(
                            join,
                            arm_count,
                            false,
                            &mut frames,
                            &mut results,
                        ) {
                            Ok(true) => continue,
                            Ok(false) => {}
                            Err(read) => break Some(*read),
                        }
                    }
                    self.join_intersection(arm_count, &mut results);
                }
            }
        };
        match stopped {
            Some(read) => {
                self.frames = frames;
                self.results = results;
                self.await_hop(read)
            }
            None => WalkProgress::Done(results.pop().unwrap_or_else(|| self.opaque_miss())),
        }
    }

    /// Derived accessor for the projection mode. The full demand axis
    /// lives on [`Self::context`].
    #[inline]
    fn mode(&self) -> ProjectionMode {
        self.context.mode
    }

    /// The only constructor for a fresh reduction context inside the walker.
    ///
    /// `template` owns the local mode/demand/provenance/merge semantics;
    /// orthogonal request policy is inherited from the walker's entry context.
    /// Carrier demotions that intentionally retain every axis use
    /// [`ProjectionReductionContext::into_structural_transit_with_mode`]
    /// directly instead.
    #[inline]
    fn context_from_template(
        &self,
        template: crate::semantic_query::ProjectionReductionContext,
    ) -> crate::semantic_query::ProjectionReductionContext {
        template.with_orthogonal_axes_from(self.context)
    }

    /// Surface-provenance accessor (by design). The macro
    /// type-argument own-body entry context flows from the
    /// `ProjectPath`'s context onto the walker; the `DeclPlaceholder`
    /// expansion below preserves it onto its `Instantiate` dispatch so
    /// the unwrapped declaration's own-body members are stamped
    /// `declared_in_macro_type_arg = true`. Member-value sub-walks
    /// downgrade to structural at the point they re-dispatch.
    #[inline]
    fn provenance(&self) -> crate::semantic_query::SurfaceProvenanceContext {
        self.context.provenance
    }

    /// Effective surface provenance for a carrier-unwrap dispatch in the
    /// shallow-surface worklist (transparent-carrier provenance downgrade).
    ///
    /// When a `Frame::Visit` carries a `provenance_override` (set when the
    /// walker crossed a TRANSPARENT carrier — an identity-utility `Alias`
    /// such as `NoInfer<T>`, or any alias-target indirection — whose own
    /// body has no declared members), that override wins so members reached
    /// THROUGH the carrier are NOT stamped `MacroTypeArgOwnBody`. Otherwise
    /// the walker's constructing context provenance applies.
    #[inline]
    fn effective_provenance(
        &self,
        provenance_override: Option<crate::semantic_query::SurfaceProvenanceContext>,
    ) -> crate::semantic_query::SurfaceProvenanceContext {
        provenance_override.unwrap_or_else(|| self.provenance())
    }

    fn graph(&self) -> crate::semantic_query_memo::GraphIn<'_, C::Observe> {
        self.dispatch.graph()
    }

    fn opaque_miss(&self) -> SemanticNodeId {
        self.dispatch.opaque(QueryError::Miss)
    }

    fn preserve_deferred_path(&self, base: SemanticNodeId, path: &[PathSegment]) -> SemanticNodeId {
        // Member navigation carrier-stops on an open surface. Authored indexed
        // accesses retain their operation and every subsequent path segment.
        if !matches!(path.first(), Some(PathSegment::Index(_))) {
            return base;
        }
        path.iter().fold(base, |object, segment| {
            let index = match segment {
                PathSegment::Index(key) => key.clone(),
                PathSegment::Member(key) => match key {
                    crate::semantic_query::PropertyKey::String(text) => {
                        IndexKey::String(text.clone())
                    }
                    crate::semantic_query::PropertyKey::Number(number) => IndexKey::Number(*number),
                    crate::semantic_query::PropertyKey::UniqueSymbol(symbol) => {
                        IndexKey::UniqueSymbol(symbol.clone())
                    }
                },
            };
            self.graph().intern_preserving_scope(
                base,
                SemanticNodeData::IndexedAccess {
                    object,
                    index,
                    origin: crate::semantic_query::IndexedAccessOrigin::Composed,
                },
            )
        })
    }

    /// The type an indexed access reads off the index signatures
    /// `signatures` for a key no property names — the index step of
    /// TypeScript's `getPropertyTypeForIndexType` over
    /// `getApplicableIndexInfo`. `None` when no index signature applies, or
    /// when the answer is not decided from the graph.
    ///
    /// - An index whose key type is not `string` applies when the key is
    ///   assignable to it (a number or number literal to a number index, a
    ///   symbol to a symbol index, a string matching a template to that
    ///   template), and a number index also to a numeric string name
    ///   (`'1.5'`, `'-1'`) and to `` `${number}` ``. Several applicable ones
    ///   intersect their types.
    /// - A `string` index applies when no other does, to a key assignable to
    ///   `string` or `number`. With `recover_symbol`, a symbol key no other
    ///   index takes reads it too — the type the checker recovers with after
    ///   TS2538 (`getApplicableIndexInfo(…) || getIndexInfoOfType(…,
    ///   string)`); a union member's read (`getApplicableIndexInfoForName`)
    ///   does not.
    ///
    /// The read follows the declaring project's `strictNullChecks` as a
    /// property read does ([`Self::index_read`]).
    fn index_signature_read(
        &self,
        object: SemanticNodeId,
        signatures: &[crate::semantic_query::IndexSignature],
        key: IndexAccessKey<'_>,
        recover_symbol: bool,
    ) -> Option<SemanticNodeId> {
        use crate::semantic_query::{LiteralValue, PrimitiveKind};
        if signatures.is_empty() {
            return None;
        }
        let key_node = match key {
            IndexAccessKey::Name(PropertyKey::String(text)) => Some(self.graph().intern_node(
                SemanticNodeData::Literal(LiteralValue::String(text.to_string())),
            )),
            IndexAccessKey::Name(PropertyKey::Number(number)) => Some(self.graph().intern_node(
                SemanticNodeData::Literal(LiteralValue::Number(number.get() as f64)),
            )),
            IndexAccessKey::Name(PropertyKey::UniqueSymbol(_)) => None,
            IndexAccessKey::Type(node) => Some(node),
        };
        let symbol_like = match key {
            IndexAccessKey::Name(PropertyKey::UniqueSymbol(_)) => true,
            IndexAccessKey::Type(node) => matches!(
                self.graph().node_data(node).as_deref(),
                Some(
                    SemanticNodeData::Primitive(PrimitiveKind::Symbol)
                        | SemanticNodeData::TypeOfNominal(_)
                )
            ),
            IndexAccessKey::Name(_) => false,
        };
        let object_scope = self
            .graph()
            .node_scope(object)
            .and_then(|scope| scope.canonical_file());
        // One entry per index key type: a union key type declares one
        // index signature per constituent, as the checker splits it.
        let mut string_values: Vec<(SemanticNodeId, Option<verter_type_expr::OwnedStr>)> =
            Vec::new();
        let mut applicable: Vec<(SemanticNodeId, Option<verter_type_expr::OwnedStr>)> = Vec::new();
        for signature in signatures {
            let origin = signature
                .declaration_origin
                .clone()
                .or_else(|| object_scope.clone());
            for key_type in self.index_key_types(signature.key_type) {
                if self.is_string_key_type(key_type) {
                    string_values.push((signature.value_type, origin.clone()));
                    continue;
                }
                if self.index_key_applies(key_node, symbol_like, key_type)? {
                    applicable.push((signature.value_type, origin.clone()));
                }
            }
        }
        let chosen = if !applicable.is_empty() {
            applicable
        } else if !string_values.is_empty()
            && ((recover_symbol && symbol_like) || self.index_key_applies_to_string(key_node)?)
        {
            string_values
        } else {
            return None;
        };
        let reads: Vec<SemanticNodeId> = chosen
            .iter()
            .map(|(value, origin)| self.index_read(*value, false, origin.as_deref()))
            .collect();
        Some(match reads.as_slice() {
            [only] => *only,
            _ => self
                .dispatch
                .intern_normalized_union_or_intersection(&reads, false),
        })
    }

    /// The key types one index signature declares: a union key type
    /// declares one per constituent, as the checker splits it.
    fn index_key_types(&self, key_type: SemanticNodeId) -> Vec<SemanticNodeId> {
        match self.graph().node_data(key_type).as_deref() {
            Some(SemanticNodeData::Union(members)) => members.iter().copied().collect(),
            _ => vec![key_type],
        }
    }

    fn is_string_key_type(&self, key_type: SemanticNodeId) -> bool {
        matches!(
            self.graph().node_data(key_type).as_deref(),
            Some(SemanticNodeData::Primitive(
                crate::semantic_query::PrimitiveKind::String
            ))
        )
    }

    /// Whether `view` is the checker's `isStringIndexSignatureOnlyType`
    /// object: no property, and one index key type, `string`.
    fn is_string_index_only(&self, view: &crate::semantic_query::SurfaceView) -> bool {
        if !view.positive_members().is_empty()
            || (view.has_known_index_signature() && view.index_signatures.is_empty())
        {
            return false;
        }
        let mut key_types: Vec<SemanticNodeId> = Vec::new();
        for signature in view.index_signatures.iter() {
            for key_type in self.index_key_types(signature.key_type) {
                if !key_types.contains(&key_type) {
                    key_types.push(key_type);
                }
            }
        }
        matches!(key_types.as_slice(), [only] if self.is_string_key_type(*only))
    }

    /// Whether the key is assignable to `string | number` — the keys a
    /// string-index-only object reads as `string`.
    fn key_is_string_or_number_like(&self, key: IndexAccessKey<'_>) -> bool {
        use crate::semantic_query::{LiteralValue, PrimitiveKind};
        match key {
            IndexAccessKey::Name(PropertyKey::String(_) | PropertyKey::Number(_)) => true,
            IndexAccessKey::Name(PropertyKey::UniqueSymbol(_)) => false,
            IndexAccessKey::Type(node) => matches!(
                self.graph().node_data(node).as_deref(),
                Some(
                    SemanticNodeData::Primitive(PrimitiveKind::String | PrimitiveKind::Number)
                        | SemanticNodeData::Literal(
                            LiteralValue::String(_) | LiteralValue::Number(_)
                        )
                        | SemanticNodeData::TemplateLiteral { .. }
                )
            ),
        }
    }

    /// The `string` key type node the checker rewrites a string-index-only
    /// read's key to.
    fn string_key(&self) -> SemanticNodeId {
        self.graph().intern_node(SemanticNodeData::Primitive(
            crate::semantic_query::PrimitiveKind::String,
        ))
    }

    /// Whether a non-`string` index whose key type is `index_key` applies
    /// to the key — the checker's `isApplicableIndexType`. `key` is `None`
    /// for a unique-symbol name, which only a symbol index takes. `None`
    /// when the relation does not decide.
    fn index_key_applies(
        &self,
        key: Option<SemanticNodeId>,
        symbol_like: bool,
        index_key: SemanticNodeId,
    ) -> Option<bool> {
        use crate::semantic_query::{LiteralValue, PrimitiveKind};
        let Some(key) = key else {
            return Some(
                symbol_like
                    && matches!(
                        self.graph().node_data(index_key).as_deref(),
                        Some(SemanticNodeData::Primitive(PrimitiveKind::Symbol))
                    ),
            );
        };
        if matches!(
            self.graph().node_data(index_key).as_deref(),
            Some(SemanticNodeData::Primitive(PrimitiveKind::Number))
        ) {
            let numeric_string = match self.graph().node_data(key).as_deref() {
                Some(SemanticNodeData::Literal(LiteralValue::String(text))) => {
                    super::relation_predicates::is_numeric_literal_name(text.as_str())
                }
                Some(SemanticNodeData::TemplateLiteral {
                    quasis,
                    expressions,
                }) => {
                    quasis.iter().all(|quasi| quasi.is_empty())
                        && matches!(
                            expressions.as_ref(),
                            [only] if matches!(
                                self.graph().node_data(*only).as_deref(),
                                Some(SemanticNodeData::Primitive(PrimitiveKind::Number))
                            )
                        )
                }
                _ => false,
            };
            if numeric_string {
                return Some(true);
            }
        }
        self.key_assignable(key, index_key)
    }

    /// Whether a `string` index applies to the key: the key is assignable
    /// to `string` or to `number`.
    fn index_key_applies_to_string(&self, key: Option<SemanticNodeId>) -> Option<bool> {
        use crate::semantic_query::PrimitiveKind;
        let Some(key) = key else {
            return Some(false);
        };
        let string = self.string_key();
        if self.key_assignable(key, string)? {
            return Some(true);
        }
        let number = self
            .graph()
            .intern_node(SemanticNodeData::Primitive(PrimitiveKind::Number));
        self.key_assignable(key, number)
    }

    /// The relation authority's assignability of an index key; `None` when
    /// it does not decide.
    fn key_assignable(&self, key: SemanticNodeId, target: SemanticNodeId) -> Option<bool> {
        match self.dispatch.execute_relate_pair(key, target) {
            super::dispatch_txn::RelationStep::Assignable { .. } => Some(true),
            super::dispatch_txn::RelationStep::NotAssignable => Some(false),
            _ => None,
        }
    }

    /// The apparent surface that declares `name` for the object `node`
    /// whose own surface is `view` — the members the checker's
    /// `getPropertyOfType` adds after an object's own: the apparent
    /// `Function` type of an object with call or construct signatures,
    /// then the global `Object` — both read where the caller stands.
    fn apparent_member_surface(
        &self,
        node: SemanticNodeId,
        view: &crate::semantic_query::SurfaceView,
        name: &PropertyKey,
    ) -> ApparentMember {
        if let Some(apparent) = self.apparent_function_member(node, view, name) {
            return apparent;
        }
        // Read in the subject's own project, so an answer that names no
        // project stays a shared one.
        let Some(origin) = self.origin_file.as_deref() else {
            return ApparentMember::Undecided;
        };
        let object = self.dispatch.global_wrapper_surface("Object", &[], origin);
        self.object_member_of(node, name, object)
    }

    /// The member the apparent `Function` type of an object with call or
    /// construct signatures declares for `name`: `None` when the object has
    /// no signatures or the apparent type does not declare it, and the
    /// global `Object` is read next ([`Self::object_member_of`]). The
    /// apparent type is a declinable probe, read in place: a frame need could
    /// not keep a failed probe's partiality inside its observation.
    fn apparent_function_member(
        &self,
        node: SemanticNodeId,
        view: &crate::semantic_query::SurfaceView,
        name: &PropertyKey,
    ) -> Option<ApparentMember> {
        if view.call_signatures.is_empty() && view.construct_signatures.is_empty() {
            return None;
        }
        let Some(apparent) = self.dispatch.apparent_type_of(node) else {
            return Some(ApparentMember::Undecided);
        };
        (apparent != node && !self.surface_proves_absent(apparent, name))
            .then_some(ApparentMember::Found(apparent))
    }

    /// Whether the global `Object` read in the subject's own project
    /// (`object`) declares `name` for the object `node`.
    fn object_member_of(
        &self,
        node: SemanticNodeId,
        name: &PropertyKey,
        object: super::apparent_type::GlobalWrapper,
    ) -> ApparentMember {
        use super::apparent_type::GlobalWrapper;
        match object {
            GlobalWrapper::Absent => ApparentMember::Absent,
            GlobalWrapper::Surface(object) if object == node => ApparentMember::Absent,
            GlobalWrapper::Surface(object) => {
                if self.surface_proves_absent(object, name) {
                    ApparentMember::Absent
                } else {
                    ApparentMember::Found(object)
                }
            }
            GlobalWrapper::Unsettled => ApparentMember::Undecided,
        }
    }

    /// An object's member its own surface `surface` does not declare, read
    /// the checker's way past it: the apparent `Function` type's member of
    /// an object with signatures, then the global `Object`'s — read in the
    /// subject's project as the hop's own dependency
    /// ([`WrapperUse::ObjectMember`]) — then the index signature that
    /// applies to the key.
    #[allow(clippy::too_many_arguments)]
    fn object_member_hop(
        &mut self,
        current: SemanticNodeId,
        surface: crate::semantic_query::SurfaceView,
        key: PropertyKey,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        arm_read: Option<ArmRead>,
        results: &mut Vec<SemanticNodeId>,
    ) -> HopFlow {
        if let Some(apparent) = self.apparent_function_member(current, &surface, &key) {
            return self.object_member_after(
                current, &surface, &key, path, index, arm_read, apparent, results,
            );
        }
        self.read_wrapper_hop(
            current,
            path,
            index,
            arm_read,
            ("Object", Vec::new()),
            false,
            WrapperUse::ObjectMember(Box::new(ObjectMemberRead { surface, key })),
            results,
        )
    }

    /// An object's member read past its own surface once its apparent
    /// member is known: the apparent surface the walk goes on at, else the
    /// index signature that applies to the key. An arm of a composite split
    /// reports how it read the key.
    #[allow(clippy::too_many_arguments)]
    fn object_member_after(
        &mut self,
        current: SemanticNodeId,
        surface: &crate::semantic_query::SurfaceView,
        key: &PropertyKey,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        arm_read: Option<ArmRead>,
        apparent: ApparentMember,
        results: &mut Vec<SemanticNodeId>,
    ) -> HopFlow {
        let mode = arm_read.and_then(|read| (read.at == index).then_some(read.mode));
        let read = match apparent {
            ApparentMember::Found(apparent) => {
                self.note_arm(arm_read, index, surface, current, ArmHow::Apparent);
                return HopFlow::Next(apparent, index);
            }
            ApparentMember::Undecided => {
                self.note_arm(arm_read, index, surface, current, ArmHow::Undecided);
                None
            }
            ApparentMember::Absent => {
                let read = self.index_signature_read(
                    current,
                    &surface.index_signatures,
                    IndexAccessKey::Name(key),
                    mode.is_none(),
                );
                let how = if read.is_some() {
                    ArmHow::Index
                } else {
                    ArmHow::Nothing
                };
                self.note_arm(arm_read, index, surface, current, how);
                read
            }
        };
        match read {
            Some(value) => {
                let next = self.step_through_index_signature(current, value, &path[index]);
                HopFlow::Next(next, index + 1)
            }
            None => {
                results.push(self.opaque_miss());
                HopFlow::Stop
            }
        }
    }

    /// Whether `node` is a surface every member of which is known and none
    /// of which is named `name` (in either element-access spelling).
    fn surface_proves_absent(&self, node: SemanticNodeId, name: &PropertyKey) -> bool {
        let Some(SemanticNodeData::Object(view)) = self
            .graph()
            .node_data(node)
            .as_deref()
            .map(crate::semantic_query::SemanticNodeData::clone)
        else {
            return false;
        };
        self.surface_view_proves_absent(&view, name)
    }

    /// [`Self::surface_proves_absent`] over a surface already read.
    fn surface_view_proves_absent(
        &self,
        view: &crate::semantic_query::SurfaceView,
        name: &PropertyKey,
    ) -> bool {
        let absent = |needle: &PropertyKey| {
            view.project_known_key_accessor(needle).is_none()
                && matches!(
                    view.project_known_key(needle),
                    crate::semantic_query::SurfaceKeyProjection::AbsentProven
                )
        };
        !view
            .positive_members()
            .iter()
            .any(|member| member.key.as_known().is_none())
            && absent(name)
            && name.element_access_equivalent().as_ref().is_none_or(absent)
            && !matches!(name, PropertyKey::String(text) if view.withholds_key(text.as_ref()))
    }

    /// Record the step an indexed access takes through an index signature
    /// from `object` to `value` and return `value`, the walk's next node.
    fn step_through_index_signature(
        &mut self,
        object: SemanticNodeId,
        value: SemanticNodeId,
        segment: &PathSegment,
    ) -> SemanticNodeId {
        let (edge_kind, meta) = match segment {
            PathSegment::Index(ix) => (OriginEdgeKind::ProjectIndex, OriginMeta::Index(ix.clone())),
            PathSegment::Member(key) => (
                OriginEdgeKind::ProjectMember,
                OriginMeta::ProjectedMember {
                    key: key.clone(),
                    provenance: verter_audit::MemberEdgeProvenance::PathProjection,
                },
            ),
        };
        crate::semantic_query_memo::record_origin_edge!(
            self.graph(),
            value,
            edge_kind,
            Arc::from(vec![object].into_boxed_slice()),
            meta,
            self.fence.clone(),
        );
        self.record_intermediate(Some(value));
        value
    }

    /// The key a path segment reads: a property name, or a key type that
    /// names none (`number`, `string`, a template or `symbol`).
    fn owned_index_access_key(&self, segment: &PathSegment) -> OwnedIndexAccessKey {
        match segment {
            PathSegment::Member(key) => OwnedIndexAccessKey::Name(key.clone()),
            PathSegment::Index(IndexKey::String(value)) => {
                OwnedIndexAccessKey::Name(PropertyKey::String(value.clone()))
            }
            PathSegment::Index(IndexKey::Number(value)) => {
                OwnedIndexAccessKey::Name(PropertyKey::Number(*value))
            }
            PathSegment::Index(IndexKey::UniqueSymbol(identity)) => {
                OwnedIndexAccessKey::Name(PropertyKey::UniqueSymbol(identity.clone()))
            }
            PathSegment::Index(IndexKey::Computed(node)) => {
                match self.dispatch.normalized_index_key_node(*node) {
                    IndexKey::String(text) => OwnedIndexAccessKey::Name(PropertyKey::String(text)),
                    IndexKey::Number(number) => {
                        OwnedIndexAccessKey::Name(PropertyKey::Number(number))
                    }
                    IndexKey::UniqueSymbol(identity) => {
                        OwnedIndexAccessKey::Name(PropertyKey::UniqueSymbol(identity))
                    }
                    IndexKey::Computed(resolved) => {
                        match self.graph().node_data(resolved).as_deref() {
                            Some(SemanticNodeData::Literal(
                                crate::semantic_query::LiteralValue::Number(number),
                            )) => OwnedIndexAccessKey::Name(PropertyKey::from_js_number(*number)),
                            _ => OwnedIndexAccessKey::Type(resolved),
                        }
                    }
                }
            }
        }
    }

    /// The read a union or intersection join takes for the segment its arms
    /// were split at, decided the checker's way (`getIndexedAccessType`
    /// over the composite) once every arm reported that it declares no
    /// property for the key ([`ArmHow`]) — an arm that declares one keeps
    /// the arms' reads:
    ///
    /// - every arm string-index-only and a key assignable to `string |
    ///   number`: the composite's `string` index — the arms' `string` index
    ///   types, unioned or intersected (`isStringIndexSignatureOnlyType`);
    /// - a named key over a union some arm of which has an apparent member
    ///   for it and every arm of which has one or an applicable index
    ///   signature: the arms' reads (`createUnionOrIntersectionProperty`);
    /// - a named key over an intersection: the members the arms' apparent
    ///   `Function` / `Object` types declare
    ///   ([`Self::advance_composite_decision`]);
    /// - otherwise the composite's own index signatures: an intersection
    ///   reads every arm's, a union the key types every arm declares, their
    ///   types unioned (`getUnionIndexInfos`).
    ///
    /// `None` for a named key over an intersection: its arms' apparent
    /// members are read next.
    fn composite_hop_head(
        &self,
        composite: SemanticNodeId,
        probes: &[ArmProbe],
        is_union: bool,
        key: IndexAccessKey<'_>,
    ) -> Option<CompositeHop> {
        if probes.iter().any(|probe| probe.how == ArmHow::Undecided) {
            return Some(CompositeHop::Miss);
        }
        if self.key_is_string_or_number_like(key)
            && probes
                .iter()
                .all(|probe| self.is_string_index_only(&probe.view))
        {
            let signatures = self.composite_index_signatures(probes, is_union);
            let string = self.string_key();
            return Some(
                match self.index_signature_read(
                    composite,
                    &signatures,
                    IndexAccessKey::Type(string),
                    true,
                ) {
                    Some(value) => CompositeHop::Value(value),
                    None => CompositeHop::Miss,
                },
            );
        }
        if let IndexAccessKey::Name(_) = key {
            if !is_union {
                return None;
            }
            if probes.iter().any(|probe| probe.how == ArmHow::Apparent)
                && probes.iter().all(|probe| probe.how != ArmHow::Nothing)
            {
                return Some(CompositeHop::Arms);
            }
        }
        Some(self.composite_hop_tail(composite, probes, is_union, key))
    }

    /// The composite's own index signatures' read of the key: the last
    /// rule of [`Self::composite_hop_head`].
    fn composite_hop_tail(
        &self,
        composite: SemanticNodeId,
        probes: &[ArmProbe],
        is_union: bool,
        key: IndexAccessKey<'_>,
    ) -> CompositeHop {
        let signatures = self.composite_index_signatures(probes, is_union);
        match self.index_signature_read(composite, &signatures, key, true) {
            Some(value) => CompositeHop::Value(value),
            None => CompositeHop::Miss,
        }
    }

    /// Carry an intersection join's apparent-member reads on from the arm
    /// `decision.at`: each arm's apparent `Function` member, else the global
    /// `Object`'s, read in the subject's project as the join's own
    /// dependency ([`WrapperUse::CompositeObject`]). The decided read once
    /// every arm answered, with the decision handed back; or the read's
    /// next dependency, the decision retained in it.
    #[allow(clippy::type_complexity)]
    fn advance_composite_decision(
        &mut self,
        mut decision: CompositeDecision,
    ) -> Result<(CompositeDecision, CompositeHop), Box<(WalkNeed, WrapperHop)>> {
        let IndexAccessKey::Name(name) = decision.key.borrowed() else {
            unreachable!("an intersection reads apparent members of a named key")
        };
        let name = name.clone();
        while decision.at < decision.probes.len() {
            let (node, apparent) = {
                let probe = &decision.probes[decision.at];
                (
                    probe.node,
                    self.apparent_function_member(probe.node, &probe.view, &name),
                )
            };
            let apparent = match apparent {
                Some(apparent) => apparent,
                None => match self.begin_wrapper_read(
                    "Object",
                    Vec::new(),
                    false,
                    WrapperUse::CompositeObject(Box::new(decision)),
                )? {
                    (WrapperUse::CompositeObject(retained), object) => {
                        decision = *retained;
                        self.object_member_of(node, &name, object)
                    }
                    _ => unreachable!("the read hands its decision back"),
                },
            };
            match self.note_composite_apparent(&mut decision, apparent) {
                Some(hop) => return Ok((decision, hop)),
                None => decision.at += 1,
            }
        }
        let hop = if decision.found.is_empty() {
            self.composite_hop_tail(
                decision.join.node,
                &decision.probes,
                decision.is_union,
                decision.key.borrowed(),
            )
        } else {
            CompositeHop::Apparent(std::mem::take(&mut decision.found))
        };
        Ok((decision, hop))
    }

    /// Record the arm `decision.at`'s apparent member: the surface that
    /// declares it, once. An arm whose apparent surface did not settle
    /// decides the join a miss.
    fn note_composite_apparent(
        &self,
        decision: &mut CompositeDecision,
        apparent: ApparentMember,
    ) -> Option<CompositeHop> {
        match apparent {
            ApparentMember::Found(surface) => {
                if !decision.found.contains(&surface) {
                    decision.found.push(surface);
                }
                None
            }
            ApparentMember::Undecided => Some(CompositeHop::Miss),
            ApparentMember::Absent => None,
        }
    }

    /// Report, for the arm of a composite split this step reads as, the
    /// surface it settled on and how it read the split's segment ([`ArmHow`]).
    /// The first report stands.
    fn note_arm(
        &mut self,
        arm_read: Option<ArmRead>,
        index: usize,
        view: &crate::semantic_query::SurfaceView,
        node: SemanticNodeId,
        how: ArmHow,
    ) {
        let Some(ArmRead {
            at,
            probe: Some((slot, arm)),
            ..
        }) = arm_read
        else {
            return;
        };
        if at != index {
            return;
        }
        let Some(entry) = self
            .arm_probes
            .get_mut(slot)
            .and_then(|probes| probes.get_mut(arm))
        else {
            return;
        };
        if entry.is_none() {
            *entry = Some(ArmReport::Settled(ArmProbe {
                view: view.clone(),
                node,
                how,
            }));
        }
    }

    /// Decide a union's or an intersection's join from its arms' reports
    /// ([`Self::composite_hop_head`]). `Ok(false)` when the arms' results
    /// stand — the arms read the segment as the checker does, or an arm
    /// reported no surface (one that reads its own property, or settles on
    /// no single surface); `Ok(true)` when the composite's own read
    /// replaced them; or the dependency an intersection's apparent-member
    /// read stands at, the decision retained in it.
    fn decide_composite_join(
        &mut self,
        join: CompositeJoin,
        arm_count: usize,
        is_union: bool,
        frames: &mut Vec<WalkFrame>,
        results: &mut Vec<SemanticNodeId>,
    ) -> Result<bool, Box<HopRead>> {
        let Some(reports) = self.arm_probes.get_mut(join.slot).map(std::mem::take) else {
            return Ok(false);
        };
        let replaced_from = results.len().saturating_sub(arm_count);
        // An arm that is itself a union or an intersection: read the
        // composite the checker constructs over it — a union flattened, an
        // intersection distributed over a union arm.
        if reports
            .iter()
            .any(|report| matches!(report, Some(ArmReport::Composite(_))))
        {
            let arms: Vec<SemanticNodeId> = join
                .arms
                .iter()
                .zip(reports.iter())
                .map(|(arm, report)| match report {
                    Some(ArmReport::Composite(composite)) => *composite,
                    _ => *arm,
                })
                .collect();
            let rebuilt = if is_union {
                self.dispatch
                    .intern_normalized_union_or_intersection(&arms, true)
            } else {
                self.dispatch
                    .distributed_intersection(&arms)
                    .unwrap_or_else(|| {
                        self.dispatch
                            .intern_normalized_union_or_intersection(&arms, false)
                    })
            };
            if rebuilt == join.node {
                return Ok(false);
            }
            results.truncate(replaced_from);
            // The rebuilt composite is read afresh, its arms with it: not a
            // re-entry of the arms the first reading visited.
            self.visited_nodes.remove(&rebuilt);
            for arm in join.arms.iter() {
                self.visited_nodes.remove(arm);
            }
            let rebuilt_arms: Vec<SemanticNodeId> = match self.graph().node_data(rebuilt).as_deref()
            {
                Some(SemanticNodeData::Union(members)) => members.iter().copied().collect(),
                Some(SemanticNodeData::Intersection(members)) => members.iter().copied().collect(),
                _ => Vec::new(),
            };
            for arm in rebuilt_arms {
                self.visited_nodes.remove(&arm);
            }
            frames.push(WalkFrame::Step {
                node: rebuilt,
                path: join.path,
                index: join.index,
                arm_read: None,
            });
            return Ok(true);
        }
        let mut probes: Vec<ArmProbe> = Vec::with_capacity(reports.len());
        for report in reports {
            match report {
                Some(ArmReport::Settled(probe)) => probes.push(probe),
                _ => return Ok(false),
            }
        }
        let key = self.owned_index_access_key(&join.path[join.index]);
        let hop = match self.composite_hop_head(join.node, &probes, is_union, key.borrowed()) {
            Some(hop) => hop,
            None => {
                let decision = CompositeDecision {
                    join,
                    arm_count,
                    is_union,
                    probes,
                    key,
                    at: 0,
                    found: Vec::new(),
                };
                return match self.advance_composite_decision(decision) {
                    Ok((decision, hop)) => Ok(self.apply_composite_hop(
                        decision.join,
                        arm_count,
                        hop,
                        frames,
                        results,
                    )),
                    Err(pending) => Err(Box::new(Self::composite_pending(*pending))),
                };
            }
        };
        Ok(self.apply_composite_hop(join, arm_count, hop, frames, results))
    }

    /// The join standing at its apparent-member read's next dependency.
    fn composite_pending((need, hop): (WalkNeed, WrapperHop)) -> HopRead {
        let WrapperUse::CompositeObject(decision) = &hop.use_surface else {
            unreachable!("a composite join's read retains its decision")
        };
        let (current, path, index) = (
            decision.join.node,
            decision.join.path.clone(),
            decision.join.index,
        );
        Self::wrapper_pending(current, path, index, None, (need, hop))
    }

    /// A composite join standing at an arm's global `Object` read, resumed
    /// with the read's answer: the decision goes on from that arm, and the
    /// join completes as it would have where it stood.
    fn resume_composite_decision(
        &mut self,
        mut decision: CompositeDecision,
        object: super::apparent_type::GlobalWrapper,
        frames: &mut Vec<WalkFrame>,
        results: &mut Vec<SemanticNodeId>,
    ) -> Option<HopRead> {
        let IndexAccessKey::Name(name) = decision.key.borrowed() else {
            unreachable!("an intersection reads apparent members of a named key")
        };
        let name = name.clone();
        let apparent = self.object_member_of(decision.probes[decision.at].node, &name, object);
        let decided = match self.note_composite_apparent(&mut decision, apparent) {
            Some(hop) => Ok((decision, hop)),
            None => {
                decision.at += 1;
                self.advance_composite_decision(decision)
            }
        };
        let (decision, hop) = match decided {
            Ok(decided) => decided,
            Err(pending) => return Some(Self::composite_pending(*pending)),
        };
        let (arm_count, is_union) = (decision.arm_count, decision.is_union);
        if !self.apply_composite_hop(decision.join, arm_count, hop, frames, results) {
            if is_union {
                self.join_union(arm_count, results);
            } else {
                self.join_intersection(arm_count, results);
            }
        }
        None
    }

    /// Carry a composite join out as `hop` decided it: `false` when the
    /// arms' results stand, `true` when the composite's own read replaced
    /// them.
    fn apply_composite_hop(
        &mut self,
        join: CompositeJoin,
        arm_count: usize,
        hop: CompositeHop,
        frames: &mut Vec<WalkFrame>,
        results: &mut Vec<SemanticNodeId>,
    ) -> bool {
        let replaced_from = results.len().saturating_sub(arm_count);
        let segment = &join.path[join.index];
        match hop {
            CompositeHop::Arms => return false,
            CompositeHop::Value(value) => {
                results.truncate(replaced_from);
                let value = self.step_through_index_signature(join.node, value, segment);
                // A fresh step over the composite's own read: not a
                // re-entry of a node an arm visited.
                self.visited_nodes.remove(&value);
                frames.push(WalkFrame::Step {
                    node: value,
                    path: join.path,
                    index: join.index + 1,
                    arm_read: None,
                });
            }
            CompositeHop::Apparent(surfaces) => {
                results.truncate(replaced_from);
                frames.push(WalkFrame::JoinIntersection {
                    arm_count: surfaces.len(),
                    composite: None,
                });
                for surface in surfaces {
                    self.visited_nodes.remove(&surface);
                    frames.push(WalkFrame::Step {
                        node: surface,
                        path: join.path.clone(),
                        index: join.index,
                        arm_read: Some(ArmRead {
                            at: join.index,
                            mode: ArmMode::Own,
                            probe: None,
                        }),
                    });
                }
            }
            CompositeHop::Miss => {
                results.truncate(replaced_from);
                results.push(self.opaque_miss());
            }
        }
        true
    }

    /// Report, for the arm of a composite split this step reads as, that it
    /// is itself the union or intersection `composite`.
    fn note_composite_arm(
        &mut self,
        arm_read: Option<ArmRead>,
        index: usize,
        composite: SemanticNodeId,
    ) {
        let Some(ArmRead {
            at,
            probe: Some((slot, arm)),
            ..
        }) = arm_read
        else {
            return;
        };
        if at != index {
            return;
        }
        if let Some(entry) = self
            .arm_probes
            .get_mut(slot)
            .and_then(|reports| reports.get_mut(arm))
        {
            if entry.is_none() {
                *entry = Some(ArmReport::Composite(composite));
            }
        }
    }

    /// Whether the arm of a composite split this step reads as reports to
    /// its composite at `index`.
    fn reports_at(arm_read: Option<ArmRead>, index: usize) -> Option<ArmRead> {
        arm_read.filter(|read| read.at == index && read.probe.is_some())
    }

    /// Open a probe slot for a composite split of `arm_count` arms.
    fn open_arm_probes(&mut self, arm_count: usize) -> usize {
        self.arm_probes.push((0..arm_count).map(|_| None).collect());
        self.arm_probes.len() - 1
    }

    /// A union's or an intersection's index signatures over its arms'
    /// surfaces: every arm's for an intersection (the read intersects the
    /// ones of a key type), and for a union one per key type every arm
    /// declares, typed as the union of the arms' types
    /// (`getUnionIndexInfos`).
    fn composite_index_signatures(
        &self,
        probes: &[ArmProbe],
        is_union: bool,
    ) -> Vec<crate::semantic_query::IndexSignature> {
        if !is_union {
            return probes
                .iter()
                .flat_map(|probe| {
                    probe
                        .view
                        .index_signatures
                        .iter()
                        .map(crate::semantic_query::IndexSignature::clone)
                })
                .collect();
        }
        let Some((first, rest)) = probes.split_first() else {
            return Vec::new();
        };
        let arm_value = |view: &crate::semantic_query::SurfaceView, key_type: SemanticNodeId| {
            view.index_signatures
                .iter()
                .find(|signature| self.index_key_types(signature.key_type).contains(&key_type))
                .map(crate::semantic_query::IndexSignature::clone)
        };
        let mut signatures = Vec::new();
        for signature in first.view.index_signatures.iter() {
            for key_type in self.index_key_types(signature.key_type) {
                let mut values = vec![self.index_read(
                    signature.value_type,
                    false,
                    signature.declaration_origin.as_deref(),
                )];
                let mut readonly = signature.readonly;
                let mut every_arm = true;
                for probe in rest {
                    match arm_value(&probe.view, key_type) {
                        Some(other) => {
                            values.push(self.index_read(
                                other.value_type,
                                false,
                                other.declaration_origin.as_deref(),
                            ));
                            readonly |= other.readonly;
                        }
                        None => {
                            every_arm = false;
                            break;
                        }
                    }
                }
                if every_arm {
                    signatures.push(crate::semantic_query::IndexSignature {
                        key_type,
                        value_type: self
                            .dispatch
                            .intern_normalized_union_or_intersection(&values, true),
                        readonly,
                        key_name: None,
                        spans: verter_type_expr::IndexSignatureSpans::default(),
                        declaration_origin: None,
                    });
                }
            }
        }
        signatures
    }

    /// Dispatch a nested subquery and FOLD its A2 partiality flag into the
    /// walker's accumulated `result_is_partial` before returning the bare
    /// [`QueryResult`].
    ///
    /// Every intermediate-hop re-dispatch in the path walker that swallows
    /// a non-`Value` result into an `opaque_miss()` fallback must route
    /// through here so a genuinely-incomplete nested subquery (budget /
    /// recursion / walker-fatal) taints the walked surface — otherwise the
    /// partial would surface as a complete-looking `Value` past the
    /// component-meta / shape / materialize warm gates. A benign
    /// non-cacheable nested read is COMPLETE; its `cache_suppress` does NOT
    /// taint partiality and is intentionally NOT folded here.
    fn execute_read_folding_partial(
        &mut self,
        key: SemanticQueryKey,
    ) -> QueryResult<SemanticNodeId> {
        let read = self.dispatch.execute_read(key);
        self.fold_read(read)
    }

    /// Fold a nested read's partiality and positional guarantee into the
    /// walk, as [`Self::execute_read_folding_partial`] does, and take its
    /// value: the read made in place or delivered to a hop that named it.
    fn fold_read(
        &mut self,
        read: crate::semantic_query::CacheRead<QueryResult<SemanticNodeId>>,
    ) -> QueryResult<SemanticNodeId> {
        if read.result_is_partial() {
            match (&read.value, read.fact_status.interpretation()) {
                (
                    QueryResult::Value(node),
                    Some(super::projection_fact::ProjectionInterpretation::Positional),
                ) => {
                    self.completeness = self.completeness.merge(
                        crate::semantic_query::ResultCompleteness::Partial(
                            read.partial_reason_classes(),
                        ),
                    );
                    self.positional_child_terminal = Some(*node);
                }
                _ => self.mark_partial_with(read.partial_reason_classes()),
            }
        }
        if matches!(
            read.fact_status,
            crate::semantic_query::FactStatus::Unavailable(_)
        ) {
            self.positional_children_supported = false;
        }
        read.value
    }

    /// Carry a hop standing at a deferred access on from its object's
    /// evaluation `step`: the read the evaluation names next, the evaluation
    /// retained in the hop ([`HopSite::DeferredOperand`]); or, once it
    /// completed, the hop's indexed read of `index` off the evaluated
    /// object.
    #[allow(clippy::too_many_arguments)]
    fn deferred_operand_hop(
        &mut self,
        step: super::evaluate::DeferredStep,
        current: SemanticNodeId,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        arm_read: Option<ArmRead>,
        origin: crate::semantic_query::IndexedAccessOrigin,
        ix: crate::semantic_query::IndexKey,
        results: &mut Vec<SemanticNodeId>,
    ) -> Option<HopRead> {
        let outcome = match step {
            super::evaluate::DeferredStep::Read(key, evaluation) => {
                return Some(HopRead {
                    key: WalkNeed::Query(key),
                    resume: HopResume {
                        current,
                        path: path.clone(),
                        index,
                        arm_read,
                        site: HopSite::DeferredOperand {
                            evaluation,
                            index: ix,
                            origin,
                        },
                    },
                });
            }
            super::evaluate::DeferredStep::Done(outcome) => outcome,
        };
        let object = match self.adopt_deferred_operand(outcome) {
            QueryResult::Value(node) => node,
            _ => {
                results.push(self.opaque_miss());
                return None;
            }
        };
        Some(HopRead {
            key: WalkNeed::Query(SemanticQueryKey::IndexedAccess {
                base: object,
                index: ix.clone(),
                mode: ProjectionMode::Navigate,
            }),
            resume: HopResume {
                current,
                path: path.clone(),
                index,
                arm_read,
                site: HopSite::IndexedAccess {
                    origin,
                    object,
                    index: ix,
                },
            },
        })
    }

    /// Adopt an operand evaluated by the shared heap worklist with the
    /// same partiality and positional guarantees as a nested query read.
    fn adopt_deferred_operand(
        &mut self,
        outcome: super::evaluate::EvaluateDeferredOutcome,
    ) -> QueryResult<SemanticNodeId> {
        let output = outcome.into_query_build_output(self.dispatch);
        self.cache_suppress |= output.cache_suppress;
        if output.completeness.is_partial() {
            match (&output.result, output.approximation) {
                (
                    QueryResult::Value(node),
                    Some(super::projection_fact::ProjectionInterpretation::Positional),
                ) => {
                    self.completeness = self.completeness.merge(output.completeness);
                    self.positional_child_terminal = Some(*node);
                }
                _ => self.mark_partial_with(output.completeness.reasons()),
            }
        }
        if matches!(output.result, QueryResult::Error(_)) {
            self.positional_children_supported = false;
        }
        output.result
    }

    fn resolve_carrier_subject(
        &mut self,
        node: SemanticNodeId,
        context: crate::semantic_query::ProjectionReductionContext,
    ) -> SemanticNodeId {
        let resolved = self.dispatch.resolve_carrier_subject_fact(node, context);
        self.adopt_carrier_resolution(resolved)
    }

    /// Fold a carrier resolution's status into the walk and take its
    /// subject.
    fn adopt_carrier_resolution(
        &mut self,
        resolved: super::carrier::CarrierResolution,
    ) -> SemanticNodeId {
        if !resolved.status.is_complete() {
            if resolved.status.interpretation()
                == Some(super::projection_fact::ProjectionInterpretation::Positional)
            {
                self.completeness = self.completeness.merge(resolved.status.completeness());
                self.positional_child_terminal = Some(resolved.node);
            } else {
                self.mark_partial_with(resolved.status.completeness().reasons());
            }
        }
        resolved.node
    }

    /// Forward an adopted child's guarantee only when the completed walk
    /// returns that child's actual value and adopted no unsupported partial.
    pub(super) fn completed_child_interpretation(
        &self,
        terminal: SemanticNodeId,
    ) -> Option<super::projection_fact::ProjectionInterpretation> {
        (self.positional_children_supported
            && self.positional_child_terminal == Some(terminal)
            && self.surface_failure.is_none()
            && !self.open_spread_partial)
            .then_some(super::projection_fact::ProjectionInterpretation::Positional)
    }

    /// Classify a pending path segment as a numeric tuple/array demand:
    /// a concrete integer position (`T[0]`, `T['1']`, `T[index-node
    /// normalising to an integer literal]`), a negative integer key
    /// (`T[-1]`) or the broad `number` key (`T[number]`). Returns
    /// `None` for every non-numeric segment — member names, string keys,
    /// fractional positions, and symbolic index nodes that do not settle to
    /// a numeric domain.
    fn classify_numeric_index_segment(&self, segment: &PathSegment) -> Option<NumericIndexDemand> {
        let key = match segment {
            PathSegment::Index(IndexKey::Number(n)) => IndexKey::Number(*n),
            PathSegment::Index(IndexKey::String(s)) => IndexKey::String(s.clone()),
            PathSegment::Index(IndexKey::UniqueSymbol(identity)) => {
                IndexKey::UniqueSymbol(identity.clone())
            }
            PathSegment::Index(IndexKey::Computed(node)) => {
                self.dispatch.normalized_index_key_node(*node)
            }
            PathSegment::Member(_) => return None,
        };
        match key {
            // The sign alone decides a negative key; a position wider than
            // the target's `usize` is past every element a tuple can hold.
            IndexKey::Number(n) => Some(match n.get() {
                key if key < 0 => NumericIndexDemand::Negative,
                key => NumericIndexDemand::Position(usize::try_from(key).unwrap_or(usize::MAX)),
            }),
            // TS coerces only CANONICAL numeric string keys
            // (`String(Number(s)) === s`): `T["0"]` projects position 0,
            // but `T["01"]` / `T["+1"]` / `T["1.0"]` are NOT numeric keys.
            // `parse::<usize>()` alone accepts "+1" and leading zeros, so
            // gate on the canonical digit shape first.
            IndexKey::String(s) => {
                if !is_canonical_index_digits(&s) {
                    return None;
                }
                s.parse::<usize>().ok().map(NumericIndexDemand::Position)
            }
            IndexKey::UniqueSymbol(_) => None,
            IndexKey::Computed(resolved) => match self.graph().node_data(resolved).as_deref() {
                Some(SemanticNodeData::Primitive(crate::semantic_query::PrimitiveKind::Number)) => {
                    Some(NumericIndexDemand::BroadNumber)
                }
                _ => None,
            },
        }
    }

    /// The type an indexed access reads off a property whose declared type
    /// is `value`, declared in `declaring_file`
    /// ([`ProjectSemanticDispatch::optional_member_read`]).
    fn index_read(
        &self,
        value: SemanticNodeId,
        optional: bool,
        declaring_file: Option<&str>,
    ) -> SemanticNodeId {
        self.dispatch
            .optional_member_read(value, optional, declaring_file)
    }

    /// The shared known-member read for a single projection and a finite
    /// batch. A batch supplies one index over the surface; visibility,
    /// accessor, overload and optional-property rules are identical.
    fn known_member_read(
        &self,
        object: SemanticNodeId,
        surface: &SurfaceView,
        key: &crate::semantic_query::PropertyKey,
        index: Option<&crate::semantic_query::SurfaceKeyIndex<'_>>,
        index_read: bool,
    ) -> Option<SemanticNodeId> {
        let cached_index = (index.is_none()
            && surface.positive_members().len()
                > crate::semantic_query_memo::member_index::MEMBER_ORDINAL_INDEX_LINEAR_SCAN_MAX)
            .then(|| {
                surface.key_index_from_ordinals(self.graph().member_ordinal_index(object, surface))
            });
        let index = index.or(cached_index.as_ref());
        let overloads = match index {
            Some(index) => index.project_known_key_overload_group(key),
            None => surface.project_known_key_overload_group(key),
        };
        if let Some(signatures) = overloads {
            return Some(self.graph().intern_node(SemanticNodeData::Object(
                crate::semantic_query::surface_view! {
                    members: Arc::from([]),
                    call_signatures: Arc::from(signatures.into_boxed_slice()),
                    construct_signatures: Arc::from([]),
                    index_signatures: Arc::from([]),
                    keyspace: None,
                    has_index_signature: false,
                },
            )));
        }
        let accessor = match index {
            Some(index) => index.project_known_key_accessor(key),
            None => surface.project_known_key_accessor(key),
        };
        if let Some(accessor) = accessor {
            return accessor.read_value(self.graph().store(), |signature| {
                self.dispatch.materialize_returned_callable(signature)
            });
        }
        let member = match index {
            Some(index) => index.project_known_key(key),
            None => surface.project_known_key(key),
        };
        match member {
            crate::semantic_query::SurfaceKeyProjection::Exact(member)
                if member.visibility.is_public() =>
            {
                let object_scope = self
                    .graph()
                    .node_scope(object)
                    .and_then(|scope| scope.canonical_file());
                Some(if index_read {
                    self.index_read(
                        member.value,
                        member.optional,
                        member
                            .declaration_origin
                            .as_deref()
                            .or(object_scope.as_deref()),
                    )
                } else {
                    member.value
                })
            }
            _ => None,
        }
    }

    /// A mapped member read at one key under the mapping's optionality
    /// modifier. `source_optional` reads the source member's authored
    /// optionality at that key (`None` when no single member answers); a
    /// batch answers it from one index over the source surface.
    fn mapped_index_read(
        &self,
        mapper: &crate::semantic_query::MapperKey,
        value: SemanticNodeId,
        source: SemanticNodeId,
        source_optional: impl Fn() -> Option<bool>,
    ) -> SemanticNodeId {
        let (value, optional) = match mapper.optionality {
            crate::semantic_query::OptionalityMod::Add => (value, true),
            crate::semantic_query::OptionalityMod::Keep => (value, source_optional() == Some(true)),
            crate::semantic_query::OptionalityMod::Remove => (
                self.dispatch.mapped_member_optionality_with(
                    mapper,
                    value,
                    source,
                    source_optional,
                ),
                false,
            ),
        };
        let source_file = self
            .graph()
            .node_scope(source)
            .and_then(|scope| scope.canonical_file());
        self.index_read(
            value,
            optional,
            source_file.as_deref().or(self.origin_file.as_deref()),
        )
    }

    /// Project a finite key set from an already reduced object in one pass.
    /// Unknown keys retain the ordinary walker path (including index signatures).
    pub(super) fn finite_mapped_index_values(
        &mut self,
        object: SemanticNodeId,
        source: SemanticNodeId,
        mapper: &crate::semantic_query::MapperKey,
        keys: &[IndexKey],
        index_node: SemanticNodeId,
    ) -> FiniteMappedIndexValues {
        if matches!(mapper.kind, crate::semantic_query::MapperKind::Identity)
            || !keys.iter().all(|key| matches!(key, IndexKey::String(_)))
        {
            return FiniteMappedIndexValues::NotApplicable;
        }
        // A homomorphic primitive/array/tuple is mapped by its container owner.
        if mapper.over_type_variable {
            let subject = match self.dispatch.normalize_node_for_structural_fact_demand(
                source,
                self.context
                    .into_structural_transit_with_mode(ProjectionMode::Navigate),
            ) {
                super::evaluate::StructuralFactDemandOutcome::Complete(node) => node,
                super::evaluate::StructuralFactDemandOutcome::Recovered { reasons, .. }
                | super::evaluate::StructuralFactDemandOutcome::Partial(reasons) => {
                    return self.stop_finite_mapped_batch(object, index_node, reasons)
                }
            };
            if !matches!(
                self.graph().node_data(subject).as_deref(),
                Some(SemanticNodeData::Object(_))
            ) {
                return FiniteMappedIndexValues::NotApplicable;
            }
        }
        // Prove membership once for the whole finite batch. A dictionary or
        // open domain retains the ordinary per-key walker.
        let domain_read = self
            .dispatch
            .observe_read(|| self.dispatch.key_space_domain(mapper.key_space));
        let completion = domain_read.result_completeness();
        let domain = match domain_read.adopt(self.dispatch) {
            Ok(domain) if !completion.is_partial() => domain,
            _ => return self.stop_finite_mapped_batch(object, index_node, completion.reasons()),
        };
        let Some(domain) = domain else {
            return FiniteMappedIndexValues::NotApplicable;
        };
        if !domain.is_finite() {
            return FiniteMappedIndexValues::NotApplicable;
        }
        if !keys.iter().all(|key| match key {
            IndexKey::String(name) => {
                domain.membership(&PropertyKey::String(name.clone())) == Some(true)
            }
            _ => false,
        }) {
            return FiniteMappedIndexValues::NotApplicable;
        }
        if mapper.name_remap.is_some() {
            // A same-name filter has a unique preimage for every surviving
            // string key. Classify its domain once for this batch rather than
            // rediscovering every output key's preimage separately. Renames,
            // collisions, numeric binders and undecidable remaps keep the
            // ordinary path. This probe never forces the mapped VALUE body.
            let remap_context = self.context_from_template(
                crate::semantic_query::ProjectionReductionContext::published(self.mode()),
            );
            let filter = self.dispatch.observe_read(|| {
                if super::raise::mapped_type_key_domain_is_open_or_unknown(
                    self.dispatch,
                    source,
                    mapper,
                ) {
                    return None;
                }
                let mut kept = rustc_hash::FxHashSet::default();
                for key in domain.literal_keys() {
                    let (
                        PropertyKey::String(name),
                        Some(crate::semantic_query::LiteralValue::String(literal)),
                    ) = (&key.key, &key.literal)
                    else {
                        return None;
                    };
                    if name.as_ref() != literal.as_str()
                        || self.dispatch.cancellation.is_cancelled()
                    {
                        return None;
                    }
                    use super::build::MappedKeyRemapOutcome;
                    match self.dispatch.mapped_member_name_remap_outcome(
                        mapper,
                        key,
                        remap_context,
                    ) {
                        MappedKeyRemapOutcome::Drop => continue,
                        MappedKeyRemapOutcome::Keep(produced) if produced == key.key => {}
                        MappedKeyRemapOutcome::Keys(produced)
                            if matches!(produced.as_slice(), [produced] if produced == &key.key) => {}
                        _ => return None,
                    }
                    kept.insert(name.clone());
                }
                Some(kept)
            });
            if filter.value().is_none() {
                let _ = filter.discard();
                return FiniteMappedIndexValues::NotApplicable;
            }
            let completion = filter.result_completeness();
            let kept = match filter.adopt(self.dispatch) {
                Ok(Some(kept)) if !completion.is_partial() => kept,
                _ => {
                    return self.stop_finite_mapped_batch(object, index_node, completion.reasons())
                }
            };
            if !keys
                .iter()
                .all(|key| matches!(key, IndexKey::String(name) if kept.contains(name)))
            {
                return FiniteMappedIndexValues::NotApplicable;
            }
        }
        self.original_path_non_empty = true;
        self.origin_file = self
            .graph()
            .node_scope(object)
            .and_then(|scope| scope.canonical_file());
        // Every key reads the source's authored modifier; one index over the
        // source surface keeps the whole batch linear in its key count.
        let source_read = self
            .dispatch
            .observe_read(|| self.dispatch.mapped_source_object(source));
        let completion = source_read.result_completeness();
        let source_object = match source_read.adopt(self.dispatch) {
            Ok(source) if !completion.is_partial() => source,
            _ => return self.stop_finite_mapped_batch(object, index_node, completion.reasons()),
        };
        let source_data = source_object.and_then(|source| self.graph().node_data(source));
        let source_index = match source_data.as_deref() {
            Some(SemanticNodeData::Object(surface)) => Some(
                surface.key_index_from_ordinals(
                    self.graph()
                        .member_ordinal_index(source_object.expect("object view"), surface),
                ),
            ),
            _ => None,
        };
        let source_reads = if source_index.is_some() {
            match self.dispatch.mapped_index_source_reads(
                mapper,
                source,
                source_object.expect("source view"),
            ) {
                Ok(reads) => reads,
                Err(reasons) => return self.stop_finite_mapped_batch(object, index_node, reasons),
            }
        } else {
            Vec::new()
        };
        let mut values = Vec::with_capacity(keys.len());
        for key in keys {
            if let Err(reasons) = self.dispatch.charge_connected_work() {
                return self.stop_finite_mapped_batch(object, index_node, reasons);
            }
            let IndexKey::String(name) = key else {
                unreachable!("finite string keys checked above")
            };
            let property = PropertyKey::String(verter_type_expr::OwnedStr::from(name));
            let source_optional = || match source_index.as_ref()?.project_known_key(&property) {
                crate::semantic_query::SurfaceKeyProjection::Exact(member) => Some(member.optional),
                crate::semantic_query::SurfaceKeyProjection::AbsentProven => None,
            };
            let argument = self.graph().intern_node(SemanticNodeData::Literal(
                crate::semantic_query::LiteralValue::String(name.to_string()),
            ));
            let mut selected_mapper = mapper.clone();
            // An accessor read infers its getter's return. That demand
            // belongs only to a branch that selects the read, so the
            // ordinary evaluator reads accessors lazily.
            let accessor_read = source_index
                .as_ref()
                .is_some_and(|index| index.project_known_key_accessor(&property).is_some());
            if !source_reads.is_empty() && !accessor_read {
                let (Some(SemanticNodeData::Object(surface)), Some(index), Some(source_object)) =
                    (source_data.as_deref(), source_index.as_ref(), source_object)
                else {
                    unreachable!("prepared source reads retain their indexed view")
                };
                let Some(read_value) =
                    self.known_member_read(source_object, surface, &property, Some(index), true)
                else {
                    let miss = QueryBuildOutput::from((
                        QueryResult::Error(QueryError::Miss),
                        self.fence.clone(),
                    ));
                    return self.stop_finite_mapped_with(miss, object, index_node);
                };
                // A prepared read carries the same polymorphic receiver as
                // the ordinary single-member projection.
                let read_value = if self.dispatch.is_this_receiver(source) {
                    self.dispatch.bind_callee_receiver(read_value, source)
                } else {
                    read_value
                };
                crate::semantic_query_memo::record_origin_edge!(
                    self.graph(),
                    read_value,
                    OriginEdgeKind::ProjectIndex,
                    Arc::from([source, source_object, argument]),
                    OriginMeta::Index(key.clone()),
                    self.fence.clone(),
                );
                for &read in &source_reads {
                    selected_mapper.value_expr = self.dispatch.substitute_semantic_type_param(
                        selected_mapper.value_expr,
                        read,
                        read_value,
                    );
                }
            }
            let value = self.dispatch.materialize_mapped_index_value_outcome(
                &selected_mapper,
                argument,
                // Selected values use the same publication context as
                // ordinary single-key projection, including its structural
                // provenance and authored merge role.
                self.context_from_template(
                    crate::semantic_query::ProjectionReductionContext::published(self.mode()),
                ),
            );
            let output = value.into_query_build_output(self.dispatch);
            if output.completeness.is_partial() {
                self.cache_suppress |= output.cache_suppress;
                return self.stop_finite_mapped_batch(
                    object,
                    index_node,
                    output.completeness.reasons(),
                );
            }
            self.cache_suppress |= output.cache_suppress;
            let value = match output.result {
                QueryResult::Value(value) => value,
                _ => return self.stop_finite_mapped_with(output, object, index_node),
            };
            let value = self.mapped_index_read(mapper, value, source, source_optional);
            crate::semantic_query_memo::record_origin_edge!(
                self.graph(),
                value,
                OriginEdgeKind::ProjectIndex,
                Arc::from([object, source, mapper.key_space]),
                OriginMeta::Index(key.clone()),
                self.fence.clone(),
            );
            self.visited_aliases.clear();
            self.visited_nodes.clear();
            let value = self.finish_path_terminal(value);
            if self.completeness.is_partial() {
                return self.stop_finite_mapped_batch(
                    object,
                    index_node,
                    self.completeness.reasons(),
                );
            }
            if matches!(
                self.graph().node_data(value).as_deref(),
                Some(SemanticNodeData::Opaque(QueryError::Miss))
            ) {
                let miss = QueryBuildOutput::from((
                    QueryResult::Error(QueryError::Miss),
                    self.fence.clone(),
                ));
                return self.stop_finite_mapped_with(miss, object, index_node);
            }
            values.push(value);
        }
        FiniteMappedIndexValues::Complete(values)
    }

    /// A batch that stops on a direct result keeps the state earlier keys
    /// collected: completeness, cache suppression, diagnostics and roots.
    fn stop_finite_mapped_with(
        &mut self,
        output: QueryBuildOutput,
        object: SemanticNodeId,
        index: SemanticNodeId,
    ) -> FiniteMappedIndexValues {
        let mut output = output.with_observed_self_roots(
            self.dispatch
                .observed_self_roots_from_nodes([object, index]),
        );
        output.merge_completeness(self.completeness);
        output.cache_suppress |= self.cache_suppress;
        output
            .walker_diagnostics
            .append(&mut self.walker_diagnostics);
        FiniteMappedIndexValues::Stopped(Box::new(output))
    }

    fn stop_finite_mapped_batch(
        &mut self,
        object: SemanticNodeId,
        index: SemanticNodeId,
        reasons: crate::semantic_query::PartialReasonSet,
    ) -> FiniteMappedIndexValues {
        let reasons = if reasons.is_empty() {
            crate::semantic_query::PartialReasonSet::PROPAGATED
        } else {
            reasons
        };
        self.mark_partial_with(reasons);
        let carrier = self.graph().intern_preserving_scope(
            object,
            SemanticNodeData::IndexedAccess {
                object,
                index: IndexKey::Computed(index),
                origin: crate::semantic_query::IndexedAccessOrigin::Composed,
            },
        );
        let mut output = QueryBuildOutput::from((QueryResult::Value(carrier), self.fence.clone()))
            .with_observed_self_roots(
                self.dispatch
                    .observed_self_roots_from_nodes([object, index]),
            );
        output.merge_completeness(self.completeness);
        output.cache_suppress = true;
        output.walker_diagnostics = std::mem::take(&mut self.walker_diagnostics);
        FiniteMappedIndexValues::Stopped(Box::new(output))
    }

    /// Project a finite key set from an already reduced object in one pass.
    /// Unknown keys retain the ordinary walker path (including index signatures).
    pub(super) fn finite_object_index_values(
        &mut self,
        subject: SemanticNodeId,
        object: SemanticNodeId,
        surface: &SurfaceView,
        keys: &[IndexKey],
    ) -> Option<Vec<SemanticNodeId>> {
        self.original_path_non_empty = true;
        self.origin_file = self
            .graph()
            .node_scope(subject)
            .and_then(|scope| scope.canonical_file());
        let index = surface.key_index();
        let mut values = Vec::with_capacity(keys.len());
        for key in keys {
            if let Err(reasons) = self.dispatch.charge_connected_work() {
                self.mark_partial_with(reasons);
                return None;
            }
            let known = match key {
                IndexKey::String(value) => {
                    crate::semantic_query::PropertyKey::String(value.clone())
                }
                IndexKey::Number(value) => crate::semantic_query::PropertyKey::Number(*value),
                IndexKey::UniqueSymbol(value) => {
                    crate::semantic_query::PropertyKey::UniqueSymbol(value.clone())
                }
                IndexKey::Computed(_) => return None,
            };
            values.push(self.known_member_read(object, surface, &known, Some(&index), true)?);
        }
        for (key, value) in keys.iter().zip(&values) {
            crate::semantic_query_memo::record_origin_edge!(
                self.graph(),
                *value,
                OriginEdgeKind::ProjectIndex,
                Arc::from([object]),
                OriginMeta::Index(key.clone()),
                self.fence.clone(),
            );
        }
        let values: Vec<_> = values
            .into_iter()
            .map(|value| {
                // Each key is an independent path. A declaration expanded
                // for another key is not a recursive edge on this one.
                self.visited_aliases.clear();
                self.visited_nodes.clear();
                self.finish_path_terminal(value)
            })
            .collect();
        if values.iter().any(|value| {
            matches!(
                self.graph().node_data(*value).as_deref(),
                Some(SemanticNodeData::Opaque(QueryError::Miss))
            )
        }) {
            return None;
        }
        Some(values)
    }

    /// The apparent wrapper surface a primitive, an array or a tuple reads
    /// its non-index keys from
    /// ([`ProjectSemanticDispatch::apparent_wrapper_of`]); `None` when the
    /// project declares none or no project settles.
    ///
    /// The read is scoped to the project of the file the walk's subject was
    /// declared in, so the entry's key names that project. A path whose
    /// FIRST step reads a shared subject's wrapper arrives already rewritten
    /// to the demand project's wrapper
    /// (the wrapper stage of its entry's admission, `query_entry`); a
    /// later step under a shared subject, or a read with no demand site at
    /// all, is scoped to the demand, which the key cannot name — that entry
    /// stays out of the shared memo.
    /// The surface a runtime nominal carrier (`Map<K, V>`, `Date`,
    /// `Promise<T>`) reads its members from: the application carrier has no
    /// declaration body in the graph, so a member of it is the member of
    /// the global interface of that name instantiated with the carrier's
    /// arguments (the checker's `Map<K, V>` IS that interface). `None` for
    /// any other node, and when the project's interface does not settle.
    /// The global interface a runtime nominal declaration `node` (`Date`,
    /// `Promise<T>`, …) reads a pending member off: its surface, the read
    /// of it the hop names (`Err(Some(..))`), or none (`Err(None)`).
    #[allow(clippy::type_complexity)]
    fn runtime_nominal_wrapper_read(
        &mut self,
        node: SemanticNodeId,
    ) -> Result<SemanticNodeId, Option<Box<(WalkNeed, WrapperHop)>>> {
        let (nominal, args) = match self.graph().node_data(node).as_deref() {
            Some(SemanticNodeData::InstantiationRef { base, args }) => (
                crate::intrinsic_registry::RuntimeNominal::of_builtin_identity(base),
                args.to_vec(),
            ),
            Some(SemanticNodeData::DeclRef { identity }) => (
                crate::intrinsic_registry::RuntimeNominal::of_builtin_identity(identity),
                Vec::new(),
            ),
            _ => return Err(None),
        };
        let Some(nominal) = nominal else {
            return Err(None);
        };
        match self.begin_wrapper_read(
            nominal.global_name(),
            args,
            true,
            WrapperUse::RuntimeNominal,
        ) {
            Ok((use_surface, wrapper)) => {
                Self::wrapper_surface(node, &use_surface, wrapper).ok_or(None)
            }
            Err(read) => Err(Some(read)),
        }
    }

    /// Project a numeric demand into a tuple's element set.
    ///
    /// Reads follow `declaring_file`'s `strictNullChecks` as
    /// [`Self::index_read`] does.
    ///
    /// - `Position(i)`: element `i`'s value type; an optional slot widens
    ///   to `value | undefined`; the label never flows (only
    ///   `element.value` is returned). On a rest-bearing tuple, fixed
    ///   positions STRICTLY BEFORE the rest start resolve exactly (tsgo:
    ///   `[string, ...number[]][0]` = `string`); positions AT/AFTER the
    ///   rest start read every element from the rest start on. A position
    ///   past the end of a tuple without a rest element reads `undefined`
    ///   (the checker's `getTupleElementTypeOutOfStartCount`, beside its
    ///   TS2493 error).
    /// - `Negative`: on a tuple with a rest element, the `BroadNumber`
    ///   read — the tuple's number index, which the checker reads in every
    ///   context. On a tuple without one, `None`: the checker answers
    ///   `undefined` for an access written over that single tuple (its
    ///   TS2514 recovery) and the number index for an instantiated one
    ///   (`Last<["a", "b"]>` over `X[-1]`) or a union member, and this
    ///   walker sees neither the access nor the whole object.
    /// - `BroadNumber`: the renormalised union of every element's
    ///   contribution — optional slots add `undefined`, a rest element
    ///   contributes its array ELEMENT type (an unresolved rest carrier
    ///   aborts: partial unions would silently drop information). An
    ///   empty tuple's `[number]` projection collapses to `never` via the
    ///   shared union intern.
    fn project_tuple_index(
        &self,
        elements: &[crate::semantic_query::TupleElement],
        demand: NumericIndexDemand,
        declaring_file: Option<&str>,
    ) -> Option<SemanticNodeId> {
        match demand {
            NumericIndexDemand::Position(position) => {
                if let Some(rest_start) = elements.iter().position(|element| element.rest) {
                    if position >= rest_start {
                        let mut arms: Vec<SemanticNodeId> =
                            Vec::with_capacity(elements.len() - rest_start);
                        for element in &elements[rest_start..] {
                            let read = if element.rest {
                                self.rest_element_item_type(element.value)?
                            } else {
                                self.index_read(element.value, element.optional, declaring_file)
                            };
                            self.push_union_flattened(&mut arms, read);
                        }
                        return Some(
                            self.dispatch
                                .intern_normalized_union_or_intersection(&arms, true),
                        );
                    }
                }
                Some(match elements.get(position) {
                    Some(element) => {
                        self.index_read(element.value, element.optional, declaring_file)
                    }
                    None => self
                        .graph()
                        .intern_node(SemanticNodeData::Primitive(PrimitiveKind::Undefined)),
                })
            }
            NumericIndexDemand::Negative if !elements.iter().any(|element| element.rest) => None,
            NumericIndexDemand::Negative | NumericIndexDemand::BroadNumber => {
                let mut arms: Vec<SemanticNodeId> = Vec::with_capacity(elements.len() + 1);
                for element in elements {
                    if element.rest {
                        arms.push(self.rest_element_item_type(element.value)?);
                    } else {
                        let read = self.index_read(element.value, element.optional, declaring_file);
                        self.push_union_flattened(&mut arms, read);
                    }
                }
                Some(
                    self.dispatch
                        .intern_normalized_union_or_intersection(&arms, true),
                )
            }
        }
    }

    /// Collect `node` into `arms`, splicing one level of `Union`
    /// membership so slot types that are ALREADY widened unions
    /// (`boolean | undefined` from an optional `Parameters` slot) merge
    /// flat with the projection's own contributions instead of nesting.
    fn push_union_flattened(&self, arms: &mut Vec<SemanticNodeId>, node: SemanticNodeId) {
        match self.graph().node_data(node).as_deref() {
            Some(SemanticNodeData::Union(members)) => arms.extend(members.iter().copied()),
            _ => arms.push(node),
        }
    }

    /// The per-item type a rest tuple element contributes to a
    /// `[number]` projection: the element type of its array value
    /// (through transparent aliases). A rest value that is not a settled
    /// array — an open carrier, a generic — returns `None` so the caller
    /// aborts rather than dropping the contribution.
    fn rest_element_item_type(&self, value: SemanticNodeId) -> Option<SemanticNodeId> {
        let mut current = value;
        // Transparent Alias unwrap, mirroring peek_special's redirect budget.
        // bounded-loop: at most 8 transparent Alias hops.
        for _ in 0..8 {
            match self.graph().node_data(current).as_deref() {
                Some(SemanticNodeData::Alias(target)) => current = *target,
                Some(SemanticNodeData::Array { element, .. }) => return Some(*element),
                _ => return None,
            }
        }
        None
    }

    /// Extract the declaration identity `(canonical_id, name)` from a
    /// node that carries one. Only `DeclAnchor` does today — Alias and
    /// other structural variants return `None`, which means they do not
    /// participate in cycle detection (they cannot form cycles without
    /// a DeclAnchor sitting between them in the arena).
    fn alias_identity(&self, node: SemanticNodeId) -> Option<AliasCycleIdentity> {
        let data = self.graph().node_data(node)?;
        match &*data {
            SemanticNodeData::Opaque(crate::semantic_query::QueryError::DeclPlaceholder {
                canonical_id,
                name,
                ..
            }) => Some((
                std::sync::Arc::<str>::from(canonical_id.as_str()),
                std::sync::Arc::<str>::from(name.as_str()),
            )),
            _ => None,
        }
    }

    /// A spread program's member read of `candidates[at]`: its projection
    /// for the key, the hop's own read ([`HopSite::Spread`]). Element access
    /// coerces a numeric key to its canonical string spelling and vice versa
    /// (JS property identity): a key positively absent from every
    /// alternative is read once more in its equivalent form, the next
    /// candidate.
    fn spread_candidate_hop(
        &mut self,
        current: SemanticNodeId,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        arm_read: Option<ArmRead>,
        spread: SpreadHop,
    ) -> HopFlow {
        let key = self.dispatch.object_spread_projection_key(
            current,
            crate::semantic_query::ObjectProjectionSelector::Key(
                spread.candidates[spread.at].clone(),
            ),
            self.context,
        );
        HopFlow::Read(Box::new(HopRead {
            key: WalkNeed::Query(key),
            resume: HopResume {
                current,
                path: path.clone(),
                index,
                arm_read,
                site: HopSite::Spread(Box::new(spread)),
            },
        }))
    }

    /// A spread program's member read resumed with the projection of the
    /// key `spread.candidates[spread.at]` (`formula`): the member's value
    /// over every alternative, the walk going on from it; a stop on an open
    /// or refused construction; or the next candidate's read when every
    /// alternative proves the key absent.
    #[allow(clippy::too_many_arguments)]
    fn spread_member_hop(
        &mut self,
        current: SemanticNodeId,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        arm_read: Option<ArmRead>,
        mut spread: SpreadHop,
        formula: QueryResult<crate::semantic_query::ObjectProjectionFormula>,
        results: &mut Vec<SemanticNodeId>,
    ) -> HopFlow {
        let formula = match formula {
            QueryResult::Value(formula) => formula,
            QueryResult::Recursive(node) => {
                self.cache_suppress = true;
                self.mark_partial_with(crate::semantic_query::PartialReasonSet::empty());
                results.push(node);
                return HopFlow::Stop;
            }
            QueryResult::Error(error) => {
                self.cache_suppress = true;
                self.mark_partial_with(crate::semantic_query::PartialReasonSet::empty());
                // A refused construction reads as its checker recovery, as
                // the checker reads a member of its error type.
                let terminal = match error {
                    QueryError::CheckerRecovery { .. } => error,
                    _ => QueryError::OpenSurface,
                };
                results.push(self.dispatch.opaque(terminal));
                return HopFlow::Stop;
            }
        };
        let candidate = &spread.candidates[spread.at];
        let mut projected = Vec::new();
        let mut definitely_absent = 0usize;
        let mut open_evidence = false;
        for alternative in self.dispatch.object_spread_cursor(&formula) {
            let alternative = match alternative {
                Ok(alternative) => alternative,
                Err(reasons) => {
                    self.cache_suppress = true;
                    self.mark_partial_with(reasons);
                    results.push(self.dispatch.opaque(QueryError::OpenSurface));
                    return HopFlow::Stop;
                }
            };
            match alternative.selected_key(candidate) {
                crate::semantic_query::OpenSafeKeyEvidence::Positive(fact) => match fact.value() {
                    crate::semantic_query::ProjectionEvidence::Proven(node) => {
                        if !projected.contains(node) {
                            projected.push(*node);
                        }
                    }
                    crate::semantic_query::ProjectionEvidence::Indeterminate => {
                        open_evidence = true;
                        break;
                    }
                },
                crate::semantic_query::OpenSafeKeyEvidence::IndeterminatePossibleWrite => {
                    open_evidence = true;
                    break;
                }
                crate::semantic_query::OpenSafeKeyEvidence::UnknownOnOpenDomain { .. } => {
                    match alternative
                        .closed()
                        .and_then(|closed| closed.lookup(candidate))
                    {
                        // A closed branch with a proven-absent key makes the
                        // whole-union value optional (mirrors the typeinfo
                        // multi-branch join).
                        Some(crate::semantic_query::ClosedKeyLookup::AbsentProven) => {
                            definitely_absent += 1;
                        }
                        _ => {
                            open_evidence = true;
                            break;
                        }
                    }
                }
            }
        }
        if open_evidence {
            results.push(self.dispatch.opaque(QueryError::OpenSurface));
            return HopFlow::Stop;
        }
        if projected.is_empty() {
            spread.at += 1;
            if spread.at < spread.candidates.len() {
                return self.spread_candidate_hop(current, path, index, arm_read, spread);
            }
            results.push(self.opaque_miss());
            return HopFlow::Stop;
        }
        if definitely_absent > 0 {
            projected.push(
                self.graph()
                    .intern_node(SemanticNodeData::Primitive(PrimitiveKind::Undefined)),
            );
        }
        // Canonical construction: the per-candidate projection join routes
        // through the one union/intersection authority.
        let member_value = self
            .dispatch
            .intern_normalized_union_or_intersection(&projected, true);
        let segment = &path[index];
        let edge_kind = match segment {
            PathSegment::Member(_) => OriginEdgeKind::ProjectMember,
            PathSegment::Index(_) => OriginEdgeKind::ProjectIndex,
        };
        crate::semantic_query_memo::record_origin_edge!(
            self.graph(),
            member_value,
            edge_kind,
            Arc::from([current]),
            match segment {
                PathSegment::Member(key) => OriginMeta::ProjectedMember {
                    key: key.clone(),
                    provenance: verter_audit::MemberEdgeProvenance::PathProjection,
                },
                PathSegment::Index(index) => OriginMeta::Index(index.clone()),
            },
            self.fence.clone(),
        );
        self.record_intermediate(Some(member_value));
        HopFlow::Next(member_value, index + 1)
    }

    /// The view a tuple or array arm of a composite split reports its key
    /// off: its apparent wrapper's surface. `view` is that surface when the
    /// hop resumes with it; otherwise it is read here, as the hop's own
    /// dependency ([`WrapperUse::ArmView`]) when it does not settle where
    /// the hop stands.
    #[allow(clippy::type_complexity)]
    fn arm_wrapper_view(
        &mut self,
        current: SemanticNodeId,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        arm_read: Option<ArmRead>,
        view: Option<Option<(crate::semantic_query::SurfaceView, SemanticNodeId)>>,
    ) -> Result<Option<(crate::semantic_query::SurfaceView, SemanticNodeId)>, Box<HopRead>> {
        if let Some(view) = view {
            return Ok(view);
        }
        let Some((name, args)) = self.dispatch.apparent_wrapper_of(current) else {
            return Ok(None);
        };
        match self.begin_wrapper_read(name, args, true, WrapperUse::ArmView) {
            Ok((_, wrapper)) => Ok(self.wrapper_view_of(wrapper)),
            Err(pending) => Err(Box::new(Self::wrapper_pending(
                current,
                path.clone(),
                index,
                arm_read,
                *pending,
            ))),
        }
    }

    /// A tuple's index read past its `length` and its apparent members. An
    /// arm of a composite split reporting a key that is not one of the
    /// tuple's properties (a position of its fixed elements) reads its
    /// wrapper's surface first ([`Self::arm_wrapper_view`]; `view` once
    /// read): a union member reads its number index
    /// (`getRestTypeOfTupleType`, else `undefined`), anything else leaves
    /// the key to its composite. Otherwise the tuple's element projection.
    fn tuple_index_hop(
        &mut self,
        current: SemanticNodeId,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        arm_read: Option<ArmRead>,
        view: Option<Option<(crate::semantic_query::SurfaceView, SemanticNodeId)>>,
        results: &mut Vec<SemanticNodeId>,
    ) -> HopFlow {
        let elements = match self.graph().node_data(current).as_deref() {
            Some(SemanticNodeData::Tuple { elements, .. }) => elements.share(),
            _ => unreachable!("a tuple's index hop stands at a tuple"),
        };
        let segment = &path[index];
        if let Some(read) = Self::reports_at(arm_read, index) {
            let demand = self.classify_numeric_index_segment(segment);
            let fixed = elements
                .iter()
                .position(|element| element.rest)
                .unwrap_or(elements.len());
            let property = matches!(demand, Some(NumericIndexDemand::Position(at)) if at < fixed);
            if !property {
                let view = match self.arm_wrapper_view(current, path, index, arm_read, view) {
                    Ok(view) => view,
                    Err(read) => return HopFlow::Read(read),
                };
                if let Some((view, wrapper)) = view {
                    let member_read = match (read.mode, demand) {
                        (ArmMode::Member, Some(NumericIndexDemand::Position(_))) => {
                            Some(if fixed < elements.len() {
                                let declaring_file = self
                                    .graph()
                                    .node_scope(current)
                                    .and_then(|scope| scope.canonical_file());
                                match self.project_tuple_index(
                                    &elements,
                                    NumericIndexDemand::Position(fixed),
                                    declaring_file.as_deref(),
                                ) {
                                    Some(rest) => rest,
                                    None => {
                                        results.push(self.opaque_miss());
                                        return HopFlow::Stop;
                                    }
                                }
                            } else {
                                self.graph().intern_node(SemanticNodeData::Primitive(
                                    PrimitiveKind::Undefined,
                                ))
                            })
                        }
                        _ => None,
                    };
                    let how = if member_read.is_some() {
                        ArmHow::Index
                    } else {
                        ArmHow::Nothing
                    };
                    self.note_arm(arm_read, index, &view, wrapper, how);
                    return match member_read {
                        Some(value) => {
                            let next = self.step_through_index_signature(current, value, segment);
                            HopFlow::Next(next, index + 1)
                        }
                        None => {
                            results.push(self.opaque_miss());
                            HopFlow::Stop
                        }
                    };
                }
                // Past the end of a tuple without a rest element the
                // composite reads its number index, which an unsettled
                // wrapper leaves unknown: the lone tuple's `undefined` is
                // not that read.
                if matches!(demand, Some(NumericIndexDemand::Position(_)))
                    && fixed == elements.len()
                {
                    results.push(self.opaque_miss());
                    return HopFlow::Stop;
                }
            }
        }
        // A negative key over a composite this tuple is an arm of reads the
        // composite's number index: the checker's TS2514 recovery needs the
        // whole object to be one tuple.
        let in_composite = arm_read.is_some_and(|read| read.at == index);
        let projected = self
            .classify_numeric_index_segment(segment)
            .map(|demand| match demand {
                NumericIndexDemand::Negative if in_composite => NumericIndexDemand::BroadNumber,
                demand => demand,
            })
            .and_then(|demand| {
                let declaring_file = self
                    .graph()
                    .node_scope(current)
                    .and_then(|scope| scope.canonical_file());
                self.project_tuple_index(&elements, demand, declaring_file.as_deref())
            });
        match projected {
            Some(value) => {
                crate::semantic_query_memo::record_origin_edge!(
                    self.graph(),
                    value,
                    OriginEdgeKind::ProjectIndex,
                    Arc::from(vec![current].into_boxed_slice()),
                    match segment {
                        PathSegment::Index(ix) => OriginMeta::Index(ix.clone()),
                        PathSegment::Member(key) => OriginMeta::ProjectedMember {
                            key: key.clone(),
                            provenance: verter_audit::MemberEdgeProvenance::PathProjection,
                        },
                    },
                    self.fence.clone(),
                );
                self.record_intermediate(Some(value));
                HopFlow::Next(value, index + 1)
            }
            None => {
                results.push(self.opaque_miss());
                HopFlow::Stop
            }
        }
    }

    /// An array's index read past its apparent members. An arm of a
    /// composite split reports its key off its wrapper's surface
    /// ([`Self::arm_wrapper_view`]; `view` once read): an array declares no
    /// numeric property, so a union member reads a position through its
    /// number index and anything else leaves the key to its composite.
    /// Otherwise any numeric demand projects the element type.
    fn array_index_hop(
        &mut self,
        current: SemanticNodeId,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        arm_read: Option<ArmRead>,
        view: Option<Option<(crate::semantic_query::SurfaceView, SemanticNodeId)>>,
        results: &mut Vec<SemanticNodeId>,
    ) -> HopFlow {
        let element = match self.graph().node_data(current).as_deref() {
            Some(SemanticNodeData::Array { element, .. }) => *element,
            _ => unreachable!("an array's index hop stands at an array"),
        };
        let segment = &path[index];
        if let Some(read) = Self::reports_at(arm_read, index) {
            let view = match self.arm_wrapper_view(current, path, index, arm_read, view) {
                Ok(view) => view,
                Err(read) => return HopFlow::Read(read),
            };
            if let Some((view, wrapper)) = view {
                let position = matches!(
                    self.classify_numeric_index_segment(segment),
                    Some(NumericIndexDemand::Position(_))
                );
                if read.mode == ArmMode::Member && position {
                    self.note_arm(arm_read, index, &view, wrapper, ArmHow::Index);
                } else {
                    self.note_arm(arm_read, index, &view, wrapper, ArmHow::Nothing);
                    results.push(self.opaque_miss());
                    return HopFlow::Stop;
                }
            }
        }
        match self.classify_numeric_index_segment(segment) {
            Some(_) => {
                crate::semantic_query_memo::record_origin_edge!(
                    self.graph(),
                    element,
                    OriginEdgeKind::ProjectIndex,
                    Arc::from(vec![current].into_boxed_slice()),
                    match segment {
                        PathSegment::Index(ix) => OriginMeta::Index(ix.clone()),
                        PathSegment::Member(key) => OriginMeta::ProjectedMember {
                            key: key.clone(),
                            provenance: verter_audit::MemberEdgeProvenance::PathProjection,
                        },
                    },
                    self.fence.clone(),
                );
                self.record_intermediate(Some(element));
                HopFlow::Next(element, index + 1)
            }
            None => {
                results.push(self.opaque_miss());
                HopFlow::Stop
            }
        }
    }

    /// Advance a single `Step` frame. Runs the linear per-segment loop
    /// until either:
    /// - The path is exhausted (push terminal result, possibly after
    ///   empty-path expansion for `Expanded` mode).
    /// - An arm-splitting variant is reached (push `Join*` + one `Step`
    ///   per arm, then return).
    /// - An error is encountered (push `Opaque(Miss)`).
    ///
    /// Per-step cycle detection via `visited_nodes`: the set grows on
    /// first visit and catches any genuine re-entry (replaces the
    /// retired `max_depth = 64` rail).
    ///
    /// A hop whose dependency read is a typed transition stops there,
    /// naming the read ([`HopRead`]); the walk resumes that hop with the
    /// read's answer ([`Self::resume_hop`]), never this step from its
    /// start.
    fn advance_step(
        &mut self,
        start_node: SemanticNodeId,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        start_index: usize,
        arm_read: Option<ArmRead>,
        frames: &mut Vec<WalkFrame>,
        results: &mut Vec<SemanticNodeId>,
    ) -> Option<HopRead> {
        if !self.visited_nodes.insert(start_node) {
            results.push(self.dispatch.opaque(QueryError::AliasCycle {
                chain: verter_type_expr::OwnedSlice::from(Vec::<Arc<str>>::new()),
            }));
            return None;
        }
        self.walk_hops(start_node, path, start_index, arm_read, frames, results)
    }

    /// The step's hops from `current` at `index`: the linear per-segment
    /// loop [`Self::advance_step`] runs, entered again by a hop resumed
    /// with the answer to its read.
    fn walk_hops(
        &mut self,
        mut current: SemanticNodeId,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        mut index: usize,
        arm_read: Option<ArmRead>,
        frames: &mut Vec<WalkFrame>,
        results: &mut Vec<SemanticNodeId>,
    ) -> Option<HopRead> {
        // Supplement §5.D.0 r17 — honour
        // the engine policy's depth budget so §5.D.4
        // `no_cache_promotion_for_budget_exceeded_*` tests can
        // construct a constrained host and observe a budget-exceeded
        // sentinel (Recursive).
        //
        // Per §0.6.5 stack-depth discipline this walker is already
        // iterative (frame stack on the heap); the budget check here
        // is a discrimination handle for the §5.D.4 contract, not a
        // stack-safety rail. The budget caps the path-segment count
        // the walker may consume — a path of length > budget short-
        // circuits with a Recursive sentinel before the walker visits
        // the over-budget hop.
        //
        // Convention: budget < `MAX_DEPTH` is interpreted as a
        // strict cap; budget == `MAX_DEPTH` (the default) is the
        // existing behavior. This keeps production hosts on the
        // existing graph-size + cycle-set bound while letting
        // hermetic tests construct a small budget for discrimination.
        let budget = self.dispatch.policy.depth_budget;
        let cap_active = budget > 0 && budget < crate::project_semantic_dispatch::MAX_DEPTH;

        while index < path.len() {
            if cap_active && index >= budget {
                results.push(self.dispatch.opaque(QueryError::RecursiveRef {
                    name: verter_type_expr::OwnedStr::from("depth-budget-exceeded"),
                    args: Default::default(),
                }));
                return None;
            }
            self.graph().record_projection_hop();
            let segment = &path[index];
            let data = match self.graph().node_data(current) {
                Some(d) => d,
                None => {
                    results.push(self.opaque_miss());
                    return None;
                }
            };
            match &*data {
                // An UNREDUCED operation is not a member-projection base: its
                // value is unknown until the owning family reduces it, so the
                // path walk fails closed rather than inventing a surface.
                SemanticNodeData::IntrinsicApplication { .. } => {
                    results.push(self.opaque_miss());
                    return None;
                }
                SemanticNodeData::MergedDecl { contributors } => {
                    // Reduce the peer-merged surface and re-process the current
                    // segment against the merged object.
                    let contributors = contributors.share();
                    drop(data);
                    current = self.dispatch.reduce_merged_decl(&contributors);
                    continue;
                }
                SemanticNodeData::ObjectSpreadProgram(_) => {
                    let known_key = match segment {
                        PathSegment::Member(key) => key.clone(),
                        PathSegment::Index(IndexKey::String(value)) => {
                            crate::semantic_query::PropertyKey::String(value.clone())
                        }
                        PathSegment::Index(IndexKey::Number(value)) => {
                            crate::semantic_query::PropertyKey::Number(*value)
                        }
                        PathSegment::Index(IndexKey::UniqueSymbol(identity)) => {
                            crate::semantic_query::PropertyKey::UniqueSymbol(identity.clone())
                        }
                        PathSegment::Index(IndexKey::Computed(node)) => {
                            match self.dispatch.normalized_index_key_node(*node) {
                                IndexKey::String(text) => {
                                    crate::semantic_query::PropertyKey::String(text)
                                }
                                IndexKey::Number(number) => {
                                    crate::semantic_query::PropertyKey::Number(number)
                                }
                                IndexKey::UniqueSymbol(identity) => {
                                    crate::semantic_query::PropertyKey::UniqueSymbol(identity)
                                }
                                IndexKey::Computed(resolved) => {
                                    match self.graph().node_data(resolved).as_deref() {
                                        Some(SemanticNodeData::Literal(
                                            crate::semantic_query::LiteralValue::Number(number),
                                        )) => {
                                            crate::semantic_query::PropertyKey::from_js_number(
                                                *number,
                                            )
                                        }
                                        _ => {
                                            results.push(self.opaque_miss());
                                            return None;
                                        }
                                    }
                                }
                            }
                        }
                    };
                    drop(data);
                    // Element access coerces a numeric key to its canonical
                    // string spelling and vice versa (JS property identity):
                    // when the authored key is positively absent from every
                    // alternative, it is read once more in the equivalent
                    // form. Each projection is the hop's own read.
                    let mut candidates = vec![known_key.clone()];
                    if let Some(equivalent) = known_key.element_access_equivalent() {
                        candidates.push(equivalent);
                    }
                    return match self.spread_candidate_hop(
                        current,
                        path,
                        index,
                        arm_read,
                        SpreadHop { candidates, at: 0 },
                    ) {
                        HopFlow::Read(read) => Some(*read),
                        HopFlow::Next(..) | HopFlow::Stop => {
                            unreachable!("a spread program's member is read")
                        }
                    };
                }
                SemanticNodeData::Object(surface) => {
                    let known_key = match segment {
                        PathSegment::Member(key) => key.clone(),
                        PathSegment::Index(IndexKey::String(value)) => {
                            crate::semantic_query::PropertyKey::String(verter_type_expr::OwnedStr::from(value))
                        }
                        PathSegment::Index(IndexKey::Number(value)) => {
                            crate::semantic_query::PropertyKey::Number(*value)
                        }
                        PathSegment::Index(IndexKey::UniqueSymbol(identity)) => {
                            crate::semantic_query::PropertyKey::UniqueSymbol(identity.clone())
                        }
                        PathSegment::Index(IndexKey::Computed(node)) => {
                            match self.dispatch.normalized_index_key_node(*node) {
                                IndexKey::String(text) => {
                                    crate::semantic_query::PropertyKey::String(text)
                                }
                                IndexKey::Number(number) => {
                                    crate::semantic_query::PropertyKey::Number(number)
                                }
                                IndexKey::UniqueSymbol(identity) => {
                                    crate::semantic_query::PropertyKey::UniqueSymbol(identity)
                                }
                                IndexKey::Computed(resolved) => {
                                    // Computed-key recovery: numeric literals outside
                                    // the i64 integer convention (`Foo[1.5]`,
                                    // `Foo[1e21]`, `Foo[1e-7]`) stay
                                    // `TypeNode` by the producer convention,
                                    // yet their members publish under the
                                    // canonical `js_number_to_string` name —
                                    // the projection must use the same single
                                    // canonicalizer to reach them.
                                    match self.graph().node_data(resolved).as_deref() {
                                        Some(SemanticNodeData::Literal(
                                            crate::semantic_query::LiteralValue::Number(n),
                                        )) => crate::semantic_query::PropertyKey::from_js_number(*n),
                                        // A key that names no property (`number`,
                                        // `string`, a template or `symbol`) reads
                                        // the index signature that applies to it
                                        // — `string`'s, for a key assignable to
                                        // `string | number`, on a
                                        // string-index-only object.
                                        _ => {
                                            let surface = surface.clone();
                                            drop(data);
                                            let key = if self.is_string_index_only(&surface)
                                                && self.key_is_string_or_number_like(
                                                    IndexAccessKey::Type(resolved),
                                                ) {
                                                self.string_key()
                                            } else {
                                                resolved
                                            };
                                            // An arm of a composite split
                                            // leaves the key to its composite.
                                            let read = if arm_read
                                                .is_some_and(|read| read.at == index)
                                            {
                                                self.note_arm(
                                                    arm_read,
                                                    index,
                                                    &surface,
                                                    current,
                                                    ArmHow::Nothing,
                                                );
                                                None
                                            } else {
                                                self.index_signature_read(
                                                    current,
                                                    &surface.index_signatures,
                                                    IndexAccessKey::Type(key),
                                                    true,
                                                )
                                            };
                                            match read {
                                                Some(value) => {
                                                    current = self.step_through_index_signature(
                                                        current, value, segment,
                                                    );
                                                    index += 1;
                                                    continue;
                                                }
                                                None => {
                                                    results.push(self.opaque_miss());
                                                    return None;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    };
                    // Public-keyspace member projection: `C['k']` / `C.k` at the
                    // type level reaches only PUBLIC members — TS rejects
                    // external indexed / property access of a protected/private
                    // class member (`C['privateKey']` is an error), exactly as
                    // `keyof C` excludes them. The non-public members stay
                    // recorded on the source surface for the keep-all
                    // `native_props` carrier, but the DERIVING projection here
                    // must not resolve their value type. A non-public match is
                    // therefore treated as a miss (the member is not on the
                    // public surface this walker projects).
                    //
                    // A METHOD OVERLOAD GROUP is not one member. The
                    // surface retains every same-named method contributor,
                    // and first-wins projection handed back the FIRST — so
                    // `obj.m(1)` over `{ m(x: string): "PA"; m(x: number):
                    // "PB" }` answered `"PA"` where the language answers
                    // `"PB"`, warm, and every consumer that asks the group's
                    // SIZE (the call rail's overload gate) saw one. The
                    // group projects as the canonical overload-group
                    // carrier — an object whose CALL SIGNATURES are the
                    // contributors — which is byte-identical in shape to
                    // what `build_typeof` already mints for a top-level
                    // function overload group, so `obj.m` and a same-shaped
                    // `f` answer alike from here on.
                    //
                    // An INDEXED ACCESS (`T['k']`) reads a property the
                    // checker's way: an optional property reads its declared
                    // type plus `undefined` (`index_read`); a property
                    // navigation step reads the declared type alone.
                    let index_read = matches!(segment, PathSegment::Index(_));
                    let member = self.known_member_read(current, surface, &known_key, None, index_read)
                        .or_else(|| known_key.element_access_equivalent().as_ref().and_then(|equivalent| {
                            self.known_member_read(current, surface, equivalent, None, index_read)
                        }));
                    match member {
                        Some(member_value) => {
                            let edge_kind = match segment {
                                PathSegment::Member(_) => OriginEdgeKind::ProjectMember,
                                PathSegment::Index(_) => OriginEdgeKind::ProjectIndex,
                            };
                            crate::semantic_query_memo::record_origin_edge!(
                                self.graph(),
                                member_value,
                                edge_kind,
                                Arc::from(vec![current].into_boxed_slice()),
                                match segment {
                                    PathSegment::Member(key) => OriginMeta::ProjectedMember {
                                        key: key.clone(),
                                        provenance: verter_audit::MemberEdgeProvenance::PathProjection,
                                    },
                                    PathSegment::Index(ix) => OriginMeta::Index(ix.clone()),
                                },
                                self.fence.clone(),
                            );
                            current = member_value;
                            index += 1;
                            // Record the linear member-step
                            // intermediate. `intermediate_nodes[i]` is the
                            // node reached after consuming path[..i+1].
                            self.record_intermediate(Some(current));
                        }
                        None => {
                            // A key no property names reads, in the
                            // checker's order (`getIndexedAccessType`): a
                            // string-index-only object's `string` index for
                            // a key assignable to `string | number`; then the
                            // members the apparent `Function` type of an
                            // object with signatures and the global `Object`
                            // add (`getPropertyOfType`); then the index
                            // signature that applies to the key. An arm of a
                            // union or intersection split reads the segment
                            // as its composite asks ([`ArmMode`]) and reports
                            // how it did.
                            let mode = arm_read
                                .and_then(|read| (read.at == index).then_some(read.mode));
                            let absent = self.surface_view_proves_absent(surface, &known_key);
                            let surface = surface.clone();
                            drop(data);
                            if !absent || mode == Some(ArmMode::Own) {
                                let how = if absent {
                                    ArmHow::Nothing
                                } else {
                                    ArmHow::Undecided
                                };
                                self.note_arm(arm_read, index, &surface, current, how);
                                results.push(self.opaque_miss());
                                return None;
                            }
                            if mode.is_none()
                                && self.is_string_index_only(&surface)
                                && self.key_is_string_or_number_like(IndexAccessKey::Name(
                                    &known_key,
                                ))
                            {
                                let string = self.string_key();
                                match self.index_signature_read(
                                    current,
                                    &surface.index_signatures,
                                    IndexAccessKey::Type(string),
                                    true,
                                ) {
                                    Some(value) => {
                                        current = self
                                            .step_through_index_signature(current, value, segment);
                                        index += 1;
                                        continue;
                                    }
                                    None => {
                                        results.push(self.opaque_miss());
                                        return None;
                                    }
                                }
                            }
                            match self.object_member_hop(
                                current, surface, known_key, path, index, arm_read, results,
                            ) {
                                HopFlow::Next(next, at) => {
                                    current = next;
                                    index = at;
                                    continue;
                                }
                                HopFlow::Stop => return None,
                                HopFlow::Read(read) => return Some(*read),
                            }
                        }
                    }
                }
                SemanticNodeData::Union(arms) => {
                    // Iterative worklist: push a `JoinUnion`
                    // frame then one `Step` frame per arm. Arms inherit
                    // the remaining path starting at `index`. Frames pop
                    // LIFO so the join executes AFTER all arm steps
                    // complete. Union contributor rule: any arm
                    // producing `Opaque(_)` → whole union misses.
                    //
                    // Each arm reads the segment as a union member and
                    // reports the surface it settled on; the join then
                    // decides the segment for the union
                    // ([`Self::composite_hop`]). A union that is itself an
                    // arm of a split reports so, and its composite reads it
                    // flattened.
                    let arms = arms.share();
                    drop(data);
                    if Self::reports_at(arm_read, index).is_some() {
                        self.note_composite_arm(arm_read, index, current);
                        results.push(self.opaque_miss());
                        return None;
                    }
                    let (mode, composite) = match arm_read.filter(|read| read.at == index) {
                        Some(read) => (read.mode, None),
                        None => {
                            let slot = self.open_arm_probes(arms.len());
                            (
                                ArmMode::Member,
                                Some(CompositeJoin {
                                    slot,
                                    node: current,
                                    arms: arms.members_arc(),
                                    path: path.clone(),
                                    index,
                                }),
                            )
                        }
                    };
                    let slot = composite.as_ref().map(|join| join.slot);
                    let arm_count = arms.len();
                    frames.push(WalkFrame::JoinUnion {
                        arm_count,
                        composite,
                    });
                    let remaining_path = path.clone();
                    for (arm_index, arm) in arms.iter().enumerate() {
                        frames.push(WalkFrame::Step {
                            node: *arm,
                            path: remaining_path.clone(),
                            index,
                            arm_read: Some(ArmRead {
                                at: index,
                                mode,
                                probe: slot.map(|slot| (slot, arm_index)),
                            }),
                        });
                    }
                    // Arm-split — backfill cannot publish a
                    // single canonical answer for `path[..k]` here.
                    self.record_intermediate(None);
                    return None;
                }
                SemanticNodeData::Intersection(arms) => {
                    // Iterative worklist contributor
                    // rule: push a `JoinIntersection` frame then one
                    // `Step` frame per arm. Opaque arms are dropped at
                    // join time; only non-opaque contributors survive.
                    //
                    // A heritage body is one declared object: a key none
                    // of its properties names is read off its composed
                    // surface. Any other intersection's arms read their own
                    // properties and report the surface they settled on;
                    // the join then decides the segment for the
                    // intersection ([`Self::composite_hop`]).
                    let heritage = arms.origin_category()
                        == crate::semantic_query::composite::CompositeOriginCategory::Heritage;
                    let arms = arms.share();
                    drop(data);
                    let mut restricted = arm_read.filter(|read| read.at == index);
                    if heritage {
                        // A served declaration's own member shadows its bases.
                        // Its selected value depends on that header, not on a
                        // coarse probe of every inherited member value.
                        let key = self.owned_index_access_key(segment);
                        if let IndexAccessKey::Name(name) = key.borrowed() {
                            let own = arms.iter().find_map(|arm| {
                                let data = self.graph().node_data(*arm)?;
                                let SemanticNodeData::Object(view) = data.as_ref() else { return None; };
                                match view.project_known_key(name) {
                                    crate::semantic_query::SurfaceKeyProjection::Exact(member)
                                        if member.merge_role == crate::semantic_query::MemberMergeRole::OwnBody => Some((*arm, view.clone())),
                                    _ => None,
                                }
                            });
                            if let Some((owner, view)) = own {
                                // Select through the shared member reader: an own
                                // header still carries accessor, overload and visibility
                                // semantics, while unrelated bases remain unobserved.
                                let Some(selected) = self.known_member_read(owner, &view, name, None,
                                    matches!(segment, PathSegment::Index(_))) else {
                                    results.push(self.opaque_miss());
                                    return None;
                                };
                                current = self.step_through_index_signature(current, selected, segment);
                                index += 1;
                                self.record_intermediate(Some(current));
                                continue;
                            }
                        }
                    }
                    if heritage {
                        let key = self.owned_index_access_key(segment);
                        let probe = self.dispatch.observe_read(|| self.dispatch.resolve_typeinfo_surface_view_with_node(
                            current, crate::semantic_query::ProjectionReductionContext::published(ProjectionMode::Shallow),
                        ));
                        let complete = probe.observations_are_complete();
                        let surface = if complete { probe.adopt(self.dispatch).ok().flatten() } else { let _ = probe.discard(); None };
                        if let Some((view, composed)) = surface {
                            let declared = match key.borrowed() {
                                IndexAccessKey::Name(name) => {
                                    !self.surface_view_proves_absent(&view, name)
                                }
                                IndexAccessKey::Type(_) => false,
                            };
                            if declared {
                                // The declaration's own and inherited
                                // properties, never a base's index
                                // signature.
                                restricted = Some(ArmRead {
                                    at: index,
                                    mode: ArmMode::Own,
                                    probe: None,
                                });
                            } else if composed != current {
                                current = composed;
                                continue;
                            }
                        }
                    }
                    // An intersection that is itself an arm of a split is
                    // one object to its composite: its composed surface.
                    if !heritage && Self::reports_at(arm_read, index).is_some() {
                        match self.dispatch.resolve_typeinfo_surface_view_with_node(
                            current,
                            crate::semantic_query::ProjectionReductionContext::published(
                                ProjectionMode::Shallow,
                            ),
                        ) {
                            Some((_, composed)) if composed != current => {
                                current = composed;
                                continue;
                            }
                            _ => {
                                self.note_composite_arm(arm_read, index, current);
                                results.push(self.opaque_miss());
                                return None;
                            }
                        }
                    }
                    let (mode, composite) = match restricted {
                        Some(read) => (read.mode, None),
                        None => {
                            let slot = self.open_arm_probes(arms.len());
                            (
                                ArmMode::Own,
                                Some(CompositeJoin {
                                    slot,
                                    node: current,
                                    arms: arms.members_arc(),
                                    path: path.clone(),
                                    index,
                                }),
                            )
                        }
                    };
                    let slot = composite.as_ref().map(|join| join.slot);
                    let arm_count = arms.len();
                    frames.push(WalkFrame::JoinIntersection {
                        arm_count,
                        composite,
                    });
                    let remaining_path = path.clone();
                    for (arm_index, arm) in arms.iter().enumerate() {
                        frames.push(WalkFrame::Step {
                            node: *arm,
                            path: remaining_path.clone(),
                            index,
                            arm_read: Some(ArmRead {
                                at: index,
                                mode,
                                probe: slot.map(|slot| (slot, arm_index)),
                            }),
                        });
                    }
                    // Arm-split — backfill cannot publish a
                    // single canonical answer for `path[..k]` here.
                    self.record_intermediate(None);
                    return None;
                }
                SemanticNodeData::Conditional {
                    check,
                    extends,
                    true_branch_ref,
                    false_branch_ref,
                    distributive,
                    pending,
                } => {
                    // Open conditional — distribute the remaining path
                    // into both branches via SemanticQueryApi::execute
                    // (re-entry through dispatch → memo dedup). No
                    // direct recursion into `walk_internal`; the
                    // dispatch re-entry inherits per-path memoisation.
                    // Pending frames are discharged because both open
                    // branches are demanded output.
                    let check = *check;
                    let extends = *extends;
                    let pending = pending.clone();
                    let true_branch = self.dispatch.apply_conditional_branch_pending(
                        *true_branch_ref,
                        pending.as_deref(),
                        true,
                    );
                    let false_branch = self.dispatch.apply_conditional_branch_pending(
                        *false_branch_ref,
                        pending.as_deref(),
                        false,
                    );
                    let distributive = *distributive;
                    let rest_path: verter_type_expr::OwnedSlice<PathSegment> =
                        verter_type_expr::OwnedSlice::from(path[index..].to_vec().into_boxed_slice());
                    // Each branch's projection is a read of its own, the
                    // true branch's first; the hop resumes with each.
                    let true_key = SemanticQueryKey::ProjectPath {
                        base: true_branch,
                        path: rest_path.clone(),
                        context: self.context_from_template(
                            crate::semantic_query::ProjectionReductionContext::published(
                                self.mode(),
                            ),
                        ),
                    };
                    let false_key = SemanticQueryKey::ProjectPath {
                        base: false_branch,
                        path: rest_path,
                        context: self.context_from_template(
                            crate::semantic_query::ProjectionReductionContext::published(
                                self.mode(),
                            ),
                        ),
                    };
                    return Some(HopRead {
                        key: WalkNeed::Query(true_key),
                        resume: HopResume {
                            current,
                            path: path.clone(),
                            index,
                            arm_read,
                            site: HopSite::ConditionalTrue {
                                check,
                                extends,
                                distributive,
                                false_key: Box::new(false_key),
                            },
                        },
                    });
                }
                SemanticNodeData::KeyOf { base } => {
                    let base = *base;
                    let key_mode = self.mode();
                    let key = SemanticQueryKey::KeyOf {
                        base,
                        context: self.context_from_template(
                            crate::semantic_query::ProjectionReductionContext::published(
                                key_mode,
                            ),
                        ),
                    };
                    return Some(HopRead {
                        key: WalkNeed::Query(key),
                        resume: HopResume {
                            current,
                            path: path.clone(),
                            index,
                            arm_read,
                            site: HopSite::KeyOf,
                        },
                    });
                }
                SemanticNodeData::IndexedAccess {
                    object,
                    index: ix,
                    origin,
                } => {
                    let origin = *origin;
                    // Path-precision rule (mirrors the `InstantiationRef`
                    // intermediate-hop demotion above and `evaluate.rs`):
                    // this arm only runs inside `while index < path.len()`,
                    // so a path segment is ALWAYS still pending — the
                    // deferred `T[K]` shell is an INTERMEDIATE hop whose
                    // resolved surface the next segment walks. Re-dispatch
                    // it in `Navigate` so the intermediate stays shallow
                    // (its sibling members are NOT eagerly expanded when
                    // the caller demanded `Expanded`). Only the consumed
                    // TERMINAL segment runs in the caller's mode — that is
                    // handled after the loop by
                    // `begin_expanded_terminal_carrier`.
                    let object = *object;
                    let ix = ix.clone();
                    // Resolve nested operands on the shared evaluator's
                    // worklist. Re-entering one query per authored index
                    // otherwise makes a finite path consume native depth.
                    // The evaluation is the hop's own sub-continuation: a
                    // read it names stops the walk with the evaluation
                    // retained, and the hop resumes it with the answer.
                    if matches!(self.graph().node_data(object).as_deref(), Some(SemanticNodeData::IndexedAccess { .. })) {
                        let step = self.dispatch.begin_deferred_read(
                            object,
                            crate::semantic_query::ProjectionReductionContext::published(ProjectionMode::Navigate),
                            super::evaluate::DeferredEvaluationDemand::Shell,
                        );
                        return self.deferred_operand_hop(
                            step, current, path, index, arm_read, origin, ix, results,
                        );
                    }
                    return Some(HopRead {
                        key: WalkNeed::Query(SemanticQueryKey::IndexedAccess {
                            base: object,
                            index: ix.clone(),
                            mode: ProjectionMode::Navigate,
                        }),
                        resume: HopResume {
                            current,
                            path: path.clone(),
                            index,
                            arm_read,
                            site: HopSite::IndexedAccess {
                                origin,
                                object,
                                index: ix,
                            },
                        },
                    });
                }
                SemanticNodeData::Mapped { source, mapper } => {
                    let source = *source;
                    let mapper = mapper.clone();
                    drop(data);
                    match self.mapped_hop(
                        current,
                        &source,
                        &mapper,
                        path,
                        index,
                        arm_read,
                        MappedResume::Fresh,
                        results,
                    ) {
                        HopFlow::Next(node, at) => {
                            current = node;
                            index = at;
                        }
                        HopFlow::Stop => return None,
                        HopFlow::Read(read) => return Some(*read),
                    }
                }
                // The TERMINAL nominal carrier IS the type it denotes: it
                // has no content to resolve, and resolving its head would
                // project the annotation down to the shared `symbol`
                // primitive, destroying the declaring identity. Reaching
                // this arm means a segment is still pending (`while index <
                // path.len()`), and member access on a `unique symbol` reads
                // the `Symbol` interface, exactly as it does on the widened
                // primitive. Widen and continue: the walk stays honest and
                // never publishes the base with segments unconsumed.
                SemanticNodeData::TypeOfNominal(_) => {
                    let widened = self
                        .dispatch
                        .widened_nominal_typeof(current)
                        .expect("a TypeOfNominal node always widens");
                    drop(data);
                    current = widened;
                    continue;
                }
                // A member of an enum member's literal is a member of the
                // value it stands for.
                SemanticNodeData::EnumLiteral(literal) => {
                    let base = literal.base;
                    drop(data);
                    current = base;
                    continue;
                }
                SemanticNodeData::TypeOf(_) => {
                    // `typeof value.path<args>`: the TypeOf query owns the
                    // remaining member path (sole unique-symbol member mint)
                    // then apply the carrier's instantiation `type_args`.
                    let (value_root, typeof_path) =
                        data.typeof_head().expect("TypeOf carrier head");
                    let value_root = value_root.clone();
                    let typeof_path = typeof_path.clone();
                    let type_args: Vec<SemanticNodeId> = data.carrier_type_args().to_vec();
                    drop(data);
                    let typeof_context = self.context;
                    let key = self.dispatch.typeof_key_with_path(
                        value_root.clone(),
                        typeof_path.clone(),
                        typeof_context,
                    );
                    return Some(HopRead {
                        key: WalkNeed::Query(key),
                        resume: HopResume {
                            current,
                            path: path.clone(),
                            index,
                            arm_read,
                            site: HopSite::TypeOf(Box::new(TypeOfHop {
                                value_root,
                                typeof_path,
                                type_args,
                                context: typeof_context,
                            })),
                        },
                    });
                }
                // A class expression's instance projects through its instance
                // surface, exactly as a `DeclRef` projects through the
                // declaration body it resolves to.
                SemanticNodeData::ClassExpressionInstance { surface, .. } => {
                    let surface = *surface;
                    drop(data);
                    current = self
                        .dispatch
                        .class_expression_read_surface(current)
                        .unwrap_or(surface);
                }
                SemanticNodeData::Alias(target) => {
                    // Alias unwrap — emit AliasResolve edge and
                    // continue from the target. Cycle detection via
                    // visited_aliases set.
                    //
                    // Identity is extracted from the *target* (where the
                    // alias points), not from `current` (the Alias node
                    // itself — which has no DeclAnchor shape). If the
                    // target is a DeclAnchor we've seen before on this
                    // walk, the alias graph contains a cycle through
                    // declaration identity; terminate with
                    // `Opaque(AliasCycle)` instead of looping.
                    let target_id = *target;
                    if let Some(identity) = self.alias_identity(target_id) {
                        if self.visited_aliases.iter().any(|a| a == &identity) {
                            let chain: Arc<[Arc<str>]> = Arc::from(
                                self.visited_aliases
                                    .iter()
                                    .map(|(canonical, name)| {
                                        Arc::<str>::from(format!("{canonical}::{name}"))
                                    })
                                    .chain(std::iter::once(Arc::<str>::from(format!(
                                        "{}::{}",
                                        identity.0, identity.1
                                    ))))
                                    .collect::<Vec<_>>()
                                    .into_boxed_slice(),
                            );
                            results.push(self.dispatch.opaque(QueryError::AliasCycle { chain: verter_type_expr::OwnedSlice::<verter_type_expr::OwnedStr>::from(chain) }));
                            return None;
                        }
                        self.visited_aliases.push(identity);
                    }
                    crate::semantic_query_memo::record_origin_edge!(
                        self.graph(),
                        target_id,
                        OriginEdgeKind::AliasResolve,
                        Arc::from(vec![current].into_boxed_slice()),
                        OriginMeta::None,
                        self.fence.clone(),
                    );
                    current = target_id;
                    // Do not consume a segment; we unwrapped an alias.
                }
                // DeclPlaceholder — expand via Instantiate before
                // continuing the path walk.
                //
                // Intermediate-hop demand demotion.
                // We are inside `while index < path.len()`: a path
                // segment is still pending, so this unwrap is an
                // INTERMEDIATE hop in the type-resolution rule
                // "intermediate hops run in Navigate, the terminal hop
                // runs in the caller's mode." Dispatch under
                // `structural_transit()` so the body lowers in
                // transit demand — `keyof` / `Mapped` operators along
                // the decl body publish carriers (no reify) and never
                // reach the publication-edge loops. The terminal
                // expander (`run_expansion`,
                // walk.rs:1403) keeps `published(self.mode)` for
                // empty-path terminal demand.
                SemanticNodeData::Opaque(QueryError::DeclPlaceholder {
                    canonical_id,
                    owner,
                    name,
                    whole_hash: _,
                }) => {
                    let base = self.dispatch.type_slot_for(
                        canonical_id.clone(),
                        *owner,
                        name.clone(),
                    );
                    let inst_ctx = self.dispatch.instantiate_context_for(
                        canonical_id,
                        self.context.into_structural_transit_with_mode(
                            ProjectionMode::Navigate,
                        ),
                    );
                    drop(data);
                    return Some(HopRead {
                        key: WalkNeed::Query(SemanticQueryKey::Instantiate(
                            crate::semantic_query::InstantiateKey::new(
                                base,
                                Arc::from(Vec::<SemanticNodeId>::new().into_boxed_slice()),
                                inst_ctx,
                            ),
                        )),
                        resume: HopResume {
                            current,
                            path: path.clone(),
                            index,
                            arm_read,
                            site: HopSite::Placeholder,
                        },
                    });
                }
                // A declaration's self-reference inside its own body
                // (`interface Chain { next: Chain }` — the `Chain` of
                // `next`) is the application it records: continue the walk
                // from that carrier, exactly as from the same reference
                // written anywhere else. One that names no addressable
                // application keeps the terminal miss.
                SemanticNodeData::Opaque(QueryError::RecursiveRef { .. }) => {
                    drop(data);
                    match self.dispatch.self_reference_declaration(current) {
                        Some(carrier) => current = carrier,
                        None => {
                            results.push(self.opaque_miss());
                            return None;
                        }
                    }
                }
                // D26 lazy carriers.
                // DeclRef in any mode resolves through ResolveDecl
                // ("aliases follow") — Navigate is lazy at the lowering
                // site but transparent through alias chains during walk.
                SemanticNodeData::DeclRef { identity } => {
                    let scope = ScopeId {
                        canonical_id: identity.canonical_id.clone(),
                        owner: identity.owner,
                        local_scope: None,
                        binder_scope_id: crate::semantic_query::BinderScopeId::file_scope(identity.owner),
                    };
                    let name = identity.decl_name.clone();
                    drop(data);
                    return Some(HopRead {
                        key: WalkNeed::Query(SemanticQueryKey::ResolveDecl(ResolveDeclKey { scope, name })),
                        resume: HopResume {
                            current,
                            path: path.clone(),
                            index,
                            arm_read,
                            site: HopSite::Declaration,
                        },
                    });
                }
                // InstantiationRef differs by mode (D41):
                //   - Navigate: TERMINAL — generic application IS a
                //     structural expansion. Preserve as-is so the
                //     EditorToolbar `items: ArrayOrNested<EditorToolbarItem>`
                //     case keeps the lazy `Ref` shape.
                //   - Expanded: dispatch Instantiate, recurse on result.
                SemanticNodeData::InstantiationRef { base, args } => {
                    // IA path-precision.
                    // "Intermediate hops are navigate-only, terminal uses
                    // caller mode." When there is still a `PathSegment`
                    // ahead of us, the InstantiationRef is an
                    // INTERMEDIATE hop in the path walk — we MUST unwrap
                    // it through `Instantiate` so the next segment can
                    // pattern-match on the body's surface. When the
                    // walker reaches a USERLAND InstantiationRef at the
                    // terminal hop under Navigate, it stays terminal
                    // (the carrier-preservation contract for
                    // generic-application bodies under shallow-by-
                    // default publication). Builtin utility types (
                    // `Pick`/`Omit`/`Partial`/…, `canonical_id ==
                    // "__builtin__"`) ALWAYS unwrap even under
                    // Navigate ("the demanded
                    // instantiation is reduced as the terminal").
                    let still_more_path = index < path.len();
                    let is_builtin = base.canonical_id.as_ref() == "__builtin__";
                    if matches!(self.mode(), ProjectionMode::Navigate)
                        && !still_more_path
                        && !is_builtin
                    {
                        results.push(current);
                        return None;
                    }
                    // `ReturnType<typeof callee>` member-hop admission
                    // (the flow-return substrate's path-precise demand
                    // rail): a pending named segment over the builtin
                    // `ReturnType` carrier whose argument is a bare
                    // `typeof` of a body-derived function value
                    // dispatches `FlowReturn` with the single-member
                    // `ReturnProjectionDemand` — the demanded member
                    // materialises, sibling members and their bindings
                    // stay cold. A `None` falls through to the generic
                    // `Instantiate` unwrap below (the whole-return route
                    // through this same dispatch).
                    let flow_member_arg = (still_more_path
                        && is_builtin
                        && super::signature_utility::SignatureUtility::ReturnType.spells(base.decl_name.as_ref())
                        && args.len() == 1)
                        .then(|| args[0]);
                    let identity = self
                        .dispatch
                        .type_slot_for(
                            base.canonical_id.clone(),
                            base.owner,
                            base.decl_name.clone(),
                        );
                    let args_clone = Arc::clone(args.as_arc());
                    drop(data);
                    if let Some(callee_arg) = flow_member_arg {
                        if let Some(member_node) = self
                            .dispatch
                            .flow_return_member_read(callee_arg, &path[index])
                        {
                            let member_node = match member_node {
                                super::flow_return::FlowMemberHop::Value(value) => value,
                                super::flow_return::FlowMemberHop::AbsentSurface(surface) => {
                                    // Resume ordinary apparent/index lookup using its exact
                                    // negative own-key fact, without consuming sibling values.
                                    current = surface;
                                    continue;
                                }
                            };
                            let edge_kind = match &path[index] {
                                PathSegment::Member(_) => OriginEdgeKind::ProjectMember,
                                PathSegment::Index(_) => OriginEdgeKind::ProjectIndex,
                            };
                            crate::semantic_query_memo::record_origin_edge!(
                                self.graph(),
                                member_node,
                                edge_kind,
                                Arc::from([current]),
                                match &path[index] {
                                    PathSegment::Index(ix) => OriginMeta::Index(ix.clone()),
                                    PathSegment::Member(key) => OriginMeta::ProjectedMember {
                                        key: key.clone(),
                                        provenance: verter_audit::MemberEdgeProvenance::PathProjection,
                                    },
                                },
                                self.fence.clone(),
                            );
                            current = member_node;
                            index += 1;
                            self.record_intermediate(Some(current));
                            continue;
                        }
                    }
                    // Intermediate-hop demand
                    // demotion (the spec). An InstantiationRef
                    // unwrapped with a path segment still pending is
                    // an INTERMEDIATE hop — dispatch under
                    // `structural_transit()` so the body lowers in
                    // transit demand and nested `keyof` / `Mapped`
                    // operators carrier-stop without reifying their
                    // members. The terminal unwrap (no more segments,
                    // walker about to return `current`) keeps the
                    // caller's mode under `published(self.mode)` so a
                    // genuine terminal `Mapped`/`KeyOf` prop still
                    // reduces.
                    //
                    // The previous "upgrade Navigate→Expanded" rule
                    // was wrong on two axes: it only fired for Navigate
                    // callers (Expanded intermediate hops kept
                    // `published(Expanded)` and reified) and it
                    // *upgraded* rather than *demoted* — the root
                    // cause of the ChatMessages `outputSchema|execute`
                    // 62-edge leak in `compute_evaluated_types`.
                    let unwrap_context = if still_more_path {
                        self.context
                            .into_structural_transit_with_mode(ProjectionMode::Navigate)
                    } else {
                        self.context_from_template(
                            crate::semantic_query::ProjectionReductionContext::published(
                                self.mode(),
                            ),
                        )
                    };
                    let inst_context = self
                        .dispatch
                        .instantiate_context_for(&identity.defining_canonical, unwrap_context);
                    return Some(HopRead {
                        key: WalkNeed::Query(SemanticQueryKey::Instantiate(
                            crate::semantic_query::InstantiateKey::new(
                                identity,
                                args_clone,
                                inst_context,
                            ),
                        )),
                        resume: HopResume {
                            current,
                            path: path.clone(),
                            index,
                            arm_read,
                            site: HopSite::Declaration,
                        },
                    });
                }
                SemanticNodeData::Tuple { elements, .. } => {
                    // Tuple slot projection. A literal integer position
                    // projects element `i`'s VALUE type — the label is
                    // dropped by construction (only `element.value`
                    // flows), and an optional slot widens to
                    // `value | undefined` (the slot type TS reports for
                    // optional tuple elements). The broad `number` key
                    // projects the union of every element's contribution
                    // (optional slots contribute `undefined`, a rest
                    // element contributes its array ELEMENT type). On a
                    // rest-bearing tuple, a position before the rest start
                    // resolves exactly and one at or past it reads every
                    // element from the rest start on (the rest may be
                    // empty). `length` is the tuple's possible lengths;
                    // any other key is a member of the tuple's apparent
                    // `Array`.
                    let elements = elements.share();
                    drop(data);
                    let member = self.dispatch.apparent_member_name(segment);
                    if member.as_deref() == Some("length") {
                        let length = self.dispatch.tuple_length(&elements);
                        let (edge_kind, meta) = match segment {
                            PathSegment::Index(ix) => {
                                (OriginEdgeKind::ProjectIndex, OriginMeta::Index(ix.clone()))
                            }
                            PathSegment::Member(key) => (
                                OriginEdgeKind::ProjectMember,
                                OriginMeta::ProjectedMember {
                                    key: key.clone(),
                                    provenance: verter_audit::MemberEdgeProvenance::PathProjection,
                                },
                            ),
                        };
                        crate::semantic_query_memo::record_origin_edge!(
                            self.graph(),
                            length,
                            edge_kind,
                            Arc::from(vec![current].into_boxed_slice()),
                            meta,
                            self.fence.clone(),
                        );
                        current = length;
                        index += 1;
                        self.record_intermediate(Some(current));
                        continue;
                    }
                    if member.is_some() {
                        match self.wrapper_hop(
                            current,
                            path,
                            index,
                            arm_read,
                            WrapperUse::Member,
                            results,
                        ) {
                            HopFlow::Next(surface, _) => {
                                current = surface;
                                continue;
                            }
                            HopFlow::Stop => return None,
                            HopFlow::Read(read) => return Some(*read),
                        }
                    }
                    match self.tuple_index_hop(current, path, index, arm_read, None, results) {
                        HopFlow::Next(next, at) => {
                            current = next;
                            index = at;
                        }
                        HopFlow::Stop => return None,
                        HopFlow::Read(read) => return Some(*read),
                    }
                }
                SemanticNodeData::Array { .. } => {
                    // Array indexed access: any numeric demand — a
                    // literal position or the broad `number` key —
                    // projects the element type; any other key is a
                    // member of the apparent `Array` (`length`, `map`).
                    drop(data);
                    if self.dispatch.apparent_member_name(segment).is_some() {
                        match self.wrapper_hop(
                            current,
                            path,
                            index,
                            arm_read,
                            WrapperUse::Member,
                            results,
                        ) {
                            HopFlow::Next(surface, _) => {
                                current = surface;
                                continue;
                            }
                            HopFlow::Stop => return None,
                            HopFlow::Read(read) => return Some(*read),
                        }
                    }
                    match self.array_index_hop(current, path, index, arm_read, None, results) {
                        HopFlow::Next(next, at) => {
                            current = next;
                            index = at;
                        }
                        HopFlow::Stop => return None,
                        HopFlow::Read(read) => return Some(*read),
                    }
                }
                // Unresolved-reference carriers reached MID-WALK (behind an
                // alias / placeholder / instantiation body, not as the
                // top-level query subject) RE-ENTER the SAME shared
                // `resolve_carrier_subject_node` normalization the canonical
                // query entry + the shallow-synthesis worklist use — then
                // continue the walk from the resolved node. The top-level entry
                // normalization alone cannot reach a carrier buried behind a
                // body; this is its in-walk counterpart. NO walker-local
                // resolver. A carrier that does not resolve (normalization
                // returns it unchanged) keeps the terminal `Opaque(Miss)`
                // fallback below.
                SemanticNodeData::BareRef(_) | SemanticNodeData::ImportType(_) => {
                    drop(data);
                    // Each read the resolution names is the hop's, the
                    // resolution and its observation retained.
                    let context = self.context_from_template(
                        crate::semantic_query::ProjectionReductionContext::published(self.mode()),
                    );
                    let resolved = match self.begin_carrier(current, context) {
                        Ok(resolved) => resolved,
                        Err(pending) => {
                            let (key, read, observed) = *pending;
                            return Some(HopRead {
                                key: WalkNeed::Query(key),
                                resume: HopResume {
                                    current,
                                    path: path.clone(),
                                    index,
                                    arm_read,
                                    site: HopSite::Carrier {
                                        read,
                                        observed,
                                        at: CarrierAt::Hop,
                                    },
                                },
                            });
                        }
                    };
                    if resolved == current {
                        // Genuinely-unresolvable carrier — honest terminal miss.
                        results.push(self.opaque_miss());
                        return None;
                    }
                    current = resolved;
                }
                // A callable carries no members of its own, but a value of
                // that type exposes the members of the ambient
                // callable-function interface — that is where `.call` /
                // `.apply` / `.bind` live. Widen to the APPARENT type and
                // re-process the same segment against that surface. The
                // widening is owned by the `ApparentType` family; the walker
                // never looks an ambient symbol up itself. An unproduced
                // apparent surface (no registered ambient corpus, a rootless
                // callable with no lexical demand site on the stack) keeps
                // the terminal `Opaque(Miss)` below.
                SemanticNodeData::Signature { .. } | SemanticNodeData::DeferredCallable(_) => {
                    drop(data);
                    // The apparent type is a declinable probe: a frame need
                    // could not keep a failed probe's partiality inside its
                    // observation, so it is read in place.
                    match self.dispatch.apparent_type_of(current) {
                        Some(apparent) if apparent != current => {
                            current = apparent;
                            continue;
                        }
                        _ => {
                            results.push(self.opaque_miss());
                            return None;
                        }
                    }
                }
                SemanticNodeData::Primitive(PrimitiveKind::Never) => {
                    // The empty type absorbs every remaining projection hop.
                    results.push(current);
                    return None;
                }
                // A primitive's members are its apparent wrapper's
                // (`string['length']` is `String['length']`, `number`),
                // read with the same segment.
                SemanticNodeData::Primitive(_)
                | SemanticNodeData::Literal(_)
                | SemanticNodeData::TemplateLiteral { .. }
                    if self.dispatch.apparent_wrapper_of(current).is_some() =>
                {
                    drop(data);
                    match self.wrapper_hop(
                        current,
                        path,
                        index,
                        arm_read,
                        WrapperUse::DistinctMember,
                        results,
                    ) {
                        HopFlow::Next(surface, _) => {
                            current = surface;
                            continue;
                        }
                        HopFlow::Stop => return None,
                        HopFlow::Read(read) => return Some(*read),
                    }
                }
                SemanticNodeData::Primitive(_)
                | SemanticNodeData::Literal(_)
                | SemanticNodeData::Opaque(_)
                | SemanticNodeData::TemplateLiteral { .. }
                | SemanticNodeData::TypeParam { .. }
                | SemanticNodeData::Infer { .. }
                | SemanticNodeData::InferRef { .. }
                // Raw-fallback / constructor / synthetic-binding carriers
                // cannot be path-navigated as-is and have no head-resolution
                // rail. Return Opaque(Miss).
                | SemanticNodeData::RawFallback { .. }
                | SemanticNodeData::SyntheticBinding { .. } => {
                    // Can't descend further through generic path-walk —
                    // template-literal relation matching is its own
                    // path-walker semantic work. The shell carriers exist
                    // so the graph publishes these shapes first-class;
                    // deeper projection is not yet wired. Return
                    // Opaque(Miss).
                    results.push(self.opaque_miss());
                    return None;
                }
            }
        }
        match self.begin_terminal(current, path, index, arm_read) {
            Ok(terminal) => {
                results.push(terminal);
                None
            }
            Err(read) => Some(*read),
        }
    }

    /// A hop standing at a mapped type: its homomorphic container's
    /// mapping (read first, unless `resumed` says the hop resumes past it),
    /// then the selected key's narrowing or the whole mapped surface. Each
    /// read it names stops the hop there ([`HopSite::MappedSource`],
    /// [`HopSite::MappedHomomorphic`], [`HopSite::MappedKey`],
    /// [`HopSite::MappedValue`], [`HopSite::MappedWhole`]).
    #[allow(clippy::too_many_arguments)]
    fn mapped_hop(
        &mut self,
        current: SemanticNodeId,
        source: &SemanticNodeId,
        mapper: &crate::semantic_query::MapperKey,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        arm_read: Option<ArmRead>,
        resumed: MappedResume,
        results: &mut Vec<SemanticNodeId>,
    ) -> HopFlow {
        // Homomorphic arrays and tuples carry element layout and
        // optionality; their owner maps the container before a
        // selected element is read as an ordinary tuple/array hop. The
        // source's carrier chain is resolved first, as the hop's own
        // sub-continuation ([`Self::mapped_source_hop`]); the mapping
        // is then the hop's read, and resumed with it, the hop goes on at
        // the mapping, or past this check when it maps to itself.
        if matches!(resumed, MappedResume::Fresh)
            && mapper.over_type_variable
            && mapper.name_remap.is_none()
        {
            let step = self.dispatch.begin_source_carrier_read(
                *source,
                self.context
                    .into_structural_transit_with_mode(ProjectionMode::Navigate),
            );
            return self.mapped_source_hop(
                step,
                current,
                MappedSourceUse::Homomorphic,
                (*source, mapper),
                path,
                index,
                arm_read,
                results,
            );
        }
        // Operator-level Mapped narrowing: when the walker
        // has a literal key segment and the mapper has no
        // name remap, close the selected key directly
        // rather than dispatching whole-surface MappedType
        // resolution (which would enumerate every key in
        // the source surface and materialise per-key —
        // path-imprecise: produces sibling key
        // contributions the caller never requested). The
        // per-key value splits by mapper kind: an Identity
        // mapper dispatches `source[K]` through the shared
        // `IndexedAccess` query (its `value_expr` may be
        // the builtin utilities' lazy `Opaque(Miss)`
        // placeholder — never substituted into); a
        // Computed mapper substitutes K = Literal(name)
        // into `mapper.value_expr` and evaluates it.
        //
        // The narrowing requires:
        // 1. A remaining segment we can convert to a
        //    literal name (Member, Index::String,
        //    Index::Number, or Index::TypeNode that
        //    normalises to a literal).
        // 2. `mapper.name_remap.is_none()` — when the
        //    mapper has `as <expr>`, the iteration key
        //    is NOT the post-remap surface name; mapping
        //    back requires the whole-surface enumeration.
        // 3. Soundness: the literal name MUST be admitted
        //    by the mapper's key domain. If the source
        //    surface enumerates and the literal is NOT in
        //    its member set, OR the key space enumerates
        //    and the literal is NOT in its enumerated key
        //    set, the narrowing is unsound — substituting
        //    a non-admissible key into a non-`T[K]` value
        //    expression would synthesise a value type
        //    (e.g. `string`) for a key that the mapped
        //    surface does NOT contain. Such cases fall
        //    through to the whole-surface fallback, which
        //    produces the correct Object miss via the
        //    bounded enumerated surface.
        // A hop resumed past its key-domain tiers carries the literal key
        // it normalized and what the tiers decided; neither is read again,
        // nor the remapped-key narrowing that precedes them.
        let (resumed_subject, resumed_key, resumed_tiers) = match resumed {
            MappedResume::Admission { subject, key } => (
                Some(subject),
                Some(key),
                Some(MappedKeyAdmission::Undecided),
            ),
            MappedResume::KeySpace { admitted, key } => (
                None,
                Some(key),
                Some(if admitted {
                    MappedKeyAdmission::Admitted
                } else {
                    MappedKeyAdmission::Undecided
                }),
            ),
            MappedResume::Fresh | MappedResume::PastHomomorphic => (None, None, None),
        };
        let next_index = index;
        let next_segment = path.get(next_index);
        // Carry both the literal *value* (string text or
        // numeric value) AND its key-domain kind through
        // narrowing. At substitution time we intern
        // `LiteralValue::String(...)` vs `LiteralValue::Number(...)`
        // based on the kind — TypeScript indexed access
        // `M['1']` (string literal) and `M[1]` (number
        // literal) are semantically distinct keys, and any
        // value expression that depends on `K` (identity
        // mapping `K`, conditional `K extends ...`, etc.)
        // must substitute the correctly-typed literal.
        //
        // The admission tier (Tier 3 primitive-domain
        // check) reads the same kind discriminator so a
        // numeric segment is admitted only by a number-
        // domain key_space and vice versa.
        // The string-domain flag is read only by the structural tiers,
        // which a resumed admission does not run.
        let (literal_key, segment_is_string_domain): (Option<LiteralKey>, bool) = if let Some(key) =
            resumed_key
        {
            (Some(key), false)
        } else {
            match next_segment {
                Some(PathSegment::Member(crate::semantic_query::PropertyKey::String(name))) => {
                    (Some(LiteralKey::String(name.clone())), true)
                }
                Some(PathSegment::Member(crate::semantic_query::PropertyKey::Number(number))) => {
                    (Some(LiteralKey::Number(number.get() as f64)), false)
                }
                Some(PathSegment::Member(crate::semantic_query::PropertyKey::UniqueSymbol(_))) => {
                    (None, false)
                }
                Some(PathSegment::Index(IndexKey::String(s))) => {
                    (Some(LiteralKey::String(s.clone())), true)
                }
                Some(PathSegment::Index(IndexKey::Number(n))) => {
                    // Integer-convention recovery.
                    //
                    // Every `IndexKey::Number` producer
                    // (`lower::shallow_lower_type_expr`,
                    // `evaluate::normalized_index_key_node`,
                    // the substitution walk's index-key rebuild)
                    // folds through the bounded
                    // `build::integer_convention_index_key`
                    // predicate, which admits an integer
                    // only when it equals its source f64
                    // exactly. The integer→float cast here
                    // is therefore VALUE- and
                    // CANONICAL-NAME-exact: the recovered
                    // f64 compares equal to the original
                    // literal and spells the same canonical
                    // `js_number_to_string` name (the one
                    // admitted two-bit-pattern value, -0.0,
                    // recovers as +0.0 — same value, same
                    // name "0") — symmetric with
                    // `raise::raise_index_key_to_type_expr`'s
                    // `*number as f64` raise.
                    //
                    // Numeric indices outside the bound
                    // (`Foo[1.5]`, `Foo[1e21]`, big integers
                    // with divergent shortest-round-trip
                    // spellings) never reach this arm — the
                    // producer predicate routes them through
                    // `IndexKey::Computed` instead,
                    // preserving full f64 precision via the
                    // SemanticNodeId reference.
                    (Some(LiteralKey::Number(n.get() as f64)), false)
                }
                Some(PathSegment::Index(IndexKey::UniqueSymbol(_))) => (None, false),
                Some(PathSegment::Index(IndexKey::Computed(node))) => {
                    match self.dispatch.normalized_index_key_node(*node) {
                        IndexKey::String(text) => (Some(LiteralKey::String(text.clone())), true),
                        IndexKey::Number(number) => {
                            // `normalized_index_key_node`
                            // folds through the bounded
                            // `integer_convention_index_key`
                            // predicate (integer == source
                            // f64 exactly), not the
                            // bit-pattern. Recover the f64
                            // by direct integer→float cast.
                            (Some(LiteralKey::Number(number.get() as f64)), false)
                        }
                        IndexKey::UniqueSymbol(_) => (None, false),
                        IndexKey::Computed(resolved) => {
                            // `normalized_index_key_node`
                            // returns `IndexKey::Number(i64)`
                            // ONLY when the integer's `Display`
                            // IS the literal's canonical
                            // `js_number_to_string` spelling.
                            // Non-integer literals (`Foo[1.5]`),
                            // exponent-regime literals, and
                            // integral literals with divergent
                            // shortest-round-trip spellings
                            // (`Foo[4611686018427387904]`)
                            // fall through to this
                            // `TypeNode(_)` arm, even though
                            // they ARE concrete numeric
                            // literals at the graph level.
                            //
                            // Recover the f64 literal directly
                            // from the resolved node's data so
                            // the Mapped narrowing can perform
                            // the `K = Literal(Number(f))`
                            // substitution for primitive
                            // `number`-domain key spaces
                            // (`{ [K in number]: K }[1.5]`).
                            // Mirrors the `LiteralValue::String`
                            // recovery path implicit in the
                            // `IndexKey::String` arm above.
                            match self.graph().node_data(resolved).as_deref() {
                                Some(SemanticNodeData::Literal(
                                    crate::semantic_query::LiteralValue::Number(n),
                                )) => (Some(LiteralKey::Number(*n)), false),
                                Some(SemanticNodeData::Literal(
                                    crate::semantic_query::LiteralValue::String(s),
                                )) => (
                                    Some(LiteralKey::String(verter_type_expr::OwnedStr::from(
                                        s.as_str(),
                                    ))),
                                    true,
                                ),
                                _ => (None, false),
                            }
                        }
                    }
                }
                None => (None, false),
            }
        };
        // Remapping mapper ⇒ key-domain PREIMAGE narrowing.
        //
        // With an `as <expr>` clause the demanded segment is
        // a PRODUCED surface name, not an iteration key, so
        // the three-tier iteration-key admission below cannot
        // decide it. The coarse alternative — whole-surface
        // `MappedType` resolution — forces EVERY surviving
        // key's value operand to answer a ONE-key demand,
        // which is exactly the key-scaled work a single-key
        // projection must not do.
        //
        // Instead invert the remap. The key domain enumerates
        // under the shared `structural_transit` keyspace
        // enumerator (names only, no per-member value edges),
        // and the remap substitutes into `mapper.name_remap`
        // — never `mapper.value_expr`. So every iteration key
        // that does not produce the demanded name, INCLUDING
        // every remap-dropped key, is eliminated without a
        // single value substitution, evaluate walk,
        // `Instantiate` dispatch, or per-K materialiser call.
        // Only the producing keys are forced; several
        // producers of one name union their values exactly as
        // `build_mapped_type` folds duplicate produced names.
        //
        // Declines (falls through to the whole-surface
        // fallback) only when the preimage is UNDECIDABLE —
        // open / unknown key domain (the L1 carrier-stop
        // stays authoritative), unenumerable key space, or
        // any `DeferCarrier` remap.
        //
        // An EMPTY preimage is not a decline: over a closed
        // key domain it PROVES no iteration key produces the
        // demanded name, so the narrowing reports
        // `ProvenAbsent` and the walker publishes its
        // key-absent sentinel directly below — the same
        // answer the coarse path reaches, without forcing
        // any surviving key's value operand to get there.
        if mapper.name_remap.is_some() && resumed_tiers.is_none() {
            let narrowing = self.narrow_remapped_mapped_key(*source, mapper, literal_key.as_ref());
            if matches!(narrowing, Some(RemappedKeyNarrowing::ProvenAbsent)) {
                // The closed key domain proved the demanded
                // produced name does not exist. Publish the
                // walker's key-absent sentinel — the SAME answer
                // the whole-surface route reaches — without
                // forcing any surviving key's value operand.
                results.push(self.opaque_miss());
                return HopFlow::Stop;
            }
            if let Some(RemappedKeyNarrowing::Value(narrowed)) = narrowing {
                let edge_kind = match next_segment.expect("literal_key implies a segment") {
                    PathSegment::Member(_) => OriginEdgeKind::ProjectMember,
                    PathSegment::Index(_) => OriginEdgeKind::ProjectIndex,
                };
                crate::semantic_query_memo::record_origin_edge!(
                    self.graph(),
                    narrowed,
                    edge_kind,
                    Arc::from(vec![current, *source, mapper.key_space].into_boxed_slice(),),
                    match next_segment.expect("literal_key implies a segment") {
                        PathSegment::Member(member_key) => OriginMeta::ProjectedMember {
                            key: member_key.clone(),
                            provenance: verter_audit::MemberEdgeProvenance::PathProjection,
                        },
                        PathSegment::Index(ix) => OriginMeta::Index(ix.clone()),
                    },
                    self.fence.clone(),
                );
                self.record_intermediate(Some(narrowed));
                return HopFlow::Next(narrowed, index + 1);
            }
        }
        // Path-precise key-domain admission. Three-tier
        // check, applied only when we have a literal_name
        // (without a literal we cannot perform the K =
        // Literal(name) substitution at all):
        //
        //   1. If the source surface is an enumerable
        //      Object, its member names ARE the iteration
        //      keys — admit iff the literal is present.
        //   2. Otherwise, if `key_space` enumerates (string
        //      literal union, keyof of an Object, …), admit
        //      iff the literal is in the enumerated set.
        //   3. Otherwise, if `key_space` is a non-enumerable
        //      primitive (`string`, `number`, `any`,
        //      `unknown`, or a union of these), admit iff
        //      the primitive's domain accepts the segment's
        //      domain — `Record<string, V>['foo']`,
        //      `Record<number, V>[1]`, etc. Without this
        //      tier, the coarse Mapped path re-interns the
        //      same shell and the walker fails to consume
        //      the segment, breaking idiomatic indexed
        //      access into primitive-keyed maps.
        //
        // `None` from the chain means the key domain is
        // genuinely undecidable (e.g. an unresolved generic
        // bound) — fall back to the coarse path which
        // produces a deferred shell re-dispatched once the
        // domain becomes enumerable.
        let structural_tiers = |key: &LiteralKey| -> Option<MappedKeyAdmission> {
            // For Tier 1/2 enumerable lookups, both string
            // and numeric segments compare against textual
            // member names — TypeScript Object members are
            // string-keyed at the type level (numeric
            // indices coerce to their string form, so
            // `{ '1': X }[1]` matches member `"1"`).
            //
            // The numeric needle is the canonical
            // `js_number_to_string` spelling — the SAME
            // single canonicalizer the key-domain
            // enumeration and the non-emitting membership
            // predicate publish/compare with. The f64
            // `Display` form diverges in both exponent
            // regimes (`1e21` vs `"1e+21"`, `0.0000001` vs
            // `"1e-7"`) and would miss members published
            // under their canonical names.
            let needle_key = match key {
                LiteralKey::String(s) => {
                    crate::semantic_query::PropertyKey::String(verter_type_expr::OwnedStr::from(s))
                }
                LiteralKey::Number(n) => crate::semantic_query::PropertyKey::from_js_number(*n),
            };
            // Tier 1: source surface is an enumerable Object.
            //
            // This tier reads the SOURCE's member list, so it is
            // sound only where the source's member names really
            // ARE the mapper's iteration keys — the homomorphic
            // `[K in keyof Src]` shape. A mapper whose key space
            // is INDEPENDENT of the source iterates its own key
            // set and produces a surface that is neither a subset
            // nor a superset of the source's members, so source
            // membership is evidence about the mapped surface in
            // NEITHER direction. Both verdicts below are therefore
            // gated on it; a non-homomorphic mapper falls through
            // to the key-space tiers, which consult the key space
            // itself.
            //
            // Public-keyspace admission: `M[K]` mapped narrowing over
            // a class admits only PUBLIC member names (a mapped type
            // iterates `keyof`, which excludes protected/private).
            // A non-public member name is not an admissible key, so
            // it must not narrow to that member's value.
            if let Some(SemanticNodeData::Object(view)) = self.graph().node_data(*source).as_deref()
            {
                let homomorphic_over_source = matches!(
                    self.graph().node_data(mapper.key_space).as_deref(),
                    Some(SemanticNodeData::KeyOf { base }) if *base == *source
                );
                match view.project_known_key(&needle_key) {
                    crate::semantic_query::SurfaceKeyProjection::Exact(member) => {
                        // Admit only a PUBLIC member of a source the
                        // key space actually iterates. A non-public
                        // member is refused, but its refusal is not a
                        // structural proof that the mapped surface
                        // lacks the name — the member exists, it is
                        // only excluded from `keyof`. Likewise a
                        // member of a source the key space does not
                        // iterate says nothing either way. Both stay
                        // `Undecided`, so the coarse path keeps
                        // owning those answers exactly as it does
                        // today — admitting one would narrow to a
                        // member value the mapped type may not have.
                        if homomorphic_over_source && member.visibility.is_public() {
                            return Some(MappedKeyAdmission::Admitted);
                        }
                        return Some(MappedKeyAdmission::Undecided);
                    }
                    crate::semantic_query::SurfaceKeyProjection::AbsentProven => {
                        // Absent from the SOURCE surface. That
                        // proves absence from the MAPPED surface
                        // only when TWO things hold.
                        //
                        // First, the key domain must be derived
                        // from the source — the homomorphic
                        // `[K in keyof Src]` shape checked above.
                        // An independent key space (`[K in 1e21]`
                        // over an unrelated source) produces keys
                        // the source never had, so a source miss
                        // says nothing about it.
                        //
                        // Second, the source's own key domain
                        // must be CLOSED
                        // (`SurfaceView::key_domain_is_closed`,
                        // which owns the full definition).
                        // `project_known_key` decides membership
                        // against the explicit `members` list and
                        // only against keys it can NAME, so its
                        // negative verdict is one-sided twice
                        // over: an INDEX SIGNATURE supplies keys
                        // that are on no member list at all (on
                        // `{ a: string; [k: string]: string }` the
                        // name `b` is neither a member nor
                        // absent), and an unfolded COMPUTED member
                        // key is a key the surface HAS but cannot
                        // name (`{ [E.A]: number }` answers
                        // `AbsentProven` for `"alpha"`, the very
                        // name it produces). Either leaves the
                        // domain open, and an open domain never
                        // refutes a key — the same one-sidedness
                        // the primitive tier below documents.
                        // Missing members are positive evidence
                        // only.
                        //
                        // Either way it stays `Undecided` and the
                        // coarse path owns the answer.
                        return Some(if homomorphic_over_source && view.key_domain_is_closed() {
                            MappedKeyAdmission::AbsentProven
                        } else {
                            MappedKeyAdmission::Undecided
                        });
                    }
                }
            }
            // Tier 2: **non-emitting** key-domain
            // membership predicate.
            //
            // The enumeration-based admission would call
            // `key_names_from_keyspace_node` here — which
            // routes through `evaluate_deferred_semantic_node`
            // and `key_names_from_base_node`, both
            // emitting one `ProjectMember` edge per
            // enumerated key (via the `build_key_of` /
            // `build_mapped_type` publication loop). That
            // would emit the entire keyspace just to test
            // membership of ONE segment.
            //
            // The non-emitting predicate decides admission
            // structurally without `evaluate_deferred_*`
            // and without `Instantiate` round-trips. When
            // it cannot decide (`None`), the walker falls
            // through to Tier 3 (primitive keyspace) or
            // accepts the unresolved carrier — NEVER
            // enumerating to prove membership.
            if let Some(admits) = self
                .dispatch
                .keyspace_admits_literal_non_emitting(mapper.key_space, &needle_key)
            {
                // Both verdicts are structural PROOFS (see the
                // predicate's soundness contract): `true` admits,
                // `false` refutes.
                return Some(if admits {
                    MappedKeyAdmission::Admitted
                } else {
                    MappedKeyAdmission::AbsentProven
                });
            }
            None
        };
        // Tier 3: key_space is a non-enumerable primitive whose domain
        // admits the segment, its evaluation the hop's own
        // sub-continuation ([`Self::mapped_keyspace_hop`]).
        //
        // This tier is one-sided. `true` proves the primitive domain
        // accepts the segment; `false` is the catch-all for "the keyspace
        // is not a primitive at all", which is the tier failing to APPLY,
        // not a proof of absence. Only `true` decides here — everything
        // else stays `Undecided` and keeps the coarse path's answer.
        let mut key_admission: MappedKeyAdmission = match (resumed_tiers, literal_key.as_ref()) {
            (Some(resumed), _) => resumed,
            (None, None) => MappedKeyAdmission::Undecided,
            (None, Some(key)) => match structural_tiers(key) {
                Some(decided) => decided,
                None => {
                    let step = self
                        .dispatch
                        .begin_keyspace_admission(mapper.key_space, segment_is_string_domain);
                    return self.mapped_keyspace_hop(
                        step,
                        current,
                        (*source, mapper),
                        key.clone(),
                        path,
                        index,
                        arm_read,
                        results,
                    );
                }
            },
        };
        // A named member of a homomorphic dictionary still belongs
        // to its constraint. Resolve only the source's shallow
        // surface when non-emitting admission cannot decide it.
        if matches!(key_admission, MappedKeyAdmission::Undecided)
            && mapper.name_remap.is_none()
            && matches!(self.graph().node_data(mapper.key_space).as_deref(),
                Some(SemanticNodeData::KeyOf { base }) if *base == *source)
        {
            if let Some(literal_key) = literal_key.as_ref() {
                // The source's carrier chain is the hop's own
                // sub-continuation; resumed with the subject it settles
                // on, the hop decides the admission from it.
                let subject = match resumed_subject {
                    Some(subject) => subject,
                    None => {
                        let step = self.dispatch.begin_source_carrier_read(
                            *source,
                            self.context
                                .into_structural_transit_with_mode(ProjectionMode::Shallow),
                        );
                        return self.mapped_source_hop(
                            step,
                            current,
                            MappedSourceUse::Admission(literal_key.clone()),
                            (*source, mapper),
                            path,
                            index,
                            arm_read,
                            results,
                        );
                    }
                };
                let needle = match literal_key {
                    LiteralKey::String(name) => PropertyKey::string_literal(name.as_ref()),
                    LiteralKey::Number(number) => PropertyKey::from_js_number(*number),
                };
                if let Some(admits) = self
                    .dispatch
                    .base_member_admission_non_emitting(subject, &needle)
                {
                    key_admission = if admits {
                        MappedKeyAdmission::Admitted
                    } else {
                        MappedKeyAdmission::AbsentProven
                    };
                }
            }
        }
        // A CLOSED key domain that provably does not contain the
        // demanded literal has already answered the demand: the
        // member is absent, and the key-absent sentinel is the
        // answer whichever route reaches it. Publish it here.
        //
        // The coarse alternative resolves the WHOLE mapped
        // surface — forcing every SURVIVING key's value operand,
        // so the cost scales with the source's WIDTH — builds an
        // `Object`, and then projects the absent member off it to
        // reach the identical miss. That is the key-scaled
        // full-enumeration work a single-key projection must not
        // do, and none of it can change the answer.
        //
        // Gated on a NON-remapping mapper: under an `as` clause
        // the demanded segment is a PRODUCED name and this
        // admission decides ITERATION-key membership, which says
        // nothing about the produced surface. The remapping rail
        // proves its own absence through the preimage above
        // (`RemappedKeyNarrowing::ProvenAbsent`).
        if mapper.name_remap.is_none() && matches!(key_admission, MappedKeyAdmission::AbsentProven)
        {
            results.push(self.opaque_miss());
            return HopFlow::Stop;
        }
        let nonliteral_key_arg = if literal_key.is_none() && mapper.name_remap.is_none() {
            match next_segment {
                Some(PathSegment::Index(key)) => self
                    .dispatch
                    .mapped_nonliteral_index_argument(mapper.key_space, key),
                Some(PathSegment::Member(crate::semantic_query::PropertyKey::UniqueSymbol(
                    identity,
                ))) => self.dispatch.mapped_nonliteral_index_argument(
                    mapper.key_space,
                    &IndexKey::UniqueSymbol(identity.clone()),
                ),
                _ => None,
            }
        } else {
            None
        };
        let can_narrow = literal_key.is_some()
            && mapper.name_remap.is_none()
            && matches!(key_admission, MappedKeyAdmission::Admitted);
        if can_narrow || nonliteral_key_arg.is_some() {
            let key_arg = if let Some(key_arg) = nonliteral_key_arg {
                key_arg
            } else {
                // Preserve the admitted literal's kind when binding
                // K: a numeric key substitutes its number, not text.
                let literal = match literal_key.expect("literal admission checked above") {
                    LiteralKey::String(text) => {
                        crate::semantic_query::LiteralValue::String(text.as_ref().to_string())
                    }
                    LiteralKey::Number(number) => {
                        crate::semantic_query::LiteralValue::Number(number)
                    }
                };
                self.graph().intern_node(SemanticNodeData::Literal(literal))
            };
            // An Identity mapper's per-key value IS
            // `source[K]` by definition — dispatch it
            // through the shared `IndexedAccess` query
            // rather than substituting into
            // `mapper.value_expr`. A builtin utility's
            // Identity mapper carries the lazy
            // `Opaque(Miss)` value placeholder (the build
            // fast-path reads source member values and
            // never the placeholder); substituting into
            // that placeholder forges `Opaque(Miss)` at
            // the projection terminal for an EXISTING,
            // admitted member — indistinguishable from
            // the walker's key-absent sentinel, which is
            // exactly what the union-index distribution's
            // per-arm abort rule classifies on. The
            // sentinel discipline this preserves:
            // `Opaque(Miss)` at a per-key terminal
            // uniquely means absent/unresolvable.
            let value = if matches!(mapper.kind, crate::semantic_query::MapperKind::Identity) {
                let source = *source;
                // Removing optionality consumes the authored
                // value before a member read adds absence. This
                // preserves explicit undefined in exact mode.
                // An accessor's stored member is its accessor
                // function: its value is read through the key.
                let stored = (mapper.optionality == crate::semantic_query::OptionalityMod::Remove)
                    .then(|| self.dispatch.mapped_source_member(source, key_arg))
                    .flatten()
                    .filter(|member| {
                        !matches!(
                            member.method_kind,
                            Some(
                                verter_type_expr::ObjectMethodKind::Get
                                    | verter_type_expr::ObjectMethodKind::Set
                            )
                        )
                    });
                if let Some(member) = stored {
                    member.value
                } else {
                    // The key's value is the hop's read; resumed with
                    // it, the hop finishes the key
                    // ([`Self::finish_mapped_key`]).
                    return HopFlow::Read(Box::new(HopRead {
                        key: WalkNeed::Query(SemanticQueryKey::IndexedAccess {
                            base: source,
                            index: IndexKey::Computed(key_arg),
                            mode: self.mode(),
                        }),
                        resume: HopResume {
                            current,
                            path: path.clone(),
                            index,
                            arm_read,
                            site: HopSite::MappedKey(Box::new(MappedKeyHop {
                                source,
                                mapper: mapper.clone(),
                                key_arg,
                            })),
                        },
                    }));
                }
            } else {
                // The shared selected-key substrate
                // (`materialize_selected_key_mapped_value_with_node`)
                // as the hop's own sub-continuation: the binder
                // substituted with the key, preserving String /
                // Number literal kind (`M[1]` keeps
                // `K = Literal::Number(1)`), then the value
                // evaluated as a mapped member's — substitute →
                // evaluate → Instantiate → **trailing Conditional
                // reduction**, which closes generic-helper
                // conditionals (`ExtendSlotWithPlan<TPlan, K>`-style)
                // to the realized `Function` instead of leaving a
                // Conditional carrier shell, the substituted
                // carrier kept on a stall so the free mapper binder
                // never leaks. A read the evaluation names stops
                // the hop with the evaluation retained
                // ([`HopSite::MappedValue`]).
                let step = self.dispatch.begin_selected_key_mapped_value(
                    mapper,
                    key_arg,
                    self.context_from_template(
                        crate::semantic_query::ProjectionReductionContext::published(self.mode()),
                    ),
                );
                return self.mapped_value_hop(
                    step,
                    current,
                    MappedKeyHop {
                        source: *source,
                        mapper: mapper.clone(),
                        key_arg,
                    },
                    path,
                    index,
                    arm_read,
                );
            };
            let value =
                self.finish_mapped_key(current, *source, mapper, key_arg, path, index, value);
            return HopFlow::Next(value, index + 1);
        }
        // Fallback: whole-surface MappedType resolution.
        // Used when narrowing is unsafe or not applicable:
        // - terminal hop with no remaining segment (caller
        //   requested the whole mapped surface),
        // - `mapper.name_remap` is set (post-remap surface
        //   name lookup is not 1:1 to iteration key),
        // - the next path segment is an unresolvable
        //   TypeNode index, or
        // - the key domain could not DECIDE the literal's
        //   membership (substituting an unadmitted key would
        //   forge a value type for a possibly non-existent
        //   member; the coarse path produces the correct
        //   Object miss instead). A domain that PROVED the
        //   literal absent never reaches here — it published
        //   the key-absent sentinel above.
        let mapped_mode = self.mode();
        HopFlow::Read(Box::new(HopRead {
            key: WalkNeed::Query(SemanticQueryKey::MappedType {
                source: *source,
                mapper: mapper.clone(),
                context: self.context_from_template(
                    crate::semantic_query::ProjectionReductionContext::published(mapped_mode),
                ),
            }),
            resume: HopResume {
                current,
                path: path.clone(),
                index,
                arm_read,
                site: HopSite::MappedWhole,
            },
        }))
    }

    /// A mapped hop whose source's carrier chain took `step`: the read
    /// the chain names, the chain retained ([`HopSite::MappedSource`]), or
    /// — the chain settled on its subject — the hop going on as `using`
    /// says: a homomorphic container mapped as a whole, any other source
    /// past that check; or the selected key's admission decided from the
    /// subject.
    #[allow(clippy::too_many_arguments)]
    fn mapped_source_hop(
        &mut self,
        step: super::build::SourceCarrierStep,
        current: SemanticNodeId,
        using: MappedSourceUse,
        (source, mapper): (SemanticNodeId, &crate::semantic_query::MapperKey),
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        arm_read: Option<ArmRead>,
        results: &mut Vec<SemanticNodeId>,
    ) -> HopFlow {
        let subject = match step {
            super::build::SourceCarrierStep::Read(key, read) => {
                return HopFlow::Read(Box::new(HopRead {
                    key: WalkNeed::Query(key),
                    resume: HopResume {
                        current,
                        path: path.clone(),
                        index,
                        arm_read,
                        site: HopSite::MappedSource(Box::new(MappedSourceHop {
                            read,
                            using,
                            source,
                            mapper: mapper.clone(),
                        })),
                    },
                }));
            }
            super::build::SourceCarrierStep::Done(subject) => subject,
        };
        let resumed = match using {
            MappedSourceUse::Homomorphic => {
                if matches!(
                    self.graph().node_data(subject).as_deref(),
                    Some(SemanticNodeData::Array { .. } | SemanticNodeData::Tuple { .. })
                ) {
                    return HopFlow::Read(Box::new(HopRead {
                        key: WalkNeed::Query(SemanticQueryKey::MappedType {
                            source,
                            mapper: mapper.clone(),
                            context: self.context,
                        }),
                        resume: HopResume {
                            current,
                            path: path.clone(),
                            index,
                            arm_read,
                            site: HopSite::MappedHomomorphic {
                                source,
                                mapper: Box::new(mapper.clone()),
                            },
                        },
                    }));
                }
                MappedResume::PastHomomorphic
            }
            MappedSourceUse::Admission(key) => MappedResume::Admission { subject, key },
        };
        self.mapped_hop(
            current, &source, mapper, path, index, arm_read, resumed, results,
        )
    }

    /// A mapped hop whose key space's admission check took `step`: the read
    /// its evaluation names, the check retained
    /// ([`HopSite::MappedKeySpace`]), or — decided — the hop going on from
    /// its key-domain tiers with that verdict.
    #[allow(clippy::too_many_arguments)]
    fn mapped_keyspace_hop(
        &mut self,
        step: super::build::KeySpaceAdmissionStep,
        current: SemanticNodeId,
        (source, mapper): (SemanticNodeId, &crate::semantic_query::MapperKey),
        key: LiteralKey,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        arm_read: Option<ArmRead>,
        results: &mut Vec<SemanticNodeId>,
    ) -> HopFlow {
        let admitted = match step {
            super::build::KeySpaceAdmissionStep::Read(read_key, read) => {
                return HopFlow::Read(Box::new(HopRead {
                    key: WalkNeed::Query(read_key),
                    resume: HopResume {
                        current,
                        path: path.clone(),
                        index,
                        arm_read,
                        site: HopSite::MappedKeySpace(Box::new(MappedKeySpaceHop {
                            read,
                            key,
                            source,
                            mapper: mapper.clone(),
                        })),
                    },
                }));
            }
            super::build::KeySpaceAdmissionStep::Done(admitted) => admitted,
        };
        self.mapped_hop(
            current,
            &source,
            mapper,
            path,
            index,
            arm_read,
            MappedResume::KeySpace { admitted, key },
            results,
        )
    }

    /// A mapped hop's selected key whose value's evaluation took `step`:
    /// the key finished over the evaluated value and the walk going on
    /// past it, or the read the evaluation names, the evaluation retained.
    fn mapped_value_hop(
        &mut self,
        step: super::evaluate::DeferredStep,
        current: SemanticNodeId,
        key: MappedKeyHop,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        arm_read: Option<ArmRead>,
    ) -> HopFlow {
        match step {
            super::evaluate::DeferredStep::Done(outcome) => {
                let value = outcome.into_active_query_build_node(self.dispatch);
                let MappedKeyHop {
                    source,
                    mapper,
                    key_arg,
                } = key;
                let value =
                    self.finish_mapped_key(current, source, &mapper, key_arg, path, index, value);
                HopFlow::Next(value, index + 1)
            }
            super::evaluate::DeferredStep::Read(read, evaluation) => {
                HopFlow::Read(Box::new(HopRead {
                    key: WalkNeed::Query(read),
                    resume: HopResume {
                        current,
                        path: path.clone(),
                        index,
                        arm_read,
                        site: HopSite::MappedValue {
                            evaluation,
                            key: Box::new(key),
                        },
                    },
                }))
            }
        }
    }

    /// Finish a mapped hop's selected key over its `value`: the key's
    /// member read under the mapper's optionality and the per-key edge
    /// `build_mapped_type` records, the key consumed. The key's value was
    /// computed where the hop stood, or read and delivered to it.
    #[allow(clippy::too_many_arguments)]
    fn finish_mapped_key(
        &mut self,
        current: SemanticNodeId,
        source: SemanticNodeId,
        mapper: &crate::semantic_query::MapperKey,
        key_arg: SemanticNodeId,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        value: SemanticNodeId,
    ) -> SemanticNodeId {
        let next_segment = path.get(index);
        let value = self.mapped_index_read(mapper, value, source, || {
            self.dispatch
                .mapped_source_member(source, key_arg)
                .map(|member| member.optional)
        });
        // Emit the per-key edge mirroring
        // `build_mapped_type`'s ProjectMember edge so
        // downstream origin-graph consumers see the
        // same per-key contribution.
        let edge_kind = match next_segment.expect("checked above") {
            PathSegment::Member(_) => OriginEdgeKind::ProjectMember,
            PathSegment::Index(_) => OriginEdgeKind::ProjectIndex,
        };
        crate::semantic_query_memo::record_origin_edge!(
            self.graph(),
            value,
            edge_kind,
            Arc::from(vec![current, source, mapper.key_space].into_boxed_slice()),
            match next_segment.expect("checked above") {
                PathSegment::Member(member_key) => OriginMeta::ProjectedMember {
                    key: member_key.clone(),
                    provenance: verter_audit::MemberEdgeProvenance::PathProjection,
                },
                PathSegment::Index(ix) => OriginMeta::Index(ix.clone()),
            },
            self.fence.clone(),
        );
        // Record the per-segment intermediate node —
        // the linear member-step backfill contract.
        self.record_intermediate(Some(value));
        value
    }

    /// Resume the hop `resume` holds with `value`, the answer to the read
    /// it named: the hop finishes from what it computed before the read and
    /// the step's remaining hops follow ([`Self::walk_hops`]).
    fn resume_hop(
        &mut self,
        resume: HopResume,
        value: QueryResult<SemanticNodeId>,
        frames: &mut Vec<WalkFrame>,
        results: &mut Vec<SemanticNodeId>,
    ) -> Option<HopRead> {
        let HopResume {
            mut current,
            path,
            mut index,
            arm_read,
            site,
        } = resume;
        match site {
            HopSite::Placeholder => {
                let expanded = match value {
                    QueryResult::Value(id) => id,
                    QueryResult::Recursive(id) => {
                        results.push(id);
                        return None;
                    }
                    QueryResult::Error(_) => {
                        results.push(self.opaque_miss());
                        return None;
                    }
                };
                if expanded == current {
                    results.push(self.opaque_miss());
                    return None;
                }
                current = expanded;
            }
            HopSite::Declaration => {
                let resolved = match value {
                    QueryResult::Value(id) => id,
                    QueryResult::Recursive(id) => {
                        results.push(id);
                        return None;
                    }
                    QueryResult::Error(_) => {
                        results.push(self.opaque_miss());
                        return None;
                    }
                };
                if resolved == current {
                    // A declaration with no body to read (a runtime
                    // nominal) reads a pending segment off its global
                    // interface; the reference itself is never the member
                    // it was asked for.
                    if index < path.len() {
                        match self.runtime_nominal_wrapper_read(current) {
                            Ok(surface) => current = surface,
                            Err(Some(pending)) => {
                                return Some(Self::wrapper_pending(
                                    current, path, index, arm_read, *pending,
                                ));
                            }
                            Err(None) => {
                                results.push(self.opaque_miss());
                                return None;
                            }
                        }
                    } else {
                        results.push(current);
                        return None;
                    }
                } else {
                    current = resolved;
                }
            }
            HopSite::KeyOf => {
                let QueryResult::Value(resolved) = value else {
                    results.push(self.opaque_miss());
                    return None;
                };
                if resolved == current {
                    results.push(current);
                    return None;
                }
                current = resolved;
            }
            HopSite::IndexedAccess {
                origin,
                object,
                index: ix,
            } => {
                let QueryResult::Value(resolved) = value else {
                    results.push(self.opaque_miss());
                    return None;
                };
                let resolved = self
                    .dispatch
                    .absent_read_answer(origin, resolved, object, &ix, self.context)
                    .unwrap_or(resolved);
                if resolved == current {
                    results.push(self.preserve_deferred_path(current, &path[index..]));
                    self.record_intermediate(None);
                    return None;
                }
                current = resolved;
            }
            HopSite::DeferredOperand { .. }
            | HopSite::MappedValue { .. }
            | HopSite::MappedSource(_)
            | HopSite::MappedKeySpace(_) => {
                unreachable!("a deferred evaluation's read is delivered to it")
            }
            HopSite::ConditionalTrue {
                check,
                extends,
                distributive,
                false_key,
            } => {
                return Some(HopRead {
                    key: WalkNeed::Query(*false_key),
                    resume: HopResume {
                        current,
                        path,
                        index,
                        arm_read,
                        site: HopSite::ConditionalFalse {
                            check,
                            extends,
                            distributive,
                            true_projection: value,
                        },
                    },
                });
            }
            HopSite::ConditionalFalse {
                check,
                extends,
                distributive,
                true_projection,
            } => {
                let true_id = match true_projection {
                    QueryResult::Value(id) => id,
                    _ => self.opaque_miss(),
                };
                let false_id = match value {
                    QueryResult::Value(id) => id,
                    _ => self.opaque_miss(),
                };
                let wrapper = self.graph().intern_node(SemanticNodeData::Conditional {
                    check,
                    extends,
                    true_branch_ref: true_id,
                    false_branch_ref: false_id,
                    distributive,
                    pending: None,
                });
                crate::semantic_query_memo::record_origin_edge!(
                    self.graph(),
                    wrapper,
                    OriginEdgeKind::ConditionalSelect,
                    Arc::from(vec![check, extends].into_boxed_slice()),
                    OriginMeta::Branch(BranchSelection::Deferred),
                    self.fence.clone(),
                );
                self.graph().record_conditional_deferred();
                results.push(wrapper);
                // Open-conditional arm-split — backfill cannot publish a
                // single canonical answer for `path[..k]` here (the
                // wrapper Conditional is the terminal result for the rest
                // of the path, not an intermediate hop the prefix peek can
                // reuse).
                self.record_intermediate(None);
                return None;
            }
            HopSite::TypeOf(carrier) => {
                let TypeOfHop {
                    value_root,
                    typeof_path,
                    type_args,
                    context,
                } = *carrier;
                // The carrier's instantiation arguments apply to the value
                // it read.
                let resolved = match value {
                    QueryResult::Value(value) if type_args.is_empty() => value,
                    QueryResult::Value(value) => self
                        .dispatch
                        .apply_typeof_instantiation_args(value, &type_args),
                    _ => {
                        results.push(self.opaque_miss());
                        return None;
                    }
                };
                #[cfg(any(test, feature = "test-support"))]
                LAST_WALK_TYPEOF_RESOLVED.with(|c| c.set(Some(resolved)));
                if resolved == current {
                    // A carrier that stays deferred (the global object,
                    // whose whole surface is not enumerated) reads a
                    // pending MEMBER through its own root: `(typeof x).m`
                    // is `typeof x.m`.
                    let member = match &path[index] {
                        PathSegment::Member(key) if type_args.is_empty() => {
                            key.as_string().map(Arc::<str>::from)
                        }
                        _ => None,
                    };
                    let Some(member) = member else {
                        results.push(current);
                        return None;
                    };
                    let mut extended = typeof_path.to_vec();
                    extended.push(verter_type_expr::OwnedStr::from(member));
                    let member_key = self.dispatch.typeof_key_with_path(
                        value_root,
                        verter_type_expr::OwnedSlice::from(extended.into_boxed_slice()),
                        context,
                    );
                    return Some(HopRead {
                        key: WalkNeed::Query(member_key),
                        resume: HopResume {
                            current,
                            path,
                            index,
                            arm_read,
                            site: HopSite::TypeOfMember,
                        },
                    });
                }
                current = resolved;
            }
            HopSite::TypeOfMember => {
                let QueryResult::Value(member) = value else {
                    results.push(self.opaque_miss());
                    return None;
                };
                current = member;
                index += 1;
                self.record_intermediate(Some(current));
            }
            HopSite::MappedHomomorphic { source, mapper } => {
                let QueryResult::Value(resolved) = value else {
                    results.push(self.opaque_miss());
                    return None;
                };
                if resolved != current {
                    current = resolved;
                } else {
                    // The container maps to itself: the hop goes on to the
                    // selected key, past the mapping it read.
                    match self.mapped_hop(
                        current,
                        &source,
                        &mapper,
                        &path,
                        index,
                        arm_read,
                        MappedResume::PastHomomorphic,
                        results,
                    ) {
                        HopFlow::Next(node, at) => {
                            current = node;
                            index = at;
                        }
                        HopFlow::Stop => return None,
                        HopFlow::Read(read) => return Some(*read),
                    }
                }
            }
            HopSite::MappedKey(hop) => {
                let QueryResult::Value(value) = value else {
                    results.push(self.opaque_miss());
                    return None;
                };
                let MappedKeyHop {
                    source,
                    mapper,
                    key_arg,
                } = *hop;
                current =
                    self.finish_mapped_key(current, source, &mapper, key_arg, &path, index, value);
                index += 1;
            }
            HopSite::MappedWhole => {
                let QueryResult::Value(resolved) = value else {
                    results.push(self.opaque_miss());
                    return None;
                };
                if resolved == current {
                    // A deferred mapping has not consumed the pending
                    // access. Preserve that operation for later substitution.
                    results.push(self.preserve_deferred_path(current, &path[index..]));
                    self.record_intermediate(None);
                    return None;
                }
                current = resolved;
            }
            HopSite::Carrier { .. }
            | HopSite::Wrapper(_)
            | HopSite::Terminal(_)
            | HopSite::Spread(_)
            | HopSite::Expand(_) => {
                unreachable!("the hop consumes this read where it is delivered")
            }
        }
        self.walk_hops(current, &path, index, arm_read, frames, results)
    }

    /// A path's terminal finished in place, reading each dependency where
    /// it stands: the driver for a terminal finished outside the walk's
    /// frames ([`Self::finite_mapped_index_values`],
    /// [`Self::finite_object_index_values`]).
    fn finish_path_terminal(&mut self, current: SemanticNodeId) -> SemanticNodeId {
        let unwalked = verter_type_expr::OwnedSlice::from(Vec::new().into_boxed_slice());
        let step = self.begin_terminal(current, &unwalked, 0, None);
        self.drive_terminal_in_place(step)
    }

    /// Drive a terminal `step` to its node, reading each query it names in
    /// place — counted as a carrier's reads always counted them — and
    /// delivering it where the terminal consumes it.
    fn drive_terminal_in_place(
        &mut self,
        mut step: Result<SemanticNodeId, Box<HopRead>>,
    ) -> SemanticNodeId {
        loop {
            match step {
                Ok(terminal) => return terminal,
                Err(read) => {
                    let HopRead { key, resume } = *read;
                    let WalkNeed::Query(key) = key else {
                        unreachable!("a terminal reads queries only")
                    };
                    let counts = matches!(resume.site, HopSite::Carrier { .. })
                        && !matches!(key, SemanticQueryKey::TypeOf { .. });
                    let dispatch = self.dispatch;
                    let mut key = Some(key);
                    let mut read = || {
                        let key = key.take().expect("a terminal read is made once");
                        if counts {
                            dispatch.record_dispatch_intent_counters(&key);
                        }
                        dispatch.execute_read(key)
                    };
                    step = self.resume_terminal(resume, &mut read);
                }
            }
        }
    }

    /// The first stage of a path's terminal `current`, the walk standing
    /// at `index` of `path`: the terminal node, or the read it names
    /// ([`HopSite::Terminal`], [`HopSite::Carrier`]) resumed by
    /// [`Self::resume_terminal`].
    fn begin_terminal(
        &mut self,
        mut current: SemanticNodeId,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        arm_read: Option<ArmRead>,
    ) -> Result<SemanticNodeId, Box<HopRead>> {
        // A projected member that is its declaration's self-reference
        // (`Chain['next']`) is the application it records, under every
        // mode — the terminal rules below then treat it like any other
        // declaration carrier.
        if self.original_path_non_empty {
            if let Some(carrier) = self.dispatch.self_reference_declaration(current) {
                current = carrier;
            }
        }
        // For `mode: Expanded` with empty path, expand terminal
        // declaration placeholders via `Instantiate(decl, [])` and
        // recurse through Intersection / Union arms so nested
        // `extends` / union-arm refs surface their body.
        //
        // For `mode: Shallow` with empty path, synthesise a one-level
        // merged Object surface from the structural carriers. The
        // walker iterates a heap-backed worklist (no recursion), merges
        // per-arm contributions under TS rules (intersection: union of
        // members + required-wins + readonly-OR; union: intersection of
        // members), and emits diagnostics for cycles / open
        // conditionals / pathological inputs.
        //
        // Identity / Navigate / Skeleton retain their bare carriers —
        // those modes' contracts promise no terminal-surface synthesis.
        if matches!(self.mode(), ProjectionMode::Expanded) {
            // A TypeOf read already projects its terminal in the caller's
            // mode. Expanding that answer again would open a nominal class
            // reference returned by a value (`new C()` is C, not its body).
            let typeof_owns = self.original_path_non_empty
                && matches!(
                    self.graph().node_data(current).as_deref(),
                    Some(SemanticNodeData::TypeOf(_))
                );
            let then = TerminalThen::Expanded { typeof_owns };
            // Path-precision: when this is a NON-EMPTY projected path,
            // the terminal value is a projected segment result. A
            // terminal `DeclRef` / `InstantiationRef` carrier
            // (e.g. `$props` projected to `DeclRef(Props)`) resolves
            // UNDER the caller's `Expanded` mode so the demanded
            // terminal projection expands. The EMPTY whole-surface
            // projection keeps the carrier-preserving behaviour of
            // `run_expansion` below (the slot-binding
            // indexed-access preservation policy) and is NOT pre-
            // resolved here.
            if self.original_path_non_empty {
                return self.begin_expanded_terminal_carrier(current, then, path, index, arm_read);
            }
            return self.terminal_then(current, then, (path, index, arm_read));
        }
        if matches!(self.mode(), ProjectionMode::Shallow) {
            if !self.original_path_non_empty {
                return Ok(self.expand_empty_path_shallow_terminal_surface(current));
            }
            // A projected path's terminal is the MEMBER's own type, and a
            // one-level surface is a view of it only when it has one: a
            // scalar, array, tuple, callable or binder terminal is the
            // answer itself (`{ a: 1 }['a']` is `1`, never the empty
            // surface `{}` a surface synthesis over it would produce),
            // and so is a union with such an arm. A reference or
            // deferred carrier is expanded, but one whose body
            // contributes no surface keeps the carrier.
            return Ok(match self.projected_terminal_surface(current) {
                ProjectedTerminalSurface::Structural => {
                    self.expand_empty_path_shallow_terminal_surface(current)
                }
                ProjectedTerminalSurface::Carrier => self.shallow_terminal_surface_or_self(current),
                ProjectedTerminalSurface::Surfaceless => current,
            });
        }
        if matches!(self.mode(), ProjectionMode::Navigate) && self.original_path_non_empty {
            // Navigate terminal of a projected path: retry IDENTITY for an
            // unresolved-reference carrier (`BareRef` / `ImportType`) so a
            // demanded terminal finishes at its `DeclRef` /
            // `InstantiationRef` identity carrier — never a body
            // execution, and carrier-preserving on failure.
            return self.begin_navigate_terminal_identity(current, path, index, arm_read);
        }
        Ok(current)
    }

    /// Finish a terminal resolved one level as `then` says: the finished
    /// node, or the read its expansion stands at.
    fn terminal_then(
        &mut self,
        current: SemanticNodeId,
        then: TerminalThen,
        at: TerminalAt<'_>,
    ) -> Result<SemanticNodeId, Box<HopRead>> {
        match then {
            TerminalThen::Resolved => Ok(current),
            TerminalThen::Expanded { typeof_owns: true } => Ok(self.present_terminal(current)),
            TerminalThen::Expanded { typeof_owns: false } => self.run_expansion(
                Expansion {
                    root: current,
                    work: vec![ExpandFrame::Expand(current)],
                    results: Vec::new(),
                    at: current,
                },
                at,
            ),
            TerminalThen::Expanding(expansion) => {
                let mut expansion = *expansion;
                Self::expansion_carrier_settled(&mut expansion, current);
                self.run_expansion(expansion, at)
            }
        }
    }

    /// An expanded terminal presented as the path's terminal.
    fn present_terminal(&mut self, mut current: SemanticNodeId) -> SemanticNodeId {
        if self.original_path_non_empty {
            // Terminal-surface carrier PRESENTATION: the demanded
            // terminal projection materialises its own surface one
            // level; INNER member values that reference an imported
            // synthesized component default (a bare `.vue`-as-type
            // reference, or `InstanceType<typeof C>` over one) present
            // as the shallow instance-identity `DeclRef` carrier
            // (`Ref { name: "default" }`) — the consumer re-resolves it
            // on demand. Non-owning normalization only (names resolve
            // to declaration identities; no body lowers, no surface
            // expands, no `Instantiate` re-dispatch) — this is what
            // bounds a mutual `.vue` import cycle SHALLOW at the
            // back-edge under the lazy design.
            current = self.present_terminal_member_carriers(current);
        }
        current
    }

    /// The next stage of a terminal standing at the read `resume` names,
    /// given `deliver`, that read: the terminal node, or the read its
    /// carrier resolution names next.
    fn resume_terminal(
        &mut self,
        resume: HopResume,
        deliver: &mut dyn FnMut() -> crate::semantic_query::CacheRead<QueryResult<SemanticNodeId>>,
    ) -> Result<SemanticNodeId, Box<HopRead>> {
        let HopResume {
            current: node,
            path,
            index,
            arm_read,
            site,
        } = resume;
        match site {
            HopSite::Terminal(hop) => {
                let TerminalHop { then, read } = *hop;
                // A recursive / errored terminal carrier keeps the
                // carrier (no expansion) — the published surface stays
                // the bare `DeclRef` per the shallow-by-default rule when
                // resolution cannot complete. The read's partiality is
                // folded first, so a budget / recursion-fatal terminal
                // taints the walked surface.
                let resolved = match (read, self.fold_read(deliver())) {
                    (TerminalRead::TypeOf { type_args }, QueryResult::Value(value))
                        if !type_args.is_empty() =>
                    {
                        self.dispatch
                            .apply_typeof_instantiation_args(value, &type_args)
                    }
                    (_, QueryResult::Value(value)) => value,
                    (_, QueryResult::Recursive(_) | QueryResult::Error(_)) => node,
                };
                self.terminal_then(resolved, then, (&path, index, arm_read))
            }
            HopSite::Expand(expansion) => {
                // The frame's read folds into the walk, as its in-place
                // read did; a recursive answer is the frame's result, an
                // errored one or one that is the frame itself keeps the
                // frame, and any other answer is expanded next.
                let mut expansion = *expansion;
                let at = expansion.at;
                match self.fold_read(deliver()) {
                    QueryResult::Value(expanded) if expanded != at => {
                        expansion.work.push(ExpandFrame::Expand(expanded));
                    }
                    QueryResult::Value(_) | QueryResult::Error(_) => expansion.results.push(at),
                    QueryResult::Recursive(recursive) => expansion.results.push(recursive),
                }
                self.run_expansion(expansion, (&path, index, arm_read))
            }
            HopSite::Carrier { read, observed, at } => {
                match self.resume_carrier(*read, observed, deliver) {
                    Err(pending) => {
                        let (key, read, observed) = *pending;
                        Err(Box::new(HopRead {
                            key: WalkNeed::Query(key),
                            resume: HopResume {
                                current: node,
                                path,
                                index,
                                arm_read,
                                site: HopSite::Carrier { read, observed, at },
                            },
                        }))
                    }
                    Ok(resolved) => match at {
                        CarrierAt::ExpandedTerminal(then) => {
                            let resolved = self.expanded_carrier_settled(node, resolved);
                            self.terminal_then(resolved, then, (&path, index, arm_read))
                        }
                        CarrierAt::NavigateTerminal => Ok(Self::navigate_identity_settled(
                            self.graph(),
                            node,
                            resolved,
                        )),
                        CarrierAt::Hop => unreachable!("a mid-walk carrier resumes its hop"),
                    },
                }
            }
            _ => unreachable!("a terminal resumes at the read it named"),
        }
    }

    /// Run an `Expanded` terminal's expansion worklist from where it
    /// stands. Union / Intersection arm descent grows the heap-backed
    /// worklist rather than the Rust call stack, and `DeclAnchor`
    /// expansion tail-iterates through it. A frame's dependency read — a
    /// declaration placeholder's instantiation, a `Mapped` shell's
    /// materialization through [`SemanticQueryKey::MappedType`] (so the
    /// deferred shell becomes its concrete surface), or a non-empty path's
    /// carrier resolved one level — stops the expansion there with every
    /// frame and arm result retained ([`HopSite::Expand`],
    /// [`TerminalThen::Expanding`]); it resumes at that frame. The
    /// expanded terminal, presented as the path's terminal, once the
    /// worklist is done.
    fn run_expansion(
        &mut self,
        mut expansion: Expansion,
        (path, index, arm_read): TerminalAt<'_>,
    ) -> Result<SemanticNodeId, Box<HopRead>> {
        while let Some(frame) = expansion.work.pop() {
            match frame {
                ExpandFrame::Expand(id) => {
                    let Some(read) =
                        self.expand_terminal_step(id, &mut expansion.work, &mut expansion.results)
                    else {
                        continue;
                    };
                    expansion.at = id;
                    match read {
                        ExpandRead::Query(key) => {
                            return Err(Box::new(HopRead {
                                key: WalkNeed::Query(key),
                                resume: HopResume {
                                    current: id,
                                    path: path.clone(),
                                    index,
                                    arm_read,
                                    site: HopSite::Expand(Box::new(expansion)),
                                },
                            }));
                        }
                        ExpandRead::Carrier => match self.begin_expanded_terminal_carrier(
                            id,
                            TerminalThen::Resolved,
                            path,
                            index,
                            arm_read,
                        ) {
                            Ok(resolved) => {
                                Self::expansion_carrier_settled(&mut expansion, resolved)
                            }
                            Err(mut read) => {
                                Self::expansion_awaits(&mut read, expansion);
                                return Err(read);
                            }
                        },
                    }
                }
                ExpandFrame::CombineIntersection { parent, originals } => {
                    self.combine_expanded_arms(
                        parent,
                        &originals,
                        &mut expansion.results,
                        ExpansionCombineKind::Intersection,
                    );
                }
                ExpandFrame::CombineUnion { parent, originals } => {
                    self.combine_expanded_arms(
                        parent,
                        &originals,
                        &mut expansion.results,
                        ExpansionCombineKind::Union,
                    );
                }
            }
        }
        let expanded = expansion.results.pop().unwrap_or(expansion.root);
        Ok(self.present_terminal(expanded))
    }

    /// An expansion's carrier frame `expansion.at` resolved to `resolved`:
    /// a carrier that resolved to itself is the frame's result, any other
    /// resolution is expanded next.
    fn expansion_carrier_settled(expansion: &mut Expansion, resolved: SemanticNodeId) {
        if resolved == expansion.at {
            expansion.results.push(resolved);
        } else {
            expansion.work.push(ExpandFrame::Expand(resolved));
        }
    }

    /// The read an expansion's carrier frame's resolution stands at, made
    /// to resume the expansion once the carrier resolves.
    fn expansion_awaits(read: &mut HopRead, expansion: Expansion) {
        let then = match &mut read.resume.site {
            HopSite::Terminal(hop) => &mut hop.then,
            HopSite::Carrier {
                at: CarrierAt::ExpandedTerminal(then),
                ..
            } => then,
            _ => unreachable!("a carrier resolved one level reads at its terminal"),
        };
        *then = TerminalThen::Expanding(Box::new(expansion));
    }

    /// Resolve a NON-EMPTY-path terminal carrier under `Expanded`, then
    /// finish it as `then` says: the finished node, or the read the
    /// resolution names ([`HopSite::Terminal`], [`HopSite::Carrier`]).
    ///
    /// Path-precision rule: the terminal segment of a non-empty path
    /// runs in the caller's mode. When the projected terminal is a
    /// `DeclRef` / `InstantiationRef` carrier and the caller demanded
    /// `Expanded`, resolve the carrier ONE level (declaration resolution
    /// / instantiation under `published(Expanded)`) so the subsequent
    /// `run_expansion` can materialise the Object surface.
    ///
    /// This mirrors the in-loop `DeclRef` / `InstantiationRef` arms
    /// (`advance_step`), which only fire while a segment is still pending
    /// (an INTERMEDIATE hop). The terminal carrier is reached after the
    /// last segment is consumed, so the loop has already exited; this
    /// applies the SAME resolution to the terminal under the caller's
    /// mode. Non-carrier terminals (Object, Union, Intersection, …) are
    /// returned unchanged and flow into `run_expansion`.
    ///
    /// An INTERFACE application is the exception: it stays its named
    /// carrier. The checker prints a selected interface member by its
    /// name, and a generic-interface application contributing to an
    /// intersection keeps that name through publication (the shared
    /// post-substitution projector's contributor rule) — resolving it
    /// here loses the declaration and its arguments before that rule can
    /// observe them. A bare interface reference resolves one level as
    /// every carrier does: its surface is the answer a demand reads (a
    /// `Parameters<F>[0]` terminal materialises the object), and member,
    /// keyof and indexed-access demands still read an application's
    /// instantiated structural surface through the ordinary `Instantiate`
    /// owner.
    fn begin_expanded_terminal_carrier(
        &mut self,
        node: SemanticNodeId,
        then: TerminalThen,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        arm_read: Option<ArmRead>,
    ) -> Result<SemanticNodeId, Box<HopRead>> {
        let data = match self.graph().node_data(node) {
            Some(data) => data,
            None => return self.terminal_then(node, then, (path, index, arm_read)),
        };
        if let SemanticNodeData::InstantiationRef { base, .. } = &*data {
            if self.dispatch.prepared_decl_kind(base)
                == Some(verter_session_query::declarations::TypeDeclKind::Interface)
            {
                drop(data);
                return self.terminal_then(node, then, (path, index, arm_read));
            }
        }
        let resume = |site| HopResume {
            current: node,
            path: path.clone(),
            index,
            arm_read,
            site,
        };
        match &*data {
            SemanticNodeData::TypeOf(_) => {
                let (root, typeof_path) = data.typeof_head().expect("TypeOf carrier head");
                let root = root.clone();
                let typeof_path = typeof_path.clone();
                let type_args = data.carrier_type_args().to_vec();
                drop(data);
                let key = self
                    .dispatch
                    .typeof_key_with_path(root, typeof_path, self.context);
                Err(Box::new(HopRead {
                    key: WalkNeed::Query(key),
                    resume: resume(HopSite::Terminal(Box::new(TerminalHop {
                        then,
                        read: TerminalRead::TypeOf { type_args },
                    }))),
                }))
            }
            SemanticNodeData::DeclRef { identity } => {
                let scope = ScopeId {
                    canonical_id: identity.canonical_id.clone(),
                    owner: identity.owner,
                    local_scope: None,
                    binder_scope_id: crate::semantic_query::BinderScopeId::file_scope(
                        identity.owner,
                    ),
                };
                let name = identity.decl_name.clone();
                drop(data);
                Err(Box::new(HopRead {
                    key: WalkNeed::Query(SemanticQueryKey::ResolveDecl(ResolveDeclKey {
                        scope,
                        name,
                    })),
                    resume: resume(HopSite::Terminal(Box::new(TerminalHop {
                        then,
                        read: TerminalRead::Declaration,
                    }))),
                }))
            }
            SemanticNodeData::InstantiationRef { base, args } => {
                let identity = base.clone();
                let args_clone = Arc::clone(args.as_arc());
                let carrier_mode = self.mode();
                drop(data);
                let inst_base = self.dispatch.type_slot_for(
                    identity.canonical_id.clone(),
                    identity.owner,
                    identity.decl_name.clone(),
                );
                let inst_context = self.dispatch.instantiate_context_for(
                    &identity.canonical_id,
                    self.context_from_template(
                        crate::semantic_query::ProjectionReductionContext::published(carrier_mode),
                    ),
                );
                Err(Box::new(HopRead {
                    key: WalkNeed::Query(SemanticQueryKey::Instantiate(
                        crate::semantic_query::InstantiateKey::new(
                            inst_base,
                            args_clone,
                            inst_context,
                        ),
                    )),
                    resume: resume(HopSite::Terminal(Box::new(TerminalHop {
                        then,
                        read: TerminalRead::Instantiate,
                    }))),
                }))
            }
            // Unresolved-reference carriers reached as a NON-EMPTY-path
            // TERMINAL re-enter the SAME shared carrier normalization the
            // in-loop arm (`walk_path`) uses — under the caller's published
            // mode — so a closed utility terminal (e.g. a `Pick<...>`
            // projected value surfacing as a `BareRef` carrier)
            // resolves through the one shared dispatch and the
            // subsequent `run_expansion` can materialise
            // it. Open-domain safety stays owned by
            // `resolve_bare_ref_head` / `build_instantiate`'s
            // `Pick`/`Omit` carrier-stop.
            SemanticNodeData::BareRef(_) | SemanticNodeData::ImportType(_) => {
                drop(data);
                let context = self.context_from_template(
                    crate::semantic_query::ProjectionReductionContext::published(self.mode()),
                );
                match self.begin_carrier(node, context) {
                    Ok(resolved) => {
                        let resolved = self.expanded_carrier_settled(node, resolved);
                        self.terminal_then(resolved, then, (path, index, arm_read))
                    }
                    Err(pending) => {
                        let (key, read, observed) = *pending;
                        Err(Box::new(HopRead {
                            key: WalkNeed::Query(key),
                            resume: resume(HopSite::Carrier {
                                read,
                                observed,
                                at: CarrierAt::ExpandedTerminal(then),
                            }),
                        }))
                    }
                }
            }
            _ => {
                drop(data);
                self.terminal_then(node, then, (path, index, arm_read))
            }
        }
    }

    /// The `Expanded` terminal an unresolved-reference carrier `node`
    /// resolved to. Carrier-preserving on failure: a head that does not
    /// resolve, or resolves to an opaque miss (e.g. an import route with
    /// no reachable target), keeps the shallow carrier — the published
    /// terminal stays the bare `Ref` per the shallow-by-default rule. A
    /// resolved `DeclPlaceholder` is PROGRESS, not failure: the head
    /// resolved to a declaration identity whose body the subsequent
    /// `run_expansion` materialises via `Instantiate` (its
    /// `DeclPlaceholder` arm). Every OTHER opaque (a genuine `Miss`, a
    /// recursive back-edge, …) keeps the shallow carrier.
    fn expanded_carrier_settled(
        &self,
        node: SemanticNodeId,
        resolved: SemanticNodeId,
    ) -> SemanticNodeId {
        if resolved == node
            || (self.completed_child_interpretation(resolved).is_none()
                && matches!(
                    self.graph().node_data(resolved).as_deref(),
                    Some(SemanticNodeData::Opaque(err))
                        if !matches!(err, QueryError::DeclPlaceholder { .. })
                ))
        {
            node
        } else {
            resolved
        }
    }

    /// Retry IDENTITY resolution for an unresolved-reference carrier
    /// reached as a NON-EMPTY-path terminal under `Navigate`.
    ///
    /// Path-precision rule: the terminal segment runs in the caller's
    /// mode. A `Navigate` demand on a `BareRef` / `ImportType` terminal
    /// retries WHO the reference is through the SAME shared carrier
    /// normalization — which, under the `Navigate` carrier mode, resolves
    /// the head to its `DeclRef` / `InstantiationRef` identity carrier
    /// WITHOUT executing the body (`resolve_bare_ref_head`'s carrier-mode
    /// branch). Non-carrier terminals are returned unchanged —
    /// `Navigate` promises no terminal-surface synthesis.
    fn begin_navigate_terminal_identity(
        &mut self,
        node: SemanticNodeId,
        path: &verter_type_expr::OwnedSlice<PathSegment>,
        index: usize,
        arm_read: Option<ArmRead>,
    ) -> Result<SemanticNodeId, Box<HopRead>> {
        match self.graph().node_data(node).as_deref() {
            Some(SemanticNodeData::BareRef(_) | SemanticNodeData::ImportType(_)) => {}
            _ => return Ok(node),
        }
        let context = self.context_from_template(
            crate::semantic_query::ProjectionReductionContext::published(ProjectionMode::Navigate),
        );
        match self.begin_carrier(node, context) {
            Ok(resolved) => Ok(Self::navigate_identity_settled(
                self.graph(),
                node,
                resolved,
            )),
            Err(pending) => {
                let (key, read, observed) = *pending;
                Err(Box::new(HopRead {
                    key: WalkNeed::Query(key),
                    resume: HopResume {
                        current: node,
                        path: path.clone(),
                        index,
                        arm_read,
                        site: HopSite::Carrier {
                            read,
                            observed,
                            at: CarrierAt::NavigateTerminal,
                        },
                    },
                }))
            }
        }
    }

    /// The `Navigate` terminal identity `node` resolved to.
    /// Carrier-preserving on failure: a head that still does not resolve
    /// (normalization returns the carrier or an opaque) keeps the shallow
    /// `BareRef`.
    fn navigate_identity_settled(
        graph: crate::semantic_query_memo::GraphIn<'_, C::Observe>,
        node: SemanticNodeId,
        resolved: SemanticNodeId,
    ) -> SemanticNodeId {
        if resolved == node
            || matches!(
                graph.node_data(resolved).as_deref(),
                Some(SemanticNodeData::Opaque(_))
            )
        {
            node
        } else {
            resolved
        }
    }

    /// TERMINAL-surface carrier presentation for a NON-empty-path
    /// `Expanded` terminal (see the call site above): rebuild the terminal
    /// Object's INLINE structure so member values referencing an imported
    /// SYNTHESIZED COMPONENT DEFAULT present as the shallow
    /// instance-identity `DeclRef` carrier. Narrow by design — only the
    /// two `.vue`-as-type member shapes normalize (a bare component
    /// reference, and `InstanceType<typeof C>` over a component import);
    /// every other member value is untouched. Non-owning normalization:
    /// names resolve to declaration identities through the existing shared
    /// routes; nothing lowers, nothing instantiates.
    ///
    /// Nested inline surfaces are presented from an explicit stack, so a
    /// terminal of any nesting depth presents every level; each surface node
    /// is presented once per terminal (a revisit keeps the node as is).
    fn present_terminal_member_carriers(&mut self, node: SemanticNodeId) -> SemanticNodeId {
        /// One inline surface being presented: its members presented so far.
        struct Presenting {
            node: SemanticNodeId,
            view: SurfaceView,
            values: Vec<SemanticNodeId>,
            changed: bool,
        }
        let mut visited: rustc_hash::FxHashSet<SemanticNodeId> = rustc_hash::FxHashSet::default();
        let mut enter = |this: &Self, node: SemanticNodeId| -> Option<Presenting> {
            if !visited.insert(node) {
                return None;
            }
            match this.graph().node_data(node).as_deref() {
                Some(SemanticNodeData::Object(view)) => Some(Presenting {
                    node,
                    view: view.clone(),
                    values: Vec::with_capacity(view.positive_members().len()),
                    changed: false,
                }),
                _ => None,
            }
        };
        let Some(root) = enter(self, node) else {
            return node;
        };
        let mut stack = vec![root];
        loop {
            let top = stack.last_mut().expect("a surface is being presented");
            if let Some(member) = top.view.positive_members().get(top.values.len()) {
                let value = member.value;
                let inline = matches!(
                    self.graph().node_data(value).as_deref(),
                    Some(SemanticNodeData::Object(_))
                );
                if inline {
                    if let Some(nested) = enter(self, value) {
                        stack.push(nested);
                        continue;
                    }
                    let top = stack.last_mut().expect("a surface is being presented");
                    top.values.push(value);
                    continue;
                }
                let presented = self.present_terminal_member_value(value);
                let top = stack.last_mut().expect("a surface is being presented");
                top.changed |= presented != value;
                top.values.push(presented);
                continue;
            }
            let done = stack.pop().expect("a surface is being presented");
            let presented =
                self.rebuild_presented_surface(done.node, &done.view, done.values, done.changed);
            let Some(parent) = stack.last_mut() else {
                return presented;
            };
            let original = parent.view.positive_members()[parent.values.len()].value;
            parent.changed |= presented != original;
            parent.values.push(presented);
        }
    }

    /// `node`'s Object surface with its members' values replaced by
    /// `values`, or `node` itself when none changed.
    fn rebuild_presented_surface(
        &mut self,
        node: SemanticNodeId,
        view: &SurfaceView,
        values: Vec<SemanticNodeId>,
        changed: bool,
    ) -> SemanticNodeId {
        if !changed {
            return node;
        }
        let mut members = view
            .positive_members()
            .iter()
            .zip(values)
            .map(|(member, value)| SurfaceMember {
                value,
                ..member.clone()
            });
        let entries = view
            .entries
            .iter()
            .map(|entry| match entry {
                SurfaceEntry::Member(_) => SurfaceEntry::Member(
                    members.next().expect("derived member index matches stream"),
                ),
                other => other.clone(),
            })
            .collect();
        self.graph().intern_preserving_scope(
            node,
            SemanticNodeData::Object(SurfaceView::from_entries(
                entries,
                view.keyspace,
                view.has_known_index_signature(),
            )),
        )
    }

    /// A non-inline member value presented: an imported synthesized
    /// component default as its instance-identity `DeclRef` carrier, any
    /// other value as is.
    fn present_terminal_member_value(&mut self, value: SemanticNodeId) -> SemanticNodeId {
        enum MemberShape {
            /// An unresolved bare reference — identity-resolve; adopt only a
            /// synthesized-component-default target.
            Unresolved,
            /// `InstanceType<typeof <value-root>>` — resolve the value root's
            /// import to a synthesized component default.
            InstanceTypeOf(crate::semantic_query::ValueRootKey),
        }
        let shape = match self.graph().node_data(value).as_deref() {
            Some(data @ (SemanticNodeData::BareRef(_) | SemanticNodeData::ImportType(_))) => {
                let head_name = data.bare_ref_head().map(|(name, _)| Arc::<str>::from(name));
                let args = data.carrier_type_args();
                match (head_name, args.len()) {
                    (Some(name), 1)
                        if super::signature_utility::SignatureUtility::InstanceType
                            .spells(name.as_ref()) =>
                    {
                        match self.graph().node_data(args[0]).as_deref() {
                            Some(
                                arg_data @ (SemanticNodeData::TypeOf(_)
                                | SemanticNodeData::TypeOfNominal(_)),
                            ) => match arg_data.typeof_head() {
                                Some((value_root, path)) if path.is_empty() => {
                                    MemberShape::InstanceTypeOf(value_root.clone())
                                }
                                _ => return value,
                            },
                            _ => return value,
                        }
                    }
                    (_, 0) => MemberShape::Unresolved,
                    _ => return value,
                }
            }
            Some(SemanticNodeData::InstantiationRef { base, args })
                if base.canonical_id.as_ref() == "__builtin__"
                    && super::signature_utility::SignatureUtility::InstanceType
                        .spells(base.decl_name.as_ref())
                    && args.len() == 1 =>
            {
                let arg = args[0];
                match self.graph().node_data(arg).as_deref() {
                    Some(
                        arg_data @ (SemanticNodeData::TypeOf(_)
                        | SemanticNodeData::TypeOfNominal(_)),
                    ) => match arg_data.typeof_head() {
                        Some((value_root, path)) if path.is_empty() => {
                            MemberShape::InstanceTypeOf(value_root.clone())
                        }
                        _ => return value,
                    },
                    _ => return value,
                }
            }
            _ => return value,
        };
        match shape {
            MemberShape::Unresolved => {
                let resolved = self.resolve_carrier_subject(
                    value,
                    self.context_from_template(
                        crate::semantic_query::ProjectionReductionContext::published(
                            ProjectionMode::Navigate,
                        ),
                    ),
                );
                let identity = match self.graph().node_data(resolved).as_deref() {
                    Some(SemanticNodeData::DeclRef { identity }) => identity.clone(),
                    Some(SemanticNodeData::Opaque(QueryError::DeclPlaceholder {
                        canonical_id,
                        owner,
                        name,
                        whole_hash,
                    })) => crate::semantic_query::DeclIdentity {
                        canonical_id: canonical_id.clone(),
                        owner: *owner,
                        whole_hash: *whole_hash,
                        decl_name: name.clone(),
                    },
                    _ => return value,
                };
                if !self.synthesized_component_default_identity(&identity) {
                    return value;
                }
                self.graph()
                    .intern_preserving_scope(value, SemanticNodeData::DeclRef { identity })
            }
            MemberShape::InstanceTypeOf(value_root) => {
                // `typeof` preserves the exact declaration owner that authored
                // the value root. Resolve the matching import from that owner's
                // authoritative shallow table; the compatibility
                // `resolve_owner_direct_import` surface is name-only and can
                // select a sibling script/setup binding with the same local
                // spelling. An absent exact binding is a fail-closed carrier,
                // never permission to scan another owner.
                let Some(owner_serve) = self
                    .dispatch
                    .ctx
                    .ensure_indexed_ready_serve(value_root.scope.canonical_id.as_ref())
                else {
                    return value;
                };
                let Some(import_target) = owner_serve
                    .indexed
                    .shallow_state
                    .import_target_in(value_root.scope.owner, value_root.name.as_ref())
                else {
                    return value;
                };
                if import_target.is_namespace {
                    return value;
                }
                let Some(dep_canonical) = self.dispatch.ctx.resolve_type_dependency_canonical(
                    value_root.scope.canonical_id.as_ref(),
                    &import_target.source_specifier,
                ) else {
                    return value;
                };
                let exported = import_target.imported_name.clone();
                let Some(serve) = self
                    .dispatch
                    .ctx
                    .ensure_indexed_ready_serve(dep_canonical.as_str())
                else {
                    return value;
                };
                let Some(verter_session_query::inputs::shallow::ExportTarget::Local {
                    owner,
                    symbol_name,
                }) = serve.indexed.shallow_state.exports.get(exported.as_str())
                else {
                    return value;
                };
                let Some(symbol) = serve
                    .indexed
                    .shallow_state
                    .value_symbol_in(*owner, symbol_name.as_str())
                else {
                    return value;
                };
                if !symbol.is_synthesised_component_default {
                    return value;
                }
                let identity = crate::semantic_query::DeclIdentity {
                    canonical_id: verter_type_expr::OwnedStr::from(dep_canonical.as_str()),
                    owner: *owner,
                    whole_hash: serve.indexed.whole_hash,
                    decl_name: verter_type_expr::OwnedStr::from(symbol_name.as_str()),
                };
                self.graph()
                    .intern_preserving_scope(value, SemanticNodeData::DeclRef { identity })
            }
        }
    }

    /// Whether a resolved declaration identity names a SYNTHESIZED component
    /// default value (the `.vue` public-instance `default` symbol).
    fn synthesized_component_default_identity(
        &self,
        identity: &crate::semantic_query::DeclIdentity,
    ) -> bool {
        if identity.decl_name.as_ref() != "default" {
            return false;
        }
        self.dispatch
            .ctx
            .ensure_indexed_ready_serve(identity.canonical_id.as_ref())
            .and_then(|serve| {
                serve
                    .indexed
                    .shallow_state
                    .value_symbol_in(identity.owner, "default")
            })
            .is_some_and(|symbol| symbol.is_synthesised_component_default)
    }

    /// Combine the top `arm_count` entries from `results` into the
    /// union of the arm projections. Union rule: any arm
    /// producing `Opaque(_)` → whole union misses.
    fn join_union(&self, arm_count: usize, results: &mut Vec<SemanticNodeId>) {
        let split = results.len().saturating_sub(arm_count);
        let partials: Vec<SemanticNodeId> = results.drain(split..).collect();
        // If any arm produced Opaque, the whole union collapses.
        if partials.iter().any(|r| {
            matches!(
                self.graph().node_data(*r).as_deref(),
                Some(SemanticNodeData::Opaque(_))
            )
        }) {
            results.push(self.opaque_miss());
            return;
        }
        if partials.is_empty() {
            results.push(self.opaque_miss());
        } else {
            // Canonical construction: the arm join routes through the one
            // union/intersection authority (flatten, absorb, structural
            // dedup) with ambient freshness-evidence deposit.
            results.push(
                self.dispatch
                    .intern_normalized_union_or_intersection(&partials, true),
            );
        }
    }

    /// Combine the top `arm_count` entries from `results` using the
    /// intersection contributor rule: opaque arms drop,
    /// surviving contributors intersect. Zero contributors → `Opaque(Miss)`.
    ///
    /// The join is a MEMBER-VALUE intersection, so it applies the same
    /// carrier-semantics split as the member-value merge
    /// (`merge_value_nodes_recursive`): a POSSIBLY-callable contributor
    /// makes the joined value an overload-ordered carrier — call
    /// resolution over an intersected member tries signatures in
    /// DECLARATION order (measured against the pinned checker:
    /// `interface A { m(x: string): "fromA" }` / `interface B { m(x:
    /// string): "fromB" }`, `(ab: A & B).m("s")` is `"fromA"`), and the
    /// commutative canonical sort orders by interned node id, which can
    /// front the later declaration's overloads. Provably signature-free
    /// contributors keep the canonical route — including the
    /// proven-disjoint scalar collapse (`string & number = never`) the
    /// checker applies to a member projected through an intersection.
    fn join_intersection(&self, arm_count: usize, results: &mut Vec<SemanticNodeId>) {
        let split = results.len().saturating_sub(arm_count);
        let mut partials: Vec<SemanticNodeId> = results.drain(split..).collect();
        // Arm `Step` frames push in declaration order and pop LIFO, so the
        // drained per-arm results arrive REVERSED; restore declaration
        // order before it becomes overload precedence.
        partials.reverse();
        let contributors: Vec<SemanticNodeId> = partials
            .into_iter()
            .filter(|r| {
                !matches!(
                    self.graph().node_data(*r).as_deref(),
                    Some(SemanticNodeData::Opaque(_))
                )
            })
            .collect();
        if contributors.is_empty() {
            results.push(self.opaque_miss());
            return;
        }
        if contributors.len() >= 2 {
            if let Some(split) = self.split_nullish_arms(&contributors) {
                // The checker intersects the member's types and then
                // distributes the intersection over their unions, where a
                // `null` / `undefined` arm meets only itself: the joined
                // value is the intersection of the contributors'
                // non-nullish parts plus the nullish arms EVERY contributor
                // carries (measured against the pinned checker: `(H & {
                // onClick?: (p: PE) => void })['onClick']` over `H.onClick?:
                // (p: FE) => void` is `((p: FE) => void) & ((p: PE) => void)
                // | undefined`; `{ a: X | undefined } & { a: Y }` reads
                // `X & Y`).
                let mut arms: Vec<SemanticNodeId> = Vec::with_capacity(3);
                if let Some(cores) = split.cores {
                    let mut joined: Vec<SemanticNodeId> = Vec::with_capacity(1);
                    self.join_intersection_contributors(cores, &mut joined);
                    arms.extend(joined);
                }
                arms.extend(split.common_nullish);
                results.push(match arms.as_slice() {
                    [] => self
                        .graph()
                        .intern_node(SemanticNodeData::Primitive(PrimitiveKind::Never)),
                    [only] => *only,
                    _ => self
                        .dispatch
                        .intern_normalized_union_or_intersection(&arms, true),
                });
                return;
            }
        }
        self.join_intersection_contributors(contributors, results);
    }

    /// The nullish split of an intersection join's `contributors` — the
    /// checker's distribution of an intersection over its members' `null` /
    /// `undefined` arms — or `None` when no contributor carries one or the
    /// split is not provable from the graph (the join then keeps the
    /// undistributed intersection).
    ///
    /// A nullish kind EVERY contributor carries as a union arm is lifted
    /// out whole: `(T | undefined) & (U | undefined)` is `(T & U) |
    /// undefined` for any `T`, `U` (the checker strips `undefined`, then
    /// `null`, the same way). Any other nullish arm must meet, in some
    /// other contributor, only arms provably disjoint from it, so every
    /// term it enters is `never`: `(T | undefined) & QA` is `T & QA`, while
    /// `(T | undefined) & U` stays undistributed. `cores` is each
    /// contributor's non-nullish part in order, `None` when some
    /// contributor has none (the non-nullish product is empty);
    /// `common_nullish` is the lifted nullish arms.
    fn split_nullish_arms(&self, contributors: &[SemanticNodeId]) -> Option<NullishSplit> {
        let nullish_kind = |arm: SemanticNodeId| match self.graph().node_data(arm).as_deref() {
            Some(SemanticNodeData::Primitive(
                kind @ (PrimitiveKind::Null | PrimitiveKind::Undefined),
            )) => Some(*kind),
            _ => None,
        };
        let arm_lists: Vec<Vec<SemanticNodeId>> = contributors
            .iter()
            .map(
                |&contributor| match self.graph().node_data(contributor).as_deref() {
                    Some(SemanticNodeData::Union(members)) => members.members_arc().to_vec(),
                    _ => vec![contributor],
                },
            )
            .collect();
        if !arm_lists
            .iter()
            .flatten()
            .any(|arm| nullish_kind(*arm).is_some())
        {
            return None;
        }
        let common: Vec<PrimitiveKind> = [PrimitiveKind::Undefined, PrimitiveKind::Null]
            .into_iter()
            .filter(|kind| {
                arm_lists
                    .iter()
                    .all(|arms| arms.iter().any(|arm| nullish_kind(*arm) == Some(*kind)))
            })
            .collect();
        // A contributor that is nothing but nullish arms is no union the
        // checker strips: its pairing with every other arm must vanish.
        if arm_lists
            .iter()
            .any(|arms| arms.iter().all(|arm| nullish_kind(*arm).is_some()))
            && !arm_lists
                .iter()
                .flatten()
                .all(|arm| nullish_kind(*arm).is_some() || self.dispatch.provably_non_nullish(*arm))
        {
            return None;
        }
        let stripped: Vec<Vec<SemanticNodeId>> = arm_lists
            .into_iter()
            .map(|arms| {
                arms.into_iter()
                    .filter(|arm| !nullish_kind(*arm).is_some_and(|kind| common.contains(&kind)))
                    .collect()
            })
            .collect();
        let disjoint_from = |arm: SemanticNodeId, kind: PrimitiveKind| match nullish_kind(arm) {
            Some(other) => other != kind,
            None => self.dispatch.provably_non_nullish(arm),
        };
        for (position, arms) in stripped.iter().enumerate() {
            for &arm in arms {
                let Some(kind) = nullish_kind(arm) else {
                    continue;
                };
                let vanishes = stripped.iter().enumerate().any(|(other, other_arms)| {
                    other != position && other_arms.iter().all(|a| disjoint_from(*a, kind))
                });
                if !vanishes {
                    return None;
                }
            }
        }
        let mut cores: Option<Vec<SemanticNodeId>> = Some(Vec::with_capacity(stripped.len()));
        for arms in stripped {
            let core: Vec<SemanticNodeId> = arms
                .into_iter()
                .filter(|arm| nullish_kind(*arm).is_none())
                .collect();
            cores = match (cores, core.as_slice()) {
                (None, _) | (_, []) => None,
                (Some(mut cores), [only]) => {
                    cores.push(*only);
                    Some(cores)
                }
                (Some(mut cores), _) => {
                    cores.push(
                        self.dispatch
                            .intern_normalized_union_or_intersection(&core, true),
                    );
                    Some(cores)
                }
            };
        }
        Some(NullishSplit {
            cores,
            common_nullish: common
                .into_iter()
                .map(|kind| self.graph().intern_node(SemanticNodeData::Primitive(kind)))
                .collect(),
        })
    }

    /// Join intersection `contributors` (at least one) the member-value
    /// way, pushing the joined value onto `results`.
    fn join_intersection_contributors(
        &self,
        contributors: Vec<SemanticNodeId>,
        results: &mut Vec<SemanticNodeId>,
    ) {
        let ordered = contributors.len() >= 2
            && contributors
                .iter()
                .any(|v| value_may_contribute_call_signatures(self.graph().store(), *v));
        if let Some(distributed) = self.distribute_union_contributors(&contributors, ordered) {
            results.push(distributed);
        } else if ordered {
            // Overload-ordered carrier: a deliberate bypass of the
            // canonical (commutative) authority — reordering is
            // checker-observable through overload selection. The
            // classification fails CLOSED (order preserved) on anything
            // undecidable from the graph alone.
            results.push(self.graph().intern_node(SemanticNodeData::Intersection(
                crate::semantic_query::composite::CompositeList::ordered_carrier(Arc::from(
                    contributors.into_boxed_slice(),
                )),
            )));
        } else {
            results.push(
                self.dispatch
                    .intern_normalized_union_or_intersection(&contributors, false),
            );
        }
    }

    /// A member read through an intersection is the intersection of its
    /// constituents' member types (`createUnionOrIntersectionProperty`),
    /// which the checker DISTRIBUTES when one of them is a union:
    /// `{ v: Foo | Bar } & { v: Foo }` reads `v` as `Foo`, the `Bar & Foo`
    /// combination collapsing on its conflicting discriminant.
    fn distribute_union_contributors(
        &self,
        contributors: &[SemanticNodeId],
        ordered: bool,
    ) -> Option<SemanticNodeId> {
        let graph = self.graph();
        let factors: Vec<Vec<SemanticNodeId>> = contributors
            .iter()
            .map(|node| match graph.node_data(*node).as_deref() {
                Some(SemanticNodeData::Union(arms)) => arms.iter().copied().collect(),
                _ => vec![*node],
            })
            .collect();
        if factors.iter().all(|arms| arms.len() < 2) {
            return None;
        }
        let nullability =
            verter_session_query::flow::policy::NullabilityPolicy::from_strict_null_checks(
                self.dispatch.relation_strict_config().strict_null_checks,
            );
        self.dispatch
            .distribute_intersection(&factors, contributors, nullability, ordered, &|node| {
                self.dispatch.unwrap_identity_carrier_for_relation(node)
            })
            .map(|distributed| distributed.node)
    }

    /// Expand one node worth of work, pushing either a direct result
    /// onto `results` or sub-expansions + a combine frame onto `work` —
    /// or the read the node's expansion takes first, which
    /// [`Self::run_expansion`] stands at.
    fn expand_terminal_step(
        &mut self,
        node: SemanticNodeId,
        work: &mut Vec<ExpandFrame>,
        results: &mut Vec<SemanticNodeId>,
    ) -> Option<ExpandRead> {
        let data = match self.graph().node_data(node) {
            Some(data) => data,
            None => {
                results.push(node);
                return None;
            }
        };
        match &*data {
            // DeclPlaceholder — expand via Instantiate.
            SemanticNodeData::Opaque(QueryError::DeclPlaceholder {
                canonical_id,
                owner,
                name,
                whole_hash: _,
            }) => {
                let identity =
                    self.dispatch
                        .type_slot_for(canonical_id.clone(), *owner, name.clone());
                if let Some(alias_id) = self.alias_identity(node) {
                    if self.visited_aliases.iter().any(|a| a == &alias_id) {
                        drop(data);
                        results.push(node);
                        return None;
                    }
                    self.visited_aliases.push(alias_id);
                }
                if self.dispatch.ctx.workspace_is_package_backed(canonical_id) {
                    drop(data);
                    results.push(node);
                    return None;
                }
                drop(data);
                // Preserve the walker's surface provenance onto the
                // `Instantiate` expansion (by design): when
                // the empty-path `ProjectPath` macro-payload surface read
                // entered under `MacroTypeArgOwnBody`, the unwrapped
                // declaration's own-body members must be stamped
                // `declared_in_macro_type_arg = true`. A bare
                // `published(self.mode())` here would drop the provenance
                // and the macro-T-root own-body members would all report
                // `false`.
                let inst_context = self.dispatch.instantiate_context_for(
                    &identity.defining_canonical,
                    self.context_from_template(
                        crate::semantic_query::ProjectionReductionContext::published(self.mode())
                            .with_provenance(self.provenance()),
                    ),
                );
                return Some(ExpandRead::Query(SemanticQueryKey::Instantiate(
                    crate::semantic_query::InstantiateKey::new(
                        identity,
                        Arc::from(Vec::<SemanticNodeId>::new().into_boxed_slice()),
                        inst_context,
                    ),
                )));
            }
            // A non-empty path has selected this terminal. Empty-path
            // carriers remain addressable until a member demand reads them.
            SemanticNodeData::DeclRef { .. } | SemanticNodeData::InstantiationRef { .. }
                if self.original_path_non_empty =>
            {
                drop(data);
                return Some(ExpandRead::Carrier);
            }
            SemanticNodeData::Mapped { source, mapper }
                if matches!(self.mode(), ProjectionMode::Expanded) =>
            {
                let source = *source;
                let mapper = mapper.clone();
                let mapped_mode = self.mode();
                drop(data);
                return Some(ExpandRead::Query(SemanticQueryKey::MappedType {
                    source,
                    mapper,
                    context: self.context_from_template(
                        crate::semantic_query::ProjectionReductionContext::published(mapped_mode),
                    ),
                }));
            }
            // Open Conditional at empty-path terminal in
            // Expanded mode. Per CLAUDE.md "Macro Type Traversal Rule"
            // — open conditionals distribute the remaining path into
            // both branches; with empty path the "remaining path" is
            // empty so distribution becomes Union(true_branch,
            // false_branch) after each branch is itself expanded.
            //
            // Mirrors the Conditional arm in `advance_step` (lines
            // 280-336) which handles open conditionals at non-empty
            // path positions. Closes the inherited-emits seed
            // (`defineEmits<Mode extends 'editor' ? EditorEmits :
            // ViewerEmits>` with `Mode` unbound) by surfacing both
            // branches' emit shapes through dispatch's
            // `ProjectPath{[],Expanded}` instead of leaving a
            // top-level Conditional shell that the trampoline filter
            // `type_expr_is_expanded_surface` rejects.
            //
            // Distribution-trigger guard: only distribute when the
            // `check` is unbound (TypeParam / Infer). Concrete checks
            // that produced a deferred shell because
            // `execute(SemanticQueryKey::Relate)` returned `Unknown`
            // (e.g., a structural relation the
            // shallow check can't decide) MUST NOT distribute — the
            // relation may still resolve at a more concrete callsite
            // (after substitutions land), and a premature distribute
            // would falsely Union the false branch into a result that
            // is actually true-branch-only. CLAUDE.md "open
            // conditionals" semantics scope distribution to unbound
            // checks; concrete-check Unknowns are deferred reductions,
            // not open conditionals.
            SemanticNodeData::Conditional {
                check,
                extends,
                distributive,
                true_branch_ref,
                false_branch_ref,
                pending,
                ..
            } if matches!(self.mode(), ProjectionMode::Expanded)
                && matches!(
                    self.graph().node_data(*check).as_deref(),
                    Some(
                        SemanticNodeData::TypeParam { .. }
                            | SemanticNodeData::Infer { .. }
                            | SemanticNodeData::InferRef { .. }
                    )
                ) =>
            {
                let true_branch = self.dispatch.apply_conditional_branch_pending(
                    *true_branch_ref,
                    pending.as_deref(),
                    true,
                );
                let false_branch = self.dispatch.apply_conditional_branch_pending(
                    *false_branch_ref,
                    pending.as_deref(),
                    false,
                );
                let parent = if pending.is_some() {
                    self.graph().intern_preserving_scope(
                        node,
                        SemanticNodeData::Conditional {
                            check: *check,
                            extends: *extends,
                            true_branch_ref: true_branch,
                            false_branch_ref: false_branch,
                            distributive: *distributive,
                            pending: None,
                        },
                    )
                } else {
                    node
                };
                drop(data);
                let arms: Arc<[SemanticNodeId]> =
                    Arc::from(vec![true_branch, false_branch].into_boxed_slice());
                work.push(ExpandFrame::CombineUnion {
                    parent,
                    originals: Arc::clone(&arms),
                });
                for arm in arms.iter().rev() {
                    work.push(ExpandFrame::Expand(*arm));
                }
            }
            SemanticNodeData::Intersection(arms) => {
                let arms = arms.members_arc();
                drop(data);
                if arms.is_empty() {
                    results.push(node);
                    return None;
                }
                work.push(ExpandFrame::CombineIntersection {
                    parent: node,
                    originals: Arc::clone(&arms),
                });
                for arm in arms.iter().rev() {
                    work.push(ExpandFrame::Expand(*arm));
                }
            }
            SemanticNodeData::Union(arms) => {
                let arms = arms.members_arc();
                drop(data);
                if arms.is_empty() {
                    results.push(node);
                    return None;
                }
                work.push(ExpandFrame::CombineUnion {
                    parent: node,
                    originals: Arc::clone(&arms),
                });
                for arm in arms.iter().rev() {
                    work.push(ExpandFrame::Expand(*arm));
                }
            }
            SemanticNodeData::MergedDecl { contributors } => {
                // Reduce the peer-merged surface, then expand the merged object.
                let contributors = contributors.share();
                drop(data);
                let merged = self.dispatch.reduce_merged_decl(&contributors);
                work.push(ExpandFrame::Expand(merged));
            }
            _ => {
                drop(data);
                results.push(node);
            }
        }
        None
    }

    /// Rebuild an Intersection / Union arm list from the top `originals.len()`
    /// entries on `results`. If every expanded arm is identity to its
    /// original, push the parent id unchanged (avoids spurious
    /// re-interning); otherwise intern the rebuilt compound.
    fn combine_expanded_arms(
        &mut self,
        parent: SemanticNodeId,
        originals: &[SemanticNodeId],
        results: &mut Vec<SemanticNodeId>,
        kind: ExpansionCombineKind,
    ) {
        let n = originals.len();
        let start = results.len().saturating_sub(n);
        let expanded: Vec<SemanticNodeId> = results.drain(start..).collect();
        verter_debug_assert_eq!(
            expanded.len(),
            n,
            "ExpandFrame combine: expected {n} prior arm results, saw {}",
            expanded.len()
        );
        if expanded.iter().zip(originals.iter()).all(|(a, b)| a == b) {
            results.push(parent);
            return;
        }
        // Carrier-semantics dispatch on the ORIGINAL composite's at-rest
        // origin category: the expansion of a canonical/authored composite
        // is a DERIVED projection result and routes through the canonical
        // authority (two reference arms expanding to the same surface
        // collapse — `T | T = T` over the expansion output — while the
        // authored shell stays recoverable via `parent`); an ordered
        // carrier (or any category whose order was not proven re-decidable)
        // keeps the order- and arity-preserving rebuild verbatim.
        let is_union = matches!(kind, ExpansionCombineKind::Union);
        let category = self
            .graph()
            .node_data(parent)
            .as_deref()
            .and_then(SemanticNodeData::composite_members)
            .map(crate::semantic_query::composite::CompositeMembers::origin_category);
        let re_decides = category.is_some_and(|category| {
            self.dispatch
                .composite_rebuild_re_decides(category, &expanded, is_union)
        });
        let rebuilt = if re_decides {
            self.dispatch
                .intern_normalized_union_or_intersection(&expanded, is_union)
        } else {
            match kind {
                ExpansionCombineKind::Intersection => {
                    let expanded = Arc::from(expanded.into_boxed_slice());
                    self.graph()
                        .intern_node(SemanticNodeData::Intersection(match category {
                            Some(category) => {
                                crate::semantic_query::composite::CompositeList::rebuilt_from(
                                    category, expanded,
                                )
                            }
                            None => {
                                crate::semantic_query::composite::CompositeList::preserving_rebuild(
                                    expanded,
                                )
                            }
                        }))
                }
                ExpansionCombineKind::Union => self.graph().intern_node(SemanticNodeData::Union(
                    crate::semantic_query::composite::CompositeList::preserving_rebuild(Arc::from(
                        expanded.into_boxed_slice(),
                    )),
                )),
            }
        };
        results.push(rebuilt);
    }

    // ──────────────────────────────────────────────────────────────────
    //  Shallow-mode terminal-surface synthesis (iterative).
    //
    //  Drives a heap-backed worklist that walks Object / Intersection /
    //  Union / InstantiationRef / Conditional / Mapped / Alias arms and
    //  emits one merged `SemanticNodeData::Object` surface per request.
    //  The synthesiser is intentionally non-recursive: stack depth is
    //  O(1) for inputs of any width because the worklist lives on the
    //  heap. The 100-arm intersection invariant is enforced by
    //  `shallow_walker_stack_depth_bounded_for_100_intersection`.
    //
    //  Pathological-input cap: the walker tracks a `visited` set keyed
    //  by `(node, target_marker)`. When the cap (10_000 entries) fires,
    //  the walker emits `ShallowDiagnostic::PathologicalInput`, sets
    //  `cache_suppress = true`, and stops the worklist. The dispatch
    //  layer threads `cache_suppress` into `QueryBuildOutput` so the
    //  memo refuses warm publish.
    // ──────────────────────────────────────────────────────────────────

    /// Iterative shallow-mode terminal-surface synthesis. Returns the
    /// interned `SemanticNodeData::Object` id whose surface holds the
    /// merged members per the per-arm semantics described above.
    fn expand_empty_path_shallow_terminal_surface(
        &mut self,
        node: SemanticNodeId,
    ) -> SemanticNodeId {
        self.shallow_terminal_surface(node, SurfacelessWalk::EmptySurface)
    }

    /// The shallow surface of a projected path's CARRIER terminal (a
    /// reference or deferred shell), or the carrier itself when nothing
    /// its body reaches contributes a surface — `type S = string`
    /// projected through `{ s: S }['s']` is the reference, not `{}`.
    fn shallow_terminal_surface_or_self(&mut self, node: SemanticNodeId) -> SemanticNodeId {
        self.shallow_terminal_surface(node, SurfacelessWalk::KeepTerminal)
    }

    /// Whether a projected path's terminal has a one-level surface to
    /// synthesise (see [`ProjectedTerminalSurface`]). Syntactic over the
    /// terminal's own node: a transparent `Alias` classifies its target,
    /// a union or an intersection classifies from its arms (`1 & (1 | 2)`
    /// and `string & { tag: 1 }` are types of their own, not the members
    /// of a surface), and nothing is dispatched.
    fn projected_terminal_surface(&self, node: SemanticNodeId) -> ProjectedTerminalSurface {
        let mut visited: rustc_hash::FxHashSet<SemanticNodeId> = rustc_hash::FxHashSet::default();
        let mut stack = vec![node];
        let mut verdict = ProjectedTerminalSurface::Structural;
        while let Some(current) = stack.pop() {
            if !visited.insert(current) {
                continue;
            }
            let Some(data) = self.graph().node_data(current) else {
                return ProjectedTerminalSurface::Surfaceless;
            };
            match &*data {
                SemanticNodeData::Object(_)
                | SemanticNodeData::MergedDecl { .. }
                | SemanticNodeData::ObjectSpreadProgram(_) => {}
                SemanticNodeData::Alias(target) => stack.push(*target),
                SemanticNodeData::Union(arms) => stack.extend(arms.iter().copied()),
                SemanticNodeData::Intersection(arms) => stack.extend(arms.iter().copied()),
                SemanticNodeData::DeclRef { .. }
                | SemanticNodeData::InstantiationRef { .. }
                | SemanticNodeData::BareRef(_)
                | SemanticNodeData::ImportType(_)
                | SemanticNodeData::Opaque(QueryError::DeclPlaceholder { .. })
                | SemanticNodeData::Mapped { .. }
                | SemanticNodeData::Conditional { .. }
                | SemanticNodeData::IndexedAccess { .. } => {
                    verdict = ProjectedTerminalSurface::Carrier;
                }
                _ => return ProjectedTerminalSurface::Surfaceless,
            }
        }
        verdict
    }

    /// The one iterative synthesis behind both Shallow terminals; see
    /// [`SurfacelessWalk`] for what a walk that contributed nothing
    /// returns.
    fn shallow_terminal_surface(
        &mut self,
        node: SemanticNodeId,
        surfaceless: SurfacelessWalk,
    ) -> SemanticNodeId {
        // Fast path: an already-materialised `Object` root needs no
        // synthesis. The root seed carries no member-role override, no
        // heritage overlay, and no provenance downgrade (those
        // transformations exist only on non-root frames — heritage
        // restamping, macro-arg stamping, and transparent-carrier
        // provenance all enter via arm descent), so the owned walk below
        // would round-trip the surface through `ShallowSurface` and
        // re-intern a member-for-member identical payload. Returning the
        // original id preserves the node's interned identity and origin
        // scope and skips the worklist / buffer-map / visited-set
        // allocations plus two full member-vector clones.
        //
        // The ONE normalisation the rebuild performs is deriving
        // `has_index_signature` from the carried `index_signatures`
        // (`surface_view_from_shallow`), so an Object whose flag is
        // inconsistent with its list (reachable via intrinsic/lib-backed
        // surfaces) keeps the owned rebuild path.
        if let Some(data) = self.graph().node_data(node) {
            if let SemanticNodeData::Object(view) = &*data {
                // Flag-consistency gate, minimised per clippy: `flag !=
                // is_empty()` ⇔ `flag == !is_empty()` — i.e. the stored
                // flag already equals what the rebuild would derive.
                if view.has_known_index_signature() != view.index_signatures.is_empty() {
                    // Keep the frame-depth probe truthful: this walk
                    // consumed the equivalent of the single root frame.
                    LAST_SHALLOW_WALKER_MAX_FRAMES.store(1, Ordering::Relaxed);
                    return node;
                }
            }
        }
        // An `ObjectSpreadProgram` root is a construction program, not a
        // surface: only a single CLOSED alternative may materialise a
        // closed `Object`; open / multi-alternative formulas and
        // projection failures return the typed open evidence (the
        // program itself) with `result_is_partial` + `cache_suppress` —
        // never a fabricated closed surface.
        if matches!(
            self.graph().node_data(node).as_deref(),
            Some(SemanticNodeData::ObjectSpreadProgram(_))
        ) {
            let surface_node = self.program_root_shallow_surface(node);
            LAST_SHALLOW_WALKER_MAX_FRAMES.store(1, Ordering::Relaxed);
            return surface_node;
        }
        let span = tracing::debug_span!(
            target: "verter::dispatch::walk",
            "walk_shallow_surface",
            root = ?node,
            mode = "Shallow"
        );
        let _enter = span.enter();

        // Production default. Tests may opt in to a smaller cap via
        // the engine policy's `walker_pathological_cap`
        // so the cap-fire path is reachable on hermetic fixtures
        // without requiring a 10_000-node corpus.
        const PATHOLOGICAL_CAP_DEFAULT: usize = 10_000;
        let pathological_cap: usize = self
            .dispatch
            .policy
            .walker_pathological_cap
            .unwrap_or(PATHOLOGICAL_CAP_DEFAULT);

        // Per-arm buffers: each Intersection / Union allocates a fresh
        // buffer id; arm Visit frames push their result into the
        // corresponding slot via `contribute_surface`. The Flush*
        // frames consume the buffer and push the merged surface up to
        // the parent target.
        let mut intersection_buffers: rustc_hash::FxHashMap<usize, Vec<Option<ShallowSurface>>> =
            rustc_hash::FxHashMap::default();
        let mut union_buffers: rustc_hash::FxHashMap<usize, Vec<Option<ShallowSurface>>> =
            rustc_hash::FxHashMap::default();
        let mut next_buffer_id: usize = 0;

        // Root contribution slot. Holds the synthesised surface once
        // the worklist drains. None until the walker assigns to it.
        let mut root_contribution: Option<ShallowSurface> = None;

        // Cycle / idempotency detection: keyed by the visited node id
        // and the target slot it would contribute to. Repeating the
        // same `(node, target)` pair indicates either a true graph
        // cycle (Foo<T> = { self: Foo<T> }) or an idempotent arm
        // (T & T contributes once). We short-circuit either case with
        // a diagnostic and an empty contribution.
        let mut visited: rustc_hash::FxHashSet<(SemanticNodeId, BufferTarget)> =
            rustc_hash::FxHashSet::default();

        // Idempotent merges: a node whose contribution to an intersection
        // merge — an interface's heritage included — is complete adds
        // nothing when a second path reaches it under the same overrides
        // (`A & A` is `A`; a heritage diamond inherits its shared base
        // once). Each node is walked once per merge, so a diamond costs its
        // distinct declarations, not its paths. A visit still in progress
        // (a heritage cycle back to an ancestor) is no completed
        // contribution and walks on as before.
        let mut merge_scopes: rustc_hash::FxHashMap<usize, MergeScope> =
            rustc_hash::FxHashMap::default();
        let mut pending: rustc_hash::FxHashMap<BufferTarget, Vec<MergedVisit>> =
            rustc_hash::FxHashMap::default();
        let mut merged: rustc_hash::FxHashSet<MergedVisit> = rustc_hash::FxHashSet::default();
        self.filled_shallow_slots.clear();

        // Frame-depth high-water mark for the probe used by
        // `shallow_walker_stack_depth_bounded_for_100_intersection`.
        // Reset to 0 each call so concurrent-safe single-threaded use
        // observes only the current walk's depth.
        let mut max_depth: usize = 0;
        LAST_SHALLOW_WALKER_MAX_FRAMES.store(0, Ordering::Relaxed);

        // Worklist seeded with a Visit on the input node, contributing
        // to the root slot. No role override at the root — roles are baked at
        // lowering / assigned at heritage-arm descent.
        let mut work: Vec<Frame> = Vec::with_capacity(8);
        work.push(Frame::Visit {
            node,
            target: BufferTarget::Root,
            member_role_override: None,
            heritage_overlay_body: false,
            // Root seed: no transparent-carrier downgrade yet. The walk's
            // constructing context provenance (`self.provenance()`) applies
            // until a transparent carrier is crossed.
            provenance_override: None,
        });

        while let Some(frame) = work.pop() {
            // A filled slot completes every visit that was to fill it.
            for slot in self.filled_shallow_slots.drain(..) {
                if let Some(done) = pending.remove(&slot) {
                    merged.extend(done);
                }
            }
            if work.len() + 1 > max_depth {
                max_depth = work.len() + 1;
            }
            // Pathological-input guard.
            if visited.len() >= pathological_cap {
                tracing::warn!(
                    target: "verter::dispatch::walk",
                    root = ?node,
                    visited_count = visited.len(),
                    cap = pathological_cap,
                    "walker_pathological_input_cap"
                );
                self.walker_diagnostics
                    .push(ShallowDiagnostic::PathologicalInput { root: node });
                self.cache_suppress = true;
                self.mark_partial_with(crate::semantic_query::PartialReasonSet::empty());
                break;
            }
            match frame {
                Frame::Visit {
                    node: cur,
                    target,
                    member_role_override,
                    heritage_overlay_body,
                    provenance_override,
                } => {
                    tracing::trace!(
                        target: "verter::dispatch::walk",
                        node = ?cur,
                        target = ?target,
                        "walker_visit"
                    );
                    let merge_visit = MergedVisit {
                        node: cur,
                        scope: MergeScope::of(target, &merge_scopes),
                        member_role_override,
                        heritage_overlay_body,
                        provenance_override,
                    };
                    if merged.contains(&merge_visit) {
                        self.contribute_surface(
                            target,
                            &mut root_contribution,
                            &mut intersection_buffers,
                            &mut union_buffers,
                            None,
                        );
                        continue;
                    }
                    if !visited.insert((cur, target)) {
                        // Same `(node, target)` already visited — a
                        // duplicate arm or a graph cycle. Contribute
                        // empty so the merge does not stall on a self-
                        // reference, and emit a structured diagnostic.
                        let diag = ShallowDiagnostic::DuplicateArmShortCircuited { node: cur };
                        self.walker_diagnostics.push(diag);
                        self.contribute_surface(
                            target,
                            &mut root_contribution,
                            &mut intersection_buffers,
                            &mut union_buffers,
                            None,
                        );
                        continue;
                    }
                    pending.entry(target).or_default().push(merge_visit);
                    self.visit_shallow_node(
                        cur,
                        target,
                        member_role_override,
                        heritage_overlay_body,
                        provenance_override,
                        &mut work,
                        &mut intersection_buffers,
                        &mut union_buffers,
                        &mut next_buffer_id,
                        &mut merge_scopes,
                        &mut root_contribution,
                    );
                }
                Frame::VisitArmAt {
                    arms,
                    arm_index,
                    buffer_id,
                    kind,
                    member_role_override,
                    heritage_overlay,
                    provenance_override,
                } => {
                    if arm_index >= arms.len() {
                        // No more arms — the queued FlushIntersection /
                        // FlushUnion (sitting under this frame in the
                        // worklist) drains the buffer.
                        continue;
                    }
                    let target = match kind {
                        ArmKind::Intersection => BufferTarget::Intersection {
                            buffer_id,
                            arm_index,
                        },
                        ArmKind::Union => BufferTarget::Union {
                            buffer_id,
                            arm_index,
                        },
                    };
                    let arm = arms[arm_index];
                    // Re-queue the iterator for the next arm BEFORE
                    // pushing the Visit so LIFO pop order processes
                    // the current arm first; the next-arm iterator
                    // sits beneath it on the worklist.
                    if arm_index + 1 < arms.len() {
                        work.push(Frame::VisitArmAt {
                            arms: Arc::clone(&arms),
                            arm_index: arm_index + 1,
                            buffer_id,
                            kind,
                            member_role_override,
                            heritage_overlay,
                            provenance_override,
                        });
                    }
                    // Per-arm role override (by design): a
                    // heritage-overlay body's REFERENCE-carrier arms are
                    // `extends`/`implements` heritage — visit them with
                    // `Some(Heritage)` so their inherited members (which the
                    // base lowered as its own body) become `Heritage` relative
                    // to the consuming declaration. The own `Object` arm keeps
                    // its lowered `OwnBody` role (no override). Ordinary
                    // intersections / unions just inherit the parent override.
                    let arm_role_override =
                        if heritage_overlay && !arm_is_object_surface(self.graph().store(), arm) {
                            Some(crate::semantic_query::MemberMergeRole::Heritage)
                        } else {
                            member_role_override
                        };
                    work.push(Frame::Visit {
                        node: arm,
                        target,
                        member_role_override: arm_role_override,
                        heritage_overlay_body: false,
                        // Arm descent inherits the parent's transparent-carrier
                        // downgrade: a union/intersection nested under a
                        // crossed transparent carrier keeps the structural
                        // provenance for its members.
                        provenance_override,
                    });
                }
                Frame::FlushIntersection {
                    buffer_id,
                    parent_target,
                    node: intersection,
                } => {
                    let mut arm_surfaces =
                        intersection_buffers.remove(&buffer_id).unwrap_or_default();
                    // One-live-arm wrapper: the intersection merge is the
                    // identity for a single contributing surface
                    // (`merge_intersection_surfaces_with_graph` clones it
                    // verbatim), so MOVE the owned surface out of the
                    // drained buffer instead of cloning its member vector.
                    let live_count = arm_surfaces.iter().filter(|s| s.is_some()).count();
                    let merged = if live_count == 1 {
                        arm_surfaces.iter_mut().find_map(std::mem::take)
                    } else {
                        let mut canonical_evidence =
                            crate::project_semantic_dispatch::canonical_algebra::CanonicalEvidence::default();
                        let merged = merge_intersection_surfaces_with_graph(
                            self.graph(),
                            &arm_surfaces,
                            self.dispatch.construction_meter(),
                            &mut canonical_evidence,
                        );
                        self.dispatch.deposit_canonical_evidence(canonical_evidence);
                        merged
                    };
                    // The signature lists come from `SignaturesOfType`, which
                    // answers a heritage body (an interface/class declaration)
                    // by concatenation and any other intersection by the
                    // intersection rules. Arms that are all bare signatures
                    // (an overload group) contribute no member surface, yet
                    // the intersection is the callable their signatures make.
                    let merged = match merged {
                        Some(surface) => {
                            Some(self.with_discovered_signatures(intersection, surface))
                        }
                        None => {
                            let callable = self.with_discovered_signatures(
                                intersection,
                                ShallowSurface::from_entries(Vec::new(), None),
                            );
                            (!callable.entries.is_empty()).then_some(callable)
                        }
                    };
                    self.contribute_surface(
                        parent_target,
                        &mut root_contribution,
                        &mut intersection_buffers,
                        &mut union_buffers,
                        merged,
                    );
                }
                Frame::FlushObjectFilter {
                    buffer_id,
                    keys,
                    parent_target,
                } => {
                    let mut slots = intersection_buffers.remove(&buffer_id).unwrap_or_default();
                    let source_surface = slots.pop().flatten();
                    let filtered = source_surface
                        .map(|surface| self.apply_pick_filter_to_surface(surface, &keys));
                    self.contribute_surface(
                        parent_target,
                        &mut root_contribution,
                        &mut intersection_buffers,
                        &mut union_buffers,
                        filtered,
                    );
                }
                Frame::FlushUnion {
                    buffer_id,
                    parent_target,
                    union_node,
                } => {
                    let arm_surfaces = union_buffers.remove(&buffer_id).unwrap_or_default();
                    // Emit a UnionArmEmpty diagnostic per arm that
                    // produced no contribution — informs consumers that
                    // a non-Object arm was encountered.
                    for (arm_index, surf) in arm_surfaces.iter().enumerate() {
                        if surf.is_none() {
                            self.walker_diagnostics
                                .push(ShallowDiagnostic::UnionArmEmpty {
                                    union_node,
                                    arm_index,
                                });
                        }
                    }
                    // Vue macro object-surface publication enumerates
                    // the UNION of arm members; ordinary `ProjectPath` /
                    // `keyof` uses the TS common-member intersection. The
                    // demand axis on the walker's context selects the rule;
                    // both are cache-keyed in distinct slots
                    // (`MacroSurfaceShallow` vs the `Shallow` publication
                    // slot) so they never collide.
                    let merged = {
                        let mut canonical_evidence =
                            crate::project_semantic_dispatch::canonical_algebra::CanonicalEvidence::default();
                        let merged = if self.context.is_macro_object_surface() {
                            merge_union_surfaces_for_macro(
                                self.graph(),
                                &arm_surfaces,
                                self.dispatch.construction_meter(),
                                &mut canonical_evidence,
                            )
                        } else {
                            merge_union_surfaces(
                                self.graph(),
                                &arm_surfaces,
                                self.dispatch.construction_meter(),
                                &mut canonical_evidence,
                            )
                        };
                        self.dispatch.deposit_canonical_evidence(canonical_evidence);
                        merged
                    };
                    self.contribute_surface(
                        parent_target,
                        &mut root_contribution,
                        &mut intersection_buffers,
                        &mut union_buffers,
                        merged,
                    );
                }
            }
        }

        LAST_SHALLOW_WALKER_MAX_FRAMES.store(max_depth, Ordering::Relaxed);
        if let Some(error) = self.surface_failure.take() {
            return self.dispatch.opaque(error);
        }

        // An open / multi-alternative construction program contributed
        // anywhere in this walk: no honest closed `Object` exists for the
        // merged surface (`SurfaceView::closed()` is total and would prove
        // absence of every key the open arm omitted). Return the walk's
        // ROOT node as the typed open evidence — positive-only consumers
        // read positive evidence through the correlated projection path.
        // Only a walk with no open-spread evidence may intern `Object`.
        if self.open_spread_partial {
            return node;
        }

        // Materialise the root contribution into a SurfaceView and
        // intern it. Empty contribution → empty Object surface, unless the
        // caller keeps a surfaceless terminal as itself.
        let surface_view = match (root_contribution, surfaceless) {
            (Some(surface), _) => surface_view_from_shallow(&surface),
            (None, SurfacelessWalk::EmptySurface) => empty_surface_view(),
            (None, SurfacelessWalk::KeepTerminal) => return node,
        };
        self.graph()
            .intern_node(SemanticNodeData::Object(surface_view))
    }

    /// Empty-path Shallow terminal over an `ObjectSpreadProgram` root.
    /// `SurfaceView::closed()` is total, so a single CLOSED alternative
    /// materialises a closed `Object` (the exact complete surface), and a
    /// correlated multi-alternative formula takes the ONE shared
    /// closed-domain disposition ([`Self::closed_merge_of_formula`]):
    /// with every alternative closed, the demand's own union rule merges
    /// the alternatives exactly the way the plain-union flush does.
    /// Any other shape — an open residual, an alternative that does not
    /// close, a projection failure — returns the construction program
    /// itself as the typed open evidence with `result_is_partial` +
    /// `cache_suppress` set and the `OpenSpreadProgram` diagnostic —
    /// mirroring the open-safe Key path; consumers that need positive
    /// member names go through the correlated spread query.
    fn program_root_shallow_surface(&mut self, node: SemanticNodeId) -> SemanticNodeId {
        match self.project_program_for_shallow(node) {
            ProgramShallowProjection::SingleClosed(view) => {
                self.graph().intern_node(SemanticNodeData::Object(view))
            }
            ProgramShallowProjection::OpenOrCorrelated(alternatives) => {
                match self.closed_merge_of_formula(&alternatives) {
                    Some(merged) => self
                        .graph()
                        .intern_node(SemanticNodeData::Object(surface_view_from_shallow(&merged))),
                    None => {
                        self.mark_open_spread_partial(node);
                        node
                    }
                }
            }
            ProgramShallowProjection::Recursive | ProgramShallowProjection::Failed => {
                self.mark_open_spread_partial(node);
                node
            }
        }
    }

    /// Project a program at the Shallow terminal and classify the formula:
    /// only a single closed alternative is an honest closed surface.
    fn project_program_for_shallow(&self, node: SemanticNodeId) -> ProgramShallowProjection {
        match self.dispatch.project_object_spread_for_consumer(
            node,
            crate::semantic_query::ObjectProjectionSelector::Surface,
            self.context,
        ) {
            QueryResult::Value(formula) => {
                let Ok(alternatives) = self.dispatch.object_spread_alternatives(&formula) else {
                    return ProgramShallowProjection::Failed;
                };
                if let [only] = alternatives.as_slice() {
                    if let Some(view) = only
                        .closed()
                        .and_then(|closed| closed.to_closed_surface_view())
                    {
                        return ProgramShallowProjection::SingleClosed(view);
                    }
                }
                ProgramShallowProjection::OpenOrCorrelated(alternatives)
            }
            QueryResult::Recursive(_) => ProgramShallowProjection::Recursive,
            QueryResult::Error(_) => ProgramShallowProjection::Failed,
        }
    }

    /// The ONE closed-domain disposition of a correlated multi-alternative
    /// spread formula, shared by the program-root terminal and the
    /// nested-program arm so the two halves can never disagree about
    /// whether the formula is open.
    ///
    /// When EVERY alternative closes, each branch's key set is proven, so
    /// the formula is exactly the distributed union of its alternatives —
    /// the same fact a plain `A | B` object union presents, which this
    /// walker already merges WITHOUT a partial flag. The merge therefore
    /// rides the demand's own union rule: the Vue macro union-of-members
    /// rule under a macro object-surface demand
    /// (`merge_union_surfaces_for_macro` — `defineProps<A | B>()` declares
    /// every arm's members), the common-member rule otherwise
    /// (`merge_union_surfaces` — the plain-union flush's own). `None`
    /// only when some alternative stays open — the merged surface can
    /// never claim a closed domain for an open branch.
    fn closed_merge_of_formula(
        &self,
        alternatives: &[crate::semantic_query::ObjectProjectionAlternative],
    ) -> Option<ShallowSurface> {
        let arms: Option<Vec<ShallowSurface>> = alternatives
            .iter()
            .map(|alternative| {
                // The alternative is closed, so every member's evidence is
                // Proven and the conversion is lossless.
                alternative
                    .closed()
                    .and_then(|closed| closed.to_closed_surface_view())
                    .map(|_view| {
                        shallow_surface_from_projection_alternative(self.graph(), alternative)
                    })
            })
            .collect();
        arms.and_then(|arms| {
            let arms = arms.into_iter().map(Some).collect::<Vec<_>>();
            let mut canonical_evidence =
                crate::project_semantic_dispatch::canonical_algebra::CanonicalEvidence::default();
            let merged = if self.context.is_macro_object_surface() {
                merge_union_surfaces_for_macro(
                    self.graph(),
                    &arms,
                    self.dispatch.construction_meter(),
                    &mut canonical_evidence,
                )
            } else {
                merge_union_surfaces(
                    self.graph(),
                    &arms,
                    self.dispatch.construction_meter(),
                    &mut canonical_evidence,
                )
            };
            self.dispatch.deposit_canonical_evidence(canonical_evidence);
            merged
        })
    }

    /// Flag the walk partial + uncacheable because the request was
    /// cancelled mid-flight.
    ///
    /// Cancelled work is RETURN-ONLY. Whatever the walk has assembled so
    /// far was built against a request that has been told to stop, so it
    /// is never a complete answer and must never warm a candidate a later
    /// reader could take as one.
    fn mark_cancelled_partial(&mut self) {
        self.cache_suppress = true;
        self.mark_partial_with(crate::semantic_query::PartialReasonSet::CANCELLED);
    }

    /// Flag the read partial + uncacheable and record the explicit
    /// open-spread diagnostic — the shared honesty channel for every
    /// program root / arm that cannot materialise a closed surface.
    fn mark_open_spread_partial(&mut self, node: SemanticNodeId) {
        self.mark_partial_with(crate::semantic_query::PartialReasonSet::empty());
        self.cache_suppress = true;
        self.open_spread_partial = true;
        self.walker_diagnostics
            .push(ShallowDiagnostic::OpenSpreadProgram { node });
    }

    /// Visit one node in the shallow-mode worklist. Branches per node
    /// shape and either contributes a surface immediately (Object,
    /// Function, Primitive, Literal, TypeParam, Infer, etc.) or pushes
    /// child Visits + a flush frame onto the worklist (Intersection,
    /// Union, Mapped, InstantiationRef, Conditional, Alias).
    #[allow(clippy::too_many_arguments)]
    /// Replace the call/construct entries of `surface` — the shallow merge of
    /// `intersection`'s arms — with the signature-discovery authority's answer
    /// for `intersection`.
    ///
    /// The merge keeps each arm's call/construct entries with identity dedup,
    /// and drops a bare signature arm altogether. Those lists reach semantic
    /// readers once the surface is interned as an object, so they must be the
    /// kernel's (signature-equivalence dedup, result-aware overload identity,
    /// constructor/mixin composition), never an alternative authority. A
    /// surface with no signature entries over arms with none is returned as is.
    /// When discovery does not settle, the surface keeps its presentation
    /// lists: the discovery read already folded its partial rails, so the
    /// answer this surface feeds is never admitted.
    fn with_discovered_signatures(
        &self,
        intersection: SemanticNodeId,
        surface: ShallowSurface,
    ) -> ShallowSurface {
        let has_signature_entries = surface.entries.iter().any(|entry| {
            matches!(
                entry,
                ShallowSurfaceEntry::CallSignature(_) | ShallowSurfaceEntry::ConstructSignature(_)
            )
        });
        let has_bare_callable_arm = match self.graph().node_data(intersection).as_deref() {
            Some(SemanticNodeData::Intersection(arms)) => arms.iter().any(|arm| {
                matches!(
                    self.graph().node_data(*arm).as_deref(),
                    Some(
                        SemanticNodeData::Signature { .. } | SemanticNodeData::DeferredCallable(_)
                    )
                )
            }),
            _ => false,
        };
        if !has_signature_entries && !has_bare_callable_arm {
            return surface;
        }
        let Ok((calls, constructs)) = self.dispatch.shared_signature_buckets(intersection) else {
            return surface;
        };
        let mut entries = Vec::with_capacity(surface.entries.len());
        let mut calls_placed = false;
        let mut constructs_placed = false;
        for entry in surface.entries {
            match entry {
                ShallowSurfaceEntry::CallSignature(_) => {
                    if !calls_placed {
                        calls_placed = true;
                        entries.extend(
                            calls
                                .iter()
                                .copied()
                                .map(ShallowSurfaceEntry::CallSignature),
                        );
                    }
                }
                ShallowSurfaceEntry::ConstructSignature(_) => {
                    if !constructs_placed {
                        constructs_placed = true;
                        entries.extend(
                            constructs
                                .iter()
                                .copied()
                                .map(ShallowSurfaceEntry::ConstructSignature),
                        );
                    }
                }
                other => entries.push(other),
            }
        }
        if !calls_placed {
            entries.extend(calls.into_iter().map(ShallowSurfaceEntry::CallSignature));
        }
        if !constructs_placed {
            entries.extend(
                constructs
                    .into_iter()
                    .map(ShallowSurfaceEntry::ConstructSignature),
            );
        }
        ShallowSurface::from_entries(entries, surface.keyspace)
    }

    fn visit_shallow_node(
        &mut self,
        cur: SemanticNodeId,
        target: BufferTarget,
        member_role_override: Option<crate::semantic_query::MemberMergeRole>,
        heritage_overlay_body: bool,
        provenance_override: Option<crate::semantic_query::SurfaceProvenanceContext>,
        work: &mut Vec<Frame>,
        intersection_buffers: &mut rustc_hash::FxHashMap<usize, Vec<Option<ShallowSurface>>>,
        union_buffers: &mut rustc_hash::FxHashMap<usize, Vec<Option<ShallowSurface>>>,
        next_buffer_id: &mut usize,
        merge_scopes: &mut rustc_hash::FxHashMap<usize, MergeScope>,
        root_contribution: &mut Option<ShallowSurface>,
    ) {
        let data = match self.graph().node_data(cur) {
            Some(d) => d,
            None => {
                self.contribute_surface(
                    target,
                    root_contribution,
                    intersection_buffers,
                    union_buffers,
                    None,
                );
                return;
            }
        };
        match &*data {
            // An unreduced operation contributes NO surface of its own.
            SemanticNodeData::IntrinsicApplication { .. } => {
                drop(data);
                self.contribute_surface(
                    target,
                    root_contribution,
                    intersection_buffers,
                    union_buffers,
                    None,
                );
            }
            SemanticNodeData::MergedDecl { contributors } => {
                // Peer-merge the same-name interface contributors, then RE-VISIT
                // the reduced node. The reducer applies declaration-merge member
                // rules (union + overload accumulation) over the own bodies and
                // emits either a bare `Object` (no heritage) or an
                // `Intersection([heritage…, own_Object])`. Re-visiting routes the
                // Intersection through the heritage-overlay path so inherited
                // members surface and own members shadow them — exactly the same
                // resolution a single `interface extends Base` body receives.
                let contributors = contributors.share();
                drop(data);
                let merged = self.dispatch.reduce_merged_decl(&contributors);
                work.push(Frame::Visit {
                    node: merged,
                    target,
                    member_role_override,
                    heritage_overlay_body: true,
                    provenance_override,
                });
            }
            SemanticNodeData::Object(view) => {
                let mut surface = ShallowSurface::from_object(view);
                drop(data);
                // Apply the heritage role override (by design):
                // when this Object was reached through a consuming
                // declaration's `extends`/`implements` heritage carrier, its
                // members (which the base lowered as its OWN body) become
                // `Heritage` relative to the consuming declaration, so the
                // own-body-shadows-heritage merge fires.
                if let Some(role) = member_role_override {
                    for member in &mut surface.members {
                        member.merge_role = self.context.stamp_role(role);
                    }
                }
                self.contribute_surface(
                    target,
                    root_contribution,
                    intersection_buffers,
                    union_buffers,
                    Some(surface),
                );
            }
            SemanticNodeData::Intersection(arms) => {
                // An interface or class body is a heritage overlay however
                // it was reached: its own body shadows what it inherits.
                let heritage_body = arms.origin_category()
                    == crate::semantic_query::composite::CompositeOriginCategory::Heritage;
                let arms = arms.members_arc();
                drop(data);
                let buffer_id = *next_buffer_id;
                *next_buffer_id += 1;
                intersection_buffers.insert(buffer_id, std::iter::repeat_with(|| None).take(arms.len()).collect::<Vec<_>>());
                // Its arms merge into the merge it contributes to.
                merge_scopes.insert(buffer_id, MergeScope::of(target, merge_scopes));
                // Push the flush frame BEFORE the iterator frame so
                // LIFO pop order executes the flush after every arm
                // has contributed.
                work.push(Frame::FlushIntersection {
                    buffer_id,
                    parent_target: target,
                    node: cur,
                });
                if !arms.is_empty() {
                    work.push(Frame::VisitArmAt {
                        arms,
                        arm_index: 0,
                        buffer_id,
                        kind: ArmKind::Intersection,
                        // Propagate the parent override to ordinary arms; the
                        // heritage-overlay flag (set by the decl-root unwrap
                        // for an interface/class body) makes the per-arm
                        // descent stamp reference arms `Heritage`.
                        member_role_override,
                        heritage_overlay: heritage_overlay_body || heritage_body,
                        provenance_override,
                    });
                }
            }
            SemanticNodeData::Union(arms) => {
                let arms = arms.members_arc();
                drop(data);
                let buffer_id = *next_buffer_id;
                *next_buffer_id += 1;
                union_buffers.insert(buffer_id, std::iter::repeat_with(|| None).take(arms.len()).collect::<Vec<_>>());
                work.push(Frame::FlushUnion {
                    buffer_id,
                    parent_target: target,
                    union_node: cur,
                });
                if !arms.is_empty() {
                    work.push(Frame::VisitArmAt {
                        arms,
                        arm_index: 0,
                        buffer_id,
                        kind: ArmKind::Union,
                        member_role_override,
                        heritage_overlay: false,
                        provenance_override,
                    });
                }
            }
            SemanticNodeData::InstantiationRef { base, args } => {
                let identity = base.clone();
                let args_clone = Arc::clone(args.as_arc());
                let args_for_filter = Arc::clone(args.as_arc());
                drop(data);
                // A result utility at a surface boundary owns its key source,
                // while each member keeps a separate value demand.
                let source_context = if identity.canonical_id.as_ref() == "__builtin__"
                    && super::signature_utility::SignatureUtility::from_builtin_name(
                        identity.decl_name.as_ref(),
                    ).is_some_and(|utility| {
                        utility.projection() == super::signature_utility::SignatureUtilityProjection::Result
                    })
                {
                    crate::semantic_query::ProjectionReductionContext::published(ProjectionMode::Shallow)
                        .with_orthogonal_axes_from(self.context)
                } else {
                    self.context.into_structural_transit_with_mode(ProjectionMode::Navigate)
                }.with_provenance(self.effective_provenance(provenance_override));
                // Skeleton mode: unbound TypeParam arguments stay
                // symbolic so Conditional branches don't collapse to
                // `never`. The Skeleton-mode contract mandates
                // dispatch with empty args for shallow-surface
                // synthesis to keep generic helpers' Conditional-arm
                // distribution intact.
                //
                // Preserve the walker's surface provenance (by design)
                // (continued): `defineProps<Foo<Bar>>()` makes `Foo`'s
                // OWN-body members macro-T own-body. `Bar` is a generic
                // argument substituted INTO `Foo`'s body and is lowered
                // structurally at the `Ref` arm, so only `Foo`'s own
                // members carry the bit.
                match self.dispatch.execute_type_node(SemanticQueryKey::Instantiate(crate::semantic_query::InstantiateKey::new(self.dispatch.type_slot_for(
                        identity.canonical_id.clone(),
                        identity.owner,
                        identity.decl_name.clone(),
                    ), args_clone, self.dispatch.instantiate_context_for(
                        &identity.canonical_id,
                        source_context,
                    )))) {
                    QueryResult::Value(SemanticQueryOutput { value: body, .. }) => {
                        // L1 carrier-stopped object-filter at a SURFACE
                        // demand: `build_instantiate` returned the
                        // `Pick`/`Omit` `InstantiationRef` carrier verbatim
                        // (open/undecidable SOURCE enumeration domain). The
                        // filter's OUTPUT keys are its CLOSED key-selection
                        // argument, so a surface-enumeration demand still
                        // enumerates the source's ENUMERABLE arms and filters
                        // them by the selection — never a whole-open-source
                        // materialisation (the source walk itself stays
                        // carrier-preserving; its open arms contribute
                        // nothing, exactly as the direct route publishes
                        // them). Without this, a heritage/macro-surface
                        // `Pick<OpenIshSource, K>` contributed ZERO members
                        // (the nuxt-ui ContentSearch / DropdownMenuContent
                        // collapse).
                        if let Some((source, keys)) =
                            self.object_filter_carrier_surface_filter(&identity, body, &args_for_filter)
                        {
                            let buffer_id = *next_buffer_id;
                            *next_buffer_id += 1;
                            intersection_buffers.insert(buffer_id, std::iter::repeat_with(|| None).take(1).collect::<Vec<_>>());
                            work.push(Frame::FlushObjectFilter {
                                buffer_id,
                                keys,
                                parent_target: target,
                            });
                            work.push(Frame::Visit {
                                node: source,
                                target: BufferTarget::Intersection {
                                    buffer_id,
                                    arm_index: 0,
                                },
                                member_role_override,
                                heritage_overlay_body: false,
                                // Utility results are never macro-T own-body
                                // (mirrors `build_instantiate`'s provenance
                                // downgrade on the materialising route).
                                provenance_override: Some(
                                    crate::semantic_query::SurfaceProvenanceContext::Structural,
                                ),
                            });
                            return;
                        }
                        // Continue the walk into the materialised body. If the
                        // instantiated declaration is an interface/class, its
                        // body is an `extends`/`implements` heritage overlay —
                        // mark it so the per-arm descent stamps reference arms
                        // `Heritage`. Propagate any inbound override (this
                        // decl-root may itself be a heritage carrier).
                        let heritage_overlay_body = matches!(
                            self.dispatch.prepared_decl_kind(&identity),
                            Some(
                                verter_session_query::declarations::TypeDeclKind::Interface
                                    | verter_session_query::declarations::TypeDeclKind::Class
                            )
                        );
                        work.push(Frame::Visit {
                            node: body,
                            target,
                            member_role_override,
                            heritage_overlay_body,
                            provenance_override,
                        });
                    }
                    QueryResult::Recursive(_) => {
                        self.walker_diagnostics
                            .push(ShallowDiagnostic::CyclicInstantiation { decl: identity });
                        self.contribute_surface(
                            target,
                            root_contribution,
                            intersection_buffers,
                            union_buffers,
                            None,
                        );
                    }
                    QueryResult::Error(error) => {
                        if self.context.demand == crate::semantic_query::ReductionDemand::VueRuntimeObjectSurface
                            && !self.original_path_non_empty
                            && member_role_override != Some(crate::semantic_query::MemberMergeRole::Heritage)
                        { self.surface_failure = Some(error.clone()); }
                        if is_fatal_query_error(&error) {
                            self.cache_suppress = true;
                            self.mark_partial_with(crate::semantic_query::PartialReasonSet::empty());
                        }
                        self.walker_diagnostics
                            .push(ShallowDiagnostic::InstantiationError {
                                decl: identity,
                                error: DiagnosticError(error),
                            });
                        self.contribute_surface(
                            target,
                            root_contribution,
                            intersection_buffers,
                            union_buffers,
                            None,
                        );
                    }
                }
            }
            SemanticNodeData::Opaque(QueryError::DeclPlaceholder {
                canonical_id,
                owner,
                name,
                whole_hash,
            }) => {
                let identity = DeclIdentity {
                    canonical_id: canonical_id.clone(),
                    owner: *owner,
                    whole_hash: *whole_hash,
                    decl_name: name.clone(),
                };
                drop(data);
                // Preserve the walker's surface provenance onto the
                // DeclPlaceholder unwrap (by design): the
                // mode/demand stay transit-Navigate (carrier-stop
                // semantics for the shallow surface walk), but a
                // `MacroTypeArgOwnBody` walker stamps the unwrapped
                // declaration's OWN-body members `declared_in_macro_type_arg
                // = true`. A bare `structural_transit_with_mode(Navigate)`
                // here drops both provenance and the orthogonal Vue heritage
                // policy: macro-T-root own-body members all report `false`,
                // and a runtime `@vue-ignore` carrier unwrap retains ignored
                // heritage. Demoting FROM `self.context` preserves both axes
                // while keeping carrier-stop operator semantics.
                //
                // Transparent-carrier provenance downgrade: when this
                // DeclPlaceholder was reached THROUGH a transparent carrier
                // (an identity-utility `Alias` such as `NoInfer<Base>`),
                // `provenance_override` is
                // `Some(Structural)` and `effective_provenance` downgrades the
                // unwrap so `Base`'s own-body members are NOT mis-stamped as
                // the macro type argument's own body.
                match self.dispatch.execute_type_node(SemanticQueryKey::Instantiate(crate::semantic_query::InstantiateKey::new(self.dispatch.type_slot_for(
                        identity.canonical_id.clone(),
                        identity.owner,
                        identity.decl_name.clone(),
                    ), Arc::from(Vec::<SemanticNodeId>::new().into_boxed_slice()), self.dispatch.instantiate_context_for(
                        &identity.canonical_id,
                        self.context
                        .into_structural_transit_with_mode(ProjectionMode::Navigate)
                        .with_provenance(self.effective_provenance(provenance_override)),
                    )))) {
                    QueryResult::Value(SemanticQueryOutput { value: body, .. }) => {
                        // Interface/class declaration body → heritage overlay
                        // (its reference arms are `extends`/`implements`). The
                        // own `Object` arm keeps its lowered `OwnBody` role.
                        let heritage_overlay_body = matches!(
                            self.dispatch.prepared_decl_kind(&identity),
                            Some(
                                verter_session_query::declarations::TypeDeclKind::Interface
                                    | verter_session_query::declarations::TypeDeclKind::Class
                            )
                        );
                        work.push(Frame::Visit {
                            node: body,
                            target,
                            member_role_override,
                            heritage_overlay_body,
                            provenance_override,
                        });
                    }
                    QueryResult::Recursive(_) => {
                        self.walker_diagnostics
                            .push(ShallowDiagnostic::CyclicInstantiation { decl: identity });
                        self.contribute_surface(
                            target,
                            root_contribution,
                            intersection_buffers,
                            union_buffers,
                            None,
                        );
                    }
                    QueryResult::Error(error) => {
                        if self.context.demand == crate::semantic_query::ReductionDemand::VueRuntimeObjectSurface
                            && !self.original_path_non_empty
                            && member_role_override != Some(crate::semantic_query::MemberMergeRole::Heritage)
                        { self.surface_failure = Some(error.clone()); }
                        if is_fatal_query_error(&error) {
                            self.cache_suppress = true;
                            self.mark_partial_with(crate::semantic_query::PartialReasonSet::empty());
                        }
                        self.walker_diagnostics
                            .push(ShallowDiagnostic::InstantiationError {
                                decl: identity,
                                error: DiagnosticError(error),
                            });
                        self.contribute_surface(
                            target,
                            root_contribution,
                            intersection_buffers,
                            union_buffers,
                            None,
                        );
                    }
                }
            }
            SemanticNodeData::Conditional {
                check,
                true_branch_ref,
                false_branch_ref,
                pending,
                ..
            } => {
                // Open conditional: check is unbound (TypeParam / Infer).
                // The empty-path Shallow contract for an open conditional
                // is an empty surface — branch selection is impossible
                // until the check resolves.
                //
                // Closed conditional: the check is concrete; ask the
                // relation engine for the branch and walk that. This
                // mirrors the `Conditional` arm handling in the
                // pre-§3.1.3 expand_terminal_step but stays inside the
                // shallow synthesis worklist instead of recursing.
                let check_id = *check;
                let pending = pending.clone();
                let true_branch = *true_branch_ref;
                let false_branch = *false_branch_ref;
                drop(data);
                let check_data = self.graph().node_data(check_id);
                let is_open = matches!(
                    check_data.as_deref(),
                    Some(
                        SemanticNodeData::TypeParam { .. }
                            | SemanticNodeData::Infer { .. }
                            | SemanticNodeData::InferRef { .. }
                    )
                );
                drop(check_data);
                if is_open && self.context.is_macro_object_surface() {
                    // Open conditional UNDER a Vue macro object surface
                    // (`defineProps<Props<T>>()` where `Props<T>` is an
                    // open conditional). The macro object-surface contract
                    // enumerates the UNION of BOTH branches' members — a
                    // consumer reading the macro surface must see every
                    // member that ANY branch could contribute, each OPTIONAL
                    // (it is present only when the unresolved check selects
                    // that branch). This mirrors the closed-conditional
                    // distribution below, but is taken for the OPEN case
                    // only when the demand axis is a macro object surface;
                    // the ordinary `Published(Shallow)` contract keeps the
                    // empty + `OpenConditional` behaviour (the `else if`
                    // arm). `merge_union_surfaces_for_macro` marks each
                    // member absent from at least one branch as optional, so
                    // the two disjoint branch member sets both surface as
                    // optional automatically.
                    let buffer_id = *next_buffer_id;
                    *next_buffer_id += 1;
                    union_buffers.insert(buffer_id, std::iter::repeat_with(|| None).take(2).collect::<Vec<_>>());
                    work.push(Frame::FlushUnion {
                        buffer_id,
                        parent_target: target,
                        union_node: cur,
                    });
                    let arms: Arc<[SemanticNodeId]> =
                        Arc::from(vec![
                            self.dispatch.apply_conditional_branch_pending(true_branch, pending.as_deref(), true),
                            self.dispatch.apply_conditional_branch_pending(false_branch, pending.as_deref(), false),
                        ].into_boxed_slice());
                    work.push(Frame::VisitArmAt {
                        arms,
                        arm_index: 0,
                        buffer_id,
                        kind: ArmKind::Union,
                        member_role_override,
                        heritage_overlay: false,
                        provenance_override,
                    });
                } else if is_open {
                    self.walker_diagnostics
                        .push(ShallowDiagnostic::OpenConditional { node: cur });
                    self.contribute_surface(
                        target,
                        root_contribution,
                        intersection_buffers,
                        union_buffers,
                        Some(ShallowSurface::empty()),
                    );
                } else {
                    // Closed conditional reduces immediately; the
                    // pre-distribution build_conditional already
                    // returned the selected branch as the result, so
                    // hitting a Conditional shell here means the check
                    // is concrete but the relation engine returned
                    // Unknown. Distribute into both branches via Union
                    // using the iterator-frame discipline.
                    let buffer_id = *next_buffer_id;
                    *next_buffer_id += 1;
                    union_buffers.insert(buffer_id, std::iter::repeat_with(|| None).take(2).collect::<Vec<_>>());
                    work.push(Frame::FlushUnion {
                        buffer_id,
                        parent_target: target,
                        union_node: cur,
                    });
                    let arms: Arc<[SemanticNodeId]> =
                        Arc::from(vec![
                            self.dispatch.apply_conditional_branch_pending(true_branch, pending.as_deref(), true),
                            self.dispatch.apply_conditional_branch_pending(false_branch, pending.as_deref(), false),
                        ].into_boxed_slice());
                    work.push(Frame::VisitArmAt {
                        arms,
                        arm_index: 0,
                        buffer_id,
                        kind: ArmKind::Union,
                        member_role_override,
                        heritage_overlay: false,
                        provenance_override,
                    });
                }
            }
            SemanticNodeData::Mapped { source, mapper } => {
                let source = *source;
                let mapper = mapper.clone();
                drop(data);
                // Per-key substitution at the Shallow Mapped surface
                // boundary. `synthesise_mapped_surface` takes the full
                // [`MapperKey`] (not just `value_expr`) so it can
                // substitute the mapper binder with each enumerated
                // key literal and materialise the substituted value
                // just enough to close the selected key — preventing
                // publication of mapped members whose `value` still
                // contains the free mapper binder. Gated on Published
                // demand: StructuralTransit walks return None (transit
                // is the non-publication rail; mapped enumeration is
                // publication work).
                let mut surface = self.synthesise_mapped_surface(source, &mapper);
                // The members listed above say nothing of an index key
                // (`Record<string, V>`), yet the surface the arm joins takes
                // any name of that key: it contributes its index signatures,
                // as one written out does.
                if matches!(target, BufferTarget::Intersection { .. })
                    && crate::semantic_query::may_reduce_operator(self.context)
                {
                    let transit = self.context_from_template(
                        crate::semantic_query::ProjectionReductionContext::structural_transit_with_mode(
                            ProjectionMode::Navigate,
                        ),
                    );
                    let signatures = self.dispatch.mapped_index_signatures(
                        source,
                        &mapper,
                        self.context,
                        transit,
                    );
                    if !signatures.is_empty() {
                        // A key domain that names properties beside its index
                        // key (`"a" | number`) lists none of them above.
                        let listed = surface.take().or_else(|| {
                            let object =
                                self.dispatch
                                    .mapped_object_for_relation(source, &mapper, transit)?;
                            let data = self.graph().node_data(object)?;
                            let SemanticNodeData::Object(view) = &*data else {
                                return None;
                            };
                            Some(ShallowSurface::from_object(view))
                        });
                        let mut listed = listed.unwrap_or_default();
                        if listed.index_signatures.is_empty() {
                            listed.entries.extend(
                                signatures
                                    .into_iter()
                                    .map(ShallowSurfaceEntry::IndexSignature),
                            );
                            listed = ShallowSurface::from_entries(listed.entries, listed.keyspace);
                        }
                        surface = Some(listed);
                    }
                }
                // Apply the heritage role override exactly like the
                // `Object` arm above: a mapped surface reached through a
                // consuming declaration's heritage carrier (`extends
                // Partial<Base>` — the builtin mappers materialise here)
                // produces members that are `Heritage` relative to the
                // consuming declaration, so the own-body-shadows-heritage
                // merge fires instead of intersecting the collision.
                if let (Some(role), Some(surface)) = (member_role_override, surface.as_mut()) {
                    for member in &mut surface.members {
                        member.merge_role = self.context.stamp_role(role);
                    }
                }
                self.contribute_surface(
                    target,
                    root_contribution,
                    intersection_buffers,
                    union_buffers,
                    surface,
                );
            }
            SemanticNodeData::Alias(alias_target) => {
                let target_id = *alias_target;
                drop(data);
                // Follow the alias, preserving the role override + heritage
                // flag so an identity-alias wrapper of a heritage carrier /
                // interface body keeps its role classification.
                //
                // TRANSPARENT-carrier provenance downgrade.
                // An `Alias` node is a transparent carrier: it is produced by an
                // identity utility (`NoInfer<T>` interns `Alias(T)`) or by an
                // alias-target indirection. Its own body has NO declared
                // members — the members live on the alias TARGET. A member
                // reached only THROUGH this carrier is therefore NOT the macro
                // type argument's own-body member, so the macro-T own-body
                // provenance must NOT propagate past the alias. Downgrade to
                // `Structural` for the target walk (and keep any already-active
                // downgrade). A DIRECT object-alias macro argument
                // (`type P = { x }`) does NOT reach here as the own-body
                // source: its members are stamped at the
                // `DeclPlaceholder → Instantiate → Object` overlay
                // (`overlay_macro_type_arg_own_body`) before any `Alias` node,
                // so this downgrade does not regress it.
                work.push(Frame::Visit {
                    node: target_id,
                    target,
                    member_role_override,
                    heritage_overlay_body,
                    provenance_override: Some(
                        crate::semantic_query::SurfaceProvenanceContext::Structural,
                    ),
                });
            }
            // A class expression's instance contributes its instance surface —
            // the body a `DeclRef` arm resolves to, already in hand.
            SemanticNodeData::ClassExpressionInstance { surface, .. } => {
                let surface = *surface;
                drop(data);
                let surface = self
                    .dispatch
                    .class_expression_read_surface(cur)
                    .unwrap_or(surface);
                work.push(Frame::Visit {
                    node: surface,
                    target,
                    member_role_override,
                    heritage_overlay_body,
                    provenance_override,
                });
            }
            SemanticNodeData::DeclRef { identity } => {
                let scope = ScopeId {
                    canonical_id: identity.canonical_id.clone(),
                    owner: identity.owner,
                    local_scope: None,
                    binder_scope_id: crate::semantic_query::BinderScopeId::file_scope(identity.owner),
                };
                let name = identity.decl_name.clone();
                let target_canonical = identity.canonical_id.clone();
                let target_owner = identity.owner;
                drop(data);
                // Declaring file of the AUTHORING reference (the interning
                // scope) for the unresolved-arm report; the identity's
                // canonical (the resolution target) is the fallback for a
                // node with no scope sidecar.
                let ref_owner = self.graph().node_scope(cur).and_then(|scope| match scope {
                    crate::semantic_query::NodeScopeId::File {
                        canonical_id,
                        owner,
                        ..
                    } => Some((canonical_id, owner)),
                    crate::semantic_query::NodeScopeId::Global => None,
                });
                let ref_owner = ref_owner.or(Some((target_canonical, target_owner)));
                match self.execute_read_folding_partial(SemanticQueryKey::ResolveDecl(
                    ResolveDeclKey {
                        scope,
                        name: name.clone(),
                    },
                )) {
                    QueryResult::Value(resolved) => {
                        if resolved == cur {
                            // Self-resolve: the declaration never
                            // materialises past its own carrier — an
                            // unresolvable surface arm.
                            self.note_unresolved_surface_arm(target, name, ref_owner);
                            self.contribute_surface(
                                target,
                                root_contribution,
                                intersection_buffers,
                                union_buffers,
                                None,
                            );
                        } else {
                            // Resolve the carrier, preserving the role
                            // override so a heritage `DeclRef` arm keeps its
                            // `Heritage` override flowing into the resolved
                            // declaration's body (cross-file / same-file
                            // heritage members surface as `Heritage`).
                            // Thread any active transparent-carrier
                            // downgrade so a `DeclRef` reached through a
                            // transparent alias keeps the structural provenance.
                            work.push(Frame::Visit {
                                node: resolved,
                                target,
                                member_role_override,
                                heritage_overlay_body,
                                provenance_override,
                            });
                        }
                    }
                    QueryResult::Recursive(_) => {
                        // A recursion back-edge is a cycle, not an
                        // unresolvable reference — the cycle channel owns it.
                        self.contribute_surface(
                            target,
                            root_contribution,
                            intersection_buffers,
                            union_buffers,
                            None,
                        );
                    }
                    QueryResult::Error(error) => {
                        // A lookup its own demand stopped early is not an
                        // unresolvable arm: the read already folded its
                        // causes, and the arm stays unknown, not missing.
                        if !matches!(error, QueryError::IncompleteSemanticOperand { .. }) {
                            self.note_unresolved_surface_arm(target, name, ref_owner);
                        }
                        self.contribute_surface(
                            target,
                            root_contribution,
                            intersection_buffers,
                            union_buffers,
                            None,
                        );
                    }
                }
            }
            // Nested unresolved-reference carriers (`Foo` / `import("m").G`)
            // inside an Intersection / Union / heritage surface RE-ENTER the
            // shared dispatch carrier-subject normalization — the SAME
            // `resolve_carrier_subject_node` the canonical query entry runs —
            // rather than resolving locally in the walker. The resolved
            // `DeclRef` / `InstantiationRef` is then RE-VISITED so its own arm
            // materialises the surface. A carrier that does not resolve (or
            // resolves to itself / an opaque) contributes nothing — the honest
            // unresolvable fallback. This is the nested counterpart of the
            // top-level entry normalization; top-level normalization alone
            // cannot reach a carrier buried inside a composite.
            SemanticNodeData::BareRef(_) | SemanticNodeData::ImportType(_) => {
                // Head name + authoring scope for the unresolved-arm report,
                // captured while the node data is on hand. A `BareRef` names
                // its head directly; an `ImportType` reports its trailing
                // qualifier segment (`import("m").G` → `G`), falling back to
                // the module specifier for a bare module reference.
                let head_name = data
                    .bare_ref_head()
                    .map(|(name, _)| verter_type_expr::OwnedStr::from(name))
                    .or_else(|| {
                        data.import_type_head().map(|(specifier, qualifier, _)| {
                            qualifier
                                .last()
                                .cloned()
                                .unwrap_or_else(|| verter_type_expr::OwnedStr::from(specifier))
                        })
                    });
                let bare_scope_owner = data.bare_ref_head().and_then(|(_, scope)| match scope {
                    crate::semantic_query::NodeScopeId::File {
                        canonical_id,
                        owner,
                        ..
                    } => Some((canonical_id.clone(), *owner)),
                    crate::semantic_query::NodeScopeId::Global => None,
                });
                drop(data);
                let ref_owner = bare_scope_owner.or_else(|| {
                    self.graph().node_scope(cur).and_then(|scope| match scope {
                        crate::semantic_query::NodeScopeId::File {
                            canonical_id,
                            owner,
                            ..
                        } => Some((canonical_id, owner)),
                        crate::semantic_query::NodeScopeId::Global => None,
                    })
                });
                let resolved = self.resolve_carrier_subject(
                    cur,
                    self.context_from_template(
                        crate::semantic_query::ProjectionReductionContext::published(self.mode()),
                    ),
                );
                // The head resolving to ITSELF (the shared resolver
                // re-interned the same unresolved carrier) or to an `Opaque`
                // are both the honest unresolvable outcomes; report the
                // dropped arm HERE, while the head name is still on hand —
                // the `Opaque` catch-all below has already lost it.
                let resolved_is_opaque = matches!(
                    self.graph().node_data(resolved).as_deref(),
                    Some(SemanticNodeData::Opaque(_))
                );
                if resolved == cur || resolved_is_opaque {
                    if let Some(name) = head_name {
                        self.note_unresolved_surface_arm(target, name, ref_owner);
                    }
                    self.contribute_surface(
                        target,
                        root_contribution,
                        intersection_buffers,
                        union_buffers,
                        None,
                    );
                } else {
                    work.push(Frame::Visit {
                        node: resolved,
                        target,
                        member_role_override,
                        heritage_overlay_body,
                        provenance_override,
                    });
                }
            }
            // A deferred `IndexedAccess` NAVIGATES its member hop through
            // the shared `IndexedAccess` query — including a heritage
            // `DeclRef` arm inside the object's intersection (heritage is
            // composed at surface observation, so `JSX.IntrinsicElements
            // extends NativeElements {}` reaches the tag member through the
            // heritage arm rather than terminating at the empty own-body
            // arm) — and the RESOLVED value contributes its surface. An
            // access the query cannot close contributes nothing (the honest
            // unresolvable fallback).
            SemanticNodeData::IndexedAccess { object, index, .. } => {
                let object = *object;
                let index = index.clone();
                drop(data);
                let resolved =
                    match self.execute_read_folding_partial(SemanticQueryKey::IndexedAccess {
                        base: object,
                        index,
                        mode: ProjectionMode::Navigate,
                    }) {
                        QueryResult::Value(id) => Some(id),
                        _ => None,
                    };
                match resolved.filter(|id| {
                    *id != cur
                        && !matches!(
                            self.graph().node_data(*id).as_deref(),
                            Some(SemanticNodeData::Opaque(_))
                        )
                }) {
                    Some(resolved) => {
                        work.push(Frame::Visit {
                            node: resolved,
                            target,
                            member_role_override,
                            heritage_overlay_body,
                            provenance_override,
                        });
                    }
                    None => {
                        self.contribute_surface(
                            target,
                            root_contribution,
                            intersection_buffers,
                            union_buffers,
                            None,
                        );
                    }
                }
            }
            // A nested construction program contributes through the same
            // single-closed rule as the program-root terminal: a closed
            // arm contributes its exact projected surface; an open /
            // multi-alternative arm contributes its positive join but
            // flags the whole read partial + uncacheable (the merged
            // surface can never claim a closed domain for it) — UNLESS the
            // ONE shared closed-domain disposition
            // (`closed_merge_of_formula`) proves every alternative closed,
            // in which case the demand's own union merge is the exact
            // surface and nothing is partial; a failed projection
            // contributes nothing and flags partiality.
            SemanticNodeData::ObjectSpreadProgram(_) => {
                drop(data);
                match self.project_program_for_shallow(cur) {
                    ProgramShallowProjection::SingleClosed(view) => {
                        let surface = ShallowSurface::from_object(&view);
                        self.contribute_surface(
                            target,
                            root_contribution,
                            intersection_buffers,
                            union_buffers,
                            Some(surface),
                        );
                    }
                    ProgramShallowProjection::OpenOrCorrelated(alternatives) => {
                        if let Some(closed_merge) = self.closed_merge_of_formula(&alternatives) {
                            self.contribute_surface(
                                target,
                                root_contribution,
                                intersection_buffers,
                                union_buffers,
                                Some(closed_merge),
                            );
                            return;
                        }
                        self.mark_open_spread_partial(cur);
                        let arm_surfaces: Vec<Option<ShallowSurface>> = alternatives
                            .iter()
                            .map(|alternative| {
                                Some(shallow_surface_from_projection_alternative(
                                    self.graph(),
                                    alternative,
                                ))
                            })
                            .collect();
                        let merged = {
                            let mut canonical_evidence =
                                crate::project_semantic_dispatch::canonical_algebra::CanonicalEvidence::default();
                            let merged = if self.context.is_macro_object_surface() {
                                merge_union_surfaces_for_macro(
                                    self.graph(),
                                    &arm_surfaces,
                                    self.dispatch.construction_meter(),
                                    &mut canonical_evidence,
                                )
                            } else {
                                merge_union_surfaces(
                                    self.graph(),
                                    &arm_surfaces,
                                    self.dispatch.construction_meter(),
                                    &mut canonical_evidence,
                                )
                            };
                            self.dispatch.deposit_canonical_evidence(canonical_evidence);
                            merged
                        };
                        self.contribute_surface(
                            target,
                            root_contribution,
                            intersection_buffers,
                            union_buffers,
                            merged,
                        );
                    }
                    ProgramShallowProjection::Recursive | ProgramShallowProjection::Failed => {
                        self.mark_open_spread_partial(cur);
                        self.contribute_surface(
                            target,
                            root_contribution,
                            intersection_buffers,
                            union_buffers,
                            None,
                        );
                    }
                }
            }
            // Non-Object terminals contribute nothing to the merged
            // surface — under TS rules a primitive arm in an
            // intersection drops out (the contributor rule), and a
            // primitive arm in a union becomes a `UnionArmEmpty`
            // diagnostic at flush time.
            SemanticNodeData::Opaque(error @ QueryError::UnmodeledPosition) =>
            {
                // An unknown root provides no domain. A named sibling cannot
                // turn it into a complete empty intersection contributor.
                // Invalid heritage clauses are ignored by the checker.
                if self.context.demand == crate::semantic_query::ReductionDemand::VueRuntimeObjectSurface
                    && !self.original_path_non_empty
                    && member_role_override != Some(crate::semantic_query::MemberMergeRole::Heritage) {
                    self.surface_failure = Some(error.clone());
                    self.cache_suppress = true;

                }
                drop(data);
                self.contribute_surface(target, root_contribution, intersection_buffers, union_buffers, None);
            }
            SemanticNodeData::Primitive(_)
            | SemanticNodeData::Literal(_)
            | SemanticNodeData::EnumLiteral(_)
            | SemanticNodeData::Opaque(_)
            | SemanticNodeData::Array { .. }
            | SemanticNodeData::Tuple { .. }
            | SemanticNodeData::TemplateLiteral { .. }
            | SemanticNodeData::TypeParam { .. }
            | SemanticNodeData::Infer { .. }
            | SemanticNodeData::InferRef { .. }
            | SemanticNodeData::Signature { .. }
            | SemanticNodeData::KeyOf { .. }
            | SemanticNodeData::TypeOf(_)
            // The nominal terminal is its own resolved scalar — it carries
            // no shallow surface members to contribute.
            | SemanticNodeData::TypeOfNominal(_)
            // Raw-fallback / constructor / synthetic-binding carriers contribute
            // no shallow surface members (a raw-fallback holds no surface; a
            // constructor / synthetic binding is its own terminal).
            | SemanticNodeData::RawFallback { .. }
            | SemanticNodeData::DeferredCallable(_)
            | SemanticNodeData::SyntheticBinding { .. } => {
                drop(data);
                self.contribute_surface(
                    target,
                    root_contribution,
                    intersection_buffers,
                    union_buffers,
                    None,
                );
            }
        }
    }

    /// Route a contribution to the appropriate slot. Root contributions
    /// merge with the existing root surface (intersection-style merge);
    /// arm contributions land in the per-buffer arm slot.
    /// Detect an L1 carrier-stopped `Pick` instantiation at a
    /// SURFACE-enumeration demand: the dispatched `Instantiate` returned
    /// the builtin `InstantiationRef` carrier verbatim (open/undecidable
    /// SOURCE enumeration domain — the L1 Instantiate-execution entrance
    /// in `build_instantiate`), while the filter's OUTPUT-KEY selection
    /// (argument 1) is a CLOSED literal set. Returns `(source, keys)` for
    /// the per-source filtered enumeration; `None` keeps the ordinary
    /// body walk.
    ///
    /// `Pick` ONLY — its OUTPUT key set is exactly the key-selection `K`
    /// (closed even when the SOURCE's key domain is open), so enumerating
    /// the source's enumerable arms and filtering to `K` is key-complete.
    /// `Omit`'s output key set is `keyof Source − K` — source-dependent
    /// and therefore OPEN over an open source — so an `Omit` carrier
    /// stays a carrier (no under-approximated surface is synthesised).
    ///
    /// Utility identity is decided by the shared `BuiltinUtility`
    /// registry (never a local name match).
    fn object_filter_carrier_surface_filter(
        &self,
        identity: &DeclIdentity,
        body: SemanticNodeId,
        args: &[SemanticNodeId],
    ) -> Option<(SemanticNodeId, Vec<crate::semantic_query::PropertyKey>)> {
        use verter_session_query::type_solver::builtin::BuiltinUtility;
        if identity.canonical_id.as_ref() != "__builtin__" || args.len() != 2 {
            return None;
        }
        if !matches!(
            BuiltinUtility::from_name(identity.decl_name.as_ref())?,
            BuiltinUtility::Pick
        ) {
            return None;
        }
        // The dispatch materialises a CLOSED-domain object filter; only
        // the L1 carrier-stop round-trips the `InstantiationRef` carrier
        // (same builtin base) back to the walker.
        let carrier_held = match self.graph().node_data(body).as_deref() {
            Some(SemanticNodeData::InstantiationRef { base, .. }) => {
                base.canonical_id.as_ref() == "__builtin__" && base.decl_name == identity.decl_name
            }
            _ => false,
        };
        if !carrier_held {
            return None;
        }
        let keys = self.dispatch.key_names_from_keyspace_node(args[1])?;
        Some((args[0], keys))
    }

    /// Apply the `Pick` member rule to a source's shallow surface — the
    /// walker-side mirror of `build_builtin_utility`'s materialising
    /// route: PUBLIC members only, name-filtered to the key selection;
    /// call/construct/index signatures and the keyspace are dropped
    /// (`Pick` produces a named-property surface), and an accessor maps as
    /// the one property it is.
    fn apply_pick_filter_to_surface(
        &self,
        surface: ShallowSurface,
        keys: &[crate::semantic_query::PropertyKey],
    ) -> ShallowSurface {
        // JS property identity: `Pick<T, "1">` selects a numeric `1`
        // member (element-access collision, matching the fold and the
        // merge aggregations), one set probe per member.
        let selection = crate::projection::aggregation::PropertyKeySet::new(keys);
        let picked: Vec<SurfaceMember> = surface
            .members
            .iter()
            .filter(|m| m.visibility.is_public())
            .filter(|m| selection.contains(&m.key))
            .map(surface_member_from_shallow)
            .collect();
        let members = crate::semantic_query::members_with_accessors_as_properties(
            picked,
            &self.graph(),
            |signature| self.dispatch.materialize_returned_callable(signature),
        );
        ShallowSurface::from_entries(
            members
                .iter()
                .map(|member| ShallowSurfaceEntry::Member(shallow_member_from_surface(member)))
                .collect(),
            None,
        )
    }

    /// Record a SURFACE-COMPOSITION reference arm the shallow walk is about
    /// to drop as unresolvable. Root-target drops are NOT recorded — a
    /// root-level miss is already the caller's missing-dependency channel
    /// and must not double-report. A reference with no declaration-bound
    /// owner file (a `Global`-scoped node) carries nothing to classify the
    /// miss against and stays silent.
    fn note_unresolved_surface_arm(
        &mut self,
        target: BufferTarget,
        name: verter_type_expr::OwnedStr,
        owner: Option<(
            verter_type_expr::OwnedStr,
            verter_type_expr::TopLevelOwnerId,
        )>,
    ) {
        if matches!(target, BufferTarget::Root) {
            return;
        }
        let Some((owner_canonical, owner)) = owner else {
            return;
        };
        self.walker_diagnostics
            .push(ShallowDiagnostic::UnresolvedSurfaceArm {
                name,
                owner_canonical,
                owner,
            });
    }

    fn contribute_surface(
        &mut self,
        target: BufferTarget,
        root_contribution: &mut Option<ShallowSurface>,
        intersection_buffers: &mut rustc_hash::FxHashMap<usize, Vec<Option<ShallowSurface>>>,
        union_buffers: &mut rustc_hash::FxHashMap<usize, Vec<Option<ShallowSurface>>>,
        contribution: Option<ShallowSurface>,
    ) {
        self.filled_shallow_slots.push(target);
        match target {
            BufferTarget::Root => {
                if let Some(surface) = contribution {
                    *root_contribution = Some(surface);
                }
                // None contribution at root with no prior — leave None;
                // the final surface will be empty Object.
            }
            BufferTarget::Intersection {
                buffer_id,
                arm_index,
            } => {
                if let Some(buf) = intersection_buffers.get_mut(&buffer_id) {
                    if arm_index < buf.len() {
                        buf[arm_index] = contribution;
                    }
                }
            }
            BufferTarget::Union {
                buffer_id,
                arm_index,
            } => {
                if let Some(buf) = union_buffers.get_mut(&buffer_id) {
                    if arm_index < buf.len() {
                        buf[arm_index] = contribution;
                    }
                }
            }
        }
    }

    /// Synthesise a Mapped-shape surface from the dispatched key-space.
    ///
    /// **Per-key Mapped substitution at the Shallow walker.**
    ///
    /// For each string-literal key that the dispatched `KeyOf(source)`
    /// or the direct `key_space` exposes: an `Identity` mapper's
    /// per-key value is `source[K]` by definition — read from the
    /// captured source `SurfaceMember` when available, otherwise
    /// dispatched through the shared `IndexedAccess` query (never a
    /// substitution into `mapper.value_expr`, which for builtin
    /// Identity utilities is the lazy `Opaque(Miss)` placeholder). A
    /// `Computed` mapper substitutes the binder
    /// (`mapper.parameter_node`) with the key literal in
    /// `mapper.value_expr`, then materialises the substituted node only
    /// enough to close the selected key via the shared
    /// [`ProjectSemanticDispatch::materialize_selected_key_mapped_value_with_node`]
    /// helper. The materialisation runs under
    /// `structural_transit_with_mode(Navigate)`: nested `KeyOf` /
    /// `MappedType` operators carrier-stop via
    /// [`crate::semantic_query::may_reduce_operator`], while
    /// `Conditional` reduction (gated separately by the relation
    /// engine) still fires — turning a substituted
    /// `ExtendSlotWithPlan<TPlan, "badge">` into the `Function` surface
    /// the slot-binding extractor reads. Returns `None` when the
    /// key-space cannot be enumerated (open generic, infinite, etc.)
    /// OR when the caller's demand is `StructuralTransit` (transit is
    /// the non-publication rail; mapped enumeration is publication
    /// work that no transit-mode caller selects through).
    ///
    /// The architectural amendment closes the publication boundary
    /// defect: a prior implementation published mapped members whose
    /// `value` was the raw `mapper.value_expr` — still containing the
    /// free mapper binder `K`. Downstream consumers
    /// (`compute_bindings_via_graph`,
    /// framework-surface normalizers, model/reducer paths,
    /// component-meta materialisation) saw `InstantiationRef` shells
    /// where `Function` shapes were expected, and the slot-binding
    /// extractor fell through the `_ => continue` arm. Per-key
    /// substitution at the producer fixes ALL consumer paths
    /// uniformly.
    /// Force the value of a REMAPPING mapped type at exactly one
    /// demanded produced name, or decline.
    ///
    /// Resolves the demanded name's key-domain preimage through
    /// [`ProjectSemanticDispatch::mapped_iteration_keys_producing_name`]
    /// — which decides every iteration key from `mapper.name_remap`
    /// alone, so non-producing and remap-dropped keys cost zero value
    /// forcing — then materialises ONLY the producing keys' values. Per
    /// key the value splits by [`crate::semantic_query::MapperKind`]
    /// exactly as the non-remapping narrowing does: an `Identity` mapper
    /// dispatches `source[K]` through the shared `IndexedAccess` query
    /// (never substituting into the builtin utilities' lazy
    /// `Opaque(Miss)` `value_expr` placeholder), a `Computed` mapper
    /// goes through the selected-key materialiser, which preserves
    /// String / Number literal kind and keeps the substituted-carrier
    /// fallback so the free binder never leaks.
    ///
    /// Several iteration keys may produce one surface name; their values
    /// UNION, the same fold `build_mapped_type` applies to duplicate
    /// produced names.
    ///
    /// An EMPTY preimage over a CLOSED key domain is not a decline: the
    /// domain PROVED the demanded produced name is absent, so the
    /// narrowing answers [`RemappedKeyNarrowing::ProvenAbsent`] and the
    /// caller publishes the walker's key-absent sentinel directly. That
    /// is the same answer the whole-surface route produces for an absent
    /// name — but the coarse route reaches it only after forcing every
    /// SURVIVING key's value operand, which the proof already made
    /// unnecessary.
    ///
    /// Returns `None` — decline, take the whole-surface route — when
    /// there is no literal segment, when the request is cancelled, or
    /// when the preimage is undecidable (open key domain, unenumerable
    /// key space, undecidable remap, or a producing key with no
    /// substitutable literal). Every decline is fail-closed: a narrowed
    /// answer is published only when the preimage is fully decided. An
    /// `Identity` key whose `IndexedAccess` does not close is NOT a
    /// decline — the preimage proved the member exists, so it publishes
    /// the addressable deferred carrier rather than the key-absent
    /// sentinel.
    fn narrow_remapped_mapped_key(
        &mut self,
        source: SemanticNodeId,
        mapper: &crate::semantic_query::MapperKey,
        literal_key: Option<&LiteralKey>,
    ) -> Option<RemappedKeyNarrowing> {
        let demanded = match literal_key? {
            LiteralKey::String(text) => {
                crate::semantic_query::PropertyKey::String(verter_type_expr::OwnedStr::from(text))
            }
            LiteralKey::Number(number) => {
                crate::semantic_query::PropertyKey::from_js_number(*number)
            }
        };
        let context = self.context_from_template(
            crate::semantic_query::ProjectionReductionContext::published(self.mode()),
        );
        let iteration_keys = self
            .dispatch
            .mapped_iteration_keys_producing_name(source, mapper, &demanded, context)?;
        if iteration_keys.is_empty() {
            // The closed key domain produced no such name. Absence is
            // PROVEN, so no value operand is demanded at all.
            return Some(RemappedKeyNarrowing::ProvenAbsent);
        }
        let mut folded: Option<SemanticNodeId> = None;
        for iteration_key in &iteration_keys {
            // Cancellation before each selected-value force.
            if self.dispatch.cancellation.is_cancelled() {
                return None;
            }
            let key_arg = self.dispatch.key_domain_binder(iteration_key)?;
            let value = if matches!(mapper.kind, crate::semantic_query::MapperKind::Identity) {
                // The preimage PROVED this produced member exists, so its
                // value must never surface as `Opaque(Miss)` — that node
                // is the walker's key-ABSENT sentinel, and forging it for
                // a present member is indistinguishable from a miss to
                // every consumer that classifies on it. An access the
                // shared query cannot close publishes the ADDRESSABLE
                // deferred `IndexedAccess` carrier instead, exactly as
                // `build_mapped_type`'s Identity arm does, so the value
                // stays re-dispatchable by path.
                let resolved =
                    match self.execute_read_folding_partial(SemanticQueryKey::IndexedAccess {
                        base: source,
                        index: IndexKey::Computed(key_arg),
                        mode: self.mode(),
                    }) {
                        QueryResult::Value(id) => Some(id),
                        _ => None,
                    };
                match resolved {
                    Some(id)
                        if !matches!(
                            self.graph().node_data(id).as_deref(),
                            Some(SemanticNodeData::Opaque(_))
                        ) =>
                    {
                        id
                    }
                    _ => self.graph().intern_node(SemanticNodeData::IndexedAccess {
                        object: source,
                        index: IndexKey::Computed(key_arg),
                        origin: crate::semantic_query::IndexedAccessOrigin::Composed,
                    }),
                }
            } else {
                self.dispatch
                    .materialize_selected_key_mapped_value_with_node(mapper, key_arg, context)
            };
            folded = Some(match folded {
                None => value,
                Some(existing) if existing == value => existing,
                Some(existing) => self
                    .dispatch
                    .intern_normalized_union_or_intersection(&[existing, value], true),
            });
        }
        folded.map(RemappedKeyNarrowing::Value)
    }

    fn synthesise_mapped_surface(
        &mut self,
        source: SemanticNodeId,
        mapper: &crate::semantic_query::MapperKey,
    ) -> Option<ShallowSurface> {
        // Boundary constraint: per-key Mapped substitution is
        // publication work and MUST only run for `Published` demand.
        // `StructuralTransit(Shallow)` walks carrier-stop here
        // without enumeration; the transit demand is the
        // non-publication rail and no consumer reads the synthesised
        // surface on that path.
        if !crate::semantic_query::may_reduce_operator(self.context) {
            return None;
        }
        // Cancellation BEFORE key enumeration — the Shallow mirror of the
        // `build_mapped_type` entry check. A cancelled request must not
        // start enumerating a key domain, let alone force values for it.
        if self.dispatch.cancellation.is_cancelled() {
            self.mark_cancelled_partial();
            return None;
        }
        // Route/mode-INDEPENDENT L1 (Shallow-By-Default), MAPPED-TYPE
        // family — the empty-path Shallow surface enumerator (the slot /
        // macro-object-surface route). A mapped type whose produced KEY
        // SET depends on an unbound OUTER generic — an open source /
        // key space / `as`-remap (NOT the bound mapper binder `K`) —
        // must NOT enumerate its keys here (the `[K in keyof T]`
        // slot-surface storm class). Returning `None` carrier-stops:
        // the surface stays a shallow shell (no per-key bindings) and
        // consumers re-resolve the preserved `Mapped` carrier on
        // demand. The verdict is the KEY-PRODUCTION axis of the SAME
        // shared open-mapped predicate `build_mapped_type` consults (no
        // second walker). A mapped type with a CLOSED key domain still
        // enumerates path-precisely below even when its VALUE body
        // reaches an open outer generic (`{ [K in keyof ChatSlots]?: …
        // MB<T> … }`): the per-key value materialisation runs under
        // `StructuralTransit(Navigate)`, so the open generic survives
        // as a deferred carrier on the published binding — shallow
        // values, enumerated keys.
        let closed_domain = self.dispatch.probe_optional(|| {
            (!crate::project_semantic_dispatch::raise::mapped_type_key_domain_is_open_or_unknown(
                self.dispatch, source, mapper,
            )).then_some(())
        }).is_some();
        // A shallow map can enumerate proven presence without proving the
        // complete key domain. Only the authored keyof-source mapping owns
        // this subset; arbitrary keyspaces and remaps still need exact keys.
        let presence_subset = if !closed_domain
            && mapper.name_remap.is_none()
            && matches!(self.graph().node_data(mapper.key_space).as_deref(),
                Some(SemanticNodeData::KeyOf { base }) if *base == source)
        {
            self.dispatch.probe_optional(|| {
                self.dispatch
                    .mapped_surface_source_members_for_projection(source, self.context)
                    .filter(|(members, causes)| !members.is_empty() && !causes.is_empty())
            })
        } else {
            None
        };
        if !closed_domain && presence_subset.is_none() {
            return None;
        }
        // Prefer the explicit `key_space` for fast literal-union
        // collection; fall back to the shared key-name enumerator on
        // the SOURCE so the Shallow walker enumerates member names
        // for mapped types whose source is a deferred shell
        // (`Opaque(DeclPlaceholder)` from an imported interface,
        // `InstantiationRef` from a generic alias body, etc.). The
        // earlier walker bailed on these cases via a `collect_literal_keys`-only
        // fallback, which left imported `[K in keyof Foo]?: V` mapped
        // arms unenumerated under empty-path Shallow.
        // `key_names_from_base_node` is the same enumerator
        // `build_mapped_type` uses (`enumerate.rs`); routing the
        // Shallow synthesiser through it keeps the two paths
        // structurally aligned.
        let mut keys: Vec<crate::project_semantic_dispatch::enumerate::KeyDomainKey> = Vec::new();
        let collected = if let Some((members, causes)) = &presence_subset {
            self.mark_partial_with(*causes);
            keys = crate::project_semantic_dispatch::enumerate::KeyDomainKey::from_keys(
                members
                    .iter()
                    .filter_map(|member| member.key.cloned_known())
                    .collect(),
            );
            true
        } else {
            collect_literal_keys(self.graph().store(), mapper.key_space, &mut keys)
        };
        // Optional source-member surface — populated only when the new
        // `mapped_surface_source_members_for_projection` helper resolves
        // the source carrier to an `Object`. Used by the per-key build
        // loop to:
        //   - feed the Identity-mapper fast path (`mapper.kind ==
        //     MapperKind::Identity` → use `source_member.value`
        //     directly, exactly as `build_mapped_type` does at the
        //     Expanded publication path); and
        //   - inherit `OptionalityMod::Keep` / `ReadonlyMod::Keep`
        //     modifiers from the source member.
        // `None` for sources that did not resolve to an Object (e.g.,
        // the source is itself a Mapped / KeyOf carrier-stop, primitive,
        // etc.).
        let mut source_members: Option<Vec<crate::semantic_query::SurfaceMember>> =
            presence_subset.map(|(members, _)| members);
        if !collected {
            // The shared enumerator on the SOURCE handles
            // `Opaque(DeclPlaceholder)` / `Object` / `Intersection` /
            // `Union` uniformly:
            // empty-path Shallow with an imported mapped carrier MUST
            // enumerate just like the Expanded path's MappedType
            // dispatch.
            keys.clear();
            match self.dispatch.key_names_from_base_node(source) {
                Some(enumerated) => {
                    keys = crate::project_semantic_dispatch::enumerate::KeyDomainKey::from_keys(
                        enumerated,
                    )
                }
                None => {
                    // Transit-Shallow Publication: the source is a `DeclRef` /
                    // `InstantiationRef` carrier under
                    // `StructuralTransit(Navigate)` lowering and the
                    // global `key_names_from_base_node` deliberately
                    // does NOT unwrap those (the Identity fast path
                    // depends on that constraint). Fall back to the
                    // synthesise-local
                    // `mapped_surface_source_members_for_projection`
                    // helper which dispatches the source through
                    // `ProjectPath { source, [], Published(Shallow) }`
                    // and reads its terminal `Object` surface. The
                    // helper returns the full `SurfaceMember` list so
                    // the per-key build loop can pick Identity fast
                    // path values + source modifiers when available.
                    if let Some((members, source_partial_classes)) = self
                        .dispatch
                        .mapped_surface_source_members_for_projection(source, self.context)
                    {
                        // Two-signal fold, CLASS-PRESERVING: a
                        // genuinely-incomplete source projection (budget /
                        // recursion / walker-fatal) taints this synthesised
                        // mapped surface — through the walker's typed
                        // `partial_reasons` channel, so a contained
                        // positional class (a member-local flow-return
                        // marker inside the source's heritage) keeps its
                        // class instead of re-lifting as the anonymous
                        // `PROPAGATED` bridge no consumer lane contains.
                        if !source_partial_classes.is_empty() {
                            self.mark_partial_with(source_partial_classes);
                        }
                        if !members.is_empty() {
                            keys =
                                crate::project_semantic_dispatch::enumerate::KeyDomainKey::from_keys(
                                    members
                                        .iter()
                                        .filter_map(|m| m.key.cloned_known())
                                        .collect(),
                                );
                            source_members = Some(members);
                        }
                    }
                    // TODO(follow-up): do NOT taint `result_is_partial` on the
                    // `None` return of `mapped_surface_source_members_for_projection`
                    // here. That `None` is NOT exclusively "genuinely incomplete":
                    // it ALSO covers the benign case where the source resolves to a
                    // NON-Object surface (a literal union, or a generic carrier
                    // under Shallow) — exactly the case the keyspace fallback below
                    // exists to serve and which enumerates a COMPLETE key set
                    // (`{ [K in BareRef(Keys)]: V }`, `{ [K in keyof Foo<T>]: V }`).
                    // A blanket taint-on-`None` would mark those complete surfaces
                    // partial, refusing their warm-cache admission and (under a
                    // host-API caller) setting `synthesis_should_suppress` — an
                    // over-broad taint that contradicts the A2 "budget / recursion
                    // / walker-fatal" partiality contract. The proper fix is to
                    // thread a real partiality REASON out of the helper (so a
                    // Recursive/Error/budget source taints while a non-Object
                    // literal-union source does not), not a blanket flag here.
                    // Final fallback — the shared KEY-SPACE enumerator
                    // (`build_mapped_type` consults it identically when the
                    // source surface yields no members). It resolves a
                    // `BareRef` / `ImportType` key-space carrier head and
                    // reduces a `keyof <generic-instantiation>` key space
                    // (`{ [K in keyof Foo<T>]: V }` over a fixed-key `Foo`, or
                    // `{ [K in BareRef(Keys)]: V }` over a literal-union alias)
                    // to its enumerated key set — the cases the source-member
                    // projection cannot read because the source resolves to a
                    // non-object surface (a literal union) or stays a generic
                    // carrier under Shallow. The openness gate above already
                    // carrier-stopped a genuinely-open key space, so reaching
                    // here means the key domain is CLOSED; an empty / `None`
                    // result means neither the source surface nor the key
                    // space enumerated, so the deferred `Mapped` shell owns it.
                    if keys.is_empty() {
                        // A HOMOMORPHIC mapper (`[K in keyof S]` over this
                        // same source) inherits per-member modifiers from
                        // `S`; keyspace-enumerated NAMES alone cannot carry
                        // them, so with the source projection unavailable
                        // the deferred `Mapped` shell owns the shape — the
                        // re-dispatch enumerates keys and modifiers
                        // together. The fallback stays for the non-source
                        // keyspaces this branch exists to serve.
                        let homomorphic_over_source = matches!(
                            self.graph().node_data(mapper.key_space).as_deref(),
                            Some(SemanticNodeData::KeyOf { base }) if *base == source
                        );
                        if homomorphic_over_source {
                            return None;
                        }
                        match self
                            .dispatch
                            .key_literals_from_keyspace_node(mapper.key_space)
                        {
                            Some(keyspace_keys) if !keyspace_keys.is_empty() => {
                                keys = keyspace_keys;
                            }
                            _ => return None,
                        }
                    }
                }
            }
        }
        if keys.is_empty() {
            return None;
        }
        // Per-key Mapped materialisation context.
        //
        // `structural_transit_with_mode(Navigate)`:
        // - `StructuralTransit` demand → `may_reduce_operator` is
        //   `false`, so nested `KeyOf` / `MappedType` re-dispatches
        //   carrier-stop in the substituted body (no spurious
        //   keyspace-literal anchor emissions).
        // - `Navigate` mode → intermediate hops stay carrier-shaped;
        //   only `Conditional` reduction (gated separately) fires
        //   when the post-substitution check is concrete.
        //
        // The substituted value is materialised "only enough to close
        // the selected key" so `ExtendSlotWithPlan<TPlan, "badge">`
        // reduces to a `Function` node, while unrelated `keyof` /
        // `Mapped` carriers in the body never expand their member
        // surfaces.
        let materialise_context = self.context_from_template(
            crate::semantic_query::ProjectionReductionContext::structural_transit_with_mode(
                ProjectionMode::Navigate,
            ),
        );
        let optionality = mapper.optionality;
        let readonly_mod = mapper.readonly;
        // Identity-mapper fast path detection.
        // Transit-Shallow Publication: when
        // `mapper.kind == Identity` (the canonical
        // `[K in keyof T]: T[K]` shape under `Readonly` / `Partial` /
        // `Required`) AND the source enumeration yielded a usable
        // `SurfaceMember` list, the per-key value is the source
        // member's `value` directly — exactly as `build_mapped_type`
        // does at the Expanded publication path. The per-key
        // `materialize_mapped_member_value_for_key` substrate is
        // reserved for the Computed mapper case (e.g.
        // `ExtendSlotWithPlan<TPlan, K>`-style Conditional bodies).
        let value_is_identity = matches!(mapper.kind, crate::semantic_query::MapperKind::Identity);
        // Key-space-independent value hoist — Shallow walker mirror of
        // the `build_mapped_type` hoist. When `mapper.value_expr` does
        // not reference the binder, the per-K substitution is the
        // identity, so the materialised value collapses to a single
        // shared evaluation. Run it ONCE here and reuse for every
        // enumerated key instead of dispatching the
        // selected-key materialiser N times for identical inputs.
        //
        // Identity-mapper fast path (`source_member.value` direct
        // read) is reserved for `MapperKind::Identity`; the hoist
        // only fires on `Computed` mappers, where the per-K
        // substituted body would otherwise diverge by the K argument.
        // Cross-variant `infer`-name matches are treated as references
        // (see `subtree_references_node`'s contract), preventing
        // over-aggressive hoisting on `infer`-bearing value
        // expressions.
        let value_expr_is_k_independent = !value_is_identity
            && !self
                .dispatch
                .subtree_references_node(mapper.value_expr, mapper.parameter_node);
        // LAZY memo, not an eager hoist — the `build_mapped_type` mirror.
        // The shared evaluation still runs at most once per mapped type,
        // but it runs on the FIRST SURVIVING key's demand. When every key
        // is remap-dropped the surface is empty, so the value operand is
        // dead and must never be materialised.
        let mut shared_value: Option<SemanticNodeId> = None;
        let mut members: Vec<ShallowSurfaceMember> = Vec::with_capacity(keys.len());
        let mut produced_by_key = std::collections::HashMap::with_capacity(keys.len());
        let source_member_index = source_members.as_ref().map(|members| {
            let mut index = rustc_hash::FxHashMap::default();
            for member in members {
                if let Some(key) = member.key.cloned_known() {
                    index.entry(key).or_insert(member);
                }
            }
            index
        });
        let source_accessors = source_members
            .as_deref()
            .map(crate::semantic_query::AccessorReadonlyByProperty::of)
            .unwrap_or_default();
        // A kept modifier is read off the modifiers type — the
        // `build_mapped_type` mirror: `source` itself, or the `X` of a key
        // parameter constrained to `keyof X`, whose `X[P]` read leaves a
        // kept-optional member's `undefined` to its `?`.
        let inherits_modifiers = optionality == crate::semantic_query::OptionalityMod::Keep
            || readonly_mod == crate::semantic_query::ReadonlyMod::Keep;
        let modifiers_members = mapper
            .modifiers_type
            .filter(|_| inherits_modifiers)
            .and_then(|modifiers| {
                self.dispatch
                    .mapped_surface_source_members_for_projection(modifiers, self.context)
            })
            .map(|(members, partial_classes)| {
                if !partial_classes.is_empty() {
                    self.mark_partial_with(partial_classes);
                }
                members
            });
        let modifiers_member_index = modifiers_members.as_ref().map(|members| {
            let mut index = rustc_hash::FxHashMap::default();
            for member in members {
                if let Some(key) = member.key.cloned_known() {
                    index.entry(key).or_insert(member);
                }
            }
            index
        });
        let value_reads_modifiers_member = modifiers_member_index.is_some()
            && mapper.modifiers_type.is_some_and(|modifiers| {
                crate::semantic_query::MapperKind::classify_value_expr(
                    self.graph().store(),
                    mapper.value_expr,
                    modifiers,
                    mapper.parameter_node,
                ) == crate::semantic_query::MapperKind::Identity
            });
        let modifiers_accessors = modifiers_members
            .as_deref()
            .map(crate::semantic_query::AccessorReadonlyByProperty::of);
        for key in keys.into_iter() {
            // Cancellation before this key's remap substitution.
            //
            // Without it the loop is free to run to the end of the key
            // domain after the request has been told to stop: the remap
            // outcome for a mapper that needs no nested query (a plain
            // `[K in keyof Src]` mapper decides `Keep` outright) cannot
            // observe the cancellation, so every remaining key is
            // substituted and its value forced for a result that can
            // never be published.
            if self.dispatch.cancellation.is_cancelled() {
                self.mark_cancelled_partial();
                return None;
            }
            // Key-domain decision BEFORE the value operand is forced —
            // the same ordering `build_mapped_type` uses at the Expanded
            // publication path. The `as <expr>` remap reads
            // `mapper.name_remap`, never `mapper.value_expr`, so it is
            // decidable without forcing the value; deciding it first makes
            // a remap-DROPPED key genuinely dead (no substitution, no
            // evaluate, no `Instantiate`, no per-K materialiser call), and
            // a `DeferCarrier` key abandons the surface without having
            // forced any earlier key's value in vain.
            //
            // `Drop` filters the key; `Keys` emits one member per produced
            // name; `DeferCarrier` fails the surface closed (the Shallow
            // walker carrier-stops so the caller keeps the carrier).
            let produced_names = match self.dispatch.mapped_member_name_remap_outcome(
                mapper,
                &key,
                materialise_context,
            ) {
                crate::project_semantic_dispatch::build::MappedKeyRemapOutcome::Keep(n) => vec![n],
                crate::project_semantic_dispatch::build::MappedKeyRemapOutcome::Keys(ns) => ns,
                crate::project_semantic_dispatch::build::MappedKeyRemapOutcome::Drop => continue,
                crate::project_semantic_dispatch::build::MappedKeyRemapOutcome::DeferCarrier => {
                    return None;
                }
            };
            // Cancellation before this key's value force — the remap has
            // been decided, so this key survives, but forcing its value
            // operand is the expensive half and a cancelled request has
            // no use for the answer.
            if self.dispatch.cancellation.is_cancelled() {
                self.mark_cancelled_partial();
                return None;
            }
            let member = {
                let source_member = source_member_index
                    .as_ref()
                    .and_then(|index| index.get(&key.key).copied());
                let modifiers_member = match &modifiers_member_index {
                    Some(index) => index.get(&key.key).copied(),
                    None => source_member,
                };
                // Optionality / readonly resolution per TS semantics:
                //   - Add → always on
                //   - Remove → always off
                //   - Keep → inherit from source member (if known,
                //     else false). Knowing the source member is what
                //     the new source-surface helper unlocks for
                //     DeclRef-source mapped types.
                let optional = match optionality {
                    crate::semantic_query::OptionalityMod::Add => true,
                    crate::semantic_query::OptionalityMod::Remove => false,
                    crate::semantic_query::OptionalityMod::Keep => {
                        modifiers_member.map(|m| m.optional).unwrap_or(false)
                    }
                };
                // An accessor maps as the property it is: `readonly`
                // without a setter, its value read through the key.
                let source_accessor_readonly = source_accessors.readonly(&key.key);
                let modifiers_accessor_readonly = match &modifiers_accessors {
                    Some(accessors) => accessors.readonly(&key.key),
                    None => source_accessor_readonly,
                };
                let readonly = match readonly_mod {
                    crate::semantic_query::ReadonlyMod::Add => true,
                    crate::semantic_query::ReadonlyMod::Remove => false,
                    crate::semantic_query::ReadonlyMod::Keep => modifiers_accessor_readonly
                        .or(modifiers_member.map(|m| m.readonly))
                        .unwrap_or(false),
                };
                // Identity fast path — use source_member.value
                // verbatim when the source enumeration captured a
                // `SurfaceMember` list. When it did not (keys came
                // from `key_names_from_base_node` / the literal key
                // space), the Identity per-key value is STILL
                // `source[K]` by definition — dispatch it through the
                // shared `IndexedAccess` query, never a substitution
                // into `mapper.value_expr`: a builtin utility's
                // Identity mapper carries the lazy `Opaque(Miss)`
                // placeholder there, and substituting into it would
                // publish every EXISTING member with a forged-Miss
                // value on the empty-path Shallow surface
                // (indistinguishable from the key-absent sentinel).
                // An access the shared query cannot close stays the
                // ADDRESSABLE deferred `IndexedAccess` carrier —
                // consumers re-dispatch on demand; `Opaque(Miss)`
                // never enters a published member value here.
                // Computed path — substitute the binder and
                // materialise through the **Selected-Key Transit
                // Realization** substrate. The selected-key helper
                // extends the per-key materialiser with an explicit
                // trailing Conditional reduction: when the mapper
                // body is a Conditional generic helper (e.g.
                // `ExtendSlotWithPlan<TPlan, K>` with a
                // `PricingPlanSlots[K] extends (props: infer P) =>
                // unknown ? ... : ...` body), the per-key value
                // closes to the realized `Function` rather than the
                // Conditional carrier shell. Without this, the
                // graph-native slot-binding consumer's `Function`-arm
                // match would fail at the publication boundary.
                let value_member = source_member.filter(|_| source_accessor_readonly.is_none());
                let value = if let (Some(sm), true) = (value_member, value_is_identity) {
                    sm.value
                } else if value_is_identity {
                    match self.execute_read_folding_partial(SemanticQueryKey::IndexedAccess {
                        base: source,
                        index: IndexKey::from_known(key.key.clone()),
                        mode: ProjectionMode::Navigate,
                    }) {
                        QueryResult::Value(id)
                            if !matches!(
                                self.graph().node_data(id).as_deref(),
                                Some(SemanticNodeData::Opaque(_))
                            ) =>
                        {
                            id
                        }
                        _ => self.graph().intern_node(SemanticNodeData::IndexedAccess {
                            object: source,
                            index: IndexKey::from_known(key.key.clone()),
                            origin: crate::semantic_query::IndexedAccessOrigin::Composed,
                        }),
                    }
                } else if value_expr_is_k_independent {
                    // First SURVIVING key materialises the shared value;
                    // later keys reuse it. Zero surviving keys ⇒ never
                    // materialised at all.
                    if shared_value.is_none() {
                        shared_value = Some(
                            self.dispatch
                                .materialize_selected_key_mapped_value_k_independent(
                                    mapper,
                                    materialise_context,
                                ),
                        );
                    }
                    shared_value.expect("initialised immediately above")
                } else {
                    let key_arg = self.dispatch.key_domain_binder(&key)?;
                    self.dispatch
                        .materialize_selected_key_mapped_value_with_node(
                            mapper,
                            key_arg,
                            materialise_context,
                        )
                };
                let value = if mapper.optionality == crate::semantic_query::OptionalityMod::Remove {
                    self.dispatch
                        .key_domain_binder(&key)
                        .map_or(value, |key_node| {
                            self.dispatch
                                .mapped_member_optionality(mapper, value, source, key_node)
                        })
                } else {
                    match (modifiers_member, mapper.modifiers_type) {
                        (Some(member), Some(modifiers))
                            if value_reads_modifiers_member && optional && member.optional =>
                        {
                            self.dispatch.read_without_optional_member_undefined(
                                value,
                                member.value,
                                modifiers,
                            )
                        }
                        _ => value,
                    }
                };
                let visibility = source_member
                    .map_or(verter_type_expr::MemberVisibility::Public, |sm| {
                        sm.visibility
                    });
                // The matched source member's declaration site — or the
                // modifiers member's, which the produced member links to —
                // whether a produced member inherits it is judged PER PRODUCED
                // NAME inside the loop below (mirrors the Expanded path in
                // `build.rs`).
                let declaring_member = source_member.or(modifiers_member);
                let source_spans = declaring_member.map(|sm| sm.spans).unwrap_or_default();
                let source_declaration_origin =
                    declaring_member.and_then(|sm| sm.declaration_origin.clone());
                (
                    value,
                    optional,
                    readonly,
                    visibility,
                    declaring_member.is_some(),
                    source_spans,
                    source_declaration_origin,
                )
            };
            let (
                value,
                optional,
                readonly,
                visibility,
                has_source_member,
                source_spans,
                source_declaration_origin,
            ) = member;
            // `produced_names` was decided above, before this key's value
            // operand was forced — see the key-domain ordering note at the
            // top of the loop.
            for produced_name in produced_names {
                // Duplicate produced names UNION their per-K values —
                // same fold as `build_mapped_type` (pinned tsgo, probe12:
                // `{ [K in 1 | "1"]: K }` = `{ 1: 1 | "1" }`). The first
                // production keeps the member slot (position, modifiers,
                // and declaration site).
                let spelling = crate::semantic_query::property_spelling(produced_name.clone());
                if let Some(&ordinal) = produced_by_key.get(&spelling) {
                    let existing: &mut ShallowSurfaceMember = &mut members[ordinal];
                    if existing.value != value {
                        // Canonical construction (same fold as
                        // `build_mapped_type`'s rail — see that site).
                        existing.value = self.dispatch.intern_normalized_union_or_intersection(
                            &[existing.value, value],
                            true,
                        );
                    }
                    continue;
                }
                // Rationale on `build::mapped_produced_key_inherits_declaration_site`
                // — the one shared predicate both rails judge inheritance with.
                produced_by_key.insert(spelling, members.len());
                let inherits_declaration_site = has_source_member
                    && crate::project_semantic_dispatch::build::mapped_produced_key_inherits_declaration_site(
                        &produced_name,
                        &key.key,
                    );
                members.push(ShallowSurfaceMember {
                    key: crate::semantic_query::AuthoredPropertyKey::from_known(produced_name),
                    value,
                    optional,
                    readonly,
                    method_kind: None,
                    has_implementation_body: false,
                    // Mapped-type synthesis is never a literal origin.
                    excess_origin: verter_type_expr::ExcessPropertyOrigin::NonLiteral,
                    // Mapped-produced member. The key domain is already
                    // public-only (non-public class members are filtered out of
                    // the keyspace at `source_members_for_published_projection` /
                    // `key_names_step`), so every produced member is public. For
                    // the homomorphic case thread the matched source member's
                    // (public) visibility verbatim so the invariant holds even if
                    // the keyspace gate is bypassed; otherwise `Public` (mirrors
                    // the Expanded path in `build.rs`).
                    visibility,
                    // Mapped-type synthesis produces a member from a key
                    // domain via `[K in keyof T]: ...`. The produced
                    // member is not literally written in the consuming
                    // macro's T body — it is reached structurally via
                    // the mapper. `false` is the structural truth.
                    declared_in_macro_type_arg: crate::semantic_query::MacroOwnBodyStamp::NEUTRAL,
                    // A mapped-produced member is synthesized via the mapper,
                    // never an interface/class heritage overlay — `Authored`
                    // (it never shadows / is shadowed).
                    merge_role: crate::semantic_query::MergeRoleStamp::NEUTRAL,
                    spans: if inherits_declaration_site {
                        source_spans
                    } else {
                        verter_type_expr::MemberSpans::default()
                    },
                    declaration_origin: if inherits_declaration_site {
                        source_declaration_origin.clone()
                    } else {
                        None
                    },
                });
            }
        }
        Some(ShallowSurface::from_entries(
            members
                .into_iter()
                .map(ShallowSurfaceEntry::Member)
                .collect(),
            None,
        ))
    }
}

// ──────────────────────────────────────────────────────────────────────────
// Shallow-mode terminal-surface synthesiser support types.
// ──────────────────────────────────────────────────────────────────────────

/// Where one Visit's contribution lands. Encodes the surface-merge
/// position so the worklist can route arm results without recursion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum BufferTarget {
    /// Root slot — assigned to `root_contribution`.
    Root,
    /// One arm of an Intersection — `intersection_buffers[buffer_id][arm_index]`.
    Intersection { buffer_id: usize, arm_index: usize },
    /// One arm of a Union — `union_buffers[buffer_id][arm_index]`.
    Union { buffer_id: usize, arm_index: usize },
}

/// The merge a shallow-walk contribution lands in, up to idempotence.
/// Arms joined only by intersections (an interface's heritage included)
/// share their parent's merge; the root, a union arm and any other buffer
/// slot (a filtered source) start one of their own, since dropping a
/// repeat there would change what the slot holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum MergeScope {
    Root,
    Slot(BufferTarget),
}

impl MergeScope {
    fn of(target: BufferTarget, merge_scopes: &rustc_hash::FxHashMap<usize, MergeScope>) -> Self {
        match target {
            BufferTarget::Root => Self::Root,
            BufferTarget::Intersection { buffer_id, .. } => merge_scopes
                .get(&buffer_id)
                .copied()
                .unwrap_or(Self::Slot(target)),
            BufferTarget::Union { .. } => Self::Slot(target),
        }
    }
}

/// One node's contribution to one merge under the overrides it was
/// reached with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct MergedVisit {
    node: SemanticNodeId,
    scope: MergeScope,
    member_role_override: Option<crate::semantic_query::MemberMergeRole>,
    heritage_overlay_body: bool,
    provenance_override: Option<crate::semantic_query::SurfaceProvenanceContext>,
}

/// Worklist frame for the iterative shallow-mode terminal-surface
/// synthesiser.
///
/// Stack-depth invariant: an N-arm intersection / union pushes
/// **exactly two** frames at the entry hop (`VisitArmAt` + `Flush*`)
/// and the per-arm iteration replaces the `VisitArmAt` frame with the
/// next-arm `VisitArmAt` plus a single `Visit` for the current arm.
/// Stack depth therefore stays O(nesting), not O(arm_count). Nesting
/// itself is bounded by the graph topology; the
/// pathological-input cap (10_000 visited entries) is the safety rail.
#[derive(Debug)]
enum Frame {
    Visit {
        node: SemanticNodeId,
        target: BufferTarget,
        /// Surface-merge role override (by design, for the
        /// type-resolution unification): when `Some(role)`, every member of
        /// the Object surface this node yields is stamped `role`, overriding
        /// the role baked at lowering. Set to `Some(Heritage)` for a
        /// declaration's `extends`/`implements` heritage carrier arm so the
        /// inherited members (which `Base` lowered as its OWN body) become
        /// `Heritage` RELATIVE to the consuming declaration — enabling the
        /// own-body-shadows-heritage merge. Propagates verbatim through
        /// carrier hops (Alias / DeclRef / Instantiate) so a cross-file
        /// heritage carrier chain keeps the override down to the Object.
        member_role_override: Option<crate::semantic_query::MemberMergeRole>,
        /// True when this node is the body of an interface/class declaration
        /// (an `extends`/`implements` heritage overlay). When the node is an
        /// `Intersection`, its REFERENCE-carrier arms are heritage and are
        /// visited with `member_role_override = Some(Heritage)`; the own
        /// `Object` arm keeps its lowered `OwnBody` role. Only meaningful for
        /// the immediate decl-body Intersection; sub-visits default to false.
        heritage_overlay_body: bool,
        /// Surface-provenance override (transparent-carrier downgrade): when
        /// `Some`, the
        /// carrier-unwrap dispatches (Alias-target Instantiate via
        /// DeclPlaceholder / InstantiationRef) below this node use this
        /// provenance INSTEAD of the walker's `self.provenance()`. Set to
        /// `Some(Structural)` when the walker crosses a TRANSPARENT carrier
        /// (an `Alias` produced by an identity utility such as `NoInfer<T>`,
        /// or any alias-target indirection) whose own body has no declared
        /// members: a member reached only THROUGH such a carrier is NOT the
        /// macro type argument's own-body member, so it must not inherit
        /// `MacroTypeArgOwnBody`. Propagates verbatim through subsequent
        /// carrier hops so the downgrade sticks all the way to the Object.
        /// `None` ⇒ use `self.provenance()` (the macro-root / structural
        /// context the walk was constructed under).
        provenance_override: Option<crate::semantic_query::SurfaceProvenanceContext>,
    },
    /// Iterator frame for an Intersection / Union arm list. Pops at
    /// each step, pushes a `Visit` for the current arm and a fresh
    /// `VisitArmAt` for `arm_index + 1` (or returns to the queued
    /// `Flush*` frame when `arm_index == arm_count`).
    VisitArmAt {
        arms: Arc<[SemanticNodeId]>,
        arm_index: usize,
        buffer_id: usize,
        kind: ArmKind,
        /// Surface-merge role override propagated to each arm's `Visit`
        /// (carrier inheritance — a heritage carrier's arms keep the
        /// override). `None` for ordinary intersections / unions.
        member_role_override: Option<crate::semantic_query::MemberMergeRole>,
        /// True when the parent node is an interface/class heritage-overlay
        /// body: REFERENCE-carrier arms get `Some(Heritage)`, own `Object`
        /// arms keep their lowered role.
        heritage_overlay: bool,
        /// Surface-provenance override (transparent-carrier downgrade)
        /// propagated to each
        /// arm's `Visit`. `None` for ordinary intersections / unions; carries
        /// the transparent-carrier downgrade through arm descents.
        provenance_override: Option<crate::semantic_query::SurfaceProvenanceContext>,
    },
    FlushIntersection {
        buffer_id: usize,
        parent_target: BufferTarget,
        /// The intersection whose arms the buffer merges: its signature
        /// entries are the discovery authority's answer for this node.
        node: SemanticNodeId,
    },
    FlushUnion {
        buffer_id: usize,
        parent_target: BufferTarget,
        union_node: SemanticNodeId,
    },
    /// `Pick` SURFACE-position enumeration over an L1 carrier-stopped
    /// source. `Pick`'s OUTPUT-KEY selection is a CLOSED literal set even
    /// when the SOURCE's full key domain is open (an open mapped
    /// intersection arm, an undecidable chain), so a surface-enumeration
    /// demand — the macro props/slots surface, a heritage arm — still
    /// enumerates the source's ENUMERABLE arms and filters them to the
    /// key selection, mirroring the CLOSED-key/open-VALUE mapped policy
    /// (`synthesise_mapped_surface`) instead of contributing ZERO
    /// members. The buffer's single slot receives the SOURCE's shallow
    /// surface (walked through the ordinary carrier-preserving frames —
    /// open arms stay deferred and contribute nothing, exactly as the
    /// direct un-filtered route publishes them); the flush applies the
    /// public-visibility + key-name filter that `build_builtin_utility`'s
    /// materialising route applies. `Omit` deliberately does NOT
    /// participate: its output key set (`keyof Source − K`) is
    /// source-dependent-open, so an `Omit` carrier stays a carrier.
    FlushObjectFilter {
        buffer_id: usize,
        keys: Vec<crate::semantic_query::PropertyKey>,
        parent_target: BufferTarget,
    },
}

/// Discriminant for `VisitArmAt`'s parent kind. Selects which buffer
/// (intersection / union) the arm contribution lands in.
#[derive(Debug, Clone, Copy)]
enum ArmKind {
    Intersection,
    Union,
}

/// Whether an intersection arm node is an inline own-body `Object` surface
/// (vs a reference carrier — `DeclRef` / `InstantiationRef` /
/// `DeclPlaceholder` / alias chain to a reference).
///
/// Used by the empty-path Shallow walker to classify a heritage-overlay
/// body's arms: an `Object` arm is the consuming declaration's OWN body
/// (members keep their lowered `OwnBody` role); any other arm is the
/// `extends`/`implements` heritage carrier (its members are overridden to
/// `Heritage`). An `Alias` is followed one hop so an identity-alias wrapper of
/// an own-body object is still classified as own-body.
fn arm_is_object_surface(graph: &SemanticGraphStore, arm: SemanticNodeId) -> bool {
    match graph.node_data(arm) {
        Some(data) => match &*data {
            SemanticNodeData::Object(_) => true,
            SemanticNodeData::Alias(target) => arm_is_object_surface(graph, *target),
            _ => false,
        },
        None => false,
    }
}

/// Merge per-arm intersection surfaces under TS rules:
/// - members: union across arms; same-named members merge per-rule.
/// - optional: required wins (any required → required).
/// - readonly: OR-merge (any readonly → readonly).
/// - value: when distinct, intern a recursive merged Object surface
///   built from the contributing arms' values (one level deep).
///
/// Empty-arm surfaces are dropped (intersection contributor rule).
/// Returns `None` only when ALL arms are None — caller then treats
/// the result as a deferred / non-Object input.
/// PEER-MERGE the surfaces of same-name merged declaration contributors
/// (TS same-file declaration merging). This is the declaration-merge reducer —
/// distinct from [`merge_intersection_surfaces_with_graph`]'s heritage-shadow
/// member precedence:
///
/// - Same-name **methods** ACCUMULATE into an ordered overload group across
///   contributors in source order. The member value becomes an ordered
///   `Intersection` of the per-contributor function nodes (the canonical
///   structural encoding of an overload set) — never a single shadowed
///   signature.
/// - Same-name non-method **properties** take FIRST-contributor precedence
///   (deterministic; a TS conflict modelled without collapsing to `never`).
/// - **Distinct** members union.
/// - Call / construct / index signatures concatenate across contributors in
///   source order; the keyspace is the first contributor's keyspace.
///
/// Implementation: the rules above are computed once by the non-interning
/// [`merge_declaration_surfaces_core`] (shared with the display projection);
/// this wrapper then interns each accumulated same-name method overload group
/// into an `Intersection` value node, while a single-signature method or an
/// ordinary property keeps its verbatim value.
/// The overload group of one merged method: its `values` in source order,
/// `declarations` naming each value's declaration. The overloads of one
/// declaration form an `OverloadGroup`; overloads from several
/// declarations form a `MergedOverloadGroup` with one arm per declaration.
/// Both are ORDERED carriers — a commutative sort would reverse the observed
/// overload set — and both are one method's signature list, never an
/// intersection type.
fn intern_merged_overloads<M: verter_audit::observe::ObserveExec>(
    graph: crate::semantic_query_memo::GraphIn<'_, M>,
    values: &[SemanticNodeId],
    declarations: &[usize],
) -> SemanticNodeId {
    use crate::semantic_query::composite::CompositeList;
    let mut arms: Vec<SemanticNodeId> = Vec::new();
    let mut start = 0;
    while start < values.len() {
        let mut end = start + 1;
        while end < values.len() && declarations[end] == declarations[start] {
            end += 1;
        }
        arms.push(if end - start == 1 {
            values[start]
        } else {
            graph.intern_node(SemanticNodeData::Intersection(
                CompositeList::overload_group(Arc::from(&values[start..end])),
            ))
        });
        start = end;
    }
    match arms.as_slice() {
        [single_declaration] => *single_declaration,
        _ => graph.intern_node(SemanticNodeData::Intersection(
            CompositeList::merged_overload_group(Arc::from(arms.into_boxed_slice())),
        )),
    }
}

fn merge_declaration_surfaces<M: verter_audit::observe::ObserveExec>(
    graph: crate::semantic_query_memo::GraphIn<'_, M>,
    contributor_surfaces: &[ShallowSurface],
) -> ShallowSurface {
    let core = merge_declaration_surfaces_core(contributor_surfaces);
    let mut remaining_members = core.members.map(|_, merged| {
        Some(
            if merged.member.method_kind == Some(verter_type_expr::ObjectMethodKind::Method)
                && merged.values.len() > 1
            {
                ShallowSurfaceMember {
                    value: intern_merged_overloads(graph, &merged.values, &merged.declarations),
                    ..merged.member
                }
            } else {
                merged.member
            },
        )
    });
    let core_calls: rustc_hash::FxHashSet<SemanticNodeId> =
        core.call_signatures.iter().copied().collect();
    let core_constructs: rustc_hash::FxHashSet<SemanticNodeId> =
        core.construct_signatures.iter().copied().collect();
    let core_indexes: rustc_hash::FxHashSet<&crate::semantic_query::IndexSignature> =
        core.index_signatures.iter().collect();
    let mut seen_calls = rustc_hash::FxHashSet::default();
    let mut seen_constructs = rustc_hash::FxHashSet::default();
    let mut seen_indexes = rustc_hash::FxHashSet::default();
    let mut entries = Vec::new();
    for entry in contributor_surfaces
        .iter()
        .flat_map(|surface| surface.entries.iter())
    {
        match entry {
            ShallowSurfaceEntry::Member(member) => {
                // The contributor streams give the order; the map's own order
                // is never read; taking its accumulator keeps the merge linear.
                if let Some(member) = remaining_members
                    .get_mut(&member.key)
                    .and_then(Option::take)
                {
                    entries.push(ShallowSurfaceEntry::Member(member));
                }
            }
            ShallowSurfaceEntry::CallSignature(node)
                if core_calls.contains(node) && seen_calls.insert(*node) =>
            {
                entries.push(ShallowSurfaceEntry::CallSignature(*node));
            }
            ShallowSurfaceEntry::ConstructSignature(node)
                if core_constructs.contains(node) && seen_constructs.insert(*node) =>
            {
                entries.push(ShallowSurfaceEntry::ConstructSignature(*node));
            }
            ShallowSurfaceEntry::IndexSignature(signature)
                if core_indexes.contains(signature) && seen_indexes.insert(signature) =>
            {
                entries.push(ShallowSurfaceEntry::IndexSignature(signature.clone()));
            }
            _ => {}
        }
    }
    ShallowSurface::from_entries(entries, core.keyspace)
}

fn merge_intersection_surfaces_with_graph<M: verter_audit::observe::ObserveExec>(
    graph: crate::semantic_query_memo::GraphIn<'_, M>,
    arm_surfaces: &[Option<ShallowSurface>],
    meter: crate::project_semantic_dispatch::canonical_algebra::ConstructionMeter<'_>,
    evidence: &mut crate::project_semantic_dispatch::canonical_algebra::CanonicalEvidence,
) -> Option<ShallowSurface> {
    let live: Vec<&ShallowSurface> = arm_surfaces.iter().filter_map(|s| s.as_ref()).collect();
    if live.is_empty() {
        return None;
    }
    if live.len() == 1 {
        return Some(live[0].clone());
    }
    // Aggregate members by canonical JS property identity
    // ([`crate::projection::aggregation`]): dual spellings of one property
    // fold into ONE accumulated member, so the collision intersects its
    // values instead of publishing two unintersected rows. For each name
    // track the own-body values and the heritage/authored values separately
    // so the P2-1 own-body-shadows-heritage rule can apply ONLY to real
    // interface/class heritage.
    let mut by_key = crate::projection::aggregation::OrderedMemberAggregation::new();
    for surface in &live {
        for member in &surface.members {
            by_key
                .entry(&member.key, || MergedMemberAccum::new(&member.key))
                .absorb(member);
        }
    }
    let mut merged = by_key.map(|_, accum| Some(accum.finish(graph, meter, evidence)));

    // Scan the contributing canonical streams once. Merged members occupy
    // their first encountered slot; signatures retain their first encountered
    // slot and are deduplicated by exact identity.
    let mut entries = Vec::new();
    let mut seen_calls = rustc_hash::FxHashSet::default();
    let mut seen_constructs = rustc_hash::FxHashSet::default();
    let mut seen_indexes = rustc_hash::FxHashSet::default();
    let mut keyspace: Option<SemanticNodeId> = None;
    for surface in &live {
        for entry in &surface.entries {
            match entry {
                ShallowSurfaceEntry::Member(member) => {
                    // The arm streams give the order: each property is
                    // emitted at its first occurrence, taken from its slot.
                    if let Some((member, accessor_half)) =
                        merged.get_mut(&member.key).and_then(Option::take)
                    {
                        entries.push(ShallowSurfaceEntry::Member(member));
                        entries.extend(accessor_half.map(ShallowSurfaceEntry::Member));
                    }
                }
                ShallowSurfaceEntry::CallSignature(node) if seen_calls.insert(*node) => {
                    entries.push(ShallowSurfaceEntry::CallSignature(*node));
                }
                ShallowSurfaceEntry::ConstructSignature(node) if seen_constructs.insert(*node) => {
                    entries.push(ShallowSurfaceEntry::ConstructSignature(*node));
                }
                ShallowSurfaceEntry::IndexSignature(signature)
                    if seen_indexes.insert(signature) =>
                {
                    entries.push(ShallowSurfaceEntry::IndexSignature(signature.clone()));
                }
                _ => {}
            }
        }
        if keyspace.is_none() {
            keyspace = surface.keyspace;
        }
    }

    Some(ShallowSurface::from_entries(entries, keyspace))
}

/// Working aggregation for one merged member name during intersection surface
/// synthesis. Separates own-body contributor values from heritage/authored
/// contributor values so the P2-1 own-body-shadows-heritage rule applies ONLY
/// to real interface/class heritage overlays (not authored intersections).
struct MergedMemberAccum {
    key: crate::semantic_query::AuthoredPropertyKey,
    /// Distinct value nodes from `OwnBody` contributors.
    own_body_values: Vec<SemanticNodeId>,
    /// Distinct value nodes from `Heritage` / `Authored` contributors.
    other_values: Vec<SemanticNodeId>,
    /// The first `Heritage` contributor's role stamp (`Some` iff at least
    /// one contributor was `Heritage` — a real interface/class
    /// `extends`/`implements` overlay). Retaining the arriving STAMP (not a
    /// re-minted role) keeps the merge a pure propagation: a non-neutral
    /// merged role always originates from a witnessed contributor stamp.
    heritage_role: Option<crate::semantic_query::MergeRoleStamp>,
    /// The first `OwnBody` contributor's role stamp (`Some` iff at least one
    /// contributor was `OwnBody`).
    own_body_role: Option<crate::semantic_query::MergeRoleStamp>,
    optional: bool,
    readonly: bool,
    method_kind: Option<verter_type_expr::ObjectMethodKind>,
    /// The `method_kind` fold over the `OwnBody` contributors alone: the
    /// form of the member that shadows heritage, so an own property over an
    /// inherited accessor is a property and an own accessor over an
    /// inherited property is an accessor. `None` until the first own-body
    /// contributor is absorbed.
    own_body_method_kind: Option<Option<verter_type_expr::ObjectMethodKind>>,
    /// The `OwnBody` contributors as accessor halves: an own `get` / `set`
    /// pair is ONE accessor, kept as its two members rather than folded
    /// into one member whose form is neither.
    own_body_accessor: AccessorHalves,
    has_implementation_body: bool,
    declared_in_macro_type_arg: crate::semantic_query::MacroOwnBodyStamp,
    /// Spans of the first `OwnBody` contributor — the winning member when the
    /// own-body-shadows-heritage rule fires (or when the result is `OwnBody`).
    own_body_spans: Option<verter_type_expr::MemberSpans>,
    /// Spans of the first contributor of ANY role — used when the result is
    /// not own-body (intersection / heritage / authored), so the surviving
    /// member references its own first declaration site.
    first_spans: Option<verter_type_expr::MemberSpans>,
    /// Declaration file of the first `OwnBody` contributor — paired with
    /// `own_body_spans` so the shadow winner's spans index its own file.
    own_body_origin: Option<verter_type_expr::OwnedStr>,
    /// Declaration file of the first contributor of ANY role — paired with
    /// `first_spans`.
    first_origin: Option<verter_type_expr::OwnedStr>,
    /// MOST-RESTRICTIVE visibility across ALL `OwnBody` contributors (the shared
    /// merge rule: `Private` > `Protected` > `Public`), folded over the RAW
    /// contributor stream (NOT deduped value nodes) — two contributors sharing
    /// one value type still both fold in. `None` until the first own-body
    /// contributor is absorbed.
    own_body_visibility_agg: Option<verter_type_expr::MemberVisibility>,
    /// MOST-RESTRICTIVE visibility across ALL `Heritage` / `Authored`
    /// contributors. `None` until the first such contributor is absorbed.
    other_visibility_agg: Option<verter_type_expr::MemberVisibility>,
    /// Excess-property provenance fold: the SOLE contributor's origin when
    /// exactly one contributor absorbed (verbatim single-source carry);
    /// demoted to `NonLiteral` as soon as a second contributor arrives —
    /// merge synthesis is not a literal materialization, and an overlapped
    /// member never retains `FreshOwn`.
    excess_origin: Option<verter_type_expr::ExcessPropertyOrigin>,
}

impl MergedMemberAccum {
    fn new(key: &crate::semantic_query::AuthoredPropertyKey) -> Self {
        Self {
            key: key.clone(),
            own_body_values: Vec::new(),
            other_values: Vec::new(),
            heritage_role: None,
            own_body_role: None,
            // `optional` is required-wins (AND across arms); seed `true` so the
            // first absorb sets the truth.
            optional: true,
            readonly: false,
            method_kind: None,
            own_body_method_kind: None,
            own_body_accessor: AccessorHalves::default(),
            has_implementation_body: false,
            declared_in_macro_type_arg: crate::semantic_query::MacroOwnBodyStamp::NEUTRAL,
            own_body_spans: None,
            first_spans: None,
            own_body_origin: None,
            first_origin: None,
            own_body_visibility_agg: None,
            other_visibility_agg: None,
            excess_origin: None,
        }
    }

    fn absorb(&mut self, member: &ShallowSurfaceMember) {
        use crate::semantic_query::MemberMergeRole;
        self.optional = self.optional && member.optional;
        self.readonly = self.readonly || member.readonly;
        let fold_kind = |current: Option<verter_type_expr::ObjectMethodKind>| match (
            current,
            member.method_kind,
        ) {
            (None, incoming) => incoming,
            (current, None) => current,
            (Some(current), Some(incoming)) if current == incoming => Some(current),
            // Conflicting callable/accessor forms are a synthesized property
            // surface; their distinct authored facts remain source-ordered.
            _ => None,
        };
        self.method_kind = fold_kind(self.method_kind);
        if member.merge_role.role() == MemberMergeRole::OwnBody {
            self.own_body_method_kind = Some(match self.own_body_method_kind {
                Some(current) => fold_kind(current),
                None => member.method_kind,
            });
            self.own_body_accessor.absorb(member);
        }
        self.has_implementation_body |= member.has_implementation_body;
        // Single-contributor verbatim carry; any second contributor demotes
        // to `NonLiteral` (merge synthesis is never a literal origin).
        self.excess_origin = Some(match self.excess_origin {
            None => member.excess_origin,
            Some(_) => verter_type_expr::ExcessPropertyOrigin::NonLiteral,
        });
        self.declared_in_macro_type_arg = self
            .declared_in_macro_type_arg
            .merged_with(member.declared_in_macro_type_arg);
        // Retain a representative span + declaration file per the
        // value-selection rule: the first own-body contributor (the shadow
        // winner) and the first contributor of any role (the
        // intersection/heritage representative). Span and origin are captured
        // together so the surviving member's spans index its own file.
        if self.first_spans.is_none() {
            self.first_spans = Some(member.spans);
            self.first_origin = member.declaration_origin.clone();
        }
        if let Some(first) = &mut self.first_spans {
            first.join(
                &member.spans,
                self.first_origin == member.declaration_origin,
            );
        }
        if member.merge_role == MemberMergeRole::OwnBody && self.own_body_spans.is_none() {
            self.own_body_spans = Some(member.spans);
            self.own_body_origin = member.declaration_origin.clone();
        }
        // Aggregate visibility to the MOST-RESTRICTIVE contributor per role (the
        // shared merge rule), folded over EVERY contributor (NOT deduped value
        // nodes) — so two contributors sharing one value type still both fold
        // in, and single-vs-multi never depends on value-node identity. The
        // own-body and heritage/authored aggregates are tracked separately so
        // the own-body-shadows-heritage rule can select the matching aggregate
        // in `finish` (in LOCKSTEP with the value selection).
        let fold = |slot: &mut Option<verter_type_expr::MemberVisibility>| {
            *slot = Some(match *slot {
                Some(existing) => existing.most_restrictive(member.visibility),
                None => member.visibility,
            });
        };
        match member.merge_role.role() {
            MemberMergeRole::OwnBody => {
                // Retain the arriving stamp (propagation, never a mint).
                self.own_body_role.get_or_insert(member.merge_role);
                fold(&mut self.own_body_visibility_agg);
                if !self.own_body_values.contains(&member.value) {
                    self.own_body_values.push(member.value);
                }
            }
            MemberMergeRole::Heritage => {
                self.heritage_role.get_or_insert(member.merge_role);
                fold(&mut self.other_visibility_agg);
                if !self.other_values.contains(&member.value) {
                    self.other_values.push(member.value);
                }
            }
            MemberMergeRole::Authored => {
                fold(&mut self.other_visibility_agg);
                if !self.other_values.contains(&member.value) {
                    self.other_values.push(member.value);
                }
            }
        }
    }

    fn finish<M: verter_audit::observe::ObserveExec>(
        self,
        graph: crate::semantic_query_memo::GraphIn<'_, M>,
        meter: crate::project_semantic_dispatch::canonical_algebra::ConstructionMeter<'_>,
        evidence: &mut crate::project_semantic_dispatch::canonical_algebra::CanonicalEvidence,
    ) -> (ShallowSurfaceMember, Option<ShallowSurfaceMember>) {
        use crate::semantic_query::MemberMergeRole;
        // P2-1 own-body-shadows-heritage: when the name has an own-body
        // contributor AND a heritage contributor, the derived own-body member
        // SHADOWS the inherited one (`interface Props extends Base { dup }` =>
        // `Props['dup']` is the own `dup`, not `own & heritage`). The heritage
        // values are dropped entirely. Authored intersections never set
        // `saw_heritage`, so `type Props = Base & { dup }` falls through to the
        // intersect branch and keeps `number & string`.
        let saw_own_body = self.own_body_role.is_some();
        let saw_heritage = self.heritage_role.is_some();
        // An own `get` / `set` pair that shadows heritage, or that is the
        // key's only contribution, survives as the accessor it is: its two
        // members verbatim, which every accessor reader reads as one
        // property.
        let shared = self.first_spans.is_some_and(|spans| spans.shared);
        if saw_heritage || self.other_values.is_empty() {
            if let Some((mut getter, mut setter)) = self.own_body_accessor.into_pair() {
                getter.spans.shared = shared;
                if let Some(setter) = &mut setter {
                    setter.spans.shared = shared;
                }
                return (getter, setter);
            }
        }
        // The shadowing own-body member keeps its own form: an own property
        // over an inherited `get` is a property, not the accessor.
        let method_kind = match self.own_body_method_kind {
            Some(own) if saw_heritage => own,
            _ => self.method_kind,
        };
        let (values, role): (Vec<SemanticNodeId>, crate::semantic_query::MergeRoleStamp) =
            match (self.own_body_role, self.heritage_role) {
                (Some(own_role), Some(_)) => (self.own_body_values, own_role),
                (own_role, heritage_role) => {
                    // Intersect every distinct contributor value. Own-body
                    // values first preserves authored arm order for the
                    // common case.
                    let mut values = self.own_body_values;
                    for v in self.other_values {
                        if !values.contains(&v) {
                            values.push(v);
                        }
                    }
                    // Role precedence own-body > heritage > authored, each a
                    // PROPAGATED contributor stamp (the neutral fallback is
                    // the only freely-constructible value).
                    let role = own_role
                        .or(heritage_role)
                        .unwrap_or(crate::semantic_query::MergeRoleStamp::NEUTRAL);
                    (values, role)
                }
            };
        let value = match values.as_slice() {
            [single] => *single,
            _ => merge_value_nodes_recursive(graph, &values, meter, evidence),
        };
        // Visibility aggregates to the MOST-RESTRICTIVE accessibility across the
        // contributors that ACTUALLY contribute to the surviving member (the
        // shared merge rule: `Private` > `Protected` > `Public`), selected in
        // LOCKSTEP with the value/role selection:
        //
        // - own-body-shadows-heritage (`saw_own_body && saw_heritage`): the
        //   heritage values are dropped, so only own-body contributors
        //   participate — use the own-body aggregate.
        // - otherwise: every contributor participates — fold the own-body and
        //   heritage/authored aggregates together.
        //
        // A merged member is `Public` ONLY when it is Public in EVERY
        // contributing arm; a member non-public in any contributor stays
        // non-public (never synthesized Public). For a SINGLE contributor the
        // aggregate is exactly that contributor's accessibility, so the
        // single-source case is preserved. The RAW contributor counts (not
        // deduped value-node counts) are folded into the aggregate during
        // `absorb`, so two contributors sharing one value type are still
        // aggregated correctly (the deduped-value-node count would have
        // mis-treated them as a single source).
        let visibility = if saw_own_body && saw_heritage {
            self.own_body_visibility_agg.unwrap_or_default()
        } else {
            match (self.own_body_visibility_agg, self.other_visibility_agg) {
                (Some(own), Some(other)) => own.most_restrictive(other),
                (Some(own), None) => own,
                (None, Some(other)) => other,
                (None, None) => verter_type_expr::MemberVisibility::default(),
            }
        };
        // The surviving member's spans follow the value-selection rule: an
        // own-body result references the own-body declaration site; otherwise
        // the first contributor's site. The declaration file is selected in
        // LOCKSTEP with the spans so the surviving span indexes its own file.
        let (mut spans, declaration_origin) = if role == MemberMergeRole::OwnBody {
            match (self.own_body_spans, self.own_body_origin) {
                (Some(spans), origin) => (spans, origin),
                (None, _) => (self.first_spans.unwrap_or_default(), self.first_origin),
            }
        } else {
            (self.first_spans.unwrap_or_default(), self.first_origin)
        };
        spans.shared = shared;
        let member = ShallowSurfaceMember {
            key: self.key,
            value,
            optional: self.optional,
            readonly: self.readonly,
            method_kind,
            has_implementation_body: method_kind.is_some() && self.has_implementation_body,
            visibility,
            excess_origin: self
                .excess_origin
                .unwrap_or(verter_type_expr::ExcessPropertyOrigin::NonLiteral),
            declared_in_macro_type_arg: self.declared_in_macro_type_arg,
            merge_role: role,
            spans,
            declaration_origin,
        };
        (member, None)
    }
}

/// The `get` / `set` halves of one key's contributors, in arrival order.
/// A pair is one accessor only while exactly one getter and one setter
/// arrived; any other form, or a second getter or setter of a different
/// value, leaves no pair.
#[derive(Default)]
struct AccessorHalves {
    halves: Vec<ShallowSurfaceMember>,
    other: bool,
}

impl AccessorHalves {
    fn absorb(&mut self, member: &ShallowSurfaceMember) {
        if self.other {
            return;
        }
        if !matches!(
            member.method_kind,
            Some(verter_type_expr::ObjectMethodKind::Get | verter_type_expr::ObjectMethodKind::Set)
        ) {
            self.other = true;
            self.halves = Vec::new();
            return;
        }
        match self
            .halves
            .iter()
            .find(|half| half.method_kind == member.method_kind)
        {
            Some(half) if half.value == member.value => {}
            Some(_) => {
                self.other = true;
                self.halves = Vec::new();
            }
            None => self.halves.push(member.clone()),
        }
    }

    /// The getter and setter, in arrival order, when they form one
    /// accessor.
    fn into_pair(self) -> Option<(ShallowSurfaceMember, Option<ShallowSurfaceMember>)> {
        let mut halves = self.halves.into_iter();
        match (halves.next(), halves.next()) {
            (Some(first), Some(second)) if !self.other => Some((first, Some(second))),
            _ => None,
        }
    }
}

/// Merge the contributing value ids into a single semantic node. When
/// the values are distinct Object surfaces, build a one-level merged
/// Object surface (analogous to TS `{x: string} & {y: number}` →
/// `{x: string, y: number}`); otherwise intern an Intersection.
fn merge_value_nodes_recursive<M: verter_audit::observe::ObserveExec>(
    graph: crate::semantic_query_memo::GraphIn<'_, M>,
    values: &[SemanticNodeId],
    meter: crate::project_semantic_dispatch::canonical_algebra::ConstructionMeter<'_>,
    evidence: &mut crate::project_semantic_dispatch::canonical_algebra::CanonicalEvidence,
) -> SemanticNodeId {
    verter_debug_assert!(values.len() >= 2);
    // If every contributing value is an `Object` surface, produce a
    // merged Object directly (one-level deep) so the consumer-visible
    // shape is a unified surface, not an `Intersection` carrier.
    let mut shallow_surfaces: Vec<ShallowSurface> = Vec::with_capacity(values.len());
    let mut all_objects = true;
    for v in values {
        match graph.node_data(*v) {
            Some(data) => match &*data {
                SemanticNodeData::Object(view) => {
                    shallow_surfaces.push(ShallowSurface::from_object(view));
                }
                _ => {
                    all_objects = false;
                    break;
                }
            },
            None => {
                all_objects = false;
                break;
            }
        }
    }
    // A contributor carrying CALL or CONSTRUCT signatures makes this a
    // CALLABLE intersection, and callable merging is the signature
    // kernel's authority — `SignaturesOfType` over an `Intersection`
    // node routes to the kernel's intersection composition,
    // which dedups by signature EQUIVALENCE and composes mixin
    // constructors. The local surface merge below only concatenates
    // signature NODES with identity dedup: a weaker duplicate of that
    // authority, and exactly the "standalone callable merging" §15 of
    // `docs/arch/signature-kernel.md` retires. Route a callable
    // intersection to the ordered `Intersection` carrier below instead,
    // so the kernel answers it and no second producer exists.
    //
    // Only the contributors' OWN surfaces are classified — a member
    // whose VALUE is callable (`{ f: () => void } & { x: 1 }`) does not
    // make the intersection callable and still merges here.
    if all_objects
        && values
            .iter()
            .any(|value| value_may_contribute_call_signatures(graph.store(), *value))
    {
        all_objects = false;
    }
    if all_objects {
        let opt_surfaces: Vec<Option<ShallowSurface>> =
            shallow_surfaces.into_iter().map(Some).collect();
        if let Some(merged) =
            merge_intersection_surfaces_with_graph(graph, &opt_surfaces, meter, evidence)
        {
            return graph.intern_node(SemanticNodeData::Object(surface_view_from_shallow(&merged)));
        }
    }
    // Fall back on an Intersection node so the structural meaning is
    // preserved without forcing the values into an Object shape. The route
    // splits by CARRIER SEMANTICS:
    //
    // * a POSSIBLY-callable contributor makes the intersection an
    //   overload-ordered carrier — call resolution over an intersection
    //   tries arms in declaration order, so the raw ORDER-PRESERVING
    //   intern is a deliberate bypass of the canonical authority
    //   (commutative sorting would break overload precedence). The
    //   classification follows transparent alias/reference carriers and
    //   fails CLOSED (order preserved) on anything undecidable from the
    //   graph alone;
    // * otherwise (every contributor PROVABLY non-callable) the derived
    //   member-value intersection routes through the canonical authority
    //   (structural dedup + the proven-disjoint scalar collapse,
    //   `string & number = never`), threading the evidence to the caller's
    //   disposition boundary.
    if values
        .iter()
        .any(|v| value_may_contribute_call_signatures(graph.store(), *v))
    {
        graph.intern_node(SemanticNodeData::Intersection(
            crate::semantic_query::composite::CompositeList::ordered_carrier(Arc::from(
                values.to_vec().into_boxed_slice(),
            )),
        ))
    } else {
        let composite =
            crate::project_semantic_dispatch::canonical_algebra::intern_ordered_intersection_charged(
                graph, values, meter,
            );
        evidence.absorb(composite.evidence);
        composite.node
    }
}

/// Whether a member-value contributor MAY contribute call/construct
/// signatures to the containing intersection — the carrier-semantics
/// classification behind the overload-order exclusion. Such a contributor
/// makes the intersection an overload-ordered carrier, which the canonical
/// (commutative) algebra must not reorder.
///
/// The exclusion is specified by CARRIER SEMANTICS, not node shape, so the
/// classification follows transparent `Alias` chains, recurses composite
/// arms, and FAILS CLOSED: an unresolved reference carrier (`DeclRef`,
/// `InstantiationRef`, `BareRef`, `ImportType`, `TypeOf`), an open generic
/// position, an unreduced operator (a deferred `keyof` shell included —
/// its OPEN key domain may span BOTH the `String` and `Number` backing
/// interfaces, so its augmentation-supplied signature set matches no
/// single arm's), an apparent type whose global backing interface user
/// code may legally augment with a call signature (`Array` / `String` —
/// so arrays, tuples and template literals), a dangling node, or a
/// budget-exceeded walk all count as possibly-callable — the authored
/// order is preserved (the pre-canonical shape) rather than risking a
/// wrong overload reorder. Failing closed is the SAFE direction here: it
/// keeps the raw ordered carrier.
///
/// The commutative canonical route admits two classes, for two DIFFERENT
/// reasons. PROVABLY signature-free surfaces: a mapped type (the mapping
/// produces properties only — TS drops the source's call signatures), an
/// object-spread program (spreading copies own enumerable properties,
/// never callability), a signature-free object surface, and terminal
/// error/miss carriers. And SCALAR primitive / literal arms, which are
/// NOT signature-free (a global `String` augmentation makes `string`
/// callable — measured, TS2349 without it) but ARE provably order-safe:
/// different-domain scalar pairs collapse to `never` before any ordering
/// exists, and same-domain scalar arms share one backing interface's
/// signature list, so commutative reordering is unobservable to overload
/// resolution.
pub(super) fn value_may_contribute_call_signatures(
    graph: &SemanticGraphStore,
    value: SemanticNodeId,
) -> bool {
    const CLASSIFY_NODE_BUDGET: usize = 64;
    let mut stack: Vec<SemanticNodeId> = vec![value];
    let mut visited: rustc_hash::FxHashSet<SemanticNodeId> = rustc_hash::FxHashSet::default();
    while let Some(node) = stack.pop() {
        if !visited.insert(node) {
            continue;
        }
        if visited.len() > CLASSIFY_NODE_BUDGET {
            // Budget exceeded — undecided, fail closed.
            return true;
        }
        let Some(data) = graph.node_data(node) else {
            // Dangling — undecided, fail closed.
            return true;
        };
        match &*data {
            // Callable by construction.
            SemanticNodeData::Signature { .. }
            | SemanticNodeData::DeferredCallable(_)
            | SemanticNodeData::MergedDecl { .. } => return true,
            // An object surface contributes exactly its call/construct
            // signatures — check BOTH the entry stream and the (possibly
            // diverged) kind-specific collections.
            SemanticNodeData::Object(view) => {
                if !view.call_signatures.is_empty()
                    || !view.construct_signatures.is_empty()
                    || view.entries.iter().any(|entry| {
                        matches!(
                            entry,
                            crate::semantic_query::SurfaceEntry::CallSignature(_)
                                | crate::semantic_query::SurfaceEntry::ConstructSignature(_)
                        )
                    })
                {
                    return true;
                }
            }
            // Transparent carriers / composites — classify what they carry.
            SemanticNodeData::Alias(inner) => stack.push(*inner),
            SemanticNodeData::ClassExpressionInstance { surface, .. } => stack.push(*surface),
            composite @ (SemanticNodeData::Union(_) | SemanticNodeData::Intersection(_)) => {
                let arms = composite.composite_members().expect("composite arm");
                stack.extend(arms.iter().copied());
            }
            SemanticNodeData::SyntheticBinding { value_node, .. } => {
                stack.push(SemanticNodeId(*value_node));
            }
            // Shapes whose surface provably carries no call/construct
            // signature: the mapping of a mapped type produces properties
            // only (TS drops the source's call signatures), and an object
            // spread program produces a plain surface (spreading copies own
            // enumerable properties, never callability).
            //
            // A SCALAR (primitive / literal) arm is NOT signature-free —
            // measured against the pinned compiler, a global `String`
            // augmentation with a call signature makes both `string` and a
            // string literal callable (TS2349 without it). It stays on the
            // commutative canonical route because it is provably
            // ORDER-SAFE inside a retained intersection: two
            // DIFFERENT-domain scalar arms never coexist (the
            // proven-disjoint collapse fires first — `string & number` is
            // `never`, mirroring the checker), and two SAME-domain scalar
            // arms draw their entire apparent call-signature list from the
            // ONE shared global backing interface, so a commutative
            // reorder permutes identical signature blocks and cannot
            // change first-match overload resolution. Any co-arm that
            // could contribute a DIFFERENT signature set is independently
            // classified possibly-callable and already fails the whole
            // intersection closed.
            // Not callable: the operation carries no signature until the
            // owning family reduces it.
            SemanticNodeData::IntrinsicApplication { .. }
            | SemanticNodeData::Primitive(_)
            | SemanticNodeData::Literal(_)
            | SemanticNodeData::EnumLiteral(_)
            // The nominal terminal widens to the `symbol` scalar — same
            // one-backing-interface order-safety as the primitive itself.
            | SemanticNodeData::TypeOfNominal(_)
            | SemanticNodeData::Mapped { .. }
            | SemanticNodeData::ObjectSpreadProgram(_) => {}
            SemanticNodeData::Opaque(err) => {
                // The two NON-error identity carriers (`DeclPlaceholder`,
                // an expandable declaration; `RecursiveRef`, a cycle back
                // reference) may denote callables — undecided; every true
                // error/miss `QueryError` is terminal with no signatures
                // to contribute.
                if !err.is_error_type() {
                    return true;
                }
            }
            // An array, a tuple and a template literal all take their
            // apparent surface from a GLOBAL backing interface (`Array<T>`
            // / `String`) that user code may legally augment with a call
            // signature — `declare global { interface Array<T> { (m:
            // "call-me"): number } }` makes both `string[]` and `[string,
            // number]` callable, and `String` augmentation does the same
            // for a template-literal type. Callability is therefore not
            // decidable from the node alone; fail closed.
            //
            // A deferred `KeyOf` shell fails closed for a STRONGER reason
            // than the scalars it superficially resembles: measured
            // against the pinned compiler, `String` augmentation makes a
            // `keyof`-typed value callable, and a MIXED-key domain
            // (`keyof { a: 1; 3: 2 }` = `"a" | 3`) draws its
            // call-signature set from TWO independently augmentable
            // backing interfaces (`String` AND `Number`) — a set no
            // single scalar arm shares, so the same-interface order-safety
            // argument does not extend to it. The shell's operand is OPEN
            // (a closed domain would already have materialised as a
            // literal union), so its key domains are undecidable from the
            // node alone; keep the authored overload order.
            SemanticNodeData::Array { .. }
            | SemanticNodeData::Tuple { .. }
            | SemanticNodeData::TemplateLiteral { .. }
            | SemanticNodeData::KeyOf { .. } => return true,
            // Undecidable without resolution — fail closed.
            SemanticNodeData::RawFallback { .. }
            | SemanticNodeData::IndexedAccess { .. }
            | SemanticNodeData::Conditional { .. }
            | SemanticNodeData::TypeOf(_)
            | SemanticNodeData::TypeParam { .. }
            | SemanticNodeData::Infer { .. }
            | SemanticNodeData::InferRef { .. }
            | SemanticNodeData::DeclRef { .. }
            | SemanticNodeData::InstantiationRef { .. }
            | SemanticNodeData::BareRef(_)
            | SemanticNodeData::ImportType(_) => return true,
        }
    }
    false
}

construction_ordinal_seam! {
    /// Merge per-arm union surfaces under the TS-correct common-member rule,
    /// matching the canonical union common-member semantics:
    ///
    /// - A member survives iff it is present (by name) in EVERY resolvable arm.
    /// - Its value is the UNION of the per-arm member value nodes (`(A | B)['k']`
    ///   is `A['k'] | B['k']`).
    /// - `optional` iff optional in ANY arm; `readonly` iff readonly in ALL arms.
    /// - `is_method` / `declared_in_macro_type_arg` are `false`; the merge role is
    ///   [`MemberMergeRole::Authored`] — a synthesized common member is reached
    ///   THROUGH the union, never the macro-T own body or a heritage overlay, so
    ///   it must not pretend to be own-body / heritage.
    /// - A union has no single call/construct/index surface, so the merged surface
    ///   carries none.
    ///
    /// Returns `Some(empty)` when there are no common members (a disjoint union
    /// resolved, it simply has no common members) or when any arm is a non-Object
    /// (`None`) surface — a union with an unreadable / non-Object arm has no
    /// common Object members. Returns `None` only when the arm vector is empty
    /// (defensive).
    fn merge_union_surfaces<M: verter_audit::observe::ObserveExec>(
        graph: crate::semantic_query_memo::GraphIn<'_, M>,
        arm_surfaces: &[Option<ShallowSurface>],
        meter: crate::project_semantic_dispatch::canonical_algebra::ConstructionMeter<'_>,
        evidence: &mut crate::project_semantic_dispatch::canonical_algebra::CanonicalEvidence,
    ) -> Option<ShallowSurface> {
        if arm_surfaces.is_empty() {
            return None;
        }
        // Any None arm means the union has a non-Object arm — there are
        // no common Object members, so the merged surface is empty.
        if arm_surfaces.iter().any(|s| s.is_none()) {
            return Some(ShallowSurface::empty());
        }
        let live: Vec<&ShallowSurface> = arm_surfaces.iter().filter_map(|s| s.as_ref()).collect();
        if live.is_empty() {
            return Some(ShallowSurface::empty());
        }
        // One-pass per-name aggregation (replacing the retired
        // O(arms × members²) per-name `find` loop): each arm contributes its
        // FIRST occurrence of a name, in arm order — identical selection to
        // the retired per-arm `find`.
        let by_name = aggregate_union_members(&live);
        // Emit in ARM-0 SOURCE ORDER, including duplicate-name occurrences —
        // each arm-0 occurrence emits one row aggregated from the per-arm
        // first occurrences, exactly as the retired per-name loop did. The
        // lookup matches under canonical JS property identity, so a
        // dual-spelling arm-0 key finds its aggregated entry.
        let mut members: Vec<ShallowSurfaceMember> = Vec::new();
        for first_member in &live[0].members {
            let Some(accum) = by_name.get(&first_member.key) else {
                // Unreachable: arm 0's own members always aggregate.
                continue;
            };
            // Common-member rule: a member survives iff present (by name) in
            // EVERY resolvable arm.
            if accum.declaring_arms != live.len() {
                continue;
            }
            members.push(ShallowSurfaceMember {
                key: first_member.key.clone(),
                // Value type = union of the per-arm member values. A single
                // shared value node stays as-is (no singleton union wrapper).
                value: accum.value_node(graph, meter, evidence),
                optional: accum.optional_in_any,
                readonly: accum.readonly_in_all,
                method_kind: None,
                has_implementation_body: false,
                // Union common-member synthesis is never a literal origin.
                excess_origin: verter_type_expr::ExcessPropertyOrigin::NonLiteral,
                // Union common-member (`(A|B)['k']`): the MOST-RESTRICTIVE
                // accessibility across the per-arm contributors via the shared
                // fold, so a member non-public in any arm is never synthesized
                // as `Public` (matching the `_for_macro` sibling and TS
                // member-access rules). For a single declaring arm the fold
                // returns that arm's accessibility.
                visibility: accum.visibility,
                declared_in_macro_type_arg: crate::semantic_query::MacroOwnBodyStamp::NEUTRAL,
                merge_role: crate::semantic_query::MergeRoleStamp::NEUTRAL,
                // Union common-member: the name appears in every arm, so there is
                // no single source declaration site — genuinely synthetic. No spans
                // and no single declaration file (a multi-origin fact).
                spans: verter_type_expr::MemberSpans::default(),
                declaration_origin: None,
            });
        }
        Some(ShallowSurface::from_entries(
            members
                .into_iter()
                .map(ShallowSurfaceEntry::Member)
                .collect(),
            None,
        ))
    }
}

/// One-pass per-name aggregation state shared by the two union-arm merge
/// rules. Absorbs each arm's FIRST occurrence of the name (the retired
/// per-name `find` selection — a same-arm duplicate is ignored) in arm
/// order.
struct UnionMemberAccum {
    /// Per-arm member value nodes in ARM ORDER. Deliberately NOT deduped:
    /// two arms sharing one value node contribute it twice, exactly as
    /// the retired per-arm `find` pushed.
    values: Vec<SemanticNodeId>,
    /// Most-restrictive accessibility across the DECLARING arms, folded
    /// incrementally through the shared [`verter_type_expr::MemberVisibility::merge_member_visibility`]
    /// rule (documented commutative + associative with the `Public`
    /// identity, so the incremental fold equals the batch fold over the
    /// contributor list).
    visibility: verter_type_expr::MemberVisibility,
    optional_in_any: bool,
    readonly_in_all: bool,
    /// Count of DISTINCT arms declaring the name.
    declaring_arms: usize,
    /// Last arm index absorbed — suppresses same-arm duplicates.
    last_arm: usize,
}

impl UnionMemberAccum {
    fn new() -> Self {
        Self {
            values: Vec::new(),
            // The shared fold's identity: an empty contributor set folds
            // to `Public`, and `most_restrictive(Public, x) == x`.
            visibility: verter_type_expr::MemberVisibility::Public,
            optional_in_any: false,
            readonly_in_all: true,
            declaring_arms: 0,
            last_arm: usize::MAX,
        }
    }

    fn absorb(&mut self, arm_index: usize, member: &ShallowSurfaceMember) {
        if self.last_arm == arm_index {
            // Same-arm duplicate: the first occurrence was already
            // recorded (`find` semantics).
            return;
        }
        self.last_arm = arm_index;
        self.declaring_arms += 1;
        self.values.push(member.value);
        self.visibility = verter_type_expr::MemberVisibility::merge_member_visibility([
            self.visibility,
            member.visibility,
        ]);
        self.optional_in_any |= member.optional;
        self.readonly_in_all &= member.readonly;
    }

    /// The merged member value: a single declaring arm's value stays
    /// as-is; multiple arms union in arm order (no singleton wrapper).
    fn value_node<M: verter_audit::observe::ObserveExec>(
        &self,
        graph: crate::semantic_query_memo::GraphIn<'_, M>,
        meter: crate::project_semantic_dispatch::canonical_algebra::ConstructionMeter<'_>,
        evidence: &mut crate::project_semantic_dispatch::canonical_algebra::CanonicalEvidence,
    ) -> SemanticNodeId {
        match self.values.as_slice() {
            [single] => *single,
            // Canonical construction: the per-arm member-value union routes
            // through the one authority (union arm order carries no
            // overload precedence); the evidence threads to the caller's
            // disposition boundary.
            values => {
                let composite =
                    crate::project_semantic_dispatch::canonical_algebra::intern_ordered_union_charged(
                        graph,
                        values,
                        verter_session_query::flow::policy::NullabilityPolicy::Strict,
                        meter,
                    );
                evidence.absorb(composite.evidence);
                composite.node
            }
        }
    }
}

/// Aggregate every live arm's members by property in ONE pass over the
/// input (each arm contributing its first occurrence per property, in arm
/// order), keyed under canonical JS property identity
/// ([`crate::projection::aggregation`]) — dual spellings of one property
/// aggregate into ONE entry, matching the fold's `member_position`
/// identity — with one index probe per member.
fn aggregate_union_members(
    live: &[&ShallowSurface],
) -> crate::projection::aggregation::OrderedMemberAggregation<UnionMemberAccum> {
    let mut ordered = crate::projection::aggregation::OrderedMemberAggregation::new();
    for (arm_index, arm) in live.iter().enumerate() {
        for member in &arm.members {
            ordered
                .entry(&member.key, UnionMemberAccum::new)
                .absorb(arm_index, member);
        }
    }
    ordered
}

construction_ordinal_seam! {
    /// Merge per-arm union surfaces under the **Vue macro object-surface**
    /// rule — the UNION of arm members, NOT the TS
    /// property-access common-member intersection.
    ///
    /// A prop / slot present in ANY union arm is part of the component macro
    /// surface (`defineProps<FixedProps | BubbleProps>()` declares every
    /// arm's props). The merge rules:
    ///
    /// - A member survives iff it is present (by name) in AT LEAST ONE arm.
    /// - Its value is the UNION of the per-arm member values for the arms
    ///   that declare it (a single declaring arm stays as-is).
    /// - `optional` iff optional in ANY arm OR ABSENT from any arm (a member
    ///   not declared by every arm is optional on the merged surface).
    /// - `readonly` iff readonly in ALL arms that declare it.
    /// - `is_method` / `declared_in_macro_type_arg` are `false`; merge role is
    ///   [`MemberMergeRole::Authored`] — a member reached THROUGH the union is
    ///   neither macro-T own-body nor heritage.
    /// - A union has no single call/construct/index surface, so the merged
    ///   surface carries none.
    ///
    /// Returns `Some(empty)` when no arm declares any Object member. Returns
    /// `None` only when the arm vector is empty (defensive). Unlike the
    /// common-member rule, a non-Object (`None`) arm does NOT collapse the
    /// whole surface — the Object arms still contribute their members (a
    /// `{ a } | string` macro surface publishes `a`, optional).
    fn merge_union_surfaces_for_macro<M: verter_audit::observe::ObserveExec>(
        graph: crate::semantic_query_memo::GraphIn<'_, M>,
        arm_surfaces: &[Option<ShallowSurface>],
        meter: crate::project_semantic_dispatch::canonical_algebra::ConstructionMeter<'_>,
        evidence: &mut crate::project_semantic_dispatch::canonical_algebra::CanonicalEvidence,
    ) -> Option<ShallowSurface> {
        if arm_surfaces.is_empty() {
            return None;
        }
        let arm_count = arm_surfaces.len();
        let live: Vec<&ShallowSurface> = arm_surfaces.iter().filter_map(|s| s.as_ref()).collect();
        if live.is_empty() {
            return Some(ShallowSurface::empty());
        }
        // A non-Object arm (`None`) means that arm declares NO members, so
        // every member is effectively absent from it → optional on the union.
        let has_non_object_arm = arm_surfaces.iter().any(|s| s.is_none());

        // Per-property aggregation emitting in first-seen order across all
        // arms. JS property identity: dual spellings of one property
        // (`{1: x} | {"1": y}`) aggregate into ONE entry — the fold's
        // `member_position` already collides them, so the macro merge
        // matches.
        let ordered = aggregate_union_members(&live);
        let mut members: Vec<ShallowSurfaceMember> = Vec::with_capacity(ordered.len());
        for (key, accum) in ordered.entries() {
            // Absent from at least one arm (a live arm without it, or a
            // non-Object arm) ⇒ optional on the merged surface.
            let optional =
                accum.optional_in_any || accum.declaring_arms < arm_count || has_non_object_arm;
            members.push(ShallowSurfaceMember {
                key: key.clone(),
                value: accum.value_node(graph, meter, evidence),
                optional,
                readonly: accum.readonly_in_all,
                method_kind: None,
                has_implementation_body: false,
                // Union-arm merge synthesis is never a literal origin.
                excess_origin: verter_type_expr::ExcessPropertyOrigin::NonLiteral,
                // Most-restrictive accessibility across all DECLARING arms via
                // the shared fold: `Public` only when Public in every declaring
                // arm; a member non-public in any arm stays non-public (never
                // synthesized Public). For a member declared by exactly one arm
                // the fold returns that arm's accessibility.
                visibility: accum.visibility,
                declared_in_macro_type_arg: crate::semantic_query::MacroOwnBodyStamp::NEUTRAL,
                merge_role: crate::semantic_query::MergeRoleStamp::NEUTRAL,
                // Union arm-member: reached THROUGH the union, no single source
                // declaration site — genuinely synthetic (multi-origin).
                spans: verter_type_expr::MemberSpans::default(),
                declaration_origin: None,
            });
        }
        Some(ShallowSurface::from_entries(
            members
                .into_iter()
                .map(ShallowSurfaceEntry::Member)
                .collect(),
            None,
        ))
    }
}

fn surface_member_from_shallow(member: &ShallowSurfaceMember) -> SurfaceMember {
    SurfaceMember {
        key: member.key.clone(),
        value: member.value,
        optional: member.optional,
        readonly: member.readonly,
        method_kind: member.method_kind,
        has_implementation_body: member.has_implementation_body,
        visibility: member.visibility,
        excess_origin: member.excess_origin,
        declared_in_macro_type_arg: member.declared_in_macro_type_arg,
        merge_role: member.merge_role,
        spans: member.spans,
        declaration_origin: member.declaration_origin.clone(),
    }
}

construction_ordinal_seam! {
    /// Positive member evidence of an open / multi-alternative spread
    /// formula for MACRO surface consumers (props / emits branch merge):
    /// the union of per-alternative positive facts under the
    /// `MacroObjectSurface` enumeration rule. This is publication-only
    /// evidence — it never interns a closed `Object` and never claims
    /// completeness; the consumer carries incompleteness in its own channel
    /// (the walker's `OpenSpreadProgram` diagnostic / `cache_suppress`).
    /// A single alternative bypasses the union merge so member fidelity
    /// (method kind, spans, origins) survives verbatim.
    #[must_use]
    fn spread_formula_positive_members_for_macro<M: verter_audit::observe::ObserveExec>(
        graph: crate::semantic_query_memo::GraphIn<'_, M>,
        alternatives: &[crate::semantic_query::ObjectProjectionAlternative],
        meter: crate::project_semantic_dispatch::canonical_algebra::ConstructionMeter<'_>,
        evidence: &mut crate::project_semantic_dispatch::canonical_algebra::CanonicalEvidence,
    ) -> Vec<crate::semantic_query::SurfaceMember> {
        if let [only] = alternatives {
            let surface = shallow_surface_from_projection_alternative(graph, only);
            return surface_view_from_shallow(&surface)
                .positive_members()
                .iter()
                .map(crate::semantic_query::SurfaceMember::clone)
                .collect();
        }
        let arm_surfaces: Vec<Option<ShallowSurface>> = alternatives
            .iter()
            .map(|alternative| {
                Some(shallow_surface_from_projection_alternative(
                    graph,
                    alternative,
                ))
            })
            .collect();
        match merge_union_surfaces_for_macro(graph, &arm_surfaces, meter, evidence) {
            Some(merged) => surface_view_from_shallow(&merged)
                .positive_members()
                .iter()
                .map(crate::semantic_query::SurfaceMember::clone)
                .collect(),
            None => Vec::new(),
        }
    }
}

/// Convert one object-projection alternative's positive evidence into a
/// `ShallowSurface` arm for the empty-path program-root terminal. A later
/// spread can OVERWRITE a value but never REMOVE a key, so a fact with
/// indeterminate value or facets still publishes its name — the value
/// honestly reads `Opaque(OpenSurface)` (the same open-evidence terminal
/// the non-empty key projection uses) with default public facets. Proven
/// signatures and index facts carry verbatim, mirroring
/// `to_closed_surface_view`'s mapping; indeterminate index facts are
/// skipped (a fabricated domain claim is stronger than a named member).
fn shallow_surface_from_projection_alternative<M: verter_audit::observe::ObserveExec>(
    graph: crate::semantic_query_memo::GraphIn<'_, M>,
    alternative: &crate::semantic_query::ObjectProjectionAlternative,
) -> ShallowSurface {
    use crate::semantic_query::ProjectionEvidence;
    let mut members = Vec::new();
    alternative.positive().visit(|fact| {
        let (
            value,
            readonly,
            method_kind,
            has_implementation_body,
            visibility,
            macro_stamp,
            role_stamp,
            spans,
            declaration_origin,
            excess_origin,
        ) = match (fact.value(), fact.facets()) {
            (ProjectionEvidence::Proven(value), ProjectionEvidence::Proven(facets)) => (
                *value,
                facets.readonly(),
                facets.method_kind(),
                facets.has_implementation_body(),
                facets.visibility(),
                facets.declared_in_macro_type_arg(),
                facets.merge_role(),
                facets.spans(),
                facets.declaration_origin().cloned(),
                facets.excess_origin(),
            ),
            _ => (
                graph.intern_node(SemanticNodeData::Opaque(QueryError::OpenSurface)),
                false,
                None,
                false,
                verter_type_expr::MemberVisibility::Public,
                crate::semantic_query::MacroOwnBodyStamp::NEUTRAL,
                crate::semantic_query::MergeRoleStamp::NEUTRAL,
                verter_type_expr::MemberSpans::default(),
                None,
                verter_type_expr::ExcessPropertyOrigin::NonLiteral,
            ),
        };
        members.push(ShallowSurfaceMember {
            key: crate::semantic_query::AuthoredPropertyKey::from_known(fact.key().clone()),
            value,
            optional: fact.presence() == crate::semantic_query::PositiveKeyPresence::Optional,
            readonly,
            method_kind,
            has_implementation_body,
            visibility,
            declared_in_macro_type_arg: macro_stamp,
            merge_role: role_stamp,
            spans,
            declaration_origin,
            excess_origin,
        });
    });
    let mut call_signatures = Vec::new();
    let mut construct_signatures = Vec::new();
    for signature in alternative.signatures() {
        match signature.kind() {
            crate::semantic_query::ObjectSignatureKind::Call => {
                call_signatures.push(signature.node());
            }
            crate::semantic_query::ObjectSignatureKind::Construct => {
                construct_signatures.push(signature.node());
            }
        }
    }
    let index_signatures: Vec<crate::semantic_query::IndexSignature> = alternative
        .indices()
        .iter()
        .filter_map(|index| {
            let (ProjectionEvidence::Proven(value_type), ProjectionEvidence::Proven(readonly)) =
                (index.value(), index.readonly())
            else {
                return None;
            };
            Some(crate::semantic_query::IndexSignature {
                key_type: index.key_type(),
                value_type: *value_type,
                readonly: *readonly,
                key_name: None,
                spans: index.spans(),
                declaration_origin: index.declaration_origin().cloned(),
            })
        })
        .collect();
    ShallowSurface::from_entries(
        members
            .into_iter()
            .map(ShallowSurfaceEntry::Member)
            .chain(
                call_signatures
                    .into_iter()
                    .map(ShallowSurfaceEntry::CallSignature),
            )
            .chain(
                construct_signatures
                    .into_iter()
                    .map(ShallowSurfaceEntry::ConstructSignature),
            )
            .chain(
                index_signatures
                    .into_iter()
                    .map(ShallowSurfaceEntry::IndexSignature),
            )
            .collect(),
        None,
    )
}

fn surface_view_from_shallow(surface: &ShallowSurface) -> SurfaceView {
    // `declared_in_macro_type_arg` and `merge_role` propagate from each
    // `ShallowSurfaceMember`. The dispatch walker preserves both through
    // intersection / union merges, so round-tripping through
    // `ShallowSurface` is lossless for the member provenance.
    //
    // Call / construct / index signatures and the keyspace are carried
    // verbatim from the `ShallowSurface` — the empty-path Shallow projection
    // no longer drops them (the load-bearing fix for the type-resolution
    // unification). `has_index_signature` is derived from the carried index
    // signatures so it stays consistent with them.
    let entries = surface
        .entries
        .iter()
        .map(|entry| match entry {
            ShallowSurfaceEntry::Member(m) => SurfaceEntry::Member(surface_member_from_shallow(m)),
            ShallowSurfaceEntry::CallSignature(node) => SurfaceEntry::CallSignature(*node),
            ShallowSurfaceEntry::ConstructSignature(node) => {
                SurfaceEntry::ConstructSignature(*node)
            }
            ShallowSurfaceEntry::IndexSignature(signature) => {
                SurfaceEntry::IndexSignature(signature.clone())
            }
        })
        .collect();
    SurfaceView::from_entries(
        entries,
        surface.keyspace,
        !surface.index_signatures.is_empty(),
    )
}

/// Empty `SurfaceView` used when the synthesiser has nothing to
/// contribute (e.g., open conditional with no branch chosen).
pub fn empty_surface_view() -> SurfaceView {
    SurfaceView::from_entries(Vec::new(), None, false)
}

/// Walk a key-space node tree and append every reachable string-literal
/// name into `out`. Returns true if every leaf was a string literal,
/// false if any leaf was non-literal (so the caller knows the keyspace
/// can't be enumerated). Recursive descent into Union arms; flat list
/// for Literal carriers.
fn collect_literal_keys(
    graph: &SemanticGraphStore,
    node: SemanticNodeId,
    out: &mut Vec<crate::project_semantic_dispatch::enumerate::KeyDomainKey>,
) -> bool {
    let data = match graph.node_data(node) {
        Some(d) => d,
        None => return false,
    };
    match &*data {
        SemanticNodeData::Literal(crate::semantic_query::LiteralValue::String(s)) => {
            out.push(crate::project_semantic_dispatch::enumerate::KeyDomainKey {
                key: crate::semantic_query::PropertyKey::string_literal(s.as_str()),
                literal: Some(crate::semantic_query::LiteralValue::String(s.clone())),
                binder: None,
            });
            true
        }
        // Numeric-literal keys publish as the canonical JS numeric string
        // while the substitution literal keeps the NUMERIC kind — same
        // contract as the shared `key_literals_from_keyspace_node`
        // enumeration (pinned tsgo, probe12: `{ [K in 1]: K }` = `{ 1: 1 }`).
        // Boolean / bigint literals stay non-enumerable via the catch-all.
        SemanticNodeData::Literal(crate::semantic_query::LiteralValue::Number(n)) => {
            out.push(crate::project_semantic_dispatch::enumerate::KeyDomainKey {
                key: crate::semantic_query::PropertyKey::from_js_number(*n),
                literal: Some(crate::semantic_query::LiteralValue::Number(*n)),
                binder: None,
            });
            true
        }
        SemanticNodeData::Union(arms) => {
            let arms = arms.members_arc();
            drop(data);
            for arm in arms.iter() {
                if !collect_literal_keys(graph, *arm, out) {
                    return false;
                }
            }
            true
        }
        _ => false,
    }
}

/// Worklist frame for the iterative `run_expansion`
/// driver. `Expand` advances one node; `Combine*` rebuilds a
/// compound from its previously-expanded arms.
enum ExpandFrame {
    Expand(SemanticNodeId),
    CombineIntersection {
        parent: SemanticNodeId,
        originals: Arc<[SemanticNodeId]>,
    },
    CombineUnion {
        parent: SemanticNodeId,
        originals: Arc<[SemanticNodeId]>,
    },
}

/// Tag for [`PathWalker::combine_expanded_arms`] — picks the compound
/// variant to intern when at least one arm changed.
enum ExpansionCombineKind {
    Intersection,
    Union,
}

impl<C: crate::resolver_core::ResolverCapabilities> ProjectSemanticDispatch<'_, C> {
    construction_ordinal_seam! {
        /// Positive member evidence of an object-projection formula for macro
        /// surface consumers (see [`spread_formula_positive_members_for_macro`]),
        /// computed in this dispatcher's construction lane. The members' value
        /// operands are this graph's; the canonical evidence the union merge
        /// gathers is deposited on this dispatcher. `Err` with the connected
        /// demand's trip when it cannot pay to read the alternatives.
        fn spread_formula_positive_members_for_macro(
            &self,
            formula: &crate::semantic_query::ObjectProjectionFormula,
        ) -> Result<Vec<crate::semantic_query::SurfaceMember>, crate::semantic_query::PartialReasonSet>
        {
            let alternatives = self.object_spread_alternatives(formula)?;
            let mut canonical_evidence = super::canonical_algebra::CanonicalEvidence::default();
            let members = spread_formula_positive_members_for_macro(
                self.graph(),
                &alternatives,
                self.construction_meter(),
                &mut canonical_evidence,
            );
            self.deposit_canonical_evidence(canonical_evidence);
            Ok(members)
        }
    }

    /// A literal index `base` proves absent, through the aliases and
    /// declarations `base` names: every constituent of a composite lacks it
    /// (`getPropertyOfType`), so the read is the checker's TS2339. A
    /// constituent that does not settle to an object, a deferred operator or
    /// an open type parameter among them, proves nothing.
    pub(super) fn indexed_access_proves_absence(
        &self,
        base: SemanticNodeId,
        index: &IndexKey,
        context: crate::semantic_query::ProjectionReductionContext,
    ) -> bool {
        let origin = self
            .graph()
            .node_scope(base)
            .and_then(|scope| scope.canonical_file());
        let mut pending = vec![base];
        let mut seen = rustc_hash::FxHashSet::default();
        while let Some(node) = pending.pop() {
            if !seen.insert(node) {
                continue;
            }
            let concrete = match self.unwrap_identity_carrier_for_relation(node) {
                super::relation::IdentityCarrierUnwrap::Concrete(concrete) => concrete,
                super::relation::IdentityCarrierUnwrap::Unresolvable => return false,
            };
            let data = self.graph().node_data(concrete);
            match data.as_deref() {
                Some(SemanticNodeData::Union(arms)) => {
                    pending.extend(arms.iter().copied());
                }
                Some(SemanticNodeData::Intersection(arms)) => {
                    pending.extend(arms.iter().copied());
                }
                Some(SemanticNodeData::Object(_)) => {
                    if !self.object_proves_index_absent(concrete, index, context, origin.clone()) {
                        return false;
                    }
                }
                // `unknown` has no property at all.
                Some(SemanticNodeData::Primitive(PrimitiveKind::Unknown)) => {}
                _ => match self
                    .normalize_node_for_structural_fact_demand(concrete, context)
                    .into_complete_node()
                {
                    Some(resolved) if resolved != concrete => pending.push(resolved),
                    _ => return false,
                },
            }
        }
        true
    }

    /// A literal index absent from an exact closed domain, including the
    /// apparent members the ordinary path reader adds. This proves absence
    /// without asking the unavailable member for a value.
    fn object_proves_index_absent(
        &self,
        base: SemanticNodeId,
        index: &IndexKey,
        context: crate::semantic_query::ProjectionReductionContext,
        origin: Option<verter_type_expr::OwnedStr>,
    ) -> bool {
        let key = match index {
            IndexKey::String(name) => PropertyKey::String(verter_type_expr::OwnedStr::from(name)),
            IndexKey::Number(value) => PropertyKey::from_js_number(value.get() as f64),
            IndexKey::UniqueSymbol(identity) => PropertyKey::UniqueSymbol(identity.clone()),
            IndexKey::Computed(_) => return false,
        };
        let Some(data) = self.graph().node_data(base) else {
            return false;
        };
        let SemanticNodeData::Object(view) = data.as_ref() else {
            return false;
        };
        if !view.key_domain_is_closed() {
            return false;
        }
        let fence = self.project_generation_signature();
        let mut walker = PathWalker::new(self, context, &fence);
        if !walker.surface_view_proves_absent(view, &key) {
            return false;
        }
        walker.origin_file = self
            .graph()
            .node_scope(base)
            .and_then(|scope| scope.canonical_file())
            .or(origin);
        self.probe_optional(|| {
            matches!(
                walker.apparent_member_surface(base, view, &key),
                ApparentMember::Absent
            )
            .then_some(true)
        })
        .unwrap_or(false)
    }

    /// Whether `node` provably excludes both `null` and `undefined`, so the
    /// checker's intersection of it with either is `never`: a literal, a
    /// non-nullish primitive (`object` included), an object, array, tuple
    /// or template-literal type, a signature, an interface or class
    /// reference, or an intersection with such an arm, at any nesting.
    pub fn provably_non_nullish(&self, node: SemanticNodeId) -> bool {
        use crate::graph_walk::Verdict;
        crate::graph_walk::classify(node, |node| {
            let Some(data) = self.graph().node_data(node) else {
                return Verdict::Leaf(Some(false));
            };
            Verdict::Leaf(Some(match data.as_ref() {
                SemanticNodeData::Literal(_)
                | SemanticNodeData::Object(_)
                | SemanticNodeData::Array { .. }
                | SemanticNodeData::Tuple { .. }
                | SemanticNodeData::TemplateLiteral { .. }
                | SemanticNodeData::Signature { .. } => true,
                SemanticNodeData::Primitive(kind) => matches!(
                    kind,
                    PrimitiveKind::String
                        | PrimitiveKind::Number
                        | PrimitiveKind::Boolean
                        | PrimitiveKind::BigInt
                        | PrimitiveKind::Symbol
                        | PrimitiveKind::Object
                ),
                SemanticNodeData::DeclRef { identity }
                | SemanticNodeData::InstantiationRef { base: identity, .. } => matches!(
                    self.prepared_decl_kind(identity),
                    Some(
                        verter_session_query::declarations::TypeDeclKind::Interface
                            | verter_session_query::declarations::TypeDeclKind::Class
                    )
                ),
                SemanticNodeData::Intersection(arms) => {
                    return Verdict::Any(arms.members_arc().to_vec());
                }
                _ => false,
            }))
        })
        .unwrap_or(false)
    }
}

#[cfg(test)]
mod m1_merge_visibility_tests {
    //! M1: contributor-aggregation visibility rules for the intersection
    //! (`merge_intersection_surfaces_with_graph`) and union
    //! (`merge_union_surfaces_for_macro`) surface merges.
    //!
    //! A merged member is `Public` ONLY when it is Public in EVERY contributing
    //! arm; a member non-public in any contributor stays non-public (never
    //! synthesized Public — BUG 2). The aggregation folds the MOST-RESTRICTIVE
    //! contributor visibility over the RAW contributor stream, so two
    //! contributors sharing one value type are still aggregated correctly
    //! (BUG 1 — the deduped value-node count would have mis-treated them as a
    //! single source). The result is arm-order INDEPENDENT.

    use verter_type_expr::{MemberSpans, MemberVisibility};

    use super::{ShallowSurface, ShallowSurfaceMember};

    /// Test-local 2-arg shims: these tests assert MERGE semantics, not
    /// evidence disposition, so the threaded evidence sinks locally.
    fn merge_intersection_surfaces_with_graph(
        graph: &SemanticGraphStore,
        arms: &[Option<ShallowSurface>],
    ) -> Option<ShallowSurface> {
        super::merge_intersection_surfaces_with_graph(
            crate::semantic_query_memo::GraphIn::<verter_audit::observe::Uncaptured>::of(graph),
            arms,
            crate::project_semantic_dispatch::canonical_algebra::ConstructionMeter::UNMETERED,
            &mut Default::default(),
        )
    }
    fn merge_union_surfaces_for_macro(
        graph: &SemanticGraphStore,
        arms: &[Option<ShallowSurface>],
    ) -> Option<ShallowSurface> {
        super::merge_union_surfaces_for_macro(
            crate::semantic_query_memo::GraphIn::<verter_audit::observe::Uncaptured>::of(graph),
            arms,
            crate::project_semantic_dispatch::canonical_algebra::ConstructionMeter::UNMETERED,
            &mut Default::default(),
        )
    }
    use crate::semantic_query::{MemberMergeRole, PrimitiveKind, SemanticNodeData};
    use crate::semantic_query_memo::SemanticGraphStore;

    fn member(
        graph: &SemanticGraphStore,
        name: &str,
        vis: MemberVisibility,
        role: MemberMergeRole,
        value_prim: PrimitiveKind,
    ) -> ShallowSurfaceMember {
        ShallowSurfaceMember {
            excess_origin: verter_type_expr::ExcessPropertyOrigin::NonLiteral,
            key: crate::semantic_query::AuthoredPropertyKey::string(name),
            value: graph.intern_node(SemanticNodeData::Primitive(value_prim)),
            optional: false,
            readonly: false,
            method_kind: None,
            has_implementation_body: false,
            visibility: vis,
            declared_in_macro_type_arg: crate::semantic_query::MacroOwnBodyStamp::NEUTRAL,
            merge_role: crate::semantic_query::ProjectionReductionContext::published(
                crate::semantic_query::ProjectionMode::Shallow,
            )
            .stamp_role(role),
            spans: MemberSpans::default(),
            declaration_origin: None,
        }
    }

    fn one_member_surface(m: ShallowSurfaceMember) -> ShallowSurface {
        ShallowSurface::from_entries(vec![super::ShallowSurfaceEntry::Member(m)], None)
    }

    #[test]
    fn merged_declaration_reductions_are_counted_per_carrier() {
        let graph = SemanticGraphStore::new();
        let _roots = graph.enter_node_root_scope();
        let object = |name| {
            let surface = one_member_surface(member(
                &graph,
                name,
                MemberVisibility::Public,
                MemberMergeRole::Authored,
                PrimitiveKind::Number,
            ));
            graph.intern_node(SemanticNodeData::Object(super::surface_view_from_shallow(
                &surface,
            )))
        };
        let (first, second) = (object("first"), object("second"));
        let reduce = |contributors: &[crate::semantic_query::SemanticNodeId]| {
            super::reduce_merged_decl_with_graph(
                crate::semantic_query_memo::GraphIn::<verter_audit::observe::Uncaptured>::of(
                    &graph,
                ),
                contributors,
            )
        };
        reduce(&[first, second]);
        reduce(&[first, second]);
        reduce(&[second, first]);
        assert_eq!(
            crate::loop5_instrumentation::merged_decl_reductions_in(Some(
                graph.operand_store_identity()
            )),
            crate::loop5_instrumentation::MergedDeclReductionTally {
                reductions: 3,
                carriers: 2,
                most_per_carrier: 2,
            },
            "each contributor order is its own carrier, and a carrier reduced again is counted again"
        );
    }

    #[test]
    fn nested_merged_contributors_keep_every_own_member() {
        let graph = SemanticGraphStore::new();
        let _roots = graph.enter_node_root_scope();
        let object = |name| {
            let surface = one_member_surface(member(
                &graph,
                name,
                MemberVisibility::Public,
                MemberMergeRole::Authored,
                PrimitiveKind::Number,
            ));
            graph.intern_node(SemanticNodeData::Object(super::surface_view_from_shallow(
                &surface,
            )))
        };
        let nested = graph.intern_node(SemanticNodeData::MergedDecl {
            contributors: crate::semantic_query::PayloadArray::from(vec![
                object("base"),
                object("same_file"),
            ]),
        });
        let alias = graph.intern_node(SemanticNodeData::Alias(nested));
        let peer = object("other_file");
        for contributors in [[alias, peer], [peer, alias]] {
            let node = super::reduce_merged_decl_with_graph(
                crate::semantic_query_memo::GraphIn::<verter_audit::observe::Uncaptured>::of(
                    &graph,
                ),
                &contributors,
            );
            let data = graph.node_data(node).expect("merged declaration has data");
            let SemanticNodeData::Object(view) = data.as_ref() else {
                panic!("merged own members form an object: {data:?}");
            };
            let mut names: Vec<_> = view
                .positive_members()
                .iter()
                .map(|member| member.string_name().expect("named member"))
                .collect();
            names.sort_unstable();
            assert_eq!(
                names,
                ["base", "other_file", "same_file"],
                "a same-file merge contributing to a cross-file merge keeps every member"
            );
        }
    }

    fn merged_member_visibility(surface: &ShallowSurface, name: &str) -> MemberVisibility {
        surface
            .members
            .iter()
            .find(|m| m.string_name() == Some(name))
            .unwrap_or_else(|| panic!("merged surface must contain `{name}`"))
            .visibility
    }

    /// Intersection `A & B`: a member present in both arms, non-public in BOTH,
    /// must stay non-public — aggregated to the most-restrictive — and the
    /// result must be arm-order INDEPENDENT.
    ///
    /// This is the BUG 1 + BUG 2 case: both arms carry the SAME value type
    /// (`number`), so the deduped value-node count is 1; the pre-fix code
    /// therefore treated it as a single contributor and used the FIRST arm's
    /// visibility (arm-order dependent), and a genuine multi-contributor would
    /// have collapsed to Public. The fix aggregates most-restrictive over RAW
    /// contributors.
    #[test]
    fn intersection_same_value_two_contributors_aggregates_most_restrictive() {
        let graph = SemanticGraphStore::new();

        // Arm order [Protected, Private] and [Private, Protected] must both
        // yield Private (most-restrictive), independent of order.
        let prot_then_priv = merge_intersection_surfaces_with_graph(
            &graph,
            &[
                Some(one_member_surface(member(
                    &graph,
                    "x",
                    MemberVisibility::Protected,
                    MemberMergeRole::Authored,
                    PrimitiveKind::Number,
                ))),
                Some(one_member_surface(member(
                    &graph,
                    "x",
                    MemberVisibility::Private,
                    MemberMergeRole::Authored,
                    PrimitiveKind::Number,
                ))),
            ],
        )
        .expect("intersection of two object arms merges");
        assert_eq!(
            merged_member_visibility(&prot_then_priv, "x"),
            MemberVisibility::Private,
            "protected & private (same value) must aggregate to Private",
        );

        let priv_then_prot = merge_intersection_surfaces_with_graph(
            &graph,
            &[
                Some(one_member_surface(member(
                    &graph,
                    "x",
                    MemberVisibility::Private,
                    MemberMergeRole::Authored,
                    PrimitiveKind::Number,
                ))),
                Some(one_member_surface(member(
                    &graph,
                    "x",
                    MemberVisibility::Protected,
                    MemberMergeRole::Authored,
                    PrimitiveKind::Number,
                ))),
            ],
        )
        .expect("intersection merges");
        assert_eq!(
            merged_member_visibility(&priv_then_prot, "x"),
            MemberVisibility::Private,
            "arm order must NOT change the merged visibility (private & protected = Private)",
        );
    }

    /// Intersection: a member public in BOTH arms stays Public; a member public
    /// in one arm and private in the other becomes Private (never Public).
    #[test]
    fn intersection_public_only_when_public_in_all_arms() {
        let graph = SemanticGraphStore::new();

        let both_public = merge_intersection_surfaces_with_graph(
            &graph,
            &[
                Some(one_member_surface(member(
                    &graph,
                    "x",
                    MemberVisibility::Public,
                    MemberMergeRole::Authored,
                    PrimitiveKind::Number,
                ))),
                Some(one_member_surface(member(
                    &graph,
                    "x",
                    MemberVisibility::Public,
                    MemberMergeRole::Authored,
                    PrimitiveKind::String,
                ))),
            ],
        )
        .expect("intersection merges");
        assert_eq!(
            merged_member_visibility(&both_public, "x"),
            MemberVisibility::Public,
            "public in both arms stays Public",
        );

        let one_private = merge_intersection_surfaces_with_graph(
            &graph,
            &[
                Some(one_member_surface(member(
                    &graph,
                    "x",
                    MemberVisibility::Public,
                    MemberMergeRole::Authored,
                    PrimitiveKind::Number,
                ))),
                Some(one_member_surface(member(
                    &graph,
                    "x",
                    MemberVisibility::Private,
                    MemberMergeRole::Authored,
                    PrimitiveKind::String,
                ))),
            ],
        )
        .expect("intersection merges");
        assert_eq!(
            merged_member_visibility(&one_private, "x"),
            MemberVisibility::Private,
            "public-in-one + private-in-other must be Private (never Public)",
        );
    }

    /// Union `A | B`: a member declared in both arms aggregates to the
    /// most-restrictive, arm-order independent. Public only when Public in every
    /// declaring arm.
    #[test]
    fn union_member_in_all_arms_aggregates_most_restrictive() {
        let graph = SemanticGraphStore::new();

        let prot_then_priv = merge_union_surfaces_for_macro(
            &graph,
            &[
                Some(one_member_surface(member(
                    &graph,
                    "x",
                    MemberVisibility::Protected,
                    MemberMergeRole::Authored,
                    PrimitiveKind::Number,
                ))),
                Some(one_member_surface(member(
                    &graph,
                    "x",
                    MemberVisibility::Private,
                    MemberMergeRole::Authored,
                    PrimitiveKind::Number,
                ))),
            ],
        )
        .expect("union merges");
        assert_eq!(
            merged_member_visibility(&prot_then_priv, "x"),
            MemberVisibility::Private,
            "union protected|private must aggregate to Private",
        );

        // Arm-order independent.
        let priv_then_prot = merge_union_surfaces_for_macro(
            &graph,
            &[
                Some(one_member_surface(member(
                    &graph,
                    "x",
                    MemberVisibility::Private,
                    MemberMergeRole::Authored,
                    PrimitiveKind::Number,
                ))),
                Some(one_member_surface(member(
                    &graph,
                    "x",
                    MemberVisibility::Protected,
                    MemberMergeRole::Authored,
                    PrimitiveKind::Number,
                ))),
            ],
        )
        .expect("union merges");
        assert_eq!(
            merged_member_visibility(&priv_then_prot, "x"),
            MemberVisibility::Private,
            "union arm order must NOT change merged visibility",
        );
    }

    /// Union: a member declared in only ONE arm carries that arm's visibility
    /// (the single-source case is preserved by the aggregate).
    #[test]
    fn union_single_arm_member_keeps_its_visibility() {
        let graph = SemanticGraphStore::new();
        let merged = merge_union_surfaces_for_macro(
            &graph,
            &[
                Some(one_member_surface(member(
                    &graph,
                    "only_a",
                    MemberVisibility::Protected,
                    MemberMergeRole::Authored,
                    PrimitiveKind::Number,
                ))),
                Some(one_member_surface(member(
                    &graph,
                    "only_b",
                    MemberVisibility::Public,
                    MemberMergeRole::Authored,
                    PrimitiveKind::String,
                ))),
            ],
        )
        .expect("union merges");
        assert_eq!(
            merged_member_visibility(&merged, "only_a"),
            MemberVisibility::Protected,
            "a member in a single arm keeps that arm's accessibility",
        );
        assert_eq!(
            merged_member_visibility(&merged, "only_b"),
            MemberVisibility::Public,
        );
    }
}

#[cfg(test)]
mod excess_origin_carrier_tests {
    //! Lossless `excess_origin` carriage through the walker's intermediate
    //! `ShallowSurface` state (the shallow-projection round trip) and the
    //! merge-synthesis demotion rule (a member absorbed from more than one
    //! contributor never retains `FreshOwn`).

    use std::sync::Arc;

    use verter_type_expr::ExcessPropertyOrigin;

    use super::{surface_view_from_shallow, ShallowSurface};
    use crate::semantic_query::{PrimitiveKind, SemanticNodeData, SurfaceMember};
    use crate::semantic_query_memo::SemanticGraphStore;

    fn member_with_origin(
        graph: &SemanticGraphStore,
        name: &str,
        origin: ExcessPropertyOrigin,
    ) -> SurfaceMember {
        SurfaceMember {
            key: crate::semantic_query::AuthoredPropertyKey::string(name),
            value: graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::String)),
            optional: false,
            readonly: false,
            method_kind: None,
            has_implementation_body: false,
            visibility: verter_type_expr::MemberVisibility::Public,
            excess_origin: origin,
            spans: Default::default(),
            declaration_origin: None,
            declared_in_macro_type_arg: crate::semantic_query::MacroOwnBodyStamp::NEUTRAL,
            merge_role: crate::semantic_query::MergeRoleStamp::NEUTRAL,
        }
    }

    /// The shallow round trip (`SurfaceView` → `ShallowSurface` →
    /// `SurfaceView`) preserves each member's `excess_origin` verbatim —
    /// `FreshOwn`, `SpreadTainted`, and `NonLiteral` all survive.
    #[test]
    fn shallow_round_trip_preserves_excess_origin() {
        let graph = SemanticGraphStore::new();
        let view = crate::semantic_query::surface_view! {
            members: Arc::from(
                vec![
                    member_with_origin(&graph, "fresh", ExcessPropertyOrigin::FreshOwn),
                    member_with_origin(&graph, "tainted", ExcessPropertyOrigin::SpreadTainted),
                    member_with_origin(&graph, "plain", ExcessPropertyOrigin::NonLiteral),
                ]
                .into_boxed_slice(),
            ),
            call_signatures: Arc::from(Vec::new().into_boxed_slice()),
            construct_signatures: Arc::from(Vec::new().into_boxed_slice()),
            index_signatures: Arc::from(Vec::new().into_boxed_slice()),
            keyspace: None,
            has_index_signature: false,
        };

        let round = surface_view_from_shallow(&ShallowSurface::from_object(&view));
        let origin_of = |name: &str| {
            round
                .positive_members()
                .iter()
                .find(|m| m.string_name() == Some(name))
                .unwrap_or_else(|| panic!("member `{name}` survives the round trip"))
                .excess_origin
        };
        assert_eq!(origin_of("fresh"), ExcessPropertyOrigin::FreshOwn);
        assert_eq!(origin_of("tainted"), ExcessPropertyOrigin::SpreadTainted);
        assert_eq!(origin_of("plain"), ExcessPropertyOrigin::NonLiteral);
    }
}

#[cfg(test)]
mod overload_carrier_exclusion_tests {
    //! The overload-carrier exclusion is specified by CARRIER SEMANTICS: a
    //! member-value intersection whose contributor MAY contribute call
    //! signatures is an overload-ordered carrier the commutative canonical
    //! algebra must not reorder. The classification therefore follows
    //! transparent alias/reference carriers and fails CLOSED (order
    //! preserved) on any contributor whose callability cannot be decided
    //! from the graph alone.

    use super::{merge_intersection_surfaces_with_graph, ShallowSurface, ShallowSurfaceMember};
    use crate::semantic_query::{PrimitiveKind, SemanticNodeData, SurfaceEntry, SurfaceView};
    use crate::semantic_query_memo::SemanticGraphStore;

    fn value_member(
        name: &str,
        value: crate::semantic_query::SemanticNodeId,
    ) -> ShallowSurfaceMember {
        ShallowSurfaceMember {
            excess_origin: verter_type_expr::ExcessPropertyOrigin::NonLiteral,
            key: crate::semantic_query::AuthoredPropertyKey::string(name),
            value,
            optional: false,
            readonly: false,
            method_kind: None,
            has_implementation_body: false,
            visibility: verter_type_expr::MemberVisibility::Public,
            declared_in_macro_type_arg: crate::semantic_query::MacroOwnBodyStamp::NEUTRAL,
            merge_role: crate::semantic_query::MergeRoleStamp::NEUTRAL,
            spans: verter_type_expr::MemberSpans::default(),
            declaration_origin: None,
        }
    }

    /// Two authored intersection arms contribute the same member `m` with
    /// ALIAS-wrapped callable values, the aliases interned in reverse of
    /// authored order (the second contributor's alias holds the LOWER
    /// ordinal). A shallow shape check misses the callable behind the alias,
    /// routes the value intersection through the commutative canonical sort,
    /// and publishes the overload arms in the OPPOSITE order — call
    /// resolution then observes the wrong ordered signature set. The carrier
    /// classification must follow the alias and preserve authored order.
    #[test]
    fn alias_wrapped_callables_keep_authored_overload_order() {
        let graph = SemanticGraphStore::new();
        let _scope = graph.enter_node_root_scope();
        let ret_a = graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::String));
        let ret_b = graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::Number));
        let callable_object = |ret: crate::semantic_query::SemanticNodeId| {
            graph.intern_node(SemanticNodeData::Object(SurfaceView::from_entries(
                vec![SurfaceEntry::CallSignature(ret)],
                None,
                false,
            )))
        };
        // Adversarial interning order: B's alias FIRST, so its ordinal sorts
        // lower than A's.
        let alias_b = graph.intern_node(SemanticNodeData::Alias(callable_object(ret_b)));
        let alias_a = graph.intern_node(SemanticNodeData::Alias(callable_object(ret_a)));
        assert!(alias_b.0 < alias_a.0, "fixture needs the reversed ordinals");

        let arm = |value| {
            Some(ShallowSurface::from_entries(
                vec![super::ShallowSurfaceEntry::Member(value_member("m", value))],
                None,
            ))
        };
        let mut evidence =
            crate::project_semantic_dispatch::canonical_algebra::CanonicalEvidence::default();
        let merged = merge_intersection_surfaces_with_graph(
            crate::semantic_query_memo::GraphIn::<verter_audit::observe::Uncaptured>::of(&graph),
            &[arm(alias_a), arm(alias_b)],
            crate::project_semantic_dispatch::canonical_algebra::ConstructionMeter::UNMETERED,
            &mut evidence,
        )
        .expect("two live arms merge");
        let value = merged
            .members
            .iter()
            .find(|m| m.string_name() == Some("m"))
            .expect("member m survives")
            .value;
        match graph.node_data(value).as_deref() {
            Some(SemanticNodeData::Intersection(arms)) => {
                assert_eq!(
                    arms.as_ref(),
                    &[alias_a, alias_b],
                    "authored contribution order is the overload order — the \
                     canonical (commutative) sort must not touch an \
                     alias-wrapped callable carrier"
                );
            }
            other => panic!("expected the order-preserving intersection carrier, got {other:?}"),
        }
    }

    /// The same contract for BARE callable objects — the case the alias
    /// twin above cannot reach, because an `Alias` is not an `Object` and
    /// so never entered the all-objects surface merge in the first place.
    ///
    /// Two arms contribute member `m` as a plain callable `Object` each.
    /// Merging their SURFACES would concatenate the call-signature nodes
    /// with identity dedup and publish ONE object carrying both — a second
    /// producer of callable intersections beside the signature kernel,
    /// with weaker rules (no signature-equivalence dedup, no mixin
    /// composition). `docs/arch/signature-kernel.md` §15 retires that
    /// standalone callable merging: the value must stay an ordered
    /// `Intersection` carrier so `SignaturesOfType` answers it through
    /// the kernel's intersection composition
    /// (`signature_kernel::SignatureComposition::intersection`).
    #[test]
    fn bare_callable_objects_stay_a_kernel_owned_intersection_carrier() {
        let graph = SemanticGraphStore::new();
        let _scope = graph.enter_node_root_scope();
        let ret_a = graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::String));
        let ret_b = graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::Number));
        let callable_object = |ret: crate::semantic_query::SemanticNodeId| {
            graph.intern_node(SemanticNodeData::Object(SurfaceView::from_entries(
                vec![SurfaceEntry::CallSignature(ret)],
                None,
                false,
            )))
        };
        let object_a = callable_object(ret_a);
        let object_b = callable_object(ret_b);
        let arm = |value| {
            Some(ShallowSurface::from_entries(
                vec![super::ShallowSurfaceEntry::Member(value_member("m", value))],
                None,
            ))
        };
        let mut evidence =
            crate::project_semantic_dispatch::canonical_algebra::CanonicalEvidence::default();
        let merged = merge_intersection_surfaces_with_graph(
            crate::semantic_query_memo::GraphIn::<verter_audit::observe::Uncaptured>::of(&graph),
            &[arm(object_a), arm(object_b)],
            crate::project_semantic_dispatch::canonical_algebra::ConstructionMeter::UNMETERED,
            &mut evidence,
        )
        .expect("two live arms merge");
        let value = merged
            .members
            .iter()
            .find(|m| m.string_name() == Some("m"))
            .expect("member m survives")
            .value;
        match graph.node_data(value).as_deref() {
            Some(SemanticNodeData::Intersection(arms)) => {
                assert_eq!(
                    arms.as_ref(),
                    &[object_a, object_b],
                    "authored contribution order is the overload order"
                );
            }
            Some(SemanticNodeData::Object(view)) => panic!(
                "the walker merged the callable arms into ONE surface carrying {} call \
                 signatures — that is the standalone callable merging §15 retires; the \
                 signature kernel must own it",
                view.call_signatures.len()
            ),
            other => panic!("expected the order-preserving intersection carrier, got {other:?}"),
        }
    }

    /// The narrowing must not divert EVERY object intersection: two
    /// contributors that carry no call or construct signature of their own
    /// still merge into ONE surface, as `{ a: 1 } & { b: 2 }` always has.
    /// Only a callable contributor belongs to the signature kernel.
    #[test]
    fn non_callable_object_values_still_merge_into_one_surface() {
        let graph = SemanticGraphStore::new();
        let _scope = graph.enter_node_root_scope();
        let keyspace = graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::String));
        // Two DISTINCT plain surfaces (distinct keyspaces keep them from
        // interning to one node), neither carrying a signature entry.
        let value_a = graph.intern_node(SemanticNodeData::Object(SurfaceView::from_entries(
            vec![],
            Some(keyspace),
            false,
        )));
        let value_b = graph.intern_node(SemanticNodeData::Object(SurfaceView::from_entries(
            vec![],
            None,
            false,
        )));
        assert_ne!(value_a, value_b, "the fixture needs two distinct surfaces");
        let arm = |value| {
            Some(ShallowSurface::from_entries(
                vec![super::ShallowSurfaceEntry::Member(value_member("m", value))],
                None,
            ))
        };
        let mut evidence =
            crate::project_semantic_dispatch::canonical_algebra::CanonicalEvidence::default();
        let merged = merge_intersection_surfaces_with_graph(
            crate::semantic_query_memo::GraphIn::<verter_audit::observe::Uncaptured>::of(&graph),
            &[arm(value_a), arm(value_b)],
            crate::project_semantic_dispatch::canonical_algebra::ConstructionMeter::UNMETERED,
            &mut evidence,
        )
        .expect("two live arms merge");
        let value = merged
            .members
            .iter()
            .find(|m| m.string_name() == Some("m"))
            .expect("member m survives")
            .value;
        assert!(
            matches!(
                graph.node_data(value).as_deref(),
                Some(SemanticNodeData::Object(_))
            ),
            "two NON-callable object values still merge into one surface"
        );
    }

    /// Mint one UNRESOLVED reference carrier of `kind` naming `name`. None
    /// of these can be classified callable-or-not without resolving the
    /// reference, so each must fail closed.
    fn reference_carrier(
        graph: &SemanticGraphStore,
        kind: &str,
        name: &str,
    ) -> crate::semantic_query::SemanticNodeId {
        use crate::semantic_query::{
            BinderScopeId, DeclIdentity, NodeScopeId, ScopeId, ValueRootKey,
        };
        use std::sync::Arc;

        let owner = verter_type_expr::TopLevelOwnerId::ordinary_file();
        let identity = DeclIdentity {
            canonical_id: verter_type_expr::OwnedStr::from("/carrier.ts"),
            owner,
            whole_hash: Default::default(),
            decl_name: verter_type_expr::OwnedStr::from(name),
        };
        let empty_args: Arc<[crate::semantic_query::SemanticNodeId]> =
            Arc::from(Vec::new().into_boxed_slice());
        let data = match kind {
            "DeclRef" => SemanticNodeData::DeclRef { identity },
            "InstantiationRef" => SemanticNodeData::InstantiationRef {
                base: identity,
                args: crate::semantic_query::PayloadArray::from(
                    vec![graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::String))]
                        .into_boxed_slice(),
                ),
            },
            "BareRef" => {
                SemanticNodeData::new_bare_ref(Arc::from(name), NodeScopeId::Global, empty_args)
            }
            "ImportType" => SemanticNodeData::new_import_type(
                Arc::from("./m"),
                verter_type_expr::OwnedSlice::from(
                    vec![verter_type_expr::OwnedStr::from(name)].into_boxed_slice(),
                ),
                empty_args,
                false,
            ),
            "TypeOf" => SemanticNodeData::new_typeof(
                ValueRootKey {
                    scope: ScopeId {
                        canonical_id: verter_type_expr::OwnedStr::from("/carrier.ts"),
                        owner,
                        local_scope: None,
                        binder_scope_id: BinderScopeId::file_scope(owner),
                    },
                    name: verter_type_expr::OwnedStr::from(name),
                },
                verter_type_expr::OwnedSlice::default(),
                empty_args,
            ),
            other => unreachable!("unknown reference carrier kind `{other}`"),
        };
        graph.intern_node(data)
    }

    /// Assert that a member-value intersection over `[a, b]` preserved the
    /// AUTHORED arm order — i.e. the classification failed closed and the
    /// commutative canonical sort never ran. `b` is interned with the LOWER
    /// ordinal, so a canonical (ordinal-sorted) route would emit `[b, a]`.
    fn assert_authored_order_preserved(
        graph: &SemanticGraphStore,
        a: crate::semantic_query::SemanticNodeId,
        b: crate::semantic_query::SemanticNodeId,
        what: &str,
    ) {
        assert!(
            b.0 < a.0,
            "{what}: fixture needs the reversed ordinals (b interned first)"
        );
        let arm = |value| {
            Some(ShallowSurface::from_entries(
                vec![super::ShallowSurfaceEntry::Member(value_member("m", value))],
                None,
            ))
        };
        let mut evidence =
            crate::project_semantic_dispatch::canonical_algebra::CanonicalEvidence::default();
        let merged = merge_intersection_surfaces_with_graph(
            crate::semantic_query_memo::GraphIn::<verter_audit::observe::Uncaptured>::of(graph),
            &[arm(a), arm(b)],
            crate::project_semantic_dispatch::canonical_algebra::ConstructionMeter::UNMETERED,
            &mut evidence,
        )
        .expect("two live arms merge");
        let value = merged
            .members
            .iter()
            .find(|m| m.string_name() == Some("m"))
            .expect("member m survives")
            .value;
        match graph.node_data(value).as_deref() {
            Some(SemanticNodeData::Intersection(arms)) => assert_eq!(
                arms.as_ref(),
                &[a, b],
                "{what}: callability is not decidable from the node alone, so the \
                 overload-carrier classification must FAIL CLOSED and keep the \
                 authored arm order — the commutative canonical sort would emit \
                 the reversed overload set"
            ),
            other => {
                panic!("{what}: expected the order-preserving intersection carrier, got {other:?}")
            }
        }
    }

    /// Mint one apparent-type carrier of `kind` over `terminal`. Each takes
    /// its apparent surface from a GLOBAL backing interface user code may
    /// augment with a call signature.
    fn apparent_type_carrier(
        graph: &SemanticGraphStore,
        kind: &str,
        terminal: PrimitiveKind,
    ) -> crate::semantic_query::SemanticNodeId {
        let element = graph.intern_node(SemanticNodeData::Primitive(terminal));
        let data = match kind {
            "Array" => SemanticNodeData::Array {
                element,
                readonly: false,
            },
            "Tuple" => SemanticNodeData::Tuple {
                elements: crate::semantic_query::PayloadArray::from(
                    vec![crate::semantic_query::TupleElement {
                        label: None,
                        value: element,
                        optional: false,
                        rest: false,
                    }]
                    .into_boxed_slice(),
                ),
                readonly: false,
            },
            "TemplateLiteral" => SemanticNodeData::TemplateLiteral {
                quasis: verter_type_expr::OwnedSlice::<verter_type_expr::OwnedStr>::from(
                    vec![verter_type_expr::OwnedStr::from("hello-")].into_boxed_slice(),
                ),
                expressions: crate::semantic_query::PayloadArray::from(
                    vec![element].into_boxed_slice(),
                ),
            },
            other => unreachable!("unknown apparent-type carrier kind `{other}`"),
        };
        graph.intern_node(data)
    }

    /// An array, a tuple and a template literal all take their apparent
    /// surface from a GLOBAL backing interface (`Array<T>` / `String`) that
    /// user code may legally augment with a call signature. Verified
    /// against the pinned TypeScript compiler: with
    /// `declare global { interface Array<T> { (m: "call-me"): number } }`
    /// both `string[]` and `[string, number]` are callable, and the same
    /// `String` augmentation makes a template-literal type callable — while
    /// the un-augmented program rejects the call with TS2349. So callability
    /// is NOT decidable from the node alone and the classification must fail
    /// closed, preserving the raw ordered overload carrier.
    #[test]
    fn augmentable_apparent_type_carriers_keep_authored_overload_order() {
        for kind in ["Array", "Tuple", "TemplateLiteral"] {
            let graph = SemanticGraphStore::new();
            let _scope = graph.enter_node_root_scope();
            // Adversarial interning order: the SECOND authored contributor
            // is minted first, so its ordinal sorts lower.
            let b = apparent_type_carrier(&graph, kind, PrimitiveKind::Number);
            let a = apparent_type_carrier(&graph, kind, PrimitiveKind::String);
            assert_authored_order_preserved(&graph, a, b, kind);
        }
    }

    /// A `keyof` domain fails closed. Measured against the pinned
    /// TypeScript compiler: a global `String` augmentation with a call
    /// signature makes a value typed `keyof { a: 1; b: 2 }` callable
    /// (the un-augmented program rejects with TS2349 "No constituent of
    /// type '\"a\" | \"b\"' is callable"), and a MIXED-key domain
    /// (`keyof { a: 1; 3: 2 }` = `"a" | 3`) draws its call-signature
    /// set from TWO independently augmentable backing interfaces
    /// (`String` AND `Number`) — a set no single scalar arm shares. The
    /// deferred `KeyOf` shell's operand is OPEN, so neither its key
    /// domains nor its backing-interface set is decidable from the node
    /// alone; the classification must fail closed and keep the authored
    /// overload order.
    #[test]
    fn keyof_domain_keeps_authored_overload_order() {
        let graph = SemanticGraphStore::new();
        let _scope = graph.enter_node_root_scope();
        let type_param = |name: &str| {
            graph.intern_node(SemanticNodeData::TypeParam {
                decl: crate::semantic_query::DeclIdentity::synthetic(name),
                param_index: 0,
                constraint: None,
                default: None,
                display_name: verter_type_expr::OwnedStr::from(name),
            })
        };
        // Adversarial interning order: the SECOND authored contributor
        // is minted first, so its ordinal sorts lower.
        let b = graph.intern_node(SemanticNodeData::KeyOf {
            base: type_param("B"),
        });
        let a = graph.intern_node(SemanticNodeData::KeyOf {
            base: type_param("A"),
        });
        assert_authored_order_preserved(&graph, a, b, "KeyOf");
    }

    /// Every UNRESOLVED reference carrier fails closed. A `DeclRef`,
    /// `InstantiationRef`, `BareRef`, `ImportType` or `TypeOf` may resolve
    /// to a callable, so the graph alone cannot prove the contributor
    /// signature-free; routing it through the commutative canonical algebra
    /// would reorder the overload arms and make call resolution observe the
    /// wrong ordered signature set.
    #[test]
    fn unresolved_reference_carriers_keep_authored_overload_order() {
        for kind in [
            "DeclRef",
            "InstantiationRef",
            "BareRef",
            "ImportType",
            "TypeOf",
        ] {
            let graph = SemanticGraphStore::new();
            let _scope = graph.enter_node_root_scope();
            // Adversarial interning order: the SECOND authored contributor
            // is minted first, so its ordinal sorts lower.
            let b = reference_carrier(&graph, kind, "B");
            let a = reference_carrier(&graph, kind, "A");
            assert_authored_order_preserved(&graph, a, b, kind);
        }
    }

    /// A classification walk that exhausts its node budget is UNDECIDED,
    /// not "non-callable". The terminal here is a provably signature-free
    /// primitive, but it sits behind more transparent alias hops than the
    /// walk may visit, so the classification must fail closed rather than
    /// let an unclassified contributor reach the commutative sort.
    #[test]
    fn budget_exhausted_classification_keeps_authored_overload_order() {
        let graph = SemanticGraphStore::new();
        let _scope = graph.enter_node_root_scope();
        let deep_chain = |terminal: PrimitiveKind| {
            let mut node = graph.intern_node(SemanticNodeData::Primitive(terminal));
            // bounded-loop: fixed 80-hop fixture chain, comfortably past the classification walk's node budget.
            for _ in 0..80 {
                node = graph.intern_node(SemanticNodeData::Alias(node));
            }
            node
        };
        let b = deep_chain(PrimitiveKind::Number);
        let a = deep_chain(PrimitiveKind::String);
        assert_authored_order_preserved(&graph, a, b, "budget-exhausted alias chain");
    }
}

#[cfg(test)]
#[path = "walk_aggregation_scale_tests.rs"]
mod aggregation_scale_tests;
