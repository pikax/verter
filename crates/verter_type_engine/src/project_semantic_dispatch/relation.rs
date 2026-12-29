//! Relation engine — the SOLE relation authority, riding
//! `execute(SemanticQueryKey::Relate)` on the cold-compute frame of the ONE
//! resolver (design `.claude/skills/type-resolution/SKILL.md`).
//!
//! Every relation judgement — top-level consumer asks, conditional branch
//! selection, `Extract`/`Exclude` per-arm filtering, the oracle adapter,
//! AND every recursive assignability sub-relation — re-enters the SAME
//! full-key authority [`ProjectSemanticDispatch::execute_relate`]. Comparable
//! member descent stays inside its root frame's iterative budget.
//!
//! The two descents are DELIBERATELY not one walker. Assignability answers
//! "is every source inhabitant a target inhabitant"; comparability answers
//! "is there one inhabitant of both". They agree on nothing below the root:
//! a union SOURCE conjoins for assignability and disjoins for comparability,
//! an extra source member is an excess-property question for one and
//! irrelevant to the other, and optional members are skipped by one and
//! variance-checked by the other. Sharing a descent would mean one walker
//! branching on the relation kind at every hop — a second engine wearing one
//! name. What they DO share is the single proven-disjoint tag oracle
//! ([`super::canonical_algebra::tag_level_disjoint`]) and the single nominal
//! leaf, which is where a drift between them would actually be a defect.
//! Extending object descent (index signatures, `ObjectSpreadProgram`,
//! `Alias` / `MergedDecl` decomposition) must therefore be decided per
//! descent, not assumed to propagate.
//!
//! The divergence extends past the descent SHAPE into cycle discipline.
//! Assignability re-enters the full authority for every sub-relation, so a
//! re-entered pair goes through the transaction's obligation/re-discharge
//! machinery. Comparability's member descent stays inside ONE frame, so it
//! carries its own coinductive assumption: a pair re-entered while still
//! being decided is assumed to OVERLAP. That direction is the safe one — both
//! folds propagate permissiveness, so an assumption can only miss a
//! disjointness proof, never mint one, and a frame-local memo entry finished
//! under an assumption carries only that same permissiveness forward. Only
//! the ROOT pair is published to the shared memo, so no assumed sub-result
//! escapes the frame that made the assumption.
//!
//! Disjointness proofs and intersection collapse are two different jobs.
//! The oracle SUPPLIES the proof — concrete tag conflicts (delegated to the
//! crate's sole proven-disjoint tag oracle, so it cannot drift from the
//! canonical intersection collapse), the nominal axis, and two structural
//! surfaces carrying the same REQUIRED member with disjoint values (a
//! COMPOSED root — an intersection body, an object-spread program — is
//! composed into its one-level surface first, so an `A & { kind: "a" }`
//! versus `A & { kind: "b" }` conflict is still proved, at any member
//! depth). Reducing a provably disjoint intersection to `never` is the
//! canonical algebra's decision: the proof carries the checker's collapse
//! class for the pair ([`DisjointnessProof::checker_reduces_intersection_to_never`]),
//! and a consumer narrows to `never` only on the checker-compatible
//! unit-discriminant criteria — disjoint tags, distinct `unique symbol`
//! identities, or a conflicting shared REQUIRED member whose values are
//! both unit types. A conflict reachable only through non-unit member
//! values keeps `A & B`, exactly as `tsc`'s `getNarrowedType` keeps it.
//!
//! There is one reentry substrate, not a second engine: the per-transaction
//! [`super::dispatch_txn::CheckerDispatchTransaction`] provides the
//! obligation/re-discharge machinery and the coinductive assumption, and
//! decided binary judgements admit into the `Relate` family slot and
//! warm-serve through the standard family read.
//!
//! Admission (design §2.3 / Decision 4): a pure non-binding SCC closes at
//! SCC-close (positive ⇒ `Assignable` + `CoinductiveCycle`; a negative
//! non-assumptive obligation ⇒ publishable `NotAssignable`); any
//! `Unknown` / budget edge routes the WHOLE component through `ReturnOnly`
//! — `Unknown` is NEVER admitted anywhere (memo / fact / reverse index),
//! and a public `BudgetExceeded` payload is returned to the caller with
//! admission suppressed (three-layer non-admission). The
//! `shallow_relation_check` prefilter survives ONLY as the O(tag) fast
//! reject INSIDE this authority (RI-5), never a parallel truth source.
//!
//! Reverse-mapped recovery's input preflight, precision boundary, opaque-state
//! polarity, and fixture ledger live in `/type-resolution` under
//! "Reverse-homomorphic mapped recovery".

use std::ops::ControlFlow;
use std::sync::Arc;
use verter_session_query::source::demand::ExpressionSourceDemand as _;
use verter_type_expr::OwnedStr;

use rustc_hash::{FxHashMap, FxHashSet};

use super::conditional_decision::{exact_reading, ConditionalReading};
use super::declared_read_widening::literal_primitive;
use super::dispatch_txn::{
    provisional_relate_step, redischarge_is_stable, CompletedResolveCallMember, CompletedSccMember,
    FlowReturnPendingOutcome, InferenceOccurrence, ObligationFrameDomain, ObligationIdentity,
    PendingObligation, PendingObligationDomain, PendingVerdict, ProvisionalSubstitution,
    ProvisionalVerdict, RelationEnvironment, RelationFrameState, RelationPendingState,
    RelationStep, ResolveCallPendingState, StrictFamilyConfig,
};
use super::helper_continuation::{HelperDelivery, HelperRequest, HelperStep};
use super::inference::session::{
    InferenceInfoSetup, InferenceSession, InferenceSessionSetup, InferenceSessionState,
    ReverseRecoveredEntry, SessionCheckpoint,
};
use super::query_frames::OperandDemand;
#[cfg(feature = "semantic-observe")]
use super::relation_explanation::RelationExplanation;
use super::relation_predicates::*;
use super::relation_variance::MarkerPair;
use super::ProjectSemanticDispatch;
use crate::semantic_query::{
    ConstParamPolicy, ContextualInferenceMode, DeclIdentity, IndexKey, InferBinding,
    InferenceCandidatePriority, InferencePassKind, LiteralValue, NoInferMask, OptionalityMod,
    PrimitiveKind, ProjectionReductionContext, QueryError, QueryResult, ReadonlyMod,
    RecursionOrBudgetCap, RelateMemoKey, RelationContext, RelationKind, RelationOutcome,
    RelationPayload, RelationPolicy, RelationResult, SemanticNodeData, SemanticNodeId,
    SemanticQueryApi, SemanticQueryKey, SemanticQueryOutput, SemanticQueryValue, SurfaceView,
    VariancePhase,
};
use crate::semantic_query_memo::InlineMemberFlight;

/// An immutable target's literal values, shared only within its operation.
/// `None` preserves the ordinary ordered relation for a nonliteral member.
#[derive(Debug)]
pub(super) struct LiteralUnionIndex {
    values: Option<FxHashSet<super::canonical_algebra::LiteralValueIdentity>>,
    roots: Vec<crate::semantic_query_memo::ObservedGraphSelfRoot>,
    receipt: Arc<super::cost_receipt::DemandCostReceipt>,
}

pub(super) type LiteralUnionIndexes =
    verter_execution::sync_cell::SyncRefCell<FxHashMap<SemanticNodeId, Arc<LiteralUnionIndex>>>;

#[derive(Hash, PartialEq, Eq)]
struct LiteralUnionIndexKey(SemanticNodeId);

/// Where a membership index is prepared: inside a relation frame, whose
/// refusal it records on that frame, or ahead of any relation frame (a pair
/// question), where a refusal falls back to the relation authority.
#[derive(Clone, Copy, PartialEq, Eq)]
enum IndexPreparation {
    InRelation,
    AheadOfRelation,
}

#[cfg(any(test, feature = "test-support"))]
std::thread_local! {
    static REDISCHARGE_EXECUTE_VISITS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

#[cfg(any(test, feature = "test-support"))]
fn redischarge_execute_visits_for_tests() -> usize {
    REDISCHARGE_EXECUTE_VISITS.get()
}

#[cfg(any(test, feature = "test-support"))]
pub(super) fn record_redischarge_execute_visit_for_tests() {
    REDISCHARGE_EXECUTE_VISITS.set(REDISCHARGE_EXECUTE_VISITS.get() + 1);
}

/// The O(tag) fast-reject prefilter verdict (RI-5) — the retired
/// `shallow_relation_check`, surviving ONLY as a tag-only prefilter inside
/// the relation authority. `Unknown` falls through to the full structural
/// reducer; the decided arms short-circuit BEFORE any recursive
/// structural work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ShallowRelation {
    Assignable,
    NotAssignable,
    Unknown,
}

/// Which in-scope inference position a pattern-side `Infer` occupies —
/// drives the candidate's priority rung and combination variance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InferPosition {
    /// Covariant pattern position (object property, tuple/array element,
    /// bare) — the `Argument` rung.
    Covariant,
    /// Function parameter — the `Argument` rung, contravariant
    /// combination.
    ContravariantParam,
    /// A method parameter retains covariant candidate combination through
    /// every nested inference position while reversing orientation.
    BivariantParam,
    /// Function return — the enclosing occurrence's rung and orientation.
    Return,
    /// A callback parameter's own parameter, related from the enclosing
    /// signature — the `Argument` rung, the enclosing orientation: the two
    /// parameter positions' flips cancel.
    CallbackParam,
}

fn inference_occurrence_for_position(
    ambient: InferenceOccurrence,
    position: InferPosition,
) -> InferenceOccurrence {
    match position {
        // Structural object/array/tuple/index descent preserves the complete
        // occurrence selected by its enclosing relation position.
        InferPosition::Covariant => ambient,
        // Entering a function parameter flips orientation and starts the
        // ordinary argument-priority rung.
        InferPosition::ContravariantParam | InferPosition::BivariantParam => InferenceOccurrence {
            priority: InferenceCandidatePriority::Argument,
            variance: match ambient.variance {
                VariancePhase::Covariant => VariancePhase::Contravariant,
                VariancePhase::Contravariant => VariancePhase::Covariant,
                VariancePhase::Invariant => VariancePhase::Invariant,
            },
            bivariant: ambient.bivariant || position == InferPosition::BivariantParam,
        },
        // A return keeps the enclosing occurrence whole, its rung included
        // (`inferFromSignature` applies the returns with no priority of
        // their own): `sib(() => "q", "x")` over `sib<T extends string>(f:
        // () => T, o: T)` infers `"q" | "x"`, never the callback's return
        // alone, and a receiver's function member infers beside the
        // arguments the same way.
        InferPosition::Return => ambient,
        InferPosition::CallbackParam => InferenceOccurrence {
            priority: InferenceCandidatePriority::Argument,
            variance: ambient.variance,
            bivariant: ambient.bivariant,
        },
    }
}

/// How a signature relation relates its parameters and return — the
/// variance half of the checker's `compareSignaturesRelated` check mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SignatureCheckMode {
    /// Parameters strictly contravariant under `strictFunctionTypes`,
    /// bivariant otherwise.
    Ordinary,
    /// A target declared as a method: parameters bivariant whatever
    /// `strictFunctionTypes` says (`strictVariance` excludes methods).
    Method,
    /// A callback parameter's signature, related from its enclosing
    /// signature with the target's callback as the source: parameters
    /// strictly contravariant and never read as callbacks again; the return
    /// related in either direction when `bivariant_return` (the checker's
    /// `BivariantCallback`, under an enclosing relation without
    /// `strictVariance`), covariantly otherwise (`StrictCallback`).
    Callback { bivariant_return: bool },
}

/// What the members of a source infer to a union target's one naked type
/// variable (`inferToMultipleTypes`). `closely` pairs each source member a
/// fixed target member closely matches — two references to one declaration
/// (`isTypeCloselyMatchedBy`) — with that member: each pair infers and
/// relates on its own, and neither side takes part in the rest.
enum NakedUnionInference {
    /// The unmatched members, related to the variable (the inference and
    /// the relation of those members at once).
    Relate {
        closely: Vec<(SemanticNodeId, SemanticNodeId)>,
        inferred: SemanticNodeId,
        parameter: SemanticNodeId,
    },
    /// Every member matched a fixed target member: the whole source is a
    /// lower-priority inference to the variable.
    Matched {
        closely: Vec<(SemanticNodeId, SemanticNodeId)>,
        source: SemanticNodeId,
        parameter: SemanticNodeId,
    },
}

enum FixedMemberInference {
    Matched,
    Unmatched,
    Circular,
}

/// The `infer` declarations a pattern holds, as the relation infers them.
#[derive(Debug)]
pub(crate) enum InferInventory {
    /// Each declaration, in discovery order, reached through structure the
    /// relation infers through: object members and their signatures and
    /// index signatures, signature parameters, returns and predicates,
    /// array and tuple elements, union and intersection members, a
    /// reference's type arguments, a template literal's holes.
    Sites(Vec<SemanticNodeId>),
    /// A declaration sits below structure the relation does not infer
    /// through (an operator such as `keyof`, a mapped type other than a root
    /// reverse mapping, a nested conditional that declares its own):
    /// an explicit capability gap.
    Unsupported,
}

/// Mapped modifiers whose inverse metadata effect is applied while the
/// source shape is reconstructed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReverseMappedModifiers {
    pub(crate) optionality: OptionalityMod,
    pub(crate) readonly: ReadonlyMod,
}

/// Exact descriptor for a reverse-homomorphic mapped target.
#[derive(Debug, Clone)]
pub(crate) struct ReverseHomomorphicSpec {
    pub(crate) mapped_node: SemanticNodeId,
    pub(crate) base_infer: SemanticNodeId,
    pub(crate) mapper_parameter: SemanticNodeId,
    pub(crate) template: SemanticNodeId,
    pub(crate) modifiers: ReverseMappedModifiers,
}

enum ReverseSourceShape {
    Object,
    Array { readonly: bool },
    Tuple { readonly: bool },
}

/// Whether `primitive` is one a literal type belongs to.
fn holds_literals(primitive: PrimitiveKind) -> bool {
    matches!(
        primitive,
        PrimitiveKind::String
            | PrimitiveKind::Number
            | PrimitiveKind::BigInt
            | PrimitiveKind::Boolean
    )
}

fn reverse_optional(observed: bool, modifier: OptionalityMod) -> Option<bool> {
    match modifier {
        OptionalityMod::Add => Some(false),
        OptionalityMod::Keep => Some(observed),
        OptionalityMod::Remove => (!observed).then_some(false),
    }
}

fn reverse_readonly(observed: bool, modifier: ReadonlyMod) -> Option<bool> {
    match modifier {
        ReadonlyMod::Add => Some(false),
        ReadonlyMod::Keep => Some(observed),
        ReadonlyMod::Remove => Some(observed),
    }
}

/// One side of a signature relation's result: the return, and the type
/// predicate that replaces it when the target narrows.
#[derive(Debug, Clone, Copy)]
pub(super) struct FunctionResult {
    pub(super) return_type: SemanticNodeId,
    pub(super) predicate: Option<crate::semantic_query::SignaturePredicate>,
}

/// One inferable parameter discovered in a pattern.
#[derive(Debug, Clone)]
pub(super) struct InferParamSite {
    /// The `Infer` node (content-free parameter identity).
    node: SemanticNodeId,
    /// The parameter display name.
    name: Arc<str>,
    /// The highest rung this site's position admits.
    priority: InferenceCandidatePriority,
}

/// The detected pattern payload: the one frozen session setup shared by key
/// construction and session opening.
#[derive(Debug, Clone)]
pub(crate) struct InferPatternInfo {
    setup: InferenceSessionSetup,
}

impl InferPatternInfo {
    fn new(
        graph: &crate::semantic_query_memo::SemanticGraphStore,
        sites: Vec<InferParamSite>,
    ) -> Self {
        let candidate_priority = sites
            .iter()
            .map(|site| site.priority)
            .max_by_key(|priority| crate::semantic_query::inference_candidate_precedence(*priority))
            .unwrap_or(InferenceCandidatePriority::Argument);
        let infos = Arc::from(
            sites
                .into_iter()
                .map(|site| InferenceInfoSetup::new(site.node, site.name))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        );
        Self {
            setup: InferenceSessionSetup::new(
                graph,
                infos,
                VariancePhase::Covariant,
                InferencePassKind::Ordinary,
                candidate_priority,
                NoInferMask::empty(),
                ConstParamPolicy::NonConst,
                ContextualInferenceMode::None,
            ),
        }
    }
}

/// The relation-payload bindings a binding-producing judgement fixed at
/// session close.
#[derive(Debug, Clone)]
pub(crate) struct RelationInferBindings {
    pub(crate) bindings: Arc<[InferBinding]>,
}

/// The outcome of closing the machinery ROOT frame of a relation.
enum RootClose {
    /// A decided binary judgement — publish the payload.
    Decided(RelationPayload),
    /// A decided judgement whose mixed component consumed UNPROVEN
    /// flow-member values — PUBLIC payload, never admitted (the
    /// flow-poisoned twin of the budget arm's ReturnOnly-but-public).
    DecidedReturnOnly(RelationPayload),
    /// Budget exhaustion — PUBLIC payload, never admitted (three-layer
    /// non-admission).
    BudgetExceeded(RelationPayload),
    /// No public value-domain form (Unknown / poisoned SCC) — `Miss`.
    Undecided,
}

#[derive(Clone)]
struct ProjectedRelationMember {
    key: crate::semantic_query::PropertyKey,
    presence: crate::semantic_query::PositiveKeyPresence,
    value: crate::semantic_query::ProjectionEvidence<SemanticNodeId>,
}

#[derive(Clone)]
struct ProjectedRelationIndex {
    key_type: SemanticNodeId,
    value: crate::semantic_query::ProjectionEvidence<SemanticNodeId>,
}

#[derive(Clone)]
struct ProjectedRelationBranch {
    members: Vec<ProjectedRelationMember>,
    indices: Vec<ProjectedRelationIndex>,
    call_signatures: Vec<SemanticNodeId>,
    construct_signatures: Vec<SemanticNodeId>,
    open: bool,
}

pub(super) type DischargedMember = (
    RelateMemoKey,
    InferenceOccurrence,
    PendingVerdict,
    bool,
    bool,
    Option<super::dispatch_txn::SessionId>,
    Option<InlineMemberFlight>,
);

/// A relation-domain view over a drained tagged pending member: the SCC
/// close's verdict algebra operates on this shape; the tagged
/// `PendingObligation` storage lives in the generic ledger.
pub struct DrainedRelationMember {
    pub(super) key: RelateMemoKey,
    pub(super) occurrence: InferenceOccurrence,
    pub(super) verdict: PendingVerdict,
    pub(super) session_delta: bool,
    pub(super) opened_session: Option<super::dispatch_txn::SessionId>,
    pub(super) inline_flight: Option<InlineMemberFlight>,
    /// What the member's computation used of the recursion bounds.
    pub(super) recursion: super::dispatch_txn::ClosedRelationRecursion,
}

/// A flow-return-domain view over a drained tagged pending member. The
/// outcome is final at pop (a same-slot recursive backedge is a
/// coinductive hold decided by the seed check); the close fails the whole
/// tagged component on a `NoValue` outcome, and admits an evaluated member
/// ONLY through its own finalizer proof.
pub struct DrainedFlowReturnMember {
    pub key: crate::semantic_query::FlowReturnKey,
    pub outcome: super::dispatch_txn::FlowReturnPendingOutcome,
    /// The refusal recorded when this member's own demand could not be
    /// planned — the batch reports it so the root classifies by the
    /// cause that actually refused, not by its own clean preparation.
    pub plan_refusal: Option<super::dispatch_txn::flow_obligation_state::FlowPlanRefusal>,
    pub inline_flight: Option<crate::semantic_query_memo::InlineMemberFlight>,
    /// The coinductive hold targets the member's evaluation met — the SCC
    /// close discharges an empty-cycle member on its targets' admitted
    /// returns.
    pub holds: Vec<super::flow_return_callee::HeldCallee>,
    /// The member's own file roots (unioned into the published component's
    /// self-roots).
    pub self_roots: Vec<crate::semantic_query_memo::ObservedGraphSelfRoot>,
    /// The materialised point set the member's compute ACTUALLY produced
    /// (§3.4) — carried to the fenced member publish.
    pub materialized: crate::semantic_query::demand::MaterializedSet,
    /// Whether the member's own contributors were all FRESH literals —
    /// the post-convergence literal-widening input.
    pub fresh_seed: bool,
    /// The member's own installed demand carrier (handle + plan +
    /// provenance), when its demand was prepared. The member finalizes
    /// against EXACTLY this demand at the close.
    pub flow_demand: Option<super::dispatch_txn::flow_obligation_state::FlowDemandCarrier>,
    /// The member's typed discharge report, produced once by its
    /// evaluation and applied centrally at the close.
    pub discharge: Option<super::dispatch_txn::flow_obligation_state::FlowDischargeReport>,
    /// The member's OWN evaluation provenance, carried through the
    /// deferral: finalization triangulates it against the carrier (a
    /// same-store, same-generation FOREIGN demand's evidence is refused)
    /// rather than reconstructing it from the carrier — that comparison
    /// would be tautological.
    pub provenance: super::dispatch_txn::flow_obligation_state::FlowEvaluationProvenance,
}

type DrainedCallResult = (
    crate::semantic_query::ResolveCallKey,
    ResolveCallPendingState,
    crate::semantic_query::ResolvedCallResult,
);

/// The mixed component's discharge result: the prefix entries' outcomes,
/// the call members' results, and the runtime-observed convergence of the
/// joint fixed point (the flow-side passes the discharge actually ran).
type MixedDischargeResult = Result<
    (
        Vec<FlowReturnPendingOutcome>,
        Vec<DrainedCallResult>,
        super::dispatch_txn::flow_obligation_state::ObservedFlowConvergence,
    ),
    crate::semantic_query::ResolveCallFailure,
>;

/// The checker's relation recursion limit: the 101st nested structured
/// relation of one `checkTypeRelatedTo` call (the tuple wrapper of a
/// `[S] extends [T]` probe is one level). It also bounds this engine's
/// native recursion: a chain never opens more relation frames.
///
/// Past it the checker answers the pair `Maybe`, which holds, reports
/// nothing, and relates the rest of the relation as usual (TypeScript
/// 7.1.0-beta: `[{ v: … 1 … }] extends [{ v: … number … }] ? 1 : 2` is `1`
/// over 100 nested literals); see [`Self::relation_depth_maybe`]. The
/// answer depends on where the chain began, so it is never admitted.
pub(super) const CHECKER_RELATION_DEPTH_LIMIT: u16 = 100;

/// The checker's `isDeeplyNestedType` depth: a type is deeply nested once
/// this many instantiations of its recursion identity are on its stack.
const CHECKER_DEEPLY_NESTED_DEPTH: usize = 3;

/// The required methods of TypeScript's lib `interface Function`
/// (`lib.es5.d.ts`: `apply(this: Function, thisArg: any, argArray?: any)`,
/// `call(…)`, `bind(…)`): a source with no call or construct signature is a
/// `Function` only if it declares all three, each callable.
const FUNCTION_REQUIRED_METHODS: [&str; 3] = ["apply", "call", "bind"];

/// The required properties the same `lib.es5.d.ts` `interface Function`
/// declares beside those methods (`prototype: any`, `readonly length:
/// number`, `arguments: any`, `caller: Function`); `toString` is every
/// object's. A signature-less source lacking one is no `Function`.
const FUNCTION_REQUIRED_PROPERTIES: [&str; 4] = ["prototype", "length", "arguments", "caller"];

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    /// How many relations this thread reduced structurally; test-only.
    static RELATION_REDUCTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static RELATION_UNION_ARM_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The most obligation frames this thread held open at once; test-only.
    static MOST_OPEN_FRAMES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The stops relation roots on frames made inside their dispatch on
    /// this thread; test-only.
    static RELATION_SUSPENSIONS: std::cell::RefCell<Vec<RelationSuspensionForTests>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// What a relation root on a frame held when its dispatch stopped inside a
/// sub-relation. Test-only.
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Clone)]
pub struct RelationSuspensionForTests {
    /// The read the dispatch stopped on.
    pub need: SemanticQueryKey,
    /// The target property each object comparison it stands inside is at,
    /// outermost first.
    pub member_positions: Vec<usize>,
    /// The obligation frames open on the transaction, bottom first.
    pub frames: Vec<RelationFrameForTests>,
    /// The pending ledger's length.
    pub pending: usize,
}

/// Take the stops relation roots on frames made inside their dispatch on
/// this thread. Test-only.
#[cfg(any(test, feature = "test-support"))]
pub fn take_relation_suspensions_for_tests() -> Vec<RelationSuspensionForTests> {
    RELATION_SUSPENSIONS.with(|observed| std::mem::take(&mut *observed.borrow_mut()))
}

/// One open obligation frame as a stopped relation left it. Test-only.
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationFrameForTests {
    /// The frames below it its subtree assumed hold (back-edges).
    pub assumption_targets: Vec<usize>,
    /// The lowest frame an open assumption in its subtree targets.
    pub min_open_target: Option<usize>,
    /// The pending ledger's length when it was pushed.
    pub pending_watermark: usize,
}

/// The relation-root outcome of [`ProjectSemanticDispatch::relation_discharge_and_route`].
pub struct RelationDischargeOutcome {
    /// The machinery relation root's family payload (its build output).
    pub self_publish: Option<RelationPayload>,
    /// The caller-return step of an inline relation SCC root (or of a
    /// session-delta root, which never publishes).
    pub(crate) self_step: Option<RelationStep>,
    /// One or more DRAINED flow members finalized UNPROVEN, so the whole
    /// member batch was refused (the torn-component rule). The mixed
    /// equation already consumed those members' evaluated values, so the
    /// root's own outcome is NON-ADMISSIBLE too: every consumer treats
    /// `self_publish` / `self_step` as ReturnOnly — the verdict still
    /// flows to the caller, and nothing warms around an unproven
    /// flow-derived value.
    pub flow_batch_unproven: bool,
    /// The union of the partiality classes the refused members' recorded
    /// causes belong to — empty when the batch is proven, or when the
    /// refusal carried no cause. The root unions this into its own
    /// class: its consumers must see a member's budget edge or torn view
    /// as the faulting class it is, not as the contained unverified
    /// class the root's own clean preparation would report.
    pub flow_batch_partial_reasons: crate::semantic_query::PartialReasonSet,
}

impl<'a, C: crate::resolver_core::ResolverCapabilities> ProjectSemanticDispatch<'a, C> {
    // ──────────────────────────────────────────────────────────────────
    // The sole relation authority
    // ──────────────────────────────────────────────────────────────────

    construction_ordinal_seam! {
        /// Ergonomic pair constructor (design Decision 5 — a pure-delegation
        /// helper, owning ZERO memoization / cycle / assumption / admission
        /// logic): constructs the full default assignability key for
        /// `(source, target)` and delegates to [`Self::execute_relate`].
        ///
        /// A pair question is pure assignability (`isTypeAssignableTo`): it
        /// never deposits into an inference session open around it. A type
        /// parameter an enclosing session infers is rigid here; a relation
        /// whose own key carries an inference context still opens its own
        /// session. Candidate collection enters through the inference owner.
        fn execute_relate_pair(
            &self,
            source: SemanticNodeId,
            target: SemanticNodeId,
        ) -> RelationStep {
            // The pair computation a non-blocking consumer advances, driven
            // in place.
            self.drive_relation_in_place(super::helper_continuation::RelationRead::assignable(
                source, target,
            ))
        }
    }

    construction_ordinal_seam! {
        /// [`Self::execute_relate_pair`] for a NON-default relation kind — the
        /// same pure-delegation helper, keyed on the asked relation.
        fn execute_relate_pair_kind(
            &self,
            source: SemanticNodeId,
            target: SemanticNodeId,
            relation: RelationKind,
        ) -> RelationStep {
            self.drive_relation_in_place(super::helper_continuation::RelationRead::pair(
                source, target, relation,
            ))
        }
    }

    /// [`Self::execute_relate`] behind a binding barrier: no session open
    /// before it accepts a deposit.
    pub(super) fn execute_relate_without_binding(&self, key: RelateMemoKey) -> RelationStep {
        self.dispatch_txn.borrow_mut().begin_binding_disabled();
        let step = self.execute_relate(key);
        self.dispatch_txn.borrow_mut().end_binding_disabled();
        step
    }

    /// Ask the shared authority whether `a` and `b` can have a common
    /// inhabitant ([`RelationKind::Comparable`]).
    ///
    /// The three verdicts are exactly the relation's three, and a consumer
    /// must treat [`ComparabilityVerdict::Undecided`] as "no fact" — never
    /// as either answer — and must never re-derive the judgement locally.
    /// A `Disjoint` verdict carries the proof AND the checker's intersection
    /// collapse class for the pair; the consumer reads
    /// [`DisjointnessProof::checker_reduces_intersection_to_never`] instead
    /// of deciding collapse itself.
    pub fn nodes_comparable(&self, a: SemanticNodeId, b: SemanticNodeId) -> ComparabilityVerdict {
        self.nodes_comparable_settled(a, b, &|node| {
            self.unwrap_identity_carrier_for_relation(node)
        })
    }

    /// [`Self::nodes_comparable`], the collapse class of a disjoint pair
    /// reading each identity carrier through `settle` ([`CarrierSettle`]).
    pub(super) fn nodes_comparable_settled(
        &self,
        a: SemanticNodeId,
        b: SemanticNodeId,
        settle: CarrierSettle<'_>,
    ) -> ComparabilityVerdict {
        match self.execute_relate_pair_kind(a, b, RelationKind::Comparable) {
            RelationStep::Assignable { .. } => ComparabilityVerdict::Overlaps,
            RelationStep::NotAssignable => ComparabilityVerdict::Disjoint(DisjointnessProof::new(
                self.checker_intersection_collapse(a, b, settle),
            )),
            RelationStep::Unknown | RelationStep::BudgetExceeded(_) | RelationStep::Assumed(_) => {
                ComparabilityVerdict::Undecided
            }
        }
    }

    /// Classify how the checker reduces an intersection of a PROVED-disjoint
    /// pair — minted only for a pair the `Comparable` reduction already
    /// answered negative, as the payload of that proof.
    ///
    /// This is not a second disjointness oracle: it never decides WHETHER
    /// the pair is disjoint (that verdict arrived), only WHICH disjointness
    /// shapes the checker's intersection reducer collapses. It reads the
    /// pair's top-level node shapes through the same tag oracle, nominal
    /// identities, and one-level member surfaces the reduction used, so it
    /// stays warm-safe — the class is a pure function of the pair, not of
    /// the descent that proved it.
    ///
    /// The checker's criteria (`tsc` `getNarrowedType` /
    /// `isTypeDisjointTo`): disjoint primitive/literal tags and distinct
    /// `unique symbol` identities are unit-discriminant conflicts, as is a
    /// shared member that is not optional on both sides and whose types
    /// make a discriminant with an empty intersection
    /// ([`Self::discriminant_members_conflict`]). A conflict reachable only
    /// through member values that are not literal types — at ANY depth — is
    /// a real disjointness proof whose intersection the checker KEEPS.
    /// Unions distribute the decision: every alternative pair must satisfy
    /// a collapse criterion, else the intersection is kept.
    ///
    /// Runs OUTSIDE the relation budget, including for warm `Comparable`
    /// hits: the class is a pure function of the pair's top-level shapes —
    /// structurally bounded (at most two widen retries, flat union arms,
    /// unit conflicts bottom out) with family-memoized inner reads — and it
    /// runs only for a pair the reduction ALREADY answered negative, so it
    /// cannot widen the work any unanswered pair performs. Every identity
    /// carrier it looks through is read through `settle`.
    fn checker_intersection_collapse(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        settle: CarrierSettle<'_>,
    ) -> IntersectionCollapse {
        let source = match settle(source) {
            IdentityCarrierUnwrap::Concrete(id) => id,
            IdentityCarrierUnwrap::Unresolvable => return IntersectionCollapse::Kept,
        };
        let target = match settle(target) {
            IdentityCarrierUnwrap::Concrete(id) => id,
            IdentityCarrierUnwrap::Unresolvable => return IntersectionCollapse::Kept,
        };
        if let Some(leaf) =
            self.relation_nominal_leaf(source, target, RelationKind::Comparable, &[])
        {
            // The nominal leaf DECIDED the pair negative exactly when the
            // two declaring identities are distinct — a unit-discriminant
            // conflict between the only nominal unit types TypeScript has.
            if let NominalLeaf::Decided(RelationResult::NotAssignable) = leaf {
                return IntersectionCollapse::ReducesToNever;
            }
            // A widened retry re-asks the pair on the ordinary lattice.
            if let NominalLeaf::Retry(widened_source, widened_target) = leaf {
                return self.checker_intersection_collapse(widened_source, widened_target, settle);
            }
            return IntersectionCollapse::Kept;
        }
        let (Some(source_data), Some(target_data)) = (
            self.graph().node_data(source),
            self.graph().node_data(target),
        ) else {
            return IntersectionCollapse::Kept;
        };
        if let SemanticNodeData::Union(members) = &*source_data {
            let members = members.members_arc();
            return self.union_collapse_class(members.iter().copied(), target, settle);
        }
        if let SemanticNodeData::Union(members) = &*target_data {
            let members = members.members_arc();
            return self.union_collapse_class(members.iter().copied(), source, settle);
        }
        if super::canonical_algebra::tag_level_disjoint(self.graph().store(), source, target)
            || super::canonical_algebra::scalar_domain_provably_empty(
                self.graph().store(),
                &[source, target],
            )
        {
            // Disjoint tags at the TOP level of the two operands: an empty
            // primitive/literal intersection, which the checker's
            // intersection reducer collapses to `never` — as it does two
            // distinct unit types (an enum member's literal and a plain
            // literal of its value).
            return IntersectionCollapse::ReducesToNever;
        }
        // Two structural surfaces: the checker collapses only on a shared
        // member that makes an empty discriminant. Any other member conflict
        // — nested descent, non-literal values — leaves `A & B` standing.
        let (ComparableSurface::Object(source_view), ComparableSurface::Object(target_view)) = (
            self.comparable_surface(source),
            self.comparable_surface(target),
        ) else {
            return IntersectionCollapse::Kept;
        };
        for source_member in source_view.positive_members() {
            let Some(member_key) = source_member.key.cloned_known() else {
                continue;
            };
            let crate::semantic_query::SurfaceKeyProjection::Exact(target_member) =
                target_view.project_known_key(&member_key)
            else {
                continue;
            };
            // The intersection's member is optional only when both are, and
            // an optional member never reduces the intersection.
            if source_member.optional && target_member.optional {
                continue;
            }
            if self.discriminant_members_conflict(
                (source_member.value, source_member.optional),
                (target_member.value, target_member.optional),
                settle,
            ) {
                return IntersectionCollapse::ReducesToNever;
            }
        }
        IntersectionCollapse::Kept
    }

    /// Every alternative must satisfy a collapse criterion for the union's
    /// intersection to reduce; one kept alternative leaves the intersection
    /// standing, exactly as the checker composes per-arm narrowing.
    fn union_collapse_class(
        &self,
        arms: impl Iterator<Item = SemanticNodeId>,
        other: SemanticNodeId,
        settle: CarrierSettle<'_>,
    ) -> IntersectionCollapse {
        let mut arms = arms.peekable();
        if arms.peek().is_none() {
            return IntersectionCollapse::Kept;
        }
        for arm in arms {
            if matches!(
                self.checker_intersection_collapse(arm, other, settle),
                IntersectionCollapse::Kept
            ) {
                return IntersectionCollapse::Kept;
            }
        }
        IntersectionCollapse::ReducesToNever
    }

    /// Whether a shared member of two surfaces is an EMPTY DISCRIMINANT —
    /// the checker's `isDiscriminantWithNeverType`: at least one side's
    /// type is a literal type (a unit type — a literal, a `unique symbol`,
    /// `null`, `undefined` — `boolean`, or a union of those) and the two
    /// types share no value, every pair of their arms being disjoint. An
    /// optional side contributes its type plus `undefined` under
    /// `strictNullChecks`. Measured on the pinned checker: `{ v: number }
    /// & { v: "b" }`, `{ v: "a" | undefined } & { v: "b" }`, `{ v?: "a" }
    /// & { v: "b" }` and `{ v: boolean } & { v: 1 }` are `never`, while
    /// `{ v: string } & { v: number }` (no literal side) and `{ v: "a" |
    /// "b" } & { v: "b" | "d" }` (a shared `"b"`) are kept. Bounded to one
    /// hop: an arm pair is decided by the tag / nominal arms, and an object
    /// arm is never disjoint from a literal (the pair is kept).
    fn discriminant_members_conflict(
        &self,
        (left, left_optional): (SemanticNodeId, bool),
        (right, right_optional): (SemanticNodeId, bool),
        settle: CarrierSettle<'_>,
    ) -> bool {
        // A member value is the type the relation read for it: an indexed
        // access or a reference that reads a literal IS that literal
        // (`v: Boxed['k']` over `k: 'a'` is the unit `'a'`).
        let read = |node: SemanticNodeId| match settle(node) {
            IdentityCarrierUnwrap::Concrete(read) => read,
            IdentityCarrierUnwrap::Unresolvable => node,
        };
        let strict_null_checks = self
            .dispatch_txn
            .borrow()
            .relation
            .strict
            .unwrap_or(StrictFamilyConfig::TS_STRICT)
            .strict_null_checks;
        let arms_of = |node: SemanticNodeId, optional: bool| {
            let node = read(node);
            let mut arms: Vec<SemanticNodeId> = match self.graph().node_data(node).as_deref() {
                Some(SemanticNodeData::Union(members)) => {
                    members.members_arc().iter().map(|arm| read(*arm)).collect()
                }
                _ => vec![node],
            };
            if optional && strict_null_checks {
                arms.push(
                    self.graph()
                        .intern_node(SemanticNodeData::Primitive(PrimitiveKind::Undefined)),
                );
            }
            arms
        };
        let (left, right) = (arms_of(left, left_optional), arms_of(right, right_optional));
        let unit = |node: &SemanticNodeId| {
            matches!(
                self.graph().node_data(*node).as_deref(),
                Some(
                    SemanticNodeData::Literal(_)
                        | SemanticNodeData::TypeOfNominal(_)
                        | SemanticNodeData::Primitive(
                            PrimitiveKind::Null | PrimitiveKind::Undefined | PrimitiveKind::Boolean
                        )
                )
            )
        };
        if !left.iter().all(unit) && !right.iter().all(unit) {
            return false;
        }
        left.iter().all(|a| {
            right.iter().all(|b| {
                matches!(
                    self.checker_intersection_collapse(*a, *b, settle),
                    IntersectionCollapse::ReducesToNever
                )
            })
        })
    }

    /// Test-support adapter mapping the authority's step onto the
    /// reducer's tri-state lattice so legacy verdict assertions keep
    /// their shape. `Assumed` / `BudgetExceeded` collapse onto `Unknown`
    /// (both are non-decided from a consumer's perspective).
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn execute_relate_pair_as_result_for_tests(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> RelationResult {
        match self.execute_relate_pair(source, target) {
            RelationStep::Assignable { bindings } => RelationResult::Assignable { bindings },
            RelationStep::NotAssignable => RelationResult::NotAssignable,
            RelationStep::Unknown | RelationStep::BudgetExceeded(_) | RelationStep::Assumed(_) => {
                RelationResult::Unknown
            }
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn redischarge_execute_visits_for_tests(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> usize {
        let before = redischarge_execute_visits_for_tests();
        let _ = self.relation_redischarge(
            &self.relate_key_for(source, target),
            InferenceOccurrence::ARGUMENT_COVARIANT,
            &ProvisionalSubstitution::default(),
        );
        redischarge_execute_visits_for_tests() - before
    }

    /// Exercise a one-member cyclic binding judgement through the real
    /// frame-close/fixation/re-discharge path. `negative` changes only a
    /// fixed tuple obligation, so both polarities still collect and fix
    /// the same direct-infer candidate before SCC close.
    #[cfg(any(test, feature = "test-support"))]
    pub fn binding_scc_discharge_for_tests(
        &self,
        negative: bool,
    ) -> (RelationOutcome, Arc<[InferBinding]>, usize) {
        let (_connected_guard, _) = self.enter_connected_demand(false);
        let graph = self.graph();
        let string = graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::String));
        let number = graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::Number));
        let infer = graph.intern_node(SemanticNodeData::Infer {
            name: verter_type_expr::OwnedStr::from("CyclicBinding"),
            binder: graph.alloc_infer_binder_id(),
            constraint: None,
        });
        let tuple = |first, second| {
            graph.intern_node(SemanticNodeData::Tuple {
                elements: crate::semantic_query::PayloadArray::from(
                    vec![
                        crate::semantic_query::TupleElement {
                            label: None,
                            value: first,
                            optional: false,
                            rest: false,
                        },
                        crate::semantic_query::TupleElement {
                            label: None,
                            value: second,
                            optional: false,
                            rest: false,
                        },
                    ]
                    .into_boxed_slice(),
                ),
                readonly: true,
            })
        };
        let source = tuple(string, if negative { string } else { number });
        let target = tuple(infer, number);
        let key = self.relation_key_with_inference(self.relate_key_for(source, target));
        let occurrence = InferenceOccurrence::ARGUMENT_COVARIANT;
        let idx = self.relation_frame_open(&key, occurrence);
        {
            // A self edge is enough to select the cyclic discharge branch;
            // the reducer below remains the real positive/negative binding
            // judgement.
            let mut txn = self.dispatch_txn.borrow_mut();
            txn.obligations.record_assumption(idx);
        }
        let mut bindings = Vec::new();
        let verdict = self.reduce_relation(&key, &mut bindings);
        let before = redischarge_execute_visits_for_tests();
        let payload = match self.relation_frame_close_root(idx, verdict, bindings) {
            RootClose::Decided(payload) => payload,
            other => panic!(
                "cyclic binding fixture must decide, got {}",
                match other {
                    RootClose::BudgetExceeded(_) => "BudgetExceeded",
                    RootClose::Undecided => "Undecided",
                    RootClose::DecidedReturnOnly(_) => "DecidedReturnOnly",
                    RootClose::Decided(_) => unreachable!(),
                }
            ),
        };
        (
            payload.outcome,
            Arc::from(&payload.bindings[..]),
            redischarge_execute_visits_for_tests() - before,
        )
    }

    /// Exercise a mixed SCC whose root fixes one binding while a nested
    /// non-binding member closes negative against an assumption edge.
    #[cfg(any(test, feature = "test-support"))]
    pub fn mixed_binding_scc_discharge_for_tests(
        &self,
    ) -> (RelationOutcome, Arc<[InferBinding]>, usize) {
        let (_connected_guard, _) = self.enter_connected_demand(false);
        let graph = self.graph();
        let string = graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::String));
        let number = graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::Number));
        let infer = graph.intern_node(SemanticNodeData::Infer {
            name: verter_type_expr::OwnedStr::from("MixedCyclicBinding"),
            binder: graph.alloc_infer_binder_id(),
            constraint: None,
        });
        let root_key = self.relation_key_with_inference(self.relate_key_for(string, infer));
        let member_key = self.relate_key_for(string, number);
        let occurrence = InferenceOccurrence::ARGUMENT_COVARIANT;
        let root_idx = self.relation_frame_open(&root_key, occurrence);
        let member_idx = self.relation_frame_open(&member_key, occurrence);
        {
            let mut txn = self.dispatch_txn.borrow_mut();
            txn.obligations.record_assumption(root_idx);
        }
        let mut member_bindings = Vec::new();
        let member_verdict = self.reduce_relation(&member_key, &mut member_bindings);
        let member_step = self.relation_frame_close(member_idx, member_verdict, member_bindings);
        assert!(matches!(member_step, RelationStep::NotAssignable));

        let mut root_bindings = Vec::new();
        let root_verdict = self.reduce_relation(&root_key, &mut root_bindings);
        let before = redischarge_execute_visits_for_tests();
        let payload = match self.relation_frame_close_root(root_idx, root_verdict, root_bindings) {
            RootClose::Decided(payload) => payload,
            other => panic!(
                "mixed cyclic binding fixture must decide, got {}",
                match other {
                    RootClose::BudgetExceeded(_) => "BudgetExceeded",
                    RootClose::Undecided => "Undecided",
                    RootClose::DecidedReturnOnly(_) => "DecidedReturnOnly",
                    RootClose::Decided(_) => unreachable!(),
                }
            ),
        };
        let result = (
            payload.outcome,
            Arc::from(&payload.bindings[..]),
            redischarge_execute_visits_for_tests() - before,
        );
        self.relation_abort_completed_members();
        result
    }

    /// Re-discharge a binding SCC consumer whose structural child edge is
    /// already fixed in the SCC substitution table. The returned tuple
    /// exposes the consumed binding snapshot and the real stability gate.
    #[cfg(any(test, feature = "test-support"))]
    pub fn binding_scc_substitution_edge_for_tests(&self) -> (Arc<[InferBinding]>, bool) {
        let (_connected_guard, _) = self.enter_connected_demand(false);
        let graph = self.graph();
        let string = graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::String));
        let unknown = graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::Unknown));
        let infer = graph.intern_node(SemanticNodeData::Infer {
            name: verter_type_expr::OwnedStr::from("SubstitutionEdgeBinding"),
            binder: graph.alloc_infer_binder_id(),
            constraint: None,
        });
        let member = |value, readonly| crate::semantic_query::SurfaceMember {
            excess_origin: verter_type_expr::ExcessPropertyOrigin::NonLiteral,
            visibility: verter_type_expr::MemberVisibility::Public,
            key: crate::semantic_query::AuthoredPropertyKey::string("value"),
            value,
            optional: false,
            readonly,
            method_kind: None,
            has_implementation_body: false,
            declared_in_macro_type_arg: crate::semantic_query::MacroOwnBodyStamp::NEUTRAL,
            merge_role: crate::semantic_query::MergeRoleStamp::NEUTRAL,
            spans: Default::default(),
            declaration_origin: None,
        };
        let source = graph.intern_node(SemanticNodeData::Object(
            crate::semantic_query::surface_view! {
                members: Arc::from(vec![member(string, false)].into_boxed_slice()),
                call_signatures: Arc::from(Vec::<SemanticNodeId>::new().into_boxed_slice()),
                construct_signatures: Arc::from(Vec::<SemanticNodeId>::new().into_boxed_slice()),
                index_signatures: Arc::from(Vec::<crate::semantic_query::IndexSignature>::new().into_boxed_slice()),
                keyspace: None,
                has_index_signature: false,
            },
        ));
        let target = graph.intern_node(SemanticNodeData::Object(
            crate::semantic_query::surface_view! {
                members: Arc::from(vec![member(unknown, true)].into_boxed_slice()),
                call_signatures: Arc::from(Vec::<SemanticNodeId>::new().into_boxed_slice()),
                construct_signatures: Arc::from(Vec::<SemanticNodeId>::new().into_boxed_slice()),
                index_signatures: Arc::from(Vec::<crate::semantic_query::IndexSignature>::new().into_boxed_slice()),
                keyspace: None,
                has_index_signature: false,
            },
        ));
        let occurrence = InferenceOccurrence::ARGUMENT_COVARIANT;
        let binding = InferBinding {
            param: infer,
            name: verter_type_expr::OwnedStr::from("SubstitutionEdgeBinding"),
            bound: string,
        };
        let fixed = Arc::from(vec![binding].into_boxed_slice());
        let substitution = ProvisionalSubstitution::from_iter([(
            ObligationIdentity::Relate {
                key: self.relate_key_for(string, unknown),
                occurrence,
            },
            ProvisionalVerdict::Relate(RelationStep::Assignable {
                bindings: Arc::clone(&fixed),
            }),
        )]);
        let rerun = self.relation_redischarge(
            &self.relate_key_for(source, target),
            occurrence,
            &substitution,
        );
        let bindings = match &rerun {
            PendingVerdict::Assignable { bindings } => Arc::clone(bindings),
            other => panic!("substitution-edge redischarge must stay assignable, got {other:?}"),
        };
        let provisional = PendingVerdict::Assignable { bindings: fixed };
        let stable = redischarge_is_stable(&provisional, &rerun);
        (bindings, stable)
    }

    /// Exercise the production nested-frame registration path for a
    /// non-binding relation member.
    #[cfg(any(test, feature = "test-support"))]
    pub fn nested_nonbinding_frame_registers_inline_flight_for_tests(&self) -> bool {
        let graph = self.graph();
        let string = graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::String));
        let number = graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::Number));
        let occurrence = InferenceOccurrence::ARGUMENT_COVARIANT;
        let root_key = self.relate_key_for(string, string);
        let member_key = self.relate_key_for(string, number);
        let root_idx = self.relation_frame_open(&root_key, occurrence);
        let member_idx = self.relation_frame_open(&member_key, occurrence);
        let member_step =
            self.relation_frame_close(member_idx, RelationResult::NotAssignable, Vec::new());
        assert!(matches!(member_step, RelationStep::NotAssignable));
        let registered = self
            .dispatch_txn
            .borrow()
            .relation
            .completed_members
            .last()
            .is_some_and(|member| member.inline_flight.is_some());
        let root_close =
            self.relation_frame_close_root(root_idx, assignable(&Vec::new()), Vec::new());
        assert!(matches!(root_close, RootClose::Decided(_)));
        self.relation_abort_completed_members();
        registered
    }

    /// The full default relation identity for `(source, target)` under the
    /// REQUEST project's `R T L J` env ([`Self::relation_environment`]),
    /// the EMPTY canonical substitution, and the structural-transit
    /// reduction context. The project's effective type options reach the
    /// key twice, as two projections of one option set: the strictness
    /// family is folded into that project's `type_env_hash`, and the
    /// variance regime it selects into the policy.
    pub fn relate_key_for(&self, source: SemanticNodeId, target: SemanticNodeId) -> RelateMemoKey {
        self.relate_key_for_kind(source, target, RelationKind::Assignable)
    }

    /// [`Self::relate_key_for`] for a NON-default relation kind. The env,
    /// substitution, reduction context, and strict-family policy are the
    /// SAME projection — only the relation axis differs, so the identity /
    /// comparability judgements over a node pair occupy their own memo
    /// slots beside the assignability one instead of aliasing it.
    pub fn relate_key_for_kind(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        relation: RelationKind,
    ) -> RelateMemoKey {
        let relation_env = self.relation_environment();
        let context = RelationContext {
            resolve_env_hash: relation_env.env.resolve_env_hash,
            type_env_hash: relation_env.env.type_env_hash,
            lib_env_hash: relation_env.env.lib_env_hash,
            project_identity: relation_env.project_identity,
            substitution: crate::semantic_query::SubstitutionCanonicalHash::empty(),
            projection_reduction: ProjectionReductionContext::structural_transit(),
            semantic_context: crate::semantic_query::SemanticContextId::production(),
        };
        let mut key = RelateMemoKey::for_kind(source, target, relation, context);
        key.policy = RelationPolicy {
            variance: relation_env.strict.variance_policy(),
            ..RelationPolicy::default()
        };
        key
    }

    /// The relation environment a judgement opened at this point is
    /// decided under — the `R/T/L/J` env and the effective strict-family
    /// configuration of the project owning the file whose answer is being
    /// decided.
    ///
    /// Inside a flow-return frame that file is the frame's function's own
    /// file (the innermost [`Self::relation_env_scope`] entry), so an
    /// inferred return is decided under its own project's options whichever
    /// request demanded it. Outside every frame it is the request's
    /// canonical, resolved ONCE per dispatch from the published project
    /// tables (the same tables the env hashes were composed from); a
    /// dispatch running outside any request (a bare test dispatch, a direct
    /// non-audited caller) runs the workspace default — TypeScript's
    /// default options under the workspace-default env — never a project it
    /// was not asked for.
    pub(crate) fn relation_environment(&self) -> RelationEnvironment {
        if let Some(scoped) = self.relation_env_scope.borrow().last() {
            return *scoped;
        }
        *self.relation_env.get_or_init(|| {
            match crate::request_context::current_request_canonical() {
                Some(canonical) => self.relation_environment_for(&canonical),
                None => RelationEnvironment {
                    env: self.ctx.host_view_env_hashes(),
                    project_identity: self.ctx.host_view_project_identity().0,
                    strict: StrictFamilyConfig::TS_STRICT,
                },
            }
        })
    }

    /// The relation environment of the project owning `canonical`: its
    /// published `R/T/L/J` env and its effective strict-family options.
    pub(super) fn relation_environment_for(&self, canonical: &str) -> RelationEnvironment {
        RelationEnvironment {
            env: self.ctx.host_view_env_hashes_for(canonical),
            project_identity: self.ctx.host_view_project_identity_for(canonical).0,
            strict: StrictFamilyConfig::from_options(
                &self.ctx.semantic_compiler_options_for(canonical),
            ),
        }
    }

    /// Decide every relation opened inside `scope` under the environment of
    /// the project owning `canonical` — the file whose answer the enclosed
    /// work decides.
    ///
    /// A relation root snapshots the strict-family configuration its
    /// reducer branches on, and a relation opened while an outer root is
    /// in flight reads that snapshot. The scope therefore also installs
    /// its own configuration as the snapshot for its length and restores
    /// the outer one after, so a judgement nested under an outer root is
    /// still decided under the options its key was built from.
    pub(super) fn with_relation_environment_of<T>(
        &self,
        canonical: &str,
        scope: impl FnOnce() -> T,
    ) -> T {
        let cached = self.relation_env_by_file.borrow().get(canonical).copied();
        let environment = cached.unwrap_or_else(|| {
            let environment = self.relation_environment_for(canonical);
            self.relation_env_by_file
                .borrow_mut()
                .insert(Arc::from(canonical), environment);
            environment
        });
        let _environment = super::RelationEnvironmentScope::push(
            &self.relation_env_scope,
            &self.dispatch_txn,
            environment,
        );
        scope()
    }

    /// The strict-family configuration in force for this dispatch — the
    /// request project's effective tsconfig options
    /// ([`Self::relation_environment`]), which the reducer snapshots at
    /// every relation root.
    pub(crate) fn relation_strict_config(&self) -> StrictFamilyConfig {
        self.relation_environment().strict
    }

    construction_ordinal_seam! {
        /// THE relation authority (design §2.1–§2.3). Every relation judgement
        /// enters here with a full §2.7 identity:
        ///
        /// 1. **Reentry intercept** — the identity is already in flight on
        ///    this transaction ⇒ record the scoped assumption edge and return
        ///    the `Assumed` sentinel (no recompute, no self-await, no warm
        ///    consult — the coinductive "assume it holds" step).
        /// 2. **Warm read** — a validated published payload (decided binary
        ///    outcomes only; `BudgetExceeded` / `Unknown` are never warm).
        /// 3. **Cold compute** — the machinery ROOT goes through the family
        ///    singleflight (`execute(Relate)` → `build_relate`); a nested
        ///    sub-relation computes INLINE on the transaction (its publish is
        ///    batched at its SCC's close and drained by the root).
        fn execute_relate(&self, key: RelateMemoKey) -> RelationStep {
            self.execute_relate_with_occurrence(key, InferenceOccurrence::ARGUMENT_COVARIANT)
        }
    }

    /// Execute one relation under a transient inference occurrence. The
    /// occurrence is deliberately excluded from the persistent memo key:
    /// it changes only session-local candidate deposits. It is included in
    /// reentry identity so opposite-orientation visits cannot intercept one
    /// another while a reverse-inference session is active.
    fn execute_relate_with_occurrence(
        &self,
        key: RelateMemoKey,
        occurrence: InferenceOccurrence,
    ) -> RelationStep {
        if self.relation_pair_is_session_independent(&key) {
            #[cfg(any(test, feature = "test-support"))]
            self.check_independent_relation_for_tests(&key, occurrence);
            return self
                .with_binding_disabled(|| self.execute_relate_with_occurrence(key, occurrence));
        }
        // Every nested relation stacks this frame, so everything it reads
        // before its cold compute lives in an outlined frame instead.
        let mut key = key;
        if let Some(step) = self.relation_answer_before_compute(&mut key, occurrence) {
            return step;
        }
        self.relation_cold_compute(key, occurrence)
    }

    /// Compare the two routes without changing the caller's transaction or
    /// admitting a shadow relation into the shared memo.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn check_independent_relation_for_tests(
        &self,
        key: &RelateMemoKey,
        occurrence: InferenceOccurrence,
    ) {
        use crate::engine_test_knobs::{in_relation_shadow, relation_shadow_running};
        if relation_shadow_running() {
            return;
        }
        let Some(log) = self
            .binding
            .observers
            .forcing
            .relation_independence_shadow
            .lock()
            .clone()
        else {
            return;
        };
        let sessions: Vec<_> = {
            let txn = self.dispatch_txn.borrow();
            txn.relation
                .visible_collecting_positions()
                .map(|position| txn.relation.sessions[position].collecting_copy_for_shadow())
                .collect()
        };
        crate::fact_tracing::tracing::without_fact_observers(|| {
            in_relation_shadow(true, || {
                let visible = Self::new(self.ctx);
                let _construction = visible.enter_construction_scope();
                let (_demand, trip) = visible.enter_connected_demand(false);
                assert!(trip.is_none());
                let checkpoints: Vec<_> = sessions
                    .into_iter()
                    .rev()
                    .map(|mut session| {
                        let mut txn = visible.dispatch_txn.borrow_mut();
                        let id = txn.push_collecting_session(session.setup_for_shadow());
                        session.id = id;
                        session.opened_at_depth = txn.relation.session(id).unwrap().opened_at_depth;
                        *txn.relation.session_mut(id).unwrap() = session;
                        let session = txn.relation.session(id).unwrap();
                        (id, session.checkpoint())
                    })
                    .collect();
                let collecting = visible.execute_relate_inline(key.clone(), occurrence);
                {
                    let mut txn = visible.dispatch_txn.borrow_mut();
                    for (id, checkpoint) in checkpoints {
                        let session = txn.relation.session_mut(id).unwrap();
                        let after = session.checkpoint();
                        let unchanged = format!("{checkpoint:?}") == format!("{after:?}");
                        session.rollback_to(&checkpoint);
                        assert!(unchanged, "an independent pair accepted a deposit: {key:?}");
                    }
                }
                let pure = Self::new(self.ctx);
                let _construction = pure.enter_construction_scope();
                let (_demand, trip) = pure.enter_connected_demand(false);
                assert!(trip.is_none());
                let ordinary = in_relation_shadow(false, || {
                    pure.with_binding_disabled(|| {
                        pure.execute_relate_inline(key.clone(), occurrence)
                    })
                });
                log.checks
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if format!("{collecting:?}") != format!("{ordinary:?}") {
                    let reason = self.independent_relation_difference_for_tests(key)
                    .unwrap_or_else(|| panic!("unclassified independent relation difference: {key:?}: collecting {collecting:?}, pure {ordinary:?}"));
                    log.differences.lock().push(reason);
                }
            })
        });
    }

    #[cfg(any(test, feature = "test-support"))]
    fn independent_relation_difference_for_tests(
        &self,
        key: &RelateMemoKey,
    ) -> Option<&'static str> {
        let graph = self.graph();
        let mut stack = vec![key.source, key.target];
        let mut seen = FxHashSet::default();
        let mut reason = None;
        while let Some(node) = stack.pop() {
            if !seen.insert(node) {
                continue;
            }
            let Some(data) = graph.node_data(node) else {
                continue;
            };
            match data.as_ref() {
                SemanticNodeData::IntrinsicApplication {
                    op: crate::semantic_query::CompilerIntrinsicTypeOp::NoInfer,
                    ..
                } => return Some("NoInfer target"),
                SemanticNodeData::IndexedAccess { .. } => {
                    reason = Some("rigid indexed-access constraint")
                }
                SemanticNodeData::Union(_) if !self.relation_strict_config().strict_null_checks => {
                    reason.get_or_insert("non-strict-null union erasure");
                }
                _ => {}
            }
            let _ = data.for_each_child(|child| stack.push(child));
        }
        reason
    }

    /// Step (3) of [`Self::execute_relate_with_occurrence`]: the cold
    /// compute of a relation no earlier step answered. Root versus inline is
    /// decided by the generic obligation transaction: any open frame — of
    /// any domain — makes this judgement inline.
    pub(super) fn relation_cold_compute(
        &self,
        key: RelateMemoKey,
        occurrence: InferenceOccurrence,
    ) -> RelationStep {
        if self.dispatch_txn.borrow().obligations.decides_root() {
            self.execute_relate_root(key)
        } else {
            self.execute_relate_inline(key, occurrence)
        }
    }

    /// The answer a pair question has before any relation key is built: two
    /// literal types, and with `union_membership` a literal's membership in
    /// a literal union — exactly the fast paths of
    /// [`Self::execute_relate_pair_kind`] and, with membership, of
    /// [`Self::execute_relate_pair`].
    pub(super) fn relation_pair_literal_answer(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        relation: RelationKind,
        union_membership: bool,
    ) -> Option<RelationStep> {
        let step = self
            .literal_pair_relation_of(source, target, relation)
            .or_else(|| {
                union_membership
                    .then(|| self.literal_union_membership_of(source, target))
                    .flatten()
            })?;
        self.graph().record_relation_check();
        Some(step)
    }

    /// Run `body` behind a binding barrier: no session open before it
    /// accepts a deposit while it runs.
    pub(super) fn with_binding_disabled<R>(&self, body: impl FnOnce() -> R) -> R {
        self.dispatch_txn.borrow_mut().begin_binding_disabled();
        let out = body();
        self.dispatch_txn.borrow_mut().end_binding_disabled();
        out
    }

    /// Steps (0)–(2) of [`Self::execute_relate_with_occurrence`]: the answer
    /// a relation has without being computed — a literal pair, an overflowed
    /// chain, a reentered frame, a settled or memoized answer — or the key
    /// (with its inference upgrade) to compute. Outlined, so its reads do
    /// not stay on the stack every nested relation pays for.
    #[inline(never)]
    pub(super) fn relation_answer_before_compute(
        &self,
        key: &mut RelateMemoKey,
        occurrence: InferenceOccurrence,
    ) -> Option<RelationStep> {
        let graph = self.graph();
        graph.record_relation_check();
        // Binding-producing upgrade: an in-scope `infer` pattern on the
        // target opens this judgement under the pattern's immutable
        // session-setup fingerprint. Reverse-projection sub-relations retain
        // their outer session context even though their immediate target is
        // no longer the mapped root.
        self.upgrade_relation_key_with_inference(key);
        // (0) Two literal types relate exactly when they are one value.
        if let Some(step) = self.literal_pair_relation(key) {
            return Some(step);
        }
        // (0a) A structured relation of a chain that overflowed answers
        // false before anything else, as the checker's
        // `recursiveTypeRelatedTo` does once `overflow` is set.
        // A variance measurement starts a chain of its own.
        let measurement = self.relation_key_is_variance_measurement(key);
        let structured = self.relation_pair_is_structured(key.source, key.target);
        let chain = (!measurement)
            .then(|| self.current_relation_chain())
            .flatten();
        if let Some(chain) = chain
            .as_ref()
            .filter(|chain| structured && chain.overflowed)
        {
            return Some(self.overflow_relation_chain(chain));
        }
        // (0b) A pair this check already related on a `Maybe` answers
        // `Maybe` again, as the checker's `maybeKeys` serve it.
        if let Some(chain) = chain.as_ref().filter(|_| structured) {
            let known = self
                .dispatch_txn
                .borrow()
                .relation
                .chain_maybe_keys
                .iter()
                .rev()
                .find(|(base, _)| *base == chain.base)
                .is_some_and(|(_, keys)| keys.contains(key));
            if known {
                self.note_relation_context_dependent();
                self.fold_into_top_build_local_taint_with(
                    false,
                    true,
                    crate::semantic_query::PartialReasonSet::empty(),
                );
                return Some(RelationStep::Assignable {
                    bindings: Arc::from(Vec::<InferBinding>::new().into_boxed_slice()),
                });
            }
        }
        // (1) Reentry intercept.
        {
            let identity = ObligationIdentity::Relate {
                key: key.clone(),
                occurrence,
            };
            let mut txn = self.dispatch_txn.borrow_mut();
            if let Some(idx) = txn.reentry().find(&identity) {
                let pair = [key.source, key.target];
                if let Some(session) = txn.active_session_mut().filter(|session| {
                    session.context_key().verdict_use
                        == crate::semantic_query::InferenceVerdictUse::CandidatesOnly
                }) {
                    // inferFromTypes records circularity without depending on
                    // an assignability hypothesis. An undecided fixed-member
                    // trial must not poison its enclosing proof component.
                    session.inference_circularity |=
                        self.pair_mentions_session_variable(session, pair);
                    return Some(RelationStep::Assignable {
                        bindings: Arc::from([]),
                    });
                }
                let evidence = txn.reentry().assumption_evidence(idx);
                txn.obligations.record_assumption(idx);
                if let Some(session) = txn.active_session_mut() {
                    session.inference_circularity |=
                        self.pair_mentions_session_variable(session, pair);
                }
                return Some(RelationStep::Assumed(evidence));
            }
        }
        // (2) Warm read (generation-gated, carrier-validated). An active
        // inference session must execute the relation so its transient
        // projection/direct-infer deposits occur; a persistent binary warm
        // verdict cannot stand in for those session-local effects.
        // The entry is the relation's cold answer; it is replayed only
        // where computing the relation here would answer the same.
        if self.dispatch_txn.borrow().active_session().is_none() {
            if let Some(step) = self.relation_warm_step(key, measurement) {
                return Some(step);
            }
        }
        None
    }

    /// The answer a relation already decided gives `key` here, when it
    /// is the cold answer: one this transaction settled and queued for
    /// publication, else the memo's; a variance measurement reads the memo
    /// as it stands (it starts a chain of its own). Kept off the frame of
    /// [`Self::execute_relate_with_occurrence`], which every nested relation
    /// stacks: the payloads it reads live only while it runs.
    #[inline(never)]
    fn relation_warm_step(&self, key: &RelateMemoKey, measurement: bool) -> Option<RelationStep> {
        let settled = self
            .dispatch_txn
            .borrow()
            .relation
            .completed_members
            .settled(key)
            .cloned();
        if let Some(payload) = settled {
            if self.relation_replays_cold(&payload.recursion) {
                self.note_relation_replay(&payload.recursion);
                return Some(relation_step_from_payload(&payload));
            }
        }
        let served = match self.graph().get_relation_payload(self.ctx, key) {
            Some(served) => served,
            // A relation the request completed for itself — a root nested
            // in another computation, or a member of its component — is
            // kept in the request's tier, never the memo.
            None => self.kept_value_read(&key.to_query_key(), |value| match value {
                SemanticQueryValue::Relation(payload) => Some(payload),
                _ => None,
            })?,
        };
        let payload = served.value;
        if measurement {
            if !self.admits_served_as_own_check(&served.receipt) {
                return None;
            }
            self.dispatch_txn
                .borrow_mut()
                .relation
                .last_relation_unreliable = payload.recursion.unreliable;
            return Some(relation_step_from_payload(&payload));
        }
        // Only an entry this check replays is paid for: one it computes
        // instead is charged as it computes.
        if self.relation_replays_cold(&payload.recursion) && self.admits_served(&served.receipt) {
            self.note_relation_replay(&payload.recursion);
            return Some(relation_step_from_payload(&payload));
        }
        None
    }

    /// The most obligation frames this thread held open at once since the
    /// last call, which resets it; test-only.
    #[cfg(any(test, feature = "test-support"))]
    pub fn take_most_open_frames_for_tests() -> usize {
        MOST_OPEN_FRAMES.with(|most| most.replace(0))
    }

    /// Record the stop a relation root's dispatch made at `request`;
    /// test-only.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn note_relation_suspension_for_tests(
        &self,
        request: &HelperRequest,
        dispatch: &RelationDispatch,
    ) {
        let txn = self.dispatch_txn.borrow();
        let reentry = txn.reentry();
        let frames = (0..reentry.depth())
            .filter_map(|idx| reentry.frame(idx))
            .map(|frame| RelationFrameForTests {
                assumption_targets: frame.assumption_targets.clone(),
                min_open_target: frame.min_open_target,
                pending_watermark: frame.pending_watermark,
            })
            .collect();
        let suspension = RelationSuspensionForTests {
            need: request.query_key_for_tests().clone(),
            member_positions: Self::held_member_positions_for_tests(dispatch),
            frames,
            pending: txn.obligations.pending().pending_len(),
        };
        RELATION_SUSPENSIONS.with(|observed| observed.borrow_mut().push(suspension));
    }

    /// How many relations this thread reduced structurally
    /// ([`Self::reduce_relation`]); test-only.
    #[cfg(any(test, feature = "test-support"))]
    pub fn relation_reductions_for_tests() -> usize {
        RELATION_REDUCTIONS.with(std::cell::Cell::get)
    }

    /// Union arm reads during flattening and property-index preparation.
    /// Separate from logical work: memoized queries can hide repeated scans.
    #[cfg(any(test, feature = "test-support"))]
    pub fn relation_union_arm_visits_for_tests() -> usize {
        RELATION_UNION_ARM_VISITS.with(std::cell::Cell::get)
    }

    /// Whether relating `key` enters the checker's `recursiveTypeRelatedTo`
    /// and so counts toward its recursion depth: a pair of simple types
    /// (primitives, literals, enum literals) is decided by
    /// `isSimpleTypeRelatedTo` without it.
    fn relation_pair_is_structured(&self, source: SemanticNodeId, target: SemanticNodeId) -> bool {
        let graph = self.graph();
        let simple = |node: SemanticNodeId| {
            matches!(
                graph.node_data(node).as_deref(),
                Some(
                    SemanticNodeData::Primitive(_)
                        | SemanticNodeData::Literal(_)
                        | SemanticNodeData::EnumLiteral(_)
                )
            )
        };
        !(simple(source) && simple(target))
    }

    /// Run `admit` with the structured comparisons left to the relation
    /// check the frame on top belongs to — the checker's whole allowance
    /// outside any check — and record the comparisons it admits into that
    /// check: a result served inside a check counts there exactly as
    /// computing it there would have.
    pub(super) fn admit_within_relation_check<E>(
        &self,
        admit: impl FnOnce(u32) -> Result<u32, E>,
    ) -> Result<(), E> {
        fn check_comparisons(
            txn: &mut super::dispatch_txn::CheckerDispatchTransaction,
            base: Option<usize>,
        ) -> Option<&mut crate::semantic_query::checker_policy::RelationComplexity> {
            let base = base?;
            txn.relation
                .chain_comparisons
                .iter_mut()
                .rev()
                .find(|(chain, _)| *chain == base)
                .map(|(_, comparisons)| comparisons)
        }
        let base = self.current_relation_chain().map(|chain| chain.base);
        let room = check_comparisons(&mut self.dispatch_txn.borrow_mut(), base).map_or_else(
            crate::semantic_query::checker_policy::relation_comparisons,
            |comparisons| comparisons.remaining(),
        );
        let recorded = admit(room)?;
        if recorded > 0 {
            if let Some(comparisons) = check_comparisons(&mut self.dispatch_txn.borrow_mut(), base)
            {
                comparisons.record_replayed(recorded);
            }
        }
        Ok(())
    }

    /// The relation chain a relation opened now joins — the chain of the
    /// relation frame on top of the stack — or `None` when it starts one.
    fn current_relation_chain(&self) -> Option<super::dispatch_txn::RelationChainPosition> {
        let txn = self.dispatch_txn.borrow();
        let reentry = txn.reentry();
        let top = reentry.depth().checked_sub(1)?;
        let mut chain = reentry.frame(top)?.relation()?.chain.clone();
        chain.overflowed = reentry
            .frame(chain.base)
            .and_then(|frame| frame.relation())
            .is_some_and(|state| state.chain.overflowed);
        Some(chain)
    }

    /// The source and target of the relation check whose chain starts at
    /// the frame `base`: the subjects its TS2859 names.
    fn relation_check_subjects(&self, base: usize) -> Option<(SemanticNodeId, SemanticNodeId)> {
        let txn = self.dispatch_txn.borrow();
        match &txn.reentry().frame(base)?.identity {
            ObligationIdentity::Relate { key, .. } => Some((key.source, key.target)),
            _ => None,
        }
    }

    /// A structured relation of a chain a refused comparison check
    /// overflowed: the checker answers false and flags the whole relation. The flag is set on the chain's
    /// first frame, and the answer is never admitted — it depends on where
    /// the chain began — so the enclosing build is marked non-cacheable.
    fn overflow_relation_chain(
        &self,
        chain: &super::dispatch_txn::RelationChainPosition,
    ) -> RelationStep {
        if let Some(state) = self
            .dispatch_txn
            .borrow_mut()
            .reentry_mut()
            .frame_mut_for_update(chain.base)
            .and_then(super::dispatch_txn::ObligationFrame::relation_mut)
        {
            state.chain.overflowed = true;
        }
        self.note_relation_context_dependent();
        self.fold_into_top_build_local_taint_with(
            false,
            true,
            crate::semantic_query::PartialReasonSet::empty(),
        );
        RelationStep::NotAssignable
    }

    /// A structured pair that would open past [`CHECKER_RELATION_DEPTH_LIMIT`]:
    /// the checker answers `Maybe`, which holds and reports nothing, and the
    /// rest of the relation goes on as usual — nothing is flagged on the
    /// chain. The answer depends on where the chain began, so, as with a
    /// deeply nested pair's `Maybe`, the enclosing build is non-cacheable.
    fn relation_depth_maybe(&self) -> RelationResult {
        self.note_relation_context_dependent();
        self.fold_into_top_build_local_taint_with(
            false,
            true,
            crate::semantic_query::PartialReasonSet::empty(),
        );
        assignable(&[])
    }

    /// Refuse a comparison check, retaining its root subjects and resource
    /// partiality rather than publishing an ordinary negative relation.
    fn refuse_relation_comparisons(
        &self,
        chain: &super::dispatch_txn::RelationChainPosition,
    ) -> RelationResult {
        let subjects = self.relation_check_subjects(chain.base);
        self.overflow_relation_chain(chain);
        self.fold_local_partial_completeness(
            crate::semantic_query::PartialReasonSet::OPERATION_BUDGET,
        );
        if let Some((source, target)) = subjects {
            self.deposit_operation_refusals([
                &super::walk::ShallowDiagnostic::RelationTooComplex { source, target },
            ]);
        }
        RelationResult::NotAssignable
    }

    /// The checker's `recursiveTypeRelatedTo` entry for the frame on top of
    /// the stack, once its operands are unwrapped to `concrete`: a pair of
    /// simple types is not an entry. A structured pair counts toward the
    /// chain's depth: with [`CHECKER_RELATION_DEPTH_LIMIT`] entries already
    /// open it answers `Maybe` ([`Self::relation_depth_maybe`]), and in a
    /// chain a refused comparison check overflowed it is false. It is
    /// then pushed on the recursion stacks under the recursion identities of
    /// its `carriers`; once both sides are deeply nested (the checker's
    /// `isDeeplyNestedType`, sticky down the chain as `expandingFlags`
    /// is) the checker answers `Maybe` without relating the pair
    /// structurally, which holds. Both answers depend on where the chain
    /// began, so neither is admitted: the enclosing build is marked
    /// non-cacheable. `None` to relate the pair.
    ///
    /// The entry is also recorded in the [`RelationRecursionUse`] of the
    /// frames below it in the chain — the depth it reached and, per side,
    /// how many instantiations of its recursion identity each of them
    /// stacks up to it — which their published footprints carry.
    ///
    /// [`RelationRecursionUse`]: super::dispatch_txn::RelationRecursionUse
    fn enter_checker_recursion(
        &self,
        carriers: [SemanticNodeId; 2],
        concrete: [SemanticNodeId; 2],
    ) -> Option<RelationResult> {
        if !self.checker_recursion_entry(concrete[0], concrete[1]) {
            return None;
        }
        let carriers = if self.relation_session_reads_candidates_only()
            && self.relation_current_occurrence().variance == VariancePhase::Contravariant
        {
            [carriers[1], carriers[0]]
        } else {
            carriers
        };
        let identities = [
            self.relation_recursion_identity(carriers[0], carriers[1]),
            self.relation_recursion_identity(carriers[1], carriers[0]),
        ];
        let (top, chain) = {
            let txn = self.dispatch_txn.borrow();
            let reentry = txn.reentry();
            let top = reentry.depth().checked_sub(1)?;
            let chain = reentry.frame(top)?.relation()?.chain.clone();
            let overflowed = reentry
                .frame(chain.base)
                .and_then(|frame| frame.relation())
                .is_some_and(|state| state.chain.overflowed);
            if overflowed {
                drop(txn);
                self.overflow_relation_chain(&chain);
                return Some(RelationResult::NotAssignable);
            }
            if chain.depth >= CHECKER_RELATION_DEPTH_LIMIT {
                drop(txn);
                return Some(self.relation_depth_maybe());
            }
            (top, chain)
        };
        // One more structured comparison of the chain's check: past its
        // allowance the check is refused with TS2859 and recovers as false —
        // a resource partial, never a proof that the pair does not relate.
        let refused = {
            let mut txn = self.dispatch_txn.borrow_mut();
            let counts = &mut txn.relation.chain_comparisons;
            counts
                .iter_mut()
                .rev()
                .find(|(base, _)| *base == chain.base)
                .and_then(|(_, comparisons)| comparisons.record().err())
        };
        if let Some(refusal) = refused {
            verter_debug_assert::verter_debug_assert!(
                refusal.diagnostic().code
                    == crate::semantic_query::CheckerDiagnosticCode::RelationTooComplex,
                "a relation check is refused only for its comparisons"
            );
            return Some(self.refuse_relation_comparisons(&chain));
        }
        self.connected_demand.accrue_comparison();
        // The pair's frame, memo entry and proof are reserved before the
        // pair is related; a refusal is resource incompleteness.
        if self
            .connected_demand
            .reserve_bytes(super::connected_demand::RELATION_PAIR_BYTES)
            .is_err()
        {
            self.note_relation_budget_exceeded(u64::from(self.connected_trip_limit()));
            return Some(RelationResult::Unknown);
        }
        let depth = chain.depth + 1;
        let inference_walk = self.relation_session_reads_candidates_only();
        let deeply_nested_depth = if inference_walk {
            2
        } else {
            CHECKER_DEEPLY_NESTED_DEPTH
        };
        let mut expanding = chain.expanding;
        // A side an inference walk does not find deeply nested only because
        // an older instance stopped the count: another transaction, meeting
        // the instances in another order, would.
        let mut order_dependent = false;
        {
            let mut txn = self.dispatch_txn.borrow_mut();
            let reentry = txn.reentry_mut();
            if let Some(state) = reentry
                .frame_mut_for_update(top)
                .and_then(super::dispatch_txn::ObligationFrame::relation_mut)
            {
                state.chain.depth = depth;
                state.chain.counted = true;
                state.chain.identities = identities.clone();
                state.chain.recursion.reached = state.chain.recursion.reached.max(depth);
                state.chain.recursion.frames += 1;
            }
            for (side, flag) in [(0, 1u8), (1, 2u8)] {
                let Some(identity) = identities[side].as_ref() else {
                    continue;
                };
                let (every, ordered) =
                    Self::stack_recursion_identity(reentry, chain.base..top + 1, side, identity);
                let stacked = if inference_walk { ordered } else { every };
                if expanding & flag == 0 && usize::from(depth) >= deeply_nested_depth {
                    if stacked >= deeply_nested_depth {
                        expanding |= flag;
                    } else if every >= deeply_nested_depth {
                        order_dependent = true;
                    }
                }
            }
            if let Some(state) = reentry
                .frame_mut_for_update(top)
                .and_then(super::dispatch_txn::ObligationFrame::relation_mut)
            {
                state.chain.expanding = expanding;
            }
        }
        if expanding == 3 {
            if let Some(session) = self.dispatch_txn.borrow_mut().active_session_mut() {
                session.inference_circularity |=
                    self.pair_mentions_session_variable(session, carriers);
            }
            self.note_relation_context_dependent();
            self.fold_into_top_build_local_taint_with(
                false,
                true,
                crate::semantic_query::PartialReasonSet::empty(),
            );
            return Some(assignable(&[]));
        }
        if order_dependent {
            self.note_relation_context_dependent();
            self.fold_into_top_build_local_taint_with(
                false,
                true,
                crate::semantic_query::PartialReasonSet::empty(),
            );
        }
        None
    }

    /// Whether the checker's `isRelatedTo(source, target)` enters
    /// `recursiveTypeRelatedTo` — one entry of its recursion depth: the
    /// operands differ, `isSimpleTypeRelatedTo` does not already hold (a
    /// pair of simple types, an `any` / `unknown` target, a `never` or
    /// `any` source), and the pair is not a small union the checker relates
    /// without caching it — a union source of fewer than four members
    /// against a target that is no union, or a union target of fewer than
    /// four against a simple source (`skipCaching`) — nor an object type
    /// against a primitive, which `isRelatedTo` decides first.
    fn checker_recursion_entry(&self, source: SemanticNodeId, target: SemanticNodeId) -> bool {
        if source == target || !self.relation_pair_is_structured(source, target) {
            return false;
        }
        let graph = self.graph();
        let (Some(source_data), Some(target_data)) =
            (graph.node_data(source), graph.node_data(target))
        else {
            return true;
        };
        let simple = |data: &SemanticNodeData| {
            matches!(
                data,
                SemanticNodeData::Primitive(_)
                    | SemanticNodeData::Literal(_)
                    | SemanticNodeData::EnumLiteral(_)
            )
        };
        // Without `strictNullChecks` the checker's union of one type and
        // `null` / `undefined` is that type: the pair of its member is the
        // entry, relating it no union.
        if self.relation_union_erased_member(source).is_some()
            || self.relation_union_erased_member(target).is_some()
        {
            return false;
        }
        let small_union = |node, data: &SemanticNodeData| {
            let SemanticNodeData::Union(members) = data else {
                return false;
            };
            // A prepared literal index proves there are no alias arms to
            // flatten. Re-scanning that same target just to classify the
            // checker's small-union recursion exemption is quadratic too.
            if self.literal_union_index_proves_literal_only(node) {
                members.len() < 4
            } else {
                self.relation_union_members(&members.members_arc()).len() < 4
            }
        };
        let is_union = |data: &SemanticNodeData| matches!(data, SemanticNodeData::Union(_));
        match (&*source_data, &*target_data) {
            (_, SemanticNodeData::Primitive(PrimitiveKind::Any | PrimitiveKind::Unknown))
            | (SemanticNodeData::Primitive(PrimitiveKind::Never), _) => false,
            // An object type against a primitive is decided by `isRelatedTo`
            // itself, before `recursiveTypeRelatedTo`.
            (source_data, target_data)
                if super::call_resolve::is_object_type(source_data)
                    && (simple(target_data)
                        || matches!(target_data, SemanticNodeData::TemplateLiteral { .. }))
                    && !matches!(
                        target_data,
                        SemanticNodeData::Primitive(PrimitiveKind::Never)
                    ) =>
            {
                false
            }
            (SemanticNodeData::Primitive(PrimitiveKind::Any), target)
                if !matches!(target, SemanticNodeData::Primitive(PrimitiveKind::Never)) =>
            {
                false
            }
            (source_data, target_data)
                if !is_union(target_data) && small_union(source, source_data) =>
            {
                false
            }
            (source_data, target_data)
                if simple(source_data) && small_union(target, target_data) =>
            {
                false
            }
            _ => true,
        }
    }

    /// The one member a union of it and `null` / `undefined` is to the
    /// checker without `strictNullChecks` (`getUnionType` drops them beside
    /// any other member); `None` for any other node, under
    /// `strictNullChecks`, and while an inference session collects (its
    /// candidates are the ones the union's members deposit).
    fn relation_union_erased_member(&self, node: SemanticNodeId) -> Option<SemanticNodeId> {
        if self.relation_session_active() {
            return None;
        }
        let strict_null_checks = self
            .dispatch_txn
            .borrow()
            .relation
            .strict
            .unwrap_or(StrictFamilyConfig::TS_STRICT)
            .strict_null_checks;
        if strict_null_checks {
            return None;
        }
        let graph = self.graph();
        let data = graph.node_data(node)?;
        let SemanticNodeData::Union(members) = &*data else {
            return None;
        };
        let members = members.members_arc();
        let mut kept = members.iter().copied().filter(|member| {
            !matches!(
                graph.node_data(*member).as_deref(),
                Some(SemanticNodeData::Primitive(
                    PrimitiveKind::Null | PrimitiveKind::Undefined
                ))
            )
        });
        let member = kept.next()?;
        kept.next().is_none().then_some(member)
    }

    /// The members of the union of `members` as the checker constructs
    /// it: a member that names a type alias of a union is that union's
    /// members (`getUnionType` flattens the unions it is given), so a union
    /// written over an alias of a union is one union, related one level
    /// deep, whatever the aliases' nesting. The members are read from an
    /// explicit stack, each alias once (a member naming an alias already
    /// read stays as it is written). `members` itself when none names
    /// such an alias.
    /// The target arms a union source's arms first relate to by position
    /// (`eachTypeRelatedToType`): the target union's arms — without
    /// `undefined` when the source holds none
    /// (`getUndefinedStrippedTargetIfNeeded`) — when the source has a
    /// multiple of their number. `None` otherwise.
    fn positional_union_targets(
        &self,
        source_members: &[SemanticNodeId],
        target: SemanticNodeId,
    ) -> Option<Vec<SemanticNodeId>> {
        let graph = self.graph();
        let target_members = match graph.node_data(target).as_deref() {
            Some(SemanticNodeData::Union(members)) => members.members_arc(),
            _ => return None,
        };
        let target_members = self.relation_union_members(&target_members);
        let is_undefined = |node: &SemanticNodeId| {
            matches!(
                graph.node_data(*node).as_deref(),
                Some(SemanticNodeData::Primitive(PrimitiveKind::Undefined))
            )
        };
        let positions: Vec<SemanticNodeId> = if !source_members.iter().any(is_undefined)
            && target_members.iter().any(is_undefined)
        {
            target_members
                .iter()
                .copied()
                .filter(|member| !is_undefined(member))
                .collect()
        } else {
            target_members.to_vec()
        };
        (!positions.is_empty()
            && source_members.len() >= positions.len()
            && source_members.len().is_multiple_of(positions.len()))
        .then_some(positions)
    }

    fn relation_union_members(&self, members: &Arc<[SemanticNodeId]>) -> Arc<[SemanticNodeId]> {
        let graph = self.graph();
        let mut seen: FxHashSet<DeclIdentity> = FxHashSet::default();
        let mut names_union_alias = |node: SemanticNodeId| -> Option<Arc<[SemanticNodeId]>> {
            let identity = match graph.node_data(node).as_deref() {
                Some(
                    SemanticNodeData::DeclRef { identity }
                    | SemanticNodeData::InstantiationRef { base: identity, .. },
                ) => identity.clone(),
                _ => return None,
            };
            let prepared = self.ctx.prepared_type_decl_return_only(
                identity.canonical_id.as_ref(),
                identity.owner,
                identity.decl_name.as_ref(),
            )?;
            if prepared.kind != verter_session_query::declarations::TypeDeclKind::Alias
                || !seen.insert(identity)
            {
                return None;
            }
            let IdentityCarrierUnwrap::Concrete(union) =
                self.unwrap_identity_carrier_for_relation(node)
            else {
                return None;
            };
            match graph.node_data(union).as_deref() {
                Some(SemanticNodeData::Union(inner)) => Some(inner.members_arc()),
                _ => None,
            }
        };
        let mut flattened: Option<Vec<SemanticNodeId>> = None;
        let mut pending: Vec<SemanticNodeId> = members.iter().rev().copied().collect();
        let mut kept: Vec<SemanticNodeId> = Vec::with_capacity(members.len());
        while let Some(member) = pending.pop() {
            #[cfg(any(test, feature = "test-support"))]
            RELATION_UNION_ARM_VISITS.with(|count| count.set(count.get() + 1));
            if let Some(inner) = names_union_alias(member) {
                flattened.get_or_insert_with(Vec::new);
                pending.extend(inner.iter().rev().copied());
                continue;
            }
            kept.push(member);
        }
        if flattened.is_none() {
            return Arc::clone(members);
        }
        let union = self.intern_normalized_union_or_intersection(&kept, true);
        match graph.node_data(union).as_deref() {
            Some(SemanticNodeData::Union(members)) => members.members_arc(),
            _ => Arc::from([union]),
        }
    }

    /// The structural dispatch of `source` to `target` on the frame on
    /// top of the stack, as an owned computation: its prefix in place
    /// ([`Self::decide_relation_before_worklist`]), then the worklist
    /// [`Self::advance_relation_dispatch`] advances. `Break` is the verdict
    /// decided before the worklist, exactly as
    /// [`Self::decide_relation_with_dispatch`] decides it.
    pub(super) fn begin_relation_dispatch(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        intersection_target_arm: bool,
    ) -> ControlFlow<RelationResult, Box<RelationDispatch>> {
        let pair = match self.decide_relation_before_worklist(
            source,
            target,
            bindings,
            intersection_target_arm,
        ) {
            ControlFlow::Break(result) => return ControlFlow::Break(result),
            ControlFlow::Continue(BeforeWorklist::Pair(pair)) => pair,
            ControlFlow::Continue(BeforeWorklist::Objects(views)) => {
                // The comparison the prefix reached is the dispatch's one
                // item, held before its first property pair: advancing the
                // dispatch walks it, stopping wherever a pair must wait.
                let (source, target) = *views;
                let depth = self.top_relation_chain_depth();
                return match self.begin_object_walk(source, target) {
                    ControlFlow::Break(result) => ControlFlow::Break(result),
                    ControlFlow::Continue(walk) => {
                        ControlFlow::Continue(Box::new(RelationDispatch {
                            worklist: RelateWorklist {
                                work: Vec::new(),
                                results: Vec::new(),
                                held: Some(HeldRelation::Objects(Box::new(walk))),
                            },
                            depth,
                        }))
                    }
                };
            }
        };
        let depth = self.top_relation_chain_depth();
        match RelationCx::new(self).begin_relate_worklist(
            pair.source,
            pair.target,
            bindings,
            pair.intersection_target_arm,
        ) {
            ControlFlow::Break(result) => {
                self.restore_relation_chain_depth(depth);
                ControlFlow::Break(result)
            }
            ControlFlow::Continue(worklist) => {
                ControlFlow::Continue(Box::new(RelationDispatch { worklist, depth }))
            }
        }
    }

    /// Advance a relation's dispatch on a frame whose needs run `depth`
    /// deep: the item it stopped inside first, with `delivery`, then the
    /// items left. A canonical sub-relation or a property pair's that must
    /// wait on a read stops it again; done, its frame takes its chain depth
    /// back, as [`Self::decide_relation`] does.
    pub(super) fn advance_relation_dispatch(
        &self,
        dispatch: &mut RelationDispatch,
        delivery: Option<HelperDelivery>,
        bindings: &mut Vec<InferBinding>,
        depth: u32,
    ) -> HelperStep<RelationResult> {
        let cx = RelationCx::new(self);
        let step = if dispatch.worklist.held.is_some() {
            cx.resume_relate_worklist(&mut dispatch.worklist, bindings, delivery, depth)
        } else {
            verter_debug_assert!(delivery.is_none(), "a dispatch not held is asked nothing");
            cx.run_relate_worklist(&mut dispatch.worklist, bindings, Some(depth))
        };
        match step {
            Staged::Done(result) => {
                self.restore_relation_chain_depth(dispatch.depth);
                HelperStep::Done(result)
            }
            Staged::Held(stop) => HelperStep::Request(stop.1),
        }
    }

    /// Release a dispatch stopped inside an item: the sub-relations its
    /// held items opened close undecided, innermost first, and its frame
    /// takes its chain depth back.
    pub(super) fn abandon_relation_dispatch(&self, dispatch: RelationDispatch) {
        let RelationDispatch { worklist, depth } = dispatch;
        let mut frames = Vec::new();
        let mut held = worklist.held;
        loop {
            let member = match held {
                Some(HeldRelation::Objects(walk)) => match walk.held {
                    Some(member) => member,
                    None => break,
                },
                Some(HeldRelation::Member(member)) => member,
                None => break,
            };
            let StagedMember { idx, dispatch, .. } = *member;
            frames.push(idx);
            held = dispatch.and_then(|dispatch| dispatch.worklist.held);
        }
        for idx in frames.into_iter().rev() {
            let _ = self.relation_frame_close(idx, RelationResult::Unknown, Vec::new());
        }
        self.restore_relation_chain_depth(depth);
    }

    /// The positions of the object comparisons a stopped dispatch stands
    /// inside, outermost first. Test-only.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn held_member_positions_for_tests(dispatch: &RelationDispatch) -> Vec<usize> {
        let mut positions = Vec::new();
        let mut held = dispatch.worklist.held.as_ref();
        loop {
            let member = match held {
                Some(HeldRelation::Objects(walk)) => {
                    positions.push(walk.next);
                    match walk.held.as_ref() {
                        Some(member) => member,
                        None => break,
                    }
                }
                Some(HeldRelation::Member(member)) => member,
                None => break,
            };
            held = member
                .dispatch
                .as_ref()
                .and_then(|dispatch| dispatch.worklist.held.as_ref());
        }
        positions
    }

    /// The covariant sub-relation of `source` to `target` as an owned
    /// computation on a frame whose needs run `depth` deep —
    /// [`Self::relate_member`] staged: the authority's answers before
    /// compute, then the inline frame opened and its reduction run up to
    /// its structural dispatch, whose first reads unwrap both operands.
    /// When that leaves the pair undecided, the first instantiation each
    /// operand's carrier walk reads is demanded, as a machinery root's are:
    /// one that must be computed stops the sub-relation, its frame open.
    /// Nothing is demanded that the reduction would not read next.
    fn begin_staged_member(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        depth: u32,
    ) -> Staged<Box<StagedMember>> {
        let (mut key, occurrence) = match self.member_sub_key(
            source,
            target,
            bindings,
            InferPosition::Covariant,
            None,
            false,
        ) {
            ControlFlow::Break(result) => return Staged::Done(result),
            ControlFlow::Continue(staged) => staged,
        };
        if let Some(result) = self.provisional_sub_answer(&key, occurrence, bindings) {
            return Staged::Done(result);
        }
        if let Some(step) = self.relation_answer_before_compute(&mut key, occurrence) {
            return Staged::Done(self.relation_result_from_step(step, bindings));
        }
        if self.dispatch_txn.borrow().obligations.decides_root() {
            let step = self.execute_relate_root(key);
            return Staged::Done(self.relation_result_from_step(step, bindings));
        }
        let idx = self.relation_frame_open(&key, occurrence);
        let mut member_bindings = Vec::new();
        if let ControlFlow::Break(verdict) =
            self.reduce_relation_before_dispatch(&key, &mut member_bindings)
        {
            let step = self.relation_frame_close(idx, verdict, member_bindings);
            return Staged::Done(self.relation_result_from_step(step, bindings));
        }
        let demand = OperandDemand::new([key.source, key.target]);
        let member = Box::new(StagedMember {
            key,
            idx,
            bindings: member_bindings,
            demand,
            dispatch: None,
        });
        self.advance_staged_member(member, None, bindings, depth)
    }

    /// Advance a staged sub-relation with `delivery`: its operand demand
    /// until each operand's first instantiation is answered, then its
    /// dispatch, those reads answered by the deliveries — stopping again
    /// wherever its own worklist does. Done, its frame closes through the
    /// SCC discharge and its step folds onto the caller's `bindings`.
    fn advance_staged_member(
        &self,
        mut member: Box<StagedMember>,
        delivery: Option<HelperDelivery>,
        outer_bindings: &mut Vec<InferBinding>,
        depth: u32,
    ) -> Staged<Box<StagedMember>> {
        let mut delivery = delivery;
        if member.dispatch.is_none() {
            let delivered = delivery.take().map(HelperDelivery::into_read);
            if let Some(request) = self.advance_operand_demand(&mut member.demand, delivered, depth)
            {
                return Staged::Held(Box::new((member, request)));
            }
        }
        let StagedMember {
            key,
            bindings,
            demand,
            dispatch,
            ..
        } = &mut *member;
        let step = self.with_operand_answers(demand, depth, || {
            if dispatch.is_none() {
                match self.begin_relation_dispatch(
                    key.source,
                    key.target,
                    bindings,
                    key.policy.intersection_target_arm,
                ) {
                    ControlFlow::Break(verdict) => return HelperStep::Done(verdict),
                    ControlFlow::Continue(begun) => *dispatch = Some(begun),
                }
            }
            let dispatch = dispatch.as_mut().expect("the dispatch began");
            self.advance_relation_dispatch(dispatch, delivery, bindings, depth)
        });
        match step {
            HelperStep::Request(request) => Staged::Held(Box::new((member, request))),
            HelperStep::Done(verdict) => {
                let StagedMember { idx, bindings, .. } = *member;
                let step = self.relation_frame_close(idx, verdict, bindings);
                Staged::Done(self.relation_result_from_step(step, outer_bindings))
            }
        }
    }

    /// [`Self::relate_object_nodes`] on a frame whose needs run `depth`
    /// deep: the comparison stops, held, at a property pair whose
    /// sub-relation must wait on a read.
    fn relate_object_nodes_staged(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        depth: u32,
    ) -> Staged<HeldRelation> {
        let graph = self.graph();
        let surface = |node: SemanticNodeId| match graph.node_data(node).as_deref() {
            Some(SemanticNodeData::Object(view)) => Some(view.clone()),
            _ => None,
        };
        let (Some(source), Some(target)) = (surface(source), surface(target)) else {
            return Staged::Done(RelationResult::Unknown);
        };
        let mut walk = match self.begin_object_walk(source, target) {
            ControlFlow::Break(result) => return Staged::Done(result),
            ControlFlow::Continue(walk) => Box::new(walk),
        };
        match self.advance_object_walk(&mut walk, None, bindings, Some(depth)) {
            Staged::Done(result) => Staged::Done(result),
            Staged::Held(stop) => Staged::Held(Box::new((HeldRelation::Objects(walk), stop.1))),
        }
    }

    /// Advance the item a worklist stopped inside with `delivery`.
    fn advance_held_relation(
        &self,
        held: HeldRelation,
        delivery: Option<HelperDelivery>,
        bindings: &mut Vec<InferBinding>,
        depth: u32,
    ) -> Staged<HeldRelation> {
        match held {
            HeldRelation::Objects(mut walk) => {
                match self.advance_object_walk(&mut walk, delivery, bindings, Some(depth)) {
                    Staged::Done(result) => Staged::Done(result),
                    Staged::Held(stop) => {
                        Staged::Held(Box::new((HeldRelation::Objects(walk), stop.1)))
                    }
                }
            }
            HeldRelation::Member(member) => {
                match self.advance_staged_member(member, delivery, bindings, depth) {
                    Staged::Done(result) => Staged::Done(result),
                    Staged::Held(stop) => {
                        let (member, request) = *stop;
                        Staged::Held(Box::new((HeldRelation::Member(member), request)))
                    }
                }
            }
        }
    }

    /// [`Self::relate_objects`] over the surfaces of the object types
    /// `source` and `target`.
    fn relate_object_nodes(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        let graph = self.graph();
        let surface = |node: SemanticNodeId| match graph.node_data(node).as_deref() {
            Some(SemanticNodeData::Object(view)) => Some(view.clone()),
            _ => None,
        };
        match (surface(source), surface(target)) {
            (Some(source), Some(target)) => self.relate_objects(source, target, bindings),
            _ => RelationResult::Unknown,
        }
    }

    /// The members of `source` when the checker relates `source` to
    /// `target` without caching the pair (`skipCaching` in `isRelatedTo`):
    /// `source` is a union of fewer than four members, written as one or
    /// named by an alias without type arguments, and `target` is no union.
    /// The checker relates such a pair by `unionOrIntersectionRelatedTo`
    /// alone — no recursion entry, no maybe-stack key, no cache entry —
    /// each member an `isRelatedTo` of its own. `None` while an inference
    /// session collects (its candidates come from the pair's frame), for a
    /// union named with type arguments (its instantiation is a recursion
    /// identity the frame counts) and for a union the checker erases
    /// without `strictNullChecks`.
    fn uncached_union_source_members(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<Arc<[SemanticNodeId]>> {
        if self.relation_session_active() {
            return None;
        }
        let graph = self.graph();
        let source_is_carrier = match graph.node_data(source).as_deref()? {
            SemanticNodeData::Union(_) => false,
            SemanticNodeData::DeclRef { .. } => true,
            _ => return None,
        };
        // The target next: it decides most pairs without reading the
        // source's union.
        let named_target = match graph.node_data(target).as_deref()? {
            SemanticNodeData::DeclRef { .. } | SemanticNodeData::InstantiationRef { .. } => {
                match self.unwrap_identity_carrier_for_relation(target) {
                    IdentityCarrierUnwrap::Concrete(named) => self.follow_relation_aliases(named),
                    IdentityCarrierUnwrap::Unresolvable => return None,
                }
            }
            _ => target,
        };
        if !matches!(
            graph.node_data(named_target).as_deref()?,
            SemanticNodeData::Object(_)
                | SemanticNodeData::Array { .. }
                | SemanticNodeData::Tuple { .. }
                | SemanticNodeData::Primitive(_)
                | SemanticNodeData::Literal(_)
        ) {
            return None;
        }
        let union = if source_is_carrier {
            match self.unwrap_identity_carrier_for_relation(source) {
                IdentityCarrierUnwrap::Concrete(named) if named != source => {
                    self.follow_relation_aliases(named)
                }
                _ => return None,
            }
        } else {
            source
        };
        let members = match graph.node_data(union).as_deref()? {
            SemanticNodeData::Union(members) => members.members_arc(),
            _ => return None,
        };
        if self.relation_union_erased_member(union).is_some() {
            return None;
        }
        let members = self.relation_union_members(&members);
        (members.len() < 4).then_some(members)
    }

    /// [`Self::relate_member_with_freshness`] of a pair the checker relates
    /// without caching it ([`Self::uncached_union_source_members`]): each
    /// member related on its own, their answers combined as every member
    /// must hold. No relation frame opens for the pair itself, so a chain
    /// of such unions costs the native stack of its members' relations
    /// alone. Outlined: only these pairs pay for its locals.
    #[inline(never)]
    fn relate_uncached_union_source(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        position: InferPosition,
    ) -> Option<RelationResult> {
        let members = self.uncached_union_source_members(source, target)?;
        let mut combined = assignable(&[]);
        for member in members.iter() {
            let result =
                self.relate_member_with_freshness(*member, target, bindings, position, None, false);
            combined = result_and(combined, result);
        }
        Some(combined)
    }

    /// Relate a [`RelateWork::Descend`] pair: one the checker relates with
    /// an `isRelatedTo` of its own. A pair that takes a relation frame of
    /// its own counts toward the recursion depth as that frame; any other
    /// pair the checker enters `recursiveTypeRelatedTo` for is one more
    /// entry of the depth inline, left once everything it pushed is done —
    /// so a pair written inline counts as the same pair behind an alias
    /// does.
    fn relate_nested_pair(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        kind: DescendKind,
        bindings: &mut Vec<InferBinding>,
        work: &mut Vec<RelateWork>,
        results: &mut Vec<RelationResult>,
    ) {
        let framed = match kind {
            DescendKind::Eval => self.relation_eval_requires_canonical_frame(source, target),
            DescendKind::Arm | DescendKind::TargetArm => {
                self.relation_eval_requires_canonical_frame(source, target)
                    || self.arm_pair_names_a_declaration_carrier(source, target)
            }
        };
        if framed {
            results.push(match kind {
                DescendKind::Eval => {
                    self.relate_member(source, target, bindings, InferPosition::Covariant)
                }
                DescendKind::Arm => self.relate_arm_member(source, target, false, bindings),
                DescendKind::TargetArm => self.relate_arm_member(source, target, true, bindings),
            });
            return;
        }
        if self.checker_recursion_entry(source, target) {
            if let Some(answer) = self.enter_inline_recursion() {
                results.push(answer);
                return;
            }
            work.push(RelateWork::Ascend);
        }
        self.expand_pair(
            source,
            target,
            kind == DescendKind::TargetArm,
            bindings,
            work,
            results,
        );
    }

    /// Open one inline entry of the checker's recursion depth on the frame
    /// on top of the stack: `None` once entered, else the pair's answer, as
    /// a frame of its own would get it — `Maybe` past
    /// [`CHECKER_RELATION_DEPTH_LIMIT`] entries, false in a chain a refused
    /// comparison check overflowed.
    fn enter_inline_recursion(&self) -> Option<RelationResult> {
        let chain = {
            let txn = self.dispatch_txn.borrow();
            let reentry = txn.reentry();
            let top = reentry.depth().checked_sub(1)?;
            let chain = reentry
                .frame(top)
                .and_then(|frame| frame.relation())
                .map(|state| state.chain.clone())?;
            let overflowed = reentry
                .frame(chain.base)
                .and_then(|frame| frame.relation())
                .is_some_and(|state| state.chain.overflowed);
            if !overflowed && chain.depth < CHECKER_RELATION_DEPTH_LIMIT {
                drop(txn);
                self.adjust_inline_recursion(true);
                return None;
            }
            if !overflowed {
                drop(txn);
                return Some(self.relation_depth_maybe());
            }
            chain
        };
        self.overflow_relation_chain(&chain);
        Some(RelationResult::NotAssignable)
    }

    /// Leave the inline recursion entry [`Self::enter_inline_recursion`]
    /// opened.
    fn leave_inline_recursion(&self) {
        self.adjust_inline_recursion(false);
    }

    fn adjust_inline_recursion(&self, enter: bool) {
        let mut txn = self.dispatch_txn.borrow_mut();
        let reentry = txn.reentry_mut();
        let Some(top) = reentry.depth().checked_sub(1) else {
            return;
        };
        if let Some(state) = reentry
            .frame_mut_for_update(top)
            .and_then(super::dispatch_txn::ObligationFrame::relation_mut)
        {
            let chain = &mut state.chain;
            if enter {
                chain.depth += 1;
                chain.recursion.reached = chain.recursion.reached.max(chain.depth);
                chain.recursion.frames = chain.recursion.frames.saturating_add(1);
            } else {
                chain.depth -= 1;
            }
        }
    }

    /// The chain depth of the frame on top of the stack, when it is a
    /// relation frame.
    fn top_relation_chain_depth(&self) -> Option<u16> {
        let txn = self.dispatch_txn.borrow();
        let reentry = txn.reentry();
        let top = reentry.depth().checked_sub(1)?;
        reentry
            .frame(top)
            .and_then(|frame| frame.relation())
            .map(|state| state.chain.depth)
    }

    /// Restore the chain depth of the frame on top of the stack to `depth`,
    /// closing the inline recursion entries a worklist left open when it
    /// stopped early.
    fn restore_relation_chain_depth(&self, depth: Option<u16>) {
        let Some(depth) = depth else {
            return;
        };
        let mut txn = self.dispatch_txn.borrow_mut();
        let reentry = txn.reentry_mut();
        let Some(top) = reentry.depth().checked_sub(1) else {
            return;
        };
        if let Some(state) = reentry
            .frame_mut_for_update(top)
            .and_then(super::dispatch_txn::ObligationFrame::relation_mut)
        {
            state.chain.depth = depth;
        }
    }

    /// The checker's `isDeeplyNestedType` count for the entry of
    /// `identity` on top of `frames` (the entry's own frame last).
    /// References count distinct instantiations; function-symbol origins
    /// count every occurrence, including the same instance met again.
    /// Neither count depends on graph allocation or query order.
    /// The second count reads only the order this transaction met its
    /// signature instances in, and a verdict it changes is marked
    /// context-dependent, so no cache publishes it.
    ///
    /// Each frame is credited, per side and identity, with the count from
    /// it up to the entry: the repeats its own footprint carries.
    ///
    /// The second count is the one an inference walk stops at: there the
    /// checker counts an occurrence of a signature only when it is no older
    /// than the occurrence below it (`t.id >= lastTypeId`), so a signature
    /// an earlier walk of this transaction already expanded — the cached
    /// base signature the checker hands out again — does not count once a
    /// newer instance of its declaration sits below it. Both counts are
    /// equal for references.
    fn stack_recursion_identity(
        reentry: &mut super::dispatch_txn::ObligationReentryStack,
        frames: std::ops::Range<usize>,
        side: usize,
        identity: &super::dispatch_txn::RelationRecursionIdentity,
    ) -> (usize, usize) {
        use super::dispatch_txn::RecursionCountMode;
        let fingerprint = recursion_identity_fingerprint(&identity.origin);
        let mut instantiations: smallvec::SmallVec<[Arc<[SemanticNodeId]>; 4]> =
            smallvec::SmallVec::new();
        let mut ordered = 0;
        let mut last_visit = 0;
        for index in frames.clone() {
            let Some(entry) = reentry
                .frame(index)
                .and_then(|frame| frame.relation())
                .and_then(|state| state.chain.identities[side].as_ref())
                .filter(|entry| entry.origin == identity.origin)
            else {
                continue;
            };
            match &entry.counting {
                RecursionCountMode::EveryOccurrence { visit } => {
                    if *visit >= last_visit {
                        ordered += 1;
                    }
                    last_visit = *visit;
                }
                RecursionCountMode::DistinctInstantiation(arguments) => {
                    if !instantiations.contains(arguments) {
                        instantiations.push(Arc::clone(arguments));
                        ordered += 1;
                    }
                }
            }
        }
        instantiations.clear();
        let mut count = 0;
        for index in frames.rev() {
            let Some(state) = reentry
                .frame_mut_for_update(index)
                .and_then(super::dispatch_txn::ObligationFrame::relation_mut)
            else {
                continue;
            };
            if let Some(entry) = state.chain.identities[side].as_ref() {
                if entry.origin == identity.origin {
                    match &entry.counting {
                        RecursionCountMode::EveryOccurrence { .. } => count += 1,
                        RecursionCountMode::DistinctInstantiation(arguments) => {
                            if !instantiations.contains(arguments) {
                                instantiations.push(Arc::clone(arguments));
                                count += 1;
                            }
                        }
                    }
                }
            }
            let stacked = u16::try_from(count).unwrap_or(u16::MAX);
            state.chain.recursion.repeats[side].raise(fingerprint, stacked);
        }
        (count, ordered)
    }

    /// Whether a memo entry of `footprint`, read for a relation opened now,
    /// answers as computing the relation here would. The entry is the
    /// relation's cold answer; computed here, the relation would take a
    /// different course only by overflowing the depth left in the chain
    /// or by completing a deeply-nested stack the chain below has begun.
    /// It does neither when its height fits the depth left, and when on
    /// one side not yet expanding no recursion identity's instantiations,
    /// the chain's and the entry's together, reach the checker's three.
    /// A relation opened outside any relation chain starts one.
    fn relation_replays_cold(
        &self,
        footprint: &crate::semantic_query::RelationRecursionFootprint,
    ) -> bool {
        let txn = self.dispatch_txn.borrow();
        let reentry = txn.reentry();
        let Some(top) = reentry.depth().checked_sub(1) else {
            return true;
        };
        let Some(chain) = reentry
            .frame(top)
            .and_then(|frame| frame.relation())
            .map(|state| &state.chain)
        else {
            return true;
        };
        if u32::from(chain.depth) + u32::from(footprint.height)
            > u32::from(CHECKER_RELATION_DEPTH_LIMIT)
        {
            return false;
        }
        [(0, 1u8), (1, 2u8)].into_iter().any(|(side, flag)| {
            if chain.expanding & flag != 0 {
                return false;
            }
            if footprint.side_is_empty(side) {
                return true;
            }
            let stacked = Self::chain_recursion_counts(reentry, chain.base..top + 1, side);
            let most = stacked.iter().map(|(_, count)| *count).max().unwrap_or(0);
            usize::from(most) + usize::from(footprint.any[side]) < CHECKER_DEEPLY_NESTED_DEPTH
                && footprint
                    .side_identities(side)
                    .iter()
                    .all(|(fingerprint, count)| {
                        let below = stacked
                            .iter()
                            .find(|(seen, _)| seen == fingerprint)
                            .map_or(0, |(_, count)| *count);
                        usize::from(below) + usize::from(*count) < CHECKER_DEEPLY_NESTED_DEPTH
                    })
        })
    }

    /// Per recursion identity (by fingerprint), the same count the live
    /// stack uses, for deciding whether a cold answer can replay here.
    fn chain_recursion_counts(
        reentry: &super::dispatch_txn::ObligationReentryStack,
        frames: std::ops::Range<usize>,
        side: usize,
    ) -> smallvec::SmallVec<[(u64, u16); 4]> {
        use super::dispatch_txn::RecursionCountMode;
        type Instantiations<'a> = smallvec::SmallVec<[&'a Arc<[SemanticNodeId]>; 4]>;
        struct StackedIdentity<'a> {
            origin: &'a DeclIdentity,
            instantiations: Instantiations<'a>,
            count: u16,
        }
        let mut stacked: Vec<StackedIdentity<'_>> = Vec::new();
        for index in frames {
            let Some(identity) = reentry
                .frame(index)
                .and_then(|frame| frame.relation())
                .and_then(|state| state.chain.identities[side].as_ref())
            else {
                continue;
            };
            let entry = match stacked
                .iter()
                .position(|seen| seen.origin == &identity.origin)
            {
                Some(position) => &mut stacked[position],
                None => {
                    stacked.push(StackedIdentity {
                        origin: &identity.origin,
                        instantiations: smallvec::SmallVec::new(),
                        count: 0,
                    });
                    stacked.last_mut().expect("just pushed")
                }
            };
            match &identity.counting {
                RecursionCountMode::EveryOccurrence { .. } => {
                    entry.count = entry.count.saturating_add(1);
                }
                RecursionCountMode::DistinctInstantiation(arguments) => {
                    if !entry.instantiations.contains(&arguments) {
                        entry.instantiations.push(arguments);
                        entry.count = entry.count.saturating_add(1);
                    }
                }
            }
        }
        stacked
            .into_iter()
            .map(|entry| (recursion_identity_fingerprint(entry.origin), entry.count))
            .collect()
    }

    /// Record a replayed memo entry of `footprint` in the chain it was read
    /// into, as its computation would have recorded itself: the depth it
    /// reaches from the reading frame, and on each side its repeats over
    /// the most any frame below stacks up to the read.
    fn note_relation_replay(&self, footprint: &crate::semantic_query::RelationRecursionFootprint) {
        let mut txn = self.dispatch_txn.borrow_mut();
        txn.relation.last_relation_unreliable = footprint.unreliable;
        let reentry = txn.reentry_mut();
        let Some(top) = reentry.depth().checked_sub(1) else {
            return;
        };
        let Some(base) = reentry
            .frame(top)
            .and_then(|frame| frame.relation())
            .map(|state| state.chain.base)
        else {
            return;
        };
        if let Some(state) = reentry
            .frame_mut_for_update(top)
            .and_then(super::dispatch_txn::ObligationFrame::relation_mut)
        {
            let recursion = &mut state.chain.recursion;
            recursion.reached = recursion
                .reached
                .max(state.chain.depth.saturating_add(footprint.height));
            recursion.replayed_height = recursion.replayed_height.max(footprint.height);
            recursion.unreliable |= footprint.unreliable;
        }
        for side in 0..2 {
            if footprint.side_is_empty(side) {
                continue;
            }
            let (replayed, replayed_any) = (footprint.side_identities(side), footprint.any[side]);
            for index in (base..top + 1).rev() {
                let stacked = Self::chain_recursion_counts(reentry, index..top + 1, side);
                let Some(state) = reentry
                    .frame_mut_for_update(index)
                    .and_then(super::dispatch_txn::ObligationFrame::relation_mut)
                else {
                    continue;
                };
                let repeats = &mut state.chain.recursion.repeats[side];
                let below = |fingerprint: u64| {
                    stacked
                        .iter()
                        .find(|(seen, _)| *seen == fingerprint)
                        .map_or(0, |(_, count)| *count)
                };
                for &(fingerprint, count) in replayed {
                    repeats.raise(fingerprint, below(fingerprint).saturating_add(count));
                }
                if replayed_any > 0 {
                    let most = stacked.iter().map(|(_, count)| *count).max().unwrap_or(0);
                    repeats.any = repeats.any.max(most.saturating_add(replayed_any));
                }
            }
        }
    }

    /// Close the recursion use of the frame at `idx`, popped with `chain`:
    /// what it used, measured from itself, and folded into the frame below
    /// it in the same chain — whose computation it was part of.
    fn close_relation_recursion(
        &self,
        idx: usize,
        chain: &super::dispatch_txn::RelationChainPosition,
    ) -> super::dispatch_txn::ClosedRelationRecursion {
        let recursion = chain.recursion.clone();
        if idx > chain.base {
            if let Some(parent) = self
                .dispatch_txn
                .borrow_mut()
                .reentry_mut()
                .frame_mut_for_update(idx - 1)
                .and_then(super::dispatch_txn::ObligationFrame::relation_mut)
                .filter(|parent| parent.chain.base == chain.base)
            {
                let folded = &mut parent.chain.recursion;
                folded.reached = folded.reached.max(recursion.reached);
                folded.frames = folded.frames.saturating_add(recursion.frames);
                folded.replayed_height = folded.replayed_height.max(recursion.replayed_height);
            }
        }
        // An answer from where the chain began makes every relation it is
        // part of one too, across a chain boundary as well.
        if recursion.context_dependent && idx > 0 {
            self.note_relation_context_dependent_at(idx - 1);
        }
        super::dispatch_txn::ClosedRelationRecursion {
            footprint: crate::semantic_query::RelationRecursionFootprint {
                height: recursion.reached.saturating_sub(chain.opened_at),
                any: [recursion.repeats[0].any, recursion.repeats[1].any],
                unreliable: recursion.unreliable,
                identities: (!recursion.repeats[0].identities.is_empty()
                    || !recursion.repeats[1].identities.is_empty())
                .then(|| {
                    verter_session_query::retention::owned::Owned::new(
                        crate::semantic_query::RecursionIdentities {
                            sides: [
                                recursion.repeats[0].published_identities(),
                                recursion.repeats[1].published_identities(),
                            ],
                        },
                    )
                }),
            },
            frames: recursion.frames,
            replayed_height: recursion.replayed_height,
            context_dependent: recursion.context_dependent,
        }
    }

    /// Record, on the relation frame on top of the stack, that its
    /// computation answered from where its chain began.
    fn note_relation_context_dependent(&self) {
        let top = self.dispatch_txn.borrow().reentry().depth().checked_sub(1);
        if let Some(top) = top {
            self.note_relation_context_dependent_at(top);
        }
    }

    fn note_relation_context_dependent_at(&self, idx: usize) {
        if let Some(state) = self
            .dispatch_txn
            .borrow_mut()
            .reentry_mut()
            .frame_mut_for_update(idx)
            .and_then(super::dispatch_txn::ObligationFrame::relation_mut)
        {
            state.chain.recursion.context_dependent = true;
        }
    }

    /// The footprints a closing component's relations publish, in
    /// `closed` order (a relation root first when `has_relation_root`).
    /// An acyclic relation publishes its own. In a cyclic component a
    /// member's computation stopped at an assumption its cold computation
    /// would relate instead, so its own use understates the cold one; a
    /// cold computation still relates only the component's relations and
    /// the entries they replayed, so a member publishes the component's
    /// counted frames and deepest replay as its bound. The component's
    /// relation root computed exactly what its cold computation would.
    fn relation_publication_footprints(
        closed: &[super::dispatch_txn::ClosedRelationRecursion],
        cyclic: bool,
        has_relation_root: bool,
    ) -> Vec<crate::semantic_query::RelationRecursionFootprint> {
        if !cyclic {
            return closed
                .iter()
                .map(|closed| closed.footprint.clone())
                .collect();
        }
        let frames = closed
            .iter()
            .fold(0u32, |sum, closed| sum.saturating_add(closed.frames));
        let replayed = closed
            .iter()
            .map(|closed| closed.replayed_height)
            .max()
            .unwrap_or(0);
        let bound = u16::try_from(frames.saturating_add(u32::from(replayed))).unwrap_or(u16::MAX);
        closed
            .iter()
            .enumerate()
            .map(|(position, closed)| {
                if has_relation_root && position == 0 {
                    closed.footprint.clone()
                } else {
                    crate::semantic_query::RelationRecursionFootprint {
                        height: bound,
                        any: [bound, bound],
                        unreliable: closed.footprint.unreliable,
                        identities: None,
                    }
                }
            })
            .collect()
    }

    /// The checker's recursion identity of a relation operand read through
    /// a type alias — the alias applied (`InstantiationRef`) or named
    /// (`DeclRef`): the checker's identity of the type an alias names is
    /// its declaration's symbol, shared by every instantiation.
    ///
    /// An interface or class reference is identified by its declaration
    /// too (`getRecursionIdentity` reads a reference's symbol) when the
    /// pair relates references to TWO declarations, which never relate by
    /// variance: `C<R1 | R2>` against `D<R1 | R2>` over methods whose type
    /// parameters default to the reference's own (`then<R1 = T>`) mints a
    /// new instantiation at every level, and the checker stops it as deeply
    /// nested. Two references to one generic interface or class relate by
    /// their type arguments' variance ([`Self::relate_by_variance`]) before
    /// any structural comparison; one whose variance is unmeasurable here
    /// falls back to structure, where identifying it would stop as deeply
    /// nested a finite recursion the checker decides by variance, so such a
    /// pair keeps no identity. A runtime nominal (`Promise<T>`) is
    /// identified by the global declaration it refers to.
    fn relation_recursion_identity(
        &self,
        carrier: SemanticNodeId,
        other: SemanticNodeId,
    ) -> Option<super::dispatch_txn::RelationRecursionIdentity> {
        use super::dispatch_txn::{RecursionCountMode, RelationRecursionIdentity};
        if let Some(SemanticNodeData::Signature {
            signature_span: Some(span),
            ..
        }) = self.graph().node_data(carrier).as_deref()
        {
            let scope = self.graph().node_scope(carrier)?;
            let visit = {
                let mut txn = self.dispatch_txn.borrow_mut();
                let visits = &mut txn.relation.signature_visits;
                let next = u32::try_from(visits.len()).unwrap_or(u32::MAX);
                *visits.entry(carrier).or_insert(next)
            };
            return Some(RelationRecursionIdentity {
                origin: DeclIdentity::from_scope(
                    &scope,
                    OwnedStr::from(format!("\u{1}signature@{}:{}", span.start, span.end)),
                ),
                counting: RecursionCountMode::EveryOccurrence { visit },
            });
        }
        let (identity, arguments) = match self.graph().node_data(carrier).as_deref() {
            Some(SemanticNodeData::InstantiationRef { base, args }) => {
                (base.clone(), Arc::clone(args.as_arc()))
            }
            _ => return None,
        };
        let identity = self
            .runtime_nominal_declaration(carrier, &identity)
            .unwrap_or(identity);
        let prepared = self.ctx.prepared_type_decl_return_only(
            identity.canonical_id.as_ref(),
            identity.owner,
            identity.decl_name.as_ref(),
        )?;
        let identity = RelationRecursionIdentity {
            origin: identity,
            counting: RecursionCountMode::DistinctInstantiation(arguments),
        };
        match prepared.kind {
            verter_session_query::declarations::TypeDeclKind::Alias => Some(identity),
            verter_session_query::declarations::TypeDeclKind::Interface
            | verter_session_query::declarations::TypeDeclKind::Class => {
                (!self.references_one_declaration(carrier, other)).then_some(identity)
            }
        }
    }

    /// A pair of literal types relates, under every relation kind and
    /// policy, exactly when the two are one value (`"a"` to `"a"`, never
    /// `"a"` to `"b"` or `1` to `"1"`). A literal against one of the four
    /// primitives literals belong to (`string`, `number`, `bigint`,
    /// `boolean`) is decided as plainly under every directional relation and
    /// comparability: it relates to its own primitive (`"a"` to `string`)
    /// and to no other (`"a"` to `number`). Deciding either reads nothing
    /// and cannot re-enter itself — the checker's `isSimpleTypeRelatedTo`
    /// answers both from the two types' flags. So they are decided before
    /// the reentry intercept, the memo and the cold build, whose query
    /// machinery a guard filtering a wide literal union otherwise paid twice
    /// per remaining arm, and a template capture checked against its implied
    /// `string` constraint once per capture. The operands' file roots are
    /// deposited as the cold build's read would record them. `None` for any
    /// other pair — a primitive against a literal, and a literal against a
    /// primitive under [`RelationKind::Identity`], whose structural axis the
    /// relation leaves undecided, included — and while an inference session
    /// collects (its candidate bookkeeping runs the ordinary path).
    fn literal_pair_relation(&self, key: &RelateMemoKey) -> Option<RelationStep> {
        self.literal_pair_relation_of(key.source, key.target, key.relation)
    }

    /// [`Self::literal_pair_relation`] over a node pair, decided before a
    /// relation key is built for it: a literal pair needs neither the
    /// relation environment nor the pair's carrier unwrapping the key
    /// derives, both paid per remaining arm of a guard over a wide
    /// literal union.
    fn literal_pair_relation_of(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        relation: RelationKind,
    ) -> Option<RelationStep> {
        if self.dispatch_txn.borrow().active_session().is_some() {
            return None;
        }
        let graph = self.graph();
        let related = match (
            graph.node_data(source).as_deref(),
            graph.node_data(target).as_deref(),
        ) {
            (Some(SemanticNodeData::Literal(source)), Some(SemanticNodeData::Literal(target))) => {
                source == target
            }
            (
                Some(SemanticNodeData::Literal(literal)),
                Some(SemanticNodeData::Primitive(primitive)),
            ) if relation != RelationKind::Identity && holds_literals(*primitive) => {
                literal_primitive(literal) == *primitive
            }
            _ => return None,
        };
        self.deposit_operand_self_roots(&self.observed_self_roots_from_nodes([source, target]));
        Some(if related {
            RelationStep::Assignable {
                bindings: Arc::from(Vec::<InferBinding>::new().into_boxed_slice()),
            }
        } else {
            RelationStep::NotAssignable
        })
    }

    /// A literal related to a literal-only union is decided without a
    /// relation frame or memo entry of its own, as a literal pair is: a
    /// distributive conditional over a wide literal union asks it once per
    /// member. A memoized answer for the pair is replayed first, paying its
    /// receipt, so a pair asked again in a later operation does not rebuild
    /// the index; otherwise the union's operation-scoped membership index
    /// ([`Self::literal_members_in_union`]) answers, its lookup depositing
    /// the roots it inspected and consuming the index's receipt in the asking
    /// build. The pair takes this path whenever its operands are these
    /// shapes, never according to what an earlier read prepared. Any other
    /// pair, a pair asked inside an open relation chain, an open inference
    /// session and a preparation the connected demand refuses take the
    /// relation authority's ordinary path, whose frame records that
    /// refusal.
    fn literal_union_membership_of(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<RelationStep> {
        if self.relation_session_active() {
            return None;
        }
        // A pair asked while a relation frame is on top joins that frame's
        // chain: the ordinary path weighs it against the chain's overflow,
        // depth and comparison limits, which can answer false where
        // membership answers true. Only a pair that starts a chain of its
        // own skips the relation.
        if self.current_relation_chain().is_some() {
            return None;
        }
        // Only these shapes may skip the relation: the guard also keeps
        // every other pair from building a memo key here.
        let graph = self.graph();
        if !matches!(
            (
                graph.node_data(source).as_deref(),
                graph.node_data(target).as_deref(),
            ),
            (
                Some(SemanticNodeData::Literal(_)),
                Some(SemanticNodeData::Union(_))
            )
        ) {
            return None;
        }
        let key = self.relate_key_for(source, target);
        // A pair already open lower on the obligation stack is the
        // relation's coinductive assumption, never a membership verdict.
        let reentered = self
            .dispatch_txn
            .borrow()
            .reentry()
            .find(&ObligationIdentity::Relate {
                key: key.clone(),
                occurrence: InferenceOccurrence::ARGUMENT_COVARIANT,
            })
            .is_some();
        if reentered {
            return None;
        }
        if let Some(step) = self.relation_warm_step(&key, false) {
            return Some(step);
        }
        match self.literal_members_in_union(
            &[source],
            target,
            &[],
            IndexPreparation::AheadOfRelation,
        )? {
            Ok(RelationResult::Assignable { bindings }) => {
                Some(RelationStep::Assignable { bindings })
            }
            Ok(RelationResult::NotAssignable) => Some(RelationStep::NotAssignable),
            Ok(RelationResult::Unknown) | Err(_) => None,
        }
    }

    pub(super) fn relation_redischarge_active(&self) -> bool {
        self.dispatch_txn
            .borrow()
            .relation
            .redischarge_occurrence
            .is_some()
    }

    /// Producer body used only by the `SemanticQueryApi::execute(Relate)`
    /// redischarge branch. It deliberately runs inline and every frame opened
    /// under the transient redischarge context is ReturnOnly.
    pub(super) fn execute_relate_redischarge_from_api(
        &self,
        key: RelateMemoKey,
    ) -> QueryResult<SemanticQueryValue> {
        if self.relation_key_with_inference(key.clone()) != key {
            return QueryResult::Error(QueryError::Miss);
        }
        let occurrence = self
            .dispatch_txn
            .borrow()
            .relation
            .redischarge_occurrence
            .map(|(_, occurrence)| occurrence)
            .unwrap_or(InferenceOccurrence::ARGUMENT_COVARIANT);
        let step = self.execute_relate_inline(key.clone(), occurrence);
        let payload = match step {
            RelationStep::Assignable { bindings } => {
                #[cfg(feature = "semantic-observe")]
                self.record_relation_explanation(|| RelationExplanation::Assignable {
                    pair: self.lease_relate_pair(&key),
                });
                self.relation_payload(RelationOutcome::Assignable, bindings)
            }
            RelationStep::NotAssignable => {
                #[cfg(feature = "semantic-observe")]
                self.record_relation_explanation(|| RelationExplanation::NotAssignable {
                    pair: self.lease_relate_pair(&key),
                });
                self.relation_payload(
                    RelationOutcome::NotAssignable,
                    Arc::from(Vec::<InferBinding>::new().into_boxed_slice()),
                )
            }
            RelationStep::BudgetExceeded(cap) => {
                #[cfg(feature = "semantic-observe")]
                self.record_relation_explanation(|| RelationExplanation::BudgetExceeded { cap });
                self.relation_payload(
                    RelationOutcome::BudgetExceeded(cap.kind),
                    Arc::from(Vec::<InferBinding>::new().into_boxed_slice()),
                )
            }
            RelationStep::Unknown | RelationStep::Assumed(_) => {
                return QueryResult::Error(QueryError::Miss);
            }
        };
        QueryResult::Value(SemanticQueryValue::Relation(payload))
    }

    /// The machinery ROOT path: the full family singleflight
    /// (`execute(Relate)` → warm fast path / cross-thread join / traced
    /// cold build / publish). After a published cold build, drain the
    /// SCC-closed member batch onto the root's SCC-union carrier (design
    /// §2.3 step 4 R-a batched admission).
    fn execute_relate_root(&self, key: RelateMemoKey) -> RelationStep {
        // The relation authority's own root reads its family in place, its
        // root computation driven where it stands: relations are this
        // engine's hottest root, and a drive per root would cost more than
        // the reads it could suspend at. A relation root polled or read
        // through the query entry outside any drive is a frame instead.
        let mut publication = None;
        let read = self.execute_via_cold_build_helper_capturing_publication(
            key.to_query_key(),
            &mut publication,
        );
        let step = match read.value {
            QueryResult::Value(SemanticQueryValue::Relation(payload)) => {
                relation_step_from_payload(&payload)
            }
            // An undecided judgement surfaces `Error(Miss)` — loud, never a
            // fallback, never admitted.
            _ => RelationStep::Unknown,
        };
        if let Some(publication) = publication {
            #[cfg(any(test, feature = "test-support"))]
            self.graph().wait_relation_root_pre_member_drain_gate();
            self.relation_drain_completed_members(&key, &publication);
        } else {
            // ReturnOnly exit (poisoned SCC / budget / undecided): the
            // deferred batch releases WITHOUT publish — no entry, no fact
            // signature, no backfill, no reverse-index metadata.
            self.relation_abort_completed_members();
        }
        step
    }

    /// Binding roots carry transient candidate deposits and therefore cannot
    /// join another transaction's in-flight inference session. Completed
    /// payloads are still eligible for the explicit warm read in
    /// `execute_relate_with_occurrence`; this policy controls only the cold
    /// build after that read misses.
    #[cfg(any(test, feature = "test-support"))]
    pub fn relate_root_uses_family_singleflight(key: &RelateMemoKey) -> bool {
        key.inference_context.is_none()
    }

    /// A nested sub-relation's INLINE cold compute: push a frame, run the
    /// reducer, close the frame through the SCC discharge. The publish is
    /// NEVER direct — it is batched at this frame's SCC close and drained
    /// by the machinery root onto the SCC-union carrier.
    fn execute_relate_inline(
        &self,
        key: RelateMemoKey,
        occurrence: InferenceOccurrence,
    ) -> RelationStep {
        let idx = self.relation_frame_open(&key, occurrence);
        let mut bindings: Vec<InferBinding> = Vec::new();
        let verdict = self.reduce_relation(&key, &mut bindings);
        self.relation_frame_close(idx, verdict, bindings)
    }

    /// The family cold-build arm (the `execute(Relate)` reducer). Runs the
    /// root frame and maps the close onto the admission boundary: decided
    /// binary ⇒ publish; `BudgetExceeded` ⇒ public value, suppressed
    /// admission; undecided ⇒ `Error(Miss)`, never admitted.
    pub(super) fn build_relate(
        &self,
        key: &RelateMemoKey,
    ) -> crate::project_semantic_dispatch::walk::QueryBuildOutput<SemanticQueryValue> {
        // The root computation a frame of the continuation runtime drives,
        // driven in place.
        use super::helper_continuation::{HelperDrive, HelperStep, RelationRead};
        let mut read = RelationRead::root(key.clone());
        match self.advance_relation_root(&mut read, None, HelperDrive::InPlace) {
            HelperStep::Done(output) => *output,
            HelperStep::Request(_) => unreachable!("an in-place relation root makes no request"),
        }
    }

    /// The first stage of the machinery root's build: the key validated and
    /// its root obligation frame opened. The frame stays open, owned by the
    /// returned build, until [`Self::finish_relate_build`] closes it or
    /// [`Self::abandon_relate_build`] releases it, so a root frame of the
    /// continuation runtime holds the relation's obligation across the reads
    /// it waits on before it reduces. `Err` is the refusal of a raw key whose
    /// inference context is not the target pattern's.
    pub(super) fn begin_relate_build(
        &self,
        key: &RelateMemoKey,
    ) -> Result<
        RelateRootBuild,
        Box<crate::project_semantic_dispatch::walk::QueryBuildOutput<SemanticQueryValue>>,
    > {
        verter_audit::attribute_scope!(RelationDecide);
        let fence = self.project_generation_signature();
        // A raw `SemanticQueryKey::Relate` can enter the family dispatcher
        // without passing through `execute_relate`. Refuse any such key whose
        // supplied inference context does not equal the target pattern's
        // immutable setup projection. Otherwise release builds could execute
        // one session setup while admitting under another fingerprint.
        if self.relation_key_with_inference(key.clone()) != *key {
            let mut output: crate::project_semantic_dispatch::walk::QueryBuildOutput<
                SemanticQueryValue,
            > = (QueryResult::Error(QueryError::Miss), fence).into();
            output.cache_suppress = true;
            return Err(Box::new(output));
        }
        let idx = self.relation_frame_open(key, InferenceOccurrence::ARGUMENT_COVARIANT);
        self.graph().record_relation_root_opened();
        Ok(RelateRootBuild {
            key: key.clone(),
            idx,
            fence,
            bindings: Vec::new(),
            reduced: None,
            at_dispatch: false,
        })
    }

    /// The reduction of a machinery root's pair up to its structural
    /// dispatch, under the root frame its first stage opened: `true` when
    /// the pair is left to the dispatch, whose first reads unwrap both
    /// operands; `false` when an earlier step decided it.
    pub(super) fn reduce_relate_build_before_dispatch(&self, build: &mut RelateRootBuild) -> bool {
        verter_audit::attribute_scope!(RelationDecide);
        match self.reduce_relation_before_dispatch(&build.key, &mut build.bindings) {
            ControlFlow::Break(verdict) => {
                build.reduced = Some(verdict);
                false
            }
            ControlFlow::Continue(()) => {
                build.reduced = None;
                build.at_dispatch = true;
                true
            }
        }
    }

    /// The structural dispatch of a machinery root's pair on a frame whose
    /// needs run `depth` deep, its reduction standing at that dispatch
    /// ([`Self::reduce_relate_build_before_dispatch`]): `dispatch` is the
    /// one an earlier step stopped, entered with `delivery`, else it
    /// begins. A sub-relation that must wait on a read stops it, the root
    /// frame and every frame the dispatch opened kept open; done, the build
    /// finishes ([`Self::finish_relate_build`]) with its verdict.
    pub(super) fn advance_relate_build_dispatch(
        &self,
        mut build: Box<RelateRootBuild>,
        dispatch: Option<Box<RelationDispatch>>,
        delivery: Option<HelperDelivery>,
        depth: u32,
    ) -> RootDispatch {
        verter_audit::attribute_scope!(RelationDecide);
        verter_debug_assert!(build.at_dispatch, "a root dispatches once it stands at it");
        let (source, target, arm) = (
            build.key.source,
            build.key.target,
            build.key.policy.intersection_target_arm,
        );
        let mut dispatch = match dispatch {
            Some(dispatch) => dispatch,
            None => match self.begin_relation_dispatch(source, target, &mut build.bindings, arm) {
                ControlFlow::Break(verdict) => {
                    build.reduced = Some(verdict);
                    return RootDispatch::Finished(Box::new(self.finish_relate_build(*build)));
                }
                ControlFlow::Continue(dispatch) => dispatch,
            },
        };
        match self.advance_relation_dispatch(&mut dispatch, delivery, &mut build.bindings, depth) {
            HelperStep::Done(verdict) => {
                build.reduced = Some(verdict);
                RootDispatch::Finished(Box::new(self.finish_relate_build(*build)))
            }
            HelperStep::Request(request) => RootDispatch::Held {
                build,
                dispatch,
                request,
            },
        }
    }

    /// Release a machinery root's build abandoned before it reduced: its
    /// root obligation frame closes undecided, publishing nothing, and the
    /// members no publication will drain are aborted.
    pub(super) fn abandon_relate_build(&self, build: RelateRootBuild) {
        let _ = self.relation_frame_close_root(build.idx, RelationResult::Unknown, Vec::new());
        self.relation_abort_completed_members();
    }

    /// The reduction stage of the machinery root's build: the pair reduced
    /// under the root frame the first stage opened, the frame closed, and the
    /// close mapped onto the admission boundary.
    pub(super) fn finish_relate_build(
        &self,
        build: RelateRootBuild,
    ) -> crate::project_semantic_dispatch::walk::QueryBuildOutput<SemanticQueryValue> {
        verter_audit::attribute_scope!(RelationDecide);
        let RelateRootBuild {
            key,
            idx,
            fence,
            mut bindings,
            reduced,
            at_dispatch,
        } = build;
        let key = &key;
        let verdict = match (reduced, at_dispatch) {
            (Some(verdict), _) => verdict,
            (None, true) => self.reduce_relation_with_dispatch(key, &mut bindings),
            (None, false) => self.reduce_relation(key, &mut bindings),
        };
        #[cfg(any(test, feature = "test-support"))]
        self.inject_unproven_flow_member_for_tests(idx);
        let root_refused = self
            .dispatch_txn
            .borrow()
            .reentry()
            .frame(idx)
            .and_then(super::dispatch_txn::ObligationFrame::relation)
            .is_some_and(|state| state.chain.base == idx && state.chain.overflowed);
        match self.relation_frame_close_root(idx, verdict, bindings) {
            RootClose::Decided(payload) => {
                let observed_self_roots = self.relation_completed_publication_roots(key);
                // Only this pair's explicit false recovery supplies a bounded
                // interpretation. Inherited refusals and unproven mixed
                // component verdicts carry no recovery authority.
                let recovered = root_refused
                    && payload.outcome == RelationOutcome::NotAssignable
                    && self.build_local_taint.borrow().last().is_some_and(|frame| {
                        frame.operation_refusals.iter().any(|refusal| {
                            matches!(refusal,
                            super::walk::ShallowDiagnostic::RelationTooComplex { source, target }
                                if *source == key.source && *target == key.target)
                        })
                    });
                let mut output = crate::project_semantic_dispatch::walk::QueryBuildOutput::from((
                    QueryResult::Value(SemanticQueryValue::Relation(payload)),
                    fence,
                ))
                .with_observed_self_roots(observed_self_roots);
                if recovered {
                    output.approximation =
                        Some(super::projection_fact::ProjectionInterpretation::CheckerRecovery);
                }
                output
            }
            RootClose::DecidedReturnOnly(payload) => {
                let observed_self_roots =
                    self.observed_self_roots_from_nodes([key.source, key.target]);
                let mut output: crate::project_semantic_dispatch::walk::QueryBuildOutput<
                    SemanticQueryValue,
                > = (
                    QueryResult::Value(SemanticQueryValue::Relation(payload)),
                    fence,
                )
                    .into();
                // ReturnOnly-but-public: the verdict was computed around a
                // mixed component whose flow members finalized UNPROVEN —
                // the value flows to the caller, the memo refuses
                // admission (no warm entry, no fact signature, no
                // reverse-index metadata), and the frame close already
                // marked the request partial.
                output.cache_suppress = true;
                output.observed_self_roots = observed_self_roots;
                output
            }
            RootClose::BudgetExceeded(payload) => {
                let observed_self_roots =
                    self.observed_self_roots_from_nodes([key.source, key.target]);
                let mut output: crate::project_semantic_dispatch::walk::QueryBuildOutput<
                    SemanticQueryValue,
                > = (
                    QueryResult::Value(SemanticQueryValue::Relation(payload)),
                    fence,
                )
                    .into();
                // ReturnOnly-but-public: the value flows to the caller, the
                // memo refuses admission (no warm entry, no fact signature,
                // no reverse-index metadata).
                output.cache_suppress = true;
                output.observed_self_roots = observed_self_roots;
                output
            }
            RootClose::Undecided => (QueryResult::Error(QueryError::Miss), fence).into(),
        }
    }

    // ──────────────────────────────────────────────────────────────────
    // Frames, sessions, and the SCC discharge
    // ──────────────────────────────────────────────────────────────────

    /// Push a reentry frame for `key`, opening an inference session when
    /// the key carries a fingerprint and no session is active (a binding
    /// root). Also snapshots the strict configuration at the root push.
    fn relation_frame_open(&self, key: &RelateMemoKey, occurrence: InferenceOccurrence) -> usize {
        #[cfg(any(test, feature = "test-support"))]
        self.binding
            .observers
            .forcing
            .relation_frames
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // Snapshot the strict config + pattern BEFORE taking the borrow —
        // `relation_pattern_info` re-borrows the transaction (its
        // per-target cache lives there).
        let strict = self.relation_strict_config();
        let redischarge = self.relation_redischarge_active();
        let wants_inline_flight = !redischarge
            && key.inference_context.is_none()
            && !self.dispatch_txn.borrow().obligations.decides_root();
        let inline_flight = wants_inline_flight
            .then(|| self.graph().begin_inline_relation_flight(key))
            .flatten();
        let wants_session = key.inference_context.is_some()
            && self.dispatch_txn.borrow().active_session().is_none();
        let pattern = if wants_session {
            self.relation_pattern_info(key.target)
        } else {
            None
        };
        // A variance measurement is a relation of its own: it starts a chain.
        let starts_inference_walk = {
            let txn = self.dispatch_txn.borrow();
            txn.active_session().is_some_and(|session| {
                session.context_key().verdict_use
                    == crate::semantic_query::InferenceVerdictUse::CandidatesOnly
                    && txn.reentry().depth() == session.opened_at_depth
            })
        };
        let parent_chain =
            if self.relation_key_is_variance_measurement(key) || starts_inference_walk {
                None
            } else {
                self.current_relation_chain()
            };
        let mut txn = self.dispatch_txn.borrow_mut();
        if txn.reentry().nearest_relate().is_none() {
            // Re-snapshot at every relation ROOT so the behavioral branch
            // and the key's strict fold can never diverge (the key reads
            // the live config; the reducer reads this snapshot).
            txn.relation.strict = Some(strict);
        }
        let watermark = txn.obligations.pending().pending_len();
        let idx = txn
            .reentry_mut()
            .push_relate(key.clone(), occurrence, watermark);
        #[cfg(any(test, feature = "test-support"))]
        MOST_OPEN_FRAMES.with(|most| most.set(most.get().max(idx + 1)));
        txn.note_inline_flight(idx, inline_flight);
        // A relation frame with no relation frame below it starts a chain —
        // one check — whose comparisons count from zero; a chain at or above
        // this index has closed.
        if parent_chain.is_none() {
            let counts = &mut txn.relation.chain_comparisons;
            counts.retain(|(base, _)| *base < idx);
            counts.push((idx, Default::default()));
            let maybe_keys = &mut txn.relation.chain_maybe_keys;
            maybe_keys.retain(|(base, _)| *base < idx);
            maybe_keys.push((idx, Default::default()));
        }
        if let Some(state) = txn
            .reentry_mut()
            .frame_mut_for_update(idx)
            .and_then(super::dispatch_txn::ObligationFrame::relation_mut)
        {
            let opened_at = parent_chain.as_ref().map_or(0, |chain| chain.depth);
            state.chain = super::dispatch_txn::RelationChainPosition {
                base: parent_chain.as_ref().map_or(idx, |chain| chain.base),
                depth: opened_at,
                counted: false,
                overflowed: false,
                expanding: parent_chain.as_ref().map_or(0, |chain| chain.expanding),
                identities: [None, None],
                opened_at,
                recursion: super::dispatch_txn::RelationRecursionUse {
                    reached: opened_at,
                    ..Default::default()
                },
            };
        }
        // A collector can change a verdict without writing candidates. Keep
        // such answers out of the pure key, while preserving admission under
        // existing inference keys. A binding root opens its collector below;
        // independent pairs arrive behind the binding barrier.
        if redischarge
            || (key.relation == RelationKind::Assignable
                && key.inference_context.is_none()
                && txn.active_session().is_some())
            || key.inference_context.as_ref().is_some_and(|context| {
                context.verdict_use == crate::semantic_query::InferenceVerdictUse::CandidatesOnly
            })
        {
            txn.note_session_delta_range(idx, idx + 1);
        }
        if wants_session {
            if let Some(pattern) = pattern {
                let session_id = txn.push_collecting_session(pattern.setup);
                // Both identities come from the same immutable setup value;
                // candidate collection cannot make them diverge.
                verter_debug_assert_eq!(
                    txn.relation
                        .sessions
                        .last()
                        .map(InferenceSession::context_key),
                    key.inference_context.as_ref(),
                    "the opened session must retain the relation key's frozen inference setup"
                );
                txn.note_opened_session(idx, session_id);
            }
        }
        #[cfg(any(test, feature = "test-support"))]
        if crate::engine_test_knobs::relation_shadow_running() {
            txn.note_session_delta_range(idx, idx + 1);
        }
        idx
    }

    /// Close an INLINE frame: stage and commit an owned relation session,
    /// classify the pop (SCC-root vs provisional member), and run the SCC
    /// discharge at the root. Returns the caller-return step (PROVISIONAL
    /// for an unpublished member — never itself the published payload).
    fn relation_frame_close(
        &self,
        idx: usize,
        verdict: RelationResult,
        bindings: Vec<InferBinding>,
    ) -> RelationStep {
        match self.relation_frame_pop(idx, verdict, bindings, false) {
            FramePop::Provisional(step) => step,
            FramePop::RootClose(close) => {
                // Poison surfaces (budget / undecided) reach the inline
                // caller as steps; a decided inline SCC root returned
                // through the provisional path above.
                match close {
                    RootClose::Decided(payload) => relation_step_from_payload(&payload),
                    RootClose::DecidedReturnOnly(payload) => relation_step_from_payload(&payload),
                    RootClose::BudgetExceeded(payload) => relation_step_from_payload(&payload),
                    RootClose::Undecided => RelationStep::Unknown,
                }
            }
        }
    }

    /// Close the machinery ROOT frame (same pop machinery, plus the
    /// public-outcome mapping).
    fn relation_frame_close_root(
        &self,
        idx: usize,
        verdict: RelationResult,
        bindings: Vec<InferBinding>,
    ) -> RootClose {
        match self.relation_frame_pop(idx, verdict, bindings, true) {
            FramePop::RootClose(close) => close,
            FramePop::Provisional(_) => unreachable!(
                "the machinery root frame is always its SCC's root: the stack is \
                 empty below it, so no open assumption can target a deeper frame"
            ),
        }
    }

    /// The shared frame-pop + SCC-discharge engine. On a non-root pop the
    /// member defers PROVISIONALLY to the ledger and returns its
    /// caller-return step; on an SCC-root pop the whole component
    /// discharges (design §2.3 steps 3–4). `machinery_root` distinguishes
    /// the family singleflight's root frame (its payload returns as the
    /// build output) from an inline SCC root (its payload batch-publishes
    /// with the SCC drain).
    fn relation_frame_pop(
        &self,
        idx: usize,
        verdict: RelationResult,
        bindings: Vec<InferBinding>,
        machinery_root: bool,
    ) -> FramePop {
        // Session fixation: a binding root's session closes at the frame's
        // pop — after EVERY member's candidates have deposited (the
        // session's opener is the outermost frame of its deposits). A
        // budget edge inside the session ABANDONS it (design admission
        // row 8 — budget-exceeded abandon ⇒ ReturnOnly).
        let (popped, self_cycle) = {
            let mut txn = self.dispatch_txn.borrow_mut();
            let popped = txn.reentry_mut().pop();
            let self_cycle = popped.assumption_targets.contains(&idx);
            (popped, self_cycle)
        };
        // The popped frame is always a RELATION frame on this code path:
        // unpack its tagged identity and domain state into the relation
        // close's local shape.
        let (frame_key, frame_occurrence) = {
            let (key, occurrence) = popped.identity.expect_relate();
            (key.clone(), occurrence)
        };
        let budget_cap = popped.budget_cap;
        let min_open_target = popped.min_open_target;
        let pending_watermark = popped.pending_watermark;
        let self_assumptive = !popped.assumption_targets.is_empty();
        let RelationFrameState {
            session_delta,
            opened_session,
            inline_flight,
            chain,
        } = match popped.domain {
            ObligationFrameDomain::Relate(state) => state,
            ObligationFrameDomain::FlowReturn(_) | ObligationFrameDomain::ResolveCall(_) => {
                unreachable!("a relation code path pops a relation frame")
            }
        };
        let recursion = self.close_relation_recursion(idx, &chain);
        self.close_relation_unreliable(idx, &frame_key, recursion.footprint.unreliable);
        // A pair inside the check that held on a `Maybe`, with no inference
        // session of its own, joins the check's `maybeKeys`.
        if recursion.context_dependent
            && chain.base < idx
            && opened_session.is_none()
            && !session_delta
            && bindings.is_empty()
            && matches!(verdict, RelationResult::Assignable { .. })
        {
            let mut txn = self.dispatch_txn.borrow_mut();
            if let Some((_, keys)) = txn
                .relation
                .chain_maybe_keys
                .iter_mut()
                .rev()
                .find(|(base, _)| *base == chain.base)
            {
                keys.insert(frame_key.clone());
            }
        }
        let mut session_bindings: Option<Arc<[InferBinding]>> = None;
        let mut session_abandoned = false;
        if let Some(sid) = opened_session {
            let mut txn = self.dispatch_txn.borrow_mut();
            if let Some(position) = txn.relation.session_position(sid) {
                if budget_cap.is_some() {
                    txn.relation.sessions[position].abandon();
                    session_abandoned = true;
                } else {
                    let combine = |nodes: &[SemanticNodeId], variance: VariancePhase| {
                        self.relation_combine_candidates(nodes, variance)
                    };
                    let mut session = txn.relation.sessions.remove(position);
                    let fixed = session.stage_fixation(combine);
                    let committed = session.commit_completed();
                    let state = session.state;
                    txn.relation.sessions.insert(position, session);
                    match state {
                        InferenceSessionState::CommittedDeterministic => {
                            verter_debug_assert!(
                                committed,
                                "relation fixation commits at its safe pop"
                            );
                            session_bindings = fixed;
                        }
                        InferenceSessionState::Abandoned => session_abandoned = true,
                        InferenceSessionState::Collecting
                        | InferenceSessionState::StagedDeterministic => unreachable!(
                            "relation fixation stages and commits before the frame closes"
                        ),
                    }
                }
            }
        }
        let pending = pending_verdict_of(&verdict, &budget_cap, &mut session_bindings, bindings);
        let is_scc_root = match min_open_target {
            None => true,
            Some(target) => target >= idx,
        };
        if !is_scc_root {
            // PROVISIONAL member: defer to the ledger, propagate the still-
            // open lowlink to the parent, and return the caller-return
            // step. NEVER publishes here. A binding member additionally
            // records into its session's `SessionAdmissionLedger` (design
            // §2.3 step 4 — it admits only at its session's close, drained
            // at the SCC's batched-publish instant below).
            let step = relation_step_from_pending(&pending);
            let mut txn = self.dispatch_txn.borrow_mut();
            txn.obligations.propagate_lowlink(min_open_target);
            if let Some(sid) = opened_session {
                txn.relation.session_admission.defer(sid, frame_key.clone());
            }
            txn.obligations.pending_mut().deposit(PendingObligation {
                identity: ObligationIdentity::Relate {
                    key: frame_key.clone(),
                    occurrence: frame_occurrence,
                },
                domain: PendingObligationDomain::Relate(RelationPendingState {
                    verdict: pending,
                    session_delta,
                    opened_session,
                    inline_flight,
                    recursion,
                }),
            });
            return FramePop::Provisional(step);
        }

        // ── SCC close at this root (design §2.3 step 3) ──────────────
        // Drain by the frame's push-time watermark, NEVER by stack index —
        // indices recycle after pops, and a recycled index would let this
        // close steal a pending member of a still-open outer SCC (which
        // would then publish a stale provisional verdict).
        let mut flow_members: Vec<DrainedFlowReturnMember> = Vec::new();
        let mut members: Vec<DrainedRelationMember> = Vec::new();
        let mut call_members: Vec<(
            crate::semantic_query::ResolveCallKey,
            ResolveCallPendingState,
        )> = Vec::new();
        for member in self
            .dispatch_txn
            .borrow_mut()
            .obligations
            .pending_mut()
            .drain_scc(pending_watermark)
        {
            match member.domain {
                PendingObligationDomain::Relate(state) => {
                    let (key, occurrence) = member.identity.expect_relate();
                    members.push(DrainedRelationMember {
                        key: key.clone(),
                        occurrence,
                        verdict: state.verdict,
                        session_delta: state.session_delta,
                        opened_session: state.opened_session,
                        inline_flight: state.inline_flight,
                        recursion: state.recursion,
                    });
                }
                PendingObligationDomain::FlowReturn(state) => {
                    let key = member
                        .identity
                        .as_flow_return()
                        .expect("flow-return pending member carries a flow identity")
                        .clone();
                    flow_members.push(DrainedFlowReturnMember {
                        key,
                        outcome: state.outcome,
                        plan_refusal: state.plan_refusal,
                        inline_flight: state.inline_flight,
                        holds: state.holds,
                        self_roots: state.self_roots,
                        materialized: state.materialized,
                        fresh_seed: state.fresh_seed,
                        flow_demand: state.flow_demand,
                        discharge: state.discharge,
                        provenance: state.provenance,
                    });
                }
                PendingObligationDomain::ResolveCall(state) => {
                    let state = *state;
                    let key = member
                        .identity
                        .as_resolve_call()
                        .expect("call pending member carries a call identity")
                        .clone();
                    call_members.push((key, state));
                }
            }
        }
        let cyclic = !members.is_empty()
            || !flow_members.is_empty()
            || !call_members.is_empty()
            || self_cycle;

        // Row 3 batched poison: ANY Unknown / budget / abandoned-session
        // edge anywhere in the component routes the WHOLE SCC through
        // ReturnOnly — nothing publishes.
        let budget_cap = budget_cap.or_else(|| {
            members.iter().find_map(|m| match &m.verdict {
                PendingVerdict::BudgetExceeded(cap) => Some(*cap),
                _ => None,
            })
        });
        // The mixed component discharges to ONE joint fixed point: the
        // flow members' callee-clause transfer / empty-cycle resurrection
        // and the call members' replay + return equation iterate against
        // each other's current values until neither moves — either
        // refusing poisons the whole component exactly like a degraded
        // flow member.
        let initial_substitution: ProvisionalSubstitution = std::iter::once((
            ObligationIdentity::Relate {
                key: frame_key.clone(),
                occurrence: frame_occurrence,
            },
            ProvisionalVerdict::Relate(relation_step_from_pending(&pending)),
        ))
        .chain(members.iter().map(|member| {
            (
                ObligationIdentity::Relate {
                    key: member.key.clone(),
                    occurrence: member.occurrence,
                },
                ProvisionalVerdict::Relate(relation_step_from_pending(&member.verdict)),
            )
        }))
        .collect();
        // A degraded flow member AFTER the joint discharge poisons the
        // WHOLE tagged component (atomic admission: nothing publishes,
        // every flight aborts). The check runs post-discharge because the
        // fixed point resurrects hold-only empty cycles — poisoning on
        // the pre-discharge outcome condemns members the close recovers.
        let (_prefix_outcomes, call_results, flow_convergence) = match self
            .discharge_mixed_component_to_fixed_point(
                Vec::new(),
                &mut flow_members,
                &mut call_members,
                &initial_substitution,
            ) {
            Ok(ok) => ok,
            Err(failure) => {
                self.abort_inline_flight(inline_flight.as_ref());
                for member in &members {
                    self.abort_inline_flight(member.inline_flight.as_ref());
                }
                self.flow_return_abort_drained_flights(&flow_members);
                for (_, member) in &call_members {
                    self.abort_inline_flight(member.inline_flight.as_ref());
                    if let Some(session) = member.staged_session {
                        self.abandon_session(session);
                    }
                }
                // Record the component failure on every installed flow
                // demand (failure detection on the ledger — never an
                // admission decision).
                let flow_failure = match failure {
                    crate::semantic_query::ResolveCallFailure::Budget => {
                        crate::semantic_query::FlowReturnFailure::Budget(
                            verter_type_expr::facts::InferenceUnavailableReason::WorkBudgetExceeded,
                        )
                    }
                    _ => crate::semantic_query::FlowReturnFailure::Unresolved,
                };
                for member in &flow_members {
                    let _ = self.fail_flow_demand(member.flow_demand.as_ref(), flow_failure);
                }
                return FramePop::RootClose(match failure {
                    crate::semantic_query::ResolveCallFailure::Budget => {
                        #[cfg(feature = "semantic-observe")]
                        self.record_relation_explanation(|| RelationExplanation::BudgetExceeded {
                            cap: RecursionOrBudgetCap {
                                kind:
                                    crate::semantic_query::BudgetExceededKind::CallResolutionBudget,
                                limit: self.connected_trip_limit(),
                            },
                        });
                        RootClose::BudgetExceeded(self.relation_payload(
                            RelationOutcome::BudgetExceeded(
                                crate::semantic_query::BudgetExceededKind::CallResolutionBudget,
                            ),
                            Arc::from([]),
                        ))
                    }
                    _ => RootClose::Undecided,
                });
            }
        };
        // Any poison edge (a post-discharge flow no-value, an abandoned
        // session, a budget verdict anywhere, an Unknown) routes the
        // WHOLE SCC through ReturnOnly — nothing publishes, every flight
        // aborts. The flow check runs POST-discharge: the joint fixed
        // point resurrects hold-only empty cycles, so poisoning on the
        // pre-discharge outcome would condemn members the close recovers.
        let poisoned = flow_members
            .iter()
            .any(|member| matches!(member.outcome, FlowReturnPendingOutcome::NoValue { .. }))
            || session_abandoned
            || budget_cap.is_some()
            || matches!(
                pending,
                PendingVerdict::Unknown | PendingVerdict::BudgetExceeded(_)
            )
            || members.iter().any(|m| {
                matches!(
                    m.verdict,
                    PendingVerdict::Unknown | PendingVerdict::BudgetExceeded(_)
                )
            });
        if poisoned {
            self.abort_inline_flight(inline_flight.as_ref());
            for member in &members {
                self.abort_inline_flight(member.inline_flight.as_ref());
            }
            self.flow_return_abort_drained_flights(&flow_members);
            self.resolve_call_abort_drained_flights(&call_results);
            // Record the failure on every installed flow demand of the
            // component (failure detection on the ledger — never an
            // admission decision).
            for member in &flow_members {
                let failure = match &member.outcome {
                    FlowReturnPendingOutcome::NoValue { failure, .. } => *failure,
                    FlowReturnPendingOutcome::EvaluatedValue(_) => {
                        crate::semantic_query::FlowReturnFailure::Unresolved
                    }
                };
                let _ = self.fail_flow_demand(member.flow_demand.as_ref(), failure);
            }
            // Release WITHOUT publish (no entry / fact signature /
            // backfill / reverse-index metadata). The machinery root
            // surfaces the public `BudgetExceeded` payload when a budget
            // edge drove the poison.
            if let Some(cap) = budget_cap {
                #[cfg(feature = "semantic-observe")]
                self.record_relation_explanation(|| RelationExplanation::BudgetExceeded { cap });
                let payload = self.relation_payload(
                    RelationOutcome::BudgetExceeded(cap.kind),
                    Arc::from(Vec::<InferBinding>::new().into_boxed_slice()),
                );
                return FramePop::RootClose(RootClose::BudgetExceeded(payload));
            }
            return FramePop::RootClose(RootClose::Undecided);
        }

        match self.relation_discharge_and_route(
            machinery_root,
            Some((
                frame_key.clone(),
                frame_occurrence,
                pending,
                self_assumptive,
                session_delta,
                opened_session,
                inline_flight,
                recursion,
            )),
            members,
            flow_members,
            None,
            call_results,
            cyclic,
            &flow_convergence,
        ) {
            Ok(outcome) => {
                if outcome.flow_batch_unproven {
                    // The mixed equation consumed UNPROVEN flow-member
                    // values: the root's verdict still flows to the
                    // caller, but nothing composed over it may warm —
                    // the same funnel primitives the inline flow-root
                    // refusal folds (an answer composed around an
                    // unproven flow value must not warm).
                    // A member refused for a budget edge or a torn
                    // view faults consumers the contained unverified
                    // class does not reach: the root's own preparation
                    // being clean says nothing about why the batch was
                    // refused.
                    self.fold_cache_read_rails(
                        true,
                        true,
                        crate::semantic_query::PartialReasonSet::FLOW_RETURN_UNVERIFIED
                            .union(outcome.flow_batch_partial_reasons),
                    );
                    if let Some(step) = outcome.self_step {
                        return FramePop::Provisional(step);
                    }
                    return FramePop::RootClose(RootClose::DecidedReturnOnly(
                        outcome
                            .self_publish
                            .expect("the machinery root always produces its own payload"),
                    ));
                }
                if let Some(step) = outcome.self_step {
                    return FramePop::Provisional(step);
                }
                FramePop::RootClose(RootClose::Decided(
                    outcome
                        .self_publish
                        .expect("the machinery root always produces its own payload"),
                ))
            }
            Err(cap) => {
                // The component released WITHOUT publish (aborted session,
                // lost ledger member, non-stable redischarge, or a poisoned
                // relation member). The machinery root surfaces the public
                // `BudgetExceeded` payload when a budget edge drove it.
                if let Some(cap) = cap {
                    #[cfg(feature = "semantic-observe")]
                    self.record_relation_explanation(|| RelationExplanation::BudgetExceeded {
                        cap,
                    });
                    let payload = self.relation_payload(
                        RelationOutcome::BudgetExceeded(cap.kind),
                        Arc::from(Vec::<InferBinding>::new().into_boxed_slice()),
                    );
                    return FramePop::RootClose(RootClose::BudgetExceeded(payload));
                }
                FramePop::RootClose(RootClose::Undecided)
            }
        }
    }

    construction_ordinal_seam! {
        /// The relation-member half of a tagged SCC close (the generic
        /// coordinator's discharge step, design §2.3 steps 3–4): build the
        /// discharged set from the optional relation root plus the drained
        /// relation members, gate binding members on their session's drain,
        /// redischarge deepest-first/root-last against the ONE tagged
        /// provisional substitution table, and route every decided member —
        /// and every completed flow member — into the batched publish queue.
        ///
        /// `root_relation = None` is the FLOW-rooted shape: the close's root
        /// is a flow frame, so every relation member routes to the completed
        /// batch (no self publish, no self step) and the flow root publishes
        /// through its own family.
        ///
        /// Returns `Err(cap)` when the component releases WITHOUT publish
        /// (abandoned session, lost ledger member, non-stable redischarge, or
        /// a poisoned relation member); `cap` carries the budget edge when
        /// one drove the abort. The helper aborts every flight it owns; the
        /// caller aborts its own root flight.
        ///
        /// Flow members are proof-gated HERE: each drained flow member
        /// finalizes against its own installed demand (its typed discharge
        /// report applied centrally, the component's observed convergence
        /// replayed, the seal, the finalizer) and enters the publish queue
        /// ONLY with its own `CompleteFlowResult`. One unproven member refuses
        /// the WHOLE member batch — the torn-component rule — while the
        /// root's own admission is unaffected.
        #[allow(clippy::type_complexity)]
        fn relation_discharge_and_route(
            &self,
            machinery_root: bool,
            root_relation: Option<(
                RelateMemoKey,
                InferenceOccurrence,
                PendingVerdict,
                bool,
                bool,
                Option<super::dispatch_txn::SessionId>,
                Option<InlineMemberFlight>,
                super::dispatch_txn::ClosedRelationRecursion,
            )>,
            members: Vec<DrainedRelationMember>,
            flow_members: Vec<DrainedFlowReturnMember>,
            provisional_call_root: Option<(
                crate::semantic_query::ResolveCallKey,
                crate::semantic_query::ResolvedCallResult,
                Option<super::dispatch_txn::SessionId>,
            )>,
            call_members: Vec<(
                crate::semantic_query::ResolveCallKey,
                ResolveCallPendingState,
                crate::semantic_query::ResolvedCallResult,
            )>,
            cyclic: bool,
            flow_convergence: &super::dispatch_txn::flow_obligation_state::ObservedFlowConvergence,
        ) -> Result<RelationDischargeOutcome, Option<RecursionOrBudgetCap>> {
            // Discharge verdicts — a member recorded POSITIVE that consumed
            // assumptions re-discharges against the converged state when ANY
            // member closed NEGATIVE (the collapsed-back-edge case, design
            // §2.3 step 3); a non-stable re-discharge (a flip to Unknown)
            // releases the whole batch without publish. Each record carries
            // the member's session-delta flag (row 7: a session-local delta
            // never publishes) and its opened-session token (a binding
            // member admits only through its session's
            // `SessionAdmissionLedger` drain below).
            let any_negative = root_relation
                .as_ref()
                .is_some_and(|(_, _, pending, _, _, _, _, _)| {
                    matches!(pending, PendingVerdict::NotAssignable)
                })
                || members
                    .iter()
                    .any(|m| matches!(m.verdict, PendingVerdict::NotAssignable));
            let mut discharged: Vec<DischargedMember> = Vec::new();
            let mut recursion_uses: Vec<super::dispatch_txn::ClosedRelationRecursion> = Vec::new();
            if let Some((
                key,
                occurrence,
                pending,
                self_assumptive,
                session_delta,
                opened_session,
                flight,
                recursion,
            )) = root_relation
            {
                recursion_uses.push(recursion);
                if let Some(sid) = opened_session {
                    self.dispatch_txn
                        .borrow_mut()
                        .relation
                        .session_admission
                        .defer(sid, key.clone());
                }
                discharged.push((
                    key,
                    occurrence,
                    pending,
                    self_assumptive,
                    session_delta,
                    opened_session,
                    flight,
                ));
            }
            let has_relation_root = !discharged.is_empty();
            for member in members {
                recursion_uses.push(member.recursion);
                discharged.push((
                    member.key,
                    member.occurrence,
                    member.verdict,
                    true,
                    member.session_delta,
                    member.opened_session,
                    member.inline_flight,
                ));
            }
            let has_binding_member = discharged
                .iter()
                .any(|(key, _, _, _, _, opened_session, _)| {
                    opened_session.is_some() || key.inference_context.is_some()
                });
            let has_return_member =
                !flow_members.is_empty() || provisional_call_root.is_some() || !call_members.is_empty();
            // Re-discharge is an SCC-close operation. A redischarge itself
            // opens an ordinary acyclic frame; allowing a merely-negative
            // binding result to enter this branch again would recursively
            // redischarge forever.
            if cyclic && (any_negative || has_binding_member || has_return_member) {
                // A component that closes cyclic INSIDE a re-discharge met a
                // back-edge the substitution does not answer (a pair reached
                // again under another occurrence): re-discharging it would
                // open the same component again, without end. Its verdict is
                // not stable, so the batch is released without publish.
                if self.relation_redischarge_active() {
                    self.relation_abort_discharged_flights(&discharged);
                    self.flow_return_abort_drained_flights(&flow_members);
                    self.resolve_call_abort_drained_flights(&call_members);
                    return Err(None);
                }
                let mut substitution: ProvisionalSubstitution = discharged
                    .iter()
                    .map(|(key, occurrence, verdict, _, _, _, _)| {
                        (
                            ObligationIdentity::Relate {
                                key: key.clone(),
                                occurrence: *occurrence,
                            },
                            ProvisionalVerdict::Relate(relation_step_from_pending(verdict)),
                        )
                    })
                    .collect();
                substitution.extend(call_members.iter().map(|(key, _, result)| {
                    (
                        ObligationIdentity::ResolveCall(key.clone()),
                        ProvisionalVerdict::ResolveCall(result.clone()),
                    )
                }));
                substitution.extend(provisional_call_root.iter().map(|(key, result, _)| {
                    (
                        ObligationIdentity::ResolveCall(key.clone()),
                        ProvisionalVerdict::ResolveCall(result.clone()),
                    )
                }));
                // Bottom-up over the condensation: re-discharge the POSITIVE
                // assumption-consuming members DEEPEST-FIRST so a shallower
                // member re-runs against the FINAL deeper verdicts. Layout:
                // `discharged[0]` is the SCC root (shallowest) when there is
                // a relation root; `discharged[1..]` are the drained members
                // in POP order — deepest-popped first — so deepest-first is
                // positions `1..len` in order, with the root LAST. With no
                // relation root the drained members themselves already run
                // deepest-first and none is privileged. (The reversed scan
                // froze a shallow member against a stale provisional deep
                // `Assignable` before the deep member flipped on its
                // collapsed back-edge.)
                let order: Vec<usize> = if has_relation_root {
                    (1..discharged.len()).chain(std::iter::once(0)).collect()
                } else {
                    (0..discharged.len()).collect()
                };
                for position in order {
                    let (key, occurrence, verdict, assumptive, _, opened_session, _) =
                        &discharged[position];
                    let binding_member = opened_session.is_some() || key.inference_context.is_some();
                    let must_redischarge = if has_binding_member || has_return_member {
                        true
                    } else {
                        *assumptive && matches!(verdict, PendingVerdict::Assignable { .. })
                    };
                    if !binding_member && !must_redischarge {
                        continue;
                    }
                    let key = key.clone();
                    let occurrence = *occurrence;
                    let rerun = self.relation_redischarge(&key, occurrence, &substitution);
                    match rerun {
                        PendingVerdict::Unknown => {
                            // Non-stable re-discharge ⇒ release the whole batch
                            // WITHOUT publish (joiners recompute).
                            self.relation_abort_discharged_flights(&discharged);
                            self.flow_return_abort_drained_flights(&flow_members);
                            self.resolve_call_abort_drained_flights(&call_members);
                            return Err(None);
                        }
                        PendingVerdict::BudgetExceeded(cap) => {
                            self.relation_abort_discharged_flights(&discharged);
                            self.flow_return_abort_drained_flights(&flow_members);
                            self.resolve_call_abort_drained_flights(&call_members);
                            return Err(Some(cap));
                        }
                        stable => {
                            if (has_binding_member || has_return_member)
                                && !redischarge_is_stable(verdict, &stable)
                            {
                                // A binding SCC may publish only when every
                                // member retains its provisional polarity and the
                                // binding members retain their complete fixed
                                // binding snapshot. Pure non-binding SCCs instead
                                // converge bottom-up: a provisional positive may
                                // legitimately collapse to the final negative
                                // verdict carried by its dependency.
                                self.relation_abort_discharged_flights(&discharged);
                                self.flow_return_abort_drained_flights(&flow_members);
                                self.resolve_call_abort_drained_flights(&call_members);
                                return Err(None);
                            }
                            substitution.insert(
                                ObligationIdentity::Relate {
                                    key: key.clone(),
                                    occurrence,
                                },
                                ProvisionalVerdict::Relate(relation_step_from_pending(&stable)),
                            );
                            discharged[position].2 = stable;
                        }
                    }
                }
            }

            let deferred_relation_sessions = discharged
                .iter()
                .filter_map(|(key, _, _, _, _, opened_session, _)| {
                    opened_session.map(|session| (session, key.clone()))
                })
                .collect::<Vec<_>>();
            // Validate without consuming. From call-session commit through the
            // ledger drain and completed-member enqueue, no semantic work runs.
            let ledgers_ready = {
                let txn = self.dispatch_txn.borrow();
                deferred_relation_sessions.iter().all(|(session, key)| {
                    let session_ok = txn.relation.session(*session).is_some_and(|candidate| {
                        candidate.state == InferenceSessionState::CommittedDeterministic
                    });
                    session_ok && txn.relation.session_admission.contains(*session, key)
                })
            };
            if !ledgers_ready {
                self.relation_abort_discharged_flights(&discharged);
                self.flow_return_abort_drained_flights(&flow_members);
                self.resolve_call_abort_drained_flights(&call_members);
                return Err(None);
            }

            // Publish routing (design §2.3 step 4): decided members queue for
            // the root's batched publish onto the SCC-union carrier; a
            // session-local delta (row 7) never publishes.
            let footprints =
                Self::relation_publication_footprints(&recursion_uses, cyclic, has_relation_root);
            #[cfg(feature = "semantic-observe")]
            let cycle_members: Option<Arc<[super::relation_explanation::LeasedRelatePair]>> =
                (cyclic && self.relation_explanations_captured()).then(|| {
                    discharged
                        .iter()
                        .map(|(key, _, _, _, _, _, _)| self.lease_relate_pair(key))
                        .collect()
                });
            let mut self_publish: Option<RelationPayload> = None;
            let mut self_step: Option<RelationStep> = None;
            let mut completed: Vec<CompletedSccMember> = Vec::new();
            // The completed members whose answers are cold, by position.
            let mut settles: Vec<bool> = Vec::new();
            for (position, (key, _, verdict, _, session_delta, _, inline_flight)) in
                discharged.into_iter().enumerate()
            {
                let is_self = has_relation_root && position == 0;
                let mut payload = match &verdict {
                    PendingVerdict::Assignable { bindings } => {
                        #[cfg(feature = "semantic-observe")]
                        self.record_relation_explanation(|| match &cycle_members {
                            Some(members) => RelationExplanation::CoinductiveCycle {
                                pair: self.lease_relate_pair(&key),
                                members: Arc::clone(members),
                            },
                            None => RelationExplanation::Assignable {
                                pair: self.lease_relate_pair(&key),
                            },
                        });
                        self.relation_payload(RelationOutcome::Assignable, Arc::clone(bindings))
                    }
                    PendingVerdict::NotAssignable => {
                        #[cfg(feature = "semantic-observe")]
                        self.record_relation_explanation(|| RelationExplanation::NotAssignable {
                            pair: self.lease_relate_pair(&key),
                        });
                        self.relation_payload(
                            RelationOutcome::NotAssignable,
                            Arc::from(Vec::<InferBinding>::new().into_boxed_slice()),
                        )
                    }
                    PendingVerdict::Unknown | PendingVerdict::BudgetExceeded(_) => {
                        unreachable!("poisoned SCCs return before the publish routing")
                    }
                };
                payload.recursion = footprints[position].clone();
                if is_self {
                    if session_delta {
                        // Admission row 7: a session-local delta never
                        // publishes — the caller gets the computed step.
                        self.abort_inline_flight(inline_flight.as_ref());
                        self_step = Some(relation_step_from_payload(&payload));
                    } else if machinery_root {
                        // The machinery root publishes through the family
                        // singleflight (its build output IS this payload).
                        self_publish = Some(payload);
                    } else {
                        // An inline SCC root: its payload batch-publishes with
                        // the SCC (drained by the machinery root); the caller
                        // consumes the computed step.
                        self_step = Some(relation_step_from_payload(&payload));
                        settles.push(!recursion_uses[position].context_dependent);
                        self.observe_retained_reference_versions(
                            &crate::semantic_query::SemanticQueryValue::Relation(payload.clone()),
                        );
                        completed.push(CompletedSccMember {
                            key,
                            payload,
                            inline_flight,
                        }.held(self.graph().store()));
                    }
                } else if !session_delta {
                    settles.push(!recursion_uses[position].context_dependent);
                    self.observe_retained_reference_versions(
                        &crate::semantic_query::SemanticQueryValue::Relation(payload.clone()),
                    );
                    completed.push(CompletedSccMember {
                        key,
                        payload,
                        inline_flight,
                    }.held(self.graph().store()));
                } else {
                    self.abort_inline_flight(inline_flight.as_ref());
                }
            }
            // The call sessions commit before the flow members finalize: the
            // session state feeds this transaction's remaining work regardless
            // of how the flow members close.
            let staged_call_sessions = call_members
                .iter()
                .filter_map(|(_, state, _)| state.staged_session)
                .chain(
                    provisional_call_root
                        .iter()
                        .filter_map(|(_, _, session)| *session),
                )
                .collect::<Vec<_>>();
            if !self.commit_call_sessions(&staged_call_sessions) {
                for member in &completed {
                    self.abort_inline_flight(member.inline_flight.as_ref());
                }
                self.flow_return_abort_drained_flights(&flow_members);
                self.resolve_call_abort_drained_flights(&call_members);
                return Err(None);
            }
            // Proof-gate the flow members BEFORE anything queues: each member
            // finalizes against its OWN installed demand (its typed discharge
            // report applied centrally, the component's observed convergence
            // replayed, the seal, the finalizer) and enters the publish queue
            // ONLY with its own `CompleteFlowResult`. One unproven member
            // refuses the WHOLE member batch (the torn-component rule): every
            // member flight aborts, nothing queues, and the ROOT's outcome is
            // marked non-admissible too — the mixed equation consumed the
            // members' evaluated values, so the root's verdict may still flow
            // to the caller but must never warm (`ReturnOnly`).
            let mut proven_flow_members = Vec::with_capacity(flow_members.len());
            let mut flow_batch_unproven = false;
            let mut flow_batch_partial_reasons = crate::semantic_query::PartialReasonSet::default();
            for member in flow_members {
                // Read before the outcome moves: the cause survives the
                // member, because the close is where it is finally needed.
                let member_plan_refusal = member.plan_refusal;
                // The member's per-key substitution applies BEFORE its value
                // leaves the component: the pop substituted only the
                // caller-return clone, so the value channel, the finalizer's
                // proof, and the publish all carry the INSTANTIATED value —
                // exactly as the root's own close substitutes before it
                // finalizes.
                let outcome = match member.outcome {
                    FlowReturnPendingOutcome::EvaluatedValue(result) => {
                        // Per-key substitution, then the final idempotent
                        // pre-seal closure — the member's proof, the value
                        // channel and the batch publish all see the closed
                        // value — and the function-kind wrap materializes
                        // last, exactly as the root's own close orders it.
                        FlowReturnPendingOutcome::EvaluatedValue(self.materialize_flow_return_wrap(
                            self.close_flow_result_pre_seal(
                                self.apply_frame_key_substitution(&member.key, result),
                                member.key.context.policy.nullability,
                            ),
                        ))
                    }
                    no_value => no_value,
                };
                let verdict = match &outcome {
                    FlowReturnPendingOutcome::EvaluatedValue(result) => {
                        // The member's OWN evaluation provenance, carried
                        // through the deferral — never reconstructed from the
                        // demand carrier, which would trivialize the
                        // triangulation.
                        self.finalize_flow_demand(
                            member.flow_demand.as_ref(),
                            member.discharge.as_ref(),
                            flow_convergence,
                            member.provenance,
                            result,
                        )
                    }
                    // A no-value member fails the component at the close
                    // (both close paths poison it before routing); it never
                    // enters the publish queue regardless.
                    FlowReturnPendingOutcome::NoValue { failure, .. } => {
                        let _ = self.fail_flow_demand(member.flow_demand.as_ref(), *failure);
                        None
                    }
                };
                // The value channel owns the finalized disposition, its source
                // roots and reuse refusal before any equation can consume it.
                if let FlowReturnPendingOutcome::EvaluatedValue(result) = &outcome {
                    let result = self.flow_value_at_close(
                        result.clone(),
                        &verdict,
                        member_plan_refusal,
                        crate::semantic_query::PartialReasonSet::default(),
                    );
                    self.record_closed_flow_value(
                        member.key.clone(),
                        result,
                        &verdict,
                        member.self_roots.clone(),
                    );
                }
                match verdict {
                    Some(super::flow_solve::FlowSolveOutcome::Complete(proof)) => {
                        // The batch publishes under the root carrier's read
                        // set: every version this member's value embeds is
                        // observed into it before the member leaves.
                        self.observe_retained_reference_versions(
                            &crate::semantic_query::SemanticQueryValue::FlowReturn(
                                verter_session_query::retention::owned::Owned::new(
                                    proof.value().clone(),
                                ),
                            ),
                        );
                        proven_flow_members.push(super::dispatch_txn::CompletedFlowReturnMember {
                            key: member.key,
                            result: proof,
                            inline_flight: member.inline_flight,
                            self_roots: member.self_roots,
                            materialized: member.materialized,
                        }.held(self.graph().store()));
                    }
                    unproven => {
                        flow_batch_unproven = true;
                        // The member's OWN cause, unioned rather than
                        // ranked: two members refused for different reasons
                        // leave the batch both over budget and unstable, and
                        // picking one would drop a class a consumer needs.
                        // Both cause channels are read — the recorded plan
                        // refusal FIRST (it is the member's primary cause and
                        // the finalizer's undischarged echo must not shadow
                        // it), then the finalizer's typed partial. Two member
                        // states deliberately contribute NO class of their
                        // own: a cleanly-planned member whose obligations
                        // were merely left pending carries the batch close's
                        // OWN withholding signature (`IncompleteObligations`
                        // — a genuinely budget-refused obligation reaches
                        // here as a typed `Failed` budget record instead),
                        // and a NO-VALUE member is already represented
                        // POSITIONALLY in the value the root consumed (its
                        // typed marker names the exact position; blanketing
                        // the frame-wide missing-surface class here would
                        // erase the faithfully-typed sibling members a
                        // value-deriving consumer can still serve). The batch
                        // stays unproven either way — nothing warms.
                        let member_reasons = if member_plan_refusal.is_some() {
                            super::flow_return::plan_refusal_reason_class(member_plan_refusal)
                        } else {
                            match &unproven {
                                Some(super::flow_solve::FlowSolveOutcome::Partial(partial)) => {
                                    match &partial.reason {
                                        super::flow_solve::FlowPartialReason::IncompleteObligations => {
                                            crate::semantic_query::PartialReasonSet::default()
                                        }
                                        _ => super::flow_return::flow_partial_reason_class(
                                            &partial.reason,
                                            partial.value.degradation(),
                                        ),
                                    }
                                }
                                Some(super::flow_solve::FlowSolveOutcome::Aborted(_))
                                | Some(super::flow_solve::FlowSolveOutcome::NoValue(_))
                                | None => crate::semantic_query::PartialReasonSet::default(),
                                // Matched by the arm above.
                                Some(super::flow_solve::FlowSolveOutcome::Complete(_)) => {
                                    unreachable!()
                                }
                            }
                        };
                        flow_batch_partial_reasons = flow_batch_partial_reasons.union(member_reasons);
                        self.abort_inline_flight(member.inline_flight.as_ref());
                    }
                }
            }
            if flow_batch_unproven {
                for member in &completed {
                    self.abort_inline_flight(member.inline_flight.as_ref());
                }
                for member in &proven_flow_members {
                    self.abort_inline_flight(member.inline_flight.as_ref());
                }
                self.resolve_call_abort_drained_flights(&call_members);
                return Ok(RelationDischargeOutcome {
                    self_publish,
                    self_step,
                    flow_batch_unproven: true,
                    flow_batch_partial_reasons,
                });
            }
            let mut rootless_flights = Vec::new();
            let completed_roots: Vec<_> = completed
                .iter()
                .map(|member| {
                    self.observed_self_roots_from_nodes([member.key.source, member.key.target])
                })
                .collect();
            {
                let mut txn = self.dispatch_txn.borrow_mut();
                for (session, _) in deferred_relation_sessions {
                    let _ = txn.relation.session_admission.drain(session);
                }
                for ((member, settles), roots) in
                    completed.into_iter().zip(settles).zip(&completed_roots)
                {
                    let settles = settles && member.key.inference_context.is_none();
                    txn.relation.completed_members.push(member, settles, roots);
                }
                txn.flow.completed_members.extend(proven_flow_members);
                for (key, state, result) in call_members {
                    // Incomplete proof stays transaction-local. Origin is
                    // provenance and is not the admission oracle.
                    match crate::semantic_query::AdmissibleCallResult::new(result, state.proof_complete)
                    {
                        Some(result) => {
                            self.observe_retained_reference_versions(
                                &crate::semantic_query::SemanticQueryValue::ResolveCall(
                                    verter_session_query::retention::owned::Owned::new(
                                        result.get().clone(),
                                    ),
                                ),
                            );
                            txn.call.completed_members.push(CompletedResolveCallMember {
                                key,
                                result,
                                inline_flight: state.inline_flight,
                                self_roots: state.self_roots,
                            }.held(self.graph().store()));
                        }
                        _ => rootless_flights.push(state.inline_flight),
                    }
                }
            }
            for flight in rootless_flights {
                self.abort_inline_flight(flight.as_ref());
            }
            Ok(RelationDischargeOutcome {
                self_publish,
                self_step,
                flow_batch_unproven: false,
                flow_batch_partial_reasons: crate::semantic_query::PartialReasonSet::default(),
            })
        }
    }

    /// Re-discharge ONE member of a negatively-closed SCC against the
    /// converged state (design §2.3 step 4): the member's cold compute
    /// re-runs through the same `execute(Relate)` dispatch with the SCC's
    /// discharged verdicts as the substitution table, so a stale
    /// SCC-close snapshot is impossible by construction.
    fn relation_redischarge(
        &self,
        key: &RelateMemoKey,
        occurrence: InferenceOccurrence,
        substitution: &ProvisionalSubstitution,
    ) -> PendingVerdict {
        let saved_context = {
            let mut txn = self.dispatch_txn.borrow_mut();
            let next_substitution = substitution
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            txn.replace_redischarge_context(next_substitution, occurrence)
        };
        let verdict = self.execute(key.to_query_key());
        self.dispatch_txn
            .borrow_mut()
            .restore_redischarge_context(saved_context);
        match verdict {
            QueryResult::Value(SemanticQueryOutput {
                value: SemanticQueryValue::Relation(payload),
                ..
            }) => match payload.outcome {
                RelationOutcome::Assignable => PendingVerdict::Assignable {
                    bindings: Arc::from(&payload.bindings[..]),
                },
                RelationOutcome::NotAssignable => PendingVerdict::NotAssignable,
                RelationOutcome::BudgetExceeded(_) => PendingVerdict::Unknown,
            },
            _ => PendingVerdict::Unknown,
        }
    }

    /// Fixation combinator (design §4.2 candidate combination): covariant
    /// candidates union (canonicalized), contravariant candidates
    /// intersect, a single candidate binds directly, and an unfixed
    /// parameter deterministically defaults to `unknown`.
    pub(super) fn relation_combine_candidates(
        &self,
        nodes: &[SemanticNodeId],
        variance: VariancePhase,
    ) -> SemanticNodeId {
        let graph = self.graph();
        match nodes {
            [] => graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::Unknown)),
            [single] => *single,
            many => {
                let mut dedup: Vec<SemanticNodeId> = many.to_vec();
                crate::semantic_query::stable_key::sort_by_stable_key(graph.store(), &mut dedup);
                dedup.dedup_by(|a, b| {
                    crate::semantic_query::stable_key::provably_equal(graph.store(), *a, *b)
                });
                if dedup.len() == 1 {
                    return dedup[0];
                }
                if matches!(variance, VariancePhase::Contravariant) {
                    // Intersection combination: tag-level-disjoint
                    // candidate pairs (distinct primitives, distinct
                    // literals, literal against a mismatched base
                    // primitive) collapse the intersection to `never`;
                    // undecidable shapes conservatively keep the
                    // structural Intersection carrier.
                    let disjoint = dedup.iter().enumerate().any(|(i, &a)| {
                        dedup[i + 1..]
                            .iter()
                            .any(|&b| tag_level_disjoint(graph.store(), a, b))
                    });
                    if disjoint {
                        return graph
                            .intern_node(SemanticNodeData::Primitive(PrimitiveKind::Never));
                    }
                    return self.intern_normalized_union_or_intersection(&dedup, false);
                }
                self.intern_normalized_union_or_intersection(&dedup, true)
            }
        }
    }

    /// Release one claimed inline member flight, in any domain. `None`
    /// means the member was never deferred and has no flight to release.
    pub fn abort_inline_flight(&self, flight: Option<&InlineMemberFlight>) {
        if let Some(flight) = flight {
            self.graph().abort_inline_member_flight(flight);
        }
    }

    pub(super) fn relation_abort_discharged_flights(&self, discharged: &[DischargedMember]) {
        for (_, _, _, _, _, _, flight) in discharged {
            self.abort_inline_flight(flight.as_ref());
        }
    }

    pub(super) fn flow_return_abort_drained_flights(&self, members: &[DrainedFlowReturnMember]) {
        for member in members {
            self.abort_inline_flight(member.inline_flight.as_ref());
        }
    }

    /// Hand one closed component's deferred members to the store's
    /// batched SCC publish, fenced on the root's published candidate.
    ///
    /// THE single drain shape both roots use: a member without a claimed
    /// flight was never deferred and has nothing to publish; every other
    /// member rides the root's SCC-union carrier and the root witness, so
    /// a superseded root releases the whole component with zero member
    /// publication.
    pub(super) fn publish_scc_member_batch(
        &self,
        required_root: crate::semantic_query_memo::SccRootWitness,
        carrier: &crate::semantic_query_memo::PublishedMemoCandidate,
        relation_members: Vec<CompletedSccMember>,
        flow_members: Vec<super::dispatch_txn::CompletedFlowReturnMember>,
        call_members: Vec<super::dispatch_txn::CompletedResolveCallMember>,
    ) {
        let relation_members: Vec<_> = relation_members
            .into_iter()
            .filter_map(|member| {
                member.inline_flight.map(|flight| {
                    crate::semantic_query_memo::PendingRelationMember {
                        key: member.key,
                        payload: member.payload,
                        flight,
                    }
                })
            })
            .collect();
        let flow_members: Vec<_> = flow_members
            .into_iter()
            .filter_map(|member| {
                member.inline_flight.map(|flight| {
                    crate::semantic_query_memo::PendingFlowReturnMember {
                        key: member.key,
                        result: member.result,
                        materialized: member.materialized,
                        flight,
                    }
                })
            })
            .collect();
        let call_members: Vec<_> = call_members
            .into_iter()
            .filter_map(|member| {
                member.inline_flight.map(|flight| {
                    crate::semantic_query_memo::PendingResolveCallMember {
                        key: member.key,
                        result: member.result,
                        flight,
                    }
                })
            })
            .collect();
        self.graph().publish_scc_members_fenced(
            Some(self.ctx),
            &required_root,
            &carrier.read_set_signature,
            &carrier.self_root_canonicals,
            carrier.validated_at_generation,
            &carrier.cost_receipt,
            relation_members,
            flow_members,
            call_members,
        );
    }

    /// Discharge a mixed flow/call component to ONE joint fixed point.
    ///
    /// The flow side owns the callee-clause transfer, empty-cycle
    /// resurrection, and freshness widening; the call side owns
    /// applicability replay and the return equation. Neither closes
    /// first: a flow member can hold an in-flight call (its result joins
    /// raw, already in the caller's terms) exactly as a call can hold a
    /// body-derived callee return (read from the just-discharged
    /// override map, never the store), so the two iterate against each
    /// other's current values — both monotone joins on the same leaf
    /// lattice — until the call results stop moving, at which point the
    /// flow side has already discharged against that same map and is
    /// final too. The pass bound is one per member plus one: both sides
    /// reach their join in strictly fewer passes, so exhausting the
    /// bound means the component cannot be trusted to be at its fixed
    /// point and fails closed.
    ///
    /// `prefix_entries` carries any extra flow entries ahead of the
    /// drained members (the flow-root close's own root); their outcomes
    /// come back in order. The drained members' outcomes update in
    /// place.
    pub(super) fn discharge_mixed_component_to_fixed_point(
        &self,
        prefix_entries: Vec<super::dispatch_txn::FlowDischargeEntry>,
        flow_members: &mut [DrainedFlowReturnMember],
        call_members: &mut [(
            crate::semantic_query::ResolveCallKey,
            ResolveCallPendingState,
        )],
        replay_substitution: &ProvisionalSubstitution,
    ) -> MixedDischargeResult {
        let mut call_result_map: rustc_hash::FxHashMap<
            crate::semantic_query::ResolveCallKey,
            SemanticNodeId,
        > = rustc_hash::FxHashMap::default();
        let mut prefix_outcomes: Vec<FlowReturnPendingOutcome> = prefix_entries
            .iter()
            .map(|entry| entry.outcome.clone())
            .collect();
        let bound = prefix_entries.len() + flow_members.len() + call_members.len() + 1;
        // The observed convergence of the joint fixed point: every
        // flow-side pass the discharge runs, accumulated across the mixed
        // passes. The loop exits only on a stable pass (the call results
        // stopped moving, with the flow side already final against them).
        let mut observed_iterations: u32 = 0;
        for _pass in 0..bound {
            if !prefix_entries.is_empty() || !flow_members.is_empty() {
                let mut entries = prefix_entries.clone();
                for (entry, outcome) in entries.iter_mut().zip(prefix_outcomes.iter()) {
                    entry.outcome = outcome.clone();
                }
                for member in flow_members.iter() {
                    entries.push(super::dispatch_txn::FlowDischargeEntry {
                        key: member.key.clone(),
                        outcome: member.outcome.clone(),
                        holds: member.holds.clone(),
                        fresh_seed: member.fresh_seed,
                    });
                }
                let observed =
                    self.discharge_flow_component_to_fixed_point(&mut entries, &call_result_map);
                observed_iterations = observed_iterations.saturating_add(observed.iterations);
                let split = entries.len() - flow_members.len();
                prefix_outcomes = entries[..split]
                    .iter()
                    .map(|entry| entry.outcome.clone())
                    .collect();
                for (member, entry) in flow_members.iter_mut().zip(entries[split..].iter()) {
                    member.outcome = entry.outcome.clone();
                }
            }
            if call_members.is_empty() {
                return Ok((
                    prefix_outcomes,
                    Vec::new(),
                    super::dispatch_txn::flow_obligation_state::ObservedFlowConvergence {
                        iterations: observed_iterations,
                        stable: true,
                    },
                ));
            }
            // The overrides the call equation reads its flow hold targets
            // from: the JUST-discharged drained members AND any prefix
            // entries (a flow root is a hold target like any other) —
            // final at this pass but not yet published, so never the
            // store.
            let mut flow_overrides: rustc_hash::FxHashMap<
                crate::semantic_query::FlowReturnKey,
                SemanticNodeId,
            > = flow_members
                .iter()
                .filter_map(|member| match &member.outcome {
                    FlowReturnPendingOutcome::EvaluatedValue(result) => {
                        Some((member.key.clone(), result.return_type()))
                    }
                    FlowReturnPendingOutcome::NoValue { .. } => None,
                })
                .collect();
            for (entry, outcome) in prefix_entries.iter().zip(prefix_outcomes.iter()) {
                if let FlowReturnPendingOutcome::EvaluatedValue(result) = outcome {
                    flow_overrides.insert(entry.key.clone(), result.return_type());
                }
            }
            let new_results = self.solve_drained_call_members(
                call_members,
                &flow_overrides,
                replay_substitution,
            )?;
            let new_map: rustc_hash::FxHashMap<
                crate::semantic_query::ResolveCallKey,
                SemanticNodeId,
            > = new_results
                .iter()
                .map(|(key, _, result)| {
                    (
                        key.clone(),
                        super::return_equation::resolved_call_return_type(result),
                    )
                })
                .collect();
            if new_map == call_result_map {
                return Ok((
                    prefix_outcomes,
                    new_results,
                    super::dispatch_txn::flow_obligation_state::ObservedFlowConvergence {
                        iterations: observed_iterations,
                        stable: true,
                    },
                ));
            }
            call_result_map = new_map;
        }
        Err(crate::semantic_query::ResolveCallFailure::Undecidable)
    }

    /// Replay + solve the drained call members of one closing component.
    ///
    /// Relation-only applicability assumptions replay against the
    /// caller's converged provisional table; the survivors solve their
    /// return equation with the JUST-discharged in-component flow results
    /// as overrides — those targets are final at the close but not yet
    /// published, so they must never be read from the store.
    pub(super) fn solve_drained_call_members(
        &self,
        call_members: &mut [(
            crate::semantic_query::ResolveCallKey,
            ResolveCallPendingState,
        )],
        flow_overrides: &rustc_hash::FxHashMap<
            crate::semantic_query::FlowReturnKey,
            SemanticNodeId,
        >,
        replay_substitution: &ProvisionalSubstitution,
    ) -> Result<Vec<DrainedCallResult>, crate::semantic_query::ResolveCallFailure> {
        if call_members.is_empty() {
            return Ok(Vec::new());
        }
        for (key, state) in call_members.iter_mut() {
            if !state.replay_applicability {
                continue;
            }
            *state = self.replay_resolve_call_pending(key, state, replay_substitution)?;
        }
        let equation: Vec<super::dispatch_txn::ReturnEquationMember> = call_members
            .iter()
            .map(|(key, state)| super::dispatch_txn::ReturnEquationMember {
                fresh_literal_returns: state.selection.fresh_literal_returns().to_vec(),
                identity: super::dispatch_txn::ReturnObligationIdentity::ResolveCall(key.clone()),
                concrete_seeds: state.concrete_seeds.clone(),
                holds: state.holds.clone(),
                domain: super::dispatch_txn::ReturnDomainMetadata::ResolveCall,
            })
            .collect();
        let solved = self
            .solve_return_equation(&equation, flow_overrides)
            .map_err(|_| crate::semantic_query::ResolveCallFailure::Undecidable)?;
        Ok(call_members
            .iter()
            .zip(solved.iter().copied())
            .map(|((key, state), return_type)| {
                (
                    key.clone(),
                    state.clone(),
                    state.selection.with_return_type(self, return_type),
                )
            })
            .collect())
    }

    pub(super) fn resolve_call_abort_drained_flights(
        &self,
        members: &[(
            crate::semantic_query::ResolveCallKey,
            ResolveCallPendingState,
            crate::semantic_query::ResolvedCallResult,
        )],
    ) {
        for (_, state, _) in members {
            self.abort_inline_flight(state.inline_flight.as_ref());
            if let Some(session) = state.staged_session {
                self.abandon_session(session);
            }
        }
    }

    pub fn relation_abort_completed_members(&self) {
        let (members, flow_members, call_members) = {
            let mut txn = self.dispatch_txn.borrow_mut();
            txn.flow.closed_values.clear();
            (
                txn.relation.completed_members.take(),
                txn.flow.completed_members.take(),
                txn.call.completed_members.take(),
            )
        };
        for member in &members {
            self.abort_inline_flight(member.inline_flight.as_ref());
        }
        for member in &flow_members {
            self.abort_inline_flight(member.inline_flight.as_ref());
        }
        for member in &call_members {
            self.abort_inline_flight(member.inline_flight.as_ref());
        }
    }

    /// Keep a relation root the request completed for itself
    /// ([`super::completes_request_locally`]) in the request's completion
    /// tier together with every member its component completed, under the
    /// root's carrier, receipt and edit clocks — the members a published
    /// root's batched publish would admit to the family memo, and none it
    /// would not. The component is kept whole or not at all: a root that is
    /// not kept (partial, unpriced, cancelled, or `carrier` absent because
    /// it is not admissible), a member that is not a decided binary relation
    /// or whose value is no longer live, or a refused reservation keeps
    /// nothing. Either way each member's flight ends unpublished: a joiner
    /// computes again, and a reader in this request finds the kept member.
    pub(super) fn relation_keep_completed_component(
        &self,
        key: &SemanticQueryKey,
        read: &crate::semantic_query::CacheRead<QueryResult<SemanticQueryValue>>,
        carrier: Option<verter_session_query::facts::fact_cache::ReadSetSignature>,
        computed_at: super::WorkspaceEdit,
    ) {
        let (members, flow_members, call_members) = {
            let mut txn = self.dispatch_txn.borrow_mut();
            txn.flow.closed_values.clear();
            (
                txn.relation.completed_members.take(),
                txn.flow.completed_members.take(),
                txn.call.completed_members.take(),
            )
        };
        let graph = self.graph();
        let component = carrier
            .filter(|_| !read.result_is_partial() && read.receipt.priced().is_some())
            .and_then(|carrier| {
                let member_read = |value: SemanticQueryValue| {
                    graph
                        .completed_member_read(value, read.receipt.clone())
                        .ok()
                };
                let mut kept = vec![(key.clone(), read.clone())];
                for member in members
                    .iter()
                    .filter(|member| member.inline_flight.is_some())
                {
                    if !matches!(
                        member.payload.outcome,
                        RelationOutcome::Assignable | RelationOutcome::NotAssignable
                    ) {
                        return None;
                    }
                    kept.push((
                        member.key.to_query_key(),
                        member_read(SemanticQueryValue::Relation(member.payload.clone()))?,
                    ));
                }
                for member in flow_members
                    .iter()
                    .filter(|member| member.inline_flight.is_some())
                {
                    if member.result.key() != &member.key {
                        return None;
                    }
                    kept.push((
                        SemanticQueryKey::FlowReturn(Box::new(member.key.clone())),
                        member_read(SemanticQueryValue::FlowReturn(
                            verter_session_query::retention::owned::Owned::new(
                                member.result.value().clone(),
                            ),
                        ))?,
                    ));
                }
                for member in call_members
                    .iter()
                    .filter(|member| member.inline_flight.is_some())
                {
                    kept.push((
                        SemanticQueryKey::ResolveCall(Box::new(member.key.clone())),
                        member_read(SemanticQueryValue::ResolveCall(
                            verter_session_query::retention::owned::Owned::new(
                                member.result.get().clone(),
                            ),
                        ))?,
                    ));
                }
                Some((kept, carrier))
            });
        if let Some((kept, carrier)) = component {
            self.completions
                .keep_component(graph.store(), kept, &carrier, computed_at);
        }
        for member in &members {
            self.abort_inline_flight(member.inline_flight.as_ref());
        }
        for member in &flow_members {
            self.abort_inline_flight(member.inline_flight.as_ref());
        }
        for member in &call_members {
            self.abort_inline_flight(member.inline_flight.as_ref());
        }
    }

    fn relation_completed_publication_roots(
        &self,
        root_key: &RelateMemoKey,
    ) -> Vec<crate::semantic_query_memo::ObservedGraphSelfRoot> {
        // The published component's self-roots are the UNION of the root's
        // operand roots and every queued member's roots across every
        // domain: a flow member's file roots ride the relation-rooted
        // carrier, so a cross-file edit invalidates the whole component.
        // The queued members' union is folded as they queue, so a close
        // reads it in place instead of re-reading every queued member.
        let mut roots = self.observed_self_roots_from_nodes([root_key.source, root_key.target]);
        let txn = self.dispatch_txn.borrow();
        super::call_resolve::union_self_roots(
            &mut roots,
            txn.relation.completed_members.self_roots(),
        );
        super::call_resolve::union_self_roots(&mut roots, txn.flow.completed_members.self_roots());
        super::call_resolve::union_self_roots(&mut roots, txn.call.completed_members.self_roots());
        roots
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn scc_publication_roots_for_tests(
        &self,
        root_key: &RelateMemoKey,
        member_keys: &[RelateMemoKey],
    ) -> Vec<crate::semantic_query_memo::ObservedGraphSelfRoot> {
        self.observed_self_roots_from_nodes(
            [root_key.source, root_key.target]
                .into_iter()
                .chain(member_keys.iter().flat_map(|key| [key.source, key.target])),
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn publish_staged_scc_member_for_tests(
        &self,
        root_key: RelateMemoKey,
        member_key: RelateMemoKey,
    ) -> RelationStep {
        let inline_flight = self
            .graph()
            .begin_inline_relation_flight(&member_key)
            .expect("the staged member must claim its relation flight");
        let payload = self.relation_payload(
            RelationOutcome::Assignable,
            Arc::from(Vec::<InferBinding>::new().into_boxed_slice()),
        );
        let roots = self.observed_self_roots_from_nodes([member_key.source, member_key.target]);
        self.dispatch_txn
            .borrow_mut()
            .relation
            .completed_members
            .push(
                CompletedSccMember {
                    key: member_key,
                    payload,
                    inline_flight: Some(inline_flight),
                }
                .held(self.graph().store()),
                false,
                &roots,
            );
        self.execute_relate_root(root_key)
    }

    /// Drain the SCC-closed member batch onto the root's published
    /// SCC-union carrier (design §2.3: the published fact set is the UNION
    /// of all SCC members' observed facts, never the bare per-member set).
    ///
    /// The root's admitted publish is the component's COMMIT BOUNDARY.
    /// Every member here is independently fenced backfill: it revalidates
    /// at its own publish, and one the fence refuses stays cold and
    /// recomputes on demand rather than weakening the committed root.
    pub(super) fn relation_drain_completed_members(
        &self,
        root_key: &RelateMemoKey,
        carrier: &crate::semantic_query_memo::PublishedMemoCandidate,
    ) {
        let (members, flow_members, call_members) = {
            let mut txn = self.dispatch_txn.borrow_mut();
            txn.flow.closed_values.clear();
            (
                txn.relation.completed_members.take(),
                txn.flow.completed_members.take(),
                txn.call.completed_members.take(),
            )
        };
        self.publish_scc_member_batch(
            crate::semantic_query_memo::SccRootWitness::relate(
                root_key.clone(),
                carrier.admission_seq,
            ),
            carrier,
            members,
            flow_members,
            call_members,
        );
    }

    // ──────────────────────────────────────────────────────────────────
    // Inference pattern detection + session plumbing
    // ──────────────────────────────────────────────────────────────────

    /// Upgrade a plain relation key with the target pattern's immutable
    /// session-setup fingerprint. Session opening consumes the same setup
    /// value, so there is no second projection to drift.
    pub fn relation_key_with_inference(&self, mut key: RelateMemoKey) -> RelateMemoKey {
        self.upgrade_relation_key_with_inference(&mut key);
        key
    }

    /// [`Self::relation_key_with_inference`] in place.
    ///
    /// A binding-disabled caller (a call's applicability recheck) still
    /// upgrades: the pattern's session opens above the caller's barrier,
    /// which keeps the caller's own session out of reach, and a relation
    /// against an `infer` pattern decides the same wherever it is asked.
    fn upgrade_relation_key_with_inference(&self, key: &mut RelateMemoKey) {
        if key.relation != RelationKind::Assignable {
            return;
        }
        // Candidate collection answers a different question even when this
        // pair deposits nothing. Its whole context must survive on every
        // child key, or an empty inference can poison the pure relation memo.
        if let Some(context) = self
            .dispatch_txn
            .borrow()
            .active_session()
            .filter(|session| {
                session.context_key().verdict_use
                    == crate::semantic_query::InferenceVerdictUse::CandidatesOnly
            })
            .map(|session| session.context_key().clone())
        {
            key.inference_context = Some(context);
            return;
        }
        // Only upgrade when a binding could actually occur: the pattern
        // scan is cached per target node on the transaction.
        let Some(pattern) = self.relation_pattern_info(key.target) else {
            return;
        };
        // Canonicalize even a caller-supplied context: behavior and memo
        // identity are one projection of the same frozen setup.
        key.inference_context = Some(pattern.setup.context_key().clone());
    }

    /// Raw family dispatch accepts only the target pattern's exact frozen
    /// inference context. A target without an inferable pattern accepts no
    /// caller-supplied context. Reverse-projection sub-relations do not enter
    /// through raw dispatch; they retain the active session context through
    /// [`Self::relation_sub_key`].
    pub(super) fn relation_raw_key_has_exact_inference_context(&self, key: &RelateMemoKey) -> bool {
        if key.relation != RelationKind::Assignable {
            return key.inference_context.is_none();
        }
        let expected = self
            .relation_pattern_info(key.target)
            .map(|pattern| pattern.setup.context_key().clone());
        key.inference_context == expected
    }

    /// Detect an in-scope conditional-`infer` pattern on `target`: a bare
    /// `infer`, an exact unremapped homomorphic mapped target (reverse
    /// projection), or the declarations its inventory reaches
    /// ([`Self::infer_inventory`]). Results are cached per target node on the
    /// transaction.
    pub(super) fn relation_pattern_info(&self, target: SemanticNodeId) -> Option<InferPatternInfo> {
        if let Some(cached) = self
            .dispatch_txn
            .borrow()
            .relation
            .pattern_cache
            .get(&target)
        {
            return cached.clone();
        }
        let computed = self.relation_pattern_info_uncached(target);
        self.dispatch_txn
            .borrow_mut()
            .relation
            .pattern_cache
            .insert(target, computed.clone());
        computed
    }

    /// The `infer` declarations `pattern` holds ([`InferInventory`]): one
    /// walk over the pattern, each node read once. A declaration's
    /// constraint is read where the conditional is written, so no
    /// declaration of the pattern sits in it. Cached per pattern node on the
    /// transaction.
    pub(super) fn infer_inventory(&self, pattern: SemanticNodeId) -> Arc<InferInventory> {
        if let Some(cached) = self
            .dispatch_txn
            .borrow()
            .relation
            .inventory_cache
            .get(&pattern)
        {
            return Arc::clone(cached);
        }
        let computed = Arc::new(self.infer_inventory_uncached(pattern));
        self.dispatch_txn
            .borrow_mut()
            .relation
            .inventory_cache
            .insert(pattern, Arc::clone(&computed));
        computed
    }

    fn infer_inventory_uncached(&self, pattern: SemanticNodeId) -> InferInventory {
        let graph = self.graph();
        let mut sites = Vec::new();
        let mut visited: FxHashSet<SemanticNodeId> = FxHashSet::default();
        let mut stack = vec![pattern];
        while let Some(node) = stack.pop() {
            if !visited.insert(node) {
                continue;
            }
            #[cfg(any(test, feature = "test-support"))]
            super::conditional_decision::note_operand_walk_visit();
            let Some(data) = graph.node_data(node) else {
                continue;
            };
            match data.as_ref() {
                SemanticNodeData::Infer { .. } => {
                    if !sites.contains(&node) {
                        sites.push(node);
                    }
                }
                SemanticNodeData::Alias(inner) => stack.push(*inner),
                SemanticNodeData::Object(surface) => {
                    stack.extend(surface.positive_members().iter().map(|member| member.value));
                    stack.extend(surface.call_signatures.iter().copied());
                    stack.extend(surface.construct_signatures.iter().copied());
                    for signature in surface.index_signatures.iter() {
                        stack.push(signature.key_type);
                        stack.push(signature.value_type);
                    }
                    if surface
                        .keyspace
                        .is_some_and(|keyspace| self.subtree_contains_infer(keyspace))
                    {
                        return InferInventory::Unsupported;
                    }
                }
                SemanticNodeData::Signature {
                    params,
                    return_type,
                    type_parameters,
                    predicate,
                    ..
                } => {
                    if type_parameters.iter().any(|parameter| {
                        parameter
                            .constraint
                            .is_some_and(|constraint| self.subtree_contains_infer(constraint))
                            || parameter
                                .default
                                .is_some_and(|default| self.subtree_contains_infer(default))
                    }) {
                        return InferInventory::Unsupported;
                    }
                    stack.extend(params.iter().map(|param| param.ty));
                    stack.push(*return_type);
                    stack.extend(predicate.and_then(|predicate| predicate.ty));
                }
                SemanticNodeData::Array { element, .. } => stack.push(*element),
                SemanticNodeData::Tuple { elements, .. } => {
                    stack.extend(elements.iter().map(|element| element.value));
                }
                SemanticNodeData::Union(members) => stack.extend(members.iter().copied()),
                // A source infers into every member of an intersection.
                SemanticNodeData::Intersection(members) => {
                    stack.extend(members.members_arc().iter().copied());
                }
                // A builtin utility (`Uppercase<infer U>`, `Partial<infer T>`)
                // is an operation the relation does not infer through. A
                // runtime nominal (`Promise<infer U>`) is a reference, whose
                // arguments infer like any other reference's.
                SemanticNodeData::InstantiationRef { base, .. }
                    if base.canonical_id.as_ref() == "__builtin__"
                        && self.runtime_nominal_identity(base).is_none() =>
                {
                    if self.subtree_contains_infer(node) {
                        return InferInventory::Unsupported;
                    }
                }
                SemanticNodeData::InstantiationRef { args, .. } => {
                    stack.extend(args.iter().copied());
                }
                SemanticNodeData::BareRef(_) | SemanticNodeData::ImportType(_)
                    if self.subtree_contains_infer(node) =>
                {
                    let resolved = self.resolve_carrier_subject_fact(
                        node,
                        ProjectionReductionContext::structural_transit_with_mode(
                            crate::semantic_query::ProjectionMode::Navigate,
                        ),
                    );
                    if !resolved.status.is_complete() || resolved.node == node {
                        return InferInventory::Unsupported;
                    }
                    stack.push(resolved.node);
                }
                // A template literal infers into the holes that are
                // declarations themselves.
                SemanticNodeData::TemplateLiteral { expressions, .. } => {
                    for hole in expressions.iter() {
                        if matches!(
                            graph.node_data(*hole).as_deref(),
                            Some(SemanticNodeData::Infer { .. })
                        ) {
                            stack.push(*hole);
                        } else if self.subtree_contains_infer(*hole) {
                            return InferInventory::Unsupported;
                        }
                    }
                }
                // A payload with no child holds no declaration below it.
                other if !super::conditional_decision::has_children(other) => {}
                _ if self.subtree_contains_infer(node) => return InferInventory::Unsupported,
                _ => {}
            }
        }
        InferInventory::Sites(sites)
    }

    fn relation_pattern_info_uncached(&self, target: SemanticNodeId) -> Option<InferPatternInfo> {
        let graph = self.graph();
        let is_infer = |node: SemanticNodeId| {
            matches!(
                graph.node_data(node).as_deref(),
                Some(SemanticNodeData::Infer { .. })
            )
        };
        if let Some(spec) = self.reverse_homomorphic_spec(target, is_infer) {
            let name = match graph.node_data(spec.base_infer).as_deref() {
                Some(SemanticNodeData::Infer { name, .. }) => Arc::<str>::from(name),
                _ => return None,
            };
            return Some(InferPatternInfo::new(
                graph.store(),
                vec![InferParamSite {
                    node: spec.base_infer,
                    name,
                    priority: InferenceCandidatePriority::HomomorphicMapped,
                }],
            ));
        }
        if let Some(SemanticNodeData::Infer { name, .. }) = graph.node_data(target).as_deref() {
            return Some(InferPatternInfo::new(
                graph.store(),
                vec![InferParamSite {
                    node: target,
                    name: Arc::<str>::from(name),
                    priority: InferenceCandidatePriority::NakedTypeParameter,
                }],
            ));
        }
        let inventory = self.infer_inventory(target);
        let InferInventory::Sites(nodes) = inventory.as_ref() else {
            return None;
        };
        let sites: Vec<InferParamSite> = nodes
            .iter()
            .copied()
            .filter_map(|node| match graph.node_data(node).as_deref() {
                Some(SemanticNodeData::Infer { name, .. }) => Some(InferParamSite {
                    node,
                    name: Arc::<str>::from(name),
                    priority: InferenceCandidatePriority::Argument,
                }),
                _ => None,
            })
            .collect();
        (!sites.is_empty()).then(|| InferPatternInfo::new(graph.store(), sites))
    }

    /// Recognize only the exact `{ [P in keyof T]: X }` descriptor over an
    /// inferable `T` — an `infer` declaration, or a parameter the active
    /// session infers. A key-remapped mapped type (`as` clause) infers
    /// nothing (`inferToMappedType` skips a mapped type with a name type).
    fn reverse_homomorphic_spec(
        &self,
        mapped_node: SemanticNodeId,
        inferable: impl Fn(SemanticNodeId) -> bool,
    ) -> Option<ReverseHomomorphicSpec> {
        let graph = self.graph();
        let mapped = graph.node_data(mapped_node)?;
        let (source, mapper) = match mapped.as_ref() {
            SemanticNodeData::Mapped { source, mapper } if mapper.name_remap.is_none() => {
                (*source, mapper.clone())
            }
            _ => return None,
        };
        drop(mapped);

        let source = self.peel_relation_alias(source)?;
        let key_space = self.peel_relation_alias(mapper.key_space)?;
        let key_base = match graph.node_data(key_space).as_deref() {
            Some(SemanticNodeData::KeyOf { base }) => self.peel_relation_alias(*base)?,
            _ => return None,
        };
        if source != key_base
            || !inferable(key_base)
            || !matches!(
                graph.node_data(mapper.parameter_node).as_deref(),
                Some(SemanticNodeData::TypeParam { .. })
            )
        {
            return None;
        }
        Some(ReverseHomomorphicSpec {
            mapped_node,
            base_infer: key_base,
            mapper_parameter: mapper.parameter_node,
            template: mapper.value_expr,
            modifiers: ReverseMappedModifiers {
                optionality: mapper.optionality,
                readonly: mapper.readonly,
            },
        })
    }

    fn peel_relation_alias(&self, node: SemanticNodeId) -> Option<SemanticNodeId> {
        let mut current = node;
        let mut seen = FxHashSet::default();
        while seen.insert(current) {
            match self.graph().node_data(current).as_deref() {
                Some(SemanticNodeData::Alias(inner)) => current = *inner,
                Some(_) => return Some(current),
                None => return None,
            }
        }
        None
    }

    /// The transient inference occurrence of the current reducer. A popped
    /// SCC member re-discharges through a virtual root occurrence until it
    /// opens a nested real frame; ordinary structural frames read their
    /// occurrence from the nearest open RELATE ancestor on the shared
    /// reentry stack.
    pub(super) fn relation_current_occurrence(&self) -> InferenceOccurrence {
        let txn = self.dispatch_txn.borrow();
        if let Some((virtual_depth, occurrence)) = txn.relation.redischarge_occurrence {
            if txn.reentry().depth() <= virtual_depth {
                return occurrence;
            }
        }
        txn.reentry()
            .nearest_relate()
            .map(|(_, occurrence)| occurrence)
            .unwrap_or(InferenceOccurrence::ARGUMENT_COVARIANT)
    }

    fn relation_occurrence(&self, position: InferPosition) -> InferenceOccurrence {
        inference_occurrence_for_position(self.relation_current_occurrence(), position)
    }

    pub(in crate::project_semantic_dispatch) fn relation_subtree_contains_semantically_unresolved(
        &self,
        root: SemanticNodeId,
    ) -> bool {
        self.relation_subtree_matches(root, |_, data| data.means_type_is_not_yet_known())
    }

    fn relation_reverse_input_is_semantically_resolved(&self, root: SemanticNodeId) -> bool {
        !self.relation_subtree_contains_semantically_unresolved(root)
            && !super::raise::node_is_unknown_materializing_failure(self, root)
            && super::raise::node_contains_semantic_miss_with_dispatch(self, root) == Some(false)
    }

    /// Enforces the assembled-input preflight documented in `/type-resolution`
    /// under "Reverse-homomorphic mapped recovery".
    fn relation_reverse_source_inputs_are_semantically_resolved(
        &self,
        source: SemanticNodeId,
    ) -> bool {
        let Some(data) = self.graph().node_data(source) else {
            return false;
        };
        match data.as_ref() {
            SemanticNodeData::Object(surface) => {
                surface.positive_members().iter().all(|member| {
                    self.relation_reverse_input_is_semantically_resolved(member.value)
                }) && surface.index_signatures.iter().all(|signature| {
                    self.relation_reverse_input_is_semantically_resolved(signature.key_type)
                        && self
                            .relation_reverse_input_is_semantically_resolved(signature.value_type)
                })
            }
            SemanticNodeData::Array { element, .. } => {
                self.relation_reverse_input_is_semantically_resolved(*element)
            }
            SemanticNodeData::Tuple { elements, .. } => elements
                .iter()
                .all(|element| self.relation_reverse_input_is_semantically_resolved(element.value)),
            _ => false,
        }
    }

    fn relation_subtree_matches(
        &self,
        root: SemanticNodeId,
        mut matches: impl FnMut(SemanticNodeId, &SemanticNodeData) -> bool,
    ) -> bool {
        let graph = self.graph();
        let mut visited = FxHashSet::default();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if !visited.insert(node) {
                continue;
            }
            let Some(data) = graph.node_data(node) else {
                continue;
            };
            if matches(node, data.as_ref()) {
                return true;
            }
            match data.as_ref() {
                SemanticNodeData::IntrinsicApplication { args, .. } => {
                    stack.extend(args.iter().copied());
                }
                SemanticNodeData::Alias(inner) => stack.push(*inner),
                SemanticNodeData::ClassExpressionInstance {
                    type_arguments,
                    surface,
                    ..
                } => {
                    stack.extend(type_arguments.iter().copied());
                    stack.push(*surface);
                }
                composite @ (SemanticNodeData::Union(_) | SemanticNodeData::Intersection(_)) => {
                    let members = composite.composite_members().expect("composite arm");
                    stack.extend(members.iter().copied());
                }
                SemanticNodeData::Array { element, .. } => stack.push(*element),
                SemanticNodeData::Tuple { elements, .. } => {
                    stack.extend(elements.iter().map(|element| element.value));
                }
                SemanticNodeData::Object(surface) => {
                    stack.extend(surface.positive_members().iter().map(|member| member.value));
                    stack.extend(surface.call_signatures.iter().copied());
                    stack.extend(surface.construct_signatures.iter().copied());
                    for signature in surface.index_signatures.iter() {
                        stack.push(signature.key_type);
                        stack.push(signature.value_type);
                    }
                    if let Some(keyspace) = surface.keyspace {
                        stack.push(keyspace);
                    }
                }
                SemanticNodeData::ObjectSpreadProgram(program) => {
                    stack.extend(program.child_nodes());
                }
                SemanticNodeData::Signature {
                    params,
                    return_type,
                    type_parameters,
                    predicate,
                    ..
                } => {
                    stack.extend(params.iter().map(|parameter| parameter.ty));
                    stack.push(*return_type);
                    for parameter in type_parameters.iter() {
                        stack.extend(parameter.constraint);
                        stack.extend(parameter.default);
                    }
                    stack.extend(predicate.and_then(|predicate| predicate.ty));
                }
                SemanticNodeData::TemplateLiteral { expressions, .. } => {
                    stack.extend(expressions.iter().copied());
                }
                SemanticNodeData::KeyOf { base } => stack.push(*base),
                SemanticNodeData::IndexedAccess { object, index, .. } => {
                    stack.push(*object);
                    if let IndexKey::Computed(index) = index {
                        stack.push(*index);
                    }
                }
                SemanticNodeData::Mapped { source, mapper } => {
                    stack.push(*source);
                    stack.push(mapper.key_space);
                    stack.push(mapper.value_expr);
                    stack.extend(mapper.name_remap);
                }
                SemanticNodeData::Conditional {
                    check,
                    extends,
                    true_branch_ref,
                    false_branch_ref,
                    pending,
                    ..
                } => {
                    if let Some(pending) = pending {
                        stack.extend(pending.argument_nodes());
                    }
                    stack.extend([*check, *extends, *true_branch_ref, *false_branch_ref]);
                }
                SemanticNodeData::InstantiationRef { args, .. } => {
                    stack.extend(args.iter().copied());
                }
                SemanticNodeData::MergedDecl { contributors } => {
                    stack.extend(contributors.iter().copied());
                }
                SemanticNodeData::SyntheticBinding { value_node, .. } => {
                    stack.push(SemanticNodeId(*value_node));
                }
                SemanticNodeData::TypeParam {
                    constraint,
                    default,
                    ..
                } => {
                    stack.extend(constraint.iter().copied());
                    stack.extend(default.iter().copied());
                }
                SemanticNodeData::TypeOf(_)
                | SemanticNodeData::BareRef(_)
                | SemanticNodeData::ImportType(_) => {
                    stack.extend(data.carrier_type_args().iter().copied());
                }
                SemanticNodeData::Primitive(_)
                | SemanticNodeData::Literal(_)
                | SemanticNodeData::EnumLiteral(_)
                | SemanticNodeData::Opaque(_)
                | SemanticNodeData::Infer { .. }
                | SemanticNodeData::InferRef { .. }
                | SemanticNodeData::DeclRef { .. }
                // The nominal terminal's payload is a scalar identity — no
                // infer-bearing child and no carrier args to descend.
                | SemanticNodeData::TypeOfNominal(_)
                // The sealed callable carrier never carries an `infer`
                // placeholder.
                | SemanticNodeData::DeferredCallable(_)
                | SemanticNodeData::RawFallback { .. } => {}
            }
        }
        false
    }

    fn try_relation_projection(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut [InferBinding],
        occurrence: InferenceOccurrence,
    ) -> Option<RelationResult> {
        let projection = match occurrence.variance {
            VariancePhase::Covariant => self
                .relation_projection_target(target)
                .then_some((target, source)),
            VariancePhase::Contravariant => self
                .relation_projection_target(source)
                .then_some((source, target)),
            VariancePhase::Invariant => {
                if self.relation_projection_target(target) {
                    Some((target, source))
                } else {
                    self.relation_projection_target(source)
                        .then_some((source, target))
                }
            }
        };
        let projection = projection?;
        Some(
            if self.relation_projection_deposit(projection.0, projection.1, occurrence) {
                assignable(bindings)
            } else {
                RelationResult::Unknown
            },
        )
    }

    fn relate_pair_alternatives(
        &self,
        alternatives: &[(SemanticNodeId, SemanticNodeId)],
        bindings: &mut Vec<InferBinding>,
        position: InferPosition,
    ) -> RelationResult {
        self.relate_pair_alternatives_with_freshness(alternatives, bindings, position, false)
    }

    fn relate_union_target_alternatives(
        &self,
        alternatives: &[(SemanticNodeId, SemanticNodeId)],
        bindings: &mut Vec<InferBinding>,
        position: InferPosition,
    ) -> RelationResult {
        if let Some(result) = self.union_target_contains_literal_source(alternatives) {
            return result;
        }
        self.relate_pair_alternatives_with_freshness(alternatives, bindings, position, true)
    }

    /// The checker's `typeRelatedToDiscriminatedType`: an object `source`
    /// whose discriminant properties — those a member of the target union
    /// `members` declares with a unit type — hold unions of unit types is
    /// related once per combination of those units, each combination
    /// narrowing the source's discriminants to it (`{ kind: "cat" | "dog" }`
    /// fits `{ kind: "cat" } | { kind: "dog" }`). At most 25 combinations
    /// are generated, as the checker's limit. `None` when the source is not
    /// an object, declares no such discriminant, or has too many
    /// combinations.
    fn relate_discriminated_object_source(
        &self,
        source: SemanticNodeId,
        members: &[SemanticNodeId],
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult> {
        const MAX_DISCRIMINATED_COMBINATIONS: usize = 25;
        let graph = self.graph();
        let source = match self.unwrap_identity_carrier_for_relation(source) {
            IdentityCarrierUnwrap::Concrete(source) => source,
            IdentityCarrierUnwrap::Unresolvable => return None,
        };
        let source_view = match graph.node_data(source)?.as_ref() {
            SemanticNodeData::Object(view) => view.clone(),
            _ => return None,
        };
        let transit = ProjectionReductionContext::structural_transit_with_mode(
            crate::semantic_query::ProjectionMode::Navigate,
        );
        let target_views: Vec<SurfaceView> = members
            .iter()
            .filter_map(|member| {
                match self.normalize_node_for_structural_fact_demand(*member, transit) {
                    super::evaluate::StructuralFactDemandOutcome::Complete(node) => {
                        match graph.node_data(node)?.as_ref() {
                            SemanticNodeData::Object(view) => Some(view.clone()),
                            _ => None,
                        }
                    }
                    _ => None,
                }
            })
            .collect();
        let is_unit = |node: SemanticNodeId| {
            matches!(
                graph.node_data(node).as_deref(),
                Some(
                    SemanticNodeData::Literal(_)
                        | SemanticNodeData::EnumLiteral(_)
                        | SemanticNodeData::Primitive(
                            PrimitiveKind::Null | PrimitiveKind::Undefined
                        )
                )
            )
        };
        // The unit constituents of a discriminant value: its literals, or
        // `boolean` as `true | false`.
        let units_of = |node: SemanticNodeId| -> Option<Vec<SemanticNodeId>> {
            let literal = |value: bool| {
                graph.intern_node(SemanticNodeData::Literal(LiteralValue::Boolean(value)))
            };
            let arms: Vec<SemanticNodeId> = match graph.node_data(node)?.as_ref() {
                SemanticNodeData::Union(arms) => arms.iter().copied().collect(),
                _ => vec![node],
            };
            let mut units = Vec::new();
            for arm in arms {
                if matches!(
                    graph.node_data(arm).as_deref(),
                    Some(SemanticNodeData::Primitive(PrimitiveKind::Boolean))
                ) {
                    units.push(literal(true));
                    units.push(literal(false));
                } else if is_unit(arm) {
                    units.push(arm);
                } else {
                    return None;
                }
            }
            Some(units)
        };
        let mut discriminants: Vec<(usize, Vec<SemanticNodeId>)> = Vec::new();
        for (index, member) in source_view.positive_members().iter().enumerate() {
            if member.optional || member.method_kind.is_some() {
                continue;
            }
            let discriminant = target_views.iter().any(|view| {
                view.positive_members().iter().any(|target| {
                    target.key == member.key
                        && target.method_kind.is_none()
                        && units_of(target.value).is_some()
                })
            });
            if !discriminant {
                continue;
            }
            let Some(units) = units_of(member.value) else {
                continue;
            };
            if units.len() > 1 {
                discriminants.push((index, units));
            }
        }
        if discriminants.is_empty() {
            return None;
        }
        let combinations = discriminants
            .iter()
            .try_fold(1usize, |count, (_, units)| count.checked_mul(units.len()))?;
        if combinations > MAX_DISCRIMINATED_COMBINATIONS {
            return None;
        }
        let mut any_unknown = false;
        for combination in 0..combinations {
            let mut rest = combination;
            let mut narrowed: Vec<crate::semantic_query::SurfaceMember> = source_view
                .positive_members()
                .iter()
                .map(crate::semantic_query::SurfaceMember::clone)
                .collect::<Vec<_>>();
            for (index, units) in &discriminants {
                narrowed[*index].value = units[rest % units.len()];
                rest /= units.len();
            }
            let narrowed = graph.intern_node(SemanticNodeData::Object(
                source_view
                    .clone()
                    .with_positive_members(Arc::from(narrowed.into_boxed_slice())),
            ));
            let alternatives: Vec<_> = members.iter().map(|member| (narrowed, *member)).collect();
            match self.relate_union_target_alternatives(
                &alternatives,
                bindings,
                InferPosition::Covariant,
            ) {
                RelationResult::Assignable { .. } => {}
                RelationResult::Unknown => any_unknown = true,
                RelationResult::NotAssignable => return Some(RelationResult::NotAssignable),
            }
        }
        Some(if any_unknown {
            RelationResult::Unknown
        } else {
            assignable(bindings)
        })
    }

    /// A literal source that IS one of a union target's arms relates to the
    /// union through that arm, as the checker's `containsType` test answers
    /// before it relates any arm (`unionOrIntersectionRelatedTo`), so
    /// excluding one member of an `N`-member literal union and relating the
    /// rest back costs one pass over the arms per member instead of one
    /// relation per preceding arm. `None` — the arms are related in order —
    /// while an inference session collects, or when an arm before the
    /// identical one is anything but a literal or a primitive: only then is
    /// the ordered loop's answer certainly this one, `Assignable` with no
    /// binding (a literal or primitive arm binds nothing, and the identical
    /// arm is assignable on identity).
    fn union_target_contains_literal_source(
        &self,
        alternatives: &[(SemanticNodeId, SemanticNodeId)],
    ) -> Option<RelationResult> {
        let (source, _) = alternatives.first()?;
        if self.dispatch_txn.borrow().active_session().is_some() {
            return None;
        }
        let graph = self.graph();
        if !matches!(
            graph.node_data(*source).as_deref(),
            Some(SemanticNodeData::Literal(_))
        ) {
            return None;
        }
        for (_, arm) in alternatives {
            if arm == source {
                return Some(assignable(&[]));
            }
            if !matches!(
                graph.node_data(*arm).as_deref(),
                Some(SemanticNodeData::Literal(_) | SemanticNodeData::Primitive(_))
            ) {
                return None;
            }
        }
        None
    }

    fn relate_pair_alternatives_with_freshness(
        &self,
        alternatives: &[(SemanticNodeId, SemanticNodeId)],
        bindings: &mut Vec<InferBinding>,
        position: InferPosition,
        excess_prepass_completed: bool,
    ) -> RelationResult {
        let relate =
            |source: SemanticNodeId, target: SemanticNodeId, bindings: &mut Vec<InferBinding>| {
                if excess_prepass_completed {
                    self.relate_union_arm_after_excess_prepass(source, target, bindings, position)
                } else {
                    self.relate_member(source, target, bindings, position)
                }
            };
        if self.relation_session_reads_candidates_only() {
            for &(source, target) in alternatives {
                if !self.charge_relation_work(1) {
                    return RelationResult::Unknown;
                }
                let _ = relate(source, target, bindings);
            }
            return assignable(bindings);
        }
        let session = self.relation_session_active();
        // Inference visits every union constituent; a successful constructor
        // cannot hide a stronger candidate from a callable constituent.
        let collect_all = excess_prepass_completed && session;
        // The one alternative the source may relate to infers as the
        // checker infers to a union's members (`inferToMultipleTypes`): an
        // undecided alternative's candidates stand while no other
        // alternative relates or stays undecided — `((value: U) => R) |
        // null | undefined` against a callback still infers `R` when `U` is
        // an outer `infer`. The verdict stays undecided.
        let mut standing: Option<(Option<SessionCheckpoint>, usize)> = None;
        let mut any_assignable = false;
        let mut any_unknown = false;
        for (source, target) in alternatives {
            // Each alternative is relation work of its own, whether or not
            // it enters a worklist.
            if !self.charge_relation_work(1) {
                return RelationResult::Unknown;
            }
            let mut checkpoint = self.relation_session_checkpoint();
            let mut bindings_len = bindings.len();
            let mut result = relate(*source, *target, bindings);
            let relating_after_standing = if matches!(result, RelationResult::Assignable { .. }) {
                standing.take()
            } else {
                None
            };
            if let Some((standing, standing_len)) = relating_after_standing {
                // The relating alternative's candidates stand alone.
                self.relation_session_rollback(&standing);
                bindings.truncate(standing_len);
                if !collect_all {
                    return relate(*source, *target, bindings);
                }
                checkpoint = self.relation_session_checkpoint();
                bindings_len = bindings.len();
                result = relate(*source, *target, bindings);
            }
            match result {
                result @ RelationResult::Assignable { .. } => {
                    if !collect_all {
                        return result;
                    }
                    any_assignable = true;
                }
                RelationResult::Unknown => {
                    if session && !any_unknown && !any_assignable {
                        standing = Some((checkpoint, bindings_len));
                    } else {
                        self.relation_session_rollback(&checkpoint);
                        bindings.truncate(bindings_len);
                        if let Some((standing, standing_len)) = standing.take() {
                            self.relation_session_rollback(&standing);
                            bindings.truncate(standing_len);
                        }
                    }
                    any_unknown = true;
                }
                RelationResult::NotAssignable => {
                    self.relation_session_rollback(&checkpoint);
                    bindings.truncate(bindings_len);
                }
            }
        }
        if any_assignable {
            assignable(bindings)
        } else if any_unknown {
            RelationResult::Unknown
        } else {
            RelationResult::NotAssignable
        }
    }

    /// Relate an intersection `source` none of whose constituents is
    /// assignable to the object `target` on its own, as the one object the
    /// constituents compose — TypeScript's structural fallback for an
    /// intersection source (measured on the pinned checker: over `interface
    /// QA { qa: 1 }` and `interface QB { qb: 2 }`, `QA & QB extends { qa:
    /// 1; qb: 2 }` is true though neither arm is). The composition is the
    /// shared surface reader's; one it cannot produce leaves the pair
    /// undecided, since no constituent's failure proves the whole fails.
    fn relate_composed_intersection(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        let Some((_, composed)) = self.resolve_typeinfo_surface_view_with_node(
            source,
            ProjectionReductionContext::structural_transit(),
        ) else {
            return RelationResult::Unknown;
        };
        if composed == source
            || !matches!(
                self.graph().node_data(composed).as_deref(),
                Some(SemanticNodeData::Object(_))
            )
        {
            return RelationResult::Unknown;
        }
        self.relate_member(composed, target, bindings, InferPosition::Covariant)
    }

    fn relate_signature_alternatives(
        &self,
        source_signatures: &[SemanticNodeId],
        target_signature: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        let alternatives: Vec<_> = source_signatures
            .iter()
            .map(|source| (*source, target_signature))
            .collect();
        if self.infers_from_last_source_signature(target_signature) {
            return self.relate_overloads_inferring_from_last(
                &alternatives,
                bindings,
                InferPosition::Covariant,
            );
        }
        self.relate_pair_alternatives(&alternatives, bindings, InferPosition::Covariant)
    }

    /// An overloaded source against an inferring signature target
    /// (`inferFromSignatures`): only the source's LAST signature infers.
    /// It is related first and keeps its deposits when it holds; any
    /// other overload then decides assignability alone, its deposits
    /// rolled back — `((x: unknown) => x is A) & ((x: unknown) => false)`
    /// is assignable to `(x: unknown) => x is S` and infers nothing, so
    /// `S` is `unknown`.
    fn relate_overloads_inferring_from_last(
        &self,
        alternatives: &[(SemanticNodeId, SemanticNodeId)],
        bindings: &mut Vec<InferBinding>,
        position: InferPosition,
    ) -> RelationResult {
        let Some(((last_source, last_target), rest)) = alternatives.split_last() else {
            return RelationResult::NotAssignable;
        };
        let mut any_unknown = false;
        let checkpoint = self.relation_session_checkpoint();
        let bindings_len = bindings.len();
        match self.relate_member(*last_source, *last_target, bindings, position) {
            result @ RelationResult::Assignable { .. } => return result,
            RelationResult::Unknown => any_unknown = true,
            RelationResult::NotAssignable => {}
        }
        self.relation_session_rollback(&checkpoint);
        bindings.truncate(bindings_len);
        // Inference reads the last signature whatever its assignability, as
        // the checker's `inferFromSignature` does before assignability is
        // checked: `callS(o)` over `callS<R>(f: (x: string) => R)` with `o`
        // overloaded `(x: string): 1; (x: number): 0` infers `R` as `0`,
        // and the call then fails with that inference. A conditional type's
        // `infer` then relates the other overloads to its `extends` type
        // instantiated with that inference: over `f` overloaded `(x:
        // string): 1; (x: number): 2`, `typeof f extends (x: string) =>
        // infer R ? R : 0` infers `R` as `2`, no overload is assignable to
        // `(x: string) => 2`, and the false branch answers `0`.
        // A parameter the last signature binds several times keeps the
        // relation's own verdict: its fixation is the session's.
        let inferred_from = bindings.len();
        let before_inference = self.relation_session_checkpoint();
        self.infer_from_signature_parts(*last_source, *last_target, bindings);
        let instantiated = if self.call_session_active() {
            None
        } else {
            let single = self.single_deposit_bindings(&bindings[inferred_from..]);
            if single.is_none() {
                self.relation_session_rollback(&before_inference);
                bindings.truncate(inferred_from);
            }
            single
        };
        let bindings_len = bindings.len();
        for (source, target) in rest {
            let target = match &instantiated {
                Some(inferred) => self.substitute_bindings(*target, inferred),
                None => *target,
            };
            let checkpoint = self.relation_session_checkpoint();
            let result = self.relate_member(*source, target, bindings, position);
            self.relation_session_rollback(&checkpoint);
            bindings.truncate(bindings_len);
            match result {
                RelationResult::Assignable { .. } => return assignable(bindings),
                RelationResult::Unknown => any_unknown = true,
                RelationResult::NotAssignable => {}
            }
        }
        if any_unknown {
            RelationResult::Unknown
        } else {
            RelationResult::NotAssignable
        }
    }

    /// `deposits` when they bind each parameter once, the instantiation a
    /// conditional type's `extends` type is then read under; `None` when a
    /// parameter holds several candidates, whose fixation is the session's.
    fn single_deposit_bindings(&self, deposits: &[InferBinding]) -> Option<Vec<InferBinding>> {
        let mut seen = FxHashSet::default();
        deposits
            .iter()
            .all(|binding| seen.insert(binding.param))
            .then(|| deposits.to_vec())
    }

    /// Whether the active inference session infers a call's type
    /// parameters.
    fn call_session_active(&self) -> bool {
        self.dispatch_txn
            .borrow()
            .active_session()
            .is_some_and(|session| {
                session.context_key().pass_kind
                    == crate::semantic_query::InferencePassKind::CallApplicability
            })
    }

    /// Infer from a non-generic `source` signature to the signature
    /// `target` position by position, keeping every deposit whatever each
    /// position's relation answers (`inferFromSignature`: the parameters
    /// contravariantly, then the return).
    fn infer_from_signature_parts(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) {
        let returns = |signature: SemanticNodeId| match self.graph().node_data(signature).as_deref()
        {
            Some(SemanticNodeData::Signature {
                kind,
                type_parameters,
                return_type,
                ..
            }) => Some((*kind, type_parameters.is_empty(), *return_type)),
            _ => None,
        };
        let (Some((_, true, source_return)), Some((kind, _, target_return))) =
            (returns(source), returns(target))
        else {
            return;
        };
        let Ok(plan) = self.signature_comparison_plan(source, target, kind, false) else {
            return;
        };
        for (source_param, target_param) in plan.positions {
            let _ = self.relate_member(
                target_param,
                source_param,
                bindings,
                InferPosition::ContravariantParam,
            );
        }
        let _ = self.relate_member(
            source_return,
            target_return,
            bindings,
            InferPosition::Return,
        );
    }

    /// The signature pair compared by the relation. A generic source relates as it is instantiated
    /// in the target's context (`compareSignaturesRelated`); a relation of
    /// comparability (which erases generics) keeps the source as it is.
    /// Under an inference session a generic source infers as its base
    /// signature (`inferFromSignatures` reads `getBaseSignature`: `<T>(x:
    /// T) => T` against `(...a: infer A) => infer R` infers `[x: unknown]`
    /// and `unknown`) — unless the target is generic itself and the
    /// session's verdict is read: the target's own type parameters are no
    /// inference site of the session, so the pair relates as it does outside
    /// one (`callWith(id, 3)` over `callWith<T>(f: <U>(x: U) => U, x: T)`).
    /// A session read for its candidates alone (`inferTypes` inside
    /// `instantiateSignatureInContextOf`) reads the base signature against
    /// an erased generic target too, as `inferFromSignatures` does: instantiating
    /// the source in the target's context would open one more inference per
    /// generic method the pair's members hold — a thenable's `then` over
    /// another's, each callback's return naming the thenable again — one
    /// native level deeper each. `None` when the base signature cannot be
    /// read.
    fn signature_relation_pair(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        kind: crate::semantic_query::SignatureKind,
    ) -> Option<(SemanticNodeId, SemanticNodeId)> {
        if self.current_relation_kind() == RelationKind::Comparable {
            return Some((source, target));
        }
        if !self.relation_session_active()
            || (self.signature_is_generic(target) && !self.relation_session_reads_candidates_only())
        {
            if !self.signature_is_generic(source) {
                return Some((source, target));
            }
            let canonical = self.canonical_signature(target)?;
            return match self.in_context_instantiation(source, canonical, kind) {
                super::signature_instantiation::InContextInstantiation::Instantiated(
                    instantiated,
                ) => Some((instantiated, canonical)),
                // A target naming a conditional's `infer` declaration
                // (`then`'s callback reading the `U` of
                // `PromiseLike<infer U>`) gives the instantiation's own
                // session an inference only the conditional's takes, so
                // the uninstantiated pair would decide what it never
                // related: undecided.
                super::signature_instantiation::InContextInstantiation::Unsettled
                    if self.relation_session_active() && self.subtree_contains_infer(canonical) =>
                {
                    None
                }
                _ => Some((source, canonical)),
            };
        }
        // inferFromSignatures compares the source's base signature with
        // the target's erased signature. Target-local parameters are not
        // sites of the enclosing collector, even when a recursive method
        // reads the same declaration through another owner instantiation.
        let reversed = self.relation_session_reads_candidates_only()
            && self.relation_current_occurrence().variance == VariancePhase::Contravariant;
        let (source, target) = if reversed {
            (target, source)
        } else {
            (source, target)
        };
        let source = if self.signature_is_generic(source) {
            self.base_signature(source)?
        } else {
            source
        };
        let target = self.erased_signature(target);
        Some(if reversed {
            (target, source)
        } else {
            (source, target)
        })
    }

    /// Whether the active inference session reads its relations for their
    /// candidates alone ([`InferenceVerdictUse::CandidatesOnly`]).
    ///
    /// [`InferenceVerdictUse::CandidatesOnly`]: crate::semantic_query::InferenceVerdictUse::CandidatesOnly
    pub(super) fn relation_session_reads_candidates_only(&self) -> bool {
        self.dispatch_txn
            .borrow()
            .active_session()
            .is_some_and(|session| {
                session.context_key().verdict_use
                    == crate::semantic_query::InferenceVerdictUse::CandidatesOnly
            })
    }

    /// Whether `signature` declares type parameters of its own.
    fn signature_is_generic(&self, signature: SemanticNodeId) -> bool {
        matches!(
            self.graph().node_data(signature).as_deref(),
            Some(SemanticNodeData::Signature { type_parameters, .. }) if !type_parameters.is_empty()
        )
    }

    /// Whether relating an overloaded source to `target` infers the
    /// target's `infer` sites or a call's type parameters: the checker's
    /// `inferFromSignatures` reads the source's LAST signature, so `(() =>
    /// A) & (() => B)` against `() => infer R` infers `B`, `((x: unknown)
    /// => x is A) & ((x: unknown) => x is B)` against `(x: any) => x is
    /// infer U` infers `B`, and the same source handed to `takes<S>(g: (x:
    /// unknown) => x is S)` infers `S` as `B`. The overloads are then
    /// tried last first.
    fn infers_from_last_source_signature(&self, target: SemanticNodeId) -> bool {
        self.relation_session_active()
            && matches!(
                self.graph().node_data(target).as_deref(),
                Some(SemanticNodeData::Signature { .. })
            )
    }

    /// The reverse mapping a relation into `target` makes: `target` is a
    /// homomorphic mapped type over a parameter the active session infers,
    /// a conditional's `infer` declaration and a call's type parameter
    /// alike, with no reverse mapping of it already in flight.
    fn reverse_mapping_target(&self, target: SemanticNodeId) -> Option<ReverseHomomorphicSpec> {
        if !self.relation_session_active()
            || !matches!(
                self.graph().node_data(target).as_deref(),
                Some(SemanticNodeData::Mapped { .. })
            )
        {
            return None;
        }
        let graph = self.graph();
        let spec = self.reverse_homomorphic_spec(target, |node| {
            matches!(
                graph.node_data(node).as_deref(),
                Some(SemanticNodeData::Infer { .. } | SemanticNodeData::TypeParam { .. })
            ) && self
                .dispatch_txn
                .borrow()
                .active_session()
                .is_some_and(|session| session.infers(node))
        })?;
        let in_flight = self
            .dispatch_txn
            .borrow()
            .active_session()
            .is_some_and(|session| session.reverse_in_flight(target));
        (!in_flight).then_some(spec)
    }

    /// `target`, a key-remapped mapped type (`as` clause) over `keyof T`
    /// for a parameter `T` the active session infers, with `T` replaced by
    /// what an uninferred parameter fixes to — its constraint, else
    /// `unknown`: the checker infers nothing through a mapped type with a
    /// name type (`inferToMappedType` is skipped, and its generic keys name
    /// no member), so the relation is the one to that instantiation. `None`
    /// for any other target.
    fn remapped_mapping_without_inference(&self, target: SemanticNodeId) -> Option<SemanticNodeId> {
        if !self.relation_session_active() {
            return None;
        }
        let graph = self.graph();
        let mapper = match graph.node_data(target).as_deref() {
            Some(SemanticNodeData::Mapped { mapper, .. }) if mapper.name_remap.is_some() => {
                mapper.clone()
            }
            _ => return None,
        };
        let key_space = self.peel_relation_alias(mapper.key_space)?;
        let base = match graph.node_data(key_space).as_deref() {
            Some(SemanticNodeData::KeyOf { base }) => self.peel_relation_alias(*base)?,
            _ => return None,
        };
        let constraint = match graph.node_data(base).as_deref() {
            Some(
                SemanticNodeData::Infer { constraint, .. }
                | SemanticNodeData::TypeParam { constraint, .. },
            ) => *constraint,
            _ => return None,
        };
        let constraint = {
            let txn = self.dispatch_txn.borrow();
            let session = txn.active_session()?;
            if !session.infers(base) {
                return None;
            }
            constraint.or_else(|| session.declared_constraint(base))
        };
        let fixed = constraint.unwrap_or_else(|| {
            graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::Unknown))
        });
        let instantiated = self.substitute_semantic_type_param(target, base, fixed);
        Some(
            self.evaluate_deferred_semantic_node_with_context(
                instantiated,
                ProjectionReductionContext::structural_transit_with_mode(
                    crate::semantic_query::ProjectionMode::Navigate,
                ),
            )
            .into_active_query_build_node(self),
        )
    }

    /// Run one reverse mapping inside its own session journals
    /// ([`Self::relate_reverse_homomorphic`]).
    fn relate_reverse_mapping(
        &self,
        source: SemanticNodeId,
        spec: ReverseHomomorphicSpec,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        let opened = self
            .dispatch_txn
            .borrow_mut()
            .active_session_mut()
            .is_some_and(|session| session.open_reverse_frame(spec.clone()));
        if !opened {
            return RelationResult::Unknown;
        }
        let result = self.relate_reverse_homomorphic(source, &spec, bindings);
        if let Some(session) = self.dispatch_txn.borrow_mut().active_session_mut() {
            session.close_reverse_frame();
        }
        result
    }

    /// Recover the input of an exact homomorphic mapped target. The only
    /// externally visible output is the normal relation verdict; recovered
    /// values and the aggregate candidate stay in the active session.
    fn relate_reverse_homomorphic(
        &self,
        source: SemanticNodeId,
        spec: &ReverseHomomorphicSpec,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        let source = match self.unwrap_identity_carrier_for_relation(source) {
            IdentityCarrierUnwrap::Concrete(source) => source,
            IdentityCarrierUnwrap::Unresolvable => return RelationResult::Unknown,
        };
        if !self.relation_reverse_source_inputs_are_semantically_resolved(source) {
            return RelationResult::Unknown;
        }
        let overall_checkpoint = self.relation_session_checkpoint();
        let Some(checkpoint) = overall_checkpoint.as_ref() else {
            return RelationResult::Unknown;
        };
        let bindings_len = bindings.len();
        let graph = self.graph();
        let source_shape = match graph.node_data(source).as_deref() {
            Some(SemanticNodeData::Object(view)) => {
                if view.has_known_index_signature() && view.index_signatures.is_empty() {
                    self.relation_session_rollback(&overall_checkpoint);
                    return RelationResult::Unknown;
                }
                ReverseSourceShape::Object
            }
            Some(SemanticNodeData::Array { readonly, .. }) => ReverseSourceShape::Array {
                readonly: *readonly,
            },
            Some(SemanticNodeData::Tuple { readonly, .. }) => ReverseSourceShape::Tuple {
                readonly: *readonly,
            },
            _ => {
                self.relation_session_rollback(&overall_checkpoint);
                return RelationResult::Unknown;
            }
        };

        let relation = match graph.node_data(source).as_deref() {
            Some(SemanticNodeData::Object(view)) => {
                let members = view
                    .positive_members()
                    .iter()
                    .map(crate::semantic_query::SurfaceMember::clone)
                    .collect::<Vec<_>>();
                let index_signatures = view
                    .index_signatures
                    .iter()
                    .map(crate::semantic_query::IndexSignature::clone)
                    .collect::<Vec<_>>();
                let mut verdict = assignable(bindings);
                for member in members {
                    let Some(optional) =
                        reverse_optional(member.optional, spec.modifiers.optionality)
                    else {
                        verdict = RelationResult::NotAssignable;
                        break;
                    };
                    let Some(readonly) = reverse_readonly(member.readonly, spec.modifiers.readonly)
                    else {
                        verdict = RelationResult::NotAssignable;
                        break;
                    };
                    let Some(known_key) = member.key.cloned_known() else {
                        verdict = RelationResult::Unknown;
                        break;
                    };
                    let key = match known_key {
                        crate::semantic_query::PropertyKey::String(name) => graph.intern_node(
                            SemanticNodeData::Literal(LiteralValue::String(name.to_string())),
                        ),
                        crate::semantic_query::PropertyKey::Number(number) => graph.intern_node(
                            SemanticNodeData::Literal(LiteralValue::Number(number.get() as f64)),
                        ),
                        crate::semantic_query::PropertyKey::UniqueSymbol(_) => {
                            verdict = RelationResult::Unknown;
                            break;
                        }
                    };
                    verdict = self.recover_reverse_projection(
                        member.value,
                        key,
                        spec,
                        bindings,
                        move |value| {
                            let mut recovered = member;
                            recovered.value = value;
                            recovered.optional = optional;
                            recovered.readonly = readonly;
                            ReverseRecoveredEntry::ObjectMember { member: recovered }
                        },
                    );
                    if !matches!(verdict, RelationResult::Assignable { .. }) {
                        break;
                    }
                }
                if matches!(verdict, RelationResult::Assignable { .. }) {
                    for signature in index_signatures {
                        let Some(readonly) =
                            reverse_readonly(signature.readonly, spec.modifiers.readonly)
                        else {
                            verdict = RelationResult::NotAssignable;
                            break;
                        };
                        let key = signature.key_type;
                        verdict = self.recover_reverse_projection(
                            signature.value_type,
                            key,
                            spec,
                            bindings,
                            move |value| {
                                let mut recovered = signature;
                                recovered.value_type = value;
                                recovered.readonly = readonly;
                                ReverseRecoveredEntry::IndexSignature {
                                    signature: recovered,
                                }
                            },
                        );
                        if !matches!(verdict, RelationResult::Assignable { .. }) {
                            break;
                        }
                    }
                }
                verdict
            }
            Some(SemanticNodeData::Array { element, .. }) => {
                let number_key =
                    graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::Number));
                self.recover_reverse_projection(*element, number_key, spec, bindings, |value| {
                    ReverseRecoveredEntry::ArrayElement { value }
                })
            }
            Some(SemanticNodeData::Tuple { elements, .. }) => {
                let elements = elements
                    .iter()
                    .map(crate::semantic_query::TupleElement::copy)
                    .collect::<Vec<_>>();
                let mut verdict = assignable(bindings);
                let mut variadic_key_domain = false;
                for (index, element) in elements.into_iter().enumerate() {
                    let Some(optional) =
                        reverse_optional(element.optional, spec.modifiers.optionality)
                    else {
                        verdict = RelationResult::NotAssignable;
                        break;
                    };
                    if element.rest {
                        variadic_key_domain = true;
                        let rest = match self.unwrap_identity_carrier_for_relation(element.value) {
                            IdentityCarrierUnwrap::Concrete(rest) => rest,
                            IdentityCarrierUnwrap::Unresolvable => {
                                verdict = RelationResult::Unknown;
                                break;
                            }
                        };
                        let Some(rest_data) = graph.node_data(rest) else {
                            verdict = RelationResult::Unknown;
                            break;
                        };
                        let (rest_element, rest_readonly) = match rest_data.as_ref() {
                            SemanticNodeData::Array { element, readonly } => (*element, *readonly),
                            _ => {
                                verdict = RelationResult::Unknown;
                                break;
                            }
                        };
                        drop(rest_data);
                        let key =
                            graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::Number));
                        verdict = self.recover_reverse_projection(
                            rest_element,
                            key,
                            spec,
                            bindings,
                            move |value| {
                                let mut recovered = element;
                                recovered.value = graph.intern_node(SemanticNodeData::Array {
                                    element: value,
                                    readonly: rest_readonly,
                                });
                                recovered.optional = optional;
                                ReverseRecoveredEntry::TupleElement { element: recovered }
                            },
                        );
                    } else {
                        let key = if variadic_key_domain {
                            graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::Number))
                        } else {
                            graph.intern_node(SemanticNodeData::Literal(LiteralValue::String(
                                index.to_string(),
                            )))
                        };
                        verdict = self.recover_reverse_projection(
                            element.value,
                            key,
                            spec,
                            bindings,
                            move |value| {
                                let mut recovered = element;
                                recovered.value = value;
                                recovered.optional = optional;
                                ReverseRecoveredEntry::TupleElement { element: recovered }
                            },
                        );
                    }
                    if !matches!(verdict, RelationResult::Assignable { .. }) {
                        break;
                    }
                }
                verdict
            }
            _ => RelationResult::Unknown,
        };
        if !matches!(relation, RelationResult::Assignable { .. }) {
            self.relation_session_rollback(&overall_checkpoint);
            bindings.truncate(bindings_len);
            return relation;
        }

        let (recovered, partial) = self
            .dispatch_txn
            .borrow()
            .active_session()
            .map(|session| {
                (
                    session.recovered_since(checkpoint),
                    session.reverse_is_partial(),
                )
            })
            .unwrap_or_default();
        let Some(aggregate) = self.assemble_reverse_candidate(source_shape, recovered) else {
            self.relation_session_rollback(&overall_checkpoint);
            bindings.truncate(bindings_len);
            return RelationResult::Unknown;
        };
        let priority = if partial {
            InferenceCandidatePriority::PartialHomomorphicMapped
        } else {
            InferenceCandidatePriority::HomomorphicMapped
        };
        if partial {
            if let Some(session) = self.dispatch_txn.borrow_mut().active_session_mut() {
                session.mark_reverse_partial();
            }
        }
        let deposited =
            self.relation_reverse_aggregate_deposit(spec.base_infer, aggregate, priority);
        if !deposited {
            self.relation_session_rollback(&overall_checkpoint);
            bindings.truncate(bindings_len);
            return RelationResult::Unknown;
        }
        assignable(bindings)
    }

    fn recover_reverse_projection<F>(
        &self,
        source: SemanticNodeId,
        key: SemanticNodeId,
        spec: &ReverseHomomorphicSpec,
        bindings: &mut Vec<InferBinding>,
        recover: F,
    ) -> RelationResult
    where
        F: FnOnce(SemanticNodeId) -> ReverseRecoveredEntry,
    {
        let property_checkpoint = self.relation_session_checkpoint();
        let Some(checkpoint) = property_checkpoint.as_ref() else {
            return RelationResult::Unknown;
        };
        let bindings_len = bindings.len();
        let mut template =
            self.substitute_semantic_type_param(spec.template, spec.mapper_parameter, key);
        // The selected key closes the helper's arguments. Unwrap its authored
        // body before registering projection holes, preserving indexed holes
        // as patterns rather than evaluating them as ordinary member reads.
        let mut seen_templates = FxHashSet::default();
        loop {
            if !seen_templates.insert(template) {
                self.relation_session_rollback(&property_checkpoint);
                return RelationResult::Unknown;
            }
            let identity_and_args = match self.graph().node_data(template).as_deref() {
                Some(SemanticNodeData::Alias(inner)) => {
                    template = *inner;
                    continue;
                }
                Some(SemanticNodeData::InstantiationRef { base, args }) => {
                    Some((base.clone(), Arc::clone(args.as_arc())))
                }
                Some(SemanticNodeData::DeclRef { identity }) => {
                    Some((identity.clone(), Arc::from([])))
                }
                _ => None,
            };
            let Some((identity, args)) = identity_and_args else {
                break;
            };
            let read = self.execute_read(SemanticQueryKey::Instantiate(
                crate::semantic_query::InstantiateKey::new(
                    self.type_slot_for(
                        identity.canonical_id.clone(),
                        identity.owner,
                        identity.decl_name.clone(),
                    ),
                    args,
                    self.instantiate_context_for(
                        &identity.canonical_id,
                        ProjectionReductionContext::structural_transit(),
                    ),
                ),
            ));
            if read.result_is_partial() {
                self.relation_session_rollback(&property_checkpoint);
                return RelationResult::Unknown;
            }
            template = match read.value {
                QueryResult::Value(value) => value,
                _ => {
                    self.relation_session_rollback(&property_checkpoint);
                    return RelationResult::Unknown;
                }
            };
        }
        let projection_probe = self.graph().intern_node(SemanticNodeData::IndexedAccess {
            object: spec.base_infer,
            index: IndexKey::Computed(spec.mapper_parameter),
            origin: crate::semantic_query::IndexedAccessOrigin::Composed,
        });
        let projection_probe =
            self.substitute_semantic_type_param(projection_probe, spec.mapper_parameter, key);
        let expected_index = match self.graph().node_data(projection_probe).as_deref() {
            Some(SemanticNodeData::IndexedAccess { index, .. }) => index.clone(),
            _ => {
                self.relation_session_rollback(&property_checkpoint);
                return RelationResult::Unknown;
            }
        };
        let projection_targets =
            self.discover_reverse_projection_targets(template, spec.base_infer, &expected_index);
        let registered = self
            .dispatch_txn
            .borrow_mut()
            .active_session_mut()
            .is_some_and(|session| session.register_projection_targets(&projection_targets));
        if !registered {
            self.relation_session_rollback(&property_checkpoint);
            return RelationResult::Unknown;
        }

        let relation = self.relate_member(source, template, bindings, InferPosition::Covariant);
        if !matches!(relation, RelationResult::Assignable { .. }) {
            self.relation_session_rollback(&property_checkpoint);
            bindings.truncate(bindings_len);
            return relation;
        }
        let candidates = self
            .dispatch_txn
            .borrow()
            .active_session()
            .map(|session| session.projection_candidates_since(checkpoint))
            .unwrap_or_default();
        let winning = super::inference::winning_candidates(&candidates);
        let projection_recovered = !winning.is_empty();
        let recovered = if projection_recovered {
            let (candidate_nodes, variance) = winning.inferred_from();
            self.relation_combine_candidates(candidate_nodes, variance)
        } else {
            self.graph()
                .intern_node(SemanticNodeData::Primitive(PrimitiveKind::Unknown))
        };
        let mut txn = self.dispatch_txn.borrow_mut();
        let Some(session) = txn.active_session_mut() else {
            drop(txn);
            self.relation_session_rollback(&property_checkpoint);
            bindings.truncate(bindings_len);
            return RelationResult::Unknown;
        };
        if !projection_recovered {
            session.mark_reverse_partial();
        }
        session.push_recovered(recover(recovered));
        assignable(bindings)
    }

    fn assemble_reverse_candidate(
        &self,
        source: ReverseSourceShape,
        recovered: Vec<ReverseRecoveredEntry>,
    ) -> Option<SemanticNodeId> {
        let graph = self.graph();
        match source {
            ReverseSourceShape::Object => {
                let mut members = Vec::new();
                let mut index_signatures = Vec::new();
                for entry in recovered {
                    match entry {
                        ReverseRecoveredEntry::ObjectMember { member, .. } => {
                            members.push(member);
                        }
                        ReverseRecoveredEntry::IndexSignature { signature, .. } => {
                            index_signatures.push(signature);
                        }
                        _ => return None,
                    }
                }
                let has_index_signature = !index_signatures.is_empty();
                Some(graph.intern_node(SemanticNodeData::Object(
                    crate::semantic_query::surface_view! {
                        members: Arc::from(members.into_boxed_slice()),
                        call_signatures: Arc::from(Vec::<SemanticNodeId>::new().into_boxed_slice()),
                        construct_signatures: Arc::from(Vec::<SemanticNodeId>::new().into_boxed_slice()),
                        index_signatures: Arc::from(index_signatures.into_boxed_slice()),
                        keyspace: None,
                        has_index_signature,
                    },
                )))
            }
            ReverseSourceShape::Array { readonly } => match recovered.as_slice() {
                [ReverseRecoveredEntry::ArrayElement { value, .. }] => {
                    Some(graph.intern_node(SemanticNodeData::Array {
                        element: *value,
                        readonly,
                    }))
                }
                _ => None,
            },
            ReverseSourceShape::Tuple { readonly } => {
                let mut elements = Vec::with_capacity(recovered.len());
                for entry in recovered {
                    match entry {
                        ReverseRecoveredEntry::TupleElement { element, .. } => {
                            elements.push(element);
                        }
                        _ => return None,
                    }
                }
                match self.normalize_tuple_spread(&elements, readonly) {
                    super::build::NormalizedTupleShape::Tuple(elements) => {
                        Some(graph.intern_node(SemanticNodeData::Tuple {
                            elements: crate::semantic_query::PayloadArray::from(
                                elements.into_boxed_slice(),
                            ),
                            readonly,
                        }))
                    }
                    super::build::NormalizedTupleShape::Array(array) => Some(array),
                }
            }
        }
    }

    fn discover_reverse_projection_targets(
        &self,
        root: SemanticNodeId,
        base_infer: SemanticNodeId,
        expected_index: &IndexKey,
    ) -> Vec<SemanticNodeId> {
        let graph = self.graph();
        // An `infer` declaration is read through its binder as well; a type
        // parameter only as itself.
        let (base_name, base_binder) = match graph.node_data(base_infer).as_deref() {
            Some(SemanticNodeData::Infer { name, binder, .. }) => {
                (name.clone(), Some(binder.clone()))
            }
            Some(SemanticNodeData::TypeParam { display_name, .. }) => (display_name.clone(), None),
            _ => return Vec::new(),
        };
        let mut targets = Vec::new();
        let mut visited: FxHashSet<(SemanticNodeId, bool)> = FxHashSet::default();
        let mut stack = vec![(root, false)];
        while let Some((node, shadowed)) = stack.pop() {
            if !visited.insert((node, shadowed)) {
                continue;
            }
            let Some(data) = graph.node_data(node) else {
                continue;
            };
            match data.as_ref() {
                SemanticNodeData::IndexedAccess { object, index, .. } => {
                    if !shadowed
                        && index == expected_index
                        && self.reverse_projection_object_matches(
                            *object,
                            base_infer,
                            base_binder.clone(),
                        )
                    {
                        targets.push(node);
                    }
                    stack.push((*object, shadowed));
                    if let IndexKey::Computed(index) = index {
                        stack.push((*index, shadowed));
                    }
                }
                SemanticNodeData::Mapped { source, mapper } => {
                    stack.push((*source, shadowed));
                    stack.push((mapper.key_space, shadowed));
                    let mapper_shadows = matches!(
                        graph.node_data(mapper.parameter_node).as_deref(),
                        Some(SemanticNodeData::TypeParam { display_name, .. })
                            if display_name.as_ref() == base_name.as_ref()
                    );
                    stack.push((mapper.value_expr, shadowed || mapper_shadows));
                    if let Some(remap) = mapper.name_remap {
                        stack.push((remap, shadowed || mapper_shadows));
                    }
                }
                SemanticNodeData::Conditional {
                    check,
                    extends,
                    true_branch_ref,
                    false_branch_ref,
                    pending,
                    ..
                } => {
                    let conditional_shadows =
                        self.extends_pattern_declares_infer(*extends, base_infer);
                    if let Some(ConditionalReading::Reduced(selected)) =
                        exact_reading(self.conditional_outcome(node))
                    {
                        // Only the true branch is in the scope of the
                        // pattern's `infer` declarations: an answer that is
                        // not the false branch may hold it.
                        let false_branch = self.apply_conditional_branch_pending(
                            *false_branch_ref,
                            pending.as_deref(),
                            false,
                        );
                        stack.push((
                            selected,
                            shadowed || (conditional_shadows && selected != false_branch),
                        ));
                        continue;
                    }
                    stack.push((*check, shadowed));
                    stack.push((*extends, shadowed || conditional_shadows));
                    stack.push((
                        self.apply_conditional_branch_pending(
                            *true_branch_ref,
                            pending.as_deref(),
                            true,
                        ),
                        shadowed || conditional_shadows,
                    ));
                    stack.push((
                        self.apply_conditional_branch_pending(
                            *false_branch_ref,
                            pending.as_deref(),
                            false,
                        ),
                        shadowed,
                    ));
                }
                SemanticNodeData::Signature {
                    params,
                    return_type,
                    type_parameters,
                    predicate,
                    ..
                } => {
                    if shadowed
                        || type_parameters
                            .iter()
                            .any(|parameter| parameter.name.as_ref() == base_name.as_ref())
                    {
                        continue;
                    }
                    for parameter in params.iter() {
                        stack.push((parameter.ty, false));
                    }
                    stack.push((*return_type, false));
                    if let Some(target) = predicate.and_then(|predicate| predicate.ty) {
                        stack.push((target, false));
                    }
                    for parameter in type_parameters.iter() {
                        if let Some(constraint) = parameter.constraint {
                            stack.push((constraint, false));
                        }
                        if let Some(default) = parameter.default {
                            stack.push((default, false));
                        }
                    }
                }
                SemanticNodeData::Alias(inner) => stack.push((*inner, shadowed)),
                composite @ (SemanticNodeData::Union(_) | SemanticNodeData::Intersection(_)) => {
                    let members = composite.composite_members().expect("composite arm");
                    stack.extend(members.iter().map(|member| (*member, shadowed)));
                }
                SemanticNodeData::Array { element, .. } => stack.push((*element, shadowed)),
                SemanticNodeData::Tuple { elements, .. } => {
                    stack.extend(elements.iter().map(|element| (element.value, shadowed)));
                }
                SemanticNodeData::Object(surface) => {
                    stack.extend(
                        surface
                            .positive_members()
                            .iter()
                            .map(|member| (member.value, shadowed)),
                    );
                    stack.extend(
                        surface
                            .call_signatures
                            .iter()
                            .chain(surface.construct_signatures.iter())
                            .map(|signature| (*signature, shadowed)),
                    );
                    for signature in surface.index_signatures.iter() {
                        stack.push((signature.key_type, shadowed));
                        stack.push((signature.value_type, shadowed));
                    }
                    if let Some(keyspace) = surface.keyspace {
                        stack.push((keyspace, shadowed));
                    }
                }
                SemanticNodeData::MergedDecl { contributors } => {
                    stack.extend(
                        contributors
                            .iter()
                            .map(|contributor| (*contributor, shadowed)),
                    );
                }
                SemanticNodeData::TemplateLiteral { expressions, .. } => {
                    stack.extend(expressions.iter().map(|expression| (*expression, shadowed)));
                }
                SemanticNodeData::KeyOf { base } => stack.push((*base, shadowed)),
                SemanticNodeData::InstantiationRef { args, .. } => {
                    stack.extend(args.iter().map(|argument| (*argument, shadowed)));
                }
                other => {
                    stack.extend(
                        other
                            .carrier_type_args()
                            .iter()
                            .map(|argument| (*argument, shadowed)),
                    );
                }
            }
        }
        crate::semantic_query::stable_key::sort_by_stable_key(graph.store(), &mut targets);
        targets.dedup_by(|a, b| {
            crate::semantic_query::stable_key::stable_key_for_node(graph.store(), *a)
                == crate::semantic_query::stable_key::stable_key_for_node(graph.store(), *b)
        });
        targets
    }

    fn reverse_projection_object_matches(
        &self,
        object: SemanticNodeId,
        base_infer: SemanticNodeId,
        base_binder: Option<crate::semantic_query::InferBinderId>,
    ) -> bool {
        let Some(object) = self.peel_relation_alias(object) else {
            return false;
        };
        if object == base_infer {
            return true;
        }
        let Some(data) = self.graph().node_data(object) else {
            return false;
        };
        match data.as_ref() {
            SemanticNodeData::InferRef { binder, .. } => base_binder.as_ref() == Some(binder),
            _ => false,
        }
    }

    // ──────────────────────────────────────────────────────────────────
    // The lattice adapter: full-key sub-relations from the reducer
    // ──────────────────────────────────────────────────────────────────

    /// The full identity of a sub-relation inside the current frame:
    /// inherits the relation kind / policy / freshness / env context of the
    /// nearest open RELATE ancestor — never the untyped top of a mixed
    /// stack. Ordinary direct-infer member judgements remain
    /// session-independent. Reverse-projection judgements retain the frozen
    /// inference context because registered indexed-access targets alter
    /// their reduction and therefore their memo identity.
    fn relation_sub_key(&self, source: SemanticNodeId, target: SemanticNodeId) -> RelateMemoKey {
        let txn = self.dispatch_txn.borrow();
        match txn.reentry().nearest_relate() {
            Some((top, _)) => {
                let inference_context = txn
                    .active_session()
                    .filter(|session| session.reverse_active())
                    .map(|session| session.context_key().clone());
                let mut policy = top.policy;
                // Method variance applies to this signature only. Sticky
                // inference bivariance travels separately in the occurrence.
                if policy.variance == crate::semantic_query::VariancePolicy::DeclaredMethod {
                    policy.variance = txn
                        .relation
                        .strict
                        .unwrap_or(StrictFamilyConfig::TS_STRICT)
                        .variance_policy();
                }
                RelateMemoKey {
                    source,
                    target,
                    relation: top.relation,
                    policy,
                    source_freshness: top.source_freshness,
                    inference_context,
                    context: top.context.clone(),
                }
            }
            None => self.relate_key_for(source, target),
        }
    }

    /// The reducer's sub-relation step (the 8 recursion sites of the
    /// retired hidden path): an in-scope `Infer` occupant binds through
    /// the active session; every other sub-judgement re-enters the SAME
    /// full-key authority ([`Self::execute_relate`]) and folds onto the
    /// reducer's lattice.
    pub(super) fn relate_member(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        position: InferPosition,
    ) -> RelationResult {
        self.relate_member_with_freshness(source, target, bindings, position, None, false)
    }

    /// Relate an ordinary union arm after the enclosing fresh-source frame
    /// has completed its one excess-property prepass. Freshness is consumed
    /// by that enclosing check; carrying it into each arm would rerun a
    /// branch-local excess check and reject names known by sibling arms.
    fn relate_union_arm_after_excess_prepass(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        position: InferPosition,
    ) -> RelationResult {
        self.relate_member_with_freshness(
            source,
            target,
            bindings,
            position,
            Some(crate::semantic_query::FreshnessKey::Regular),
            false,
        )
    }

    /// Relate one arm of an intersection target on its own, as the checker
    /// relates it under `IntersectionState.Target`: the whole intersection
    /// already passed the weak-type check, so the arm skips it.
    fn relate_intersection_target_arm(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        self.relate_member_with_freshness(
            source,
            target,
            bindings,
            InferPosition::Covariant,
            None,
            true,
        )
    }

    fn relate_member_with_freshness(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        position: InferPosition,
        source_freshness: Option<crate::semantic_query::FreshnessKey>,
        intersection_target_arm: bool,
    ) -> RelationResult {
        match self.member_sub_key(
            source,
            target,
            bindings,
            position,
            source_freshness,
            intersection_target_arm,
        ) {
            ControlFlow::Break(result) => result,
            ControlFlow::Continue((key, occurrence)) => {
                self.relate_sub_key(key, occurrence, bindings)
            }
        }
    }

    /// The steps of [`Self::relate_member_with_freshness`] before its
    /// sub-relation enters the authority: a projection, an inference
    /// deposit into the open session, an uncached union source. `Break` is
    /// the result one of them decided; `Continue` the sub-relation's key
    /// and occurrence.
    #[inline(never)]
    fn member_sub_key(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        position: InferPosition,
        source_freshness: Option<crate::semantic_query::FreshnessKey>,
        intersection_target_arm: bool,
    ) -> ControlFlow<RelationResult, (RelateMemoKey, InferenceOccurrence)> {
        let occurrence = self.relation_occurrence(position);
        if let Some(result) = self.try_relation_projection(source, target, bindings, occurrence) {
            return ControlFlow::Break(result);
        }
        let graph = self.graph();
        if self.relation_session_active() {
            match occurrence.variance {
                VariancePhase::Covariant | VariancePhase::Invariant => {
                    // A type parameter the session does not infer is a fixed
                    // type: it relates below as any other type does.
                    if matches!(
                        graph.node_data(target).as_deref(),
                        Some(SemanticNodeData::Infer { .. } | SemanticNodeData::TypeParam { .. })
                    ) && self.relation_deposit(target, source, occurrence)
                    {
                        return ControlFlow::Break(assignable(bindings));
                    }
                }
                VariancePhase::Contravariant => {
                    if matches!(
                        graph.node_data(source).as_deref(),
                        Some(SemanticNodeData::Infer { .. } | SemanticNodeData::TypeParam { .. })
                    ) && self.relation_deposit(source, target, occurrence)
                    {
                        return ControlFlow::Break(assignable(bindings));
                    }
                }
            }
        }
        // A pair the checker relates without caching it opens no frame.
        if source_freshness.is_none() && !intersection_target_arm {
            if let Some(result) =
                self.relate_uncached_union_source(source, target, bindings, position)
            {
                return ControlFlow::Break(result);
            }
        }
        // The discharge substitution rail (re-discharge, design §2.3 step
        // 4): a member of a negatively-closed SCC re-runs against the
        // converged verdicts.
        let mut key = self.relation_sub_key(source, target);
        if let Some(source_freshness) = source_freshness {
            key.source_freshness = source_freshness;
        }
        // Only an intersection target's arm itself skips the weak-type
        // check; a relation it opens, a property's, never does.
        key.policy.intersection_target_arm = intersection_target_arm;
        ControlFlow::Continue((key, occurrence))
    }

    /// Child judgements share the SCC substitution rail before entering
    /// the common authority. The SCC root itself still reruns its body.
    fn relate_sub_key(
        &self,
        key: RelateMemoKey,
        occurrence: InferenceOccurrence,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        if let Some(result) = self.provisional_sub_answer(&key, occurrence, bindings) {
            return result;
        }
        self.relation_result_from_step(
            self.execute_relate_with_occurrence(key, occurrence),
            bindings,
        )
    }

    /// The answer the SCC substitution rail gives a child judgement before
    /// it enters the authority, folded onto `bindings`.
    fn provisional_sub_answer(
        &self,
        key: &RelateMemoKey,
        occurrence: InferenceOccurrence,
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult> {
        {
            let txn = self.dispatch_txn.borrow();
            if !txn.obligations.substitution().is_empty() {
                if let Some(step) =
                    provisional_relate_step(txn.obligations.substitution(), key, occurrence)
                {
                    return Some(match step {
                        RelationStep::Assignable { bindings: sub } => {
                            for binding in sub.iter() {
                                if !bindings
                                    .iter()
                                    .any(|existing| existing.param == binding.param)
                                {
                                    bindings.push(binding.clone());
                                }
                            }
                            assignable(bindings)
                        }
                        RelationStep::NotAssignable => RelationResult::NotAssignable,
                        _ => RelationResult::Unknown,
                    });
                }
            }
        }
        None
    }

    fn relation_result_from_step(
        &self,
        step: RelationStep,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        match step {
            RelationStep::Assumed(_) => {
                // The coinductive hypothesis: assumed to hold; the edge is
                // recorded on the frame.
                assignable(bindings)
            }
            RelationStep::Assignable { bindings: sub } => {
                for binding in sub.iter() {
                    if !bindings.iter().any(|b| b.param == binding.param) {
                        bindings.push(binding.clone());
                    }
                }
                assignable(bindings)
            }
            RelationStep::NotAssignable => RelationResult::NotAssignable,
            RelationStep::Unknown => RelationResult::Unknown,
            RelationStep::BudgetExceeded(cap) => {
                let mut txn = self.dispatch_txn.borrow_mut();
                if let Some(depth) = txn.reentry().depth().checked_sub(1) {
                    txn.reentry_mut().note_budget_edge(depth, cap);
                }
                RelationResult::Unknown
            }
        }
    }

    // ──────────────────────────────────────────────────────────────────
    // The nominal axis: `unique symbol` declaring identity
    // ──────────────────────────────────────────────────────────────────

    /// The NOMINAL identity a node denotes, or `None` when the node carries
    /// no nominal identity of its own (a structural or tag-level subject the
    /// structural half of the relation decides).
    ///
    /// The only nominal type TypeScript has is `unique symbol`: two
    /// `unique symbol` declarations denote DIFFERENT types even though both
    /// widen to the same `symbol` primitive, and one declaration denotes ONE
    /// type however many aliases, imports, or re-exports a reference
    /// travelled through. The declaring
    /// [`verter_type_expr::facts::ValueDeclIdentityPart`] IS that identity.
    /// It is minted from the existing unique-symbol lookup and carried on
    /// the `TypeOf` node, so relation reads are O(1): there is no second
    /// unique-symbol identity type or resolution path.
    pub fn relation_nominal_identity(
        &self,
        node: SemanticNodeId,
    ) -> Option<verter_type_expr::facts::ValueDeclIdentityPart> {
        self.graph()
            .node_data(node)?
            .typeof_nominal_identity()
            .cloned()
    }

    /// The widened (non-nominal) type a nominal subject inhabits — the bare
    /// `symbol` primitive a `unique symbol` declaration widens to.
    ///
    /// Used for a nominal source in assignability, and symmetrically for
    /// comparability. A non-nominal source is never accepted by widening a
    /// nominal assignability target.
    ///
    /// The primitive is INTERNED, never re-queried: the `typeof` key now
    /// answers a `unique symbol` root with the nominal carrier itself (the
    /// carrier IS the type), so re-asking it here would return the carrier
    /// again. The widened inhabitant of a `unique symbol` is by definition
    /// the `symbol` primitive — the exact node the annotation lowers to —
    /// and structural interning mints or finds that one node, with no
    /// second resolution pass.
    fn symbol_primitive(&self) -> SemanticNodeId {
        self.graph()
            .intern_node(SemanticNodeData::Primitive(PrimitiveKind::Symbol))
    }

    /// Whether a node is a nominal (`unique symbol`) `typeof` carrier —
    /// [`Self::relation_nominal_identity`] without the identity clone, for
    /// the tag-test sites that only need the boolean.
    fn node_is_nominal_typeof(&self, node: SemanticNodeId) -> bool {
        self.graph()
            .node_data(node)
            .is_some_and(|data| data.typeof_nominal_identity().is_some())
    }

    /// The nominal leaf of the structural lattice, asked once per pair
    /// BEFORE the deferred gate would swallow a preserved `typeof` carrier.
    ///
    /// * both sides nominal — the DECLARING identities decide: equal is one
    ///   type, distinct are two different types.
    /// * exactly one side nominal - comparability widens either side;
    ///   assignability widens only a nominal source.
    /// * neither side nominal — `None`: this leaf has nothing to say and the
    ///   caller continues (a `typeof` carrier over a NON-unique value is an
    ///   ordinary deferred shell, decided by the gate below it).
    ///
    /// The widen step is DIRECTION-SYMMETRIC in what it declines. Widening a
    /// nominal side against a composite would erase the declaring identity
    /// every distributed arm still needs, and for a symmetric question like
    /// comparability that makes the answer depend on operand order:
    /// `Comparable(typeof A | typeof B, typeof C)` would widen the target to
    /// `symbol` and report an overlap, while the same pair asked the other
    /// way round distributes and proves disjointness. Both directions
    /// therefore decline and let the composite distribute first.
    fn relation_nominal_leaf(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        relation: RelationKind,
        bindings: &[InferBinding],
    ) -> Option<NominalLeaf> {
        let source_nominal = self.relation_nominal_identity(source);
        let target_nominal = self.relation_nominal_identity(target);
        // Frames the leaf must NOT pre-empt, on WHICHEVER side they sit: a
        // composite still has to distribute (widening first erases the
        // declaring identity every distributed arm needs), and an
        // assignability `Infer` position still has to receive the CARRIER as
        // its inference candidate — depositing the widened `symbol` would
        // lose the identity for every later ask on the bound parameter.
        // Comparability runs no inference, so `Infer` is not its deferral.
        let declines_widening = |node: SemanticNodeId| {
            matches!(
                self.graph().node_data(node).as_deref(),
                Some(SemanticNodeData::Union(_) | SemanticNodeData::Intersection(_))
            ) || (relation != RelationKind::Comparable
                && matches!(
                    self.graph().node_data(node).as_deref(),
                    Some(SemanticNodeData::Infer { .. })
                ))
        };
        match (source_nominal, target_nominal) {
            (Some(a), Some(b)) => Some(NominalLeaf::Decided(if a == b {
                assignable(bindings)
            } else {
                RelationResult::NotAssignable
            })),
            (Some(_), None) if declines_widening(target) => None,
            (Some(_), None) => Some(NominalLeaf::Retry(self.symbol_primitive(), target)),
            (None, Some(_)) if declines_widening(source) => None,
            (None, Some(_)) if relation == RelationKind::Comparable => {
                Some(NominalLeaf::Retry(source, self.symbol_primitive()))
            }
            (None, Some(_)) => Some(NominalLeaf::Decided(
                match self.graph().node_data(source).as_deref() {
                    Some(SemanticNodeData::Primitive(
                        PrimitiveKind::Any | PrimitiveKind::Never,
                    )) => assignable(bindings),
                    None | Some(SemanticNodeData::Opaque(_)) => RelationResult::Unknown,
                    Some(data) if is_deferred(data) => RelationResult::Unknown,
                    Some(_) => RelationResult::NotAssignable,
                },
            )),
            (None, None) => None,
        }
    }

    // ──────────────────────────────────────────────────────────────────
    // `RelationKind::Identity` — semantic type identity
    // ──────────────────────────────────────────────────────────────────

    /// Reduce a [`RelationKind::Identity`] judgement.
    ///
    /// Nominal types retain declaration identity. Closed structural types
    /// compare by their semantic shape, independently of the construction
    /// details that the canonical algebra deliberately preserves.
    fn reduce_identity(&self, key: &RelateMemoKey) -> RelationResult {
        if !self.relation_reads_node_pair_only(key) {
            return RelationResult::Unknown;
        }
        let source = match self.unwrap_identity_carrier_for_relation(key.source) {
            IdentityCarrierUnwrap::Concrete(id) => id,
            IdentityCarrierUnwrap::Unresolvable => return RelationResult::Unknown,
        };
        let target = match self.unwrap_identity_carrier_for_relation(key.target) {
            IdentityCarrierUnwrap::Concrete(id) => id,
            IdentityCarrierUnwrap::Unresolvable => return RelationResult::Unknown,
        };
        if let (Some(a), Some(b)) = (
            self.relation_nominal_identity(source),
            self.relation_nominal_identity(target),
        ) {
            return if a == b {
                assignable(&[])
            } else {
                RelationResult::NotAssignable
            };
        }
        if let Some(result) =
            self.enter_checker_recursion([key.source, key.target], [source, target])
        {
            return result;
        }
        // A heritage body represents one declaration's resolved members.
        // Authored intersections keep their composite identity instead.
        let heritage_surface = |node| {
            if matches!(
                self.graph().node_data(node).as_deref(),
                Some(SemanticNodeData::Intersection(members))
                    if members.origin_category()
                        == crate::semantic_query::composite::CompositeOriginCategory::Heritage
            ) {
                self.resolve_typeinfo_surface_view_with_node(
                    node,
                    ProjectionReductionContext::structural_transit(),
                )
                .map(|(_, terminal)| terminal)
            } else {
                Some(node)
            }
        };
        let (Some(source), Some(target)) = (heritage_surface(source), heritage_surface(target))
        else {
            return RelationResult::Unknown;
        };
        self.reduce_structural_identity(source, target)
    }

    /// Semantic identity is stricter than mutual assignability: readonly,
    /// optionality and the exact member types matter. Construction order,
    /// tuple labels and parameter names do not.
    fn reduce_structural_identity(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> RelationResult {
        if !self.charge_relation_work(1) {
            return RelationResult::Unknown;
        }
        let graph = self.graph();
        let (Some(a), Some(b)) = (graph.node_data(source), graph.node_data(target)) else {
            return RelationResult::Unknown;
        };
        if matches!(
            a.as_ref(),
            SemanticNodeData::Opaque(_) | SemanticNodeData::RawFallback { .. }
        ) || matches!(
            b.as_ref(),
            SemanticNodeData::Opaque(_) | SemanticNodeData::RawFallback { .. }
        ) {
            return RelationResult::Unknown;
        }
        let mut evidence = super::canonical_algebra::CanonicalEvidence::default();
        evidence.record_file_root(graph.store(), source);
        evidence.record_file_root(graph.store(), target);
        self.deposit_canonical_evidence(evidence);
        if source == target {
            return assignable(&[]);
        }
        let identity = |a, b| match self.relate_type_identity(a, b) {
            Some(true) => assignable(&[]),
            Some(false) => RelationResult::NotAssignable,
            None => RelationResult::Unknown,
        };
        match (a.as_ref(), b.as_ref()) {
            (SemanticNodeData::Object(a), SemanticNodeData::Object(b)) => {
                if a.positive_members().len() != b.positive_members().len()
                    || a.call_signatures.len() != b.call_signatures.len()
                    || a.construct_signatures.len() != b.construct_signatures.len()
                    || a.index_signatures.len() != b.index_signatures.len()
                {
                    return RelationResult::NotAssignable;
                }
                if b.positive_members()
                    .iter()
                    .any(|member| member.key.as_known().is_none())
                {
                    return RelationResult::Unknown;
                }
                let target_members = b.key_index();
                let mut result = assignable(&[]);
                for member in a.positive_members() {
                    let Some(key) = member.key.cloned_known() else {
                        return RelationResult::Unknown;
                    };
                    let crate::semantic_query::SurfaceKeyProjection::Exact(other) =
                        target_members.project_known_key(&key)
                    else {
                        return RelationResult::NotAssignable;
                    };
                    if member.optional != other.optional
                        || member.readonly != other.readonly
                        || member.visibility != other.visibility
                        || (member.visibility != verter_type_expr::MemberVisibility::Public
                            && (member.declaration_origin != other.declaration_origin
                                || member.spans != other.spans))
                    {
                        return RelationResult::NotAssignable;
                    }
                    let strict = self.relation_strict_config();
                    let member_type = |value| {
                        if member.optional && !strict.exact_optional_property_types {
                            let undefined = graph
                                .intern_node(SemanticNodeData::Primitive(PrimitiveKind::Undefined));
                            self.intern_normalized_union(
                                &[value, undefined],
                                verter_session_query::flow::policy::NullabilityPolicy::from_strict_null_checks(
                                    strict.strict_null_checks,
                                ),
                            )
                        } else {
                            value
                        }
                    };
                    result = result_and(
                        result,
                        identity(member_type(member.value), member_type(other.value)),
                    );
                    if matches!(result, RelationResult::NotAssignable) {
                        return result;
                    }
                }
                for (a, b) in a
                    .call_signatures
                    .iter()
                    .zip(b.call_signatures.iter())
                    .chain(
                        a.construct_signatures
                            .iter()
                            .zip(b.construct_signatures.iter()),
                    )
                {
                    result = result_and(result, identity(*a, *b));
                }
                for index in a.index_signatures.iter() {
                    let mut matched = RelationResult::NotAssignable;
                    for other in b.index_signatures.iter() {
                        if !self.charge_relation_work(1) {
                            return RelationResult::Unknown;
                        }
                        if index.readonly == other.readonly {
                            matched = result_or(
                                matched,
                                result_and(
                                    identity(index.key_type, other.key_type),
                                    identity(index.value_type, other.value_type),
                                ),
                            );
                        }
                        if matches!(matched, RelationResult::Assignable { .. }) {
                            break;
                        }
                    }
                    result = result_and(result, matched);
                }
                result
            }
            (
                SemanticNodeData::Array {
                    element: a,
                    readonly: ra,
                },
                SemanticNodeData::Array {
                    element: b,
                    readonly: rb,
                },
            ) if ra == rb => identity(*a, *b),
            (
                SemanticNodeData::Tuple {
                    elements: a,
                    readonly: ra,
                },
                SemanticNodeData::Tuple {
                    elements: b,
                    readonly: rb,
                },
            ) => {
                if ra != rb || a.len() != b.len() {
                    return RelationResult::NotAssignable;
                }
                let mut result = assignable(&[]);
                for (a, b) in a.iter().zip(b) {
                    if a.optional != b.optional || a.rest != b.rest {
                        return RelationResult::NotAssignable;
                    }
                    result = result_and(result, identity(a.value, b.value));
                }
                result
            }
            (
                SemanticNodeData::Signature {
                    kind: a,
                    is_abstract: aa,
                    ..
                },
                SemanticNodeData::Signature {
                    kind: b,
                    is_abstract: ab,
                    ..
                },
            ) if a == b && aa == ab => match self.signature_types_identical(source, target, *a) {
                Some(true) => assignable(&[]),
                Some(false) => RelationResult::NotAssignable,
                None => RelationResult::Unknown,
            },
            (SemanticNodeData::Union(a), SemanticNodeData::Union(b)) => {
                self.identical_composite_members(a, b)
            }
            (SemanticNodeData::Intersection(a), SemanticNodeData::Intersection(b)) => {
                self.identical_composite_members(a, b)
            }
            (SemanticNodeData::Conditional { .. }, SemanticNodeData::Conditional { .. }) => {
                match (
                    exact_reading(self.conditional_outcome(source)),
                    exact_reading(self.conditional_outcome(target)),
                ) {
                    (Some(ConditionalReading::Reduced(a)), _) => identity(a, target),
                    (_, Some(ConditionalReading::Reduced(b))) => identity(source, b),
                    (
                        Some(ConditionalReading::Deferred(a)),
                        Some(ConditionalReading::Deferred(b)),
                    ) => {
                        if a.distributive != b.distributive {
                            return RelationResult::NotAssignable;
                        }
                        let mut result = assignable(&[]);
                        for (a, b) in [
                            (a.check, b.check),
                            (a.extends, b.extends),
                            (a.true_branch, b.true_branch),
                            (a.false_branch, b.false_branch),
                        ] {
                            result = result_and(result, identity(a, b));
                        }
                        result
                    }
                    _ => RelationResult::Unknown,
                }
            }
            _ => {
                let mut evidence = super::canonical_algebra::CanonicalEvidence::default();
                let mut budget = super::canonical_algebra::COMPARE_WORK_BUDGET;
                let result = super::canonical_algebra::compare_structural(
                    graph.store(),
                    source,
                    target,
                    &mut evidence,
                    &mut budget,
                );
                self.deposit_canonical_evidence(evidence);
                match result {
                    super::canonical_algebra::StructuralIdentity::Equal => assignable(&[]),
                    super::canonical_algebra::StructuralIdentity::Distinct => {
                        if is_deferred(a.as_ref()) || is_deferred(b.as_ref()) {
                            RelationResult::Unknown
                        } else {
                            RelationResult::NotAssignable
                        }
                    }
                    super::canonical_algebra::StructuralIdentity::Incomplete => {
                        RelationResult::Unknown
                    }
                }
            }
        }
    }

    fn identical_composite_members<K: crate::semantic_query::composite::CompositeKind>(
        &self,
        a: &crate::semantic_query::composite::CompositeList<K>,
        b: &crate::semantic_query::composite::CompositeList<K>,
    ) -> RelationResult {
        let mut result = assignable(&[]);
        // Both directions retain set identity even if a producer kept a
        // duplicate. Signature overload lists are compared positionally above.
        for (a, b) in [(a, b), (b, a)] {
            for a in a.iter() {
                let mut matched = RelationResult::NotAssignable;
                for b in b.iter() {
                    if !self.charge_relation_work(1) {
                        return RelationResult::Unknown;
                    }
                    let pair = match self.relate_type_identity(*a, *b) {
                        Some(true) => assignable(&[]),
                        Some(false) => RelationResult::NotAssignable,
                        None => RelationResult::Unknown,
                    };
                    matched = result_or(matched, pair);
                    if matches!(matched, RelationResult::Assignable { .. }) {
                        break;
                    }
                }
                result = result_and(result, matched);
                if matches!(result, RelationResult::NotAssignable) {
                    return result;
                }
            }
        }
        result
    }

    /// A pure identity question inside another relation or signature read.
    /// The binding barrier keeps surrounding inference sessions rigid; an
    /// assumed edge remains owned by the relation transaction's SCC.
    pub(super) fn relate_type_identity(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<bool> {
        match self.execute_relate_pair_kind(source, target, RelationKind::Identity) {
            RelationStep::Assignable { .. } | RelationStep::Assumed(_) => Some(true),
            RelationStep::NotAssignable => Some(false),
            RelationStep::Unknown => None,
            RelationStep::BudgetExceeded(cap) => {
                let mut txn = self.dispatch_txn.borrow_mut();
                if let Some(depth) = txn.reentry().depth().checked_sub(1) {
                    txn.reentry_mut().note_budget_edge(depth, cap);
                }
                None
            }
        }
    }

    // ──────────────────────────────────────────────────────────────────
    // `RelationKind::Comparable` — the overlap oracle
    // ──────────────────────────────────────────────────────────────────

    /// Reduce a [`RelationKind::Comparable`] judgement — "can these two
    /// types have a common inhabitant?".
    ///
    /// Three outcomes, and the NEGATIVE one is the load-bearing fact:
    ///
    /// * `NotAssignable` — a PROOF of empty overlap. A consumer may act on
    ///   it (a narrowing consumer treats it as its disjointness proof).
    ///   Whether a provably disjoint INTERSECTION collapses to `never` is the
    ///   canonical type algebra's decision, not this relation's: supplying
    ///   the proof and reducing a type are two different jobs.
    /// * `Assignable` — the oracle found NO proof of empty overlap, so the
    ///   two are treated as comparable. This is the permissive arm, exactly
    ///   as the checker's comparability relation is permissive.
    /// * `Unknown` — a subject the oracle cannot answer on: an opaque node,
    ///   an unsubstituted `infer` reference, a bare / imported / declaration
    ///   reference that survived the identity unwrap (a name that did not
    ///   resolve), OR an operator the reduction did not itself expand — an
    ///   unreduced `typeof` / `keyof` / indexed access / mapped /
    ///   conditional / raw-fallback operand. Missing knowledge is never
    ///   converted into a positive fact: the permissive arm PROMISES "no
    ///   proof of empty overlap was found", and an operand whose content
    ///   was never read cannot back that promise. `ReturnOnly`; the
    ///   consumer records its typed gap and the enclosing batch stays cold
    ///   until the operand is resolvable.
    ///
    /// The proof itself is DELIBERATELY conservative and stays inside this
    /// one authority: concrete tag conflicts (delegated to the crate's sole
    /// proven-disjoint tag oracle, so this cannot drift from the canonical
    /// intersection collapse), the nominal axis above, and two structural
    /// surfaces carrying the same REQUIRED member with disjoint values —
    /// where a COMPOSED root (an intersection body, an object-spread
    /// program) is composed into its one-level surface first, so an
    /// `A & { kind: "a" }` versus `A & { kind: "b" }` conflict is still
    /// proved. Two surfaces are also disjoint when each requires a property
    /// the other proves absent — the checker's comparable relation refuses
    /// an unmatched required property in either direction — once their
    /// shared members are read; any other difference in key sets overlaps.
    /// Two arrays relate by their elements.
    fn reduce_comparable(&self, key: &RelateMemoKey) -> RelationResult {
        if !self.relation_reads_node_pair_only(key) {
            return RelationResult::Unknown;
        }
        self.comparable_worklist(key.source, key.target)
    }

    /// Whether a key's non-pair axes are at the values these two reductions
    /// were written for.
    ///
    /// [`Self::reduce_identity`] and [`Self::reduce_comparable`] read ONLY
    /// `source` and `target`. The substitution, inference-context, and
    /// freshness axes are part of the memo slot's identity, so a key that
    /// varies one of them would be answered by a value that never looked at
    /// it — a decision published under a substitution it ignored. Refusing
    /// (undecided, `ReturnOnly`, zero admission) is the same axis-refusal
    /// discipline the reducer applies to an unimplemented relation kind.
    fn relation_reads_node_pair_only(&self, key: &RelateMemoKey) -> bool {
        key.inference_context.is_none()
            && key.source_freshness == crate::semantic_query::FreshnessKey::Regular
            && key.context.substitution == crate::semantic_query::SubstitutionCanonicalHash::empty()
    }

    /// The one-level member surface the disjointness proof descends, or why
    /// there is none.
    ///
    /// A terminal `Object` node already IS its surface. A COMPOSED root —
    /// an intersection body, an object-spread program — is not: its members
    /// exist only once the shared empty-path `Shallow` synthesiser merges
    /// its arms. Reading only the terminal tag would answer every
    /// `type A = Base & { kind: "a" }` pair permissively and lose the
    /// conflicting-discriminant proof that the whole oracle exists to
    /// supply, so a composed root is composed HERE through the single
    /// shared surface reader (which owns the own-body-shadows-heritage
    /// merge, the declaration-placeholder unwrap, and the cross-file
    /// carrier resolution) before the member descent runs. Alias and
    /// merged-declaration roots never reach this point: the relation's
    /// identity unwrap already flattened them.
    ///
    /// A composition that does not yield a surface (a partial or errored
    /// projection) is `NonObject`, i.e. permissive — the same answer the
    /// pair had before any composition was attempted, never a proof minted
    /// from a surface the oracle could not read.
    fn comparable_surface(&self, node: SemanticNodeId) -> ComparableSurface {
        let composed = match self.graph().node_data(node).as_deref() {
            Some(SemanticNodeData::Object(view)) => return ComparableSurface::Object(view.clone()),
            None | Some(SemanticNodeData::Opaque(_)) => {
                return ComparableSurface::Unresolvable;
            }
            Some(SemanticNodeData::Intersection(_) | SemanticNodeData::ObjectSpreadProgram(_)) => {
                true
            }
            Some(_) => false,
        };
        if !composed {
            return ComparableSurface::NonObject;
        }
        match self
            .resolve_typeinfo_surface_view(node, ProjectionReductionContext::structural_transit())
        {
            Some(view) => ComparableSurface::Object(view),
            None => ComparableSurface::NonObject,
        }
    }

    /// Charge `units` of relation work to the connected-work ledger, the
    /// one operational envelope every evaluation shares. The checker has no
    /// work allowance of its own below its relation-complexity limit, so a
    /// refusal is resource incompleteness, never a verdict: it poisons the
    /// frame with the typed cap the budget outcome reports and the caller
    /// answers `Unknown`.
    fn charge_relation_work(&self, units: u64) -> bool {
        let units = usize::try_from(units).unwrap_or(usize::MAX);
        if self.connected_demand.charge_units(units).is_ok() {
            return true;
        }
        self.note_relation_budget_exceeded(u64::from(self.connected_trip_limit()));
        false
    }

    fn note_relation_budget_exceeded(&self, budget_limit: u64) {
        let cap = RecursionOrBudgetCap {
            kind: crate::semantic_query::BudgetExceededKind::RelationBudget,
            limit: budget_limit.min(u64::from(u32::MAX)) as u32,
        };
        let mut txn = self.dispatch_txn.borrow_mut();
        if let Some(depth) = txn.reentry().depth().checked_sub(1) {
            txn.reentry_mut().note_budget_edge(depth, cap);
        }
    }

    /// Without `strictNullChecks` `null` and `undefined` are comparable to every
    /// type (the checker's `isSimpleTypeRelatedTo`): `undefined` overlaps
    /// `"a"`, so an equality with `"a"` keeps an arm whose discriminant is
    /// `undefined`.
    fn nullish_comparable_without_strict_null_checks(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> bool {
        if self.relation_strict_config().strict_null_checks {
            return false;
        }
        let graph = self.graph();
        [source, target].into_iter().any(|node| {
            matches!(
                graph.node_data(node).as_deref(),
                Some(SemanticNodeData::Primitive(
                    PrimitiveKind::Null | PrimitiveKind::Undefined
                ))
            )
        })
    }

    /// The members of a union the comparable relation distributes over.
    /// Without `strictNullChecks` a union holds no `null` or `undefined`
    /// beside another member (the checker's `getUnionType` leaves them out),
    /// so `'a' | null` compares as `'a'`.
    fn comparable_union_members(&self, members: &[SemanticNodeId]) -> Vec<SemanticNodeId> {
        let graph = self.graph();
        let nullish = |node: &SemanticNodeId| {
            matches!(
                graph.node_data(*node).as_deref(),
                Some(SemanticNodeData::Primitive(
                    PrimitiveKind::Null | PrimitiveKind::Undefined
                ))
            )
        };
        if self.relation_strict_config().strict_null_checks || members.iter().all(nullish) {
            return members.to_vec();
        }
        members
            .iter()
            .copied()
            .filter(|member| !nullish(member))
            .collect()
    }

    fn comparable_worklist(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> RelationResult {
        enum Work {
            Eval(SemanticNodeId, SemanticNodeId),
            /// Disjoin the results above `base` (`source`-union alternatives).
            CombineAnyFrom(usize),
            /// Conjoin the results above `base` (shared required members).
            CombineAllFrom(usize),
            /// Conjoin the results above `base` (the shared members of a
            /// pair its property sets prove disjoint) and publish the
            /// disjointness proof unless one is undecided: the proof's
            /// collapse class reads those members.
            DisjointUnlessUndecidedFrom(usize),
            Finish((SemanticNodeId, SemanticNodeId)),
        }

        // Pair descent, union alternatives, and member enumeration share one
        // iterative envelope; descendants never open a fresh relation budget.
        let graph = self.graph();
        let forced_exhaustion = self
            .binding
            .observers
            .relation
            .force_budget_exhaustion
            .load(std::sync::atomic::Ordering::Relaxed);
        let charge = |units: u64| {
            if forced_exhaustion {
                self.note_relation_budget_exceeded(0);
                return false;
            }
            self.charge_relation_work(units)
        };
        // The pair is canonicalized (lesser node first) once, before any
        // descent: comparability is answer-symmetric, so the frame-local
        // memo and the shared memo key (canonicalized at the
        // `RelateMemoKey` constructor) agree on one entry per unordered
        // pair — a reversed ask reuses the frame's own work instead of
        // retaining a second, redundant entry.
        //
        // An operand whose identity unwrap cannot resolve is UNREAD — the
        // same doctrine the worklist body applies: falling back to the raw
        // pair would let the fast path decide `Overlaps` (or a tag verdict)
        // for a carrier it never read, while the slow path reports
        // `Unknown` — a verdict that flips with the budget knob. No fact:
        // `Unknown`, before any fast-path arm runs.
        let (mut source, mut target) = match (|| {
            let source = match self.unwrap_identity_carrier_for_relation(source) {
                IdentityCarrierUnwrap::Concrete(id) => id,
                IdentityCarrierUnwrap::Unresolvable => return None,
            };
            let target = match self.unwrap_identity_carrier_for_relation(target) {
                IdentityCarrierUnwrap::Concrete(id) => id,
                IdentityCarrierUnwrap::Unresolvable => return None,
            };
            Some(if source > target {
                (target, source)
            } else {
                (source, target)
            })
        })() {
            Some(pair) => pair,
            None => return RelationResult::Unknown,
        };

        // ALLOCATION-FREE FAST PATH — runs before the work/results vectors
        // and the active/memo tables exist. These are the operand shapes
        // every narrowing consumer asks about on its hot edge (a nominal
        // carrier against a literal or another carrier, the same node
        // twice, a tag-level mismatch), and each is decided from at most
        // two node-data borrows with no allocation and no budget charge
        // (each is O(1) graph reads, the floor the budget exists to
        // bound). A nominal-leaf retry widens one side and re-runs the
        // fast path exactly once before any slow-path allocation. The
        // forced-exhaustion knob bypasses the fast path entirely so a
        // tripped budget is still reported as the TYPED cap outcome, never
        // silently decided.
        if !forced_exhaustion {
            // bounded-loop: at most one nominal widen retry — O(1) graph reads, no allocation.
            for _ in 0..2 {
                if let Some(leaf) =
                    self.relation_nominal_leaf(source, target, RelationKind::Comparable, &[])
                {
                    match leaf {
                        NominalLeaf::Decided(result) => return result,
                        NominalLeaf::Retry(widened_source, widened_target) => {
                            (source, target) = (widened_source, widened_target);
                            continue;
                        }
                    }
                }
                break;
            }
            // Comparability is symmetric: a top type on either side decides.
            if self.relation_reads_unread_marker(source, target)
                && self.relation_reads_unread_marker(target, source)
            {
                return RelationResult::Unknown;
            }
            if source == target {
                return assignable(&[]);
            }
            if self.nullish_comparable_without_strict_null_checks(source, target) {
                return assignable(&[]);
            }
            if let (Some(source_data), Some(target_data)) =
                (graph.node_data(source), graph.node_data(target))
            {
                if !matches!(&*source_data, SemanticNodeData::Union(_))
                    && !matches!(&*target_data, SemanticNodeData::Union(_))
                    && (super::canonical_algebra::tag_level_disjoint(graph.store(), source, target)
                        || comparable_root_kinds_disjoint(&source_data, &target_data))
                {
                    return RelationResult::NotAssignable;
                }
            }
        }

        let mut work = vec![Work::Eval(source, target)];
        let mut results = Vec::new();
        let mut active = FxHashSet::default();
        let mut memo: FxHashMap<(SemanticNodeId, SemanticNodeId), RelationResult> =
            FxHashMap::default();

        while let Some(item) = work.pop() {
            match item {
                Work::CombineAnyFrom(base) => {
                    let combined = results
                        .drain(base..)
                        .fold(RelationResult::NotAssignable, result_or);
                    results.push(combined);
                }
                Work::CombineAllFrom(base) => {
                    let combined = results.drain(base..).fold(assignable(&[]), result_and);
                    results.push(combined);
                }
                Work::DisjointUnlessUndecidedFrom(base) => {
                    let combined = results.drain(base..).fold(assignable(&[]), result_and);
                    results.push(match combined {
                        RelationResult::Unknown => RelationResult::Unknown,
                        _ => RelationResult::NotAssignable,
                    });
                }
                Work::Finish(pair) => {
                    let result = results
                        .pop()
                        .expect("a comparable pair must publish one result");
                    active.remove(&pair);
                    memo.insert(pair, result.clone());
                    results.push(result);
                }
                Work::Eval(source, target) => {
                    if !charge(1) {
                        return RelationResult::Unknown;
                    }
                    let source = match self.unwrap_identity_carrier_for_relation(source) {
                        IdentityCarrierUnwrap::Concrete(id) => id,
                        IdentityCarrierUnwrap::Unresolvable => {
                            results.push(RelationResult::Unknown);
                            continue;
                        }
                    };
                    let target = match self.unwrap_identity_carrier_for_relation(target) {
                        IdentityCarrierUnwrap::Concrete(id) => id,
                        IdentityCarrierUnwrap::Unresolvable => {
                            results.push(RelationResult::Unknown);
                            continue;
                        }
                    };
                    // Comparability is answer-symmetric: canonicalizing the
                    // pair makes the frame-local memo and the coinductive
                    // `active` set agree for both operand orders, so a
                    // re-entered reversed pair hits the assumption rail
                    // instead of duplicating the descent.
                    let pair = if source > target {
                        (target, source)
                    } else {
                        (source, target)
                    };
                    let (source, target) = pair;
                    if let Some(result) = memo.get(&pair) {
                        results.push(result.clone());
                        continue;
                    }
                    if !active.insert(pair) {
                        // Coinductive ASSUMPTION: a pair re-entered while it
                        // is still being decided is assumed to overlap, so a
                        // cyclic type terminates on the permissive arm rather
                        // than fabricating a disjointness proof. Both folds
                        // propagate permissiveness (`result_or` for union
                        // alternatives, `result_and` for member conjunction),
                        // so the assumption can only MISS a proof, never mint
                        // one. A result finished under it is recorded in the
                        // frame-local memo like any other, which is sound for
                        // the same reason: reusing it can only carry the
                        // permissive answer forward, never a proof.
                        results.push(assignable(&[]));
                        continue;
                    }
                    work.push(Work::Finish(pair));

                    if let Some(leaf) =
                        self.relation_nominal_leaf(source, target, RelationKind::Comparable, &[])
                    {
                        match leaf {
                            NominalLeaf::Decided(result) => results.push(result),
                            NominalLeaf::Retry(source, target) => {
                                work.push(Work::Eval(source, target));
                            }
                        }
                        continue;
                    }
                    if self.relation_reads_unread_marker(source, target)
                        && self.relation_reads_unread_marker(target, source)
                    {
                        results.push(RelationResult::Unknown);
                        continue;
                    }
                    if source == target {
                        results.push(assignable(&[]));
                        continue;
                    }
                    if self.nullish_comparable_without_strict_null_checks(source, target) {
                        results.push(assignable(&[]));
                        continue;
                    }
                    let (Some(source_data), Some(target_data)) =
                        (graph.node_data(source), graph.node_data(target))
                    else {
                        results.push(RelationResult::Unknown);
                        continue;
                    };

                    if let SemanticNodeData::Union(members) = &*source_data {
                        let members = self.comparable_union_members(&members.members_arc());
                        work.push(Work::CombineAnyFrom(results.len()));
                        for member in members.iter() {
                            work.push(Work::Eval(*member, target));
                        }
                        continue;
                    }
                    if let SemanticNodeData::Union(members) = &*target_data {
                        let members = self.comparable_union_members(&members.members_arc());
                        work.push(Work::CombineAnyFrom(results.len()));
                        for member in members.iter() {
                            work.push(Work::Eval(source, *member));
                        }
                        continue;
                    }
                    if super::canonical_algebra::tag_level_disjoint(graph.store(), source, target)
                        || comparable_root_kinds_disjoint(&source_data, &target_data)
                    {
                        results.push(RelationResult::NotAssignable);
                        continue;
                    }

                    // A subject the oracle CANNOT obtain, as opposed to one
                    // it merely did not reduce. An opaque node carries no
                    // type; an unsubstituted infer REFERENCE denotes nothing
                    // yet; and a bare / imported / declaration REFERENCE
                    // that survived the identity unwrap above is a name that
                    // did not resolve — a missing dependency, not a shape.
                    // For these the oracle never read the subject at all, so
                    // it reports no fact: undecided, `ReturnOnly`, and the
                    // consumer records its typed gap.
                    //
                    // A bare `Infer` / `TypeParam` operand is deliberately
                    // NOT in this list: a binder's inhabitant EXISTS by
                    // binding — the oracle is not missing knowledge about
                    // it, it merely cannot bound it — so the pair takes the
                    // permissive `Overlaps` arm rather than a typed gap.
                    // Asymmetric with the doctrine above by design; revisit
                    // only if a consumer ever needs a no-fact verdict from
                    // an unbound parameter pair.
                    let unresolvable = |data: &SemanticNodeData| {
                        matches!(
                            data,
                            SemanticNodeData::Opaque(_)
                                | SemanticNodeData::InferRef { .. }
                                | SemanticNodeData::BareRef(_)
                                | SemanticNodeData::ImportType(_)
                                | SemanticNodeData::DeclRef { .. }
                                | SemanticNodeData::InstantiationRef { .. }
                        )
                    };
                    if unresolvable(&source_data) || unresolvable(&target_data) {
                        results.push(RelationResult::Unknown);
                        continue;
                    }
                    // A DEFERRED operator or carrier is UNREAD. The
                    // permissive arm is a PROMISE — "no proof of empty
                    // overlap exists" — and an operand whose content was
                    // never read cannot back it: answering `Overlaps`
                    // would convert missing knowledge into a positive,
                    // memo-admissible fact (a consumer could warm-serve a
                    // completeness the oracle never had). The oracle
                    // reports no fact instead: undecided, `ReturnOnly`,
                    // zero admission, and the consumer records its typed
                    // gap until the operand resolves.
                    let unreduced_operator = |data: &SemanticNodeData| {
                        matches!(
                            data,
                            SemanticNodeData::TypeOf(_)
                                | SemanticNodeData::KeyOf { .. }
                                | SemanticNodeData::IndexedAccess { .. }
                                | SemanticNodeData::Mapped { .. }
                                | SemanticNodeData::Conditional { .. }
                                | SemanticNodeData::RawFallback { .. }
                        )
                    };
                    if unreduced_operator(&source_data) || unreduced_operator(&target_data) {
                        results.push(RelationResult::Unknown);
                        continue;
                    }
                    // Two arrays are comparable exactly when their elements
                    // are, in either direction and whichever is readonly
                    // (the mutable one relates to the readonly one): the
                    // checker relates `Array<T>` by its element's variance
                    // (measured: `x: string[] | number[]` reads `number[]`
                    // inside `if (x === arr)` over `arr: number[]`).
                    if let (
                        SemanticNodeData::Array {
                            element: source_element,
                            ..
                        },
                        SemanticNodeData::Array {
                            element: target_element,
                            ..
                        },
                    ) = (&*source_data, &*target_data)
                    {
                        work.push(Work::Eval(*source_element, *target_element));
                        continue;
                    }

                    let (source_view, target_view) = match (
                        self.comparable_surface(source),
                        self.comparable_surface(target),
                    ) {
                        (ComparableSurface::Object(source), ComparableSurface::Object(target)) => {
                            (source, target)
                        }
                        (ComparableSurface::Unresolvable, _)
                        | (_, ComparableSurface::Unresolvable) => {
                            results.push(RelationResult::Unknown);
                            continue;
                        }
                        _ => {
                            results.push(assignable(&[]));
                            continue;
                        }
                    };
                    // The member descent charges the work it actually
                    // performs: one unit per source member step PLUS the
                    // target-surface width for each key projection (the
                    // projection scans the target's members for the
                    // element-access collision). A flat one-unit charge per
                    // member would let a single descent perform
                    // O(source-width × target-width) comparisons inside a
                    // linear budget; charging the scan keeps the budget an
                    // honest bound on comparisons performed.
                    let target_width = target_view.positive_members().len() as u64;
                    // A member both sides declare is compared as the
                    // checker's comparable relation reads it: each side's
                    // type plus `undefined` where that side is optional
                    // under `strictNullChecks` (measured on the pinned
                    // checker: `{ v?: 'a' }` narrowed by `x is { v: 'b' }`
                    // is `never` with the option on and off, while `{ v?:
                    // 'a' }` against `{ v?: 'b' }` overlaps on `undefined`).
                    let strict_null_checks = self
                        .dispatch_txn
                        .borrow()
                        .relation
                        .strict
                        .unwrap_or(StrictFamilyConfig::TS_STRICT)
                        .strict_null_checks;
                    let read = |value: SemanticNodeId, optional: bool| {
                        if !(optional && strict_null_checks) {
                            return value;
                        }
                        let undefined = graph
                            .intern_node(SemanticNodeData::Primitive(PrimitiveKind::Undefined));
                        self.intern_normalized_union_or_intersection(&[value, undefined], true)
                    };
                    if !charge(
                        (source_view.positive_members().len() as u64)
                            .saturating_mul(target_width)
                            .saturating_mul(2),
                    ) {
                        return RelationResult::Unknown;
                    }
                    work.push(
                        if surfaces_require_members_the_other_lacks(&source_view, &target_view) {
                            Work::DisjointUnlessUndecidedFrom(results.len())
                        } else {
                            Work::CombineAllFrom(results.len())
                        },
                    );
                    for source_member in source_view.positive_members() {
                        if !charge(1) {
                            return RelationResult::Unknown;
                        }
                        let Some(member_key) = source_member.key.cloned_known() else {
                            continue;
                        };
                        if !charge(target_width) {
                            return RelationResult::Unknown;
                        }
                        let crate::semantic_query::SurfaceKeyProjection::Exact(target_member) =
                            target_view.project_known_key(&member_key)
                        else {
                            continue;
                        };
                        // The property pair's accessibility, as the
                        // checker's comparable relation reads it through
                        // `propertyRelatedTo` in either direction: a pair
                        // neither direction admits proves the types
                        // disjoint (TS2367 / TS2352 between `D0` and a
                        // `Q0` redeclaring its private member).
                        if let Some(result) =
                            self.comparable_property_accessibility(source_member, target_member)
                        {
                            results.push(result);
                            continue;
                        }
                        work.push(Work::Eval(
                            read(source_member.value, source_member.optional),
                            read(target_member.value, target_member.optional),
                        ));
                    }
                }
            }
        }

        results.pop().unwrap_or(RelationResult::Unknown)
    }

    // The reducer: prefilter → carrier unwrap → structural worklist
    // ──────────────────────────────────────────────────────────────────

    /// Run one frame's reduction: the O(tag) prefilter first (RI-5 — never
    /// a parallel truth source), then the dispatch-aware structural
    /// judgement. `bindings` accumulates sub-relation bindings onto the
    /// caller's lattice.
    fn reduce_relation(
        &self,
        key: &RelateMemoKey,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        match self.reduce_relation_before_dispatch(key, bindings) {
            ControlFlow::Break(result) => result,
            ControlFlow::Continue(()) => self.reduce_relation_with_dispatch(key, bindings),
        }
    }

    /// The judgement's structural dispatch over its operands — what
    /// [`Self::reduce_relation`] runs once every earlier step left the pair
    /// undecided. Its first reads unwrap both operands' identity carriers.
    pub(super) fn reduce_relation_with_dispatch(
        &self,
        key: &RelateMemoKey,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        self.decide_relation_with_dispatch(
            key.source,
            key.target,
            bindings,
            key.policy.intersection_target_arm,
        )
    }

    /// [`Self::reduce_relation`] up to its structural dispatch: the axis
    /// refusal, prefilters, projections, conditional readings, excess
    /// prepass, spread programs and shallow checks. `Break` is the verdict
    /// one of them decided; `Continue` leaves the pair to the dispatch.
    pub(super) fn reduce_relation_before_dispatch(
        &self,
        key: &RelateMemoKey,
        bindings: &mut Vec<InferBinding>,
    ) -> ControlFlow<RelationResult> {
        #[cfg(any(test, feature = "test-support"))]
        RELATION_REDUCTIONS.with(|count| count.set(count.get() + 1));
        self.graph().record_relation_reduction();
        // Axis refusal: a key on a not-yet-implemented axis (`Subtype` /
        // `StrictSubtype`, a non-default overload-selection policy) must
        // REFUSE — undecided, ReturnOnly, zero admission — never route the
        // ask through a NEIGHBOURING relation's lattice (a `Subtype` ask
        // answered by the `(_, unknown) => Assignable` assignability arm
        // would publish a false verdict). Both strict variance regimes ARE
        // implemented (RI-10).
        if key.policy.overload_selection != crate::semantic_query::OverloadSelectionPolicy::All {
            return ControlFlow::Break(RelationResult::Unknown);
        }
        // Test-only forced budget knob (D6): trips the work budget on the
        // first driver pass so the typed `BudgetExceeded` outcome and its
        // three-layer non-admission are exercised deterministically.
        if key.relation != RelationKind::Comparable
            && self
                .binding
                .observers
                .relation
                .force_budget_exhaustion
                .load(std::sync::atomic::Ordering::Relaxed)
        {
            let cap = RecursionOrBudgetCap {
                kind: crate::semantic_query::BudgetExceededKind::RelationBudget,
                limit: 0,
            };
            let mut txn = self.dispatch_txn.borrow_mut();
            if let Some(depth) = txn.reentry().depth().checked_sub(1) {
                txn.reentry_mut().note_budget_edge(depth, cap);
            }
            return ControlFlow::Break(RelationResult::Unknown);
        }
        match key.relation {
            RelationKind::Assignable => {}
            RelationKind::Identity => return ControlFlow::Break(self.reduce_identity(key)),
            RelationKind::Comparable => return ControlFlow::Break(self.reduce_comparable(key)),
            RelationKind::Subtype | RelationKind::StrictSubtype => {}
        }
        let occurrence = self.relation_current_occurrence();
        if let Some(result) =
            self.try_relation_projection(key.source, key.target, bindings, occurrence)
        {
            return ControlFlow::Break(result);
        }
        if let Some(spec) = self.reverse_mapping_target(key.target) {
            return ControlFlow::Break(self.relate_reverse_mapping(key.source, spec, bindings));
        }
        // An unfinished or aborted conditional reading on either side
        // leaves the relation undecided; only complete readings relate.
        let source_conditional = exact_reading(self.conditional_outcome(key.source));
        if let Some(ConditionalReading::Reduced(reduced)) = source_conditional {
            return ControlFlow::Break(self.relate_member(
                reduced,
                key.target,
                bindings,
                InferPosition::Covariant,
            ));
        }
        let target_conditional = exact_reading(self.conditional_outcome(key.target));
        if let Some(ConditionalReading::Reduced(reduced)) = target_conditional {
            return ControlFlow::Break(self.relate_member(
                key.source,
                reduced,
                bindings,
                InferPosition::Covariant,
            ));
        }
        let (source_deferred, target_deferred) = match (source_conditional, target_conditional) {
            (Some(source), Some(target)) => (source.into_deferred(), target.into_deferred()),
            (None, _) | (_, None) => return ControlFlow::Break(RelationResult::Unknown),
        };
        if let Some(result) = self.relate_deferred_conditionals(
            key.source,
            source_deferred.as_ref(),
            key.target,
            target_deferred.as_ref(),
            bindings,
        ) {
            return ControlFlow::Break(result);
        }
        // The binding root's bare-`Infer` arm: `check extends infer X`
        // binds `X := check` for any check through the active session.
        if self.relation_session_active() {
            match occurrence.variance {
                VariancePhase::Covariant | VariancePhase::Invariant => {
                    if let Some(SemanticNodeData::Infer { .. }) =
                        self.graph().node_data(key.target).as_deref()
                    {
                        if !self.relation_deposit(key.target, key.source, occurrence) {
                            return ControlFlow::Break(RelationResult::Unknown);
                        }
                        return ControlFlow::Break(assignable(bindings));
                    }
                }
                VariancePhase::Contravariant => {
                    if let Some(SemanticNodeData::Infer { .. }) =
                        self.graph().node_data(key.source).as_deref()
                    {
                        if !self.relation_deposit(key.source, key.target, occurrence) {
                            return ControlFlow::Break(RelationResult::Unknown);
                        }
                        return ControlFlow::Break(assignable(bindings));
                    }
                }
            }
        }
        // The fresh excess-property prepass (once per frame, BEFORE ordinary
        // union-arm distribution): gate = Fresh source + excess policy; a
        // rejection decides the frame, an undecidable check stays Unknown
        // (never collapsed), a pass continues into the ordinary relation.
        if key.source_freshness == crate::semantic_query::FreshnessKey::Fresh
            && key.policy.excess_property_check
        {
            match self.excess_property_prepass(key, bindings) {
                super::relation_excess::ExcessPrepassOutcome::Reject => {
                    return ControlFlow::Break(RelationResult::NotAssignable);
                }
                super::relation_excess::ExcessPrepassOutcome::Undecided => {
                    return ControlFlow::Break(RelationResult::Unknown);
                }
                super::relation_excess::ExcessPrepassOutcome::Pass => {}
            }
        }
        // Object-spread programs are formulas, not ordinary graph-node
        // surfaces. Relate them before the identity fast path and before any
        // legacy Object handling so an unresolved program is never accepted
        // merely because both sides carry the same node id.
        if let Some(result) =
            self.try_object_spread_program_relation(key.source, key.target, bindings)
        {
            return ControlFlow::Break(result);
        }
        // A source with no inferable index — a declared interface or class
        // instance among them — takes an index signature only through an
        // index signature of its own.
        if self.implicit_index_rejects(key.source, key.target) {
            return ControlFlow::Break(RelationResult::NotAssignable);
        }
        match self.shallow_relation_check(key.source, key.target) {
            ShallowRelation::Assignable => return ControlFlow::Break(assignable(bindings)),
            ShallowRelation::NotAssignable => {
                return ControlFlow::Break(RelationResult::NotAssignable)
            }
            ShallowRelation::Unknown => {}
        }
        ControlFlow::Continue(())
    }

    /// Relate one arm of a union source or an intersection target through
    /// the member authority; an intersection target's arm skips the
    /// weak-type check its whole intersection passed.
    fn relate_arm_member(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        intersection_target_arm: bool,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        if intersection_target_arm {
            self.relate_intersection_target_arm(source, target, bindings)
        } else {
            self.relate_member(source, target, bindings, InferPosition::Covariant)
        }
    }

    fn try_object_spread_program_relation(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult> {
        // Transparent aliases are followed before program recognition so an
        // aliased program is still a program side.
        let source = self.follow_relation_aliases(source);
        let target = self.follow_relation_aliases(target);
        let source_is_program = matches!(
            self.graph().node_data(source).as_deref(),
            Some(SemanticNodeData::ObjectSpreadProgram(_))
        );
        let target_is_program = matches!(
            self.graph().node_data(target).as_deref(),
            Some(SemanticNodeData::ObjectSpreadProgram(_))
        );
        if !source_is_program && !target_is_program {
            return None;
        }

        // One side is a program: resolve identity carriers on both sides so a
        // `DeclRef` / `InstantiationRef` counterpart reaches its Object surface
        // instead of collapsing to Unknown.
        let source = match self.unwrap_identity_carrier_for_relation(source) {
            IdentityCarrierUnwrap::Concrete(id) => id,
            IdentityCarrierUnwrap::Unresolvable => return Some(RelationResult::Unknown),
        };
        // The runtime construction is an object, but a spread of `any` makes
        // its checker type dynamic. Apply the ordinary wildcard relation before
        // rejecting primitive targets or asking for object-only branches.
        if source_is_program {
            match self.object_spread_any_operand(source) {
                Ok(Some(any)) => {
                    return Some(self.relate_member(
                        any,
                        target,
                        bindings,
                        InferPosition::Covariant,
                    ))
                }
                Ok(None) => {}
                Err(_) => return Some(RelationResult::Unknown),
            }
        }
        let target = match self.unwrap_identity_carrier_for_relation(target) {
            IdentityCarrierUnwrap::Concrete(id) => id,
            IdentityCarrierUnwrap::Unresolvable => return Some(RelationResult::Unknown),
        };
        // An effect-free program is already complete. Relate its ordinary
        // empty surface so primitive and nullable rules use the same authority
        // as an authored `{}` type, rather than requiring two object branches.
        let regular_target = self.regularized_empty_object_program(target);
        // A fresh empty literal has an inferable index signature even in the
        // strict subtype relation. Keep its program for object comparisons:
        // the correlated projection proves its empty domain, whereas an empty
        // ordinary surface cannot distinguish it from a declared `{}` type.
        let keep_literal_source = self.strict_subtype_mode()
            && matches!(
                self.graph().node_data(source).as_deref(),
                Some(SemanticNodeData::ObjectSpreadProgram(program))
                    if program.is_literal && program.effects.is_empty()
            )
            && matches!(
                self.graph().node_data(regular_target).as_deref(),
                Some(SemanticNodeData::Object(_))
            );
        let regular_source = if keep_literal_source {
            source
        } else {
            self.regularized_empty_object_program(source)
        };
        if regular_source != source || regular_target != target {
            return Some(self.relate_member(
                regular_source,
                regular_target,
                bindings,
                InferPosition::Covariant,
            ));
        }
        // Top/bottom rules apply before projection: `any` / `unknown` accept
        // from either side, `never` is bottom, an error type swallows, and the
        // `object` nonprimitive accepts every program (a construction program
        // always produces an object). These mirror `expand_pair`'s wildcard
        // and `object` arms so root and worklist agree.
        let source_data = self.graph().node_data(source);
        let target_data = self.graph().node_data(target);
        let error_swallows = |data: &SemanticNodeData| matches!(data, SemanticNodeData::Opaque(err) if err.is_error_type());
        match (source_data.as_deref(), target_data.as_deref()) {
            // `any` and the error type are assignable to everything but
            // `never` (the checker's `[any] extends [never]` is false).
            (Some(data), Some(SemanticNodeData::Primitive(PrimitiveKind::Never)))
                if error_swallows(data)
                    || matches!(data, SemanticNodeData::Primitive(PrimitiveKind::Any)) =>
            {
                return Some(RelationResult::NotAssignable);
            }
            (Some(data), _) | (_, Some(data)) if error_swallows(data) => {
                return Some(assignable(bindings));
            }
            (Some(SemanticNodeData::Primitive(PrimitiveKind::Never)), _) => {
                return Some(assignable(bindings));
            }
            (
                Some(SemanticNodeData::Primitive(PrimitiveKind::Any)),
                Some(SemanticNodeData::Primitive(PrimitiveKind::Unknown)),
            ) if self.strict_subtype_mode() => {
                return Some(RelationResult::NotAssignable);
            }
            (_, Some(SemanticNodeData::Primitive(PrimitiveKind::Unknown))) => {
                return Some(assignable(bindings));
            }
            (_, Some(SemanticNodeData::Primitive(PrimitiveKind::Any))) => {
                return Some(assignable(bindings));
            }
            (Some(SemanticNodeData::Primitive(PrimitiveKind::Any)), _) => {
                if self.subtype_mode() {
                    return Some(RelationResult::NotAssignable);
                }
                return Some(assignable(bindings));
            }
            (_, Some(SemanticNodeData::Primitive(PrimitiveKind::Object))) => {
                return Some(assignable(bindings));
            }
            // Generic construction types can reduce to bottom even though
            // their runtime value is an object. Decide through the same
            // evaluated authority diagnostic preparation reads.
            (
                _,
                Some(SemanticNodeData::Primitive(
                    PrimitiveKind::Never
                    | PrimitiveKind::String
                    | PrimitiveKind::Number
                    | PrimitiveKind::Boolean
                    | PrimitiveKind::BigInt
                    | PrimitiveKind::Symbol
                    | PrimitiveKind::Null
                    | PrimitiveKind::Undefined
                    | PrimitiveKind::Void,
                )),
            ) if source_is_program => {
                return Some(match self.evaluated_object_spread_type(source) {
                    Some(evaluated) => {
                        self.relate_member(evaluated, target, bindings, InferPosition::Covariant)
                    }
                    None => RelationResult::Unknown,
                });
            }
            (_, Some(SemanticNodeData::Primitive(PrimitiveKind::Never))) => {
                return Some(RelationResult::NotAssignable);
            }
            _ => {}
        }
        let Some(source_branches) = self.projected_relation_branches(source) else {
            return Some(RelationResult::Unknown);
        };
        let Some(target_branches) = self.projected_relation_branches(target) else {
            return Some(RelationResult::Unknown);
        };
        let overall_checkpoint = self.relation_session_checkpoint();
        let overall_bindings_len = bindings.len();
        let mut universal_unknown = false;

        for source_branch in &source_branches {
            let source_checkpoint = self.relation_session_checkpoint();
            let source_bindings_len = bindings.len();
            let mut existential_unknown = false;
            let mut accepted = false;
            for target_branch in &target_branches {
                if !self.charge_relation_work(1) {
                    return Some(RelationResult::Unknown);
                }
                let alternative_checkpoint = self.relation_session_checkpoint();
                let alternative_bindings_len = bindings.len();
                match self.relate_projected_object_branch(source_branch, target_branch, bindings) {
                    RelationResult::Assignable { .. } => {
                        accepted = true;
                        break;
                    }
                    RelationResult::Unknown => {
                        self.relation_session_rollback(&alternative_checkpoint);
                        bindings.truncate(alternative_bindings_len);
                        existential_unknown = true;
                    }
                    RelationResult::NotAssignable => {
                        self.relation_session_rollback(&alternative_checkpoint);
                        bindings.truncate(alternative_bindings_len);
                    }
                }
            }
            if accepted {
                continue;
            }
            self.relation_session_rollback(&source_checkpoint);
            bindings.truncate(source_bindings_len);
            if existential_unknown {
                universal_unknown = true;
                continue;
            }
            self.relation_session_rollback(&overall_checkpoint);
            bindings.truncate(overall_bindings_len);
            return Some(RelationResult::NotAssignable);
        }
        if universal_unknown {
            self.relation_session_rollback(&overall_checkpoint);
            bindings.truncate(overall_bindings_len);
            Some(RelationResult::Unknown)
        } else {
            Some(assignable(bindings))
        }
    }

    /// Follow transparent `Alias` indirection (with a cycle guard) without
    /// touching declaration carriers — the cheap half of relation
    /// normalization.
    fn follow_relation_aliases(&self, node: SemanticNodeId) -> SemanticNodeId {
        let graph = self.graph();
        let mut current = node;
        let mut seen = crate::semantic_query::small_node_set::SmallNodeSet::default();
        while seen.insert(current) {
            match graph.node_data(current).as_deref() {
                Some(SemanticNodeData::Alias(inner)) => current = *inner,
                _ => return current,
            }
        }
        current
    }

    /// The leaves of a relation's key domain, resolving aliases at every
    /// union level. Shared subdomains are visited once; an unresolved or
    /// cyclic domain leaves the relation undecided.
    fn relation_key_constituents(&self, node: SemanticNodeId) -> Option<Vec<SemanticNodeId>> {
        let graph = self.graph();
        let mut pending = vec![(node, false)];
        let mut active = FxHashSet::default();
        let mut complete = FxHashSet::default();
        let mut keys = Vec::new();
        while let Some((node, finish)) = pending.pop() {
            if finish {
                active.remove(&node);
                complete.insert(node);
                continue;
            }
            let node = match self.unwrap_identity_carrier_for_relation(node) {
                IdentityCarrierUnwrap::Concrete(node) => self.follow_relation_aliases(node),
                IdentityCarrierUnwrap::Unresolvable => return None,
            };
            if complete.contains(&node) {
                continue;
            }
            if !active.insert(node) {
                return None;
            }
            match graph.node_data(node).as_deref()? {
                SemanticNodeData::Union(members) => {
                    pending.push((node, true));
                    pending.extend(members.iter().rev().map(|member| (*member, false)));
                }
                _ => {
                    keys.push(node);
                    active.remove(&node);
                    complete.insert(node);
                }
            }
        }
        Some(keys)
    }

    /// When `node == node` unwraps (alias follow + identity-carrier unwrap) to
    /// an object-spread program, the identical pair answers through the
    /// program protocol: node identity is not a completeness proof, so an
    /// open program stays non-publishing `Unknown` while a closed one
    /// decides. `None` when the node is not (or does not unwrap to) a
    /// program — the ordinary identity shortcut applies.
    fn try_identical_open_program_result(
        &self,
        node: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult> {
        let followed = self.follow_relation_aliases(node);
        // A class's instance type declares its members one by one and is
        // never a spread program: it relates to itself without building the
        // body, which a member body relating its own class (`h.m(h)` inside
        // the class) would re-enter.
        if self.references_class_declaration(followed) {
            return None;
        }
        let normalized = match self.unwrap_identity_carrier_for_relation(followed) {
            IdentityCarrierUnwrap::Concrete(id) => id,
            IdentityCarrierUnwrap::Unresolvable => return None,
        };
        let normalized = match self.graph().node_data(normalized).as_deref() {
            Some(SemanticNodeData::BareRef(_) | SemanticNodeData::ImportType(_)) => {
                let transit = ProjectionReductionContext::structural_transit();
                let (resolved, _, _) =
                    self.resolve_carrier_subject_node_capturing_suppress(normalized, transit);
                if matches!(
                    resolved.status,
                    crate::semantic_query::FactStatus::Unavailable(_)
                ) {
                    return None;
                }
                resolved.node
            }
            _ => normalized,
        };
        if !matches!(
            self.graph().node_data(normalized).as_deref(),
            Some(SemanticNodeData::ObjectSpreadProgram(_))
        ) {
            return None;
        }
        self.try_object_spread_program_relation(normalized, normalized, bindings)
    }

    /// Whether `node` references a class declaration's instance type — a
    /// `DeclRef`, an application of one, or the declaration's lowering-time
    /// self-reference.
    fn references_class_declaration(&self, node: SemanticNodeId) -> bool {
        let graph = self.graph();
        let Some(data) = graph.node_data(node) else {
            return false;
        };
        let (canonical, owner, name) = match data.as_ref() {
            SemanticNodeData::DeclRef { identity } => (
                identity.canonical_id.clone(),
                identity.owner,
                identity.decl_name.clone(),
            ),
            SemanticNodeData::InstantiationRef { base, .. } => (
                base.canonical_id.clone(),
                base.owner,
                base.decl_name.clone(),
            ),
            SemanticNodeData::Opaque(QueryError::RecursiveRef { name, .. }) => {
                match graph.node_scope(node) {
                    Some(crate::semantic_query::NodeScopeId::File {
                        canonical_id,
                        owner,
                        ..
                    }) => (canonical_id, owner, name.clone()),
                    _ => return false,
                }
            }
            _ => return false,
        };
        drop(data);
        self.ctx
            .prepared_type_decl_return_only(canonical.as_ref(), owner, name.as_ref())
            .is_some_and(|prepared| {
                prepared.kind == verter_session_query::declarations::TypeDeclKind::Class
            })
    }

    fn projected_relation_branches(
        &self,
        node: SemanticNodeId,
    ) -> Option<Vec<ProjectedRelationBranch>> {
        let node = self.follow_relation_aliases(node);
        let data = self.graph().node_data(node)?;
        match data.as_ref() {
            SemanticNodeData::Union(arms) => {
                // Target disjunction: each arm is one accepting alternative.
                let arms = arms.members_arc();
                drop(data);
                let mut branches = Vec::with_capacity(arms.len());
                for arm in arms.iter() {
                    let arm = match self.unwrap_identity_carrier_for_relation(*arm) {
                        IdentityCarrierUnwrap::Concrete(id) => id,
                        IdentityCarrierUnwrap::Unresolvable => return None,
                    };
                    branches.extend(self.projected_relation_branches(arm)?);
                }
                Some(branches)
            }
            SemanticNodeData::ObjectSpreadProgram(_) => {
                drop(data);
                let formula = match self.project_object_spread_for_consumer(
                    node,
                    crate::semantic_query::ObjectProjectionSelector::Surface,
                    ProjectionReductionContext::structural_transit(),
                ) {
                    QueryResult::Value(formula) => formula,
                    QueryResult::Recursive(_) | QueryResult::Error(_) => return None,
                };
                let alternatives = self.object_spread_alternatives(&formula).ok()?;
                Some(
                    alternatives
                        .iter()
                        .map(|alternative| {
                            let mut members = Vec::new();
                            alternative.positive().visit(|fact| {
                                members.push(ProjectedRelationMember {
                                    key: fact.key().clone(),
                                    presence: fact.presence(),
                                    value: fact.value().clone(),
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
                            ProjectedRelationBranch {
                                members,
                                indices: alternative
                                    .indices()
                                    .iter()
                                    .map(|index| ProjectedRelationIndex {
                                        key_type: index.key_type(),
                                        value: index.value().clone(),
                                    })
                                    .collect(),
                                call_signatures,
                                construct_signatures,
                                open: alternative.closed().is_none(),
                            }
                        })
                        .collect(),
                )
            }
            SemanticNodeData::Object(surface) => {
                let branch = ProjectedRelationBranch {
                    members: surface
                        .positive_members()
                        .iter()
                        .filter_map(|member| {
                            Some(ProjectedRelationMember {
                                key: member.key.cloned_known()?,
                                presence: if member.optional {
                                    crate::semantic_query::PositiveKeyPresence::Optional
                                } else {
                                    crate::semantic_query::PositiveKeyPresence::Required
                                },
                                value: crate::semantic_query::ProjectionEvidence::Proven(
                                    member.value,
                                ),
                            })
                        })
                        .collect(),
                    indices: surface
                        .index_signatures
                        .iter()
                        .map(|index| ProjectedRelationIndex {
                            key_type: index.key_type,
                            value: crate::semantic_query::ProjectionEvidence::Proven(
                                index.value_type,
                            ),
                        })
                        .collect(),
                    call_signatures: surface.call_signatures.to_vec(),
                    construct_signatures: surface.construct_signatures.to_vec(),
                    open: false,
                };
                Some(vec![branch])
            }
            _ => None,
        }
    }

    fn relate_projected_object_branch(
        &self,
        source: &ProjectedRelationBranch,
        target: &ProjectedRelationBranch,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        let mut acc = assignable(bindings);
        for target_member in &target.members {
            // Element-access identity: a numeric key and its canonical
            // string spelling address the same property.
            let source_member = source
                .members
                .iter()
                .find(|member| member.key.element_access_collides(&target_member.key));
            let pair = match source_member {
                Some(source_member)
                    if target_member.presence
                        == crate::semantic_query::PositiveKeyPresence::Required
                        && source_member.presence
                            == crate::semantic_query::PositiveKeyPresence::Optional =>
                {
                    // Optional-to-required: under `strictNullChecks` the
                    // implied `undefined` cannot relate to the required value;
                    // with null checks relaxed the pair relates on the value
                    // types alone (mirrors `relate_property_pair`).
                    let strict = self
                        .dispatch_txn
                        .borrow()
                        .relation
                        .strict
                        .unwrap_or(StrictFamilyConfig::TS_STRICT);
                    if strict.strict_null_checks {
                        RelationResult::NotAssignable
                    } else {
                        self.relate_projected_values(
                            &source_member.value,
                            &target_member.value,
                            bindings,
                        )
                    }
                }
                Some(source_member) => self.relate_projected_values(
                    &source_member.value,
                    &target_member.value,
                    bindings,
                ),
                None => {
                    // An index signature constrains the value a key would
                    // carry; it never manufactures named presence. Required
                    // named target keys therefore need a named source fact.
                    if target_member.presence
                        == crate::semantic_query::PositiveKeyPresence::Required
                    {
                        if source.open {
                            RelationResult::Unknown
                        } else {
                            RelationResult::NotAssignable
                        }
                    } else {
                        // An optional target member the source does not
                        // name is satisfied without relating a source index
                        // signature to it (the checker's
                        // `getUnmatchedProperty`); a source whose key set is
                        // open may still carry the key with any value.
                        let indexed = source.indices.iter().any(|index| {
                            self.index_key_applies_to_property(index.key_type, &target_member.key)
                        });
                        if source.open && !indexed {
                            RelationResult::Unknown
                        } else {
                            assignable(bindings)
                        }
                    }
                }
            };
            acc = result_and(acc, pair);
            if matches!(acc, RelationResult::NotAssignable) {
                return acc;
            }
        }

        for target_index in &target.indices {
            // Broad index obligations are universal conditional value
            // obligations: relate EVERY source index fact whose domain
            // overlaps the target's (a number index satisfies a string
            // obligation; a string index covers the number domain for
            // value relating — numeric keys are strings at runtime) and
            // every known named contribution the target's key type covers.
            // The legacy authority (`relate_target_index_signature`)
            // relates all overlaps; relating only the first would let an
            // `any` index swallow a refuting narrower index (order-
            // dependent false Accept). A closed branch with only
            // compatible known contributions satisfies the obligation
            // without owning an index signature itself. A source index
            // whose domain does not overlap is SKIPPED — domain
            // non-overlap alone never rejects (the legacy rule; tsc
            // agrees for string-to-number). The payload relation still
            // rejects value-mismatched overlapping indices.
            for source_index in source.indices.iter().filter(|index| {
                index_domains_overlap(self.graph().store(), index.key_type, target_index.key_type)
            }) {
                acc = result_and(
                    acc,
                    self.relate_projected_values(
                        &source_index.value,
                        &target_index.value,
                        bindings,
                    ),
                );
                if matches!(acc, RelationResult::NotAssignable) {
                    return acc;
                }
            }
            for source_member in source.members.iter().filter(|member| {
                self.index_key_applies_to_property(target_index.key_type, &member.key)
            }) {
                acc = result_and(
                    acc,
                    self.relate_projected_values(
                        &source_member.value,
                        &target_index.value,
                        bindings,
                    ),
                );
            }
            if source.open {
                // A live residual needs an exact enumerable-value envelope;
                // without one the universal obligation cannot close.
                acc = result_and(acc, RelationResult::Unknown);
            }
            if matches!(acc, RelationResult::NotAssignable) {
                return acc;
            }
        }

        for target_signature in &target.call_signatures {
            let pair = if source.call_signatures.is_empty() && source.open {
                RelationResult::Unknown
            } else {
                self.relate_signature_alternatives(
                    &source.call_signatures,
                    *target_signature,
                    bindings,
                )
            };
            acc = result_and(acc, pair);
        }
        for target_signature in &target.construct_signatures {
            let pair = if source.construct_signatures.is_empty() && source.open {
                RelationResult::Unknown
            } else {
                self.relate_signature_alternatives(
                    &source.construct_signatures,
                    *target_signature,
                    bindings,
                )
            };
            acc = result_and(acc, pair);
        }

        if target.open {
            acc = result_and(acc, RelationResult::Unknown);
        }
        acc
    }

    fn relate_projected_values(
        &self,
        source: &crate::semantic_query::ProjectionEvidence<SemanticNodeId>,
        target: &crate::semantic_query::ProjectionEvidence<SemanticNodeId>,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        match (source, target) {
            (
                crate::semantic_query::ProjectionEvidence::Proven(source),
                crate::semantic_query::ProjectionEvidence::Proven(target),
            ) => self.relate_member(*source, *target, bindings, InferPosition::Covariant),
            _ => RelationResult::Unknown,
        }
    }

    /// A deferred conditional source related to `target`
    /// (`structuredTypeRelatedTo`): against a conditional of the same
    /// `extends` type and a related check, branch to branch; otherwise
    /// through its default constraint, the union of its branches, and for a
    /// distributive conditional through the conditional instantiated at its
    /// check type's constraint. It relates when one of those does, and not
    /// when each is decided against it. A conditional whose `extends`
    /// declares an `infer` has no default constraint the lane reads.
    fn relate_deferred_conditional_source(
        &self,
        source: &super::conditional_decision::DeferredConditional,
        target: SemanticNodeId,
        target_conditional: Option<&super::conditional_decision::DeferredConditional>,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        if let Some(target_conditional) = target_conditional {
            let Some(identical) =
                self.relate_type_identity(source.extends, target_conditional.extends)
            else {
                return RelationResult::Unknown;
            };
            if identical {
                let checks = match self.relate_member(
                    source.check,
                    target_conditional.check,
                    bindings,
                    InferPosition::Covariant,
                ) {
                    RelationResult::NotAssignable => self.relate_member(
                        target_conditional.check,
                        source.check,
                        bindings,
                        InferPosition::Covariant,
                    ),
                    related => related,
                };
                if let RelationResult::Assignable { .. } = checks {
                    let branches = result_and(
                        self.relate_member(
                            source.true_branch,
                            target_conditional.true_branch,
                            bindings,
                            InferPosition::Covariant,
                        ),
                        self.relate_member(
                            source.false_branch,
                            target_conditional.false_branch,
                            bindings,
                            InferPosition::Covariant,
                        ),
                    );
                    if let RelationResult::Assignable { .. } = branches {
                        return branches;
                    }
                }
            }
        }
        if self.subtree_contains_infer(source.extends) {
            return RelationResult::Unknown;
        }
        let default_constraint = self.intern_normalized_union_or_intersection(
            &[source.true_branch, source.false_branch],
            true,
        );
        let by_default = self.relate_member(
            default_constraint,
            target,
            bindings,
            InferPosition::Covariant,
        );
        if let RelationResult::Assignable { .. } = by_default {
            return by_default;
        }
        let by_distribution = match self.distributive_constraint_of(source) {
            Some(constrained) if target_conditional.is_none() => {
                self.relate_member(constrained, target, bindings, InferPosition::Covariant)
            }
            _ => RelationResult::NotAssignable,
        };
        match (by_default, by_distribution) {
            (_, related @ RelationResult::Assignable { .. }) => related,
            (RelationResult::NotAssignable, RelationResult::NotAssignable) => {
                RelationResult::NotAssignable
            }
            _ => RelationResult::Unknown,
        }
    }

    /// A distributive conditional over a type parameter with a constraint,
    /// instantiated at that constraint (`getConstraintOfDistributiveConditionalType`)
    /// when that changes it and does not make it `never`.
    fn distributive_constraint_of(
        &self,
        source: &super::conditional_decision::DeferredConditional,
    ) -> Option<SemanticNodeId> {
        if !source.distributive {
            return None;
        }
        let constraint = match self.graph().node_data(source.check).as_deref() {
            Some(SemanticNodeData::TypeParam {
                constraint: Some(constraint),
                ..
            }) => *constraint,
            _ => return None,
        };
        let key = SemanticQueryKey::Conditional {
            check: constraint,
            extends: source.extends,
            true_branch: self.substitute_semantic_type_param(
                source.true_branch,
                source.check,
                constraint,
            ),
            false_branch: self.substitute_semantic_type_param(
                source.false_branch,
                source.check,
                constraint,
            ),
            distributive: true,
            pending: None,
        };
        let read = self.execute_read(key);
        if read.result_is_partial() {
            return None;
        }
        match read.value {
            QueryResult::Value(value)
                if !matches!(
                    self.graph().node_data(value).as_deref(),
                    Some(
                        SemanticNodeData::Conditional { .. }
                            | SemanticNodeData::Primitive(PrimitiveKind::Never)
                    )
                ) =>
            {
                Some(value)
            }
            _ => None,
        }
    }

    /// A relation with a deferred conditional on either side, as
    /// `structuredTypeRelatedTo` takes it: the rule for a conditional target
    /// first, then the rules for a conditional source; the pair relates when
    /// either does. `None` when neither side is a deferred conditional, or
    /// when the target's rule fails for a source that is neither a
    /// conditional nor a closed type, so the relation goes on as for any
    /// other target (a type parameter's constraint, say).
    fn relate_deferred_conditionals(
        &self,
        source: SemanticNodeId,
        source_conditional: Option<&super::conditional_decision::DeferredConditional>,
        target: SemanticNodeId,
        target_conditional: Option<&super::conditional_decision::DeferredConditional>,
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult> {
        if source_conditional.is_none() && target_conditional.is_none() {
            return None;
        }
        // A conditional over a type parameter the enclosing call is still
        // inferring is not the type the checker relates: the relation both
        // infers into it and waits on its instantiation.
        let inferring = |conditional: &super::conditional_decision::DeferredConditional| {
            let txn = self.dispatch_txn.borrow();
            self.type_params_within(&[
                conditional.check,
                conditional.extends,
                conditional.true_branch,
                conditional.false_branch,
            ])
            .into_iter()
            .any(|param| txn.collecting_session_infers(param))
        };
        if source_conditional.is_some_and(inferring) || target_conditional.is_some_and(inferring) {
            return None;
        }
        // `never` relates to every type, and `any` to every type but
        // `never` (`isSimpleTypeRelatedTo`), a conditional among them.
        if matches!(
            self.graph().node_data(source).as_deref(),
            Some(SemanticNodeData::Primitive(
                PrimitiveKind::Never | PrimitiveKind::Any
            ))
        ) {
            return Some(assignable(bindings));
        }
        let by_target = match target_conditional {
            Some(conditional) => self.relate_deferred_conditional_target(
                source,
                source_conditional,
                conditional,
                bindings,
            ),
            None => RelationResult::NotAssignable,
        };
        if let RelationResult::Assignable { .. } = by_target {
            return Some(by_target);
        }
        match source_conditional {
            Some(conditional) => Some(result_or(
                by_target,
                self.relate_deferred_conditional_source(
                    conditional,
                    target,
                    target_conditional,
                    bindings,
                ),
            )),
            // A closed source relates to a conditional only by its rule.
            None if self.relation_source_is_closed(source) => Some(by_target),
            None => match by_target {
                RelationResult::NotAssignable => None,
                undecided => Some(undecided),
            },
        }
    }

    /// Whether `node` is a type no constraint or reduction stands behind: a
    /// primitive, a literal, an object, array, tuple or function type, or a
    /// union composed only of those. A closed union's rejected conditional
    /// target is a complete negative, including a deferred conditional's
    /// default constraint (`1 | 2`), never a reason to lose that verdict.
    fn relation_source_is_closed(&self, node: SemanticNodeId) -> bool {
        let terminal = |data: &SemanticNodeData| {
            matches!(
                data,
                SemanticNodeData::Primitive(_)
                    | SemanticNodeData::Literal(_)
                    | SemanticNodeData::EnumLiteral(_)
                    | SemanticNodeData::Object(_)
                    | SemanticNodeData::Array { .. }
                    | SemanticNodeData::Tuple { .. }
                    | SemanticNodeData::Signature { .. }
            )
        };
        let graph = self.graph();
        let Some(data) = graph.node_data(node) else {
            return false;
        };
        if terminal(&data) {
            return true;
        }
        let SemanticNodeData::Union(members) = data.as_ref() else {
            return false;
        };
        let mut pending = members.to_vec();
        let mut seen = FxHashSet::default();
        while let Some(node) = pending.pop() {
            if !seen.insert(node) {
                continue;
            }
            let Some(data) = graph.node_data(node) else {
                return false;
            };
            if let SemanticNodeData::Union(members) = data.as_ref() {
                pending.extend(members.iter().copied());
            } else if !terminal(&data) {
                return false;
            }
        }
        true
    }

    /// `source` related to a deferred conditional target
    /// (`structuredTypeRelatedTo`): when the target declares no `infer`,
    /// its branches do not depend on the distribution and the source is not
    /// the same conditional, `source` relates when it relates to each
    /// branch the target may still take: the true branch unless the
    /// permissive instantiation fails, the false branch unless the
    /// restrictive instantiation holds. Otherwise the rule does not relate
    /// the pair.
    ///
    /// Whether a distributive conditional depends on its distribution is
    /// read by the checker off the syntax it was written in
    /// (`isTypeParameterPossiblyReferenced`: a block between the type
    /// parameter's declaration and the conditional counts as a reference),
    /// which the conditional's type does not carry; nor does it carry which
    /// declaration it instantiates. Where either is not known, the rule's
    /// failure still stands (the rule only ever relates a pair), and its
    /// success is undecided.
    fn relate_deferred_conditional_target(
        &self,
        source: SemanticNodeId,
        source_conditional: Option<&super::conditional_decision::DeferredConditional>,
        target: &super::conditional_decision::DeferredConditional,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        if self.subtree_contains_infer(target.extends) || self.distribution_dependent(target) {
            return RelationResult::NotAssignable;
        }
        let applies = !target.distributive
            && !source_conditional.is_some_and(|source| {
                source.extends == target.extends
                    && source.true_branch == target.true_branch
                    && source.false_branch == target.false_branch
            });
        let params = self.type_params_within(&[target.check, target.extends]);
        let skip_true = match self.permissive_relation(target.check, target.extends, &params) {
            super::dispatch_txn::RelationStep::NotAssignable => true,
            super::dispatch_txn::RelationStep::Assignable { .. } => false,
            _ => return RelationResult::Unknown,
        };
        let skip_false = !skip_true
            && match self.restrictive_relation(target.check, target.extends, &params) {
                super::dispatch_txn::RelationStep::Assignable { .. } => true,
                super::dispatch_txn::RelationStep::NotAssignable => false,
                _ => return RelationResult::Unknown,
            };
        let mut related = assignable(bindings);
        for (skip, branch) in [
            (skip_true, target.true_branch),
            (skip_false, target.false_branch),
        ] {
            if !skip {
                related = result_and(
                    related,
                    self.relate_member(source, branch, bindings, InferPosition::Covariant),
                );
                if let RelationResult::NotAssignable = related {
                    return related;
                }
            }
        }
        match related {
            RelationResult::Assignable { .. } if !applies => RelationResult::Unknown,
            related => related,
        }
    }

    /// Whether a distributive conditional's branches or `extends` type read
    /// its check type parameter (`isDistributionDependent`, the references
    /// the conditional's type shows).
    fn distribution_dependent(
        &self,
        conditional: &super::conditional_decision::DeferredConditional,
    ) -> bool {
        if !conditional.distributive {
            return false;
        }
        let graph = self.graph();
        let mut seen: FxHashSet<SemanticNodeId> = FxHashSet::default();
        let mut stack = vec![
            conditional.extends,
            conditional.true_branch,
            conditional.false_branch,
        ];
        while let Some(node) = stack.pop() {
            if node == conditional.check {
                return true;
            }
            if !seen.insert(node) {
                continue;
            }
            if let Some(data) = graph.node_data(node) {
                let _ = data.for_each_child(|child| stack.push(child));
            }
        }
        false
    }

    /// The checker's TS2590 recovery for the intersection `node` when it
    /// refuses the intersection's cross product (`getIntersectionType`),
    /// a resource partial holding `node` as its origin, or the recovery an
    /// arm already is; `None` when the checker builds it.
    ///
    /// The arms are read as the checker holds them: a nested intersection
    /// flattens and a name stands for the type it resolves to, so an
    /// intersection of union aliases is weighed by those unions. A product
    /// taken whole under the checker's limit is accepted from its widths
    /// alone; only one at the limit is weighed as the one distribution
    /// authority weighs it
    /// ([`intersection_cross_product_refused`](super::canonical_algebra::intersection_cross_product_refused)),
    /// building only the halves it divides into and paying for them first.
    pub(super) fn intersection_too_complex(&self, node: SemanticNodeId) -> Option<SemanticNodeId> {
        let graph = self.graph();
        let mut arms: Vec<SemanticNodeId> = Vec::new();
        let mut stack: Vec<SemanticNodeId> = vec![node];
        let mut seen: FxHashSet<SemanticNodeId> = FxHashSet::default();
        let mut any_union = false;
        while let Some(current) = stack.pop() {
            if !seen.insert(current) {
                continue;
            }
            let resolved = if current == node {
                current
            } else {
                match graph.node_data(current).as_deref() {
                    Some(
                        SemanticNodeData::DeclRef { .. }
                        | SemanticNodeData::Alias(_)
                        | SemanticNodeData::InstantiationRef { .. }
                        | SemanticNodeData::Opaque(QueryError::DeclPlaceholder { .. }),
                    ) => match self.unwrap_identity_carrier_for_relation(current) {
                        IdentityCarrierUnwrap::Concrete(concrete) => concrete,
                        IdentityCarrierUnwrap::Unresolvable => current,
                    },
                    _ => current,
                }
            };
            match graph.node_data(resolved).as_deref() {
                Some(SemanticNodeData::Intersection(members)) if resolved == current => {
                    stack.extend(members.iter().rev().copied());
                }
                Some(SemanticNodeData::Intersection(_)) => stack.push(resolved),
                // An arm that already is a refused intersection's recovery
                // is the checker's error type, which the intersection is:
                // it keeps its own refusal.
                Some(SemanticNodeData::Opaque(QueryError::CheckerRecovery {
                    diagnostic, ..
                })) if diagnostic.code
                    == crate::semantic_query::CheckerDiagnosticCode::UnionTooComplex =>
                {
                    return Some(resolved);
                }
                Some(SemanticNodeData::Union(_)) => {
                    any_union = true;
                    arms.push(resolved);
                }
                _ => arms.push(resolved),
            }
        }
        // A product taken whole under the checker's limit stays under it
        // however the checker divides or simplifies it: accepted from the
        // widths alone, with nothing built or charged.
        if !any_union || super::canonical_algebra::cross_product_under_limit(graph.store(), &arms) {
            return None;
        }
        let nullability =
            verter_session_query::flow::policy::NullabilityPolicy::from_strict_null_checks(
                self.dispatch_txn
                    .borrow()
                    .relation
                    .strict
                    .unwrap_or(StrictFamilyConfig::TS_STRICT)
                    .strict_null_checks,
            );
        let mut evidence = super::canonical_algebra::CanonicalEvidence::default();
        let refused = super::canonical_algebra::intersection_cross_product_refused(
            graph,
            &arms,
            nullability,
            self.construction_meter(),
            &mut evidence,
        );
        self.deposit_canonical_evidence(evidence);
        refused.map(|refusal| self.recover_at_operation_budget(refusal, Some(node)))
    }

    /// The pair a relation decides in place of `(source, target)` when
    /// either side is a written intersection whose canonical intersection
    /// differs from it (`getIntersectionType`: `string & ('a' | 1)` IS
    /// `'a'`, `number & string` IS `never`); `None` when neither is.
    fn reduced_authored_relation_pair(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<(SemanticNodeId, SemanticNodeId)> {
        let is_intersection = |node: SemanticNodeId| {
            matches!(
                self.graph().node_data(node).as_deref(),
                Some(SemanticNodeData::Intersection(_))
            )
        };
        if !is_intersection(source) && !is_intersection(target) {
            return None;
        }
        // An intersection whose cross product the checker refuses is its
        // TS2590 recovery, which relates as `any`.
        let source_recovery = if is_intersection(source) {
            self.intersection_too_complex(source)
        } else {
            None
        };
        let target_recovery = if source == target {
            source_recovery
        } else if is_intersection(target) {
            self.intersection_too_complex(target)
        } else {
            None
        };
        if source_recovery.is_some() || target_recovery.is_some() {
            return Some((
                source_recovery.unwrap_or(source),
                target_recovery.unwrap_or(target),
            ));
        }
        let nullability =
            verter_session_query::flow::policy::NullabilityPolicy::from_strict_null_checks(
                self.dispatch_txn
                    .borrow()
                    .relation
                    .strict
                    .unwrap_or(StrictFamilyConfig::TS_STRICT)
                    .strict_null_checks,
            );
        let graph = self.graph();
        // A source intersection over a union IS the distributed union of
        // intersections (`getIntersectionType`), even where its written
        // form stays the printed origin: `(A | B) & C` relates as
        // `(A & C) | (B & C)`.
        if let Some(SemanticNodeData::Intersection(arms)) = graph.node_data(source).as_deref() {
            let arms = arms.members_arc();
            if arms.iter().any(|arm| {
                matches!(
                    graph.node_data(*arm).as_deref(),
                    Some(SemanticNodeData::Union(_))
                )
            }) {
                if let Some(distributed) = self.distributed_intersection(&arms) {
                    if distributed != source {
                        return Some((distributed, target));
                    }
                }
            }
        }
        let mut evidence = super::canonical_algebra::CanonicalEvidence::default();
        let reduced_source = super::canonical_algebra::reduced_authored_intersection_charged(
            graph,
            source,
            nullability,
            self.construction_meter(),
            &mut evidence,
        );
        let reduced_target = super::canonical_algebra::reduced_authored_intersection_charged(
            graph,
            target,
            nullability,
            self.construction_meter(),
            &mut evidence,
        );
        self.deposit_canonical_evidence(evidence);
        (reduced_source.is_some() || reduced_target.is_some()).then(|| {
            (
                reduced_source.unwrap_or(source),
                reduced_target.unwrap_or(target),
            )
        })
    }

    /// Whether either side is a typed marker for a value Verter did not read,
    /// or the pair is one node that reaches such a marker anywhere inside it
    /// — an absence, an unmodelled position, an unsupported surface, a
    /// partial or control carrier. No relation over one is a fact: two
    /// markers are never the same type because they are the same marker,
    /// and a marker is never below `unknown` or above `never` because the
    /// relation cannot read it. The checker's error type (the checker
    /// recoveries and the `Failure` disposition) relates as `any`
    /// does, and a recursion or declaration carrier is unwrapped before it
    /// is compared, so neither is a marker here.
    ///
    /// A relation to a top type (`unknown`, `any`) holds for every type,
    /// whatever a marker stands for, so it stays decided.
    pub(super) fn relation_reads_unread_marker(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> bool {
        use super::query_error_disposition::{query_error_disposition, QueryErrorDisposition};
        let marker = |node: SemanticNodeId| match self.graph().node_data(node).as_deref() {
            Some(SemanticNodeData::Opaque(err)) => !matches!(
                query_error_disposition(err),
                QueryErrorDisposition::Failure
                    | QueryErrorDisposition::PermissiveWildcard
                    | QueryErrorDisposition::CheckerRecovery
                    | QueryErrorDisposition::BudgetRecovery
                    | QueryErrorDisposition::RecursionCarrier
                    | QueryErrorDisposition::ExpandableDecl
            ),
            _ => false,
        };
        let top = |node: SemanticNodeId| {
            matches!(
                self.graph().node_data(node).as_deref(),
                Some(SemanticNodeData::Primitive(
                    PrimitiveKind::Unknown | PrimitiveKind::Any
                ))
            )
        };
        // The same node relates to itself on identity only when it is known
        // throughout: `[marker]` is no more `[marker]` than the marker is
        // itself.
        let identical_unread = source == target && self.graph().node_reaches_unresolved(source);
        let source_marker = marker(source);
        // A declaration carrier against composition is a plan to read that
        // declaration in each arm, rather than a fact about an unread value.
        let source_distributes = source_marker
            && self.graph().node_data(source).is_some_and(|source| {
                self.graph()
                    .node_data(target)
                    .is_some_and(|target| declaration_source_distributes(&source, &target))
            });
        ((source_marker && !source_distributes) || marker(target) || identical_unread)
            && !top(target)
    }

    /// The O(tag) fast-reject prefilter (RI-5): decides the trivial
    /// primitive/identity/top/bottom cases inline BEFORE any recursive
    /// structural work. Non-trivial pairs return `Unknown` and fall
    /// through to the structural reducer.
    /// Whether a `null` / `undefined` source is an inference candidate for
    /// `target`: a type parameter or `infer` the active session binds, or a
    /// union holding one (`T | undefined`, which is `T` itself without
    /// `strictNullChecks`).
    fn null_deposits_into(&self, target: &SemanticNodeData) -> bool {
        if !self.relation_session_active() {
            return false;
        }
        let binder = |data: &SemanticNodeData| {
            matches!(
                data,
                SemanticNodeData::TypeParam { .. } | SemanticNodeData::Infer { .. }
            )
        };
        match target {
            SemanticNodeData::Union(members) => members.iter().any(|member| {
                self.graph()
                    .node_data(*member)
                    .as_deref()
                    .is_some_and(binder)
            }),
            data => binder(data),
        }
    }

    pub(super) fn shallow_relation_check(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> ShallowRelation {
        if self.relation_reads_unread_marker(source, target) {
            return ShallowRelation::Unknown;
        }
        if source == target {
            let mut no_bindings = Vec::new();
            if let Some(result) = self.try_identical_open_program_result(source, &mut no_bindings) {
                return match result {
                    RelationResult::Assignable { .. } => ShallowRelation::Assignable,
                    RelationResult::NotAssignable => ShallowRelation::NotAssignable,
                    RelationResult::Unknown => ShallowRelation::Unknown,
                };
            }
            return ShallowRelation::Assignable;
        }
        let graph = self.graph();
        let Some(source_data) = graph.node_data(source) else {
            return ShallowRelation::Unknown;
        };
        let Some(target_data) = graph.node_data(target) else {
            return ShallowRelation::Unknown;
        };
        if let Some((source, target)) = self.reduced_authored_relation_pair(source, target) {
            drop(source_data);
            drop(target_data);
            return self.shallow_relation_check(source, target);
        }
        match (&*source_data, &*target_data) {
            // The error-type wildcard fires BEFORE the `(_, Never)` bottom
            // arm — `error` relates bidirectionally like `any` (the same
            // arm order the structural reducer applies).
            // The permissive wildcard's rule, read from its owner.
            (from, to) if super::conditional_decision::wildcard_relates(from, to) => {
                ShallowRelation::Assignable
            }
            // `any` and the error type are assignable to everything but
            // `never`.
            (SemanticNodeData::Opaque(err), SemanticNodeData::Primitive(PrimitiveKind::Never))
                if err.is_error_type() =>
            {
                ShallowRelation::NotAssignable
            }
            (
                SemanticNodeData::Primitive(PrimitiveKind::Any),
                SemanticNodeData::Primitive(PrimitiveKind::Never),
            ) => ShallowRelation::NotAssignable,
            (SemanticNodeData::Opaque(err), _) if err.is_error_type() => {
                ShallowRelation::Assignable
            }
            (_, SemanticNodeData::Opaque(err)) if err.is_error_type() => {
                ShallowRelation::Assignable
            }
            // A type variable an inference binds takes `never` as its
            // candidate: the structural reducer deposits it.
            (SemanticNodeData::Primitive(PrimitiveKind::Never), target)
                if self.null_deposits_into(target) =>
            {
                ShallowRelation::Unknown
            }
            (SemanticNodeData::Primitive(PrimitiveKind::Never), _) => ShallowRelation::Assignable,
            (
                SemanticNodeData::Primitive(PrimitiveKind::Any),
                SemanticNodeData::Primitive(PrimitiveKind::Unknown),
            ) if self.strict_subtype_mode() => ShallowRelation::NotAssignable,
            (_, SemanticNodeData::Primitive(PrimitiveKind::Unknown)) => ShallowRelation::Assignable,
            (_, SemanticNodeData::Primitive(PrimitiveKind::Any)) => ShallowRelation::Assignable,
            (SemanticNodeData::Primitive(PrimitiveKind::Any), _) => {
                if self.subtype_mode() {
                    ShallowRelation::NotAssignable
                } else {
                    ShallowRelation::Assignable
                }
            }
            // A carrier or intersection may settle to `never`: the structural
            // reducer reads instantiated contributors before deciding bottom.
            (source, SemanticNodeData::Primitive(PrimitiveKind::Never))
                if is_settling_carrier(source)
                    || matches!(source, SemanticNodeData::Intersection(_)) =>
            {
                ShallowRelation::Unknown
            }
            (_, SemanticNodeData::Primitive(PrimitiveKind::Never)) => {
                ShallowRelation::NotAssignable
            }
            // Strict-family behavioral branch (RI-10), mirrored from the
            // structural reducer's arm order: with `strictNullChecks` OFF,
            // `null` / `undefined` are assignable to every remaining target
            // (`never` already rejected above) — a type parameter an inference
            // binds still takes them as its candidate.
            (
                SemanticNodeData::Primitive(PrimitiveKind::Null | PrimitiveKind::Undefined),
                target,
            ) if !self.null_deposits_into(target)
                && !self
                    .dispatch_txn
                    .borrow()
                    .relation
                    .strict
                    .unwrap_or(StrictFamilyConfig::TS_STRICT)
                    .strict_null_checks =>
            {
                ShallowRelation::Assignable
            }
            (SemanticNodeData::Primitive(a), SemanticNodeData::Primitive(b)) => {
                if a == b || (*a == PrimitiveKind::Undefined && *b == PrimitiveKind::Void) {
                    ShallowRelation::Assignable
                } else {
                    ShallowRelation::NotAssignable
                }
            }
            _ => ShallowRelation::Unknown,
        }
    }

    /// Construct a public payload. It names no explanation and touches no
    /// store table: an optional explanation is captured beside it, by the
    /// caller, only under `semantic-observe`.
    fn relation_payload(
        &self,
        outcome: RelationOutcome,
        bindings: Arc<[InferBinding]>,
    ) -> RelationPayload {
        RelationPayload {
            outcome,
            bindings: bindings.to_vec().into(),
            recursion: crate::semantic_query::RelationRecursionFootprint::default(),
        }
    }

    /// Dispatch-aware relation judgement: the Object-vs-Record arm first,
    /// then the identity-carrier unwrap, then the structural worklist.
    fn decide_relation_with_dispatch(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        intersection_target_arm: bool,
    ) -> RelationResult {
        let pair = match self.decide_relation_before_worklist(
            source,
            target,
            bindings,
            intersection_target_arm,
        ) {
            ControlFlow::Break(result) => return result,
            ControlFlow::Continue(BeforeWorklist::Pair(pair)) => pair,
            ControlFlow::Continue(BeforeWorklist::Objects(views)) => {
                let (source, target) = *views;
                return self.relate_objects(source, target, bindings);
            }
        };
        self.decide_relation(
            pair.source,
            pair.target,
            bindings,
            pair.intersection_target_arm,
        )
    }

    /// [`Self::decide_relation_with_dispatch`] up to its structural
    /// worklist: the recursion entry, the variance and type-argument
    /// judgements, the alias normalization and the operands' unwraps.
    /// `Break` is the verdict one of them decided; `Continue` is what the
    /// dispatch relates next: the pair its worklist
    /// ([`Self::decide_relation`]) relates, or the object comparison the
    /// Object-vs-Record arm reached.
    fn decide_relation_before_worklist(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        intersection_target_arm: bool,
    ) -> ControlFlow<RelationResult, BeforeWorklist> {
        // The checker's `recursiveTypeRelatedTo` entry, judged on the
        // operands the carriers stand for.
        let concrete_read = self.observe_read(|| {
            [source, target].map(|operand| self.unwrap_identity_carrier_for_relation(operand))
        });
        let [source_unwrap, target_unwrap] = *concrete_read.value();
        let concrete = [(source, source_unwrap), (target, target_unwrap)].map(
            |(operand, unwrap)| match unwrap {
                IdentityCarrierUnwrap::Concrete(id) => id,
                IdentityCarrierUnwrap::Unresolvable => operand,
            },
        );
        // Without `strictNullChecks` a union of one type and `null` /
        // `undefined` is that type to the checker: the pair relates as the
        // pair of its member, one recursion entry, not a union and then its
        // member.
        let erased = concrete.map(|operand| self.relation_union_erased_member(operand));
        if erased[0].is_some() || erased[1].is_some() {
            let _ = concrete_read.adopt(self);
            return self.decide_relation_before_worklist(
                erased[0].unwrap_or(source),
                erased[1].unwrap_or(target),
                bindings,
                intersection_target_arm,
            );
        }
        if let Some(result) = self.enter_checker_recursion([source, target], concrete) {
            let _ = concrete_read.adopt(self);
            return ControlFlow::Break(result);
        }
        // Two references to one generic declaration infer from, and relate
        // by, their type arguments' variance before any structural
        // comparison.
        if let Some(result) = self.infer_from_type_arguments(source, target, bindings) {
            let _ = concrete_read.discard();
            return ControlFlow::Break(result);
        }
        if let Some(result) = self.relate_by_variance(source, target, bindings) {
            let _ = concrete_read.discard();
            return ControlFlow::Break(result);
        }
        // Alias applications on either side stand for the references their
        // bodies instantiate to. Normalize both before comparing arguments.
        let through_alias = (
            self.declaration_reference_for_relation(source)
                .unwrap_or(source),
            self.declaration_reference_for_relation(target)
                .unwrap_or(target),
        );
        if through_alias != (source, target) {
            let (source, target) = through_alias;
            if let Some(result) = self.infer_from_type_arguments(source, target, bindings) {
                let _ = concrete_read.discard();
                return ControlFlow::Break(result);
            }
            if let Some(result) = self.relate_by_variance(source, target, bindings) {
                let _ = concrete_read.discard();
                return ControlFlow::Break(result);
            }
        }
        let _ = concrete_read.adopt(self);
        match self.try_object_vs_record_relation(source, target, bindings, intersection_target_arm)
        {
            Some(RecordRelation::Decided(result)) => return ControlFlow::Break(result),
            Some(RecordRelation::Objects(views)) => {
                return ControlFlow::Continue(BeforeWorklist::Objects(views));
            }
            None => {}
        }
        // A naked type parameter on the other side takes the operand as it
        // is written: an inference records the declaration carrier (an
        // interface-typed argument infers the interface, `id(i)` is `I`),
        // never the surface it stands for — unless that surface is an
        // intrinsic type, which no declaration names (`type S = string`
        // makes `id(x as S)` a `string`).
        let is_binder = |node: SemanticNodeId| {
            matches!(
                self.graph().node_data(node).as_deref(),
                Some(SemanticNodeData::TypeParam { .. })
            )
        };
        let intrinsic = |node: SemanticNodeId| {
            matches!(
                self.graph().node_data(node).as_deref(),
                Some(SemanticNodeData::Primitive(_) | SemanticNodeData::Literal(_))
            )
        };
        let (source_is_binder, target_is_binder) = (is_binder(source), is_binder(target));
        // A target composition still needs the source's declaration at each
        // arm: unwrapping it now would bypass same-generic variance there.
        // A source composition keeps its existing distribution order.
        let target_composition = source != concrete[0]
            && matches!(
                self.graph().node_data(concrete[1]).as_deref(),
                Some(SemanticNodeData::Union(_) | SemanticNodeData::Intersection(_))
            );
        let source_reference = if target_composition {
            self.reference_operand_for_relation(source)
                .unwrap_or(source)
        } else {
            source
        };
        let preserve_source_reference = target_composition
            && self
                .graph()
                .node_data(source_reference)
                .as_deref()
                .is_some_and(is_declaration_reference)
            && matches!(
                self.graph().node_data(concrete[0]).as_deref(),
                Some(
                    SemanticNodeData::Object(_)
                        | SemanticNodeData::Array { .. }
                        | SemanticNodeData::Tuple { .. }
                        | SemanticNodeData::Signature { .. }
                )
            );
        // A binder takes the other operand as written, a carrier the lane
        // cannot resolve included (an inference candidate is recorded
        // verbatim and resolves at the bound's own demand points). The
        // operands' unwraps are the ones read above, whose observations
        // this judgement has already adopted.
        let source = match source_unwrap {
            IdentityCarrierUnwrap::Concrete(id) if target_is_binder && !intrinsic(id) => source,
            IdentityCarrierUnwrap::Concrete(id) => id,
            IdentityCarrierUnwrap::Unresolvable if target_is_binder => source,
            IdentityCarrierUnwrap::Unresolvable => {
                return ControlFlow::Break(RelationResult::Unknown)
            }
        };
        let target = match target_unwrap {
            IdentityCarrierUnwrap::Concrete(id) if source_is_binder && !intrinsic(id) => target,
            IdentityCarrierUnwrap::Concrete(id) => id,
            IdentityCarrierUnwrap::Unresolvable if source_is_binder => target,
            IdentityCarrierUnwrap::Unresolvable => {
                return ControlFlow::Break(RelationResult::Unknown)
            }
        };
        let source = if preserve_source_reference {
            source_reference
        } else {
            source
        };
        // A declaration naming a homomorphic mapped type over a parameter
        // the session infers reverse-maps where it is unwrapped.
        if let Some(spec) = self.reverse_mapping_target(target) {
            return ControlFlow::Break(self.relate_reverse_mapping(source, spec, bindings));
        }
        // A key-remapped one infers nothing to its parameter, which then
        // stands for what it fixes to.
        if let Some(instantiated) = self.remapped_mapping_without_inference(target) {
            return ControlFlow::Break(self.relate_member(
                source,
                instantiated,
                bindings,
                InferPosition::Covariant,
            ));
        }
        // Function-inference demand point (the pre-relation function-infer
        // case, now inside the authority): with an active session and a
        // Function pattern, a check still riding a deferred /
        // `InstantiationRef` shell materialises through the oracle demand
        // so positional binding can zip its signature.
        if self.relation_session_active()
            && self.relation_pattern_info(target).is_some()
            && matches!(
                self.graph().node_data(target).as_deref(),
                Some(SemanticNodeData::Signature { .. })
            )
        {
            let materialised = self.materialise_function_infer_check(source);
            if materialised != source {
                return ControlFlow::Continue(BeforeWorklist::Pair(WorklistPair {
                    source: materialised,
                    target,
                    intersection_target_arm,
                }));
            }
        }
        ControlFlow::Continue(BeforeWorklist::Pair(WorklistPair {
            source,
            target,
            intersection_target_arm,
        }))
    }

    /// Materialise a function-infer check through the oracle's transit
    /// demand (the retired pre-relation path): deferred-shell evaluation,
    /// then a one-level demanded `Instantiate` for an `InstantiationRef`
    /// carrier. Returns the input unchanged when no materialisation fires.
    fn materialise_function_infer_check(&self, check: SemanticNodeId) -> SemanticNodeId {
        let graph = self.graph();
        let oracle_demand = ProjectionReductionContext::structural_transit_with_mode(
            crate::semantic_query::ProjectionMode::Navigate,
        );
        let mut resolved = self
            .evaluate_deferred_semantic_node_with_context(check, oracle_demand)
            .into_active_query_build_node(self);
        if let Some(SemanticNodeData::InstantiationRef { base, args }) =
            graph.node_data(resolved).as_deref()
        {
            let owner_canonical = base.canonical_id.clone();
            let slot = self.type_slot_for(
                base.canonical_id.clone(),
                base.owner,
                base.decl_name.clone(),
            );
            let args: Arc<[SemanticNodeId]> = Arc::from(
                args.iter()
                    .map(|arg| {
                        self.evaluate_deferred_semantic_node_with_context(*arg, oracle_demand)
                            .into_active_query_build_node(self)
                    })
                    .collect::<Vec<_>>()
                    .into_boxed_slice(),
            );
            let read = self.execute_read(SemanticQueryKey::Instantiate(
                crate::semantic_query::InstantiateKey::new(
                    slot,
                    args,
                    self.instantiate_context_for(&owner_canonical, oracle_demand),
                ),
            ));
            crate::request_context::observe_component_meta_read_suppress(&read);
            if let QueryResult::Value(id) = read.value {
                resolved = self.evaluate_deferred_semantic_node(id);
            }
        }
        resolved
    }

    /// The iterative structural worklist driver. Consumes a worklist of
    /// pairs and reducers, combining the final [`RelationResult`].
    ///
    /// **Termination.** Every worklist step is charged to the
    /// connected-work ledger ([`Self::charge_relation_work`]). A refusal
    /// poisons the frame with the typed [`RecursionOrBudgetCap`] (the public
    /// `BudgetExceeded` outcome) and yields `Unknown` — the SCC gate routes
    /// the whole component through ReturnOnly.
    pub(super) fn decide_relation(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        intersection_target_arm: bool,
    ) -> RelationResult {
        // A worklist that stops early leaves its inline recursion entries
        // open; the frame's depth is its own again once it returns.
        let depth = self.top_relation_chain_depth();
        let result =
            self.decide_relation_worklist(source, target, bindings, intersection_target_arm);
        self.restore_relation_chain_depth(depth);
        result
    }

    fn decide_relation_worklist(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        intersection_target_arm: bool,
    ) -> RelationResult {
        RelationCx::new(self).decide_relation_worklist(
            source,
            target,
            bindings,
            intersection_target_arm,
        )
    }

    /// Whether a recursive sub-pair must re-enter the full memoized relation
    /// authority instead of expanding inline.
    ///
    /// A `Conditional` always must: its branch selection is itself a
    /// relation, so expanding it inline would run a second selection outside
    /// the memo.
    ///
    /// A declaration CARRIER (a `DeclRef` / `InstantiationRef` / an
    /// unexpanded declaration or recursive-reference placeholder), a
    /// mapped type, a `keyof` or an indexed access on either side must too:
    /// the checker relates the type a carrier names — an indexed access over
    /// a type that is not generic IS the property type it reads, so a tuple
    /// element `Rec["a"]` relates as `any` — which only the canonical
    /// frame's identity unwrap reveals — an intersection target `QA & QB` distributes into pairs
    /// whose arms are declarations, a nominal pair compares DECLARING
    /// identities, and expanded inline a carrier answers `Unknown`, which a
    /// subtype reduction reads as undecided (`A1[]` below `{ x: string }[]`
    /// relates `A1` to `{ x: string }`, `{ v: A1 }` below `{ v: D1 }`
    /// relates `A1` to `D1`). The canonical frame's memo also closes a
    /// recursive declaration's cycle coinductively. An intersection source
    /// whose members relate to the target alone relates through the object
    /// they compose after them ([`Self::relate_composed_intersection`]).
    ///
    /// This runs on EVERY `RelateWork::Eval`, so its cost is the relation
    /// engine's per-pair floor: each side's node data is read AT MOST ONCE.
    /// A `Conditional` source short-circuits after a single read.
    fn relation_eval_requires_canonical_frame(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> bool {
        RelationCx::new(self).relation_eval_requires_canonical_frame(source, target)
    }

    /// Whether `target` is a declaration carrier naming an object type —
    /// a target an intersection source relates to through the object its
    /// members compose ([`Self::relate_composed_intersection`]), as it does
    /// to an object literal type.
    fn carrier_names_object(&self, target: SemanticNodeId) -> bool {
        match self.unwrap_identity_carrier_for_relation(target) {
            IdentityCarrierUnwrap::Concrete(resolved) => {
                resolved != target
                    && matches!(
                        self.graph().node_data(resolved).as_deref(),
                        Some(SemanticNodeData::Object(_))
                    )
            }
            IdentityCarrierUnwrap::Unresolvable => false,
        }
    }

    /// Whether either side of a composite arm pair is a declaration
    /// carrier (a `DeclRef` / `InstantiationRef` / an unexpanded
    /// declaration placeholder) the inline deferred gate would answer
    /// `Unknown` for.
    fn arm_pair_names_a_declaration_carrier(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> bool {
        RelationCx::new(self).arm_pair_names_a_declaration_carrier(source, target)
    }

    /// The array and tuple pairs of [`Self::expand_pair`], decided outside
    /// its frame (a relation nests one `expand_pair` per level): an array
    /// relates its elements covariantly, a tuple position by position under
    /// the checker's arity rules, an array to a tuple as one rest position
    /// and a tuple to an array element by element. `false` for any other
    /// pair.
    // The arms below each decide one pair of [`Self::expand_pair`] outside
    // its frame: a relation nests one `expand_pair` per level, so its frame
    // is paid a hundred times at the checker's depth limit.
    /// `unknown` against an object type or a union: without
    /// `strictNullChecks` it relates as `{}` (`null` and `undefined`
    /// inhabit every type); with it, it fits a union holding `null`,
    /// `undefined` and the empty object type `{}` itself — the checker's
    /// unknown union — and nothing narrower (`{ a?: 1 } | null |
    /// undefined` does not take it). `None` for any other target.
    #[inline(never)]
    fn relate_unknown_source(
        &self,
        target: SemanticNodeId,
        target_data: &SemanticNodeData,
        strict_null_checks: bool,
    ) -> Option<PairStep> {
        if !matches!(
            target_data,
            SemanticNodeData::Object(_) | SemanticNodeData::Union(_)
        ) {
            return None;
        }
        let graph = self.graph();
        if !strict_null_checks {
            // Only an object type takes it: never `object`, a primitive or
            // `null` / `undefined` arm.
            let object_arms: Vec<SemanticNodeId> = match target_data {
                SemanticNodeData::Union(members) => members
                    .iter()
                    .copied()
                    .filter(|member| {
                        matches!(
                            graph.node_data(*member).as_deref(),
                            Some(SemanticNodeData::Object(_))
                        )
                    })
                    .collect(),
                _ => vec![target],
            };
            if !object_arms.is_empty() {
                let object_target =
                    self.intern_normalized_union_or_intersection(&object_arms, true);
                return Some(PairStep::Relate(self.empty_object(), object_target));
            }
        }
        let SemanticNodeData::Union(members) = target_data else {
            return None;
        };
        let holds = |wanted: &dyn Fn(&SemanticNodeData) -> bool| {
            members
                .iter()
                .any(|member| graph.node_data(*member).as_deref().is_some_and(wanted))
        };
        (holds(&|data| matches!(data, SemanticNodeData::Primitive(PrimitiveKind::Null)))
            && holds(&|data| matches!(data, SemanticNodeData::Primitive(PrimitiveKind::Undefined)))
            && holds(&|data| {
                matches!(data, SemanticNodeData::Object(view)
                    if view.closed().is_empty()
                        && view.call_signatures.is_empty()
                        && view.construct_signatures.is_empty()
                        && view.index_signatures.is_empty())
            }))
        .then_some(PairStep::Assignable)
    }

    fn infer_union_candidates(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult> {
        if !self.relation_session_reads_candidates_only() {
            return None;
        }
        let reverse = self.relation_current_occurrence().variance == VariancePhase::Contravariant;
        let (from, into) = if reverse {
            (target, source)
        } else {
            (source, target)
        };
        let graph = self.graph();
        let from_members = match graph.node_data(from).as_deref() {
            Some(SemanticNodeData::Union(members)) => {
                self.relation_union_members(&members.members_arc()).to_vec()
            }
            _ => vec![from],
        };
        let into_members = match graph.node_data(into).as_deref() {
            Some(SemanticNodeData::Union(members)) => {
                Some(self.relation_union_members(&members.members_arc()))
            }
            _ if from_members.len() == 1 => return None,
            _ => None,
        };
        let relate = |from, into, bindings: &mut Vec<InferBinding>| {
            let (source, target) = if reverse { (into, from) } else { (from, into) };
            self.relate_member(source, target, bindings, InferPosition::Covariant)
        };
        match self.union_source_inferred_to_naked_parameter(&from_members, into) {
            Some(NakedUnionInference::Relate {
                closely,
                inferred,
                parameter,
            }) => {
                for (from, into) in closely {
                    let _ = relate(from, into, bindings);
                }
                let _ = relate(inferred, parameter, bindings);
            }
            Some(NakedUnionInference::Matched {
                closely,
                source,
                parameter,
            }) => {
                for (from, into) in closely {
                    let _ = relate(from, into, bindings);
                }
                let _ = self.matched_union_inference(source, parameter, bindings);
            }
            None => {
                for from in from_members {
                    if let Some(into_members) = &into_members {
                        for &into in into_members.iter() {
                            let _ = relate(from, into, bindings);
                        }
                    } else {
                        let _ = relate(from, into, bindings);
                    }
                }
            }
        }
        Some(assignable(bindings))
    }

    construction_ordinal_seam! {
        /// Whether this pair can be decided without any visible collector.
        /// Summaries are graph-owned; no operand walk is made at this entry.
        fn relation_pair_is_session_independent(&self, key: &RelateMemoKey) -> bool {
            #[cfg(any(test, feature = "test-support"))]
            if crate::engine_test_knobs::relation_shadow_collecting() {
                return false;
            }
            let txn = self.dispatch_txn.borrow();
            if txn.active_session().is_none() {
                return false;
            }
            for position in txn.relation.visible_collecting_positions() {
                let session = &txn.relation.sessions[position];
                if session.context_key().verdict_use != crate::semantic_query::InferenceVerdictUse::Decides
                    || session.reverse_active()
                    || self.pair_mentions_session_variable(session, [key.source, key.target])
                {
                    return false;
                }
            }
            true
        }
    }

    /// Whether either side of `pair` mentions a variable `session` infers.
    /// The checker's inference walk stops at a target that could contain no
    /// type variable (`couldContainTypeVariables`), so a cycle the relation
    /// meets beneath a pair naming none of the session's variables — a
    /// generic method instantiated in another's context, its own type
    /// parameters one level deeper each time — is no inference circularity.
    /// A sealed carrier, whose parts are not enumerable here, counts as
    /// mentioning one.
    fn pair_mentions_session_variable(
        &self,
        session: &InferenceSession,
        pair: [SemanticNodeId; 2],
    ) -> bool {
        let graph = self.graph();
        // A dependent target settles the question without preparing the
        // source's summary, as in inference's ordinary target-first walk.
        for node in pair.into_iter().rev() {
            let summary = graph.binder_dependencies_for(node);
            if summary.has_open_carrier() {
                return true;
            }
            if !summary.may_mention_binder() && !summary.has_infer_dependencies() {
                continue;
            }
            if session
                .context_key()
                .inferable_params
                .ids()
                .iter()
                .any(|&parameter| !self.binder_dependency_proves_absent(node, parameter))
            {
                return true;
            }
        }
        false
    }

    /// A fixed union member matches only when the shared inference walk
    /// actually reaches the naked variable at this priority. Declaration
    /// shape alone says nothing about which members inference can reach.
    fn infers_into_fixed_member(
        &self,
        member: SemanticNodeId,
        fixed: SemanticNodeId,
        parameter: SemanticNodeId,
    ) -> FixedMemberInference {
        let Some(checkpoint) = self.relation_session_checkpoint() else {
            return FixedMemberInference::Unmatched;
        };
        let occurrence = self.relation_current_occurrence();
        let priority = occurrence.priority;
        let (session_id, previous_circularity) = {
            let mut txn = self.dispatch_txn.borrow_mut();
            let Some(session) = txn.active_session_mut() else {
                return FixedMemberInference::Unmatched;
            };
            (
                session.id,
                std::mem::take(&mut session.inference_circularity),
            )
        };
        let (source, target) = if occurrence.variance == VariancePhase::Contravariant {
            (fixed, member)
        } else {
            (member, fixed)
        };
        let step =
            self.execute_relate_with_occurrence(self.relate_key_for(source, target), occurrence);
        let circularity = {
            let mut txn = self.dispatch_txn.borrow_mut();
            let session = txn
                .relation
                .session_mut(session_id)
                .expect("trial retains its inference session");
            let circularity = session.inference_circularity;
            session.inference_circularity |= previous_circularity;
            circularity
        };
        let reached = self
            .dispatch_txn
            .borrow()
            .active_session()
            .is_some_and(|session| session.inferred_since(&checkpoint, parameter, priority));
        self.relation_session_rollback(&Some(checkpoint));
        if circularity {
            FixedMemberInference::Circular
        } else if reached && !matches!(step, super::dispatch_txn::RelationStep::BudgetExceeded(_)) {
            FixedMemberInference::Matched
        } else {
            FixedMemberInference::Unmatched
        }
    }

    /// The inference the members of `source` make against a union `target`
    /// holding exactly one type variable the collecting session infers (the
    /// checker's `inferToMultipleTypes` with one naked type variable, after
    /// `inferFromMatchingTypes`): the source members identical to a member
    /// of the target that is not the variable — or string and number
    /// literals whose base is one (`isTypeOrBaseIdenticalTo`) — are
    /// removed, `boolean` on either side being its two literals, as the
    /// checker's union holds it, and what remains is inferred to the variable as ONE union
    /// candidate (`string | number | undefined` against `T | undefined`
    /// infers `T` as `string | number`). A member that is no identical
    /// match but a reference to the declaration a fixed member references
    /// (`isTypeCloselyMatchedBy`) is then paired with that member: `R |
    /// PromiseLike<R>` against `T | PromiseLike<T>` infers `T` from the
    /// two references and from `R` alone. A member referencing another
    /// generic interface or class, against a fixed member referencing one
    /// whose type arguments mention the variable, pairs with that member
    /// the same way: the checker infers into it, never into the variable
    /// ([`Self::infers_into_fixed_member`]). When every member matched, the
    /// whole source is a lower-priority inference to the variable
    /// ([`NakedUnionInference::Matched`]). `None` when no inference session
    /// collects or the target is no such union — a type parameter the
    /// session does not infer is a fixed member like any other — and the
    /// members then relate one by one.
    #[inline(never)]
    fn union_source_inferred_to_naked_parameter(
        &self,
        source: &[SemanticNodeId],
        target: SemanticNodeId,
    ) -> Option<NakedUnionInference> {
        let graph = self.graph();
        let target_members: Vec<SemanticNodeId> = match graph.node_data(target).as_deref() {
            Some(SemanticNodeData::Union(members)) => members.iter().copied().collect(),
            _ => return None,
        };
        let (parameters, fixed): (Vec<SemanticNodeId>, Vec<SemanticNodeId>) = {
            let txn = self.dispatch_txn.borrow();
            let session = txn.active_session()?;
            target_members
                .into_iter()
                .partition(|member| session.infers(*member))
        };
        let [parameter] = parameters.as_slice() else {
            return None;
        };
        // `boolean` is the union `false | true` to the checker.
        let boolean_literals = |members: &[SemanticNodeId]| -> Vec<SemanticNodeId> {
            members
                .iter()
                .flat_map(|member| match graph.node_data(*member).as_deref() {
                    Some(SemanticNodeData::Primitive(PrimitiveKind::Boolean)) => [false, true]
                        .map(|value| {
                            graph.intern_node(SemanticNodeData::Literal(LiteralValue::Boolean(
                                value,
                            )))
                        })
                        .to_vec(),
                    _ => vec![*member],
                })
                .collect()
        };
        let fixed = boolean_literals(&fixed);
        let source_members = boolean_literals(source);
        // Identity is the scope-insensitive structural comparator the
        // canonical algebra decides constituent identity with; a comparison
        // it cannot finish leaves the members to relate one by one.
        let mut evidence = super::canonical_algebra::CanonicalEvidence::default();
        let mut budget = super::canonical_algebra::COMPARE_WORK_BUDGET;
        let mut undecided = false;
        let mut identical = |member: SemanticNodeId, target: SemanticNodeId| {
            match super::canonical_algebra::compare_structural(
                graph.store(),
                member,
                target,
                &mut evidence,
                &mut budget,
            ) {
                super::canonical_algebra::StructuralIdentity::Equal => true,
                super::canonical_algebra::StructuralIdentity::Distinct => false,
                super::canonical_algebra::StructuralIdentity::Incomplete => {
                    undecided = true;
                    false
                }
            }
        };
        let mut matched = |member: SemanticNodeId| {
            fixed.iter().any(|target| {
                identical(member, *target)
                    || matches!(
                        (
                            graph.node_data(*target).as_deref(),
                            graph.node_data(member).as_deref(),
                        ),
                        (
                            Some(SemanticNodeData::Primitive(PrimitiveKind::String)),
                            Some(SemanticNodeData::Literal(LiteralValue::String(_))),
                        ) | (
                            Some(SemanticNodeData::Primitive(PrimitiveKind::Number)),
                            Some(SemanticNodeData::Literal(LiteralValue::Number(_))),
                        )
                    )
            })
        };
        let unmatched: Vec<SemanticNodeId> = source_members
            .iter()
            .copied()
            .filter(|member| !matched(*member))
            .collect();
        if undecided {
            return None;
        }
        // The second matching pass: each remaining fixed member takes the
        // remaining source members that reference its declaration.
        let mut closely = Vec::new();
        let mut unmatched = unmatched;
        for target_member in &fixed {
            let (paired, rest): (Vec<_>, Vec<_>) = unmatched.into_iter().partition(|member| {
                member != target_member && self.references_one_declaration(*member, *target_member)
            });
            closely.extend(paired.into_iter().map(|member| (member, *target_member)));
            unmatched = rest;
        }
        // Then each takes the remaining members the checker infers into it
        // through another declaration's reference: they relate and infer
        // there, never reaching the variable.
        let mut circularity = false;
        let candidates_only = self.relation_session_reads_candidates_only();
        let mut matched = vec![false; unmatched.len()];
        for target_member in &fixed {
            for (index, member) in unmatched.iter().enumerate() {
                if !candidates_only && matched[index] {
                    continue;
                }
                if member == target_member {
                    continue;
                }
                let inferred = self.infers_into_fixed_member(*member, *target_member, *parameter);
                circularity |= matches!(inferred, FixedMemberInference::Circular);
                let inferred = matches!(inferred, FixedMemberInference::Matched);
                if candidates_only || inferred {
                    closely.push((*member, *target_member));
                }
                matched[index] |= inferred;
            }
        }
        let unmatched: Vec<_> = unmatched
            .into_iter()
            .zip(matched)
            .filter_map(|(member, matched)| (!matched).then_some(member))
            .collect();
        if circularity {
            return Some(NakedUnionInference::Matched {
                closely,
                source: self.intern_normalized_union_or_intersection(source, true),
                parameter: *parameter,
            });
        }
        Some(match unmatched.as_slice() {
            [] => NakedUnionInference::Matched {
                closely,
                source: match source {
                    [single] => *single,
                    _ => self.intern_normalized_union_or_intersection(source, true),
                },
                parameter: *parameter,
            },
            [single] => NakedUnionInference::Relate {
                closely,
                inferred: *single,
                parameter: *parameter,
            },
            _ => NakedUnionInference::Relate {
                closely,
                inferred: self.intern_normalized_union_or_intersection(&unmatched, true),
                parameter: *parameter,
            },
        })
    }

    /// A matched source's lower-priority inference to the target's naked
    /// type variable: every member already relates to the fixed member it
    /// matched, so the relation holds once the session takes the candidate.
    fn matched_union_inference(
        &self,
        source: SemanticNodeId,
        parameter: SemanticNodeId,
        bindings: &[InferBinding],
    ) -> RelationResult {
        let occurrence = InferenceOccurrence {
            priority: InferenceCandidatePriority::MatchedUnionRemainder,
            ..self.relation_current_occurrence()
        };
        if self.relation_deposit(parameter, source, occurrence) {
            assignable(bindings)
        } else {
            RelationResult::Unknown
        }
    }

    /// Relate closed, single-property scalar object unions through a property
    /// index. Only missing-property negatives are batched; matching keys still
    /// enter the normal member authority, in authored order. Inference,
    /// freshness, signatures, index signatures and deferred values retain the
    /// general relation path.
    fn relate_indexed_object_unions(
        &self,
        sources: &[SemanticNodeId],
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult> {
        if self.relation_session_active()
            || self.current_relation_kind() != RelationKind::Assignable
        {
            return None;
        }
        if self
            .dispatch_txn
            .borrow()
            .reentry()
            .nearest_relate()
            .is_some_and(|(key, _)| {
                key.source_freshness != crate::semantic_query::FreshnessKey::Regular
            })
        {
            return None;
        }
        let graph = self.graph();
        let key_of = |node, target_arm| {
            #[cfg(any(test, feature = "test-support"))]
            RELATION_UNION_ARM_VISITS.with(|count| count.set(count.get() + 1));
            let data = graph.node_data(node)?;
            let SemanticNodeData::Object(surface) = data.as_ref() else {
                return None;
            };
            let [member] = surface.positive_members() else {
                return None;
            };
            if member.optional
                || member.method_kind.is_some()
                || !member.visibility.is_public()
                || !surface.index_signatures.is_empty()
                || surface.closed().has_index_signature()
                || !surface.call_signatures.is_empty()
                || !surface.construct_signatures.is_empty()
                || !matches!(
                    graph.node_data(member.value).as_deref(),
                    Some(
                        SemanticNodeData::Literal(_)
                            | SemanticNodeData::Primitive(
                                PrimitiveKind::String
                                    | PrimitiveKind::Number
                                    | PrimitiveKind::Boolean
                                    | PrimitiveKind::BigInt
                                    | PrimitiveKind::Symbol
                            )
                    )
                )
            {
                return None;
            }
            // Unit-valued targets can collectively cover a broad scalar
            // source through discriminant splitting, even when no arm takes
            // it whole. That proof remains with the general union path.
            if target_arm
                && matches!(
                    graph.node_data(member.value).as_deref(),
                    Some(SemanticNodeData::Literal(_))
                )
            {
                return None;
            }
            let key = member.key.cloned_known()?;
            Some(match key.element_access_equivalent() {
                Some(numeric @ crate::semantic_query::PropertyKey::Number(_))
                    if matches!(key, crate::semantic_query::PropertyKey::String(_)) =>
                {
                    numeric
                }
                _ => key,
            })
        };
        let target_members = match graph.node_data(target)?.as_ref() {
            SemanticNodeData::Union(members) => members.members_arc(),
            _ => return None,
        };
        let targets = self.relation_union_members(&target_members);
        // Preparing the index spends work ahead of authored alternatives.
        // When that work could compete with a checker refusal, let the
        // ordinary worklist preserve the order of both boundaries (including
        // recovery after a refused alternative). Require room for preparation,
        // source/matching visits and the remaining pairs' work before reading
        // the apparent Object surface or charging any index preparation.
        let chain = self.current_relation_chain()?;
        let comparison_room = self
            .dispatch_txn
            .borrow()
            .relation
            .chain_comparisons
            .iter()
            .find(|(base, _)| *base == chain.base)
            .map(|(_, comparisons)| comparisons.remaining())?;
        // Each source tries at most every target plus its scalar value.
        // If those comparisons cannot reach a checker refusal, keep the
        // index's existing work accounting even under a tight work allowance;
        // changing paths there can change a partly warm cost receipt.
        let possible_comparisons = sources
            .len()
            .saturating_mul(targets.len().saturating_add(1));
        if comparison_room as usize <= possible_comparisons {
            let preparation_room = sources
                .len()
                .saturating_mul(3)
                .saturating_add(targets.len())
                .saturating_add(
                    (comparison_room as usize)
                        .saturating_add(1)
                        .saturating_mul(2),
                );
            if self.connected_demand.work_available().ok()? < preparation_room {
                return None;
            }
        }
        let source_keys = sources
            .iter()
            .copied()
            .map(|node| key_of(node, false))
            .collect::<Option<Vec<_>>>()?;
        let target_keys = targets
            .iter()
            .copied()
            .map(|node| key_of(node, true))
            .collect::<Option<Vec<_>>>()?;
        // Repeated nodes can serve already-paid pair receipts. Leave their
        // accounting to the ordinary path rather than count them twice.
        if sources.iter().copied().collect::<FxHashSet<_>>().len() != sources.len()
            || targets.iter().copied().collect::<FxHashSet<_>>().len() != targets.len()
            || targets.is_empty()
        {
            return None;
        }
        let positional =
            sources.len() >= targets.len() && sources.len().is_multiple_of(targets.len());
        if positional
            && source_keys
                .iter()
                .enumerate()
                .all(|(position, key)| *key == target_keys[position % targets.len()])
        {
            return None;
        }
        // Missing own properties may be supplied by the project's apparent
        // Object interface. Read it once per canonical context, and keep any
        // such target on the ordinary property authority.
        // An absent global returns before any query entry; a published global
        // costs one query-entry unit per negative pair. Mixed contexts keep
        // the general path so a batch never charges the wrong entry cost.
        let default_canonical = self.wrapper_demand_canonical();
        let mut apparent_keys: FxHashMap<
            verter_type_expr::OwnedStr,
            (FxHashSet<crate::semantic_query::PropertyKey>, usize),
        > = FxHashMap::default();
        let mut pair_units = None;
        for (&target, key) in targets.iter().zip(&target_keys) {
            #[cfg(any(test, feature = "test-support"))]
            RELATION_UNION_ARM_VISITS.with(|count| count.set(count.get() + 1));
            let data = graph.node_data(target)?;
            let SemanticNodeData::Object(surface) = data.as_ref() else {
                return None;
            };
            let canonical = default_canonical
                .clone()
                .or_else(|| surface.positive_members()[0].declaration_origin.clone());
            let Some(canonical) = canonical else {
                if pair_units.is_some_and(|units| units != 1) {
                    return None;
                }
                pair_units = Some(1);
                continue;
            };
            if !apparent_keys.contains_key(&canonical) {
                let keys = match self.global_wrapper_surface("Object", &[], canonical.as_ref()) {
                    super::apparent_type::GlobalWrapper::Absent => (FxHashSet::default(), 1),
                    super::apparent_type::GlobalWrapper::Unsettled => return None,
                    super::apparent_type::GlobalWrapper::Surface(node) => {
                        let data = graph.node_data(node)?;
                        let SemanticNodeData::Object(view) = data.as_ref() else {
                            return None;
                        };
                        let keys = view
                            .positive_members()
                            .iter()
                            .filter_map(|member| member.key.cloned_known())
                            .map(|key| match key.element_access_equivalent() {
                                Some(numeric @ crate::semantic_query::PropertyKey::Number(_))
                                    if matches!(
                                        key,
                                        crate::semantic_query::PropertyKey::String(_)
                                    ) =>
                                {
                                    numeric
                                }
                                _ => key,
                            })
                            .collect();
                        (keys, 2)
                    }
                };
                apparent_keys.insert(canonical.clone(), keys);
            }
            let (keys, units) = apparent_keys.get(&canonical)?;
            if keys.contains(key) || pair_units.is_some_and(|previous| previous != *units) {
                return None;
            }
            pair_units = Some(*units);
        }
        let pair_units = pair_units?;
        if !self.charge_relation_work((sources.len() + targets.len()) as u64) {
            return Some(RelationResult::Unknown);
        }
        let mut index: FxHashMap<_, Vec<usize>> = FxHashMap::default();
        for (position, key) in target_keys.iter().enumerate() {
            index.entry(key).or_default().push(position);
        }
        for (source_position, (&source, key)) in sources.iter().zip(&source_keys).enumerate() {
            if !self.charge_relation_work(1) {
                return Some(RelationResult::Unknown);
            }
            let mut already_rejected = None;
            if positional {
                let position = source_position % targets.len();
                match self.relate_member(
                    source,
                    targets[position],
                    bindings,
                    InferPosition::Covariant,
                ) {
                    RelationResult::Assignable { .. } => continue,
                    RelationResult::NotAssignable if target_keys[position] != *key => {
                        already_rejected = Some(position)
                    }
                    _ => {}
                }
            }
            let mut next = 0;
            let mut held = false;
            let mut unknown = false;
            for &position in index.get(key).into_iter().flatten() {
                if let Some(result) =
                    self.reject_missing_property_range(next, position, already_rejected, pair_units)
                {
                    return Some(result);
                }
                if !self.charge_relation_work(1) {
                    return Some(RelationResult::Unknown);
                }
                match self.relate_union_arm_after_excess_prepass(
                    source,
                    targets[position],
                    bindings,
                    InferPosition::Covariant,
                ) {
                    RelationResult::Assignable { .. } => {
                        held = true;
                        break;
                    }
                    RelationResult::Unknown => unknown = true,
                    RelationResult::NotAssignable => {}
                }
                next = position + 1;
            }
            if !held {
                if let Some(result) = self.reject_missing_property_range(
                    next,
                    targets.len(),
                    already_rejected,
                    pair_units,
                ) {
                    return Some(result);
                }
                return Some(if unknown {
                    RelationResult::Unknown
                } else {
                    RelationResult::NotAssignable
                });
            }
        }
        Some(assignable(bindings))
    }

    /// Account for an authored run of missing-property alternatives. A pair
    /// already tried positionally only pays the alternative visit; all others
    /// retain their logical query-entry, comparison and construction charges.
    fn reject_missing_property_range(
        &self,
        start: usize,
        end: usize,
        positional: Option<usize>,
        pair_units: usize,
    ) -> Option<RelationResult> {
        if let Some(position) = positional.filter(|position| (start..end).contains(position)) {
            if let Some(result) = self.reject_missing_property_pairs(position - start, pair_units) {
                return Some(result);
            }
            if !self.charge_relation_work(1) {
                return Some(RelationResult::Unknown);
            }
            return self.reject_missing_property_pairs(end - position - 1, pair_units);
        }
        self.reject_missing_property_pairs(end - start, pair_units)
    }

    /// Batch a proven negative without allocating per-pair query state. Stop
    /// at the first operational or checker boundary, with its original typed
    /// refusal. The parent's receipt owns the batched comparison footprint.
    fn reject_missing_property_pairs(
        &self,
        count: usize,
        pair_units: usize,
    ) -> Option<RelationResult> {
        if count == 0 {
            return None;
        }
        let chain = self
            .current_relation_chain()
            .expect("a union comparison belongs to an open relation chain");
        if chain.overflowed {
            self.overflow_relation_chain(&chain);
            return Some(RelationResult::NotAssignable);
        }
        // Each pair would open past the depth, where the checker answers
        // `Maybe` before looking for the missing property.
        if chain.depth >= CHECKER_RELATION_DEPTH_LIMIT {
            return Some(self.relation_depth_maybe());
        }
        let comparison_room = self
            .dispatch_txn
            .borrow()
            .relation
            .chain_comparisons
            .iter()
            .find(|(base, _)| *base == chain.base)
            .map(|(_, comparisons)| comparisons.remaining())
            .expect("the open relation chain owns a comparison ledger");
        let work_room = match self.connected_demand.work_available() {
            Ok(room) => room,
            Err(_) => {
                self.note_relation_budget_exceeded(u64::from(self.connected_trip_limit()));
                return Some(RelationResult::Unknown);
            }
        };
        let pair_bytes = super::connected_demand::RELATION_PAIR_BYTES;
        let admitted = count
            .min(comparison_room as usize)
            .min(work_room / pair_units)
            .min(self.connected_demand.construction_bytes_available() / pair_bytes);
        if !self.charge_relation_work((pair_units * admitted) as u64) {
            return Some(RelationResult::Unknown);
        }
        {
            let mut txn = self.dispatch_txn.borrow_mut();
            if let Some((_, comparisons)) = txn
                .relation
                .chain_comparisons
                .iter_mut()
                .find(|(base, _)| *base == chain.base)
            {
                comparisons.record_replayed(admitted as u32);
            }
            if let Some(top) = txn
                .reentry()
                .depth()
                .checked_sub(1)
                .and_then(|top| txn.reentry_mut().frame_mut_for_update(top))
                .and_then(super::dispatch_txn::ObligationFrame::relation_mut)
            {
                top.chain.recursion.reached = top.chain.recursion.reached.max(chain.depth + 1);
                top.chain.recursion.frames =
                    top.chain.recursion.frames.saturating_add(admitted as u32);
            }
        }
        self.connected_demand.accrue_comparisons(admitted as u32);
        if self
            .connected_demand
            .reserve_bytes(admitted * pair_bytes)
            .is_err()
        {
            self.note_relation_budget_exceeded(u64::from(self.connected_trip_limit()));
            return Some(RelationResult::Unknown);
        }
        if admitted == count {
            return None;
        }
        // The next alternative enters before comparison admission; its
        // apparent Object read enters only after that pair is admitted.
        if !self.charge_relation_work(1) {
            return Some(RelationResult::Unknown);
        }
        if admitted == comparison_room as usize {
            return Some(self.refuse_relation_comparisons(&chain));
        }
        self.connected_demand.accrue_comparison();
        if let Some((_, comparisons)) = self
            .dispatch_txn
            .borrow_mut()
            .relation
            .chain_comparisons
            .iter_mut()
            .find(|(base, _)| *base == chain.base)
        {
            comparisons.record_replayed(1);
        }
        if self.connected_demand.reserve_bytes(pair_bytes).is_err() {
            self.note_relation_budget_exceeded(u64::from(self.connected_trip_limit()));
            return Some(RelationResult::Unknown);
        }
        if pair_units == 2 && !self.charge_relation_work(1) {
            return Some(RelationResult::Unknown);
        }
        unreachable!("a partial batch must stop at its work, bytes or comparison boundary")
    }

    /// A source against a union target: some member takes it whole, or an
    /// object source splits on its discriminants
    /// (`typeRelatedToDiscriminatedType`).
    #[inline(never)]
    fn relate_to_union_target(
        &self,
        source: SemanticNodeId,
        members: &[SemanticNodeId],
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        let alternatives: Vec<_> = members.iter().map(|member| (source, *member)).collect();
        match self.relate_union_target_alternatives(
            &alternatives,
            bindings,
            InferPosition::Covariant,
        ) {
            RelationResult::NotAssignable => self
                .relate_discriminated_object_source(source, members, bindings)
                .unwrap_or(RelationResult::NotAssignable),
            result => result,
        }
    }

    /// A naked variable in an intersection is inferred only when it is the
    /// sole naked variable, at the checker's lower NakedTypeVariable priority.
    /// Direct candidates elsewhere (for example a callable return) win over it.
    fn relate_intersection_target(
        &self,
        source: SemanticNodeId,
        members: &[SemanticNodeId],
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        let naked: Vec<_> = {
            let txn = self.dispatch_txn.borrow();
            members
                .iter()
                .copied()
                .filter(|member| {
                    txn.active_session()
                        .is_some_and(|session| session.infers(*member))
                })
                .collect()
        };
        let mut result = assignable(bindings);
        for member in members {
            if !self.charge_relation_work(1) {
                return RelationResult::Unknown;
            }
            let step = if naked.contains(member) {
                if naked.len() == 1 {
                    self.matched_union_inference(source, *member, bindings)
                } else {
                    assignable(bindings)
                }
            } else {
                self.relate_intersection_target_arm(source, *member, bindings)
            };
            result = result_and(result, step);
        }
        result
    }

    /// Exact value membership for a literal-only union. The index neither
    /// reorders members nor unwraps carriers: mixed/deferred/enum members and
    /// inference retain the ordinary authority. Reuse deposits every file
    /// root inspected by a negative proof and consumes the shared cost receipt.
    fn relate_literal_to_union(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &[InferBinding],
    ) -> Option<RelationResult> {
        self.literal_members_in_union(&[source], target, bindings, IndexPreparation::InRelation)
            .map(|verdict| verdict.unwrap_or_else(|undecided| undecided))
    }

    /// Whether this operation's membership index of `node` proves every arm
    /// a literal, without reading the arms again. It only spares rereading
    /// arms whose answer it already holds: a read it shortcuts gives the
    /// same value and charges nothing either way.
    pub(super) fn literal_union_index_proves_literal_only(&self, node: SemanticNodeId) -> bool {
        self.literal_union_indexes
            .borrow()
            .get(&node)
            .is_some_and(|index| index.values.is_some())
    }

    /// Each literal of a literal-only union source related to a union
    /// target through the target's membership index, in member order
    /// (`eachTypeRelatedToSomeType` over `containsType`): the first member
    /// the target lacks decides the source unrelated, and no later member is
    /// read. It answers exactly as relating each member through
    /// [`Self::relate_literal_to_union`] does, and deposits the same roots
    /// in the same first-inspection order, without a work item per member.
    /// `None` for any other source, a target that is not literal-only, an
    /// open inference session, and a preparation the connected demand
    /// refuses: the members then relate one by one, and each reports the
    /// refusal.
    fn relate_literal_union_to_union(
        &self,
        members: &[SemanticNodeId],
        target: SemanticNodeId,
        bindings: &[InferBinding],
    ) -> Option<RelationResult> {
        self.literal_members_in_union(members, target, bindings, IndexPreparation::InRelation)?
            .ok()
    }

    /// The one membership test behind every literal-against-literal-union
    /// path: each of `members`, in order, looked up in `target`'s index
    /// until the first the target lacks. It deposits the index's roots and,
    /// in first-inspection order, the roots of the first member, the target
    /// and every later member it read. `None` when a member is not a
    /// literal, the target is not a literal-only union, or an inference
    /// session is open; `Some(Err(undecided))` when the connected demand
    /// refused the index's preparation.
    fn literal_members_in_union(
        &self,
        members: &[SemanticNodeId],
        target: SemanticNodeId,
        bindings: &[InferBinding],
        preparation: IndexPreparation,
    ) -> Option<Result<RelationResult, RelationResult>> {
        use super::canonical_algebra::LiteralValueIdentity;

        if self.relation_session_active() {
            return None;
        }
        let graph = self.graph();
        let literal = |member: &SemanticNodeId| {
            matches!(
                graph.node_data(*member).as_deref(),
                Some(SemanticNodeData::Literal(_))
            )
        };
        if !members.iter().all(literal) {
            return None;
        }
        let (&first, rest) = members.split_first()?;
        let index = match self.literal_union_index(target, preparation)? {
            Ok(index) => index,
            Err(undecided) => return Some(Err(undecided)),
        };
        let values = index.values.as_ref()?;
        let missing = members.iter().position(|member| {
            graph
                .node_data(*member)
                .is_none_or(|data| !values.contains(&LiteralValueIdentity::new(data)))
        });
        let inspected = missing.map_or(members.len(), |missing| missing + 1);
        self.deposit_operand_self_roots(&index.roots);
        self.deposit_operand_self_roots(
            &self.observed_self_roots_from_nodes(
                [first, target]
                    .into_iter()
                    .chain(rest.iter().copied().take(inspected - 1)),
            ),
        );
        Some(Ok(match missing {
            None => assignable(bindings),
            Some(_) => RelationResult::NotAssignable,
        }))
    }

    /// The operation's membership index of the union `target`, prepared on
    /// first use; `Err` carries the undecided result of a preparation the
    /// connected demand refused. `None` when `target` is not a union or
    /// the preparation's receipt could not be finished. A preparation ahead
    /// of any relation frame records no budget edge (the frame on top, if
    /// any, never asked for it) and starts only when the demand can pay for
    /// every arm, so the relation it falls back to is not charged twice.
    fn literal_union_index(
        &self,
        target: SemanticNodeId,
        preparation: IndexPreparation,
    ) -> Option<Result<Arc<LiteralUnionIndex>, RelationResult>> {
        use super::canonical_algebra::LiteralValueIdentity;
        use super::cost_receipt::{CostIdentity, DemandCostReceipt, LogicalUsage, Nesting};

        let graph = self.graph();
        let target_data = graph.node_data(target)?;
        let SemanticNodeData::Union(members) = target_data.as_ref() else {
            return None;
        };
        let cached = self.literal_union_indexes.borrow().get(&target).cloned();
        let index = match cached.filter(|index| {
            self.admits_served(&crate::semantic_query::ReadReceipt::Priced(Arc::clone(
                &index.receipt,
            )))
        }) {
            Some(index) => index,
            None => {
                let identity = CostIdentity::of_key(LiteralUnionIndexKey(target))
                    .with_roots(graph.root_nodes([target]).expect("relation target is live"));
                // A warm sibling can replay preparation after its operation
                // released the index. Rebuild without paying it twice, but
                // preserve its full cold price for future independent demands.
                let already_paid = self.connected_demand.is_paid(&identity);
                if preparation == IndexPreparation::AheadOfRelation
                    && !already_paid
                    && self
                        .connected_demand
                        .work_available()
                        .map_or(true, |available| available < members.len())
                {
                    return Some(Err(RelationResult::Unknown));
                }
                let refused = || {
                    if preparation == IndexPreparation::InRelation {
                        self.note_relation_budget_exceeded(u64::from(self.connected_trip_limit()));
                    }
                    Some(Err(RelationResult::Unknown))
                };
                let recording =
                    (!already_paid).then(|| self.connected_demand.record_cost(identity.clone()));
                let mut usage = LogicalUsage::default();
                let entry_bytes = 2 * std::mem::size_of::<LiteralValueIdentity>();
                let mut values = Some(FxHashSet::default());
                for member in members.iter() {
                    #[cfg(any(test, feature = "test-support"))]
                    RELATION_UNION_ARM_VISITS.with(|count| count.set(count.get() + 1));
                    if self
                        .connected_demand
                        .charge_units(usize::from(!already_paid))
                        .is_err()
                    {
                        return refused();
                    }
                    usage.work += 1;
                    let Some(data) = graph.node_data(*member) else {
                        values = None;
                        break;
                    };
                    if !matches!(data.as_ref(), SemanticNodeData::Literal(_)) {
                        values = None;
                        break;
                    }
                    // The keys share immutable payloads, including text.
                    // Reserve logical hash-table backing before inserting.
                    if self
                        .connected_demand
                        .reserve_bytes(if already_paid { 0 } else { entry_bytes })
                        .is_err()
                    {
                        return refused();
                    }
                    usage.bytes += entry_bytes as u64;
                    values
                        .as_mut()
                        .expect("literal prefix")
                        .insert(LiteralValueIdentity::new(data));
                }
                let roots = if values.is_some() {
                    self.observed_self_roots_from_nodes(members.iter().copied())
                } else {
                    Vec::new()
                };
                let receipt = match recording {
                    Some(recording) => {
                        let request = crate::request_context::current_request_budget();
                        recording.finish(true, request.as_deref())?
                    }
                    None => DemandCostReceipt::new(identity, usage, Vec::new()),
                };
                self.connected_demand
                    .record_prerequisite(&receipt, Nesting::Entered);
                let index = Arc::new(LiteralUnionIndex {
                    values,
                    roots,
                    receipt,
                });
                self.literal_union_indexes
                    .borrow_mut()
                    .insert(target, Arc::clone(&index));
                index
            }
        };
        Some(Ok(index))
    }

    /// An intersection source: a member that relates alone, else the one
    /// object the members compose, as the checker relates an intersection
    /// source structurally after its members — against an object target or
    /// a declaration carrier naming one. An intersection infers an index
    /// signature only when every member does, and no member alone stands in
    /// for it then.
    #[inline(never)]
    fn relate_intersection_source(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        members: &[SemanticNodeId],
        object_target: bool,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        if self.implicit_index_rejects(source, target) {
            return RelationResult::NotAssignable;
        }
        let alternatives: Vec<_> = members.iter().map(|member| (*member, target)).collect();
        let result = if self.infers_from_last_source_signature(target) {
            self.relate_overloads_inferring_from_last(
                &alternatives,
                bindings,
                InferPosition::Covariant,
            )
        } else {
            self.relate_pair_alternatives(&alternatives, bindings, InferPosition::Covariant)
        };
        match result {
            RelationResult::NotAssignable if object_target || self.carrier_names_object(target) => {
                self.relate_composed_intersection(source, target, bindings)
            }
            other => other,
        }
    }

    /// `object` against an object type: its apparent type, the empty object
    /// type, which infers no index signature.
    #[inline(never)]
    fn nonprimitive_source_step(&self, source: SemanticNodeId, target: SemanticNodeId) -> PairStep {
        if self.implicit_index_rejects(source, target) {
            PairStep::Decided(RelationResult::NotAssignable)
        } else {
            PairStep::Relate(self.empty_object(), target)
        }
    }

    /// A primitive, a literal, an array or a tuple against an object type
    /// relates through its apparent type (`structuredTypeRelatedTo` over
    /// `getApparentType`): the library's wrapper interface (`String`,
    /// `Number`, `Boolean`, `Array<T>`, …), read through the one global
    /// lookup, with a tuple's own members — its literal `length` and its
    /// positions — standing over the `Array` wrapper whatever the library
    /// declares. `None` for a source with no apparent wrapper.
    #[inline(never)]
    fn apparent_source_step(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<PairStep> {
        let (name, args) = self.apparent_wrapper_of(source)?;
        let Some(canonical) = self.relation_wrapper_canonical(target) else {
            return Some(PairStep::Decided(RelationResult::Unknown));
        };
        let wrapper = match self.global_wrapper_surface(name, &args, canonical.as_ref()) {
            super::apparent_type::GlobalWrapper::Surface(surface) if surface != source => {
                Some(surface)
            }
            super::apparent_type::GlobalWrapper::Absent => None,
            super::apparent_type::GlobalWrapper::Surface(_)
            | super::apparent_type::GlobalWrapper::Unsettled => {
                return Some(PairStep::Decided(RelationResult::Unknown));
            }
        };
        let tuple = match self.graph().node_data(source).as_deref() {
            Some(SemanticNodeData::Tuple { elements, readonly }) => {
                Some(self.tuple_apparent_surface(wrapper, elements, *readonly))
            }
            _ => None,
        };
        Some(match tuple.or(wrapper) {
            Some(apparent) => PairStep::Relate(apparent, target),
            None => PairStep::Decided(RelationResult::NotAssignable),
        })
    }

    /// The checker's weak-type check (`isWeakType` with
    /// `hasCommonProperties`): a target with at least one property, every
    /// property optional and no call, construct or index signature — an
    /// intersection when every arm is one — rejects a source that has a
    /// property or a signature and shares no property with it. A primitive,
    /// an array or a tuple offers its apparent type's properties, an
    /// intersection source every member's, and the global `Object`
    /// interface is never checked. `false` whenever the check passes, does
    /// not apply or cannot be read.
    fn weak_target_rejects(&self, source: SemanticNodeId, target: SemanticNodeId) -> bool {
        let Some(targets) = self.weak_target_surfaces(target) else {
            return false;
        };
        // Constituent relations retain declaration identity for variance, but
        // this whole-target guard reads the properties of its surface.
        let source = if self
            .graph()
            .node_data(source)
            .as_deref()
            .is_some_and(is_declaration_reference)
        {
            let IdentityCarrierUnwrap::Concrete(source) =
                self.unwrap_identity_carrier_for_relation(source)
            else {
                return false;
            };
            source
        } else {
            source
        };
        self.weak_surfaces_reject(source, target, &targets)
    }

    /// The weak-type check of `source` against the weak surfaces `targets`
    /// of `target` ([`Self::weak_target_rejects`]).
    fn weak_surfaces_reject(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        targets: &[SurfaceView],
    ) -> bool {
        let Some((keys, has_signatures)) = self.weak_check_source_members(source, target, true)
        else {
            return false;
        };
        if keys.is_empty() && !has_signatures {
            return false;
        }
        let shares_property = keys.iter().any(|key| {
            targets.iter().any(|surface| {
                matches!(
                    surface.project_known_key(key),
                    crate::semantic_query::SurfaceKeyProjection::Exact(_)
                )
            })
        });
        !shares_property && !self.is_global_object_surface(source, target)
    }

    /// The surfaces of a weak target: the object itself, or every arm of an
    /// intersection whose arms are all weak objects. `None` otherwise.
    fn weak_target_surfaces(&self, target: SemanticNodeId) -> Option<Vec<SurfaceView>> {
        let graph = self.graph();
        let is_weak = surface_is_weak;
        match graph.node_data(target).as_deref()? {
            SemanticNodeData::Object(surface) => is_weak(surface).then(|| vec![surface.clone()]),
            SemanticNodeData::Intersection(members) => {
                let members = members.members_arc();
                let mut surfaces = Vec::with_capacity(members.len());
                for member in members.iter() {
                    let IdentityCarrierUnwrap::Concrete(resolved) =
                        self.unwrap_identity_carrier_for_relation(*member)
                    else {
                        return None;
                    };
                    let resolved = self.follow_relation_aliases(resolved);
                    match graph.node_data(resolved).as_deref() {
                        Some(SemanticNodeData::Object(surface)) if is_weak(surface) => {
                            surfaces.push(surface.clone());
                        }
                        _ => return None,
                    }
                }
                Some(surfaces)
            }
            _ => None,
        }
    }

    /// The property names a source offers the weak-type check, and whether
    /// it has a call or construct signature (`getPropertiesOfType`,
    /// `typeHasCallOrConstructSignatures`). `None` when they cannot be read.
    /// An intersection source reads its members one level deep: a canonical
    /// intersection's members are never intersections themselves.
    fn weak_check_source_members(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        split_intersection: bool,
    ) -> Option<(Vec<crate::semantic_query::PropertyKey>, bool)> {
        let graph = self.graph();
        let surface_members = |surface: &SurfaceView| {
            let keys = surface
                .positive_members()
                .iter()
                .map(|member| member.key.cloned_known())
                .collect::<Option<Vec<_>>>()?;
            let has_signatures =
                !surface.call_signatures.is_empty() || !surface.construct_signatures.is_empty();
            Some((keys, has_signatures))
        };
        let data = graph.node_data(source)?;
        match &*data {
            SemanticNodeData::Object(surface) => surface_members(surface),
            SemanticNodeData::Signature { .. } => Some((Vec::new(), true)),
            SemanticNodeData::Intersection(members) if split_intersection => {
                let mut keys = Vec::new();
                let mut has_signatures = false;
                for member in members.members_arc().iter() {
                    let IdentityCarrierUnwrap::Concrete(resolved) =
                        self.unwrap_identity_carrier_for_relation(*member)
                    else {
                        return None;
                    };
                    let resolved = self.follow_relation_aliases(resolved);
                    let (member_keys, member_signatures) =
                        self.weak_check_source_members(resolved, target, false)?;
                    keys.extend(member_keys);
                    has_signatures |= member_signatures;
                }
                Some((keys, has_signatures))
            }
            _ => {
                let Some((name, args)) = self.apparent_wrapper_of(source) else {
                    // `null`, `undefined`, `void` and `object` have no
                    // properties.
                    return matches!(&*data, SemanticNodeData::Primitive(_))
                        .then(|| (Vec::new(), false));
                };
                let canonical = self.relation_wrapper_canonical(target)?;
                let wrapper = match self.global_wrapper_surface(name, &args, canonical.as_ref()) {
                    super::apparent_type::GlobalWrapper::Surface(surface) => Some(surface),
                    super::apparent_type::GlobalWrapper::Absent => None,
                    super::apparent_type::GlobalWrapper::Unsettled => return None,
                };
                let apparent = match &*data {
                    SemanticNodeData::Tuple { elements, readonly } => {
                        Some(self.tuple_apparent_surface(wrapper, elements, *readonly))
                    }
                    _ => wrapper,
                };
                let Some(apparent) = apparent else {
                    return Some((Vec::new(), false));
                };
                match graph.node_data(apparent).as_deref() {
                    Some(SemanticNodeData::Object(surface)) => surface_members(surface),
                    _ => None,
                }
            }
        }
    }

    /// Whether `source` is the global `Object` interface, which the
    /// weak-type check never applies to.
    fn is_global_object_surface(&self, source: SemanticNodeId, target: SemanticNodeId) -> bool {
        self.relation_wrapper_canonical(target)
            .is_some_and(|canonical| {
                matches!(
                    self.global_wrapper_surface("Object", &[], canonical.as_ref()),
                    super::apparent_type::GlobalWrapper::Surface(surface) if surface == source
                )
            })
    }

    /// Whether a source that declares no index signature applicable to one
    /// of `target`'s is refused it outright, as the checker's
    /// `typeRelatedToIndexInfo` refuses it when the source is not an
    /// object type with an inferable index
    /// ([`Self::infers_index_signature`]); only such a source relates its
    /// properties to the index signature instead. A string index signature
    /// of type `any` takes every source.
    fn implicit_index_rejects(&self, source: SemanticNodeId, target: SemanticNodeId) -> bool {
        let graph = self.graph();
        if !matches!(
            graph.node_data(source).as_deref(),
            Some(
                SemanticNodeData::DeclRef { .. }
                    | SemanticNodeData::InstantiationRef { .. }
                    | SemanticNodeData::Intersection(_)
                    | SemanticNodeData::MergedDecl { .. }
                    | SemanticNodeData::ClassExpressionInstance { .. }
                    | SemanticNodeData::Primitive(PrimitiveKind::Object)
                    | SemanticNodeData::Object(_)
            )
        ) {
            return false;
        }
        let IdentityCarrierUnwrap::Concrete(target) =
            self.unwrap_identity_carrier_for_relation(target)
        else {
            return false;
        };
        let target = self.follow_relation_aliases(target);
        let target_indexes = match graph.node_data(target).as_deref() {
            Some(SemanticNodeData::Object(surface)) if !surface.index_signatures.is_empty() => {
                surface.index_signatures.clone()
            }
            _ => return false,
        };
        let required: Vec<SemanticNodeId> = target_indexes
            .iter()
            .filter(|index| {
                !matches!(
                    (
                        graph.node_data(index.key_type).as_deref(),
                        graph.node_data(index.value_type).as_deref(),
                    ),
                    (
                        Some(SemanticNodeData::Primitive(PrimitiveKind::String)),
                        Some(SemanticNodeData::Primitive(PrimitiveKind::Any))
                    )
                )
            })
            .map(|index| index.key_type)
            .collect();
        if required.is_empty() {
            return false;
        }
        if self.infers_index_signature(source, &mut FxHashSet::default()) {
            return false;
        }
        let Some(declared) = self.declared_index_keys(source, &mut FxHashSet::default()) else {
            return false;
        };
        required.iter().any(|target_key| {
            !declared
                .iter()
                .any(|source_key| index_key_applies(graph.store(), *source_key, *target_key))
        })
    }

    /// The checker's `isObjectTypeWithInferableIndex`: an object type from a
    /// type literal, an object literal or a mapped type relates to an index
    /// signature through its properties; a declared interface or class
    /// instance, `object`, a type with a call or construct signature, and an
    /// intersection holding any of them do not. An alias reads as the type it
    /// names, and an interface that declares no member of its own and extends
    /// one type reads as that type (measured: `interface Q extends { x:
    /// number } {}` takes `{ [k: string]: number }`, with a member of its own
    /// or a second base it does not). `true` whenever undecided.
    fn infers_index_signature(
        &self,
        node: SemanticNodeId,
        seen: &mut FxHashSet<SemanticNodeId>,
    ) -> bool {
        use verter_session_query::declarations::TypeDeclKind;
        if !seen.insert(node) {
            return true;
        }
        let graph = self.graph();
        let Some(data) = graph.node_data(node) else {
            return true;
        };
        match &*data {
            SemanticNodeData::Alias(inner) => self.infers_index_signature(*inner, seen),
            SemanticNodeData::Primitive(PrimitiveKind::Object)
            | SemanticNodeData::MergedDecl { .. }
            | SemanticNodeData::ClassExpressionInstance { .. }
            | SemanticNodeData::Signature { .. } => false,
            SemanticNodeData::Object(surface) => {
                surface.call_signatures.is_empty() && surface.construct_signatures.is_empty()
            }
            SemanticNodeData::Intersection(members) => members
                .members_arc()
                .iter()
                .all(|member| self.infers_index_signature(*member, seen)),
            SemanticNodeData::DeclRef { identity }
            | SemanticNodeData::InstantiationRef { base: identity, .. } => {
                let kind = self.prepared_decl_kind(identity);
                drop(data);
                let IdentityCarrierUnwrap::Concrete(body) =
                    self.unwrap_identity_carrier_one_step(node)
                else {
                    return true;
                };
                match kind {
                    Some(TypeDeclKind::Alias) => self.infers_index_signature(body, seen),
                    Some(TypeDeclKind::Interface) => match self.sole_extended_type(body) {
                        Some(base) => self.infers_index_signature(base, seen),
                        None => false,
                    },
                    Some(TypeDeclKind::Class) => false,
                    None => true,
                }
            }
            _ => true,
        }
    }

    /// The one type an interface body extends when it declares no member of
    /// its own: the body is that type's carrier, or an intersection of it
    /// and empty objects.
    fn sole_extended_type(&self, body: SemanticNodeId) -> Option<SemanticNodeId> {
        let graph = self.graph();
        let is_carrier = |node: SemanticNodeId| {
            matches!(
                graph.node_data(node).as_deref(),
                Some(SemanticNodeData::DeclRef { .. } | SemanticNodeData::InstantiationRef { .. })
            )
        };
        if is_carrier(body) {
            return Some(body);
        }
        let members = match graph.node_data(body).as_deref() {
            Some(SemanticNodeData::Intersection(members)) => members.members_arc(),
            _ => return None,
        };
        let mut base = None;
        for member in members.iter() {
            let empty = matches!(
                graph.node_data(*member).as_deref(),
                Some(SemanticNodeData::Object(surface)) if surface.closed().is_empty()
            );
            if empty {
                continue;
            }
            if base.is_some() || !is_carrier(*member) {
                return None;
            }
            base = Some(*member);
        }
        base
    }

    /// The key types of the index signatures `source` declares, its
    /// intersection's members', heritage's and merged declarations'
    /// included. `None` when they cannot be read.
    fn declared_index_keys(
        &self,
        source: SemanticNodeId,
        seen: &mut FxHashSet<SemanticNodeId>,
    ) -> Option<Vec<SemanticNodeId>> {
        if !seen.insert(source) {
            return Some(Vec::new());
        }
        let IdentityCarrierUnwrap::Concrete(resolved) =
            self.unwrap_identity_carrier_for_relation(source)
        else {
            return None;
        };
        let resolved = self.follow_relation_aliases(resolved);
        let graph = self.graph();
        match graph.node_data(resolved).as_deref()? {
            SemanticNodeData::Object(surface) => {
                if surface.has_known_index_signature() && surface.index_signatures.is_empty() {
                    return None;
                }
                Some(
                    surface
                        .index_signatures
                        .iter()
                        .map(|index| index.key_type)
                        .collect(),
                )
            }
            SemanticNodeData::Intersection(members) => {
                let mut keys = Vec::new();
                for member in members.members_arc().iter() {
                    keys.extend(self.declared_index_keys(*member, seen)?);
                }
                Some(keys)
            }
            SemanticNodeData::Primitive(PrimitiveKind::Object) => Some(Vec::new()),
            _ => None,
        }
    }

    /// The file whose library an apparent type is read from while relating
    /// to `target`: the demand's, else the one the target was declared in.
    fn relation_wrapper_canonical(
        &self,
        target: SemanticNodeId,
    ) -> Option<verter_type_expr::OwnedStr> {
        self.wrapper_demand_canonical().or_else(|| {
            self.graph()
                .node_scope(target)
                .and_then(|scope| scope.canonical_file())
        })
    }

    /// The declaration a relation reads the reference `node` — whose
    /// declaration identity is `identity` — as: a runtime nominal's builtin
    /// carrier (`Promise<2>`, `Map<1, 2>`) is the project's global interface
    /// of that name ([`Self::runtime_nominal_declaration`]), so two
    /// applications of it relate by their arguments under its variances and
    /// either expands to its members, as the checker's `Promise<2>` does.
    /// Every other identity, and a runtime nominal the project declares no
    /// interface for, is itself.
    pub(super) fn relation_declaration_identity(
        &self,
        identity: DeclIdentity,
        node: SemanticNodeId,
    ) -> DeclIdentity {
        self.runtime_nominal_declaration(node, &identity)
            .unwrap_or(identity)
    }

    /// Expand a single relate pair into direct result(s) or sub-work
    /// items. Pushes exactly one net result onto `results` by the time all
    /// sub-work drains.
    /// Relate a string literal against a template-literal pattern by the
    /// pattern's quasi skeleton, deciding ONLY what the skeleton proves;
    /// every undecidable shape returns `None` and stays deferred.
    ///
    /// The skeleton match treats every placeholder as an arbitrary
    /// string — an OVER-approximation of the template's denoted set, so
    /// a failed match is a proof of NON-membership while a successful
    /// match alone proves nothing. Verdicts:
    ///
    /// - literal → template: no skeleton match ⇒ `NotAssignable`
    ///   (over-approximated set excludes the literal). A match with
    ///   every placeholder typed `string` ⇒ `Assignable` (each gap
    ///   slice is a string). Any other match ⇒ `None` (a `number`
    ///   placeholder constrains its slice beyond the skeleton).
    /// - template → literal: only when every placeholder provably
    ///   denotes a NONEMPTY string set (a scalar primitive or a
    ///   literal — `never` denotes the empty template, which IS
    ///   assignable to anything): no skeleton match ⇒ `NotAssignable`
    ///   (two disjoint nonempty sets); a match ⇒ `None` (subset of a
    ///   singleton needs the template to BE that singleton).
    /// - template → template: the same quasis over structurally identical
    ///   placeholders are ONE type (the checker interns a template by its
    ///   texts and types) ⇒ `Assignable`; any other pair ⇒ `None`.
    fn relate_string_literal_and_template(
        &self,
        source_data: &SemanticNodeData,
        target_data: &SemanticNodeData,
        bindings: &[InferBinding],
    ) -> Option<RelationResult> {
        fn skeleton_comparable(quasis: &[OwnedStr], expressions: &[SemanticNodeId]) -> bool {
            quasis.len() == expressions.len() + 1
        }
        /// Whether `text` is producible from the quasi skeleton with
        /// every placeholder read as an arbitrary (possibly empty)
        /// string. Leftmost placement of each middle quasi is complete:
        /// both candidate remainders are suffixes of the same text, so
        /// the final `ends_with` verdict is placement-independent.
        fn skeleton_matches(text: &str, quasis: &[OwnedStr]) -> bool {
            let first = quasis.first().map(|q| q.as_ref()).unwrap_or("");
            let last = quasis.last().map(|q| q.as_ref()).unwrap_or("");
            if quasis.len() == 1 {
                return text == first;
            }
            let Some(mut rest) = text.strip_prefix(first) else {
                return false;
            };
            for quasi in &quasis[1..quasis.len() - 1] {
                match rest.find(quasi.as_ref()) {
                    Some(pos) => rest = &rest[pos + quasi.len()..],
                    None => return false,
                }
            }
            rest.ends_with(last)
        }
        let placeholder_is_any_string = |id: SemanticNodeId| {
            matches!(
                self.graph().node_data(id).as_deref(),
                Some(SemanticNodeData::Primitive(PrimitiveKind::String))
            )
        };
        let placeholder_denotes_nonempty = |id: SemanticNodeId| {
            matches!(
                self.graph().node_data(id).as_deref(),
                Some(SemanticNodeData::Primitive(
                    PrimitiveKind::String
                        | PrimitiveKind::Number
                        | PrimitiveKind::BigInt
                        | PrimitiveKind::Boolean
                        | PrimitiveKind::Null
                        | PrimitiveKind::Undefined
                )) | Some(SemanticNodeData::Literal(_))
            )
        };
        match (source_data, target_data) {
            (
                SemanticNodeData::Literal(LiteralValue::String(text)),
                SemanticNodeData::TemplateLiteral {
                    quasis,
                    expressions,
                },
            ) if skeleton_comparable(quasis, expressions) => {
                if !skeleton_matches(text, quasis) {
                    return Some(RelationResult::NotAssignable);
                }
                if expressions.iter().copied().all(placeholder_is_any_string) {
                    return Some(assignable(bindings));
                }
                None
            }
            (
                SemanticNodeData::TemplateLiteral {
                    quasis,
                    expressions,
                },
                SemanticNodeData::Literal(LiteralValue::String(text)),
            ) if skeleton_comparable(quasis, expressions) => {
                if expressions.is_empty() {
                    return Some(if skeleton_matches(text, quasis) {
                        assignable(bindings)
                    } else {
                        RelationResult::NotAssignable
                    });
                }
                if !expressions
                    .iter()
                    .copied()
                    .all(placeholder_denotes_nonempty)
                {
                    return None;
                }
                if !skeleton_matches(text, quasis) {
                    return Some(RelationResult::NotAssignable);
                }
                None
            }
            (
                SemanticNodeData::TemplateLiteral {
                    quasis: source_quasis,
                    expressions: source_expressions,
                },
                SemanticNodeData::TemplateLiteral {
                    quasis: target_quasis,
                    expressions: target_expressions,
                },
            ) if source_quasis == target_quasis
                && source_expressions.len() == target_expressions.len() =>
            {
                let mut evidence = super::canonical_algebra::CanonicalEvidence::default();
                let mut budget = super::canonical_algebra::COMPARE_WORK_BUDGET;
                let identical = source_expressions
                    .iter()
                    .zip(target_expressions.iter())
                    .all(|(source, target)| {
                        matches!(
                            super::canonical_algebra::compare_structural(
                                self.graph().store(),
                                *source,
                                *target,
                                &mut evidence,
                                &mut budget,
                            ),
                            super::canonical_algebra::StructuralIdentity::Equal
                        )
                    });
                identical.then(|| assignable(bindings))
            }
            _ => None,
        }
    }

    fn expand_pair(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        intersection_target_arm: bool,
        bindings: &mut Vec<InferBinding>,
        work: &mut Vec<RelateWork>,
        results: &mut Vec<RelationResult>,
    ) {
        RelationCx::new(self).expand_pair(
            source,
            target,
            intersection_target_arm,
            bindings,
            work,
            results,
        )
    }

    // ──────────────────────────────────────────────────────────────────
    // Identity-carrier unwrap + the Object-vs-Record arm (unchanged
    // shapes; recursion re-enters the authority)
    // ──────────────────────────────────────────────────────────────────

    construction_ordinal_seam! {
        /// Instantiate a decl identity carrier into its concrete shape for
        /// relation dispatch through `execute(Instantiate{…})` — the shared
        /// dispatch, never a private instantiation path.
        /// `node` through its transparent aliases, merged declarations and
        /// declaration carriers, one step at a time
        /// ([`Self::unwrap_identity_carrier_one_step`]) however long the chain:
        /// the first node that is none of them. `None` when a carrier cannot be
        /// resolved — a carrier read the connected ledger refuses included, so a
        /// chain that grows without end stops on the ledger's trip — or when the
        /// chain returns to a node it passed.
        fn settle_through_carriers(&self, node: SemanticNodeId) -> Option<SemanticNodeId> {
            let mut current = node;
            let mut passed = FxHashSet::default();
            loop {
                if !passed.insert(current) {
                    return None;
                }
                match self.unwrap_identity_carrier_one_step(current) {
                    IdentityCarrierUnwrap::Concrete(next) if next == current => return Some(current),
                    IdentityCarrierUnwrap::Concrete(next) => current = next,
                    IdentityCarrierUnwrap::Unresolvable => return None,
                }
            }
        }
    }

    pub(super) fn unwrap_identity_carrier_one_step(
        &self,
        id: SemanticNodeId,
    ) -> IdentityCarrierUnwrap {
        let graph = self.graph();
        let Some(data) = graph.node_data(id) else {
            return IdentityCarrierUnwrap::Unresolvable;
        };
        let (identity, args): (DeclIdentity, Arc<[SemanticNodeId]>) = match &*data {
            SemanticNodeData::Alias(inner) => return IdentityCarrierUnwrap::Concrete(*inner),
            SemanticNodeData::MergedDecl { contributors } => {
                return IdentityCarrierUnwrap::Concrete(
                    super::walk::reduce_merged_decl_with_graph(graph, contributors),
                );
            }
            SemanticNodeData::Opaque(QueryError::DeclPlaceholder {
                canonical_id,
                owner,
                name,
                whole_hash,
            }) => (
                DeclIdentity {
                    canonical_id: canonical_id.clone(),
                    owner: *owner,
                    whole_hash: *whole_hash,
                    decl_name: name.clone(),
                },
                Arc::from(Vec::<SemanticNodeId>::new().into_boxed_slice()),
            ),
            SemanticNodeData::DeclRef { identity } => (
                identity.clone(),
                Arc::from(Vec::<SemanticNodeId>::new().into_boxed_slice()),
            ),
            SemanticNodeData::InstantiationRef { base, args } => {
                (base.clone(), Arc::clone(args.as_arc()))
            }
            _ => return IdentityCarrierUnwrap::Concrete(id),
        };
        drop(data);
        let transit = ProjectionReductionContext::structural_transit();
        let identity = self.relation_declaration_identity(identity, id);
        // The lib `Function` global's carrier is its own terminal
        // identity: the `__builtin__` base names no declaration the
        // Instantiate dispatch can serve, so the dispatch would MISS
        // non-cacheably and taint every enclosing build's warm admission
        // for a carrier the checker publishes as an ordinary type
        // (`typeof x === "function"` over `object` narrows to
        // `Function`). Relations decide it by identity / tag, never by a
        // body it does not have. Every other base keeps dispatching.
        if self.runtime_nominal_identity(&identity)
            == Some(crate::intrinsic_registry::RuntimeNominal::Function)
        {
            return IdentityCarrierUnwrap::Concrete(id);
        }
        let key = SemanticQueryKey::Instantiate(crate::semantic_query::InstantiateKey::new(
            self.type_slot_for(
                identity.canonical_id.clone(),
                identity.owner,
                identity.decl_name.clone(),
            ),
            args,
            self.instantiate_context_for(&identity.canonical_id, transit),
        ));
        // `execute_type_node` IS the shared read boundary: it counts the
        // dispatch intent and folds the build-local taint once, inside
        // `execute_read`. A second fold here would double-count the same
        // read into the parent frame.
        let unwrapped = match self.execute_type_node(key) {
            QueryResult::Value(SemanticQueryOutput {
                value: unwrapped, ..
            }) => unwrapped,
            _ => return IdentityCarrierUnwrap::Unresolvable,
        };
        if unwrapped == id {
            IdentityCarrierUnwrap::Unresolvable
        } else {
            IdentityCarrierUnwrap::Concrete(unwrapped)
        }
    }

    /// Whether a node carries the lib-declared global `Function` — the
    /// `"__builtin__"`-sentinel carrier the bare-name fast path interns
    /// for an UNSHADOWED global reference, never a userland declaration
    /// that happens to share the name.
    pub(super) fn is_global_function_carrier(&self, data: &SemanticNodeData) -> bool {
        let identity = match data {
            SemanticNodeData::DeclRef { identity } => identity,
            SemanticNodeData::InstantiationRef { base, .. } => base,
            _ => return false,
        };
        self.runtime_nominal_identity(identity)
            == Some(crate::intrinsic_registry::RuntimeNominal::Function)
    }

    /// The relation judgements the lib `Function` global's TERMINAL
    /// carrier has to answer by tag, because it has no declaration body
    /// the `Instantiate` dispatch could expand into an object surface:
    ///
    /// * `Function` IS an object, so it is assignable to the `object`
    ///   non-primitive (and to another spelling of the same global);
    /// * every CALLABLE source inhabits the global `Function` surface —
    ///   a bare signature, or an object surface carrying a call or
    ///   construct signature;
    /// * no string, number, boolean, bigint or symbol (nor a literal of
    ///   one) does: its wrapper lacks `Function`'s `apply` / `call` /
    ///   `bind`;
    /// * neither does an array, a tuple, or an object surface with no
    ///   signature that lacks a required `Function` member or whose method
    ///   of that name cannot be called (`{ x: 1 }`, `{ [k: string]: 1 }`).
    ///
    /// `None` for every other pair, which then takes the ordinary arms:
    /// the deferred gate's `Unknown` is the honest answer for a carrier
    /// whose structure is genuinely unavailable here.
    fn relate_global_function_carrier(
        &self,
        source_data: &SemanticNodeData,
        target_data: &SemanticNodeData,
        bindings: &[InferBinding],
    ) -> Option<RelationResult> {
        let source_is_function = self.is_global_function_carrier(source_data);
        let target_is_function = self.is_global_function_carrier(target_data);
        if source_is_function && target_is_function {
            return Some(assignable(bindings));
        }
        if source_is_function {
            return matches!(
                target_data,
                SemanticNodeData::Primitive(PrimitiveKind::Object)
            )
            .then(|| assignable(bindings));
        }
        if target_is_function {
            return match source_data {
                SemanticNodeData::Signature { .. } => Some(assignable(bindings)),
                SemanticNodeData::Object(surface) => {
                    if !surface.call_signatures.is_empty()
                        || !surface.construct_signatures.is_empty()
                    {
                        return Some(assignable(bindings));
                    }
                    // A surface's members are its complete domain, and an
                    // index signature supplies no required property: one
                    // with no signature that lacks a required member of
                    // `Function` (`{ x: 1 }`, `{ [k: string]: any }`), or
                    // whose method of that name cannot be called
                    // (`{ apply: 1; call: 1; bind: 1 }`), is no `Function`.
                    let members = surface.positive_members();
                    let member = |name: &str| {
                        members
                            .iter()
                            .find(|member| member.string_name() == Some(name))
                    };
                    let lacks_member = FUNCTION_REQUIRED_METHODS.iter().any(|name| {
                        member(name).is_none_or(|member| self.is_never_callable(member.value))
                    }) || FUNCTION_REQUIRED_PROPERTIES
                        .iter()
                        .any(|name| member(name).is_none());
                    lacks_member.then_some(RelationResult::NotAssignable)
                }
                // An array or a tuple reads through `Array` / `ReadonlyArray`,
                // which declare none of `apply` / `call` / `bind`.
                SemanticNodeData::Array { .. } | SemanticNodeData::Tuple { .. } => {
                    Some(RelationResult::NotAssignable)
                }
                // A primitive reads through its wrapper (`Number`, `String`,
                // …), which declares none of `Function`'s `apply` / `call` /
                // `bind`: `1 extends Function` is false.
                SemanticNodeData::Primitive(
                    PrimitiveKind::String
                    | PrimitiveKind::Number
                    | PrimitiveKind::Boolean
                    | PrimitiveKind::BigInt
                    | PrimitiveKind::Symbol,
                )
                | SemanticNodeData::Literal(_)
                | SemanticNodeData::TemplateLiteral { .. }
                | SemanticNodeData::EnumLiteral(_)
                | SemanticNodeData::TypeOfNominal(_) => Some(RelationResult::NotAssignable),
                _ => None,
            };
        }
        None
    }

    /// Whether a member value is a type no call can be made through: a
    /// primitive or literal, an array or tuple, or an object surface with no
    /// call or construct signature. Every other value (a signature, a
    /// carrier, a composite) is not known to be uncallable.
    fn is_never_callable(&self, value: SemanticNodeId) -> bool {
        match self.graph().node_data(value).as_deref() {
            Some(SemanticNodeData::Object(surface)) => {
                surface.call_signatures.is_empty() && surface.construct_signatures.is_empty()
            }
            Some(
                SemanticNodeData::Primitive(
                    PrimitiveKind::String
                    | PrimitiveKind::Number
                    | PrimitiveKind::Boolean
                    | PrimitiveKind::BigInt
                    | PrimitiveKind::Symbol,
                )
                | SemanticNodeData::Literal(_)
                | SemanticNodeData::TemplateLiteral { .. }
                | SemanticNodeData::EnumLiteral(_)
                | SemanticNodeData::Array { .. }
                | SemanticNodeData::Tuple { .. },
            ) => true,
            _ => false,
        }
    }

    construction_ordinal_seam! {
        /// Fully unwrap an identity carrier for ordinary structural relation.
        fn unwrap_identity_carrier_for_relation(
            &self,
            id: SemanticNodeId,
        ) -> IdentityCarrierUnwrap {
            self.unwrap_identity_carrier_walk(CarrierWalkPoint { node: id, depth: 0 }, &mut |_| {})
        }
    }

    /// The instantiation an identity-carrier walk from `operand` reads first
    /// ([`Self::unwrap_identity_carrier_walk`]), when the walk reaches it
    /// through graph-only steps (aliases, merged declarations): the
    /// declaration a `DeclRef`, an `InstantiationRef`, a declaration
    /// placeholder or a scoped self-reference names, at depth one. `None`
    /// when the walk's first read is anything else — a carrier subject's
    /// resolution, a deferred evaluation, a key set — or it reads nothing.
    /// Computes the key the walk would read without reading it.
    pub(super) fn relation_operand_first_instantiation(
        &self,
        operand: SemanticNodeId,
    ) -> Option<SemanticQueryKey> {
        let mut state = CarrierWalkState::at(CarrierWalkPoint {
            node: operand,
            depth: 0,
        });
        match self.carrier_hops(&mut state, &mut |_| {}, true) {
            CarrierHop::Declaration(identity, args) => self
                .carrier_declaration_key(&mut state, identity, args, true)
                .ok(),
            CarrierHop::Done(_) | CarrierHop::Access { .. } => None,
        }
    }

    /// [`Self::unwrap_identity_carrier_for_relation`] from `start`, reporting
    /// each point the walk reaches to `on_step` before it reads anything for
    /// that node: a reached point is where a walk that stopped there resumes.
    ///
    /// Each declaration step instantiates the declaration the carrier names,
    /// nested in the instantiations of the steps before it, so a walk stops
    /// at the instantiation budget with the checker's TS2589 recovery: an
    /// alias that re-applies itself on a growing argument
    /// (`type Wrap<T> = Grow<T>`, `type Grow<T> = T extends never ? 0 :
    /// Wrap<[T]>`) mints a fresh application at every step and never meets a
    /// node it has seen.
    pub(super) fn unwrap_identity_carrier_walk(
        &self,
        start: CarrierWalkPoint,
        on_step: &mut dyn FnMut(CarrierWalkPoint),
    ) -> IdentityCarrierUnwrap {
        let transit = ProjectionReductionContext::structural_transit();
        let mut state = CarrierWalkState::at(start);
        loop {
            match self.carrier_hops(&mut state, on_step, false) {
                CarrierHop::Done(done) => return done,
                CarrierHop::Access { of_type_param } => {
                    let read = self
                        .evaluate_deferred_semantic_node_with_context(
                            state.current,
                            ProjectionReductionContext::structural_transit_with_mode(
                                crate::semantic_query::ProjectionMode::Navigate,
                            ),
                        )
                        .into_active_query_build_node(self);
                    if let Some(done) = self.carrier_access_read(&mut state, read, of_type_param) {
                        return done;
                    }
                }
                CarrierHop::Declaration(identity, args) => {
                    let key = match self.carrier_declaration_key(&mut state, identity, args, false)
                    {
                        Ok(key) => key,
                        Err(done) => return done,
                    };
                    // `execute_type_node` IS the shared read boundary (dispatch
                    // counters + the universal build-local taint fold); a bespoke
                    // re-fold here would double-count the same read.
                    let unwrapped = match self.execute_type_node(key) {
                        QueryResult::Value(SemanticQueryOutput {
                            value: unwrapped, ..
                        }) => {
                            // A nominal `typeof` carrier IS the type it denotes, so
                            // the deferred evaluator must not be handed it: that
                            // evaluator's job is to resolve a shell to its content,
                            // and this carrier's content is the widened `symbol`
                            // primitive, which is exactly the declaring identity the
                            // relation is about to read.
                            if self.node_is_nominal_typeof(unwrapped) {
                                unwrapped
                            } else {
                                self.evaluate_deferred_semantic_node_with_context(
                                    unwrapped, transit,
                                )
                                .into_active_query_build_node(self)
                            }
                        }
                        _ => return IdentityCarrierUnwrap::Unresolvable,
                    };

                    if !state.arrive(unwrapped) {
                        return IdentityCarrierUnwrap::Unresolvable;
                    }
                }
            }
        }
    }

    /// Take graph hops to the next declaration or evaluation. A graph-only
    /// probe stops before an arm reads anything, sharing the walk's hops.
    /// Inlined so the in-place walk keeps one native frame under its reads.
    #[inline(always)]
    fn carrier_hops(
        &self,
        state: &mut CarrierWalkState,
        on_step: &mut dyn FnMut(CarrierWalkPoint),
        graph_only: bool,
    ) -> CarrierHop {
        let graph = self.graph();
        let transit = ProjectionReductionContext::structural_transit();
        loop {
            if !state.seen.insert(state.current) {
                return CarrierHop::Done(IdentityCarrierUnwrap::Unresolvable);
            }
            on_step(CarrierWalkPoint {
                node: state.current,
                depth: state.depth,
            });
            let Some(data) = graph.node_data(state.current) else {
                return CarrierHop::Done(IdentityCarrierUnwrap::Unresolvable);
            };
            if graph_only
                && !matches!(
                    &*data,
                    SemanticNodeData::Alias(_)
                        | SemanticNodeData::MergedDecl { .. }
                        | SemanticNodeData::Opaque(
                            QueryError::DeclPlaceholder { .. } | QueryError::RecursiveRef { .. }
                        )
                        | SemanticNodeData::DeclRef { .. }
                        | SemanticNodeData::InstantiationRef { .. }
                )
            {
                return CarrierHop::Done(IdentityCarrierUnwrap::Unresolvable);
            }
            return match &*data {
                SemanticNodeData::BareRef(_) | SemanticNodeData::ImportType(_) => {
                    drop(data);
                    let resolved = self.resolve_carrier_subject_fact(
                        state.current,
                        transit.with_mode(crate::semantic_query::ProjectionMode::Navigate),
                    );
                    if !resolved.status.is_complete() {
                        return CarrierHop::Done(IdentityCarrierUnwrap::Unresolvable);
                    }
                    if resolved.node == state.current {
                        return CarrierHop::Done(IdentityCarrierUnwrap::Concrete(state.current));
                    }
                    state.current = resolved.node;
                    continue;
                }
                SemanticNodeData::Alias(inner) => {
                    state.current = *inner;
                    continue;
                }
                // A class expression's instance relates through its surface.
                SemanticNodeData::ClassExpressionInstance { surface, .. } => {
                    let surface = *surface;
                    drop(data);
                    state.current = self
                        .class_expression_read_surface(state.current)
                        .unwrap_or(surface);
                    continue;
                }
                SemanticNodeData::MergedDecl { contributors } => {
                    let contributors = Arc::clone(contributors.as_arc());
                    drop(data);
                    state.current =
                        super::walk::reduce_merged_decl_with_graph(graph, &contributors);
                    continue;
                }
                SemanticNodeData::Opaque(QueryError::DeclPlaceholder {
                    canonical_id,
                    owner,
                    name,
                    whole_hash,
                }) => CarrierHop::Declaration(
                    DeclIdentity {
                        canonical_id: canonical_id.clone(),
                        owner: *owner,
                        whole_hash: *whole_hash,
                        decl_name: name.clone(),
                    },
                    Arc::from(Vec::<SemanticNodeId>::new().into_boxed_slice()),
                ),
                // A lowering-time self-reference sentinel (`interface Num {
                // compareTo(other: Num): number }` — the `Num` inside its
                // own body) names its declaration but not its file; the
                // node's origin scope, recorded at intern time, supplies
                // it. Resolving through the shared `Instantiate` dispatch
                // makes the sentinel relate exactly like the `DeclRef` the
                // same reference lowers to from any OTHER file position; a
                // genuinely in-flight cycle re-enters the relation whose
                // identity is already open and closes coinductively. A
                // scope-less sentinel stays concrete (fail-closed Unknown
                // downstream, never a fabricated verdict).
                SemanticNodeData::Opaque(QueryError::RecursiveRef { name, args }) => {
                    let Some(crate::semantic_query::NodeScopeId::File {
                        canonical_id,
                        owner,
                        whole_hash,
                        ..
                    }) = graph.node_scope(state.current)
                    else {
                        return CarrierHop::Done(IdentityCarrierUnwrap::Concrete(state.current));
                    };
                    CarrierHop::Declaration(
                        DeclIdentity {
                            canonical_id,
                            owner,
                            whole_hash,
                            decl_name: name.clone(),
                        },
                        Arc::from(args.operands()),
                    )
                }
                SemanticNodeData::DeclRef { identity } => CarrierHop::Declaration(
                    identity.clone(),
                    Arc::from(Vec::<SemanticNodeId>::new().into_boxed_slice()),
                ),
                SemanticNodeData::InstantiationRef { base, args } => {
                    CarrierHop::Declaration(base.clone(), Arc::clone(args.as_arc()))
                }
                // An indexed access over a type that is not generic is the
                // property type it reads (`Box['lit']` IS `2`, and an
                // optional `opt?: 3` reads `3 | undefined`): the checker
                // resolves it where it is written, so a relation compares
                // that type — read at `Navigate`, which keeps the member's
                // type, never at `Shallow`, whose one-level surface of a
                // union member (`Local | { $: number }`) is the empty object
                // its arms share. One the deferred evaluator cannot read
                // further (`T['k']` over an open `T`) stays the operand it
                // is, and so does an access of a type parameter it reads as
                // a miss: the checker keeps that access generic, and a
                // relation reads it through the parameter's constraint.
                SemanticNodeData::DeferredCallable(_) => {
                    drop(data);
                    let materialized = self.materialize_returned_callable(state.current);
                    if materialized == state.current {
                        return CarrierHop::Done(IdentityCarrierUnwrap::Unresolvable);
                    }
                    state.current = materialized;
                    continue;
                }
                SemanticNodeData::IndexedAccess { object, .. } => {
                    let mut root = *object;
                    while let Some(SemanticNodeData::IndexedAccess { object, .. }) =
                        graph.node_data(root).as_deref()
                    {
                        root = *object;
                    }
                    let of_type_param = matches!(
                        graph.node_data(root).as_deref(),
                        Some(SemanticNodeData::TypeParam { .. })
                    );
                    drop(data);
                    CarrierHop::Access { of_type_param }
                }
                // `keyof` over a type whose keys settle is that key set
                // (`keyof Face` IS `"a" | "b"`), whichever carrier prints it.
                SemanticNodeData::KeyOf { base } => {
                    let base = *base;
                    drop(data);
                    match self.key_set_of(base) {
                        Some(keys) if keys != state.current => {
                            state.current = keys;
                            continue;
                        }
                        _ => CarrierHop::Done(IdentityCarrierUnwrap::Concrete(state.current)),
                    }
                }
                // A written intersection is the type the checker constructs
                // from it (`1 & (1 | 2)` IS `1`) when that differs from it.
                SemanticNodeData::Intersection(_) => {
                    drop(data);
                    match self.reduced_authored_relation_pair(state.current, state.current) {
                        Some((reduced, _)) if reduced != state.current => {
                            state.current = reduced;
                            continue;
                        }
                        _ => CarrierHop::Done(IdentityCarrierUnwrap::Concrete(state.current)),
                    }
                }
                // A homomorphic mapped type over a closed object is the
                // object its keys map to (`Partial<Face>` IS `{ a?: 1 }`):
                // the checker resolves its members, so a relation compares
                // them. A mapped type over a closed key domain (a
                // signature's mapped parameter once its type arguments
                // are substituted) is the object its keys map to. One
                // over an open source stays the operand it is.
                SemanticNodeData::Mapped { source, mapper } => {
                    let (source, mapper) = (*source, mapper.clone());
                    drop(data);
                    match self.mapped_object_for_relation(source, &mapper, transit) {
                        Some(object) if object != state.current => {
                            state.current = object;
                            continue;
                        }
                        _ => CarrierHop::Done(IdentityCarrierUnwrap::Concrete(state.current)),
                    }
                }
                _ => CarrierHop::Done(IdentityCarrierUnwrap::Concrete(state.current)),
            };
        }
    }

    /// Admit and name the declaration step. A graph-only probe performs no
    /// recovery and records no physical step: it does not take the step.
    #[inline(always)]
    fn carrier_declaration_key(
        &self,
        state: &mut CarrierWalkState,
        identity: DeclIdentity,
        args: Arc<[SemanticNodeId]>,
        graph_only: bool,
    ) -> Result<SemanticQueryKey, IdentityCarrierUnwrap> {
        let transit = ProjectionReductionContext::structural_transit();
        // Another runtime nominal's carrier is the project's global
        // interface of that name applied to its arguments, and
        // expands to that interface's members.
        let identity = self.relation_declaration_identity(identity, state.current);
        // The lib `Function` global's carrier is its own terminal
        // identity for relations: the `__builtin__` base names no
        // declaration the Instantiate dispatch can serve, so the
        // dispatch would MISS non-cacheably and taint every
        // enclosing build's warm admission for a carrier the
        // checker publishes as an ordinary type (`typeof x ===
        // "function"` over `object` narrows to `Function`). Relations
        // decide it by identity / tag, never by a body it does not
        // have. Every OTHER non-file base (a runtime nominal the
        // project declares no interface for, the global sentinel)
        // keeps dispatching — its Unresolvable verdict is the
        // measured relation behavior those carriers' consumers pin.
        if self.runtime_nominal_identity(&identity)
            == Some(crate::intrinsic_registry::RuntimeNominal::Function)
        {
            return Err(IdentityCarrierUnwrap::Concrete(state.current));
        }
        // A string mapping the reducer keeps (`Uppercase<string>`) is
        // the checker's string mapping type itself: relations decide it
        // by the mapping ([`Self::string_mapping_relation`]), never by a
        // body it does not have.
        if self.string_mapping_of(state.current).is_some() {
            return Err(IdentityCarrierUnwrap::Concrete(state.current));
        }
        if self.cancellation.is_cancelled() {
            return Err(IdentityCarrierUnwrap::Unresolvable);
        }
        state.depth += 1;
        if let Err(refusal) = crate::semantic_query::checker_policy::instantiation_budget(
            self.connected_demand
                .instantiation_within_budget(state.depth),
        ) {
            return Err(if graph_only {
                IdentityCarrierUnwrap::Unresolvable
            } else {
                IdentityCarrierUnwrap::Concrete(
                    self.recover_at_operation_budget(refusal, Some(state.current)),
                )
            });
        }
        if !graph_only {
            self.graph().record_carrier_declaration_unwrapped();
        }
        Ok(SemanticQueryKey::Instantiate(
            crate::semantic_query::InstantiateKey::new(
                self.type_slot_for(
                    identity.canonical_id.clone(),
                    identity.owner,
                    identity.decl_name.clone(),
                ),
                args,
                self.instantiate_context_for(&identity.canonical_id, transit),
            ),
        ))
    }

    /// An access that could read no further stays concrete; otherwise the
    /// walk goes on at its answer, retaining the open-type-parameter rule.
    #[inline(always)]
    fn carrier_access_read(
        &self,
        state: &mut CarrierWalkState,
        read: SemanticNodeId,
        of_type_param: bool,
    ) -> Option<IdentityCarrierUnwrap> {
        let graph = self.graph();
        let missed = of_type_param
            && matches!(
                graph.node_data(read).as_deref(),
                Some(SemanticNodeData::Opaque(QueryError::Miss))
            );
        if read == state.current || missed {
            return Some(IdentityCarrierUnwrap::Concrete(state.current));
        }
        state.current = read;
        None
    }

    /// Carry an owned identity-carrier walk to its answer or its next read.
    /// Declaration instantiations and deferred evaluations return their reads
    /// to the holder; the other carrier arms read where this stage stands.
    #[inline(never)]
    pub(super) fn advance_identity_carrier_read(
        &self,
        read: &mut IdentityCarrierRead,
    ) -> IdentityCarrierStep {
        use super::evaluate::{DeferredEvaluationDemand, DeferredStep};
        let transit = ProjectionReductionContext::structural_transit();
        loop {
            match std::mem::replace(&mut read.standing, CarrierStanding::Walking) {
                CarrierStanding::Walking => {}
                CarrierStanding::Instantiated(None) => {
                    return IdentityCarrierStep::Done(IdentityCarrierUnwrap::Unresolvable)
                }
                CarrierStanding::Instantiated(Some(node)) if self.node_is_nominal_typeof(node) => {
                    if !read.state.arrive(node) {
                        return IdentityCarrierStep::Done(IdentityCarrierUnwrap::Unresolvable);
                    }
                }
                CarrierStanding::Instantiated(Some(node)) => {
                    match self.begin_deferred_read(node, transit, DeferredEvaluationDemand::Shell) {
                        DeferredStep::Read(key, evaluation) => {
                            read.standing =
                                CarrierStanding::Evaluation(CarrierEvaluation::Answer, evaluation);
                            return IdentityCarrierStep::Read(key);
                        }
                        DeferredStep::Done(outcome) => {
                            read.standing = CarrierStanding::Evaluated(
                                CarrierEvaluation::Answer,
                                outcome.into_active_query_build_node(self),
                            );
                            continue;
                        }
                    }
                }
                CarrierStanding::Evaluated(CarrierEvaluation::Answer, node) => {
                    if !read.state.arrive(node) {
                        return IdentityCarrierStep::Done(IdentityCarrierUnwrap::Unresolvable);
                    }
                }
                CarrierStanding::Evaluated(CarrierEvaluation::Access { of_type_param }, node) => {
                    if let Some(done) =
                        self.carrier_access_read(&mut read.state, node, of_type_param)
                    {
                        return IdentityCarrierStep::Done(done);
                    }
                }
                CarrierStanding::Declaration | CarrierStanding::Evaluation(..) => {
                    unreachable!("a standing read is delivered before the walk advances")
                }
            }
            match self.carrier_hops(&mut read.state, &mut |_| {}, false) {
                CarrierHop::Done(done) => return IdentityCarrierStep::Done(done),
                CarrierHop::Declaration(identity, args) => {
                    return match self.carrier_declaration_key(
                        &mut read.state,
                        identity,
                        args,
                        false,
                    ) {
                        Ok(key) => {
                            read.standing = CarrierStanding::Declaration;
                            IdentityCarrierStep::Read(key)
                        }
                        Err(done) => IdentityCarrierStep::Done(done),
                    };
                }
                CarrierHop::Access { of_type_param } => {
                    let evaluation_of = CarrierEvaluation::Access { of_type_param };
                    match self.begin_deferred_read(
                        read.state.current,
                        ProjectionReductionContext::structural_transit_with_mode(
                            crate::semantic_query::ProjectionMode::Navigate,
                        ),
                        DeferredEvaluationDemand::Shell,
                    ) {
                        DeferredStep::Read(key, evaluation) => {
                            read.standing = CarrierStanding::Evaluation(evaluation_of, evaluation);
                            return IdentityCarrierStep::Read(key);
                        }
                        DeferredStep::Done(outcome) => {
                            read.standing = CarrierStanding::Evaluated(
                                evaluation_of,
                                outcome.into_active_query_build_node(self),
                            );
                        }
                    }
                }
            }
        }
    }

    /// Deliver inside the evaluation that named the read, or retain a
    /// declaration's answer for the walk loop. No graph hop runs here.
    #[inline(never)]
    pub(super) fn deliver_identity_carrier_read(
        &self,
        read: &mut IdentityCarrierRead,
        deliver: &mut dyn FnMut() -> crate::semantic_query::CacheRead<QueryResult<SemanticNodeId>>,
    ) -> Option<SemanticQueryKey> {
        use super::evaluate::DeferredStep;
        match std::mem::replace(&mut read.standing, CarrierStanding::Walking) {
            CarrierStanding::Declaration => {
                read.standing = CarrierStanding::Instantiated(match deliver().value {
                    QueryResult::Value(node) => Some(node),
                    QueryResult::Recursive(_) | QueryResult::Error(_) => None,
                });
                None
            }
            CarrierStanding::Evaluation(evaluation_of, evaluation) => {
                match self.resume_deferred_read(evaluation, deliver) {
                    DeferredStep::Read(key, evaluation) => {
                        read.standing = CarrierStanding::Evaluation(evaluation_of, evaluation);
                        Some(key)
                    }
                    DeferredStep::Done(outcome) => {
                        read.standing = CarrierStanding::Evaluated(
                            evaluation_of,
                            outcome.into_active_query_build_node(self),
                        );
                        None
                    }
                }
            }
            _ => unreachable!("a delivery answers the read the walk stands at"),
        }
    }

    /// Abandon a standing evaluation's recordings before its holder releases
    /// the walk. A declaration read holds no recording on the dispatcher.
    pub(super) fn abandon_identity_carrier_read(&self, read: IdentityCarrierRead) {
        if let CarrierStanding::Evaluation(_, evaluation) = read.standing {
            self.abandon_deferred_read(*evaluation);
        }
    }

    /// Drive the owned walk through the same read boundary as an evaluation.
    #[cfg(any(test, feature = "test-support"))]
    pub fn unwrap_identity_carrier_stepwise_for_tests(
        &self,
        node: SemanticNodeId,
    ) -> IdentityCarrierUnwrap {
        let (_connected_guard, _) = self.enter_connected_demand(false);
        let mut read = IdentityCarrierRead::at(CarrierWalkPoint { node, depth: 0 });
        let mut step = self.advance_identity_carrier_read(&mut read);
        loop {
            match step {
                IdentityCarrierStep::Done(done) => return done,
                IdentityCarrierStep::Read(key) => {
                    let mut key = Some(key);
                    let counts = read.reads_for_carrier();
                    let next = self.deliver_identity_carrier_read(&mut read, &mut || {
                        let key = key.take().expect("a carrier read is made once");
                        if counts {
                            self.carrier_read_in_place(key)
                        } else {
                            self.execute_read(key)
                        }
                    });
                    step = match next {
                        Some(key) => IdentityCarrierStep::Read(key),
                        None => self.advance_identity_carrier_read(&mut read),
                    };
                }
            }
        }
    }

    /// The object a mapped type resolves to for a relation, when its source
    /// and key domain are closed: an identity mapping over an object
    /// ([`Self::identity_mapped_object_for_relation`]), a key domain holding
    /// an index key ([`Self::index_key_mapped_object_for_relation`]), or an
    /// enumerable key domain
    /// ([`Self::enumerated_mapped_object_for_relation`]). `None` when the
    /// mapped type stays the carrier it is. The ordinary relation and the
    /// fresh excess-property check both read a mapped operand through it,
    /// so the check runs on the object the relation decides against. The
    /// surface of an intersection reads the index key of an arm through it.
    pub(super) fn mapped_object_for_relation(
        &self,
        source: SemanticNodeId,
        mapper: &crate::semantic_query::MapperKey,
        transit: ProjectionReductionContext,
    ) -> Option<SemanticNodeId> {
        self.identity_mapped_object_for_relation(source, mapper)
            .or_else(|| self.index_key_mapped_object_for_relation(mapper, transit))
            .or_else(|| self.enumerated_mapped_object_for_relation(source, mapper, transit))
    }

    /// The object an identity mapped type over a closed object surface
    /// names — `Partial<Face>` IS `{ a?: 1 }`, `Required<{ a?: 1 }>` IS
    /// `{ a: 1 }` — for a relation to compare: each key of the mapper's
    /// key space reads the source member of that name, with the mapper's
    /// modifiers applied, exactly as the mapped build's identity arm
    /// produces it.
    ///
    /// `None` (the operand stays the carrier it is, undecided) for an open
    /// or computed mapper, a key remap, a source that is no plain object
    /// surface — a union distributes, an array or tuple maps elementwise,
    /// and signatures and index signatures map on their own — and a key
    /// without a source member. The object is interned for the relation
    /// only: no member is published, so no member edge is recorded.
    fn identity_mapped_object_for_relation(
        &self,
        source: SemanticNodeId,
        mapper: &crate::semantic_query::MapperKey,
    ) -> Option<SemanticNodeId> {
        if mapper.name_remap.is_some()
            || !matches!(mapper.kind, crate::semantic_query::MapperKind::Identity)
            || super::raise::mapped_type_is_open_or_unknown(self, source, mapper)
        {
            return None;
        }
        let IdentityCarrierUnwrap::Concrete(object) =
            self.unwrap_identity_carrier_for_relation(source)
        else {
            return None;
        };
        let source_members: Vec<crate::semantic_query::SurfaceMember> = {
            let data = self.graph().node_data(object)?;
            let SemanticNodeData::Object(view) = &*data else {
                return None;
            };
            if !view.call_signatures.is_empty()
                || !view.construct_signatures.is_empty()
                || !view.index_signatures.is_empty()
            {
                return None;
            }
            view.closed()
                .complete_members()
                .iter()
                .map(crate::semantic_query::SurfaceMember::clone)
                .collect::<Vec<_>>()
        };
        // A homomorphic key space (`[P in keyof T]`) is the source's public
        // member names, read off the surface just unwrapped; any other is
        // the shared key-domain enumerator's.
        let homomorphic = matches!(
            self.graph().node_data(mapper.key_space).as_deref(),
            Some(SemanticNodeData::KeyOf { base }) if *base == source
        );
        let keys: Vec<crate::semantic_query::PropertyKey> = if homomorphic {
            source_members
                .iter()
                .filter(|member| member.visibility == verter_type_expr::MemberVisibility::Public)
                .map(|member| member.key.cloned_known())
                .collect::<Option<Vec<_>>>()?
        } else {
            self.key_literals_from_keyspace_node(mapper.key_space)?
                .into_iter()
                .map(|key| key.key)
                .collect()
        };
        let mut produced: Vec<crate::semantic_query::SurfaceMember> =
            Vec::with_capacity(keys.len());
        for key in keys {
            if produced
                .iter()
                .any(|member| member.key.cloned_known().as_ref() == Some(&key))
            {
                continue;
            }
            let member = source_members
                .iter()
                .find(|member| member.key.cloned_known().as_ref() == Some(&key))?;
            produced.push(crate::semantic_query::SurfaceMember {
                key: crate::semantic_query::AuthoredPropertyKey::from_known(key.clone()),
                value: member.value,
                optional: match mapper.optionality {
                    crate::semantic_query::OptionalityMod::Add => true,
                    crate::semantic_query::OptionalityMod::Remove => false,
                    crate::semantic_query::OptionalityMod::Keep => member.optional,
                },
                readonly: match mapper.readonly {
                    crate::semantic_query::ReadonlyMod::Add => true,
                    crate::semantic_query::ReadonlyMod::Remove => false,
                    crate::semantic_query::ReadonlyMod::Keep => member.readonly,
                },
                method_kind: None,
                has_implementation_body: false,
                visibility: member.visibility,
                excess_origin: verter_type_expr::ExcessPropertyOrigin::NonLiteral,
                declared_in_macro_type_arg: crate::semantic_query::MacroOwnBodyStamp::NEUTRAL,
                merge_role: crate::semantic_query::MergeRoleStamp::NEUTRAL,
                spans: member.spans,
                declaration_origin: member.declaration_origin.clone(),
            });
        }
        Some(
            self.graph()
                .intern_node(SemanticNodeData::Object(SurfaceView::from_members(
                    produced,
                    Some(mapper.key_space),
                ))),
        )
    }

    /// The object a mapped type over a closed, enumerable key domain
    /// resolves to (the checker's `resolveMappedTypeMembers` for a
    /// non-generic mapped type): `{ [K in keyof { a: 1 }]: [K] }` IS
    /// `{ a: ["a"] }`. Each key reads the template with the binder bound
    /// to it; a `Keep` modifier takes the member of the modifiers type
    /// (the source of a homomorphic mapping) of that key. Productions of one
    /// property spelling join and each value settles under the modifiers
    /// through the mapped build's own rules
    /// ([`Self::join_mapped_production`], [`Self::settle_mapped_member_value`]):
    /// `{ [K in 1 | "1"]: K }` IS `{ 1: 1 | "1" }`, and `-?` drops the
    /// `undefined` an optional source member adds.
    ///
    /// The checker resolves those members whenever the key domain is not
    /// generic, whatever the template holds: a value still naming an open
    /// type variable (`Pick<{ s: () => S }, "s">` while a call infers `S`)
    /// stays that carrier, which the relation then infers into.
    ///
    /// `None` (the operand stays the carrier it is, undecided) for a key
    /// remap, a source or key domain that is still open, a
    /// homomorphic source that is no plain object surface (a union
    /// distributes, an array or tuple maps elementwise), a key domain with an
    /// index key (see [`Self::index_key_mapped_object_for_relation`]) or a
    /// unique-symbol key, and a template the binder substitution cannot read.
    /// The object is interned for the relation only: no member is published,
    /// so no member edge is recorded.
    fn enumerated_mapped_object_for_relation(
        &self,
        source: SemanticNodeId,
        mapper: &crate::semantic_query::MapperKey,
        transit: ProjectionReductionContext,
    ) -> Option<SemanticNodeId> {
        if mapper.name_remap.is_some()
            || super::raise::mapped_type_key_domain_is_open_or_unknown(self, source, mapper)
        {
            return None;
        }
        let graph = self.graph();
        let homomorphic = matches!(
            graph.node_data(mapper.key_space).as_deref(),
            Some(SemanticNodeData::KeyOf { base }) if *base == source
        );
        let modifier_members = match (homomorphic, mapper.modifiers_type) {
            (true, _) => Some(self.plain_object_members_for_relation(source)?),
            (false, Some(modifiers)) => Some(self.plain_object_members_for_relation(modifiers)?),
            (false, None) => None,
        };
        // `-?` reads whether the SOURCE member was optional; a homomorphic
        // mapping's modifiers type is its source.
        let source_members = if homomorphic {
            None
        } else if mapper.optionality == crate::semantic_query::OptionalityMod::Remove {
            self.plain_object_members_for_relation(source)
        } else {
            None
        };
        fn index(
            members: &[crate::semantic_query::SurfaceMember],
        ) -> FxHashMap<crate::semantic_query::PropertyKey, &crate::semantic_query::SurfaceMember>
        {
            let mut index = FxHashMap::default();
            for member in members {
                if let Some(key) = member.key.cloned_known() {
                    index.entry(key).or_insert(member);
                }
            }
            index
        }
        let modifier_index = modifier_members.as_deref().map(index);
        let own_source_index = source_members.as_deref().map(index);
        let source_index = if homomorphic {
            modifier_index.as_ref()
        } else {
            own_source_index.as_ref()
        };
        let value_reads_modifiers_member = modifier_index.is_some()
            && mapper.modifiers_type.is_some_and(|modifiers| {
                crate::semantic_query::MapperKind::classify_value_expr(
                    &graph,
                    mapper.value_expr,
                    modifiers,
                    mapper.parameter_node,
                ) == crate::semantic_query::MapperKind::Identity
            });
        let keys = match (&modifier_members, homomorphic) {
            (Some(members), true) => super::enumerate::KeyDomainKey::from_keys(
                members
                    .iter()
                    .filter(|member| {
                        member.visibility == verter_type_expr::MemberVisibility::Public
                    })
                    .map(|member| member.key.cloned_known())
                    .collect::<Option<Vec<_>>>()?,
            ),
            _ => self.key_literals_from_keyspace_node(mapper.key_space)?,
        };
        let mut produced = super::build::MappedProducedMembers::with_capacity(keys.len());
        for key in keys {
            key.literal.as_ref()?;
            let binder = self.key_domain_binder(&key)?;
            let substituted = self.substitute_semantic_type_param(
                mapper.value_expr,
                mapper.parameter_node,
                binder,
            );
            let value = self
                .evaluate_deferred_semantic_node_with_context(substituted, transit)
                .into_active_query_build_node(self);
            if matches!(
                graph.node_data(value).as_deref(),
                Some(SemanticNodeData::Opaque(error)) if !super::build::is_certified_recovery(error)
            ) {
                return None;
            }
            let modifier = modifier_index
                .as_ref()
                .and_then(|index| index.get(&key.key).copied());
            let optional = match mapper.optionality {
                crate::semantic_query::OptionalityMod::Add => true,
                crate::semantic_query::OptionalityMod::Remove => false,
                crate::semantic_query::OptionalityMod::Keep => {
                    modifier.is_some_and(|member| member.optional)
                }
            };
            let kept_optional_read = modifier.filter(|_| value_reads_modifiers_member && optional);
            // The modifiers settle the value the checker reads at this key,
            // so each arm of a union value is read first: `O[K] | null`
            // reads `O["a"]` as the optional member's `number | undefined`,
            // the `undefined` that `-?` then removes.
            let value = if mapper.optionality == crate::semantic_query::OptionalityMod::Remove
                || kept_optional_read.is_some()
            {
                self.read_union_arms_for_relation(value, transit)?
            } else {
                value
            };
            let value =
                self.settle_mapped_member_value(mapper, value, source, kept_optional_read, || {
                    source_index
                        .and_then(|index| index.get(&key.key))
                        .map(|member| member.optional)
                });
            if self.join_mapped_production(&mut produced, &key.key, value) {
                continue;
            }
            produced.push(crate::semantic_query::SurfaceMember {
                key: crate::semantic_query::AuthoredPropertyKey::from_known(key.key),
                value,
                optional,
                readonly: match mapper.readonly {
                    crate::semantic_query::ReadonlyMod::Add => true,
                    crate::semantic_query::ReadonlyMod::Remove => false,
                    crate::semantic_query::ReadonlyMod::Keep => {
                        modifier.is_some_and(|member| member.readonly)
                    }
                },
                method_kind: None,
                has_implementation_body: false,
                visibility: verter_type_expr::MemberVisibility::Public,
                excess_origin: verter_type_expr::ExcessPropertyOrigin::NonLiteral,
                declared_in_macro_type_arg: crate::semantic_query::MacroOwnBodyStamp::NEUTRAL,
                merge_role: crate::semantic_query::MergeRoleStamp::NEUTRAL,
                spans: verter_type_expr::MemberSpans::default(),
                declaration_origin: None,
            });
        }
        Some(
            graph.intern_node(SemanticNodeData::Object(SurfaceView::from_members(
                produced.into_members(),
                Some(mapper.key_space),
            ))),
        )
    }

    /// `value` with each arm of it read at `Navigate` the way a relation
    /// reads that arm (an indexed access over a settled object reads the
    /// member's type), the arms re-united; `value` itself when no arm reads
    /// further, and `None` when an arm reads as a miss.
    fn read_union_arms_for_relation(
        &self,
        value: SemanticNodeId,
        transit: ProjectionReductionContext,
    ) -> Option<SemanticNodeId> {
        let arms = self.union_arms(value);
        let read: Vec<SemanticNodeId> = arms
            .iter()
            .map(|&arm| {
                self.evaluate_deferred_semantic_node_with_context(
                    arm,
                    transit.with_mode(crate::semantic_query::ProjectionMode::Navigate),
                )
                .into_active_query_build_node(self)
            })
            .collect();
        if read.iter().any(|&arm| {
            matches!(
                self.graph().node_data(arm).as_deref(),
                Some(SemanticNodeData::Opaque(error)) if !super::build::is_certified_recovery(error)
            )
        }) {
            return None;
        }
        if read == arms {
            return Some(value);
        }
        Some(self.intern_normalized_union_or_intersection(&read, true))
    }

    /// The members of a plain object surface `node` names for a relation:
    /// `None` for an open carrier, a non-object, and an object with call,
    /// construct or index signatures. A composed surface — an interface
    /// whose body extends a base, an intersection — reads through the one
    /// shared surface reader ([`Self::comparable_surface`]), so `Pick<I,
    /// "s">` over `interface I extends B { s?: … }` reads `s` as `I`
    /// declares it, inherited members included.
    fn plain_object_members_for_relation(
        &self,
        node: SemanticNodeId,
    ) -> Option<Vec<crate::semantic_query::SurfaceMember>> {
        let IdentityCarrierUnwrap::Concrete(object) =
            self.unwrap_identity_carrier_for_relation(node)
        else {
            return None;
        };
        let ComparableSurface::Object(view) = self.comparable_surface(object) else {
            return None;
        };
        if !view.call_signatures.is_empty()
            || !view.construct_signatures.is_empty()
            || !view.index_signatures.is_empty()
        {
            return None;
        }
        Some(
            view.closed()
                .complete_members()
                .iter()
                .map(crate::semantic_query::SurfaceMember::clone)
                .collect(),
        )
    }

    /// The object a mapped type over a settled key domain that holds an
    /// INDEX key resolves to (the checker's `resolveMappedTypeMembers`):
    /// `Record<string, V>` IS `{ [x: string]: V }`, and
    /// `{ [K in "a" | number]: V }` IS `{ a: V; [x: number]: V }`. Each
    /// constituent of the key domain contributes the member the checker
    /// adds for it: a string literal a property, `string` /
    /// `number` / `symbol` an index signature of that key, each valued by
    /// the template with the binder bound to that key and carrying the
    /// mapper's modifiers (a `?` modifier makes a property optional and an
    /// index signature's value `undefined`-able under `strictNullChecks`).
    ///
    /// A template literal pattern (`data-${string}`) is an index key as
    /// `string` is (`isValidIndexKeyType`).
    ///
    /// `None` (the operand stays the carrier it is, undecided) for a key
    /// remap, a key domain that does not settle to such constituents (a
    /// numeric literal or a template with a hole that is no placeholder
    /// among them), one without an index key (an enumerable key domain is
    /// the mapped build's own), and a template the binder substitution
    /// cannot read.
    /// The object records no member edge.
    fn index_key_mapped_object_for_relation(
        &self,
        mapper: &crate::semantic_query::MapperKey,
        transit: ProjectionReductionContext,
    ) -> Option<SemanticNodeId> {
        if mapper.name_remap.is_some() {
            return None;
        }
        let graph = self.graph();
        let key_domain = self
            .evaluate_deferred_semantic_node_with_context(mapper.key_space, transit)
            .into_active_query_build_node(self);
        let constituents = self.relation_key_constituents(key_domain)?;
        let optional = matches!(
            mapper.optionality,
            crate::semantic_query::OptionalityMod::Add
        );
        let readonly = matches!(mapper.readonly, crate::semantic_query::ReadonlyMod::Add);
        let value_for = |key: SemanticNodeId| -> Option<SemanticNodeId> {
            let substituted =
                self.substitute_semantic_type_param(mapper.value_expr, mapper.parameter_node, key);
            let value = self
                .evaluate_deferred_semantic_node_with_context(substituted, transit)
                .into_active_query_build_node(self);
            (!matches!(
                graph.node_data(value).as_deref(),
                Some(SemanticNodeData::Opaque(error)) if !super::build::is_certified_recovery(error)
            ))
            .then_some(value)
        };
        let mut members: Vec<crate::semantic_query::SurfaceMember> = Vec::new();
        let mut index_signatures: Vec<crate::semantic_query::IndexSignature> = Vec::new();
        for key in constituents {
            let data = graph.node_data(key)?;
            match &*data {
                SemanticNodeData::Literal(LiteralValue::String(text)) => {
                    let property = crate::semantic_query::PropertyKey::String(
                        verter_type_expr::OwnedStr::from(text.as_str()),
                    );
                    drop(data);
                    members.push(crate::semantic_query::SurfaceMember {
                        key: crate::semantic_query::AuthoredPropertyKey::from_known(property),
                        value: value_for(key)?,
                        optional,
                        readonly,
                        method_kind: None,
                        has_implementation_body: false,
                        visibility: verter_type_expr::MemberVisibility::Public,
                        excess_origin: verter_type_expr::ExcessPropertyOrigin::NonLiteral,
                        declared_in_macro_type_arg:
                            crate::semantic_query::MacroOwnBodyStamp::NEUTRAL,
                        merge_role: crate::semantic_query::MergeRoleStamp::NEUTRAL,
                        spans: verter_type_expr::MemberSpans::default(),
                        declaration_origin: None,
                    });
                }
                SemanticNodeData::Primitive(
                    PrimitiveKind::String | PrimitiveKind::Number | PrimitiveKind::Symbol,
                )
                | SemanticNodeData::TemplateLiteral { .. } => {
                    let pattern = matches!(&*data, SemanticNodeData::TemplateLiteral { .. });
                    drop(data);
                    if pattern && !self.template_is_settled(key) {
                        return None;
                    }
                    index_signatures.push(crate::semantic_query::IndexSignature {
                        key_type: key,
                        value_type: self.mapped_index_value(mapper, value_for(key)?),
                        readonly,
                        key_name: None,
                        spans: verter_type_expr::IndexSignatureSpans::default(),
                        declaration_origin: None,
                    });
                }
                _ => return None,
            }
        }
        if index_signatures.is_empty() {
            return None;
        }
        let entries: Vec<crate::semantic_query::SurfaceEntry> = members
            .into_iter()
            .map(crate::semantic_query::SurfaceEntry::Member)
            .chain(
                index_signatures
                    .into_iter()
                    .map(crate::semantic_query::SurfaceEntry::IndexSignature),
            )
            .collect();
        Some(
            graph.intern_node(SemanticNodeData::Object(SurfaceView::from_entries(
                entries, None, true,
            ))),
        )
    }

    /// The value of an index signature a mapped type produces: a `?` modifier
    /// makes it `undefined`-able under `strictNullChecks` (the checker's
    /// `addOptionality`).
    pub(super) fn mapped_index_value(
        &self,
        mapper: &crate::semantic_query::MapperKey,
        value: SemanticNodeId,
    ) -> SemanticNodeId {
        let strict_null_checks = self
            .dispatch_txn
            .borrow()
            .relation
            .strict
            .unwrap_or(StrictFamilyConfig::TS_STRICT)
            .strict_null_checks;
        if mapper.optionality != crate::semantic_query::OptionalityMod::Add || !strict_null_checks {
            return value;
        }
        let undefined = self
            .graph()
            .intern_node(SemanticNodeData::Primitive(PrimitiveKind::Undefined));
        self.intern_normalized_union_or_intersection(&[value, undefined], true)
    }

    /// The index signatures of the object a mapped type resolves to: the
    /// source's own for a mapping over `keyof` that source, under the keys an
    /// `as` clause makes of theirs, and one for each index key of any other key
    /// domain. Empty for a mapped type that stays the carrier it is, as one
    /// with an `as` clause over such a domain does.
    ///
    /// `context` is the demand the mapped type is read with, `transit` the
    /// one its operands are.
    pub(super) fn mapped_index_signatures(
        &self,
        source: SemanticNodeId,
        mapper: &crate::semantic_query::MapperKey,
        context: ProjectionReductionContext,
        transit: ProjectionReductionContext,
    ) -> Vec<crate::semantic_query::IndexSignature> {
        use crate::semantic_query::{MapperKind, ReadonlyMod};

        /// Mappings written around one another before the source. A type that
        /// maps itself (`type T = Partial<T>`) never comes to one.
        const MAX_MAPPINGS: usize = 16;

        let mut mappings = Vec::new();
        let (mut source, mut mapper) = (source, mapper.clone());
        let mut signatures = loop {
            if mappings.len() == MAX_MAPPINGS {
                return Vec::new();
            }
            let maps_the_source = matches!(
                self.graph().node_data(mapper.key_space).as_deref(),
                Some(SemanticNodeData::KeyOf { base }) if *base == source
            );
            if !maps_the_source {
                let object = self.mapped_object_for_relation(source, &mapper, transit);
                break match object
                    .and_then(|object| self.graph().node_data(object))
                    .as_deref()
                {
                    Some(SemanticNodeData::Object(view)) => view
                        .index_signatures
                        .iter()
                        .map(crate::semantic_query::IndexSignature::clone)
                        .collect(),
                    _ => Vec::new(),
                };
            }
            mappings.push(mapper);
            let inner = match self.unwrap_identity_carrier_for_relation(source) {
                IdentityCarrierUnwrap::Concrete(inner) => inner,
                _ => source,
            };
            if let Some(SemanticNodeData::Mapped {
                source: of,
                mapper: by,
            }) = self.graph().node_data(inner).as_deref()
            {
                (source, mapper) = (*of, by.clone());
                continue;
            }
            // The object behind a carrier can be one the surface of the
            // carrier does not list, as `Record<string, V>` resolves to.
            break [source, inner]
                .into_iter()
                .filter_map(|node| self.source_projection_with_key_domain(node, context, true))
                .map(|(_, _, _, signatures)| signatures)
                .find(|signatures| !signatures.is_empty())
                .unwrap_or_default();
        };
        for mapper in mappings.iter().rev() {
            let mut mapped = Vec::with_capacity(signatures.len());
            for signature in signatures {
                let key_types = match mapper.name_remap {
                    None => vec![signature.key_type],
                    Some(remap) => self
                        .mapped_index_name_remap(mapper, remap, signature.key_type, context)
                        .map_or_else(Vec::new, |produced| produced.key_types),
                };
                let value = match mapper.kind {
                    MapperKind::Identity => signature.value_type,
                    _ => self.substitute_semantic_type_param(
                        mapper.value_expr,
                        mapper.parameter_node,
                        signature.key_type,
                    ),
                };
                let value_type = self.mapped_index_value(mapper, value);
                let readonly = match mapper.readonly {
                    ReadonlyMod::Add => true,
                    ReadonlyMod::Remove => false,
                    ReadonlyMod::Keep => signature.readonly,
                };
                mapped.extend(key_types.into_iter().map(|key_type| {
                    crate::semantic_query::IndexSignature {
                        key_type,
                        value_type,
                        readonly,
                        ..signature.clone()
                    }
                }));
            }
            signatures = mapped;
        }
        signatures
    }

    /// Source-side declaration identity carrier with Object body against
    /// a target-side Record-shaped Object.
    fn try_object_vs_record_relation(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        intersection_target_arm: bool,
    ) -> Option<RecordRelation> {
        let graph = self.graph();
        let source_data = graph.node_data(source)?;
        let identity = match &*source_data {
            SemanticNodeData::Opaque(QueryError::DeclPlaceholder {
                canonical_id,
                owner,
                name,
                whole_hash,
            }) => Some(DeclIdentity {
                canonical_id: canonical_id.clone(),
                owner: *owner,
                whole_hash: *whole_hash,
                decl_name: name.clone(),
            }),
            SemanticNodeData::DeclRef { identity } => Some(identity.clone()),
            SemanticNodeData::Object(_) => None,
            _ => return None,
        };
        drop(source_data);

        let target_record = self.record_target_shape(target)?;
        let transit = ProjectionReductionContext::structural_transit();
        let unwrapped = match identity {
            None => source,
            Some(identity) => match self.execute_type_node(SemanticQueryKey::Instantiate(
                crate::semantic_query::InstantiateKey::new(
                    self.type_slot_for(
                        identity.canonical_id.clone(),
                        identity.owner,
                        identity.decl_name.clone(),
                    ),
                    Arc::from(Vec::<SemanticNodeId>::new().into_boxed_slice()),
                    self.instantiate_context_for(&identity.canonical_id, transit),
                ),
            )) {
                QueryResult::Value(SemanticQueryOutput { value: id, .. }) => self
                    .evaluate_deferred_semantic_node_with_context(id, transit)
                    .into_active_query_build_node(self),
                _ => return Some(RecordRelation::Decided(RelationResult::Unknown)),
            },
        };
        let source_view = match graph.node_data(unwrapped).as_deref() {
            Some(SemanticNodeData::Object(view)) => view.clone(),
            _ => return None,
        };

        Some(match target_record {
            // A weak target takes no source sharing none of its properties,
            // checked on the whole target, never on one intersection arm.
            RecordTargetShape::LiteralKey(target_view)
                if !intersection_target_arm
                    && surface_is_weak(&target_view)
                    && self.weak_surfaces_reject(
                        unwrapped,
                        target,
                        std::slice::from_ref(&target_view),
                    ) =>
            {
                RecordRelation::Decided(RelationResult::NotAssignable)
            }
            RecordTargetShape::LiteralKey(target_view) => {
                RecordRelation::Objects(Box::new((source_view, target_view)))
            }
            RecordTargetShape::GenericKey {
                key_type,
                value_type,
            } => RecordRelation::Decided(self.relate_object_as_record(
                &source_view,
                key_type,
                value_type,
                bindings,
            )),
        })
    }

    /// Returns `Some(RecordTargetShape)` when `target` normalises to a
    /// Record-shaped `Object(SurfaceView)`.
    fn record_target_shape(&self, target: SemanticNodeId) -> Option<RecordTargetShape> {
        let graph = self.graph();
        let oracle_demand = ProjectionReductionContext::structural_transit_with_mode(
            crate::semantic_query::ProjectionMode::Navigate,
        );
        let mut normalised = self
            .evaluate_deferred_semantic_node_with_context(target, oracle_demand)
            .into_active_query_build_node(self);
        if let Some(SemanticNodeData::InstantiationRef { base, args }) =
            graph.node_data(normalised).as_deref()
        {
            let owner_canonical = base.canonical_id.clone();
            let slot = self.type_slot_for(
                base.canonical_id.clone(),
                base.owner,
                base.decl_name.clone(),
            );
            let args: Arc<[SemanticNodeId]> = Arc::from(
                args.iter()
                    .map(|arg| {
                        self.evaluate_deferred_semantic_node_with_context(*arg, oracle_demand)
                            .into_active_query_build_node(self)
                    })
                    .collect::<Vec<_>>()
                    .into_boxed_slice(),
            );
            if let QueryResult::Value(SemanticQueryOutput { value: id, .. }) = self
                .execute_type_node(SemanticQueryKey::Instantiate(
                    crate::semantic_query::InstantiateKey::new(
                        slot,
                        args,
                        self.instantiate_context_for(&owner_canonical, oracle_demand),
                    ),
                ))
            {
                normalised = self
                    .evaluate_deferred_semantic_node_with_context(id, oracle_demand)
                    .into_active_query_build_node(self);
            }
        }
        if let Some(SemanticNodeData::Mapped { mapper, .. }) =
            graph.node_data(normalised).as_deref()
        {
            if mapper.name_remap.is_none()
                && matches!(
                    mapper.optionality,
                    crate::semantic_query::OptionalityMod::Keep
                )
                && !self.subtree_references_node(mapper.value_expr, mapper.parameter_node)
            {
                let key_space = mapper.key_space;
                let value_type = mapper.value_expr;
                let key_type = self
                    .evaluate_deferred_semantic_node_with_context(key_space, oracle_demand)
                    .into_active_query_build_node(self);
                return Some(RecordTargetShape::GenericKey {
                    key_type,
                    value_type,
                });
            }
        }
        let data = graph.node_data(normalised)?;
        match &*data {
            SemanticNodeData::Object(view)
                if view.call_signatures.is_empty() && view.construct_signatures.is_empty() =>
            {
                let closed = view.closed();
                let members = closed.complete_members();
                if members.is_empty() && view.index_signatures.len() == 1 {
                    let ix = &view.index_signatures[0];
                    Some(RecordTargetShape::GenericKey {
                        key_type: ix.key_type,
                        value_type: ix.value_type,
                    })
                } else if !members.is_empty() && view.index_signatures.is_empty() {
                    Some(RecordTargetShape::LiteralKey(view.clone()))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// Relate an Object surface against a `Record<K, V>` target, as the
    /// checker relates it to the object it resolves to: each literal key of
    /// `K` is a required property the source must carry with a value
    /// related to `V`, and each index key — `string`, `number`, `symbol` or
    /// a template literal pattern — is an index signature valued `V`,
    /// related through the one index-signature rule
    /// ([`Self::relate_target_index_signature`]): only the source members
    /// that key applies to relate to `V`, so `{ count: number }` takes
    /// `Record<symbol, any>` and `{ [k: number]: string }` alike. A key that
    /// is neither leaves the relation unknown.
    fn relate_object_as_record(
        &self,
        source_view: &SurfaceView,
        key_type: SemanticNodeId,
        value_type: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        let graph = self.graph();
        let Some(keys) = self.relation_key_constituents(key_type) else {
            return RelationResult::Unknown;
        };
        let mut required_keys: Vec<crate::semantic_query::PropertyKey> = Vec::new();
        let mut index_keys: Vec<SemanticNodeId> = Vec::new();
        for key in keys {
            match graph.node_data(key).as_deref() {
                Some(SemanticNodeData::Literal(LiteralValue::String(s))) => {
                    required_keys.push(crate::semantic_query::PropertyKey::string_literal(
                        s.as_str(),
                    ));
                }
                Some(SemanticNodeData::Literal(LiteralValue::Number(n))) => {
                    required_keys.push(crate::semantic_query::PropertyKey::from_js_number(*n));
                }
                Some(
                    SemanticNodeData::Primitive(
                        PrimitiveKind::String | PrimitiveKind::Number | PrimitiveKind::Symbol,
                    )
                    | SemanticNodeData::TemplateLiteral { .. },
                ) => index_keys.push(key),
                _ => return RelationResult::Unknown,
            }
        }

        let mut acc = RelationResult::Assignable {
            bindings: Arc::from(Vec::new().into_boxed_slice()),
        };
        for key in required_keys {
            // `{ 1: V }` and `{ "1": V }` are one property: the key matches
            // whichever spelling the source authored.
            let member = match source_view.project_known_key(&key) {
                crate::semantic_query::SurfaceKeyProjection::Exact(member) => member,
                crate::semantic_query::SurfaceKeyProjection::AbsentProven => {
                    return RelationResult::NotAssignable;
                }
            };
            // The key is a required property, so a source member that may
            // be absent never satisfies it — the optional-to-required rule
            // of [`Self::relate_property_pair`].
            if member.optional && self.current_relation_kind() != RelationKind::Comparable {
                return RelationResult::NotAssignable;
            }
            let r =
                self.relate_member(member.value, value_type, bindings, InferPosition::Covariant);
            acc = result_and(acc, r);
            if matches!(acc, RelationResult::NotAssignable) {
                return RelationResult::NotAssignable;
            }
        }
        for key_type in index_keys {
            let index = crate::semantic_query::IndexSignature {
                key_type,
                value_type,
                readonly: false,
                key_name: None,
                spans: verter_type_expr::IndexSignatureSpans::default(),
                declaration_origin: None,
            };
            acc = result_and(
                acc,
                self.relate_target_index_signature(source_view, &index, bindings),
            );
            if matches!(acc, RelationResult::NotAssignable) {
                return RelationResult::NotAssignable;
            }
        }
        acc
    }

    // ──────────────────────────────────────────────────────────────────
    // Object / function structural predicates (the retired
    // `relation_predicates` recursion sites — now methods re-entering the
    // full-key authority)
    // ──────────────────────────────────────────────────────────────────

    /// The positions of a tuple in the checker's element vocabulary
    /// ([`TupleSlot`]): a rest element over an array is a rest position
    /// whose type argument is the array's element, any other rest element
    /// is variadic, and an optional element's type argument carries
    /// `undefined` under `strictNullChecks` as the checker's does.
    fn tuple_slots(&self, elements: &[crate::semantic_query::TupleElement]) -> Vec<TupleSlot> {
        let graph = self.graph();
        // The relation root's snapshot of the strict family, as every
        // other relation rule reads it.
        let strict = self
            .dispatch_txn
            .borrow()
            .relation
            .strict
            .unwrap_or(StrictFamilyConfig::TS_STRICT);
        let strict_null_checks = strict.strict_null_checks;
        let undefined = graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::Undefined));
        elements
            .iter()
            .map(|element| {
                if element.rest {
                    // A rest element names its array through any chain of
                    // aliases and declarations (`type R = number[]`,
                    // `[string, ...R]`).
                    let current = self
                        .settle_through_carriers(element.value)
                        .unwrap_or(element.value);
                    return match graph.node_data(current).as_deref() {
                        Some(SemanticNodeData::Array { element: inner, .. }) => TupleSlot {
                            kind: TupleSlotKind::Rest,
                            type_argument: *inner,
                            missing_removed: *inner,
                            value: element.value,
                        },
                        _ => TupleSlot {
                            kind: TupleSlotKind::Variadic,
                            type_argument: element.value,
                            missing_removed: element.value,
                            value: element.value,
                        },
                    };
                }
                if element.optional {
                    let type_argument = if strict_null_checks {
                        self.intern_normalized_union(
                            &[element.value, undefined],
                            verter_session_query::flow::policy::NullabilityPolicy::Strict,
                        )
                    } else {
                        element.value
                    };
                    let missing_removed = if strict.exact_optional_property_types {
                        element.value
                    } else {
                        type_argument
                    };
                    return TupleSlot {
                        kind: TupleSlotKind::Optional,
                        type_argument,
                        missing_removed,
                        value: element.value,
                    };
                }
                TupleSlot {
                    kind: TupleSlotKind::Required,
                    type_argument: element.value,
                    missing_removed: element.value,
                    value: element.value,
                }
            })
            .collect()
    }

    /// Relate the object surfaces `source` and `target` structurally — every
    /// required target member satisfied by a matching source member or an
    /// applicable source index signature — every read in place: an
    /// [`ObjectWalk`] driven where it stands.
    pub(super) fn relate_objects(
        &self,
        source: SurfaceView,
        target: SurfaceView,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        let mut walk = match self.begin_object_walk(source, target) {
            ControlFlow::Break(result) => return result,
            ControlFlow::Continue(walk) => walk,
        };
        match self.advance_object_walk(&mut walk, None, bindings, None) {
            Staged::Done(result) => result,
            Staged::Held(_) => unreachable!("an object walk driven in place makes no request"),
        }
    }

    /// The comparison of the object surfaces `source` and `target` as an
    /// owned computation, before its first property pair: `Break` is the
    /// verdict the subtype relations' object-literal check decided.
    fn begin_object_walk(
        &self,
        source: SurfaceView,
        target: SurfaceView,
    ) -> ControlFlow<RelationResult, ObjectWalk> {
        // The subtype relations admit into an object LITERAL's type no
        // source with a property the literal lacks, unless that property
        // is `undefined` (the checker's `propertiesRelatedTo`): nested
        // literals compare as the top-level ones do, so `{ o: { a: 1, b: 2
        // } }` is not below `{ o: { a: 1 } }`.
        if self.subtype_mode() && surface_is_object_literal(&target) {
            let target_keys = target.key_index();
            let lists_unknown = source.positive_members().iter().any(|member| {
                let Some(key) = member.key.cloned_known() else {
                    return false;
                };
                matches!(
                    target_keys.project_known_key(&key),
                    crate::semantic_query::SurfaceKeyProjection::AbsentProven
                ) && !matches!(
                    self.graph().node_data(member.value).as_deref(),
                    Some(SemanticNodeData::Primitive(PrimitiveKind::Undefined))
                )
            });
            if lists_unknown {
                return ControlFlow::Break(RelationResult::NotAssignable);
            }
        }
        ControlFlow::Continue(ObjectWalk {
            source,
            target,
            next: 0,
            acc: RelationResult::Assignable {
                bindings: Arc::from(Vec::new().into_boxed_slice()),
            },
            accessor_keys: FxHashSet::default(),
            held: None,
        })
    }

    /// Advance an object comparison: the property pair's sub-relation it
    /// stopped inside first, with `delivery`, then each target property
    /// left, then the index, call and construct signatures in place. With
    /// `stops` (a frame's need depth) a property pair's sub-relation that
    /// must wait on a read stops the walk at that property, its earlier
    /// properties' combined result kept; driven in place
    /// (`stops: None`), it never stops.
    fn advance_object_walk(
        &self,
        walk: &mut ObjectWalk,
        delivery: Option<HelperDelivery>,
        bindings: &mut Vec<InferBinding>,
        stops: Option<u32>,
    ) -> Staged<()> {
        let ObjectWalk {
            source,
            target,
            next,
            acc,
            accessor_keys,
            held,
        } = walk;
        let source = &*source;
        let target = &*target;
        let mut delivery = delivery;
        let closed_target = target.closed();
        // An accessor is ONE property on either side — its getter's return,
        // else its setter's parameter — related once per key, never as the
        // accessor functions.
        let graph = self.graph();
        // Each target property looks its key up on the source: through an
        // index of the source's keys, so the relation costs one lookup per
        // property rather than a scan of the source per property.
        let source_keys = source.key_index();
        let members = closed_target.complete_members();
        while let Some(t_prop) = members.get(*next) {
            let staged = if let Some(member) = held.take() {
                let depth = stops.expect("only a frame stops an object walk");
                self.advance_staged_member(member, delivery.take(), bindings, depth)
            } else {
                let Some(target_key) = t_prop.key.cloned_known() else {
                    return Staged::Done(RelationResult::Unknown);
                };
                let target_property;
                let t_prop = match t_prop.method_kind {
                    Some(
                        verter_type_expr::ObjectMethodKind::Get
                        | verter_type_expr::ObjectMethodKind::Set,
                    ) => {
                        if !accessor_keys.insert(target_key.clone()) {
                            *next += 1;
                            continue;
                        }
                        match target
                            .project_known_key_accessor(&target_key)
                            .and_then(|accessor| {
                                accessor.property_member(graph.store(), |signature| {
                                    self.materialize_returned_callable(signature)
                                })
                            }) {
                            Some(property) => {
                                target_property = property;
                                &target_property
                            }
                            // A private accessor is found only on a type that
                            // declares it, and relates only to that declaration.
                            None if t_prop.visibility
                                == verter_type_expr::MemberVisibility::Private =>
                            {
                                return Staged::Done(self.private_accessor_relation(
                                    source,
                                    &target_key,
                                    t_prop,
                                ));
                            }
                            None => return Staged::Done(RelationResult::Unknown),
                        }
                    }
                    _ => t_prop,
                };
                if let Some(accessor) = source_keys.project_known_key_accessor(&target_key) {
                    match accessor.property_member(graph.store(), |signature| {
                        self.materialize_returned_callable(signature)
                    }) {
                        Some(source_member) => {
                            self.relate_property_pair(&source_member, t_prop, bindings, stops)
                        }
                        None => Staged::Done(RelationResult::Unknown),
                    }
                } else {
                    match source_keys.project_known_key(&target_key) {
                        crate::semantic_query::SurfaceKeyProjection::Exact(source_member) => {
                            self.relate_property_pair(source_member, t_prop, bindings, stops)
                        }
                        // The subtype relations require every target property of a
                        // source that is not an object literal, the optional ones
                        // included, and no index signature stands in for it
                        // (the checker's `requireOptionalProperties`): `{ x: string }`
                        // is not a subtype of `{ x: string; y?: number }`.
                        crate::semantic_query::SurfaceKeyProjection::AbsentProven
                            if self.subtype_mode()
                                && !(t_prop.optional && surface_is_object_literal(source)) =>
                        {
                            Staged::Done(RelationResult::NotAssignable)
                        }
                        // A property the source does not declare: a required target
                        // property is unmatched, whatever index signature the source
                        // carries, and an optional one is satisfied without relating
                        // any index signature to it (the checker's
                        // `getUnmatchedProperty`: `{ [k: string]: string }` is not
                        // assignable to `{ a: string }`, and `{ [k: string]: number
                        // }` is assignable to `{ a?: string }`).
                        crate::semantic_query::SurfaceKeyProjection::AbsentProven => Staged::Done(
                            if let Some(apparent) = self.relate_apparent_function_member(
                                source,
                                &target_key,
                                t_prop,
                                bindings,
                            ) {
                                apparent
                            } else if let Some(apparent) =
                                self.relate_apparent_object_member(&target_key, t_prop, bindings)
                            {
                                apparent
                            } else if t_prop.optional {
                                assignable(bindings)
                            } else {
                                RelationResult::NotAssignable
                            },
                        ),
                    }
                }
            };
            let prop_result = match staged {
                Staged::Done(result) => result,
                Staged::Held(stop) => {
                    let (member, request) = *stop;
                    *held = Some(member);
                    return Staged::Held(Box::new(((), request)));
                }
            };
            *acc = result_and(std::mem::replace(acc, RelationResult::Unknown), prop_result);
            if matches!(acc, RelationResult::NotAssignable) {
                return Staged::Done(RelationResult::NotAssignable);
            }
            *next += 1;
        }
        let mut acc = std::mem::replace(acc, RelationResult::Unknown);
        for t_index in target.index_signatures.iter() {
            let index_result = self.relate_target_index_signature(source, t_index, bindings);
            acc = result_and(acc, index_result);
            if matches!(acc, RelationResult::NotAssignable) {
                return Staged::Done(RelationResult::NotAssignable);
            }
        }
        for t_sig in target.call_signatures.iter() {
            let signature_result =
                self.relate_signature_alternatives(&source.call_signatures, *t_sig, bindings);
            acc = result_and(acc, signature_result);
            if matches!(acc, RelationResult::NotAssignable) {
                return Staged::Done(RelationResult::NotAssignable);
            }
        }
        if !self.construct_visibilities_compatible(
            &source.construct_signatures,
            &target.construct_signatures,
        ) {
            return Staged::Done(RelationResult::NotAssignable);
        }
        for t_sig in target.construct_signatures.iter() {
            let signature_result =
                self.relate_signature_alternatives(&source.construct_signatures, *t_sig, bindings);
            acc = result_and(acc, signature_result);
            if matches!(acc, RelationResult::NotAssignable) {
                return Staged::Done(RelationResult::NotAssignable);
            }
        }
        Staged::Done(acc)
    }

    /// Resolve a member value that is a `RecursiveRef` control sentinel to
    /// its declaration surface through the SHARED dispatch
    /// (`execute(Instantiate)` on the `(declaration_origin, name)` slot —
    /// never a private resolution path). The unfolding cannot spiral: the
    /// resolved referent re-enters [`Self::execute_relate`], whose full
    /// identity is already in flight for a genuine cycle, so the reentry
    /// intercept turns the unfold into the coinductive back-edge
    /// (`Assumed`). An unresolvable referent keeps the sentinel (which
    /// stays `Unknown` — fail-closed, never a fabricated verdict).
    fn resolve_recursive_member_value(
        &self,
        value: SemanticNodeId,
        origin: Option<&verter_type_expr::OwnedStr>,
    ) -> SemanticNodeId {
        let graph = self.graph();
        let name = match graph.node_data(value).as_deref() {
            Some(SemanticNodeData::Opaque(QueryError::RecursiveRef { name, .. })) => name.clone(),
            _ => return value,
        };
        let Some(origin) = origin else {
            return value;
        };
        let transit = ProjectionReductionContext::structural_transit();
        match self.execute_type_node(SemanticQueryKey::Instantiate(
            crate::semantic_query::InstantiateKey::new(
                self.type_slot_for(
                    origin.clone(),
                    verter_type_expr::TopLevelOwnerId::ordinary_file(),
                    name,
                ),
                Arc::from(Vec::<SemanticNodeId>::new().into_boxed_slice()),
                self.instantiate_context_for(origin, transit),
            ),
        )) {
            QueryResult::Value(SemanticQueryOutput {
                value: resolved, ..
            }) => {
                let resolved = self
                    .evaluate_deferred_semantic_node_with_context(resolved, transit)
                    .into_active_query_build_node(self);
                match graph.node_data(resolved).as_deref() {
                    // A referent that failed to materialise keeps the
                    // sentinel (Unknown), never a half-resolved carrier.
                    Some(SemanticNodeData::Opaque(_)) | None => value,
                    _ => resolved,
                }
            }
            _ => value,
        }
    }

    /// Relate the property pair `source` to `target` of an object
    /// comparison: its gates and value preparation
    /// ([`Self::property_pair_values`]), then the values' sub-relation —
    /// in place, or with `stops` (a frame's need depth) staged on its own
    /// frame so it can stop at a read ([`Self::begin_staged_member`]).
    fn relate_property_pair(
        &self,
        source: &crate::semantic_query::SurfaceMember,
        target: &crate::semantic_query::SurfaceMember,
        bindings: &mut Vec<InferBinding>,
        stops: Option<u32>,
    ) -> Staged<Box<StagedMember>> {
        self.graph().record_relation_member_related();
        let (source_value, target_value) = match self.property_pair_values(source, target, bindings)
        {
            ControlFlow::Break(result) => return Staged::Done(result),
            ControlFlow::Continue(values) => values,
        };
        match stops {
            None => Staged::Done(self.relate_member(
                source_value,
                target_value,
                bindings,
                InferPosition::Covariant,
            )),
            Some(depth) => self.begin_staged_member(source_value, target_value, bindings, depth),
        }
    }

    /// A property pair's gates — accessibility, optionality, `readonly`
    /// under the strict subtype relation — and its values prepared for
    /// their sub-relation: a recursive reference rebound, an optional
    /// target's `undefined` added. `Break` is the result a gate or a
    /// target method's bivariant signature relation decided; `Continue`
    /// the values the pair's sub-relation relates covariantly.
    fn property_pair_values(
        &self,
        source: &crate::semantic_query::SurfaceMember,
        target: &crate::semantic_query::SurfaceMember,
        bindings: &mut Vec<InferBinding>,
    ) -> ControlFlow<RelationResult, (SemanticNodeId, SemanticNodeId)> {
        // A property `readonly` modifier is not part of assignability in
        // either direction: `{ readonly a: T }` and `{ a: T }` relate both
        // ways. The `readonly` gates that DO apply live on the array and
        // tuple arms (a readonly array / tuple is not assignable to a
        // mutable one) and on index signatures — distinct rules over
        // distinct carriers, not this member pair.
        //
        // Optional-to-required: a source member that may be ABSENT never
        // satisfies a required target member, whatever the value types and
        // under both `strictNullChecks` settings — only the comparable
        // relation skips the rule (the checker's `propertyRelatedTo`;
        // measured on 7.0.2: `{ a?: string }` is not assignable to
        // `{ a: string }`, `{ a: string | undefined }` or `{ a: any }`,
        // with `strictNullChecks` on or off). The strict subtype relation
        // also refuses a `readonly` member below a mutable one.
        if let Some(decided) = self.property_accessibility_relation(source, target) {
            return ControlFlow::Break(decided);
        }
        if !target.optional
            && source.optional
            && self.current_relation_kind() != RelationKind::Comparable
        {
            return ControlFlow::Break(RelationResult::NotAssignable);
        }
        if self.strict_subtype_mode() && source.readonly && !target.readonly {
            return ControlFlow::Break(RelationResult::NotAssignable);
        }
        // A `RecursiveRef` member value rebinds to its declaration surface
        // through the shared dispatch so a genuinely recursive type
        // re-enters the authority (the coinductive back-edge) instead of
        // dead-ending on the sentinel.
        let source_value =
            self.resolve_recursive_member_value(source.value, source.declaration_origin.as_ref());
        let target_value =
            self.resolve_recursive_member_value(target.value, target.declaration_origin.as_ref());
        // An optional target property's type includes `undefined` under
        // `strictNullChecks` (the checker's `addOptionality`), unless
        // `exactOptionalPropertyTypes` keeps it to the declared type:
        // `{ a: string | undefined }` fits `{ a?: string }`.
        let strict = self
            .dispatch_txn
            .borrow()
            .relation
            .strict
            .unwrap_or(StrictFamilyConfig::TS_STRICT);
        let target_value = if target.optional
            && strict.strict_null_checks
            && !strict.exact_optional_property_types
        {
            let undefined = self
                .graph()
                .intern_node(SemanticNodeData::Primitive(PrimitiveKind::Undefined));
            self.intern_normalized_union_or_intersection(&[target_value, undefined], true)
        } else {
            target_value
        };
        // A target METHOD relates its parameters bivariantly under
        // `strictFunctionTypes` too: the checker's `strictVariance` is
        // decided by the target signature's declaration kind, so a
        // function-typed property with a narrower parameter fits a method.
        if target.method_kind == Some(verter_type_expr::ObjectMethodKind::Method) {
            if let Some(result) =
                self.relate_method_signatures(source_value, target_value, bindings)
            {
                return ControlFlow::Break(result);
            }
        }
        ControlFlow::Continue((source_value, target_value))
    }

    /// Relate a member value to a target METHOD's value when both are one
    /// call signature: parameters bivariantly
    /// ([`Self::relate_function`]'s `method_target`). `None` for any other
    /// pair of values (an overload group, a carrier), which relates as any
    /// member does.
    fn relate_method_signatures(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult> {
        let is_signature = |node| {
            matches!(
                self.graph().node_data(node).as_deref(),
                Some(SemanticNodeData::Signature {
                    kind: crate::semantic_query::SignatureKind::Call,
                    ..
                })
            )
        };
        if !is_signature(source) || !is_signature(target) {
            return None;
        }
        let mut key = self.relation_sub_key(source, target);
        key.policy.variance = crate::semantic_query::VariancePolicy::DeclaredMethod;
        Some(self.relate_sub_key(key, self.relation_current_occurrence(), bindings))
    }

    /// A private accessor of the target with no readable value: a source
    /// without the member does not relate, and one with a member of
    /// another declaration does not either; any other pair is undecided.
    #[inline(never)]
    fn private_accessor_relation(
        &self,
        source: &SurfaceView,
        target_key: &crate::semantic_query::PropertyKey,
        target: &crate::semantic_query::SurfaceMember,
    ) -> RelationResult {
        match source.project_known_key(target_key) {
            crate::semantic_query::SurfaceKeyProjection::AbsentProven => {
                RelationResult::NotAssignable
            }
            crate::semantic_query::SurfaceKeyProjection::Exact(member) => {
                match self.property_accessibility_relation(member, target) {
                    Some(RelationResult::NotAssignable) => RelationResult::NotAssignable,
                    _ => RelationResult::Unknown,
                }
            }
        }
    }

    /// The accessibility half of the checker's `propertyRelatedTo`, decided
    /// before the property types: a `private` property on either side
    /// relates only to the same declaration; a `protected` target property
    /// only to a property declared in a class derived from the target
    /// property's declaring class (`isValidOverrideOf` — the same
    /// declaration included); a `protected` source property never to a
    /// public one. `None` when the pair passes and its types decide;
    /// `Unknown` when a declaration or a declaring class the rule needs is
    /// not read from the graph.
    fn property_accessibility_relation(
        &self,
        source: &crate::semantic_query::SurfaceMember,
        target: &crate::semantic_query::SurfaceMember,
    ) -> Option<RelationResult> {
        use verter_type_expr::MemberVisibility;
        let same_declaration = || -> Option<bool> {
            let (Some(source_span), Some(target_span)) =
                (source.spans.declaration, target.spans.declaration)
            else {
                return None;
            };
            let (Some(source_file), Some(target_file)) = (
                source.declaration_origin.as_deref(),
                target.declaration_origin.as_deref(),
            ) else {
                return None;
            };
            Some(source_file == target_file && source_span == target_span)
        };
        if source.visibility == MemberVisibility::Private
            || target.visibility == MemberVisibility::Private
        {
            return match same_declaration() {
                Some(true) => None,
                Some(false) => Some(RelationResult::NotAssignable),
                None => Some(RelationResult::Unknown),
            };
        }
        if target.visibility == MemberVisibility::Protected {
            if same_declaration() == Some(true) {
                return None;
            }
            let MemberOwner::Class(target_class) = self.member_owner(target) else {
                return Some(RelationResult::Unknown);
            };
            return match self.member_owner(source) {
                MemberOwner::NotAClass => Some(RelationResult::NotAssignable),
                MemberOwner::Undecided => Some(RelationResult::Unknown),
                MemberOwner::Class(source_class) => {
                    match self.class_derives_from(&source_class, &target_class) {
                        Some(true) => None,
                        Some(false) => Some(RelationResult::NotAssignable),
                        None => Some(RelationResult::Unknown),
                    }
                }
            };
        }
        if source.visibility == MemberVisibility::Protected {
            return Some(RelationResult::NotAssignable);
        }
        None
    }

    /// The accessibility of a property pair the comparable relation reads:
    /// comparability holds when either direction relates, so the pair
    /// proves the types disjoint (`NotAssignable`) only when
    /// [`Self::property_accessibility_relation`] refuses it both ways.
    /// `None` when a direction admits the pair and its types decide;
    /// `Unknown` when a direction is undecided and none admits it.
    fn comparable_property_accessibility(
        &self,
        a: &crate::semantic_query::SurfaceMember,
        b: &crate::semantic_query::SurfaceMember,
    ) -> Option<RelationResult> {
        let forward = self.property_accessibility_relation(a, b)?;
        let backward = self.property_accessibility_relation(b, a)?;
        Some(
            if matches!(forward, RelationResult::NotAssignable)
                && matches!(backward, RelationResult::NotAssignable)
            {
                RelationResult::NotAssignable
            } else {
                RelationResult::Unknown
            },
        )
    }

    /// The class that declares `member` — the class node whose body
    /// declares it directly, read from the file's syntactic class index —
    /// or no class when a file-scope interface or type alias declares it.
    /// A file-scope class is named by its declaration identity, which the
    /// class-heritage ancestry authority reads; any other class (a class
    /// expression, a class declared inside a body) by its node, with the
    /// class its `extends` clause names as the index resolved it. A member
    /// whose declaration neither reads is undecided.
    fn member_owner(&self, member: &crate::semantic_query::SurfaceMember) -> MemberOwner {
        use verter_session_query::declarations::TypeDeclKind;
        let (Some(span), Some(file)) =
            (member.spans.declaration, member.declaration_origin.as_ref())
        else {
            return MemberOwner::Undecided;
        };
        let Some((serve, source_demand)) = self.ctx.indexed_flow_source(file.as_ref()) else {
            return MemberOwner::Undecided;
        };
        let headers = &serve.indexed.shallow_state.headers;
        let Some(source_demand) = source_demand else {
            return MemberOwner::Undecided;
        };
        let index = source_demand.function_program_index();
        let classes = index.classes();
        if let Some(class) = classes.declaring_member(span) {
            return MemberOwner::Class(class_owner(
                file,
                serve.indexed.whole_hash,
                headers,
                class,
                classes.records().len(),
            ));
        }
        let within_a_type = headers.type_headers.iter().any(|(_, header)| {
            header.kind != TypeDeclKind::Class
                && header.span.start <= span.start
                && span.end <= header.span.end
        });
        if within_a_type {
            MemberOwner::NotAClass
        } else {
            MemberOwner::Undecided
        }
    }

    /// Whether the class `source` derives from the class `target`, the
    /// same class included — the checker's `isValidOverrideOf` over the
    /// members' declaring classes. A file-scope class reads its transitive
    /// ancestry from the class-heritage ancestry authority, whose decided
    /// chain names file-scope classes only; a class with no `extends`
    /// clause derives from itself alone. `None` when the chain is not
    /// decided, or when a class other than a file-scope one has a
    /// heritage clause.
    ///
    /// The ancestry walk reads each declaration file through an accessor
    /// that records no fact of its own, so the files it observed join the
    /// relation build's self-roots here: an edit to an ancestor's file
    /// retracts the answer.
    fn class_derives_from(&self, source: &ClassOwner, target: &ClassOwner) -> Option<bool> {
        let target_link = target.links.first()?;
        let mut undecided = false;
        for link in &source.links {
            if link.same_class(target_link) {
                return Some(true);
            }
            if let ClassLink::Declared(identity) = link {
                let ancestry = self.class_heritage_ancestry(identity);
                self.deposit_operand_self_roots(&ancestry.observed);
                if let ClassLink::Declared(target) = target_link {
                    if ancestry
                        .ancestors
                        .iter()
                        .any(|ancestor| super::build::same_class_identity(ancestor, target))
                    {
                        return Some(true);
                    }
                }
                undecided |= !ancestry.decided;
            }
        }
        match source.end {
            ChainEnd::Unresolved => None,
            ChainEnd::Closed => (!undecided).then_some(false),
        }
    }

    /// A property the source declares through its apparent `Function` type
    /// — an object with call or construct signatures reads the members the
    /// checker's `getPropertyOfType` adds after its own (`Function`'s
    /// `prototype: any`, `length`, `name`, …; `(new () => Foo) extends {
    /// prototype: Bar }` holds). `None` when the source has no signature or
    /// its apparent type does not declare the key.
    fn relate_apparent_function_member(
        &self,
        source: &SurfaceView,
        key: &crate::semantic_query::PropertyKey,
        target: &crate::semantic_query::SurfaceMember,
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult> {
        if source.call_signatures.is_empty() && source.construct_signatures.is_empty() {
            return None;
        }
        let node = self
            .graph()
            .intern_node(SemanticNodeData::Object(source.clone()));
        let value = self.apparent_function_member_value(node, key)?;
        Some(self.relate_member(value, target.value, bindings, InferPosition::Covariant))
    }

    /// A property an object type does not declare, read off the global
    /// `Object` interface its apparent type carries — the members the
    /// checker's `getPropertyOfType` adds after an object type's own
    /// (`{}` is below `Object`: `toString`, `valueOf`, …). `None` when the
    /// project's `Object` does not declare the key or does not settle.
    fn relate_apparent_object_member(
        &self,
        key: &crate::semantic_query::PropertyKey,
        target: &crate::semantic_query::SurfaceMember,
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult> {
        let canonical = self
            .wrapper_demand_canonical()
            .or_else(|| target.declaration_origin.clone())?;
        let super::apparent_type::GlobalWrapper::Surface(surface) =
            self.global_wrapper_surface("Object", &[], canonical.as_ref())
        else {
            return None;
        };
        let value = match &*self.graph().node_data(surface)? {
            SemanticNodeData::Object(view) => match view.project_known_key(key) {
                crate::semantic_query::SurfaceKeyProjection::Exact(member) => member.value,
                crate::semantic_query::SurfaceKeyProjection::AbsentProven => return None,
            },
            _ => return None,
        };
        Some(self.relate_member(value, target.value, bindings, InferPosition::Covariant))
    }

    /// The type of the member `key` the apparent `Function` type of the
    /// callable `node` declares, `None` when it declares none or the
    /// apparent type does not settle.
    fn apparent_function_member_value(
        &self,
        node: SemanticNodeId,
        key: &crate::semantic_query::PropertyKey,
    ) -> Option<SemanticNodeId> {
        // A rootless callable (a function type written in a type position)
        // reads the apparent type of the project the relation is asked in.
        let apparent = match self.apparent_type_of(node) {
            Some(apparent) => apparent,
            None => {
                let demand = self.wrapper_demand_canonical()?;
                let _scope =
                    super::LexicalDemandScopeGuard::push(&self.lexical_demand_scope, demand);
                self.apparent_type_of(node)?
            }
        };
        let SemanticNodeData::Object(view) = &*self.graph().node_data(apparent)? else {
            return None;
        };
        match view.project_known_key(key) {
            crate::semantic_query::SurfaceKeyProjection::Exact(member) => Some(member.value),
            crate::semantic_query::SurfaceKeyProjection::AbsentProven => None,
        }
    }

    /// Whether an index signature keyed by `key_type` applies to the
    /// property `key` (`isApplicableIndexType`): the key kinds
    /// [`index_signature_applies_to_property`] reads, and a template
    /// literal pattern the property's name matches (the name `data-x`
    /// matches the pattern `data-${string}`), alone or in a union.
    pub(super) fn index_key_applies_to_property(
        &self,
        key_type: SemanticNodeId,
        key: &crate::semantic_query::PropertyKey,
    ) -> bool {
        let graph = self.graph();
        if index_signature_applies_to_property(graph.store(), key_type, key) {
            return true;
        }
        let name = match key {
            crate::semantic_query::PropertyKey::String(name) => name.to_string(),
            crate::semantic_query::PropertyKey::Number(number) => number.to_string(),
            crate::semantic_query::PropertyKey::UniqueSymbol(_) => return false,
        };
        let is_template = |node: &SemanticNodeId| {
            matches!(
                graph.node_data(*node).as_deref(),
                Some(SemanticNodeData::TemplateLiteral { .. })
            )
        };
        let patterns: Vec<SemanticNodeId> = match graph.node_data(key_type).as_deref() {
            Some(SemanticNodeData::TemplateLiteral { .. }) => vec![key_type],
            Some(SemanticNodeData::Union(members)) => members
                .members_arc()
                .iter()
                .copied()
                .filter(is_template)
                .collect(),
            _ => Vec::new(),
        };
        if patterns.is_empty() {
            return false;
        }
        let literal = graph.intern_node(SemanticNodeData::Literal(LiteralValue::String(name)));
        patterns
            .into_iter()
            .any(|pattern| self.template_pattern_accepts(literal, pattern) == Some(true))
    }

    pub(super) fn relate_target_index_signature(
        &self,
        source: &SurfaceView,
        target_index: &crate::semantic_query::IndexSignature,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        let graph = self.graph();
        // The strict subtype relation infers no index signature for a
        // source that declares none, an object literal's own type aside
        // (the checker's `typeRelatedToIndexInfo`): `{ x: string }` is not
        // below `{ [k: string]: string }`.
        if self.strict_subtype_mode()
            && !surface_is_object_literal(source)
            && !source.index_signatures.iter().any(|s_index| {
                index_domains_overlap(graph.store(), s_index.key_type, target_index.key_type)
            })
        {
            return RelationResult::NotAssignable;
        }
        let mut acc = RelationResult::Assignable {
            bindings: Arc::from(Vec::new().into_boxed_slice()),
        };
        for s_index in source.index_signatures.iter() {
            if !index_domains_overlap(graph.store(), s_index.key_type, target_index.key_type) {
                continue;
            }
            let r = self.relate_member(
                s_index.value_type,
                target_index.value_type,
                bindings,
                InferPosition::Covariant,
            );
            acc = result_and(acc, r);
            if matches!(acc, RelationResult::NotAssignable) {
                return RelationResult::NotAssignable;
            }
        }
        for prop in source.positive_members().iter() {
            let Some(property_key) = prop.key.cloned_known() else {
                return RelationResult::Unknown;
            };
            if !self.index_key_applies_to_property(target_index.key_type, &property_key) {
                continue;
            }
            let r = self.relate_member(
                prop.value,
                target_index.value_type,
                bindings,
                InferPosition::Covariant,
            );
            acc = result_and(acc, r);
            if matches!(acc, RelationResult::NotAssignable) {
                return RelationResult::NotAssignable;
            }
        }
        if source.has_known_index_signature() && source.index_signatures.is_empty() {
            RelationResult::Unknown
        } else {
            acc
        }
    }

    fn current_relation_kind(&self) -> crate::semantic_query::RelationKind {
        self.dispatch_txn
            .borrow()
            .reentry()
            .nearest_relate()
            .map(|(key, _)| key.relation)
            .unwrap_or(crate::semantic_query::RelationKind::Assignable)
    }

    fn subtype_mode(&self) -> bool {
        matches!(
            self.current_relation_kind(),
            crate::semantic_query::RelationKind::Subtype
                | crate::semantic_query::RelationKind::StrictSubtype
        )
    }

    /// Whether the relation being decided is the checker's STRICT subtype
    /// relation — the one its union subtype reduction asks
    /// (`isTypeStrictSubtypeOf`). Beyond the subtype rules it refuses
    /// `any` below `unknown`, a `readonly` property below a mutable one,
    /// and a signature taking more parameters than its target.
    fn strict_subtype_mode(&self) -> bool {
        self.current_relation_kind() == crate::semantic_query::RelationKind::StrictSubtype
    }

    /// Relate two [`SemanticNodeData::Signature`] shells. The parameter
    /// positions and the arity verdict are the checker's
    /// `compareSignaturesRelated` read through the ONE positional model
    /// ([`Self::signature_comparison_plan`]): a rest parameter supplies its
    /// element at every position past the fixed ones, and a target with a
    /// rest accepts any source arity. Under the strict subtype relation the
    /// arity is the checker's `StrictArity`: below a target without a rest,
    /// a source with a rest or with more parameters is never a subtype —
    /// `(s?: string) => number` is not below `() => number`. Parameter
    /// variance follows the key's policy (RI-10 behavioral branch):
    /// strictly contravariant under `strictFunctionTypes`, bivariant
    /// otherwise (either direction suffices per parameter pair); the
    /// return is covariant. A `method_target` — a target signature declared
    /// as a method — relates its parameters bivariantly whatever
    /// `strictFunctionTypes` says (the checker's `strictVariance` excludes
    /// method declarations). Subtype never uses the bivariant shortcut. A
    /// comparison whose positions do not settle is unknown, never a guess.
    ///
    /// A target carrying a TYPE predicate (`x is T` / `this is T`) relates
    /// predicates instead of returns, as TypeScript's
    /// `compareSignaturesRelated` does: a source without a predicate never
    /// satisfies it (a `boolean`-returning function is not a type guard),
    /// and a source predicate must be of the same kind about the same
    /// parameter with a related target type. Measured on 7.0.2:
    /// `((x: unknown) => boolean) extends ((x: unknown) => x is string)`
    /// is false, `((x: unknown) => x is string) extends ((x: unknown) =>
    /// x is string | number)` is true, a predicate about another
    /// parameter or an assertion source is false.
    pub(super) fn relate_function(
        &self,
        source: SemanticNodeId,
        source_result: FunctionResult,
        target: SemanticNodeId,
        target_result: FunctionResult,
        kind: crate::semantic_query::SignatureKind,
        method_target: bool,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        let method_target = method_target
            || self
                .dispatch_txn
                .borrow()
                .reentry()
                .nearest_relate()
                .is_some_and(|(key, _)| {
                    key.policy.variance == crate::semantic_query::VariancePolicy::DeclaredMethod
                });
        let mode = if method_target {
            SignatureCheckMode::Method
        } else {
            SignatureCheckMode::Ordinary
        };
        self.relate_signatures_in_mode(
            source,
            source_result,
            target,
            target_result,
            kind,
            mode,
            bindings,
        )
    }

    /// [`Self::relate_function`] under the check `mode`. A callback
    /// relation ([`SignatureCheckMode::Callback`]) runs inside its enclosing
    /// signature's relation frame, so its positions read the enclosing
    /// occurrence across both parameter flips: its parameters
    /// [`InferPosition::CallbackParam`], its return
    /// [`InferPosition::ContravariantParam`].
    #[allow(clippy::too_many_arguments)]
    fn relate_signatures_in_mode(
        &self,
        source: SemanticNodeId,
        source_result: FunctionResult,
        target: SemanticNodeId,
        target_result: FunctionResult,
        kind: crate::semantic_query::SignatureKind,
        mode: SignatureCheckMode,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        let candidates_only = self.relation_session_reads_candidates_only();
        let Ok(plan) =
            self.signature_comparison_plan(source, target, kind, self.strict_subtype_mode())
        else {
            return RelationResult::Unknown;
        };
        let callback = matches!(mode, SignatureCheckMode::Callback { .. });
        // A method parameter keeps its candidates covariant however deep the
        // inference reaches into it (the checker's sticky `bivariant`).
        let (parameter_position, return_position) = match mode {
            SignatureCheckMode::Callback { .. } => (
                InferPosition::CallbackParam,
                InferPosition::ContravariantParam,
            ),
            SignatureCheckMode::Method => (InferPosition::BivariantParam, InferPosition::Return),
            SignatureCheckMode::Ordinary => {
                (InferPosition::ContravariantParam, InferPosition::Return)
            }
        };
        // The checker instantiates a rest parameter's type with its
        // unreliable-marker reporter (`compareSignaturesRelated`).
        if [source, target]
            .into_iter()
            .any(|signature| self.signature_rest_holds_variance_marker(signature))
        {
            self.note_relation_unreliable();
        }
        if let (Some(src_this), Some(tgt_this)) = (plan.source_receiver, plan.target_receiver) {
            let this_rel = self.relate_member(tgt_this, src_this, bindings, parameter_position);
            if !candidates_only && matches!(this_rel, RelationResult::NotAssignable) {
                return RelationResult::NotAssignable;
            }
        }
        // A source that demands more arguments than a rest-less target can
        // supply rejects unconditionally.
        if !candidates_only && plan.source_has_more_parameters {
            return RelationResult::NotAssignable;
        }
        // The checker's `strictVariance`: a callback relation and a method
        // target are never strict, and only an ordinary relation reads
        // `strictFunctionTypes`.
        let strict_variance = match mode {
            SignatureCheckMode::Ordinary => {
                let txn = self.dispatch_txn.borrow();
                txn.relation
                    .strict
                    .unwrap_or(StrictFamilyConfig::TS_STRICT)
                    .strict_function_types
            }
            SignatureCheckMode::Method | SignatureCheckMode::Callback { .. } => false,
        };
        // A callback's own parameters relate strictly contravariantly.
        let bivariant = !strict_variance && !callback;
        let mut acc = RelationResult::Assignable {
            bindings: Arc::from(Vec::new().into_boxed_slice()),
        };
        // Inferring through a target whose rest parameter reads what the
        // session infers (`(...args: A) => R`, `(...args: [...A, ...B]) =>
        // R`) reads the source's parameters from that position on as one
        // labelled tuple, the checker's `applyToParameterTypes`; the
        // positions before it pair up as usual.
        let rest_inference = self.inferred_rest_parameters(source, target);
        let mut positions = plan.positions;
        if let Some((fixed, _, _)) = rest_inference {
            positions.truncate(fixed);
        }
        for (s_param, t_param) in positions {
            // Two callback parameters relate as the checker's
            // `compareSignaturesRelated` relates them: the target's callback
            // to the source's, its parameters strictly contravariant. A
            // callback's parameters are output positions, so a method does
            // not make them bivariant: `then(f: (v: T) => void)` is
            // covariant in `T`. Without `strictVariance` its return relates
            // in either direction: `add(cb: () => T)` is bivariant in `T`.
            // Inference reads no callback check: it infers from the two
            // parameter types whole (`inferFromSignatures`).
            if let Some((target_callback, source_callback)) = (!callback && !candidates_only)
                .then(|| self.callback_parameter_pair(s_param, t_param))
                .flatten()
            {
                let related = self.relate_callback_signatures(
                    target_callback,
                    source_callback,
                    !strict_variance,
                    parameter_position,
                    bindings,
                );
                acc = result_and(acc, related);
                if matches!(acc, RelationResult::NotAssignable) {
                    return RelationResult::NotAssignable;
                }
                continue;
            }
            // Contravariant: target param ≤ source param. Under the
            // bivariant regime either direction discharges the pair.
            let checkpoint = self.relation_session_checkpoint();
            let bindings_len = bindings.len();
            let contravariant = self.relate_member(t_param, s_param, bindings, parameter_position);
            let pair = if !candidates_only
                && bivariant
                && !matches!(contravariant, RelationResult::Assignable { .. })
            {
                self.relation_session_rollback(&checkpoint);
                bindings.truncate(bindings_len);
                let fallback_checkpoint = self.relation_session_checkpoint();
                let fallback_bindings_len = bindings.len();
                let fallback =
                    self.relate_member(s_param, t_param, bindings, InferPosition::Covariant);
                if !matches!(fallback, RelationResult::Assignable { .. }) {
                    self.relation_session_rollback(&fallback_checkpoint);
                    bindings.truncate(fallback_bindings_len);
                }
                result_or(contravariant, fallback)
            } else {
                contravariant
            };
            acc = result_and(acc, pair);
            if !candidates_only && matches!(acc, RelationResult::NotAssignable) {
                return RelationResult::NotAssignable;
            }
        }
        if let Some((_, target_rest, source_rest)) = rest_inference {
            let rest = self.relate_member(target_rest, source_rest, bindings, parameter_position);
            acc = result_and(acc, rest);
            if !candidates_only && matches!(acc, RelationResult::NotAssignable) {
                return RelationResult::NotAssignable;
            }
        }
        // The checker's `compareSignaturesRelated`: a target whose result is
        // exactly `void` or `any` accepts any source result, so neither the
        // source's return nor its type predicate is compared — `() => number`
        // is assignable to `() => void`, and a plain `boolean` function to an
        // assertion signature. The parameters above still are.
        if !candidates_only && self.signature_result_accepts_any(target_result.return_type) {
            return acc;
        }
        if let Some(target_predicate) = target_result
            .predicate
            .filter(|predicate| !predicate.asserts)
        {
            let related = match source_result.predicate {
                Some(source_predicate)
                    if !source_predicate.asserts
                        && source_predicate.subject == target_predicate.subject =>
                {
                    match (source_predicate.ty, target_predicate.ty) {
                        (Some(source_ty), Some(target_ty)) => {
                            self.relate_member(source_ty, target_ty, bindings, return_position)
                        }
                        _ => RelationResult::NotAssignable,
                    }
                }
                _ => RelationResult::NotAssignable,
            };
            return result_and(acc, related);
        }
        // Covariant return; a bivariant callback's either way round, the
        // target's return to the source's first (`BivariantCallback`): which
        // way is tried first decides which instances an inference walk below
        // meets first.
        let bivariant = !candidates_only
            && mode
                == (SignatureCheckMode::Callback {
                    bivariant_return: true,
                });
        let checkpoint = self.relation_session_checkpoint();
        let bindings_len = bindings.len();
        if bivariant {
            let reversed = self.relate_member(
                target_result.return_type,
                source_result.return_type,
                bindings,
                parameter_position,
            );
            if matches!(reversed, RelationResult::Assignable { .. }) {
                return result_and(acc, reversed);
            }
            self.relation_session_rollback(&checkpoint);
            bindings.truncate(bindings_len);
            let covariant = self.relate_member(
                source_result.return_type,
                target_result.return_type,
                bindings,
                return_position,
            );
            if !matches!(covariant, RelationResult::Assignable { .. }) {
                self.relation_session_rollback(&checkpoint);
                bindings.truncate(bindings_len);
            }
            return result_and(acc, result_or(reversed, covariant));
        }
        let covariant = self.relate_member(
            source_result.return_type,
            target_result.return_type,
            bindings,
            return_position,
        );
        result_and(acc, covariant)
    }

    /// Relate the target's callback `target_callback` to the source's
    /// `source_callback` (both one non-generic call signature without a
    /// predicate, [`Self::callback_parameter_pair`]) as the checker's
    /// `compareSignaturesRelated` does under `StrictCallback` or, with
    /// `bivariant_return`, `BivariantCallback`.
    ///
    /// Under `strictFunctionTypes` a return that is not bivariant makes the
    /// pair's own relation — a memoized frame relating the parameters
    /// strictly and the return covariantly — that verdict. A bivariant
    /// return relates in the callback mode, the target's return to the
    /// source's first, in the checker's order. `position` is the enclosing
    /// signature's parameter position, which a method target keeps
    /// bivariant for inference.
    fn relate_callback_signatures(
        &self,
        target_callback: SemanticNodeId,
        source_callback: SemanticNodeId,
        bivariant_return: bool,
        position: InferPosition,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        let strict_function_types = {
            let txn = self.dispatch_txn.borrow();
            txn.relation
                .strict
                .unwrap_or(StrictFamilyConfig::TS_STRICT)
                .strict_function_types
        };
        if strict_function_types && !bivariant_return {
            return self.relate_member(target_callback, source_callback, bindings, position);
        }
        let result_of = |node: SemanticNodeId| match self.graph().node_data(node).as_deref() {
            Some(SemanticNodeData::Signature {
                return_type,
                predicate,
                ..
            }) => Some(FunctionResult {
                return_type: *return_type,
                predicate: *predicate,
            }),
            _ => None,
        };
        let (Some(target_result), Some(source_result)) =
            (result_of(target_callback), result_of(source_callback))
        else {
            return RelationResult::Unknown;
        };
        self.relate_signatures_in_mode(
            target_callback,
            target_result,
            source_callback,
            source_result,
            crate::semantic_query::SignatureKind::Call,
            SignatureCheckMode::Callback { bivariant_return },
            bindings,
        )
    }

    /// `(target callback, source callback)` when the parameter types
    /// `source` and `target` of one position are both callbacks, as the
    /// checker's `compareSignaturesRelated` finds them: each, `null` and
    /// `undefined` aside, a function type of one non-generic call signature
    /// without a type predicate, and the two nullable alike — under
    /// `strictNullChecks`; without it neither `null` nor `undefined` is a
    /// member of a type. `None` for any other pair.
    fn callback_parameter_pair(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<(SemanticNodeId, SemanticNodeId)> {
        let (source_callback, source_nullable) = self.single_callback_signature(source)?;
        let (target_callback, target_nullable) = self.single_callback_signature(target)?;
        let strict_null_checks = self
            .dispatch_txn
            .borrow()
            .relation
            .strict
            .unwrap_or(StrictFamilyConfig::TS_STRICT)
            .strict_null_checks;
        (source_nullable == target_nullable || !strict_null_checks)
            .then_some((target_callback, source_callback))
    }

    /// The one call signature of a callback parameter type, and whether the
    /// type holds `undefined` and `null` (the checker's `getSingleCallSignature`
    /// over `getNonNullableType`): a non-generic call signature without a
    /// type predicate, written alone or as an object type with nothing else.
    fn single_callback_signature(
        &self,
        node: SemanticNodeId,
    ) -> Option<(SemanticNodeId, (bool, bool))> {
        let graph = self.graph();
        let (mut undefined, mut null) = (false, false);
        let arms: Vec<SemanticNodeId> = match graph.node_data(node)?.as_ref() {
            SemanticNodeData::Union(members) => members.iter().copied().collect(),
            _ => vec![node],
        };
        let mut callable = None;
        for arm in arms {
            match graph.node_data(arm)?.as_ref() {
                SemanticNodeData::Primitive(PrimitiveKind::Undefined) => undefined = true,
                SemanticNodeData::Primitive(PrimitiveKind::Null) => null = true,
                _ if callable.is_none() => callable = Some(arm),
                _ => return None,
            }
        }
        let callable = callable?;
        let signature = match graph.node_data(callable)?.as_ref() {
            SemanticNodeData::Signature { .. } => callable,
            SemanticNodeData::Object(view)
                if view.closed().is_empty()
                    && view.construct_signatures.is_empty()
                    && view.index_signatures.is_empty() =>
            {
                match view.call_signatures.as_ref() {
                    [signature] => *signature,
                    _ => return None,
                }
            }
            _ => return None,
        };
        match graph.node_data(signature)?.as_ref() {
            SemanticNodeData::Signature {
                kind: crate::semantic_query::SignatureKind::Call,
                type_parameters,
                predicate: None,
                ..
            } if type_parameters.is_empty() => Some((signature, (undefined, null))),
            _ => None,
        }
    }

    /// When the active session infers through `target`'s rest parameter —
    /// its type a type parameter the session infers, or a tuple of such
    /// variadic elements — the rest's position, its type, and `source`'s
    /// parameters from that position on as one labelled tuple. `None` for
    /// every other pair, including a source whose own rest parameter sits
    /// before that position.
    fn inferred_rest_parameters(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<(usize, SemanticNodeId, SemanticNodeId)> {
        let graph = self.graph();
        let inferred = |node: SemanticNodeId| {
            matches!(
                graph.node_data(node).as_deref(),
                Some(SemanticNodeData::TypeParam { .. } | SemanticNodeData::Infer { .. })
            ) && self
                .dispatch_txn
                .borrow()
                .active_session()
                .is_some_and(|session| session.infers(node))
        };
        let (fixed, rest_type) = {
            let data = graph.node_data(target)?;
            let SemanticNodeData::Signature { params, .. } = data.as_ref() else {
                return None;
            };
            let (_, ordinary) = crate::semantic_query::split_this_receiver(params);
            let (rest, before) = ordinary.split_last()?;
            if !rest.rest {
                return None;
            }
            (before.len(), rest.ty)
        };
        let reads_inference = inferred(rest_type)
            || matches!(
                graph.node_data(rest_type).as_deref(),
                Some(SemanticNodeData::Tuple { elements, .. })
                    if elements.iter().any(|element| element.rest && inferred(element.value))
            );
        if !reads_inference {
            return None;
        }
        {
            let data = graph.node_data(source)?;
            let SemanticNodeData::Signature { params, .. } = data.as_ref() else {
                return None;
            };
            let (_, ordinary) = crate::semantic_query::split_this_receiver(params);
            if ordinary.iter().take(fixed).any(|param| param.rest) {
                return None;
            }
        }
        let source_rest = self.intern_function_params_tuple_from(source, fixed)?;
        Some((fixed, rest_type, source_rest))
    }

    /// Whether a target signature's result is exactly the checker's `void`
    /// or `any` — the two results `compareSignaturesRelated` accepts any
    /// source result against. Transparent aliases and declaration carriers
    /// are followed (`type V = void` is `void` itself); a union such as
    /// `void | undefined` is not `void`, and a carrier that cannot be
    /// resolved is not assumed to be.
    fn signature_result_accepts_any(&self, result: SemanticNodeId) -> bool {
        self.resolves_to_primitive(result, |kind| {
            matches!(kind, PrimitiveKind::Void | PrimitiveKind::Any)
        })
    }

    /// Whether `node` is a primitive `accept` admits once transparent
    /// aliases and declaration carriers are followed, as the checker reads a
    /// type's flags: `type V = void` is `void` itself, a union containing
    /// one is not, and a carrier that cannot be resolved is not assumed to be.
    ///
    /// The chain is followed to its end, however long: it ends at a node it
    /// passed (a cycle matches nothing), and a carrier read the connected
    /// ledger refuses resolves nothing.
    pub(super) fn resolves_to_primitive(
        &self,
        node: SemanticNodeId,
        accept: impl Fn(PrimitiveKind) -> bool,
    ) -> bool {
        let mut current = node;
        let mut passed = FxHashSet::default();
        while passed.insert(current) {
            // The node read ends here, before any carrier resolution runs.
            let alias_target = match self.graph().node_data(current).as_deref() {
                Some(SemanticNodeData::Primitive(kind)) => return accept(*kind),
                Some(SemanticNodeData::Alias(inner)) => Some(*inner),
                Some(
                    SemanticNodeData::DeclRef { .. } | SemanticNodeData::InstantiationRef { .. },
                ) => None,
                _ => return false,
            };
            current = match alias_target {
                Some(inner) => inner,
                None => match self.unwrap_identity_carrier_one_step(current) {
                    IdentityCarrierUnwrap::Concrete(next) => next,
                    IdentityCarrierUnwrap::Unresolvable => return false,
                },
            };
        }
        false
    }

    /// Relate a function source against an object target carrying call
    /// signatures.
    /// A DIRECT signature source against an Object target: a bare signature
    /// declares no member of its own, so a required target member relates
    /// to the member its apparent `Function` type declares (`prototype:
    /// any`, `length`, …) or rejects, and every target signature bucket
    /// must be satisfied by the source's single matching-kind signature — a
    /// bucket of the OTHER kind is unmet.
    fn relate_signature_source_to_object(
        &self,
        source_sig: SemanticNodeId,
        source_kind: crate::semantic_query::SignatureKind,
        target: &SurfaceView,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        // A function type has no implicit index signature
        // (`isObjectTypeWithInferableIndex` excludes a type with call or
        // construct signatures): only an index signature of type `any`
        // takes it.
        if target.index_signatures.iter().any(|index| {
            !matches!(
                self.graph().node_data(index.value_type).as_deref(),
                Some(SemanticNodeData::Primitive(PrimitiveKind::Any))
            )
        }) {
            return RelationResult::NotAssignable;
        }
        let mut acc = RelationResult::Assignable {
            bindings: Arc::from(Vec::new().into_boxed_slice()),
        };
        for m in target.positive_members().iter() {
            if m.optional {
                continue;
            }
            let value = m
                .key
                .cloned_known()
                .and_then(|key| self.apparent_function_member_value(source_sig, &key));
            let Some(value) = value else {
                return RelationResult::NotAssignable;
            };
            let r = self.relate_member(value, m.value, bindings, InferPosition::Covariant);
            acc = result_and(acc, r);
            if matches!(acc, RelationResult::NotAssignable) {
                return RelationResult::NotAssignable;
            }
        }
        for (bucket_kind, bucket) in [
            (
                crate::semantic_query::SignatureKind::Call,
                &target.call_signatures,
            ),
            (
                crate::semantic_query::SignatureKind::Construct,
                &target.construct_signatures,
            ),
        ] {
            for t_sig in bucket.iter() {
                if bucket_kind != source_kind {
                    return RelationResult::NotAssignable;
                }
                let r = self.relate_member(source_sig, *t_sig, bindings, InferPosition::Covariant);
                acc = result_and(acc, r);
                if matches!(acc, RelationResult::NotAssignable) {
                    return RelationResult::NotAssignable;
                }
            }
        }
        acc
    }

    /// The checker's `constructorVisibilitiesAreCompatible` over the FIRST
    /// construct signature of each side: a private target accepts every
    /// source, a protected target a public or protected one, and a public
    /// target only a public one. A side with no signature, or whose first
    /// signature has no declaration, is compatible.
    fn construct_visibilities_compatible(
        &self,
        source: &[SemanticNodeId],
        target: &[SemanticNodeId],
    ) -> bool {
        use verter_type_expr::MemberVisibility::{Private, Protected, Public};
        let (Some(source), Some(target)) = (source.first(), target.first()) else {
            return true;
        };
        match (
            self.construct_signature_visibility(*source),
            self.construct_signature_visibility(*target),
        ) {
            (Some(source), Some(target)) => match (source, target) {
                (_, Private) | (Public | Protected, Protected) | (Public, Public) => true,
                (Private, Protected) | (Protected | Private, Public) => false,
            },
            _ => true,
        }
    }

    /// Whether `signature` is an ABSTRACT construct signature (the
    /// checker's `SignatureFlags.Abstract`).
    pub(super) fn signature_is_abstract(&self, signature: SemanticNodeId) -> bool {
        matches!(
            self.graph().node_data(signature).as_deref(),
            Some(SemanticNodeData::Signature {
                is_abstract: true,
                ..
            })
        )
    }

    /// The accessibility of a construct signature's DECLARATION, `None`
    /// when it has none. A class's own construct signature (no authored
    /// return annotation, returning the class's instance) is its first
    /// constructor's; a class that declares no constructor carries its
    /// base's construct signatures, declaration included
    /// (`getDefaultConstructSignatures`), and a class with neither has a
    /// declaration-less default signature. Any other construct signature
    /// is a public declaration.
    pub(super) fn construct_signature_visibility(
        &self,
        signature: SemanticNodeId,
    ) -> Option<verter_type_expr::MemberVisibility> {
        let graph = self.graph();
        let instance = match graph.node_data(signature).as_deref() {
            Some(SemanticNodeData::Signature {
                kind: crate::semantic_query::SignatureKind::Construct,
                return_type_span: None,
                return_type,
                ..
            }) => *return_type,
            _ => return Some(verter_type_expr::MemberVisibility::Public),
        };
        let class = match graph.node_data(instance).as_deref() {
            Some(SemanticNodeData::ClassExpressionInstance { identity, .. }) => {
                return identity.constructor_visibility;
            }
            Some(SemanticNodeData::DeclRef { identity }) => identity.clone(),
            Some(SemanticNodeData::InstantiationRef { base, .. }) => base.clone(),
            _ => return Some(verter_type_expr::MemberVisibility::Public),
        };
        let mut current = (
            class.canonical_id.clone(),
            class.owner,
            class.decl_name.clone(),
        );
        let mut seen = rustc_hash::FxHashSet::default();
        while seen.insert(current.clone()) {
            let declared = self
                .ctx
                .ensure_indexed_ready_serve(current.0.as_ref())
                .and_then(|serve| {
                    serve
                        .indexed
                        .shallow_state
                        .headers
                        .constructor_visibility
                        .get(&verter_type_expr::DeclBindingKey::new(
                            current.1,
                            current.2.as_ref(),
                        ))
                        .copied()
                });
            if declared.is_some() {
                return declared;
            }
            match self
                .class_heritage_bases(current.0.as_ref(), current.1, current.2.as_ref())
                .into_iter()
                .next()
            {
                Some((canonical, owner, name, _)) => current = (canonical, owner, name),
                None => break,
            }
        }
        None
    }

    /// An Object source against a DIRECT signature target: some signature
    /// in the source's MATCHING-KIND group must satisfy the target
    /// signature.
    fn relate_object_to_signature(
        &self,
        source: &SurfaceView,
        target_kind: crate::semantic_query::SignatureKind,
        target_sig: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        let group = match target_kind {
            crate::semantic_query::SignatureKind::Call => &source.call_signatures,
            crate::semantic_query::SignatureKind::Construct => &source.construct_signatures,
        };
        if target_kind == crate::semantic_query::SignatureKind::Construct
            && !self.construct_visibilities_compatible(group, &[target_sig])
        {
            return RelationResult::NotAssignable;
        }
        let alternatives: Vec<_> = group
            .iter()
            .map(|source_signature| (*source_signature, target_sig))
            .collect();
        // An overloaded source infers from its last signature, as an
        // intersection of callables does ([`Self::infers_from_last_source_signature`]).
        if self.infers_from_last_source_signature(target_sig) {
            return self.relate_overloads_inferring_from_last(
                &alternatives,
                bindings,
                InferPosition::Covariant,
            );
        }
        self.relate_pair_alternatives(&alternatives, bindings, InferPosition::Covariant)
    }
}

/// Where a machinery root's dispatch on a frame stands
/// ([`ProjectSemanticDispatch::advance_relate_build_dispatch`]).
pub(super) enum RootDispatch {
    /// The build finished: its output.
    Finished(Box<crate::project_semantic_dispatch::walk::QueryBuildOutput<SemanticQueryValue>>),
    /// The dispatch stopped inside a sub-relation at `request`.
    Held {
        build: Box<RelateRootBuild>,
        dispatch: Box<RelationDispatch>,
        request: HelperRequest,
    },
}

/// A machinery relation root between its first stage and its reduction:
/// the validated key, the root obligation frame it opened on the
/// transaction — which stays open, owned by this build, until the build
/// reduces or is abandoned — and the generation fence it pinned. Owned and
/// `Send`, so a root frame of the continuation runtime carries it across
/// the reads it waits on, to whichever thread resumes it.
pub(super) struct RelateRootBuild {
    key: RelateMemoKey,
    idx: usize,
    fence: crate::semantic_query::DepSignature,
    /// The bindings its reduction accumulated so far.
    bindings: Vec<InferBinding>,
    /// The verdict a step before the structural dispatch decided.
    reduced: Option<RelationResult>,
    /// Whether the steps before the dispatch ran and left the pair to it.
    at_dispatch: bool,
}

impl RelateRootBuild {
    /// The pair the root relates.
    pub(super) fn key(&self) -> &RelateMemoKey {
        &self.key
    }
}

static_assertions::assert_impl_all!(RelateRootBuild: Send);
static_assertions::assert_not_impl_any!(RelateRootBuild: Clone, Copy);

/// The pop result of a relation frame.
enum FramePop {
    /// A provisional member's caller-return step (never the published
    /// payload).
    Provisional(RelationStep),
    /// The SCC root's public close outcome.
    RootClose(RootClose),
}

/// Outcome of the identity-carrier unwrap performed before relation
/// dispatch.
#[derive(Clone, Copy)]
pub enum IdentityCarrierUnwrap {
    Concrete(SemanticNodeId),
    Unresolvable,
}

/// How an algebra operation reads an identity carrier it looks through: a
/// flow body passes the walk it requests, each read answered inside the
/// walk's stage; a caller outside a flow frame passes the dispatcher's own
/// walk ([`ProjectSemanticDispatch::unwrap_identity_carrier_for_relation`]).
/// An operation that takes one reads every carrier through it and through
/// no other walk.
pub type CarrierSettle<'a> = &'a dyn Fn(SemanticNodeId) -> IdentityCarrierUnwrap;

/// A point an identity-carrier walk reached: the node, and how many
/// declaration instantiations, each nested in the one before, the walk took
/// to reach it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CarrierWalkPoint {
    pub(super) node: SemanticNodeId,
    pub(super) depth: u32,
}

/// The node and declaration depth reached, and every node visited, by one
/// identity-carrier walk.
pub(super) struct CarrierWalkState {
    current: SemanticNodeId,
    depth: u32,
    seen: crate::semantic_query::small_node_set::SmallNodeSet,
}

impl CarrierWalkState {
    #[inline(always)]
    fn at(start: CarrierWalkPoint) -> Self {
        Self {
            current: start.node,
            depth: start.depth,
            seen: Default::default(),
        }
    }

    #[inline(always)]
    fn arrive(&mut self, node: SemanticNodeId) -> bool {
        if node == self.current {
            return false;
        }
        self.current = node;
        true
    }
}

/// The next step after taking the graph hops of an identity carrier.
enum CarrierHop {
    Done(IdentityCarrierUnwrap),
    Declaration(DeclIdentity, Arc<[SemanticNodeId]>),
    Access { of_type_param: bool },
}

/// A caller-owned identity-carrier walk between two of its reads.
pub(super) struct IdentityCarrierRead {
    state: CarrierWalkState,
    standing: CarrierStanding,
}

enum CarrierStanding {
    Walking,
    Declaration,
    Evaluation(CarrierEvaluation, Box<super::evaluate::DeferredRead>),
    Instantiated(Option<SemanticNodeId>),
    Evaluated(CarrierEvaluation, SemanticNodeId),
}

#[derive(Clone, Copy)]
enum CarrierEvaluation {
    Answer,
    Access { of_type_param: bool },
}

pub(super) enum IdentityCarrierStep {
    Done(IdentityCarrierUnwrap),
    Read(SemanticQueryKey),
}

impl IdentityCarrierRead {
    pub(super) fn at(start: CarrierWalkPoint) -> Self {
        Self {
            state: CarrierWalkState::at(start),
            standing: CarrierStanding::Walking,
        }
    }

    pub(super) fn reads_for_carrier(&self) -> bool {
        match &self.standing {
            CarrierStanding::Declaration => true,
            CarrierStanding::Evaluation(_, evaluation) => evaluation.reads_for_carrier(),
            _ => false,
        }
    }
}

static_assertions::assert_impl_all!(IdentityCarrierRead: Send);
static_assertions::assert_not_impl_any!(IdentityCarrierRead: Clone, Copy);
const _: () = assert!(
    std::mem::size_of::<CarrierWalkState>()
        <= 16 + std::mem::size_of::<crate::semantic_query::small_node_set::SmallNodeSet>()
);
const _: () = assert!(
    std::mem::size_of::<IdentityCarrierRead>() <= 24 + std::mem::size_of::<CarrierWalkState>()
);
const _: () = assert!(
    std::mem::size_of::<IdentityCarrierStep>() <= 16 + std::mem::size_of::<SemanticQueryKey>()
);

/// A PROOF that two nodes have no common inhabitant, carrying the CHECKER'S
/// answer to the one question a consumer may not decide for itself: whether
/// an intersection of the two operands reduces to `never` or is kept.
///
/// The fields are private to this module, so a value of this type cannot be
/// constructed anywhere else in the crate — the disjointness proof is
/// mintable ONLY by the shared relation authority's `Comparable` reduction,
/// and a value of it in a consumer's hands therefore came from the
/// authority. The collapse class is minted WITH the proof by the same
/// authority: `tsc`'s intersection reduction answers `never` for a unit
/// discriminant (disjoint primitive/literal tags, distinct `unique symbol`
/// identities, a shared REQUIRED member whose two types are both unit types
/// and conflict) and KEEPS `A & B` for a conflict reachable only through
/// non-unit member values, at any depth. A consumer that collapsed every
/// disjoint pair would publish `never` where the checker publishes an
/// intersection — a wrong-complete warm value.
///
/// The confinement is a SUPPORTING constraint, not the enforcement. It is
/// deliberately honest about its limit: today's consumer decides by
/// ELIMINATION (`let ComparabilityVerdict::Disjoint(_) = comparable else`),
/// so a re-introduced private classifier would compute a bare `bool` and
/// branch on it without ever needing to construct this type. What actually
/// holds "flow owns no relation classifier" is BEHAVIOURAL: the narrow
/// populates the shared `Comparable` memo family, issues zero `Identity`
/// judgements, and publishes a value only the authority's own descent can
/// produce — a permissive private classifier would fail all three. No
/// `#[must_use]` here either: it would not fire on the `let ... else`
/// pattern the verdict is matched through and would read as enforcement
/// that is not there.
pub struct DisjointnessProof {
    collapse: IntersectionCollapse,
}

/// Whether the checker reduces an intersection of a provably disjoint pair
/// to `never`, or keeps `A & B`. Minted only inside the relation module,
/// alongside the proof it classifies.
pub(crate) enum IntersectionCollapse {
    /// The conflict is a checker collapse criterion: disjoint tags, distinct
    /// nominal identities, or a shared REQUIRED member whose values are both
    /// unit types and conflict.
    ReducesToNever,
    /// The disjointness proof is real, but the conflict is reachable only
    /// through member values that are not both unit types. `tsc` keeps the
    /// intersection; a consumer narrowing by it must too.
    Kept,
}

impl DisjointnessProof {
    fn new(collapse: IntersectionCollapse) -> Self {
        Self { collapse }
    }

    /// Whether the checker reduces an intersection of the proved-disjoint
    /// operands to `never`. `false` means the consumer must keep the
    /// intersection — never a license to widen or to guess a different value.
    pub(crate) fn checker_reduces_intersection_to_never(&self) -> bool {
        matches!(self.collapse, IntersectionCollapse::ReducesToNever)
    }
}

/// The three verdicts of [`RelationKind::Comparable`] as its consumers see
/// them.
pub enum ComparabilityVerdict {
    /// No proof of empty overlap exists — treat the two as comparable.
    Overlaps,
    /// The two provably have NO common inhabitant. Carries the authority's
    /// [`DisjointnessProof`]; what a consumer DOES with a disjointness proof
    /// (whether an intersection collapses to `never`) is the consumer's /
    /// the canonical algebra's decision, not this relation's.
    Disjoint(DisjointnessProof),
    /// Undecided — a subject the oracle could not read, a budget cap, or an
    /// open coinductive assumption. Never warm-admitted, never either answer.
    Undecided,
}

/// What the nominal (`unique symbol`) leaf contributed to one relation pair.
enum NominalLeaf {
    /// The nominal axis alone decides the pair.
    Decided(RelationResult),
    /// Exactly one side was nominal: it widened to its inhabited type and
    /// the pair is re-asked on the ordinary lattice.
    Retry(SemanticNodeId, SemanticNodeId),
}

enum ComparableSurface {
    Object(SurfaceView),
    NonObject,
    Unresolvable,
}

/// What the Object-vs-Record arm of a relation's dispatch decided: a
/// verdict, or the comparison of an object source with a literal-key
/// target, which the dispatch walks ([`ObjectWalk`]).
enum RecordRelation {
    Decided(RelationResult),
    Objects(Box<(SurfaceView, SurfaceView)>),
}

/// Canonical Record shapes the `Record<K, V>`-against-Object arm handles.
enum RecordTargetShape {
    LiteralKey(SurfaceView),
    GenericKey {
        key_type: SemanticNodeId,
        value_type: SemanticNodeId,
    },
}

/// Map a reducer verdict + optional session fixation onto the pending
/// record a popped frame carries.
fn pending_verdict_of(
    verdict: &RelationResult,
    budget_cap: &Option<RecursionOrBudgetCap>,
    session_bindings: &mut Option<Arc<[InferBinding]>>,
    bindings: Vec<InferBinding>,
) -> PendingVerdict {
    if let Some(cap) = budget_cap {
        return PendingVerdict::BudgetExceeded(*cap);
    }
    match verdict {
        RelationResult::Assignable { .. } => PendingVerdict::Assignable {
            bindings: session_bindings
                .take()
                .unwrap_or_else(|| Arc::from(bindings.into_boxed_slice())),
        },
        RelationResult::NotAssignable => PendingVerdict::NotAssignable,
        RelationResult::Unknown => PendingVerdict::Unknown,
    }
}

/// The caller-return step of a provisional pending verdict.
pub(super) fn relation_step_from_pending(pending: &PendingVerdict) -> RelationStep {
    match pending {
        PendingVerdict::Assignable { bindings } => RelationStep::Assignable {
            bindings: Arc::clone(bindings),
        },
        PendingVerdict::NotAssignable => RelationStep::NotAssignable,
        PendingVerdict::Unknown => RelationStep::Unknown,
        PendingVerdict::BudgetExceeded(cap) => RelationStep::BudgetExceeded(*cap),
    }
}

/// The caller-return step of a published (or warm) payload.
fn relation_step_from_payload(payload: &RelationPayload) -> RelationStep {
    match &payload.outcome {
        RelationOutcome::Assignable => RelationStep::Assignable {
            bindings: Arc::from(&payload.bindings[..]),
        },
        RelationOutcome::NotAssignable => RelationStep::NotAssignable,
        RelationOutcome::BudgetExceeded(kind) => {
            RelationStep::BudgetExceeded(RecursionOrBudgetCap {
                kind: *kind,
                limit: 0,
            })
        }
    }
}

/// What an outlined arm of [`ProjectSemanticDispatch::expand_pair`] decides
/// for its pair.
enum PairStep {
    /// The pair relates, binding nothing of its own.
    Assignable,
    /// The pair's verdict.
    Decided(RelationResult),
    /// The pair the checker relates in its place.
    Relate(SemanticNodeId, SemanticNodeId),
}

/// A relation's structural worklist: the items still to relate, last
/// first, the results of the items related so far, and — on a frame of the
/// continuation runtime — the item it stopped inside, which the delivery of
/// the read that item waits on enters.
pub(super) struct RelateWorklist {
    work: Vec<RelateWork>,
    results: Vec<RelationResult>,
    held: Option<HeldRelation>,
}

impl RelateWorklist {
    /// The worklist that expands `(source, target)`.
    fn new(source: SemanticNodeId, target: SemanticNodeId, intersection_target_arm: bool) -> Self {
        Self {
            work: vec![RelateWork::Expand(source, target, intersection_target_arm)],
            results: Vec::new(),
            held: None,
        }
    }
}

/// The item a relation's worklist stopped inside, on a frame of the
/// continuation runtime.
pub(super) enum HeldRelation {
    /// An object comparison standing at one of its property pairs.
    Objects(Box<ObjectWalk>),
    /// A sub-relation the item opened on its own frame.
    Member(Box<StagedMember>),
}

/// Where a step of a relation computation that may stop inside a child
/// stands: its result, or the child it stopped inside with the request
/// that child stands at.
pub(super) enum Staged<H> {
    Done(RelationResult),
    Held(Box<(H, HelperRequest)>),
}

/// A relation's structural dispatch past its prefix, as an owned
/// computation ([`ProjectSemanticDispatch::begin_relation_dispatch`]): its
/// worklist, and the chain depth its frame takes back once the worklist is
/// done.
pub(super) struct RelationDispatch {
    worklist: RelateWorklist,
    depth: Option<u16>,
}

/// The comparison of two object surfaces — the property pairs, then the
/// index signatures, call and construct signatures — as an owned
/// computation ([`ProjectSemanticDispatch::advance_object_walk`]): the
/// target property it stands at, the combined result of the properties
/// related so far, the accessor keys already related, and the property
/// pair's sub-relation it stopped inside.
pub(super) struct ObjectWalk {
    source: SurfaceView,
    target: SurfaceView,
    next: usize,
    acc: RelationResult,
    accessor_keys: FxHashSet<crate::semantic_query::PropertyKey>,
    held: Option<Box<StagedMember>>,
}

/// A sub-relation the authority opened on its own inline obligation frame
/// and reduced up to its structural dispatch, as an owned computation
/// ([`ProjectSemanticDispatch::advance_staged_member`]): its key, the
/// frame, the bindings its reduction accumulated, the demand of its
/// operands' first instantiations, and its dispatch once they are
/// answered.
pub(super) struct StagedMember {
    key: RelateMemoKey,
    idx: usize,
    bindings: Vec<InferBinding>,
    demand: OperandDemand,
    dispatch: Option<Box<RelationDispatch>>,
}

// A stopped relation is owned state its consumer carries to whichever
// thread resumes it, never shared or copied.
static_assertions::assert_impl_all!(RelationDispatch: Send);
static_assertions::assert_not_impl_any!(RelationDispatch: Clone, Copy);
static_assertions::assert_not_impl_any!(ObjectWalk: Clone, Copy);
static_assertions::assert_not_impl_any!(StagedMember: Clone, Copy);

/// What a relation's dispatch relates once the steps before its worklist
/// left the pair undecided
/// ([`ProjectSemanticDispatch::decide_relation_before_worklist`]).
pub(super) enum BeforeWorklist {
    /// The pair its structural worklist relates.
    Pair(WorklistPair),
    /// The object comparison the Object-vs-Record arm reached: source and
    /// target surfaces.
    Objects(Box<(SurfaceView, SurfaceView)>),
}

/// The pair a relation's structural worklist relates, once its dispatch
/// left it undecided ([`ProjectSemanticDispatch::decide_relation_before_worklist`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct WorklistPair {
    pub(super) source: SemanticNodeId,
    pub(super) target: SemanticNodeId,
    pub(super) intersection_target_arm: bool,
}

/// Iterative worklist item for [`ProjectSemanticDispatch::decide_relation`].
#[derive(Debug, Clone)]
enum RelateWork {
    /// Expand the current frame's root pair locally; `true` when the
    /// frame relates one arm of an intersection target
    /// ([`RelationPolicy::intersection_target_arm`]).
    Expand(SemanticNodeId, SemanticNodeId, bool),
    /// Evaluate `(source, target)`.
    Eval(SemanticNodeId, SemanticNodeId),
    /// Evaluate one ARM of a union source (or of an enum literal's value).
    /// Every arm of the other two composite forms (a union target's
    /// alternatives, an intersection source's) already relates through the
    /// member authority, whose identity unwrap decides a declaration
    /// carrier; an arm pair naming one takes that authority too, and every
    /// other arm expands inline like [`Self::Eval`].
    Arm(SemanticNodeId, SemanticNodeId),
    /// Evaluate one arm of an intersection target like [`Self::Arm`], exempt
    /// from the weak-type check the whole intersection already passed.
    TargetArm(SemanticNodeId, SemanticNodeId),
    /// Relate one arm of a union source to a union target
    /// (`eachTypeRelatedToType`): first to the target arm at its own
    /// position, then, when that does not hold, as [`Self::Arm`] against the
    /// whole target.
    PositionalArm {
        source: SemanticNodeId,
        positional: SemanticNodeId,
        target: SemanticNodeId,
    },
    /// Relate `items` in order, every one of which must hold, as the
    /// checker's `eachTypeRelatedToType` / `typeRelatedToEachType` do: the
    /// first item that is decidedly not related ends the sequence false
    /// without relating the rest. `next` items have run; their combined
    /// result sits on the result stack below the latest item's. Outside an
    /// inference session only — a session relates every item, so each
    /// deposits its candidates.
    AllOf { items: Arc<[RelateWork]>, next: u32 },
    /// Relate a pair the checker relates with an `isRelatedTo` of its own
    /// — an element pair, a union source's member against a target that is
    /// no union, an intersection target's arm — as the item `kind` would:
    /// a structured pair is one more entry of the checker's recursion
    /// depth, inline as in a frame of its own
    /// ([`ProjectSemanticDispatch::relate_nested_pair`]).
    Descend(SemanticNodeId, SemanticNodeId, DescendKind),
    /// Leave the inline recursion entry a [`Self::Descend`] opened, once
    /// every item it pushed is done.
    Ascend,
    /// Relate two object types' surfaces ([`ProjectSemanticDispatch::relate_objects`]).
    Objects(SemanticNodeId, SemanticNodeId),
}

/// How a [`RelateWork::Descend`] pair relates once its recursion entry
/// is open: as a [`RelateWork::Eval`], a [`RelateWork::Arm`] or a
/// [`RelateWork::TargetArm`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DescendKind {
    Eval,
    Arm,
    TargetArm,
}

/// The checker's element flag of one array or tuple position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TupleSlotKind {
    /// A required element.
    Required,
    /// An optional element (`T?`).
    Optional,
    /// A rest element over an array (`...T[]`) — and an array itself, as
    /// the one position an array source has.
    Rest,
    /// A variadic element over a generic (`...T`).
    Variadic,
}

/// One array or tuple position: its flag, its TYPE ARGUMENT (the element
/// type of a rest position; the type with `undefined` of an optional one
/// under `strictNullChecks`), and the authored value it came from.
#[derive(Debug, Clone, Copy)]
struct TupleSlot {
    kind: TupleSlotKind,
    type_argument: SemanticNodeId,
    /// The type argument with an optional element's implied `undefined`
    /// removed where `exactOptionalPropertyTypes` makes it the distinct
    /// missing type (the checker removes it from a target optional
    /// element, and from a source optional element facing one).
    missing_removed: SemanticNodeId,
    value: SemanticNodeId,
}

/// Pair the positions of an array or tuple SOURCE with the positions of a
/// tuple TARGET by the checker's tuple arity rules (`propertiesRelatedTo`
/// over a tuple target): a source without a rest element must supply the
/// target's required length, a target without a variable element must not
/// be shorter than the source's required length nor accept a source rest,
/// and each source position meets the target position counted from the
/// front, or — past the target's leading fixed elements — from the back.
/// A variadic position matches only a variable one, a required target
/// position only a required source one. `None` is a decided
/// `NotAssignable`; otherwise the `(source, target)` type pairs every one
/// of which must relate. `source_is_tuple` is false for an array source,
/// whose required length is zero.
fn tuple_position_pairs(
    source: &[TupleSlot],
    source_is_tuple: bool,
    target: &[TupleSlot],
) -> Option<Vec<(SemanticNodeId, SemanticNodeId)>> {
    let is_variable =
        |kind: TupleSlotKind| matches!(kind, TupleSlotKind::Rest | TupleSlotKind::Variadic);
    let min_length = |slots: &[TupleSlot]| {
        slots
            .iter()
            .filter(|slot| matches!(slot.kind, TupleSlotKind::Required | TupleSlotKind::Variadic))
            .count()
    };
    let source_arity = source.len();
    let target_arity = target.len();
    let source_has_rest = source.iter().any(|slot| slot.kind == TupleSlotKind::Rest);
    let target_has_variable = target.iter().any(|slot| is_variable(slot.kind));
    let source_min_length = if source_is_tuple {
        min_length(source)
    } else {
        0
    };
    let target_min_length = min_length(target);
    if !source_has_rest && source_arity < target_min_length {
        return None;
    }
    if !target_has_variable
        && (target_arity < source_min_length || source_has_rest || target_arity < source_arity)
    {
        return None;
    }
    let target_start = target
        .iter()
        .position(|slot| slot.kind == TupleSlotKind::Rest)
        .unwrap_or(target_arity);
    let target_end = target
        .iter()
        .rev()
        .position(|slot| slot.kind == TupleSlotKind::Rest)
        .unwrap_or(target_arity);
    let mut pairs = Vec::with_capacity(source_arity);
    for (position, source_slot) in source.iter().enumerate() {
        let from_end = source_arity - 1 - position;
        let target_position = if target_has_variable && position >= target_start {
            target_arity - 1 - from_end.min(target_end)
        } else {
            position
        };
        let target_slot = target[target_position];
        if target_slot.kind == TupleSlotKind::Variadic
            && source_slot.kind != TupleSlotKind::Variadic
        {
            return None;
        }
        if source_slot.kind == TupleSlotKind::Variadic && !is_variable(target_slot.kind) {
            return None;
        }
        if target_slot.kind == TupleSlotKind::Required
            && source_slot.kind != TupleSlotKind::Required
        {
            return None;
        }
        let target_type = if source_slot.kind == TupleSlotKind::Variadic
            && target_slot.kind == TupleSlotKind::Rest
        {
            target_slot.value
        } else {
            target_slot.missing_removed
        };
        let source_type = if target_slot.kind == TupleSlotKind::Optional {
            source_slot.missing_removed
        } else {
            source_slot.type_argument
        };
        pairs.push((source_type, target_type));
    }
    Some(pairs)
}

/// The verdict a template literal type's string kind alone decides for a
/// pair: `true` for a template below `string`, `false` for a template
/// against a primitive or literal of another kind (either direction),
/// `None` for every other pair.
/// Whether each of two object surfaces requires a property the other
/// proves absent. The checker's comparable relation, like assignability,
/// refuses a source that lacks a required target property
/// (`propertiesRelatedTo` reports it unmatched), and two types are
/// comparable when either direction relates: a pair missing a required
/// property both ways is comparable in neither (measured: `x: A | C`
/// over `interface A { kind: 'a'; a: 1 }` and `interface C { c: 3 }`
/// reads `C` inside `if (x === c)`). A surface with an index signature,
/// a call or construct signature (its apparent type declares more), or a
/// key that is not known keeps the pair to the member descent.
fn surfaces_require_members_the_other_lacks(a: &SurfaceView, b: &SurfaceView) -> bool {
    let closed = |view: &SurfaceView| {
        view.index_signatures.is_empty()
            && view.call_signatures.is_empty()
            && view.construct_signatures.is_empty()
            && view
                .positive_members()
                .iter()
                .all(|member| member.key.as_known().is_some())
    };
    let lacks_a_required_member = |source: &SurfaceView, target: &SurfaceView| {
        target.positive_members().iter().any(|member| {
            !member.optional
                && member.key.cloned_known().is_some_and(|key| {
                    matches!(
                        source.project_known_key(&key),
                        crate::semantic_query::SurfaceKeyProjection::AbsentProven
                    )
                })
        })
    };
    closed(a) && closed(b) && lacks_a_required_member(a, b) && lacks_a_required_member(b, a)
}

/// What declares a property, for the checker's protected-member rule
/// ([`ProjectSemanticDispatch::property_accessibility_relation`]).
enum MemberOwner {
    /// A class declares it directly.
    Class(ClassOwner),
    /// A file-scope interface or type alias declares it: no class does.
    NotAClass,
    /// Its declaration is not read from the graph.
    Undecided,
}

/// The class that declares a member directly, with the bases its `extends`
/// clauses name as a flat chain (never nested, so a long chain costs no
/// stack).
struct ClassOwner {
    /// The class itself first, then each base the class index resolved.
    links: Vec<ClassLink>,
    /// What the last link's `extends` clause leaves undecided.
    end: ChainEnd,
}

/// One class of a [`ClassOwner`] chain.
enum ClassLink {
    /// A file-scope class, by its declaration identity. The class-heritage
    /// ancestry authority reads its file-scope ancestry; a class-expression
    /// base it cannot name continues as the next link.
    Declared(crate::semantic_query::DeclIdentity),
    /// Any other class — a class expression, a class declared inside a
    /// body — by its node in the file's syntactic class index.
    Syntactic {
        file: Arc<str>,
        span: verter_span::Span,
    },
}

/// How a [`ClassOwner`] chain ends.
enum ChainEnd {
    /// The last link derives from nothing further the chain names; a
    /// declared link's own ancestry still decides.
    Closed,
    /// The last link's `extends` clause names something undecided: a base
    /// that is not a class this file authors, or a circular chain.
    Unresolved,
}

impl ClassLink {
    fn same_class(&self, other: &ClassLink) -> bool {
        match (self, other) {
            (ClassLink::Declared(a), ClassLink::Declared(b)) => {
                super::build::same_class_identity(a, b)
            }
            (
                ClassLink::Syntactic { file, span },
                ClassLink::Syntactic {
                    file: other_file,
                    span: other_span,
                },
            ) => file == other_file && span == other_span,
            _ => false,
        }
    }
}

/// The owner a member's declaring `class` names: a file-scope class
/// declaration (the outermost class inside a class header) by its
/// declaration identity, any other class by its node, following the bases
/// the class index resolved. A chain longer than `remaining` classes (a
/// circular `extends`) is unresolved.
fn class_owner(
    file: &str,
    whole_hash: crate::semantic_query::HashValue,
    headers: &verter_session_query::declarations::header_index::DeclHeaderIndex,
    class: verter_session_query::function_program::ClassIndexMatch<'_>,
    remaining: usize,
) -> ClassOwner {
    use verter_session_query::declarations::TypeDeclKind;
    use verter_session_query::function_program::ClassBaseMatch;
    let mut links = Vec::new();
    let mut current = class;
    let mut remaining = remaining;
    let end = loop {
        let record = current.record();
        let file_scope = (!record.expression && !current.is_enclosed())
            .then(|| {
                headers.type_headers.iter().find(|(_, header)| {
                    header.kind == TypeDeclKind::Class
                        && header.span.start <= record.span.start
                        && record.span.end <= header.span.end
                })
            })
            .flatten();
        let declared = file_scope.is_some();
        links.push(match file_scope {
            Some((key, _)) => ClassLink::Declared(crate::semantic_query::DeclIdentity {
                canonical_id: verter_type_expr::OwnedStr::from(file),
                owner: key.owner,
                whole_hash,
                decl_name: verter_type_expr::OwnedStr::from(key.name.clone()),
            }),
            None => ClassLink::Syntactic {
                file: Arc::from(file),
                span: record.span,
            },
        });
        match current.base() {
            ClassBaseMatch::Class(base) if remaining > 0 => {
                remaining -= 1;
                current = base;
            }
            ClassBaseMatch::None => break ChainEnd::Closed,
            // A declared class's other bases are its ancestry authority's.
            _ if declared => break ChainEnd::Closed,
            _ => break ChainEnd::Unresolved,
        }
    };
    ClassOwner { links, end }
}

fn template_literal_kind_verdict(
    source: &SemanticNodeData,
    target: &SemanticNodeData,
) -> Option<bool> {
    let other_kind = |data: &SemanticNodeData| {
        matches!(
            data,
            SemanticNodeData::Primitive(
                PrimitiveKind::Number
                    | PrimitiveKind::Boolean
                    | PrimitiveKind::BigInt
                    | PrimitiveKind::Symbol
                    | PrimitiveKind::Null
                    | PrimitiveKind::Undefined
                    | PrimitiveKind::Void
            ) | SemanticNodeData::Literal(
                LiteralValue::Number(_) | LiteralValue::Boolean(_) | LiteralValue::BigInt(_)
            )
        )
    };
    match (source, target) {
        (
            SemanticNodeData::TemplateLiteral { .. },
            SemanticNodeData::Primitive(PrimitiveKind::String),
        ) => Some(true),
        (SemanticNodeData::TemplateLiteral { .. }, other)
        | (other, SemanticNodeData::TemplateLiteral { .. })
            if other_kind(other) =>
        {
            Some(false)
        }
        _ => None,
    }
}

/// Whether a surface is an object literal's type: a member the literal
/// itself authored (a spread-carried one included) marks it, where a
/// declared object type's members are all non-literal.
fn surface_is_object_literal(surface: &SurfaceView) -> bool {
    surface
        .positive_members()
        .iter()
        .any(|member| member.excess_origin != verter_type_expr::ExcessPropertyOrigin::NonLiteral)
}

/// Whether a source index signature keyed by `source_key` applies to a target
/// index signature keyed by `target_key` (the checker's
/// `getApplicableIndexInfo`): a `string` key applies to `string` and `number`
/// keys, a `number` key to `number` keys only, and any other key as its
/// domain overlaps the target's.
fn index_key_applies(
    graph: &crate::semantic_query_memo::SemanticGraphStore,
    source_key: SemanticNodeId,
    target_key: SemanticNodeId,
) -> bool {
    match (
        graph.node_data(source_key).as_deref(),
        graph.node_data(target_key).as_deref(),
    ) {
        (
            Some(SemanticNodeData::Primitive(PrimitiveKind::String)),
            Some(SemanticNodeData::Primitive(PrimitiveKind::String | PrimitiveKind::Number)),
        )
        | (
            Some(SemanticNodeData::Primitive(PrimitiveKind::Number)),
            Some(SemanticNodeData::Primitive(PrimitiveKind::Number)),
        ) => true,
        (
            Some(SemanticNodeData::Primitive(_)),
            Some(SemanticNodeData::Primitive(PrimitiveKind::String | PrimitiveKind::Number)),
        ) => false,
        _ => source_key == target_key || index_domains_overlap(graph, source_key, target_key),
    }
}

/// Build and push the worklist fan-out for a distribution whose reducer
/// is AND-all, each pair evaluated as `arm` builds it.
/// [`distribute_and`] over a union source's `members` against the union
/// `target` whose arms are `positions`: arm `i` first relates to
/// `positions[i % positions.len()]` (`eachTypeRelatedToType`).
fn distribute_positionally(
    work: &mut Vec<RelateWork>,
    results: &mut Vec<RelationResult>,
    members: &[SemanticNodeId],
    positions: &[SemanticNodeId],
    target: SemanticNodeId,
) {
    if members.is_empty() {
        results.push(RelationResult::Assignable {
            bindings: Arc::from(Vec::new().into_boxed_slice()),
        });
        return;
    }
    push_all_of(
        work,
        members
            .iter()
            .enumerate()
            .map(|(index, member)| RelateWork::PositionalArm {
                source: *member,
                positional: positions[index % positions.len()],
                target,
            })
            .collect(),
    );
}

/// Push `items`, every one of which must hold, as one
/// [`RelateWork::AllOf`] sequence; a single item is pushed as itself.
fn push_all_of(work: &mut Vec<RelateWork>, mut items: Vec<RelateWork>) {
    if items.len() == 1 {
        work.extend(items.pop());
        return;
    }
    work.push(RelateWork::AllOf {
        items: Arc::from(items.into_boxed_slice()),
        next: 0,
    });
}

fn distribute_and<F>(
    work: &mut Vec<RelateWork>,
    results: &mut Vec<RelationResult>,
    members: &[SemanticNodeId],
    arm: fn(SemanticNodeId, SemanticNodeId) -> RelateWork,
    mut pairer: F,
) where
    F: FnMut(&SemanticNodeId) -> (SemanticNodeId, SemanticNodeId),
{
    let n = members.len();
    if n == 0 {
        results.push(RelationResult::Assignable {
            bindings: Arc::from(Vec::new().into_boxed_slice()),
        });
        return;
    }
    push_all_of(
        work,
        members
            .iter()
            .map(|m| {
                let (s, t) = pairer(m);
                arm(s, t)
            })
            .collect(),
    );
}

/// Concrete root-kind tags for the overlap oracle. Mixed tags that cannot
/// share an inhabitant are disjoint; tags that TypeScript treats as
/// overlapping (array/function vs object, template vs string, `object`
/// vs a structural object) stay permissive.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ComparableRootKind {
    Primitive(PrimitiveKind),
    Literal,
    Nominal,
    Object,
    ArrayLike,
    Callable,
    Template,
}

fn comparable_root_kind(data: &SemanticNodeData) -> Option<ComparableRootKind> {
    match data {
        SemanticNodeData::Primitive(kind) => match kind {
            PrimitiveKind::Any | PrimitiveKind::Unknown | PrimitiveKind::Never => None,
            _ => Some(ComparableRootKind::Primitive(*kind)),
        },
        SemanticNodeData::Literal(_) | SemanticNodeData::EnumLiteral(_) => {
            Some(ComparableRootKind::Literal)
        }
        // An UNREDUCED operation has no comparable root shape yet — comparing
        // it structurally would compare the operation, not its value.
        SemanticNodeData::IntrinsicApplication { .. } => None,
        SemanticNodeData::TypeOfNominal(_) => Some(ComparableRootKind::Nominal),
        // A class instance is an object whatever its members.
        SemanticNodeData::Object(_)
        | SemanticNodeData::ObjectSpreadProgram(_)
        | SemanticNodeData::MergedDecl { .. }
        | SemanticNodeData::ClassExpressionInstance { .. } => Some(ComparableRootKind::Object),
        SemanticNodeData::Array { .. } | SemanticNodeData::Tuple { .. } => {
            Some(ComparableRootKind::ArrayLike)
        }
        SemanticNodeData::Signature { .. } | SemanticNodeData::DeferredCallable(_) => {
            Some(ComparableRootKind::Callable)
        }
        SemanticNodeData::TemplateLiteral { .. } => Some(ComparableRootKind::Template),
        SemanticNodeData::Union(_)
        | SemanticNodeData::Intersection(_)
        | SemanticNodeData::Alias(_)
        | SemanticNodeData::Opaque(_)
        | SemanticNodeData::KeyOf { .. }
        | SemanticNodeData::IndexedAccess { .. }
        | SemanticNodeData::Mapped { .. }
        | SemanticNodeData::TypeOf(_)
        | SemanticNodeData::TypeParam { .. }
        | SemanticNodeData::Infer { .. }
        | SemanticNodeData::InferRef { .. }
        | SemanticNodeData::Conditional { .. }
        | SemanticNodeData::DeclRef { .. }
        | SemanticNodeData::InstantiationRef { .. }
        | SemanticNodeData::BareRef(_)
        | SemanticNodeData::ImportType(_)
        | SemanticNodeData::RawFallback { .. }
        | SemanticNodeData::SyntheticBinding { .. } => None,
    }
}

fn comparable_root_kinds_disjoint(a: &SemanticNodeData, b: &SemanticNodeData) -> bool {
    let (Some(left), Some(right)) = (comparable_root_kind(a), comparable_root_kind(b)) else {
        return false;
    };
    if left == right {
        return false;
    }
    match (left, right) {
        (ComparableRootKind::Primitive(x), ComparableRootKind::Primitive(y)) => {
            // KNOWN DIVERGENCE, inherited from the shared tag oracle: the
            // checker's disjointness answer for `null` / `undefined`
            // participates depends on the strict-null-checks regime, and a
            // `Comparable` key never reads the strict snapshot the
            // assignability engine applies. The oracle answers with the
            // canonical tag algebra — the same answer in every regime — so
            // a loose-mode program where `null` overlaps everything still
            // gets the strict-regime verdict here.
            let widening_pair = matches!(
                (x, y),
                (PrimitiveKind::Undefined, PrimitiveKind::Void)
                    | (PrimitiveKind::Void, PrimitiveKind::Undefined)
            );
            x != y && !widening_pair
        }
        (ComparableRootKind::Literal, ComparableRootKind::Primitive(_))
        | (ComparableRootKind::Primitive(_), ComparableRootKind::Literal) => false,
        (ComparableRootKind::Nominal, ComparableRootKind::Primitive(PrimitiveKind::Symbol))
        | (ComparableRootKind::Primitive(PrimitiveKind::Symbol), ComparableRootKind::Nominal) => {
            false
        }
        (ComparableRootKind::Template, ComparableRootKind::Primitive(PrimitiveKind::String))
        | (ComparableRootKind::Primitive(PrimitiveKind::String), ComparableRootKind::Template)
        | (ComparableRootKind::Template, ComparableRootKind::Literal)
        | (ComparableRootKind::Literal, ComparableRootKind::Template) => false,
        (ComparableRootKind::Primitive(PrimitiveKind::Object), ComparableRootKind::Object)
        | (ComparableRootKind::Object, ComparableRootKind::Primitive(PrimitiveKind::Object))
        | (ComparableRootKind::ArrayLike, ComparableRootKind::Object)
        | (ComparableRootKind::Object, ComparableRootKind::ArrayLike)
        | (ComparableRootKind::Callable, ComparableRootKind::Object)
        | (ComparableRootKind::Object, ComparableRootKind::Callable)
        | (ComparableRootKind::ArrayLike, ComparableRootKind::Callable)
        | (ComparableRootKind::Callable, ComparableRootKind::ArrayLike)
        | (ComparableRootKind::ArrayLike, ComparableRootKind::Primitive(PrimitiveKind::Object))
        | (ComparableRootKind::Primitive(PrimitiveKind::Object), ComparableRootKind::ArrayLike)
        | (ComparableRootKind::Callable, ComparableRootKind::Primitive(PrimitiveKind::Object))
        | (ComparableRootKind::Primitive(PrimitiveKind::Object), ComparableRootKind::Callable) => {
            false
        }
        _ => true,
    }
}

/// Proven tag-level disjointness for the contravariant-candidate
/// intersection collapse — delegates to the canonical algebra's single
/// proven-disjoint authority ([`super::canonical_algebra::tag_level_disjoint`]),
/// so the relation engine and canonical intersection construction share one
/// implementation. Conservative `false` for every undecided shape (the
/// structural Intersection carrier is kept).
fn tag_level_disjoint(
    graph: &crate::semantic_query_memo::SemanticGraphStore,
    a: SemanticNodeId,
    b: SemanticNodeId,
) -> bool {
    super::canonical_algebra::tag_level_disjoint(graph, a, b)
}

/// Whether a relation operand is a carrier the checker resolves where it is
/// written — a declaration reference or instantiation, `keyof`, an indexed
/// access, a mapped or conditional type — so the type it stands for, which
/// may be `never`, is read before the top and bottom rules.
fn is_settling_carrier(data: &SemanticNodeData) -> bool {
    matches!(
        data,
        SemanticNodeData::DeclRef { .. }
            | SemanticNodeData::InstantiationRef { .. }
            | SemanticNodeData::KeyOf { .. }
            | SemanticNodeData::IndexedAccess { .. }
            | SemanticNodeData::Mapped { .. }
            | SemanticNodeData::Conditional { .. }
            | SemanticNodeData::Opaque(
                QueryError::DeclPlaceholder { .. } | QueryError::RecursiveRef { .. }
            )
    )
}

/// A process-stable fingerprint of a recursion identity, as a relation's
/// footprint records it.
fn recursion_identity_fingerprint(identity: &DeclIdentity) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = rustc_hash::FxHasher::default();
    identity.hash(&mut hasher);
    hasher.finish()
}

/// Only the structural reducer's finite semantic demands. The concrete
/// implementation retains the root authority and transaction owner.
trait RelationDemandDriver {
    /// The capture execution the driver's dispatcher is compiled for.
    type Observe: verter_audit::observe::ObserveExec;
    fn relate_literal_to_union(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &[InferBinding],
    ) -> Option<RelationResult>;
    fn relate_literal_union_to_union(
        &self,
        members: &[SemanticNodeId],
        target: SemanticNodeId,
        bindings: &[InferBinding],
    ) -> Option<RelationResult>;
    fn apparent_source_step(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<PairStep>;
    fn charge_relation_work(&self, units: u64) -> bool;
    fn implicit_index_rejects(&self, source: SemanticNodeId, target: SemanticNodeId) -> bool;
    fn inferable_variadics(
        &self,
        elements: &[crate::semantic_query::TupleElement],
    ) -> Option<super::inference::VariadicElementFacts>;
    fn spread_fixed_arity(&self, node: SemanticNodeId) -> Option<usize>;
    fn intern_normalized_union_or_intersection(
        &self,
        members: &[SemanticNodeId],
        is_union: bool,
    ) -> SemanticNodeId;
    fn reduced_intersection_terminal(
        &self,
        source: SemanticNodeId,
        arms: &[SemanticNodeId],
    ) -> Option<SemanticNodeId>;
    fn leave_inline_recursion(&self);
    fn matched_union_inference(
        &self,
        source: SemanticNodeId,
        parameter: SemanticNodeId,
        bindings: &[InferBinding],
    ) -> RelationResult;
    fn node_is_nominal_typeof(&self, node: SemanticNodeId) -> bool;
    fn nonprimitive_source_step(&self, source: SemanticNodeId, target: SemanticNodeId) -> PairStep;
    fn null_deposits_into(&self, target: &SemanticNodeData) -> bool;
    fn positional_union_targets(
        &self,
        source_members: &[SemanticNodeId],
        target: SemanticNodeId,
    ) -> Option<Vec<SemanticNodeId>>;
    fn reduce_template_literal_nodes(
        &self,
        quasis: &[OwnedStr],
        args: &[SemanticNodeId],
        eval_context: crate::semantic_query::ProjectionReductionContext,
    ) -> Result<SemanticNodeId, crate::semantic_query::PartialReasonSet>;
    fn reduced_authored_relation_pair(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<(SemanticNodeId, SemanticNodeId)>;
    fn relate_arm_member(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        intersection_target_arm: bool,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult;
    fn relate_function(
        &self,
        source: SemanticNodeId,
        source_result: FunctionResult,
        target: SemanticNodeId,
        target_result: FunctionResult,
        kind: crate::semantic_query::SignatureKind,
        method_target: bool,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult;
    fn relate_global_function_carrier(
        &self,
        source_data: &SemanticNodeData,
        target_data: &SemanticNodeData,
        bindings: &[InferBinding],
    ) -> Option<RelationResult>;
    fn relate_indexed_object_unions(
        &self,
        sources: &[SemanticNodeId],
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult>;
    fn relate_intersection_source(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        members: &[SemanticNodeId],
        object_target: bool,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult;
    fn relate_member(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        position: InferPosition,
    ) -> RelationResult;
    fn relate_nested_pair(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        kind: DescendKind,
        bindings: &mut Vec<InferBinding>,
        work: &mut Vec<RelateWork>,
        results: &mut Vec<RelationResult>,
    );
    fn relate_object_nodes(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult;
    /// [`Self::relate_object_nodes`] on a frame whose needs run `depth`
    /// deep: a property pair's sub-relation that must wait on a read stops
    /// the comparison, held.
    fn relate_object_nodes_staged(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        depth: u32,
    ) -> Staged<HeldRelation>;
    /// A covariant [`Self::relate_member`] on a frame whose needs run
    /// `depth` deep: a sub-relation that must wait on a read stops, held.
    fn relate_member_staged(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        depth: u32,
    ) -> Staged<HeldRelation>;
    /// Advance the item a worklist stopped inside with `delivery`.
    fn advance_held_relation(
        &self,
        held: HeldRelation,
        delivery: Option<HelperDelivery>,
        bindings: &mut Vec<InferBinding>,
        depth: u32,
    ) -> Staged<HeldRelation>;
    fn relate_object_to_signature(
        &self,
        source: &SurfaceView,
        target_kind: crate::semantic_query::SignatureKind,
        target_sig: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult;
    fn relate_signature_source_to_object(
        &self,
        source_sig: SemanticNodeId,
        source_kind: crate::semantic_query::SignatureKind,
        target: &SurfaceView,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult;
    fn relate_string_literal_and_template(
        &self,
        source_data: &SemanticNodeData,
        target_data: &SemanticNodeData,
        bindings: &[InferBinding],
    ) -> Option<RelationResult>;
    fn relate_to_union_target(
        &self,
        source: SemanticNodeId,
        members: &[SemanticNodeId],
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult;
    fn relate_intersection_target(
        &self,
        source: SemanticNodeId,
        members: &[SemanticNodeId],
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult;
    fn relate_unknown_source(
        &self,
        target: SemanticNodeId,
        target_data: &SemanticNodeData,
        strict_null_checks: bool,
    ) -> Option<PairStep>;
    fn relation_current_occurrence(&self) -> InferenceOccurrence;
    fn relation_deposit(
        &self,
        param_node: SemanticNodeId,
        bound: SemanticNodeId,
        occurrence: InferenceOccurrence,
    ) -> bool;
    fn relation_deposit_slice(
        &self,
        param_node: SemanticNodeId,
        slice: SemanticNodeId,
        occurrence: InferenceOccurrence,
    ) -> bool;
    fn relation_nominal_leaf(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        relation: RelationKind,
        bindings: &[InferBinding],
    ) -> Option<NominalLeaf>;
    fn relation_reads_unread_marker(&self, source: SemanticNodeId, target: SemanticNodeId) -> bool;
    fn relation_session_active(&self) -> bool;
    fn relation_session_infers_parameter(&self, parameter: SemanticNodeId) -> bool;
    fn relation_session_checkpoint(&self) -> Option<SessionCheckpoint>;
    fn relation_session_rollback(&self, checkpoint: &Option<SessionCheckpoint>);
    fn relation_union_members(&self, members: &Arc<[SemanticNodeId]>) -> Arc<[SemanticNodeId]>;
    fn signature_relation_pair(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        kind: crate::semantic_query::SignatureKind,
    ) -> Option<(SemanticNodeId, SemanticNodeId)>;
    fn strict_subtype_mode(&self) -> bool;
    fn string_mapping_relation(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<bool>;
    fn subtype_mode(&self) -> bool;
    fn template_capture(
        &self,
        slice: SemanticNodeId,
        hole: SemanticNodeId,
    ) -> Option<SemanticNodeId>;
    fn template_infer_pattern_over_string(&self, target: SemanticNodeId) -> Option<SemanticNodeId>;
    fn template_infer_pattern_slices(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<Option<Vec<(SemanticNodeId, SemanticNodeId)>>>;
    fn template_is_settled(&self, node: SemanticNodeId) -> bool;
    fn template_pattern_accepts(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<bool>;
    fn try_identical_open_program_result(
        &self,
        node: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult>;
    fn try_object_spread_program_relation(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult>;
    fn try_relation_projection(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut [InferBinding],
        occurrence: InferenceOccurrence,
    ) -> Option<RelationResult>;
    fn tuple_slots(&self, elements: &[crate::semantic_query::TupleElement]) -> Vec<TupleSlot>;
    fn infer_union_candidates(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult>;
    fn union_source_inferred_to_naked_parameter(
        &self,
        source: &[SemanticNodeId],
        target: SemanticNodeId,
    ) -> Option<NakedUnionInference>;
    fn unwrap_identity_carrier_for_relation(&self, id: SemanticNodeId) -> IdentityCarrierUnwrap;
    fn valid_for_template_placeholder(
        &self,
        slice: SemanticNodeId,
        hole: SemanticNodeId,
    ) -> Option<bool>;
    fn variance_marker_pair(&self, source: SemanticNodeId, target: SemanticNodeId) -> MarkerPair;
    fn weak_target_rejects(&self, source: SemanticNodeId, target: SemanticNodeId) -> bool;
    fn relation_strict_config(&self) -> StrictFamilyConfig;
    /// The union of `members`, through the shared ordered reducer.
    fn relation_intern_union(&self, members: &[SemanticNodeId]) -> SemanticNodeId;
    fn reduce_merged_declaration(&self, contributors: &[SemanticNodeId]) -> SemanticNodeId;
}
impl<C: crate::resolver_core::ResolverCapabilities> RelationDemandDriver
    for ProjectSemanticDispatch<'_, C>
{
    type Observe = C::Observe;
    fn relate_literal_to_union(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &[InferBinding],
    ) -> Option<RelationResult> {
        ProjectSemanticDispatch::relate_literal_to_union(self, source, target, bindings)
    }
    fn relate_literal_union_to_union(
        &self,
        members: &[SemanticNodeId],
        target: SemanticNodeId,
        bindings: &[InferBinding],
    ) -> Option<RelationResult> {
        ProjectSemanticDispatch::relate_literal_union_to_union(self, members, target, bindings)
    }
    fn apparent_source_step(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<PairStep> {
        ProjectSemanticDispatch::apparent_source_step(self, source, target)
    }
    fn charge_relation_work(&self, units: u64) -> bool {
        ProjectSemanticDispatch::charge_relation_work(self, units)
    }
    fn implicit_index_rejects(&self, source: SemanticNodeId, target: SemanticNodeId) -> bool {
        ProjectSemanticDispatch::implicit_index_rejects(self, source, target)
    }
    fn inferable_variadics(
        &self,
        elements: &[crate::semantic_query::TupleElement],
    ) -> Option<super::inference::VariadicElementFacts> {
        ProjectSemanticDispatch::inferable_variadics(self, elements)
    }
    fn spread_fixed_arity(&self, node: SemanticNodeId) -> Option<usize> {
        ProjectSemanticDispatch::spread_fixed_arity(self, node)
    }
    fn intern_normalized_union_or_intersection(
        &self,
        members: &[SemanticNodeId],
        is_union: bool,
    ) -> SemanticNodeId {
        ProjectSemanticDispatch::intern_normalized_union_or_intersection(self, members, is_union)
    }
    fn reduced_intersection_terminal(
        &self,
        source: SemanticNodeId,
        arms: &[SemanticNodeId],
    ) -> Option<SemanticNodeId> {
        ProjectSemanticDispatch::reduced_intersection_terminal(
            self,
            source,
            arms,
            super::build::IntersectionDenotationDemand::Operand,
        )
    }
    fn leave_inline_recursion(&self) {
        ProjectSemanticDispatch::leave_inline_recursion(self)
    }
    fn matched_union_inference(
        &self,
        source: SemanticNodeId,
        parameter: SemanticNodeId,
        bindings: &[InferBinding],
    ) -> RelationResult {
        ProjectSemanticDispatch::matched_union_inference(self, source, parameter, bindings)
    }
    fn node_is_nominal_typeof(&self, node: SemanticNodeId) -> bool {
        ProjectSemanticDispatch::node_is_nominal_typeof(self, node)
    }
    fn nonprimitive_source_step(&self, source: SemanticNodeId, target: SemanticNodeId) -> PairStep {
        ProjectSemanticDispatch::nonprimitive_source_step(self, source, target)
    }
    fn null_deposits_into(&self, target: &SemanticNodeData) -> bool {
        ProjectSemanticDispatch::null_deposits_into(self, target)
    }
    fn positional_union_targets(
        &self,
        source_members: &[SemanticNodeId],
        target: SemanticNodeId,
    ) -> Option<Vec<SemanticNodeId>> {
        ProjectSemanticDispatch::positional_union_targets(self, source_members, target)
    }
    fn reduce_template_literal_nodes(
        &self,
        quasis: &[OwnedStr],
        args: &[SemanticNodeId],
        eval_context: crate::semantic_query::ProjectionReductionContext,
    ) -> Result<SemanticNodeId, crate::semantic_query::PartialReasonSet> {
        ProjectSemanticDispatch::reduce_template_literal_nodes(self, quasis, args, eval_context)
    }
    fn reduced_authored_relation_pair(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<(SemanticNodeId, SemanticNodeId)> {
        ProjectSemanticDispatch::reduced_authored_relation_pair(self, source, target)
    }
    fn relate_arm_member(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        intersection_target_arm: bool,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        ProjectSemanticDispatch::relate_arm_member(
            self,
            source,
            target,
            intersection_target_arm,
            bindings,
        )
    }
    fn relate_function(
        &self,
        source: SemanticNodeId,
        source_result: FunctionResult,
        target: SemanticNodeId,
        target_result: FunctionResult,
        kind: crate::semantic_query::SignatureKind,
        method_target: bool,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        ProjectSemanticDispatch::relate_function(
            self,
            source,
            source_result,
            target,
            target_result,
            kind,
            method_target,
            bindings,
        )
    }
    fn relate_global_function_carrier(
        &self,
        source_data: &SemanticNodeData,
        target_data: &SemanticNodeData,
        bindings: &[InferBinding],
    ) -> Option<RelationResult> {
        ProjectSemanticDispatch::relate_global_function_carrier(
            self,
            source_data,
            target_data,
            bindings,
        )
    }
    fn relate_indexed_object_unions(
        &self,
        sources: &[SemanticNodeId],
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult> {
        ProjectSemanticDispatch::relate_indexed_object_unions(self, sources, target, bindings)
    }
    fn relate_intersection_source(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        members: &[SemanticNodeId],
        object_target: bool,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        ProjectSemanticDispatch::relate_intersection_source(
            self,
            source,
            target,
            members,
            object_target,
            bindings,
        )
    }
    fn relate_member(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        position: InferPosition,
    ) -> RelationResult {
        ProjectSemanticDispatch::relate_member(self, source, target, bindings, position)
    }
    fn relate_nested_pair(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        kind: DescendKind,
        bindings: &mut Vec<InferBinding>,
        work: &mut Vec<RelateWork>,
        results: &mut Vec<RelationResult>,
    ) {
        ProjectSemanticDispatch::relate_nested_pair(
            self, source, target, kind, bindings, work, results,
        )
    }
    fn relate_object_nodes(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        ProjectSemanticDispatch::relate_object_nodes(self, source, target, bindings)
    }
    fn relate_object_nodes_staged(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        depth: u32,
    ) -> Staged<HeldRelation> {
        ProjectSemanticDispatch::relate_object_nodes_staged(self, source, target, bindings, depth)
    }
    fn relate_member_staged(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        depth: u32,
    ) -> Staged<HeldRelation> {
        match self.begin_staged_member(source, target, bindings, depth) {
            Staged::Done(result) => Staged::Done(result),
            Staged::Held(stop) => {
                let (member, request) = *stop;
                Staged::Held(Box::new((HeldRelation::Member(member), request)))
            }
        }
    }
    fn advance_held_relation(
        &self,
        held: HeldRelation,
        delivery: Option<HelperDelivery>,
        bindings: &mut Vec<InferBinding>,
        depth: u32,
    ) -> Staged<HeldRelation> {
        ProjectSemanticDispatch::advance_held_relation(self, held, delivery, bindings, depth)
    }
    fn relate_object_to_signature(
        &self,
        source: &SurfaceView,
        target_kind: crate::semantic_query::SignatureKind,
        target_sig: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        ProjectSemanticDispatch::relate_object_to_signature(
            self,
            source,
            target_kind,
            target_sig,
            bindings,
        )
    }
    fn relate_signature_source_to_object(
        &self,
        source_sig: SemanticNodeId,
        source_kind: crate::semantic_query::SignatureKind,
        target: &SurfaceView,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        ProjectSemanticDispatch::relate_signature_source_to_object(
            self,
            source_sig,
            source_kind,
            target,
            bindings,
        )
    }
    fn relate_string_literal_and_template(
        &self,
        source_data: &SemanticNodeData,
        target_data: &SemanticNodeData,
        bindings: &[InferBinding],
    ) -> Option<RelationResult> {
        ProjectSemanticDispatch::relate_string_literal_and_template(
            self,
            source_data,
            target_data,
            bindings,
        )
    }
    fn relate_to_union_target(
        &self,
        source: SemanticNodeId,
        members: &[SemanticNodeId],
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        ProjectSemanticDispatch::relate_to_union_target(self, source, members, bindings)
    }
    fn relate_intersection_target(
        &self,
        source: SemanticNodeId,
        members: &[SemanticNodeId],
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        ProjectSemanticDispatch::relate_intersection_target(self, source, members, bindings)
    }
    fn relate_unknown_source(
        &self,
        target: SemanticNodeId,
        target_data: &SemanticNodeData,
        strict_null_checks: bool,
    ) -> Option<PairStep> {
        ProjectSemanticDispatch::relate_unknown_source(
            self,
            target,
            target_data,
            strict_null_checks,
        )
    }
    fn relation_current_occurrence(&self) -> InferenceOccurrence {
        ProjectSemanticDispatch::relation_current_occurrence(self)
    }
    fn relation_deposit(
        &self,
        param_node: SemanticNodeId,
        bound: SemanticNodeId,
        occurrence: InferenceOccurrence,
    ) -> bool {
        ProjectSemanticDispatch::relation_deposit(self, param_node, bound, occurrence)
    }
    fn relation_deposit_slice(
        &self,
        param_node: SemanticNodeId,
        slice: SemanticNodeId,
        occurrence: InferenceOccurrence,
    ) -> bool {
        ProjectSemanticDispatch::relation_deposit_slice(self, param_node, slice, occurrence)
    }
    fn relation_nominal_leaf(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        relation: RelationKind,
        bindings: &[InferBinding],
    ) -> Option<NominalLeaf> {
        ProjectSemanticDispatch::relation_nominal_leaf(self, source, target, relation, bindings)
    }
    fn relation_reads_unread_marker(&self, source: SemanticNodeId, target: SemanticNodeId) -> bool {
        ProjectSemanticDispatch::relation_reads_unread_marker(self, source, target)
    }
    fn relation_session_active(&self) -> bool {
        ProjectSemanticDispatch::relation_session_active(self)
    }
    fn relation_session_infers_parameter(&self, parameter: SemanticNodeId) -> bool {
        ProjectSemanticDispatch::relation_session_infers_parameter(self, parameter)
    }
    fn relation_session_checkpoint(&self) -> Option<SessionCheckpoint> {
        ProjectSemanticDispatch::relation_session_checkpoint(self)
    }
    fn relation_session_rollback(&self, checkpoint: &Option<SessionCheckpoint>) {
        ProjectSemanticDispatch::relation_session_rollback(self, checkpoint)
    }
    fn relation_union_members(&self, members: &Arc<[SemanticNodeId]>) -> Arc<[SemanticNodeId]> {
        ProjectSemanticDispatch::relation_union_members(self, members)
    }
    fn signature_relation_pair(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        kind: crate::semantic_query::SignatureKind,
    ) -> Option<(SemanticNodeId, SemanticNodeId)> {
        ProjectSemanticDispatch::signature_relation_pair(self, source, target, kind)
    }
    fn strict_subtype_mode(&self) -> bool {
        ProjectSemanticDispatch::strict_subtype_mode(self)
    }
    fn string_mapping_relation(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<bool> {
        ProjectSemanticDispatch::string_mapping_relation(self, source, target)
    }
    fn subtype_mode(&self) -> bool {
        ProjectSemanticDispatch::subtype_mode(self)
    }
    fn template_capture(
        &self,
        slice: SemanticNodeId,
        hole: SemanticNodeId,
    ) -> Option<SemanticNodeId> {
        ProjectSemanticDispatch::template_capture(self, slice, hole)
    }
    fn template_infer_pattern_over_string(&self, target: SemanticNodeId) -> Option<SemanticNodeId> {
        ProjectSemanticDispatch::template_infer_pattern_over_string(self, target)
    }
    fn template_infer_pattern_slices(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<Option<Vec<(SemanticNodeId, SemanticNodeId)>>> {
        ProjectSemanticDispatch::template_infer_pattern_slices(self, source, target)
    }
    fn template_is_settled(&self, node: SemanticNodeId) -> bool {
        ProjectSemanticDispatch::template_is_settled(self, node)
    }
    fn template_pattern_accepts(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<bool> {
        ProjectSemanticDispatch::template_pattern_accepts(self, source, target)
    }
    fn try_identical_open_program_result(
        &self,
        node: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult> {
        ProjectSemanticDispatch::try_identical_open_program_result(self, node, bindings)
    }
    fn try_object_spread_program_relation(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult> {
        ProjectSemanticDispatch::try_object_spread_program_relation(self, source, target, bindings)
    }
    fn try_relation_projection(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut [InferBinding],
        occurrence: InferenceOccurrence,
    ) -> Option<RelationResult> {
        ProjectSemanticDispatch::try_relation_projection(self, source, target, bindings, occurrence)
    }
    fn tuple_slots(&self, elements: &[crate::semantic_query::TupleElement]) -> Vec<TupleSlot> {
        ProjectSemanticDispatch::tuple_slots(self, elements)
    }
    fn infer_union_candidates(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult> {
        ProjectSemanticDispatch::infer_union_candidates(self, source, target, bindings)
    }

    fn union_source_inferred_to_naked_parameter(
        &self,
        source: &[SemanticNodeId],
        target: SemanticNodeId,
    ) -> Option<NakedUnionInference> {
        ProjectSemanticDispatch::union_source_inferred_to_naked_parameter(self, source, target)
    }
    fn unwrap_identity_carrier_for_relation(&self, id: SemanticNodeId) -> IdentityCarrierUnwrap {
        ProjectSemanticDispatch::unwrap_identity_carrier_for_relation(self, id)
    }
    fn valid_for_template_placeholder(
        &self,
        slice: SemanticNodeId,
        hole: SemanticNodeId,
    ) -> Option<bool> {
        ProjectSemanticDispatch::valid_for_template_placeholder(self, slice, hole)
    }
    fn variance_marker_pair(&self, source: SemanticNodeId, target: SemanticNodeId) -> MarkerPair {
        ProjectSemanticDispatch::variance_marker_pair(self, source, target)
    }
    fn weak_target_rejects(&self, source: SemanticNodeId, target: SemanticNodeId) -> bool {
        ProjectSemanticDispatch::weak_target_rejects(self, source, target)
    }
    fn relation_strict_config(&self) -> StrictFamilyConfig {
        ProjectSemanticDispatch::relation_strict_config(self)
    }
    fn relation_intern_union(&self, members: &[SemanticNodeId]) -> SemanticNodeId {
        self.intern_normalized_union_or_intersection(members, true)
    }
    fn reduce_merged_declaration(&self, contributors: &[SemanticNodeId]) -> SemanticNodeId {
        super::walk::reduce_merged_decl_with_graph(self.graph(), contributors)
    }
}
/// A structural frame can read/intern arena nodes and submit typed demands;
/// query leases and transaction state remain private to the root driver.
struct RelationCx<'a, D: RelationDemandDriver> {
    driver: &'a D,
    arena: super::arena_ops::ArenaOps<'a, D::Observe>,
}
impl<'a, C: crate::resolver_core::ResolverCapabilities>
    RelationCx<'a, ProjectSemanticDispatch<'a, C>>
{
    fn new(driver: &'a ProjectSemanticDispatch<'a, C>) -> Self {
        Self {
            driver,
            arena: super::arena_ops::ArenaOps::new(driver.graph()),
        }
    }
}
impl<D: RelationDemandDriver> RelationCx<'_, D> {
    fn relate_literal_to_union(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &[InferBinding],
    ) -> Option<RelationResult> {
        self.driver
            .relate_literal_to_union(source, target, bindings)
    }
    fn relate_literal_union_to_union(
        &self,
        members: &[SemanticNodeId],
        target: SemanticNodeId,
        bindings: &[InferBinding],
    ) -> Option<RelationResult> {
        self.driver
            .relate_literal_union_to_union(members, target, bindings)
    }
    fn graph(&self) -> &super::arena_ops::ArenaOps<'_, D::Observe> {
        &self.arena
    }
    /// The type the checker relates an indexed access of a rigid type
    /// parameter as (`getConstraintOfIndexedAccess`): `T["a"]` is the same
    /// access of `T`'s constraint, `T["a"]["b"]` the access of that one's,
    /// and `unknown` when `T` declares none — every access of an
    /// unconstrained parameter is unconstrained. `None` for any other
    /// operand, and for a computed index of a constrained parameter, whose
    /// constraint reads the index's own first.
    fn rigid_indexed_access_constraint(&self, data: &SemanticNodeData) -> Option<SemanticNodeId> {
        let SemanticNodeData::IndexedAccess { object, index, .. } = data else {
            return None;
        };
        let graph = self.graph();
        let object_data = graph.node_data(*object)?;
        let constraint = match object_data.as_ref() {
            SemanticNodeData::TypeParam { constraint, .. } => *constraint,
            access @ SemanticNodeData::IndexedAccess { .. } => {
                let constraint = self.rigid_indexed_access_constraint(access)?;
                let unconstrained = matches!(
                    graph.node_data(constraint).as_deref(),
                    Some(SemanticNodeData::Primitive(PrimitiveKind::Unknown))
                );
                (!unconstrained).then_some(constraint)
            }
            _ => return None,
        };
        Some(match (constraint, index) {
            (None, _) => graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::Unknown)),
            (Some(_), IndexKey::Computed(_)) => return None,
            (Some(constraint), index) => graph.intern_node(SemanticNodeData::IndexedAccess {
                object: constraint,
                index: index.clone(),
                origin: crate::semantic_query::IndexedAccessOrigin::Composed,
            }),
        })
    }
    fn apparent_source_step(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<PairStep> {
        self.driver.apparent_source_step(source, target)
    }
    fn charge_relation_work(&self, units: u64) -> bool {
        self.driver.charge_relation_work(units)
    }
    fn implicit_index_rejects(&self, source: SemanticNodeId, target: SemanticNodeId) -> bool {
        self.driver.implicit_index_rejects(source, target)
    }
    fn inferable_variadics(
        &self,
        elements: &[crate::semantic_query::TupleElement],
    ) -> Option<super::inference::VariadicElementFacts> {
        self.driver.inferable_variadics(elements)
    }
    fn spread_fixed_arity(&self, node: SemanticNodeId) -> Option<usize> {
        self.driver.spread_fixed_arity(node)
    }
    fn intern_normalized_union_or_intersection(
        &self,
        members: &[SemanticNodeId],
        is_union: bool,
    ) -> SemanticNodeId {
        self.driver
            .intern_normalized_union_or_intersection(members, is_union)
    }
    fn reduced_intersection_terminal(
        &self,
        source: SemanticNodeId,
        arms: &[SemanticNodeId],
    ) -> Option<SemanticNodeId> {
        self.driver.reduced_intersection_terminal(source, arms)
    }
    fn leave_inline_recursion(&self) {
        self.driver.leave_inline_recursion()
    }
    fn matched_union_inference(
        &self,
        source: SemanticNodeId,
        parameter: SemanticNodeId,
        bindings: &[InferBinding],
    ) -> RelationResult {
        self.driver
            .matched_union_inference(source, parameter, bindings)
    }
    fn node_is_nominal_typeof(&self, node: SemanticNodeId) -> bool {
        self.driver.node_is_nominal_typeof(node)
    }
    fn nonprimitive_source_step(&self, source: SemanticNodeId, target: SemanticNodeId) -> PairStep {
        self.driver.nonprimitive_source_step(source, target)
    }
    fn null_deposits_into(&self, target: &SemanticNodeData) -> bool {
        self.driver.null_deposits_into(target)
    }
    fn positional_union_targets(
        &self,
        source_members: &[SemanticNodeId],
        target: SemanticNodeId,
    ) -> Option<Vec<SemanticNodeId>> {
        self.driver.positional_union_targets(source_members, target)
    }
    fn reduce_template_literal_nodes(
        &self,
        quasis: &[OwnedStr],
        args: &[SemanticNodeId],
        eval_context: crate::semantic_query::ProjectionReductionContext,
    ) -> Result<SemanticNodeId, crate::semantic_query::PartialReasonSet> {
        self.driver
            .reduce_template_literal_nodes(quasis, args, eval_context)
    }
    fn reduced_authored_relation_pair(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<(SemanticNodeId, SemanticNodeId)> {
        self.driver.reduced_authored_relation_pair(source, target)
    }
    fn relate_arm_member(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        intersection_target_arm: bool,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        self.driver
            .relate_arm_member(source, target, intersection_target_arm, bindings)
    }
    fn relate_function(
        &self,
        source: SemanticNodeId,
        source_result: FunctionResult,
        target: SemanticNodeId,
        target_result: FunctionResult,
        kind: crate::semantic_query::SignatureKind,
        method_target: bool,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        self.driver.relate_function(
            source,
            source_result,
            target,
            target_result,
            kind,
            method_target,
            bindings,
        )
    }
    fn relate_global_function_carrier(
        &self,
        source_data: &SemanticNodeData,
        target_data: &SemanticNodeData,
        bindings: &[InferBinding],
    ) -> Option<RelationResult> {
        self.driver
            .relate_global_function_carrier(source_data, target_data, bindings)
    }
    fn relate_indexed_object_unions(
        &self,
        sources: &[SemanticNodeId],
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult> {
        self.driver
            .relate_indexed_object_unions(sources, target, bindings)
    }
    fn relate_intersection_source(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        members: &[SemanticNodeId],
        object_target: bool,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        self.driver
            .relate_intersection_source(source, target, members, object_target, bindings)
    }
    fn relate_member(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        position: InferPosition,
    ) -> RelationResult {
        self.driver
            .relate_member(source, target, bindings, position)
    }
    fn relate_nested_pair(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        kind: DescendKind,
        bindings: &mut Vec<InferBinding>,
        work: &mut Vec<RelateWork>,
        results: &mut Vec<RelationResult>,
    ) {
        self.driver
            .relate_nested_pair(source, target, kind, bindings, work, results)
    }
    fn relate_object_nodes(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        self.driver.relate_object_nodes(source, target, bindings)
    }
    fn relate_object_to_signature(
        &self,
        source: &SurfaceView,
        target_kind: crate::semantic_query::SignatureKind,
        target_sig: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        self.driver
            .relate_object_to_signature(source, target_kind, target_sig, bindings)
    }
    fn relate_signature_source_to_object(
        &self,
        source_sig: SemanticNodeId,
        source_kind: crate::semantic_query::SignatureKind,
        target: &SurfaceView,
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        self.driver
            .relate_signature_source_to_object(source_sig, source_kind, target, bindings)
    }
    fn relate_string_literal_and_template(
        &self,
        source_data: &SemanticNodeData,
        target_data: &SemanticNodeData,
        bindings: &[InferBinding],
    ) -> Option<RelationResult> {
        self.driver
            .relate_string_literal_and_template(source_data, target_data, bindings)
    }
    fn relate_to_union_target(
        &self,
        source: SemanticNodeId,
        members: &[SemanticNodeId],
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        self.driver
            .relate_to_union_target(source, members, bindings)
    }
    fn relate_intersection_target(
        &self,
        source: SemanticNodeId,
        members: &[SemanticNodeId],
        bindings: &mut Vec<InferBinding>,
    ) -> RelationResult {
        self.driver
            .relate_intersection_target(source, members, bindings)
    }
    fn relate_unknown_source(
        &self,
        target: SemanticNodeId,
        target_data: &SemanticNodeData,
        strict_null_checks: bool,
    ) -> Option<PairStep> {
        self.driver
            .relate_unknown_source(target, target_data, strict_null_checks)
    }
    fn relation_current_occurrence(&self) -> InferenceOccurrence {
        self.driver.relation_current_occurrence()
    }
    fn relation_deposit(
        &self,
        param_node: SemanticNodeId,
        bound: SemanticNodeId,
        occurrence: InferenceOccurrence,
    ) -> bool {
        self.driver.relation_deposit(param_node, bound, occurrence)
    }
    fn relation_deposit_slice(
        &self,
        param_node: SemanticNodeId,
        slice: SemanticNodeId,
        occurrence: InferenceOccurrence,
    ) -> bool {
        self.driver
            .relation_deposit_slice(param_node, slice, occurrence)
    }
    fn relation_nominal_leaf(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        relation: RelationKind,
        bindings: &[InferBinding],
    ) -> Option<NominalLeaf> {
        self.driver
            .relation_nominal_leaf(source, target, relation, bindings)
    }
    fn relation_reads_unread_marker(&self, source: SemanticNodeId, target: SemanticNodeId) -> bool {
        self.driver.relation_reads_unread_marker(source, target)
    }
    fn relation_session_active(&self) -> bool {
        self.driver.relation_session_active()
    }
    fn relation_session_infers_parameter(&self, parameter: SemanticNodeId) -> bool {
        self.driver.relation_session_infers_parameter(parameter)
    }
    fn relation_session_checkpoint(&self) -> Option<SessionCheckpoint> {
        self.driver.relation_session_checkpoint()
    }
    fn relation_session_rollback(&self, checkpoint: &Option<SessionCheckpoint>) {
        self.driver.relation_session_rollback(checkpoint)
    }
    fn relation_union_members(&self, members: &Arc<[SemanticNodeId]>) -> Arc<[SemanticNodeId]> {
        self.driver.relation_union_members(members)
    }
    fn signature_relation_pair(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        kind: crate::semantic_query::SignatureKind,
    ) -> Option<(SemanticNodeId, SemanticNodeId)> {
        self.driver.signature_relation_pair(source, target, kind)
    }
    fn strict_subtype_mode(&self) -> bool {
        self.driver.strict_subtype_mode()
    }
    fn string_mapping_relation(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<bool> {
        self.driver.string_mapping_relation(source, target)
    }
    fn subtype_mode(&self) -> bool {
        self.driver.subtype_mode()
    }
    fn template_capture(
        &self,
        slice: SemanticNodeId,
        hole: SemanticNodeId,
    ) -> Option<SemanticNodeId> {
        self.driver.template_capture(slice, hole)
    }
    fn template_infer_pattern_over_string(&self, target: SemanticNodeId) -> Option<SemanticNodeId> {
        self.driver.template_infer_pattern_over_string(target)
    }
    fn template_infer_pattern_slices(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<Option<Vec<(SemanticNodeId, SemanticNodeId)>>> {
        self.driver.template_infer_pattern_slices(source, target)
    }
    fn template_is_settled(&self, node: SemanticNodeId) -> bool {
        self.driver.template_is_settled(node)
    }
    fn template_pattern_accepts(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Option<bool> {
        self.driver.template_pattern_accepts(source, target)
    }
    fn try_identical_open_program_result(
        &self,
        node: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult> {
        self.driver
            .try_identical_open_program_result(node, bindings)
    }
    fn try_object_spread_program_relation(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult> {
        self.driver
            .try_object_spread_program_relation(source, target, bindings)
    }
    fn try_relation_projection(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut [InferBinding],
        occurrence: InferenceOccurrence,
    ) -> Option<RelationResult> {
        self.driver
            .try_relation_projection(source, target, bindings, occurrence)
    }
    fn tuple_slots(&self, elements: &[crate::semantic_query::TupleElement]) -> Vec<TupleSlot> {
        self.driver.tuple_slots(elements)
    }
    fn infer_union_candidates(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
    ) -> Option<RelationResult> {
        self.driver.infer_union_candidates(source, target, bindings)
    }

    fn union_source_inferred_to_naked_parameter(
        &self,
        source: &[SemanticNodeId],
        target: SemanticNodeId,
    ) -> Option<NakedUnionInference> {
        self.driver
            .union_source_inferred_to_naked_parameter(source, target)
    }
    fn unwrap_identity_carrier_for_relation(&self, id: SemanticNodeId) -> IdentityCarrierUnwrap {
        self.driver.unwrap_identity_carrier_for_relation(id)
    }
    fn valid_for_template_placeholder(
        &self,
        slice: SemanticNodeId,
        hole: SemanticNodeId,
    ) -> Option<bool> {
        self.driver.valid_for_template_placeholder(slice, hole)
    }
    fn variance_marker_pair(&self, source: SemanticNodeId, target: SemanticNodeId) -> MarkerPair {
        self.driver.variance_marker_pair(source, target)
    }
    fn weak_target_rejects(&self, source: SemanticNodeId, target: SemanticNodeId) -> bool {
        self.driver.weak_target_rejects(source, target)
    }
    fn relation_strict_config(&self) -> StrictFamilyConfig {
        self.driver.relation_strict_config()
    }
    fn relation_intern_union(&self, members: &[SemanticNodeId]) -> SemanticNodeId {
        self.driver.relation_intern_union(members)
    }
    fn reduce_merged_declaration(&self, contributors: &[SemanticNodeId]) -> SemanticNodeId {
        self.driver.reduce_merged_declaration(contributors)
    }
    fn relation_eval_requires_canonical_frame(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> bool {
        let graph = self.graph();
        let Some(source_data) = graph.node_data(source) else {
            return false;
        };
        if matches!(&*source_data, SemanticNodeData::Conditional { .. }) {
            return true;
        }
        let Some(target_data) = graph.node_data(target) else {
            return false;
        };
        if matches!(&*target_data, SemanticNodeData::Conditional { .. }) {
            return true;
        }
        // A class expression's instance relates through its surface, which
        // the framed relation reads: the inline expansion has no arm for it.
        let is_carrier = |data: &SemanticNodeData| {
            matches!(
                data,
                SemanticNodeData::DeclRef { .. }
                    | SemanticNodeData::InstantiationRef { .. }
                    | SemanticNodeData::ClassExpressionInstance { .. }
                    | SemanticNodeData::Mapped { .. }
                    | SemanticNodeData::KeyOf { .. }
                    | SemanticNodeData::IndexedAccess { .. }
                    | SemanticNodeData::Opaque(
                        QueryError::DeclPlaceholder { .. } | QueryError::RecursiveRef { .. }
                    )
            )
        };
        is_carrier(&source_data) || is_carrier(&target_data)
    }
    /// Relate a concrete array or tuple to a generic tuple whose variadic
    /// elements the active session infers, by the shared positional plan
    /// ([`crate::signature_kernel::tuple_inference_plan`]): each slice the
    /// plan assigns an inferable variadic deposits, and the concrete side
    /// relates position by position to the generic tuple with each such
    /// element replaced by its slice — or, when the plan infers nothing to
    /// it, by its constraint, as the checker relates the check to the
    /// pattern instantiated with the fixed inferences. `concrete` is `None`
    /// for an array, whose one rest position `concrete_slots` holds.
    #[allow(clippy::too_many_arguments)]
    fn relate_generic_tuple(
        &self,
        (concrete, concrete_slots): (
            Option<&Arc<[crate::semantic_query::TupleElement]>>,
            Vec<TupleSlot>,
        ),
        generic: &[crate::semantic_query::TupleElement],
        facts: &super::inference::VariadicElementFacts,
        generic_is_source: bool,
        bindings: &[InferBinding],
        work: &mut Vec<RelateWork>,
        results: &mut Vec<RelationResult>,
    ) {
        use crate::signature_kernel::{TupleElementKind, TupleInferenceStep, VariadicArityFacts};
        let graph = self.graph();
        let occurrence = self.relation_current_occurrence();
        let kind_of = |slot: &TupleSlot| match slot.kind {
            TupleSlotKind::Required => TupleElementKind::Required,
            TupleSlotKind::Optional => TupleElementKind::Optional,
            TupleSlotKind::Rest => TupleElementKind::Rest,
            TupleSlotKind::Variadic => TupleElementKind::Variadic,
        };
        let generic_slots = self.tuple_slots(generic);
        let concrete_kinds: Vec<TupleElementKind> = concrete_slots.iter().map(kind_of).collect();
        let generic_kinds: Vec<TupleElementKind> = generic_slots.iter().map(kind_of).collect();
        let plan = crate::signature_kernel::tuple_inference_plan(
            &concrete_kinds,
            concrete.is_some(),
            &generic_kinds,
            facts,
        );
        // Two variadics split at an implied arity tile the concrete middle
        // only when their slices neither overlap nor leave a gap. A split the
        // checker clamps (an implied arity overrunning the fixed ends) still
        // infers both halves, but the tuple instantiated with them is no
        // answer: the checker relates the arguments to the FIXED inferences,
        // which the call's post-fixation pass does.
        let split_is_partial = concrete.is_some_and(|concrete| {
            let (mut halves, mut covered, mut fixed, mut rest_array) = (0, 0, 0, false);
            for step in &plan {
                match *step {
                    TupleInferenceStep::Slice { start, end, .. } => {
                        halves += 1;
                        covered += concrete.len() - end - start;
                    }
                    TupleInferenceStep::RestArray { .. } => {
                        halves += 1;
                        rest_array = true;
                    }
                    TupleInferenceStep::Element { .. } => fixed += 1,
                    _ => {}
                }
            }
            halves > 1 && (rest_array || covered + fixed != concrete.len())
        });
        let mut inferred: Vec<Option<Vec<crate::semantic_query::TupleElement>>> =
            generic.iter().map(|_| None).collect();
        for step in plan {
            let (target, slice, slice_elements, slice_arity, speculative) = match step {
                TupleInferenceStep::Slice {
                    start,
                    end,
                    target,
                    speculative,
                } => {
                    let Some(concrete) = concrete else { continue };
                    let elements: Vec<crate::semantic_query::TupleElement> = concrete
                        [start..concrete.len() - end]
                        .iter()
                        .map(crate::semantic_query::TupleElement::copy)
                        .collect();
                    let slice = graph.intern_node(SemanticNodeData::Tuple {
                        elements: crate::semantic_query::PayloadArray::from(
                            elements
                                .iter()
                                .map(crate::semantic_query::TupleElement::copy)
                                .collect::<Vec<_>>()
                                .into_boxed_slice(),
                        ),
                        readonly: false,
                    });
                    let arity = Some(elements.len());
                    (target, slice, elements, arity, speculative)
                }
                TupleInferenceStep::RestElement { source, target }
                    if generic_kinds[target] == TupleElementKind::Variadic =>
                {
                    let slice = graph.intern_node(SemanticNodeData::Array {
                        element: concrete_slots[source].type_argument,
                        readonly: false,
                    });
                    let label = concrete.and_then(|concrete| concrete[source].label.clone());
                    let element = crate::semantic_query::TupleElement {
                        label,
                        value: slice,
                        optional: false,
                        rest: true,
                    };
                    (target, slice, vec![element], None, false)
                }
                TupleInferenceStep::RestArray { start, target } => {
                    let mut members = Vec::with_capacity(concrete_slots.len() - start);
                    for slot in &concrete_slots[start..] {
                        // A variadic member's element type is an indexed
                        // access the plan does not build.
                        if slot.kind == TupleSlotKind::Variadic {
                            results.push(RelationResult::Unknown);
                            return;
                        }
                        members.push(slot.type_argument);
                    }
                    let slice = graph.intern_node(SemanticNodeData::Array {
                        element: self.relation_intern_union(&members),
                        readonly: false,
                    });
                    let element = crate::semantic_query::TupleElement {
                        label: None,
                        value: slice,
                        optional: false,
                        rest: true,
                    };
                    (target, slice, vec![element], None, false)
                }
                // Matching structures infer elementwise: a variadic infers its
                // type argument to the variadic it faces, which keeps that
                // element in the instantiated tuple. That one element spreads
                // as many positions as its type fixes, not one.
                TupleInferenceStep::Element { source, target }
                    if generic_kinds[target] == TupleElementKind::Variadic =>
                {
                    let Some(concrete) = concrete else { continue };
                    let element = concrete[source].copy();
                    let arity = self.spread_fixed_arity(element.value);
                    (target, element.value, vec![element], arity, false)
                }
                // Every other inference is a positional one the relation below
                // makes as it relates the pair.
                _ => continue,
            };
            let Some(variadic) = facts.elements[target] else {
                continue;
            };
            if !self.relation_deposit_slice(
                variadic.param,
                slice,
                super::inference::slice_occurrence(occurrence, speculative),
            ) {
                results.push(RelationResult::Unknown);
                return;
            }
            // A slice of no fixed tuple constraint's arity (an array among
            // them) fails it, and the checker fixes the element to that
            // constraint.
            if facts
                .fixed_constraint_arity(target)
                .is_none_or(|arity| slice_arity == Some(arity))
            {
                inferred[target] = Some(slice_elements);
            }
        }
        if split_is_partial {
            results.push(RelationResult::Unknown);
            return;
        }
        let mut instantiated: Vec<crate::semantic_query::TupleElement> =
            Vec::with_capacity(generic.len());
        for (index, element) in generic.iter().enumerate() {
            if let Some(elements) = inferred[index].take() {
                instantiated.extend(elements);
                continue;
            }
            let Some(variadic) = facts.elements[index] else {
                instantiated.push(element.copy());
                continue;
            };
            let fallback = variadic.fallback;
            match graph.node_data(fallback).as_deref() {
                Some(SemanticNodeData::Tuple { elements, .. }) => instantiated.extend(
                    elements
                        .iter()
                        .map(crate::semantic_query::TupleElement::copy),
                ),
                Some(SemanticNodeData::Array { .. }) => {
                    instantiated.push(crate::semantic_query::TupleElement {
                        label: element.label.clone(),
                        value: fallback,
                        optional: false,
                        rest: true,
                    })
                }
                _ => {
                    results.push(RelationResult::Unknown);
                    return;
                }
            }
        }
        let instantiated_slots = self.tuple_slots(&instantiated);
        let pairs = if generic_is_source {
            tuple_position_pairs(&instantiated_slots, true, &concrete_slots)
        } else {
            tuple_position_pairs(&concrete_slots, concrete.is_some(), &instantiated_slots)
        };
        let Some(pairs) = pairs else {
            results.push(RelationResult::NotAssignable);
            return;
        };
        if pairs.is_empty() {
            results.push(assignable(bindings));
            return;
        }
        push_all_of(
            work,
            pairs
                .into_iter()
                .map(|(source, target)| RelateWork::Descend(source, target, DescendKind::Eval))
                .collect(),
        );
    }
    fn expand_array_tuple_pair(
        &self,
        (source, target): (SemanticNodeId, SemanticNodeId),
        (source_data, target_data): (&SemanticNodeData, &SemanticNodeData),
        bindings: &[InferBinding],
        work: &mut Vec<RelateWork>,
        results: &mut Vec<RelationResult>,
    ) -> bool {
        let occurrence = self.relation_current_occurrence();
        match (source_data, target_data) {
            (
                SemanticNodeData::Array {
                    element: s_el,
                    readonly: s_ro,
                },
                SemanticNodeData::Array {
                    element: t_el,
                    readonly: t_ro,
                },
            ) => {
                let (s_el, s_ro, t_el, t_ro) = (*s_el, *s_ro, *t_el, *t_ro);
                if !t_ro && s_ro {
                    results.push(RelationResult::NotAssignable);
                    return true;
                }
                // An array relates its element types COVARIANTLY, mutable
                // arrays included: the checker's measured variance of
                // `Array<T>` and `ReadonlyArray<T>` is covariant
                // (`string[]` is assignable to `(string | number)[]`, the
                // reverse is not).
                work.push(RelateWork::Descend(s_el, t_el, DescendKind::Eval));
                return true;
            }
            (
                SemanticNodeData::Tuple {
                    elements: s_els,
                    readonly: s_ro,
                },
                SemanticNodeData::Tuple {
                    elements: t_els,
                    readonly: t_ro,
                },
            ) => {
                let s_els = Arc::clone(s_els.as_arc());
                let t_els = Arc::clone(t_els.as_arc());
                let s_ro = *s_ro;
                let t_ro = *t_ro;
                if !t_ro && s_ro {
                    results.push(RelationResult::NotAssignable);
                    return true;
                }
                // A generic tuple whose variadic elements the active session
                // infers takes the shared positional plan: the concrete
                // tuple's slices infer to them, and the concrete tuple relates
                // to the generic one instantiated with what they inferred.
                // In a contravariant position (a parameter list) the generic
                // tuple is the source.
                let rest_on_source = matches!(occurrence.variance, VariancePhase::Contravariant);
                let (concrete, generic) = if rest_on_source {
                    (&t_els, &s_els)
                } else {
                    (&s_els, &t_els)
                };
                if let Some(facts) = self.inferable_variadics(generic) {
                    let concrete_slots = self.tuple_slots(concrete);
                    self.relate_generic_tuple(
                        (Some(concrete), concrete_slots),
                        generic,
                        &facts,
                        rest_on_source,
                        bindings,
                        work,
                        results,
                    );
                    return true;
                }
                let mut pairs: Vec<(SemanticNodeId, SemanticNodeId)> = Vec::new();
                let source_slots = self.tuple_slots(&s_els);
                let target_slots = self.tuple_slots(&t_els);
                match tuple_position_pairs(&source_slots, true, &target_slots) {
                    Some(positions) => pairs.extend(positions),
                    None => {
                        results.push(RelationResult::NotAssignable);
                        return true;
                    }
                }
                if pairs.is_empty() {
                    results.push(assignable(bindings));
                    return true;
                }
                // Tuple assignability is covariant elementwise — mutable
                // tuples included — exactly as TypeScript relates tuples:
                // `[1, 1]` satisfies `[number, number]`, and a generic
                // element (`[T, T]`) binds through the forward deposit. A
                // reverse (`target-element ≤ source-element`) leg would
                // reject literal-element sources and defer inference
                // elements, so no element pair evaluates one. The positions
                // pair up by the checker's arity rules
                // ([`tuple_position_pairs`]).
                let mut forward: Vec<RelateWork> = Vec::with_capacity(pairs.len() + 1);
                for (source_element, target_element) in pairs.iter().copied() {
                    forward.push(RelateWork::Descend(
                        source_element,
                        target_element,
                        DescendKind::Eval,
                    ));
                }
                push_all_of(work, forward);
                return true;
            }
            // Tuple ≤ Array: the tuple's number index — the union of its
            // element types — relates to the array's element.
            (
                SemanticNodeData::Tuple {
                    elements: s_els,
                    readonly: s_ro,
                },
                SemanticNodeData::Array {
                    element: t_el,
                    readonly: t_ro,
                },
            ) => {
                let s_els = Arc::clone(s_els.as_arc());
                let s_ro = *s_ro;
                let t_el = *t_el;
                let t_ro = *t_ro;
                if !t_ro && s_ro {
                    results.push(RelationResult::NotAssignable);
                    return true;
                }
                if s_els.is_empty() {
                    results.push(assignable(bindings));
                    return true;
                }
                // The positions relate as ONE union to the element, so an
                // inference takes it as one candidate (`inferFromIndexTypes`):
                // `first([1, "s"])` infers `string | number`. A variadic
                // element's number index is its whole array-like value against
                // the target array.
                let mut forward: Vec<RelateWork> = Vec::with_capacity(s_els.len() + 1);
                let mut positions: Vec<SemanticNodeId> = Vec::with_capacity(s_els.len());
                for slot in self.tuple_slots(&s_els) {
                    match slot.kind {
                        TupleSlotKind::Variadic => {
                            forward.push(RelateWork::Descend(slot.value, target, DescendKind::Eval))
                        }
                        _ => positions.push(slot.type_argument),
                    }
                }
                if !positions.is_empty() {
                    let index = self.intern_normalized_union_or_intersection(&positions, true);
                    forward.push(RelateWork::Descend(index, t_el, DescendKind::Eval));
                }
                push_all_of(work, forward);
                return true;
            }
            // Array ≤ Tuple: the array is one rest position, paired up by
            // the checker's tuple arity rules.
            (
                SemanticNodeData::Array {
                    element: s_el,
                    readonly: s_ro,
                },
                SemanticNodeData::Tuple {
                    elements: t_els,
                    readonly: t_ro,
                },
            ) => {
                let (s_el, s_ro, t_ro) = (*s_el, *s_ro, *t_ro);
                let t_els = Arc::clone(t_els.as_arc());
                if !t_ro && s_ro {
                    results.push(RelationResult::NotAssignable);
                    return true;
                }
                let source_slots = [TupleSlot {
                    kind: TupleSlotKind::Rest,
                    type_argument: s_el,
                    missing_removed: s_el,
                    value: source,
                }];
                if !matches!(occurrence.variance, VariancePhase::Contravariant) {
                    if let Some(facts) = self.inferable_variadics(&t_els) {
                        self.relate_generic_tuple(
                            (None, source_slots.to_vec()),
                            &t_els,
                            &facts,
                            false,
                            bindings,
                            work,
                            results,
                        );
                        return true;
                    }
                }
                let target_slots = self.tuple_slots(&t_els);
                let Some(pairs) = tuple_position_pairs(&source_slots, false, &target_slots) else {
                    results.push(RelationResult::NotAssignable);
                    return true;
                };
                if pairs.is_empty() {
                    results.push(assignable(bindings));
                    return true;
                }
                let mut forward: Vec<RelateWork> = Vec::with_capacity(pairs.len() + 1);
                for (source_element, target_element) in pairs.iter().copied() {
                    forward.push(RelateWork::Descend(
                        source_element,
                        target_element,
                        DescendKind::Eval,
                    ));
                }
                push_all_of(work, forward);
                return true;
            }
            _ => {}
        }
        false
    }
    fn decide_relation_worklist(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        intersection_target_arm: bool,
    ) -> RelationResult {
        match self.begin_relate_worklist(source, target, bindings, intersection_target_arm) {
            ControlFlow::Break(result) => result,
            ControlFlow::Continue(mut worklist) => {
                match self.run_relate_worklist(&mut worklist, bindings, None) {
                    Staged::Done(result) => result,
                    Staged::Held(_) => unreachable!("a worklist run in place makes no request"),
                }
            }
        }
    }

    /// The worklist of `(source, target)`, after the steps that decide the
    /// pair before it: a spread program, a projection, an unread marker,
    /// identity. `Break` is the verdict one of them decided.
    fn begin_relate_worklist(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        bindings: &mut Vec<InferBinding>,
        intersection_target_arm: bool,
    ) -> ControlFlow<RelationResult, RelateWorklist> {
        // Program recognition precedes the identity shortcut here exactly as
        // at the root and in `expand_pair`: an open program is never accepted
        // on node identity.
        if let Some(result) = self.try_object_spread_program_relation(source, target, bindings) {
            return ControlFlow::Break(result);
        }
        let occurrence = self.relation_current_occurrence();
        if let Some(result) = self.try_relation_projection(source, target, bindings, occurrence) {
            return ControlFlow::Break(result);
        }
        if self.relation_reads_unread_marker(source, target) {
            return ControlFlow::Break(RelationResult::Unknown);
        }
        if source == target {
            if let Some(result) = self.try_identical_open_program_result(source, bindings) {
                return ControlFlow::Break(result);
            }
            return ControlFlow::Break(assignable(bindings));
        }
        ControlFlow::Continue(RelateWorklist::new(source, target, intersection_target_arm))
    }

    /// Continue a worklist that stopped inside an item: the item first,
    /// entered with `delivery`, its result taken as it would have been had
    /// it never stopped; then the items left ([`Self::run_relate_worklist`]).
    /// No item is charged or related again.
    #[inline(never)]
    fn resume_relate_worklist(
        &self,
        worklist: &mut RelateWorklist,
        bindings: &mut Vec<InferBinding>,
        delivery: Option<HelperDelivery>,
        depth: u32,
    ) -> Staged<()> {
        if let Some(held) = worklist.held.take() {
            match self
                .driver
                .advance_held_relation(held, delivery, bindings, depth)
            {
                Staged::Done(result) => worklist.results.push(result),
                Staged::Held(stop) => {
                    let (held, request) = *stop;
                    worklist.held = Some(held);
                    return Staged::Held(Box::new(((), request)));
                }
            }
        }
        self.run_relate_worklist(worklist, bindings, Some(depth))
    }

    /// Relate the items of `worklist` until it is empty: its combined
    /// result. Every item is charged to the connected-work ledger; a refused
    /// charge leaves the relation `Unknown`. With `stops` (a frame's need
    /// depth) a canonical sub-relation or an object comparison that must
    /// wait on a read stops the worklist inside that item, held, with the
    /// request it stands at; driven in place (`stops: None`) it never
    /// stops.
    fn run_relate_worklist(
        &self,
        worklist: &mut RelateWorklist,
        bindings: &mut Vec<InferBinding>,
        stops: Option<u32>,
    ) -> Staged<()> {
        let RelateWorklist {
            work,
            results,
            held,
        } = worklist;
        verter_debug_assert!(held.is_none(), "a held item is resumed before the rest run");
        let mut hold = |item: Staged<HeldRelation>,
                        results: &mut Vec<RelationResult>|
         -> Option<HelperRequest> {
            match item {
                Staged::Done(result) => {
                    results.push(result);
                    None
                }
                Staged::Held(stop) => {
                    let (item, request) = *stop;
                    *held = Some(item);
                    Some(request)
                }
            }
        };
        while let Some(item) = work.pop() {
            // A sequence is charged once, however many items it relates.
            let charged = !matches!(item, RelateWork::AllOf { next, .. } if next > 0);
            if charged && !self.charge_relation_work(1) {
                return Staged::Done(RelationResult::Unknown);
            }
            match item {
                RelateWork::AllOf { items, next } => {
                    let index = next as usize;
                    let combined = if index == 0 {
                        assignable(&[])
                    } else {
                        let latest = results
                            .pop()
                            .expect("RelateWork::AllOf: result-stack underflow");
                        let combined = results
                            .pop()
                            .expect("RelateWork::AllOf: result-stack underflow");
                        // A later item's binding of a parameter takes
                        // precedence over an earlier one's.
                        result_and(latest, combined)
                    };
                    let decided = matches!(combined, RelationResult::NotAssignable)
                        && !self.relation_session_active();
                    results.push(combined);
                    if decided || index == items.len() {
                        continue;
                    }
                    work.push(RelateWork::AllOf {
                        items: Arc::clone(&items),
                        next: next + 1,
                    });
                    work.push(items[index].clone());
                }
                RelateWork::Expand(s, t, intersection_target_arm) => {
                    self.expand_pair(s, t, intersection_target_arm, bindings, work, results);
                }
                RelateWork::Eval(s, t) => {
                    if self.relation_eval_requires_canonical_frame(s, t) {
                        match stops {
                            None => results.push(self.relate_member(
                                s,
                                t,
                                bindings,
                                InferPosition::Covariant,
                            )),
                            Some(depth) => {
                                let staged =
                                    self.driver.relate_member_staged(s, t, bindings, depth);
                                if let Some(request) = hold(staged, results) {
                                    return Staged::Held(Box::new(((), request)));
                                }
                            }
                        }
                    } else {
                        self.expand_pair(s, t, false, bindings, work, results);
                    }
                }
                RelateWork::Arm(s, t) | RelateWork::TargetArm(s, t) => {
                    let target_arm = matches!(item, RelateWork::TargetArm(..));
                    if self.relation_eval_requires_canonical_frame(s, t)
                        || self.arm_pair_names_a_declaration_carrier(s, t)
                    {
                        results.push(self.relate_arm_member(s, t, target_arm, bindings));
                    } else {
                        self.expand_pair(s, t, target_arm, bindings, work, results);
                    }
                }
                RelateWork::PositionalArm {
                    source: s,
                    positional,
                    target: t,
                } => {
                    let checkpoint = self.relation_session_checkpoint();
                    let bindings_len = bindings.len();
                    match self.relate_member(s, positional, bindings, InferPosition::Covariant) {
                        result @ RelationResult::Assignable { .. } => results.push(result),
                        _ => {
                            self.relation_session_rollback(&checkpoint);
                            bindings.truncate(bindings_len);
                            work.push(RelateWork::Arm(s, t));
                        }
                    }
                }
                RelateWork::Descend(s, t, kind) => {
                    self.relate_nested_pair(s, t, kind, bindings, work, results);
                }
                RelateWork::Ascend => self.leave_inline_recursion(),
                RelateWork::Objects(s, t) => match stops {
                    None => results.push(self.relate_object_nodes(s, t, bindings)),
                    Some(depth) => {
                        let staged = self
                            .driver
                            .relate_object_nodes_staged(s, t, bindings, depth);
                        if let Some(request) = hold(staged, results) {
                            return Staged::Held(Box::new(((), request)));
                        }
                    }
                },
            }
        }
        Staged::Done(results.pop().unwrap_or(RelationResult::Unknown))
    }
    fn expand_pair(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
        intersection_target_arm: bool,
        bindings: &mut Vec<InferBinding>,
        work: &mut Vec<RelateWork>,
        results: &mut Vec<RelationResult>,
    ) {
        // A pair the checker relates as this very one — an alias or a merged
        // declaration unwrapped, an apparent type read — stays an
        // intersection target's arm when this pair is one.
        let same_pair = |source, target| {
            if intersection_target_arm {
                RelateWork::TargetArm(source, target)
            } else {
                RelateWork::Eval(source, target)
            }
        };
        // Program recognition precedes the identity shortcut, structural
        // shortcuts, inference deposits, and distribution — identical to the
        // root protocol. An open program is never accepted on node identity.
        let graph = self.graph();
        let source_data = match graph.node_data(source) {
            Some(d) => d,
            None => {
                results.push(RelationResult::Unknown);
                return;
            }
        };
        let target_data = match graph.node_data(target) {
            Some(d) => d,
            None => {
                results.push(RelationResult::Unknown);
                return;
            }
        };

        // ── Alias: unwrap transparently on either side ─────────────────
        if let SemanticNodeData::Alias(inner) = &*source_data {
            let inner = *inner;
            drop(source_data);
            drop(target_data);
            work.push(same_pair(inner, target));
            return;
        }
        if let SemanticNodeData::Alias(inner) = &*target_data {
            let inner = *inner;
            drop(source_data);
            drop(target_data);
            work.push(same_pair(source, inner));
            return;
        }

        // ── `NoInfer<X>` relates as `X` — a source as itself, a target
        //    with no inference into it (the checker's `NoInfer`
        //    substitution type is no inference site). ─────────────────────
        let no_infer = |data: &SemanticNodeData| match data {
            SemanticNodeData::IntrinsicApplication {
                op: crate::semantic_query::CompilerIntrinsicTypeOp::NoInfer,
                args,
            } => Some(args[0]),
            _ => None,
        };
        if let Some(operand) = no_infer(&source_data) {
            drop(source_data);
            drop(target_data);
            work.push(same_pair(operand, target));
            return;
        }
        if let Some(operand) = no_infer(&target_data) {
            drop(source_data);
            drop(target_data);
            // Under an inference session the position infers nothing and
            // is checked once the call's inferences are fixed (substituting
            // the operand leaves no `NoInfer` behind); elsewhere it is its
            // operand.
            if self.relation_session_active() {
                results.push(assignable(bindings));
            } else {
                work.push(same_pair(source, operand));
            }
            return;
        }

        // ── Object-spread programs are formulas: distributed and aliased
        //    program operands relate through the SAME protocol as the root
        //    (there is no second matcher). ───────────────────────────────
        if let Some(result) = self.try_object_spread_program_relation(source, target, bindings) {
            results.push(result);
            return;
        }

        let occurrence = self.relation_current_occurrence();
        if let Some(result) = self.try_relation_projection(source, target, bindings, occurrence) {
            results.push(result);
            return;
        }
        if self.relation_reads_unread_marker(source, target) {
            results.push(RelationResult::Unknown);
            return;
        }
        if source == target {
            if let Some(result) = self.try_identical_open_program_result(source, bindings) {
                results.push(result);
                return;
            }
            results.push(assignable(bindings));
            return;
        }

        // ── MergedDecl: reduce to its peer-merged object surface ───────
        if let SemanticNodeData::MergedDecl { contributors } = &*source_data {
            let contributors = contributors.share();
            drop(source_data);
            drop(target_data);
            let merged = self.reduce_merged_declaration(&contributors);
            work.push(same_pair(merged, target));
            return;
        }
        if let SemanticNodeData::MergedDecl { contributors } = &*target_data {
            let contributors = contributors.share();
            drop(source_data);
            drop(target_data);
            let merged = self.reduce_merged_declaration(&contributors);
            work.push(same_pair(source, merged));
            return;
        }

        // ── A written intersection is the type the checker constructs from
        //    it (`getIntersectionType`): `string & ('a' | 1)` IS `'a'`,
        //    `number & string` IS `never`. A shell whose canonical
        //    intersection differs relates as that type. ──────────────────
        if let Some((source, target)) = self.reduced_authored_relation_pair(source, target) {
            drop(source_data);
            drop(target_data);
            work.push(same_pair(source, target));
            return;
        }

        // ── A carrier the checker resolves where it is written (`keyof {}`,
        //    `K[never]`, an alias of `never`) may BE `never`: below
        //    `never` it relates as the type it settles to, and one that
        //    stays open may yet be `never`. ────────────────────────────────
        if matches!(
            &*target_data,
            SemanticNodeData::Primitive(PrimitiveKind::Never)
        ) && is_settling_carrier(&source_data)
        {
            let rigid = (!self.relation_session_active())
                .then(|| self.rigid_indexed_access_constraint(&source_data))
                .flatten();
            drop(source_data);
            drop(target_data);
            match self.unwrap_identity_carrier_for_relation(source) {
                IdentityCarrierUnwrap::Concrete(settled) if settled != source => {
                    work.push(same_pair(settled, target));
                }
                // An access of a rigid type parameter is `never` only as its
                // constraint is (an inference session's are not rigid).
                _ => match rigid {
                    Some(constraint) => work.push(same_pair(constraint, target)),
                    None => results.push(RelationResult::Unknown),
                },
            }
            return;
        }

        // ── An intersection the checker reduces to `never`
        //    (`getReducedType`: its arms declare one property whose literal
        //    types conflict) relates as `never`. ──────────────────────────
        if let SemanticNodeData::Intersection(arms) = &*source_data {
            let arms = arms.members_arc();
            if let Some(terminal) = self.reduced_intersection_terminal(source, &arms) {
                drop(source_data);
                drop(target_data);
                work.push(same_pair(terminal, target));
                return;
            }
        }

        // ── Top / bottom + error-type wildcard ─────────────────────────
        match (&*source_data, &*target_data) {
            // The permissive wildcard's rule, read from its owner.
            (from, to) if super::conditional_decision::wildcard_relates(from, to) => {
                results.push(assignable(bindings));
                return;
            }
            // `any` and the error type are assignable to everything but
            // `never`.
            (SemanticNodeData::Opaque(err), SemanticNodeData::Primitive(PrimitiveKind::Never))
                if err.is_error_type() =>
            {
                results.push(RelationResult::NotAssignable);
                return;
            }
            (
                SemanticNodeData::Primitive(PrimitiveKind::Any),
                SemanticNodeData::Primitive(PrimitiveKind::Never),
            ) => {
                results.push(RelationResult::NotAssignable);
                return;
            }
            (SemanticNodeData::Opaque(err), _) if err.is_error_type() => {
                results.push(assignable(bindings));
                return;
            }
            (_, SemanticNodeData::Opaque(err)) if err.is_error_type() => {
                results.push(assignable(bindings));
                return;
            }
            (SemanticNodeData::Primitive(PrimitiveKind::Never), target_shape) => {
                // `never` is a candidate like any other source
                // (`inferFromTypes`): `[never] extends [infer X]` infers
                // `never`, as does `f(x as never)` over `f<T>(x: T)`.
                if self.relation_session_active()
                    && matches!(
                        occurrence.variance,
                        VariancePhase::Covariant | VariancePhase::Invariant
                    )
                    && matches!(
                        target_shape,
                        SemanticNodeData::TypeParam { .. } | SemanticNodeData::Infer { .. }
                    )
                {
                    let _ = self.relation_deposit(target, source, occurrence);
                }
                results.push(assignable(bindings));
                return;
            }
            (_, SemanticNodeData::Primitive(PrimitiveKind::Any)) => {
                results.push(assignable(bindings));
                return;
            }
            (
                SemanticNodeData::Primitive(PrimitiveKind::Any),
                SemanticNodeData::Primitive(PrimitiveKind::Unknown),
            ) if self.strict_subtype_mode() => {
                results.push(RelationResult::NotAssignable);
                return;
            }
            (_, SemanticNodeData::Primitive(PrimitiveKind::Unknown)) => {
                results.push(assignable(bindings));
                return;
            }
            (SemanticNodeData::Primitive(PrimitiveKind::Any), _) => {
                if self.subtype_mode() {
                    results.push(RelationResult::NotAssignable);
                } else {
                    results.push(assignable(bindings));
                }
                return;
            }
            (_, SemanticNodeData::Primitive(PrimitiveKind::Never)) => {
                results.push(RelationResult::NotAssignable);
                return;
            }
            _ => {}
        }

        // ── Strict-family behavioral branch (RI-10): with
        //    `strictNullChecks` OFF, `null` / `undefined` are assignable
        //    to every remaining target (`never` already returned above). ──
        {
            let strict = self.relation_strict_config();
            if !strict.strict_null_checks
                && !self.null_deposits_into(&target_data)
                && matches!(
                    &*source_data,
                    SemanticNodeData::Primitive(PrimitiveKind::Null | PrimitiveKind::Undefined)
                )
            {
                results.push(assignable(bindings));
                return;
            }
            // `unknown` against an object type or a union: without
            // `strictNullChecks` it relates as `{}` (`null` and `undefined`
            // inhabit every type); with it, it fits a union holding `null`,
            // `undefined` and the empty object type `{}` itself — the
            // checker's unknown union — and nothing narrower
            // (`{ a?: 1 } | null | undefined` does not take it).
            if matches!(
                &*source_data,
                SemanticNodeData::Primitive(PrimitiveKind::Unknown)
            ) && !self.subtype_mode()
            {
                match self.relate_unknown_source(target, &target_data, strict.strict_null_checks) {
                    Some(PairStep::Assignable) => {
                        results.push(assignable(bindings));
                        return;
                    }
                    Some(PairStep::Decided(result)) => {
                        results.push(result);
                        return;
                    }
                    Some(PairStep::Relate(source, target)) => {
                        work.push(RelateWork::Eval(source, target));
                        return;
                    }
                    None => {}
                }
            }
            // `void` fits that unknown union as `unknown` does
            // (`isUnknownLikeUnionType`) — and only it: not `{}`, not
            // `{} | undefined`, and nothing without `strictNullChecks`.
            if strict.strict_null_checks
                && matches!(
                    &*source_data,
                    SemanticNodeData::Primitive(PrimitiveKind::Void)
                )
                && !self.subtype_mode()
                && matches!(
                    self.relate_unknown_source(target, &target_data, true),
                    Some(PairStep::Assignable)
                )
            {
                results.push(assignable(bindings));
                return;
            }
        }

        // ── Variance markers: the type parameters a measurement relates ──
        let marker = self.variance_marker_pair(source, target);
        match marker {
            super::relation_variance::MarkerPair::NotMarker
            | super::relation_variance::MarkerPair::Distribute => {}
            super::relation_variance::MarkerPair::Decided(result) => {
                results.push(result);
                return;
            }
            super::relation_variance::MarkerPair::Relate(source, target) => {
                work.push(RelateWork::Eval(source, target));
                return;
            }
        }

        // ── Type parameters: call-owned sessions bind their exact declared
        // parameter nodes; otherwise Unknown unless identical. Runs BEFORE
        // the deferred-shell arm: a deposit records the source node AS the
        // inference candidate, so a carrier source (`DeclRef` /
        // `InstantiationRef` — an interface-typed argument against a naked
        // binder) deposits verbatim and resolves at the bound's own demand
        // points, exactly like any other candidate. ──────────────────────
        if !matches!(marker, super::relation_variance::MarkerPair::Distribute)
            && (matches!(&*source_data, SemanticNodeData::TypeParam { .. })
                || matches!(&*target_data, SemanticNodeData::TypeParam { .. }))
        {
            if self.relation_session_active() {
                let deposited = match occurrence.variance {
                    VariancePhase::Covariant | VariancePhase::Invariant => {
                        matches!(&*target_data, SemanticNodeData::TypeParam { .. })
                            && self.relation_deposit(target, source, occurrence)
                    }
                    VariancePhase::Contravariant => {
                        matches!(&*source_data, SemanticNodeData::TypeParam { .. })
                            && self.relation_deposit(source, target, occurrence)
                    }
                };
                if deposited {
                    results.push(assignable(bindings));
                    return;
                }
            }
            // A type parameter against a union relates to each member (the
            // checker's `eachTypeRelatedToSomeType` over the target): an
            // identical member holds it.
            let source_against_union = matches!(&*source_data, SemanticNodeData::TypeParam { .. })
                && matches!(&*target_data, SemanticNodeData::Union(_));
            if !source_against_union {
                if self.relation_session_infers_parameter(source)
                    || self.relation_session_infers_parameter(target)
                {
                    results.push(RelationResult::Unknown);
                    return;
                }
                // Outside an inference session a type parameter is rigid
                // (`structuredTypeRelatedTo`): as a source it relates as its
                // constraint, `unknown` when it declares none; as a target
                // only itself, `never` and `any` (decided above) relate to
                // it.
                match &*source_data {
                    SemanticNodeData::TypeParam { constraint, .. } => {
                        let constraint = constraint.unwrap_or_else(|| {
                            graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::Unknown))
                        });
                        drop(source_data);
                        drop(target_data);
                        work.push(same_pair(constraint, target));
                    }
                    _ => results.push(RelationResult::NotAssignable),
                }
                return;
            }
        }

        // ── String literal vs template-literal pattern: decided by the
        //    quasi skeleton where that is provably sound, BEFORE the
        //    deferred gate silently defers the pair. An undecidable pair
        //    still falls through to Unknown. ─────────────────────────────
        // A template literal type relates as the type the checker builds for
        // it — its holes settled and its unions distributed — and a pattern
        // accepts a string literal or template whose slices fit its holes.
        let mut settled_pair = None;
        let mut template_exhausted = false;
        for (side, data) in [(source, &source_data), (target, &target_data)] {
            if settled_pair.is_some() || template_exhausted {
                break;
            }
            if let SemanticNodeData::TemplateLiteral {
                quasis,
                expressions,
            } = &**data
            {
                let Ok(reduced) = self.reduce_template_literal_nodes(
                    quasis,
                    expressions,
                    ProjectionReductionContext::published(
                        crate::semantic_query::ProjectionMode::Expanded,
                    ),
                ) else {
                    template_exhausted = true;
                    continue;
                };
                if reduced != side
                    && !matches!(
                        graph.node_data(reduced).as_deref(),
                        Some(SemanticNodeData::TemplateLiteral { quasis: q, expressions: e })
                            if q == quasis && e == expressions
                    )
                {
                    settled_pair = Some(if side == source {
                        (reduced, target)
                    } else {
                        (source, reduced)
                    });
                }
            }
        }
        if template_exhausted {
            results.push(RelationResult::Unknown);
            return;
        }
        if let Some((source, target)) = settled_pair {
            drop(source_data);
            drop(target_data);
            work.push(RelateWork::Eval(source, target));
            return;
        }
        // A template literal pattern holding `infer` placeholders infers
        // each placeholder from the slice of the source it covers
        // (`inferToTemplateLiteralType`); every other hole checks its
        // slice as the template relation does.
        if let Some(slices) = self.template_infer_pattern_slices(source, target) {
            drop(source_data);
            drop(target_data);
            let Some(slices) = slices else {
                results.push(RelationResult::NotAssignable);
                return;
            };
            if !self.relation_session_active() {
                results.push(RelationResult::Unknown);
                return;
            }
            let mut undecided = false;
            for (hole, slice) in slices {
                if matches!(
                    graph.node_data(hole).as_deref(),
                    Some(SemanticNodeData::Infer { .. })
                ) {
                    // A constrained hole converts its capture first
                    // (`infer N extends number` takes `"42"` as `42`).
                    match self.template_capture(slice, hole) {
                        Some(capture) => {
                            undecided |= !self.relation_deposit(hole, capture, occurrence);
                        }
                        None => undecided = true,
                    }
                    continue;
                }
                match self.valid_for_template_placeholder(slice, hole) {
                    Some(true) => {}
                    Some(false) => {
                        results.push(RelationResult::NotAssignable);
                        return;
                    }
                    None => undecided = true,
                }
            }
            results.push(if undecided {
                RelationResult::Unknown
            } else {
                assignable(bindings)
            });
            return;
        }
        // A source the pattern cannot slice (no string literal or template)
        // that is not below the pattern even with every placeholder read as
        // `string` is not below it (`string` against `a${infer H}`).
        if let Some(widened) = self.template_infer_pattern_over_string(target) {
            drop(source_data);
            drop(target_data);
            if matches!(
                self.relate_member(source, widened, bindings, InferPosition::Covariant),
                RelationResult::NotAssignable
            ) {
                results.push(RelationResult::NotAssignable);
            } else {
                results.push(RelationResult::Unknown);
            }
            return;
        }
        if let Some(accepted) = self.string_mapping_relation(source, target) {
            results.push(if accepted {
                assignable(bindings)
            } else {
                RelationResult::NotAssignable
            });
            return;
        }
        if matches!(&*target_data, SemanticNodeData::TemplateLiteral { .. }) {
            if let Some(accepted) = self.template_pattern_accepts(source, target) {
                results.push(if accepted {
                    assignable(bindings)
                } else {
                    RelationResult::NotAssignable
                });
                return;
            }
        }
        if let Some(result) =
            self.relate_string_literal_and_template(&source_data, &target_data, bindings)
        {
            results.push(result);
            return;
        }
        // ── A template literal type is a string type: below `string`,
        //    and never related to a primitive or literal of another kind
        //    in either direction (`number` is not assignable to
        //    ``item-${string}``), decided before the deferred gate. ────────
        if let Some(result) = template_literal_kind_verdict(&source_data, &target_data) {
            results.push(match result {
                true => assignable(bindings),
                false => RelationResult::NotAssignable,
            });
            return;
        }

        // ── Nominal (`unique symbol`) leaf, BEFORE the deferred gate ───
        //    A preserved `typeof K` carrier is a deferred shell by shape,
        //    but its DECLARING identity is exactly what makes it a type, so
        //    the gate below must not swallow it. Two nominal identities
        //    decide; one nominal side widens to its inhabited type and the
        //    pair re-enters the ordinary lattice.
        //
        //    Gated on the shapes ALREADY read above: a pair with no `typeof`
        //    carrier on either side costs one tag test and never reaches the
        //    declaration lookup, so the nominal axis adds no work to the hot
        //    structural path — the arms below keep their ordering verbatim
        //    for every pair the nominal axis has nothing to say about.
        let mut nominal_defers_gate = false;
        if matches!(
            &*source_data,
            SemanticNodeData::TypeOf(_) | SemanticNodeData::TypeOfNominal(_)
        ) || matches!(
            &*target_data,
            SemanticNodeData::TypeOf(_) | SemanticNodeData::TypeOfNominal(_)
        ) {
            match self.relation_nominal_leaf(source, target, RelationKind::Assignable, bindings) {
                Some(leaf) => {
                    drop(source_data);
                    drop(target_data);
                    match leaf {
                        NominalLeaf::Decided(result) => results.push(result),
                        NominalLeaf::Retry(source, target) => {
                            work.push(RelateWork::Eval(source, target))
                        }
                    }
                    return;
                }
                // The leaf DECLINED a pair it recognised: exactly one side
                // carries a nominal identity and the other is the composite
                // or inference frame that must run FIRST. That frame lives
                // below the deferred gate, and the nominal carrier is a
                // deferred shell by shape, so this ONE pair would need to
                // step over the gate to reach it.
                //
                // DEFENSE-IN-DEPTH only: under the current arm ordering this
                // bypass is unreachable — `is_deferred` excludes the nominal
                // terminal, and every shape that reaches this arm with a
                // declined leaf arrives non-deferred (composites and
                // inference frames are dispatched by earlier arms, plain
                // deferred shells still defer below). It is kept so a future
                // arm reorder cannot silently swallow a nominal-declined
                // pair into `Unknown` without this gate having to be
                // reinvented; an ordinary deferred shell (including a
                // non-unique `typeof`) still defers.
                None => {
                    nominal_defers_gate =
                        self.node_is_nominal_typeof(source) || self.node_is_nominal_typeof(target);
                }
            }
        }

        // ── The lib `Function` global, BEFORE the deferred gate ────────
        //    Its carrier is a TERMINAL nominal: the `__builtin__` base
        //    names no declaration the `Instantiate` dispatch can serve,
        //    so `unwrap_identity_carrier*` hands the carrier through
        //    verbatim and the gate below would answer `Unknown` for the
        //    two pairs the checker decides by tag alone. Deciding them
        //    here keeps the carrier terminal — no `Instantiate`, no body
        //    it does not have.
        if let Some(result) =
            self.relate_global_function_carrier(&source_data, &target_data, bindings)
        {
            results.push(result);
            return;
        }

        // ── An indexed access of a rigid type parameter (`T["a"]`) relates
        //    as its constraint (`structuredTypeRelatedTo` reads a type
        //    variable source through `getConstraintOfType`, `unknown` when
        //    there is none), except to another indexed access, which the
        //    checker relates by its operands. A target the lane leaves
        //    deferred, or a composite with such an arm, stays undecided; a
        //    union holding the access itself takes it. An inference
        //    session's parameters are not rigid. ────────────────────────
        if !self.relation_session_active() {
            if let Some(constraint) = self.rigid_indexed_access_constraint(&source_data) {
                let plain = |data: &SemanticNodeData| {
                    !is_deferred(data)
                        && !matches!(
                            data,
                            SemanticNodeData::Opaque(_) | SemanticNodeData::TypeParam { .. }
                        )
                };
                let arms = match &*target_data {
                    SemanticNodeData::Union(members) => Some(members.members_arc()),
                    SemanticNodeData::Intersection(members) => Some(members.members_arc()),
                    _ => None,
                };
                let holds_source = matches!(&*target_data, SemanticNodeData::Union(_))
                    && arms.as_ref().is_some_and(|arms| arms.contains(&source));
                let relates_as_constraint = match &arms {
                    Some(arms) => arms.iter().all(|arm| {
                        graph
                            .node_data(*arm)
                            .is_some_and(|data| plain(data.as_ref()))
                    }),
                    None => plain(&target_data),
                };
                if holds_source {
                    results.push(assignable(bindings));
                    return;
                }
                if relates_as_constraint {
                    drop(source_data);
                    drop(target_data);
                    work.push(same_pair(constraint, target));
                    return;
                }
            }
        }

        // ── Deferred shells on either side → Unknown ───────────────────
        //    A settled template literal type (every hole a placeholder) is
        //    a terminal string type, not a deferred shell: a union on the
        //    other side distributes over it below.
        let deferred = |node: SemanticNodeId, data: &SemanticNodeData| {
            is_deferred(data)
                && !(matches!(data, SemanticNodeData::TemplateLiteral { .. })
                    && self.template_is_settled(node))
        };
        // The canonical frame retained this declaration so composition can
        // distribute before each arm demands its arguments or structure.
        let reference_source_distributes =
            declaration_source_distributes(&source_data, &target_data);
        if !nominal_defers_gate
            && ((deferred(source, &source_data) && !reference_source_distributes)
                || deferred(target, &target_data))
        {
            results.push(RelationResult::Unknown);
            return;
        }

        // ── Remaining opaque carriers → Unknown ────────────────────────
        if (matches!(&*source_data, SemanticNodeData::Opaque(_)) && !reference_source_distributes)
            || matches!(&*target_data, SemanticNodeData::Opaque(_))
        {
            results.push(RelationResult::Unknown);
            return;
        }

        // ── Infer: bind through the active session (RI-6); without one,
        //    defensive Unknown. ──────────────────────────────────────────
        match occurrence.variance {
            VariancePhase::Covariant | VariancePhase::Invariant => {
                if let SemanticNodeData::Infer { .. } = &*target_data {
                    if self.relation_session_active()
                        && self.relation_deposit(target, source, occurrence)
                    {
                        results.push(assignable(bindings));
                    } else {
                        results.push(RelationResult::Unknown);
                    }
                    return;
                }
                if matches!(&*source_data, SemanticNodeData::Infer { .. }) {
                    results.push(RelationResult::Unknown);
                    return;
                }
            }
            VariancePhase::Contravariant => {
                if let SemanticNodeData::Infer { .. } = &*source_data {
                    if self.relation_session_active()
                        && self.relation_deposit(source, target, occurrence)
                    {
                        results.push(assignable(bindings));
                    } else {
                        results.push(RelationResult::Unknown);
                    }
                    return;
                }
                if matches!(&*target_data, SemanticNodeData::Infer { .. }) {
                    results.push(RelationResult::Unknown);
                    return;
                }
            }
        }

        // ── InferRef: an in-scope infer REFERENCE that reached the relate
        //    unsubstituted is undecidable (it is never a deposit target —
        //    only the declaration site binds). ─────────────────────────────
        if matches!(&*source_data, SemanticNodeData::InferRef { .. })
            || matches!(&*target_data, SemanticNodeData::InferRef { .. })
        {
            results.push(RelationResult::Unknown);
            return;
        }

        if matches!(
            (&*source_data, &*target_data),
            (SemanticNodeData::Literal(_), SemanticNodeData::Union(_))
        ) {
            if let Some(result) = self.relate_literal_to_union(source, target, bindings) {
                results.push(result);
                return;
            }
        }

        // ── Union/Intersection distribution ────────────────────────────
        if matches!(&*source_data, SemanticNodeData::Union(_))
            || matches!(&*target_data, SemanticNodeData::Union(_))
        {
            if let Some(result) = self.infer_union_candidates(source, target, bindings) {
                results.push(result);
                return;
            }
        }
        if let SemanticNodeData::Union(members) = &*source_data {
            let target_is_union = matches!(&*target_data, SemanticNodeData::Union(_));
            let members = members.members_arc();
            drop(source_data);
            drop(target_data);
            let members = self.relation_union_members(&members);
            match self.union_source_inferred_to_naked_parameter(&members, target) {
                Some(NakedUnionInference::Relate {
                    closely,
                    inferred,
                    parameter,
                }) => {
                    let mut items: Vec<RelateWork> = closely
                        .into_iter()
                        .map(|(member, fixed)| RelateWork::Eval(member, fixed))
                        .collect();
                    items.push(RelateWork::Eval(inferred, parameter));
                    push_all_of(work, items);
                    return;
                }
                Some(NakedUnionInference::Matched {
                    closely,
                    source,
                    parameter,
                }) => {
                    let whole = self.matched_union_inference(source, parameter, bindings);
                    if closely.is_empty() || !matches!(whole, RelationResult::Assignable { .. }) {
                        results.push(whole);
                    } else {
                        push_all_of(
                            work,
                            closely
                                .into_iter()
                                .map(|(member, fixed)| RelateWork::Eval(member, fixed))
                                .collect(),
                        );
                    }
                    return;
                }
                None => {}
            }
            // Against a union target each member relates to SOME target
            // member (`eachTypeRelatedToSomeType`), which is no recursion
            // entry of its own; against any other target each member is
            // an `isRelatedTo` of its own (`eachTypeRelatedToType`).
            if target_is_union {
                if let Some(result) = self.relate_indexed_object_unions(&members, target, bindings)
                {
                    results.push(result);
                    return;
                }
                if let Some(result) = self.relate_literal_union_to_union(&members, target, bindings)
                {
                    results.push(result);
                    return;
                }
                if let Some(positions) = self.positional_union_targets(&members, target) {
                    distribute_positionally(work, results, &members, &positions, target);
                    return;
                }
            }
            let arm = if target_is_union {
                RelateWork::Arm
            } else {
                |source, target| RelateWork::Descend(source, target, DescendKind::Arm)
            };
            distribute_and(work, results, &members, arm, |m| (*m, target));
            return;
        }
        // `boolean` IS the union `true | false` to the checker: against a
        // union target each of its literals relates on its own
        // (`eachTypeRelatedToSomeType`), so `boolean` fits `true | false`.
        if matches!(
            (&*source_data, &*target_data),
            (
                SemanticNodeData::Primitive(PrimitiveKind::Boolean),
                SemanticNodeData::Union(_)
            )
        ) {
            drop(source_data);
            drop(target_data);
            let literals = [true, false].map(|value| {
                graph.intern_node(SemanticNodeData::Literal(LiteralValue::Boolean(value)))
            });
            distribute_and(work, results, &literals, RelateWork::Arm, |literal| {
                (*literal, target)
            });
            return;
        }
        if let SemanticNodeData::Union(members) = &*target_data {
            let members = members.members_arc();
            drop(source_data);
            drop(target_data);
            let members = self.relation_union_members(&members);
            // A source a fixed member matches infers nothing directly to the
            // target's naked type variable: only the lower-priority whole.
            // A source closely matching a fixed member also infers through
            // that member (`inferFromMatchingTypes`), so `PL<1>` against
            // `PL<infer U> | infer U` gives `U` the `1` and only the
            // lower-priority whole.
            if let Some(NakedUnionInference::Matched {
                closely,
                source,
                parameter,
            }) = self.union_source_inferred_to_naked_parameter(&[source], target)
            {
                let whole = self.matched_union_inference(source, parameter, bindings);
                if closely.is_empty() || !matches!(whole, RelationResult::Assignable { .. }) {
                    results.push(whole);
                } else {
                    push_all_of(
                        work,
                        closely
                            .into_iter()
                            .map(|(member, fixed)| RelateWork::Eval(member, fixed))
                            .collect(),
                    );
                }
                return;
            }
            results.push(self.relate_to_union_target(source, &members, bindings));
            return;
        }
        // A written intersection holding the checker's error type IS that
        // error type (`getIntersectionType`): no other arm is compared, and
        // none of its type variables is inferred.
        if let SemanticNodeData::Intersection(members) = &*target_data {
            let error_arm = members.iter().copied().find(|arm| {
                matches!(
                    graph.node_data(*arm).as_deref(),
                    Some(SemanticNodeData::Opaque(error))
                        if super::build::is_certified_recovery(error)
                )
            });
            if let Some(error_arm) = error_arm {
                drop(source_data);
                drop(target_data);
                work.push(same_pair(source, error_arm));
                return;
            }
        }
        // A weak target — every property optional — takes no source that
        // has members but shares none of its properties, checked on the
        // whole target before an intersection target splits into arms.
        if !intersection_target_arm
            && matches!(
                &*target_data,
                SemanticNodeData::Object(_) | SemanticNodeData::Intersection(_)
            )
            && self.weak_target_rejects(source, target)
        {
            results.push(RelationResult::NotAssignable);
            return;
        }
        // An intersection TARGET is related arm by arm before an
        // intersection source is split, as the checker orders
        // `unionOrIntersectionRelatedTo`: `QA & Z` against `(QA | QB) & Z`
        // needs the whole source against each target arm.
        if let SemanticNodeData::Intersection(members) = &*target_data {
            let members = members.members_arc();
            drop(source_data);
            drop(target_data);
            if self.relation_session_active() {
                results.push(self.relate_intersection_target(source, &members, bindings));
                return;
            }
            distribute_and(
                work,
                results,
                &members,
                |source, target| RelateWork::Descend(source, target, DescendKind::TargetArm),
                |m| (source, *m),
            );
            return;
        }
        if let SemanticNodeData::Intersection(members) = &*source_data {
            let members = members.members_arc();
            let object_target = matches!(&*target_data, SemanticNodeData::Object(_));
            drop(source_data);
            drop(target_data);
            results.push(self.relate_intersection_source(
                source,
                target,
                &members,
                object_target,
                bindings,
            ));
            return;
        }

        // ── `object` nonprimitive target: every object-like source
        //    (surface / array / tuple / bare signature) is assignable —
        //    the TS `object` semantics. Non-object sources fall through to
        //    the primitive/literal arms below (which reject them). ────────
        if matches!(
            &*target_data,
            SemanticNodeData::Primitive(PrimitiveKind::Object)
        ) && matches!(
            &*source_data,
            SemanticNodeData::Object(_)
                | SemanticNodeData::Array { .. }
                | SemanticNodeData::Tuple { .. }
                | SemanticNodeData::Signature { .. }
        ) {
            results.push(assignable(bindings));
            return;
        }

        // ── Enum member literals ───────────────────────────────────────
        //    An enum member's literal is NOMINAL: another enum's member
        //    (whatever its value) is not assignable to it. Against any
        //    other target it relates as the value it stands for. Into one,
        //    `number` is assignable when the member is numeric, and a plain
        //    number literal when it has the member's value (or the member's
        //    value is not a constant) — the checker's bit-flag rule. No
        //    other literal is.
        if let SemanticNodeData::EnumLiteral(source_literal) = &*source_data {
            if matches!(&*target_data, SemanticNodeData::EnumLiteral(_)) {
                // Distinct nodes (the identical pair returned above).
                results.push(RelationResult::NotAssignable);
                return;
            }
            let base = source_literal.base;
            drop(source_data);
            drop(target_data);
            distribute_and(work, results, &[base], RelateWork::Arm, |base| {
                (*base, target)
            });
            return;
        }
        if let SemanticNodeData::EnumLiteral(target_literal) = &*target_data {
            let target_base = graph.node_data(target_literal.base);
            let numeric_member = matches!(
                target_base.as_deref(),
                Some(
                    SemanticNodeData::Literal(LiteralValue::Number(_))
                        | SemanticNodeData::Primitive(PrimitiveKind::Number)
                )
            );
            match &*source_data {
                SemanticNodeData::Primitive(PrimitiveKind::Number) => {
                    results.push(if numeric_member {
                        assignable(bindings)
                    } else {
                        RelationResult::NotAssignable
                    });
                    return;
                }
                SemanticNodeData::Literal(source_value) => {
                    let related = match (source_value, target_base.as_deref()) {
                        (
                            LiteralValue::Number(_),
                            Some(SemanticNodeData::Literal(target_value)),
                        ) => literals_equal(source_value, target_value),
                        (
                            LiteralValue::Number(_),
                            Some(SemanticNodeData::Primitive(PrimitiveKind::Number)),
                        ) => true,
                        _ => false,
                    };
                    results.push(if related {
                        assignable(bindings)
                    } else {
                        RelationResult::NotAssignable
                    });
                    return;
                }
                // Another primitive relates as it relates to the member's
                // value (`string` is not a `"p"`), and a template literal
                // is never a member.
                SemanticNodeData::Primitive(_) => {
                    let base = target_literal.base;
                    drop(target_base);
                    drop(source_data);
                    drop(target_data);
                    distribute_and(work, results, &[base], RelateWork::Arm, |base| {
                        (source, *base)
                    });
                    return;
                }
                SemanticNodeData::TemplateLiteral { .. } => {
                    results.push(RelationResult::NotAssignable);
                    return;
                }
                _ => {}
            }
        }

        // ── Primitives / literals ──────────────────────────────────────
        if let (SemanticNodeData::Primitive(s), SemanticNodeData::Primitive(t)) =
            (&*source_data, &*target_data)
        {
            results.push(relate_primitives(*s, *t, bindings));
            return;
        }
        if let (SemanticNodeData::Literal(lit), SemanticNodeData::Primitive(prim)) =
            (&*source_data, &*target_data)
        {
            results.push(relate_literal_to_primitive(lit, *prim, bindings));
            return;
        }
        if let (SemanticNodeData::Literal(s), SemanticNodeData::Literal(t)) =
            (&*source_data, &*target_data)
        {
            results.push(if literals_equal(s, t) {
                assignable(bindings)
            } else {
                RelationResult::NotAssignable
            });
            return;
        }
        if matches!(&*source_data, SemanticNodeData::Primitive(_))
            && matches!(&*target_data, SemanticNodeData::Literal(_))
        {
            results.push(RelationResult::NotAssignable);
            return;
        }

        // ── Array / Tuple ──────────────────────────────────────────────
        if self.expand_array_tuple_pair(
            (source, target),
            (&source_data, &target_data),
            bindings,
            work,
            results,
        ) {
            return;
        }

        // ── Direct signatures: relate through the SHARED kind-aware
        //    signature surface — same kind relates the parameter/return
        //    structure; a call signature NEVER satisfies a construct
        //    signature or vice versa. ───────────────────────────────────
        if let (
            SemanticNodeData::Signature {
                kind: s_kind,
                return_type: s_ret,
                predicate: s_predicate,
                is_abstract: s_abstract,
                ..
            },
            SemanticNodeData::Signature {
                kind: t_kind,
                return_type: t_ret,
                predicate: t_predicate,
                is_abstract: t_abstract,
                ..
            },
        ) = (&*source_data, &*target_data)
        {
            if s_kind != t_kind {
                drop(source_data);
                drop(target_data);
                results.push(RelationResult::NotAssignable);
                return;
            }
            // An abstract construct signature is not assignable to a
            // non-abstract one.
            if *s_abstract && !*t_abstract {
                drop(source_data);
                drop(target_data);
                results.push(RelationResult::NotAssignable);
                return;
            }
            let kind = *s_kind;
            let source_result = FunctionResult {
                return_type: *s_ret,
                predicate: *s_predicate,
            };
            let target_result = FunctionResult {
                return_type: *t_ret,
                predicate: *t_predicate,
            };
            drop(source_data);
            drop(target_data);
            match self.signature_relation_pair(source, target, kind) {
                Some((compared_source, compared_target))
                    if (compared_source, compared_target) != (source, target) =>
                {
                    work.push(RelateWork::Eval(compared_source, compared_target));
                    return;
                }
                Some(_) => {}
                None => {
                    results.push(RelationResult::Unknown);
                    return;
                }
            }
            results.push(self.relate_function(
                source,
                source_result,
                target,
                target_result,
                kind,
                false,
                bindings,
            ));
            return;
        }

        // ── Object structural (with heritage via SurfaceView) ──────────
        if let (SemanticNodeData::Object(s_surf), SemanticNodeData::Object(t_surf)) =
            (&*source_data, &*target_data)
        {
            let s_surf = s_surf.clone();
            let t_surf = t_surf.clone();
            drop(source_data);
            drop(target_data);
            if self.implicit_index_rejects(source, target) {
                results.push(RelationResult::NotAssignable);
                return;
            }
            // Related from the worklist, off this frame: every level of an
            // object's members stacks the relation of its surfaces, never
            // this function's.
            drop((s_surf, t_surf));
            work.push(RelateWork::Objects(source, target));
            return;
        }

        // ── Direct signature source vs Object target: every target
        //    signature bucket must be satisfied by a MATCHING-KIND source
        //    signature (the shared kind-aware signature surface — a bare
        //    signature exposes exactly its one bucket). ─────────────────
        if let (SemanticNodeData::Signature { kind, .. }, SemanticNodeData::Object(t_surf)) =
            (&*source_data, &*target_data)
        {
            let s_kind = *kind;
            let t_surf = t_surf.clone();
            drop(source_data);
            drop(target_data);
            results.push(self.relate_signature_source_to_object(source, s_kind, &t_surf, bindings));
            return;
        }

        // ── Object source vs direct signature target: the source's
        //    MATCHING-KIND signature group must satisfy the target
        //    signature (the mirror direction of the surface rule). ──────
        if let (SemanticNodeData::Object(s_surf), SemanticNodeData::Signature { kind, .. }) =
            (&*source_data, &*target_data)
        {
            let t_kind = *kind;
            let s_surf = s_surf.clone();
            drop(source_data);
            drop(target_data);
            results.push(self.relate_object_to_signature(&s_surf, t_kind, target, bindings));
            return;
        }

        // ── A non-nullable primitive against an EMPTY object type (`{}`):
        //    every such value has the empty apparent surface, so it
        //    relates in every relation (`string` is assignable to `{}`
        //    and below it in the strict subtype relation). ─────────────
        if let (
            SemanticNodeData::Primitive(_) | SemanticNodeData::Literal(_),
            SemanticNodeData::Object(t_surf),
        ) = (&*source_data, &*target_data)
        {
            if t_surf.closed().is_empty()
                && !matches!(
                    &*source_data,
                    SemanticNodeData::Primitive(
                        PrimitiveKind::Null
                            | PrimitiveKind::Undefined
                            | PrimitiveKind::Void
                            | PrimitiveKind::Unknown
                    )
                )
            {
                drop(source_data);
                drop(target_data);
                results.push(assignable(bindings));
                return;
            }
        }

        // ── An array, a tuple or a bare signature against an EMPTY object
        //    type (`{}`): every such value is an object, and the empty
        //    surface asks for no member, so it relates in every relation
        //    (`any[]` is assignable to `{}` and below it in the strict
        //    subtype relation). ─────────────────────────────────────────
        if let (
            SemanticNodeData::Array { .. }
            | SemanticNodeData::Tuple { .. }
            | SemanticNodeData::Signature { .. },
            SemanticNodeData::Object(t_surf),
        ) = (&*source_data, &*target_data)
        {
            if t_surf.closed().is_empty() {
                drop(source_data);
                drop(target_data);
                results.push(assignable(bindings));
                return;
            }
        }

        // ── A primitive, a literal, an array or a tuple against an object
        //    type relates through its apparent type
        //    (`structuredTypeRelatedTo` over `getApparentType`): the
        //    library's wrapper interface (`String`, `Number`, `Boolean`,
        //    `Array<T>`, …), read through the one global lookup. ─────────
        if matches!(&*target_data, SemanticNodeData::Object(_)) {
            if let Some(step) = self.apparent_source_step(source, target) {
                drop(source_data);
                drop(target_data);
                match step {
                    PairStep::Relate(apparent, target) => work.push(same_pair(apparent, target)),
                    PairStep::Decided(result) => results.push(result),
                    PairStep::Assignable => results.push(assignable(bindings)),
                }
                return;
            }
        }

        // `object` relates to an object type as its apparent type, the empty
        // object type, which infers no index signature.
        if matches!(
            (&*source_data, &*target_data),
            (
                SemanticNodeData::Primitive(PrimitiveKind::Object),
                SemanticNodeData::Object(_)
            )
        ) {
            drop(source_data);
            drop(target_data);
            match self.nonprimitive_source_step(source, target) {
                PairStep::Relate(apparent, target) => work.push(same_pair(apparent, target)),
                PairStep::Decided(result) => results.push(result),
                PairStep::Assignable => results.push(assignable(bindings)),
            }
            return;
        }

        // Different concrete kinds → NotAssignable.
        results.push(RelationResult::NotAssignable);
    }
    fn arm_pair_names_a_declaration_carrier(
        &self,
        source: SemanticNodeId,
        target: SemanticNodeId,
    ) -> bool {
        let graph = self.graph();
        [source, target].into_iter().any(|node| {
            graph
                .node_data(node)
                .as_deref()
                .is_some_and(is_declaration_reference)
        })
    }
}

#[cfg(any(test, feature = "test-support"))]
#[path = "relation_session_cache_tests.rs"]
pub mod session_cache_tests;

/// The reverse-mapped inference ownership check, run by the host's relation
/// suites: a reverse aggregate binds only through the frozen session setup
/// and reaches bindings only through session fixation.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub mod reverse_ownership_tests {
    use super::super::dispatch_txn::SessionId;
    use super::*;

    /// A registered reverse frame changes even a concrete nested pair's
    /// route; its collector must remain visible until the frame closes.
    pub fn independent_pairs_keep_reverse_mapping_visible<
        C: crate::resolver_core::ResolverCapabilities,
    >(
        dispatch: &ProjectSemanticDispatch<'_, C>,
    ) {
        let graph = dispatch.graph();
        let parameter = graph.intern_node(SemanticNodeData::TypeParam {
            decl: DeclIdentity::synthetic("T"),
            param_index: 0,
            constraint: None,
            default: None,
            display_name: verter_type_expr::OwnedStr::from("T"),
        });
        let number = graph.intern_node(SemanticNodeData::Primitive(PrimitiveKind::Number));
        let setup = InferenceSessionSetup::new(
            &graph,
            Arc::from([InferenceInfoSetup::new(parameter, Arc::from("T"))]),
            VariancePhase::Covariant,
            InferencePassKind::Ordinary,
            InferenceCandidatePriority::HomomorphicMapped,
            NoInferMask::empty(),
            ConstParamPolicy::NonConst,
            ContextualInferenceMode::None,
        );
        let id = dispatch
            .dispatch_txn
            .borrow_mut()
            .push_collecting_session(setup);
        let key = dispatch.relate_key_for(number, number);
        assert!(dispatch.relation_pair_is_session_independent(&key));
        assert!(dispatch
            .dispatch_txn
            .borrow_mut()
            .relation
            .session_mut(id)
            .unwrap()
            .open_reverse_frame(reverse_spec(parameter)));
        assert!(
            !dispatch.relation_pair_is_session_independent(&key),
            "an open reverse frame excludes a concrete pair"
        );
        dispatch
            .dispatch_txn
            .borrow_mut()
            .relation
            .session_mut(id)
            .unwrap()
            .close_reverse_frame();
        assert!(dispatch.relation_pair_is_session_independent(&key));

        let binder = crate::semantic_query::InferBinderFactory::synthetic(1);
        let declaration = graph.intern_node(SemanticNodeData::Infer {
            name: verter_type_expr::OwnedStr::from("U"),
            binder: binder.clone(),
            constraint: None,
        });
        let reference = graph.intern_node(SemanticNodeData::InferRef {
            name: verter_type_expr::OwnedStr::from("U"),
            binder,
        });
        let setup = InferenceSessionSetup::new(
            &graph,
            Arc::from([InferenceInfoSetup::new(declaration, Arc::from("U"))]),
            VariancePhase::Covariant,
            InferencePassKind::Ordinary,
            InferenceCandidatePriority::Argument,
            NoInferMask::empty(),
            ConstParamPolicy::NonConst,
            ContextualInferenceMode::None,
        );
        dispatch
            .dispatch_txn
            .borrow_mut()
            .push_collecting_session(setup);
        assert!(
            !dispatch
                .relation_pair_is_session_independent(&dispatch.relate_key_for(reference, number)),
            "an infer reference names its declaration's variable"
        );
        let foreign = graph.intern_node(SemanticNodeData::InferRef {
            name: verter_type_expr::OwnedStr::from("V"),
            binder: crate::semantic_query::InferBinderFactory::synthetic(2),
        });
        assert!(
            dispatch
                .relation_pair_is_session_independent(&dispatch.relate_key_for(foreign, number)),
            "another binder's infer reference is independent"
        );
    }

    fn reverse_setup(param: SemanticNodeId) -> InferenceSessionSetup {
        InferenceSessionSetup::new(
            &crate::semantic_query_memo::SemanticGraphStore::default(),
            Arc::from(vec![InferenceInfoSetup::new(param, Arc::from("T"))].into_boxed_slice()),
            VariancePhase::Covariant,
            InferencePassKind::Ordinary,
            InferenceCandidatePriority::HomomorphicMapped,
            NoInferMask::empty(),
            ConstParamPolicy::NonConst,
            ContextualInferenceMode::None,
        )
    }

    fn reverse_spec(param: SemanticNodeId) -> ReverseHomomorphicSpec {
        ReverseHomomorphicSpec {
            mapped_node: SemanticNodeId(301),
            base_infer: param,
            mapper_parameter: SemanticNodeId(302),
            template: SemanticNodeId(303),
            modifiers: ReverseMappedModifiers {
                optionality: OptionalityMod::Keep,
                readonly: ReadonlyMod::Keep,
            },
        }
    }

    /// Compile-time witness over every capability family: this private
    /// function item is nameable only from the relation authority's own
    /// module tree, and its sole output is the closed reducer lattice rather
    /// than a standalone binding map.
    #[expect(dead_code, reason = "type-checked signature witness; never called")]
    fn reverse_mapped_pass_returns_relation_result<
        C: crate::resolver_core::ResolverCapabilities,
    >() {
        let _pass: fn(
            &ProjectSemanticDispatch<'static, C>,
            SemanticNodeId,
            &ReverseHomomorphicSpec,
            &mut Vec<InferBinding>,
        ) -> RelationResult = ProjectSemanticDispatch::<'static, C>::relate_reverse_homomorphic;
    }

    fn classify_relation_result_exhaustively(result: RelationResult) {
        match result {
            RelationResult::Assignable { .. }
            | RelationResult::NotAssignable
            | RelationResult::Unknown => {}
        }
    }

    pub fn reverse_mapped_inference_is_relation_owned_in_session() {
        // The signature half is the compile-time
        // `reverse_mapped_pass_returns_relation_result` witness above.
        classify_relation_result_exhaustively(RelationResult::Unknown);

        let active_param = SemanticNodeId(304);
        let aggregate = SemanticNodeId(305);
        let fallback = SemanticNodeId(306);

        let mut inactive = InferenceSession::new(SessionId(1), reverse_setup(active_param));
        assert!(
            !inactive.open_reverse_frame(reverse_spec(SemanticNodeId(999))),
            "a reverse mapping opens only over a parameter of the frozen session setup"
        );
        assert!(inactive.open_reverse_frame(reverse_spec(active_param)));
        assert!(
            !inactive.deposit_reverse_aggregate(
                SemanticNodeId(999),
                aggregate,
                InferenceCandidatePriority::HomomorphicMapped,
            ),
            "a reverse aggregate cannot bind outside the frozen session setup"
        );
        let inactive_bindings = inactive
            .stage_fixation(|nodes, _| nodes.first().copied().unwrap_or(fallback))
            .expect("collecting session stages");
        assert_eq!(
            inactive_bindings[0].bound, fallback,
            "a refused deposit must leave no independently publishable reverse result"
        );

        let mut active = InferenceSession::new(SessionId(2), reverse_setup(active_param));
        assert!(
            !active.deposit_reverse_aggregate(
                active_param,
                aggregate,
                InferenceCandidatePriority::HomomorphicMapped,
            ),
            "a reverse aggregate binds only while its reverse mapping is in flight"
        );
        assert!(active.open_reverse_frame(reverse_spec(active_param)));
        assert!(active.deposit_reverse_aggregate(
            active_param,
            aggregate,
            InferenceCandidatePriority::HomomorphicMapped,
        ));
        let active_bindings = active
            .stage_fixation(|nodes, _| nodes.first().copied().unwrap_or(fallback))
            .expect("collecting session stages");
        assert_eq!(
            active_bindings[0].bound, aggregate,
            "the accepted aggregate reaches bindings only through session fixation"
        );
    }
}

/// Whether `surface` is a weak type (`isWeakType`): at least one property,
/// every property optional, and no call, construct or index signature.
fn surface_is_weak(surface: &SurfaceView) -> bool {
    let members = surface.closed().complete_members();
    !members.is_empty()
        && members.iter().all(|member| member.optional)
        && surface.call_signatures.is_empty()
        && surface.construct_signatures.is_empty()
        && surface.index_signatures.is_empty()
        && !surface.closed().has_index_signature()
}

/// Batched negative assignability proofs over plain closed object types: a
/// source lacking a property the target requires is not assignable to it,
/// whatever else the two declare (the checker's `getUnmatchedProperty`). A
/// caller relating many sources to one target reads the target's
/// [`ProjectSemanticDispatch::assignability_refuting_keys`] once and each
/// source's [`ProjectSemanticDispatch::closed_object_own_string_keys`] once,
/// and relates through the authority only the sources the keys leave
/// undecided.
impl<C: crate::resolver_core::ResolverCapabilities> ProjectSemanticDispatch<'_, C> {
    /// The string keys of the properties `target` requires that no source
    /// can supply but by declaring them itself: every required string-keyed
    /// property of the object surface `target` stands for that the global
    /// `Object` interface of `canonical`'s project does not declare (an
    /// object type's apparent type carries `Object`'s members, so a source
    /// lacking `toString` still has it). A plain closed object source
    /// ([`Self::closed_object_own_string_keys`]) lacking any of them is not
    /// assignable to `target`.
    ///
    /// `None` when `target` is no object surface or the `Object` interface
    /// does not settle: no refutation is proved. `target`'s identity
    /// carriers are read through `settle` ([`CarrierSettle`]).
    pub(super) fn assignability_refuting_keys(
        &self,
        target: SemanticNodeId,
        canonical: &str,
        settle: CarrierSettle<'_>,
    ) -> Option<Vec<Arc<str>>> {
        match settle(target) {
            IdentityCarrierUnwrap::Concrete(concrete) => {
                self.assignability_refuting_keys_of(concrete, canonical)
            }
            IdentityCarrierUnwrap::Unresolvable => None,
        }
    }

    /// [`Self::assignability_refuting_keys`] for a `concrete` target the
    /// caller has already unwrapped from its identity carriers.
    ///
    /// The global `Object` interface is read IN PLACE here, through
    /// [`Self::global_wrapper_surface`], once `concrete` is known to be an
    /// object surface: that wrapper read has no key and finish of its own
    /// yet, so a caller that steps its reads cannot demand it as a request
    /// and this function still waits on it inside the call. Once the
    /// interface is in hand the answer is [`Self::refuting_keys_from`].
    pub(super) fn assignability_refuting_keys_of(
        &self,
        concrete: SemanticNodeId,
        canonical: &str,
    ) -> Option<Vec<Arc<str>>> {
        if !matches!(
            self.graph().node_data(concrete).as_deref(),
            Some(SemanticNodeData::Object(_))
        ) {
            return None;
        }
        let apparent = self.global_wrapper_surface("Object", &[], canonical);
        self.refuting_keys_from(concrete, apparent)
    }

    /// The refuting keys of the object surface `concrete`, given the global
    /// `Object` interface its project declares: every required string-keyed
    /// property that interface does not declare. Reads only the graph.
    /// `None` when `concrete` is no object surface or the interface did not
    /// settle.
    pub(super) fn refuting_keys_from(
        &self,
        concrete: SemanticNodeId,
        apparent: super::apparent_type::GlobalWrapper,
    ) -> Option<Vec<Arc<str>>> {
        let graph = self.graph();
        let data = graph.node_data(concrete)?;
        let SemanticNodeData::Object(surface) = data.as_ref() else {
            return None;
        };
        let apparent = match apparent {
            super::apparent_type::GlobalWrapper::Surface(node) => Some(graph.node_data(node)?),
            super::apparent_type::GlobalWrapper::Absent => None,
            super::apparent_type::GlobalWrapper::Unsettled => return None,
        };
        let apparent = match apparent.as_deref() {
            Some(SemanticNodeData::Object(view)) => Some(view),
            Some(_) => return None,
            None => None,
        };
        Some(
            surface
                .positive_members()
                .iter()
                .filter(|member| !member.optional)
                .filter_map(|member| match &member.key {
                    crate::semantic_query::AuthoredPropertyKey::String(key) => Some(key),
                    _ => None,
                })
                .filter(|key| {
                    apparent.is_none_or(|view| {
                        matches!(
                            view.project_known_key(&crate::semantic_query::PropertyKey::String(
                                (*key).clone()
                            )),
                            crate::semantic_query::SurfaceKeyProjection::AbsentProven
                        )
                    })
                })
                .map(|key| Arc::from(key.as_ref()))
                .collect(),
        )
    }

    /// Every property key of the object surface `source` stands for, when
    /// that surface is a plain closed object: string-keyed members only, no
    /// index signature (which supplies keys no member names) and no call or
    /// construct signature (which gives it the apparent `Function`
    /// members). Such a source has exactly these properties and the
    /// apparent `Object` interface's, so a key absent here that
    /// [`Self::assignability_refuting_keys`] names refutes its
    /// assignability. `None` for any other source. `source`'s identity
    /// carriers are read through `settle` ([`CarrierSettle`]).
    pub(super) fn closed_object_own_string_keys(
        &self,
        source: SemanticNodeId,
        settle: CarrierSettle<'_>,
    ) -> Option<Vec<Arc<str>>> {
        match settle(source) {
            IdentityCarrierUnwrap::Concrete(concrete) => self.closed_object_keys_of(concrete),
            IdentityCarrierUnwrap::Unresolvable => None,
        }
    }

    /// [`Self::closed_object_own_string_keys`] for a `concrete` source the
    /// caller has already unwrapped from its identity carriers. Reads only
    /// the graph.
    pub(super) fn closed_object_keys_of(&self, concrete: SemanticNodeId) -> Option<Vec<Arc<str>>> {
        let data = self.graph().node_data(concrete)?;
        let SemanticNodeData::Object(surface) = data.as_ref() else {
            return None;
        };
        if !surface.key_domain_is_closed()
            || !surface.call_signatures().is_empty()
            || !surface.construct_signatures().is_empty()
        {
            return None;
        }
        surface
            .positive_members()
            .iter()
            .map(|member| match &member.key {
                crate::semantic_query::AuthoredPropertyKey::String(key) => {
                    Some(Arc::from(key.as_ref()))
                }
                _ => None,
            })
            .collect()
    }
}
