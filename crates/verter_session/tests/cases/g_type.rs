//! Consolidated integration-test group `type`: each module below was
//! a separate top-level tests/*.rs binary, merged to cut test-link count.
// Each entry module intentionally gets its own copy of this stateless
// fixture helper (no statics/atomics/OnceCell), so the per-entry scopes
// stay disjoint and share no state. The "duplicate mod" the lint reports
// is the intended layout, not an accident — keep the allow at every site.
#[path = "component_meta_audit/ambient_lib_harness_tests.rs"]
mod ambient_lib_harness_tests;
#[path = "g_type/flow_return_audit_contract.rs"]
// Reads optional audit capture: runs in the instrumentation lane.
#[cfg(feature = "semantic-observe")]
mod flow_return_audit_contract;
#[allow(clippy::duplicate_mod)]
#[path = "component_meta_audit/harness.rs"]
mod harness;
#[path = "g_type/internal_type_expr_transit_closure.rs"]
mod internal_type_expr_transit_closure;
#[path = "g_type/type_resolution_audit_cache_reuse_across_entrypoints.rs"]
mod type_resolution_audit_cache_reuse_across_entrypoints;
#[path = "g_type/type_resolution_audit_diamond_repeated_prop.rs"]
mod type_resolution_audit_diamond_repeated_prop;
#[path = "g_type/type_resolution_audit_intermediate_navigate_terminal_caller_mode.rs"]
mod type_resolution_audit_intermediate_navigate_terminal_caller_mode;
#[path = "g_type/type_resolution_audit_long_chain_stack_safe.rs"]
// Reads optional audit capture: runs in the instrumentation lane.
#[cfg(feature = "semantic-observe")]
mod type_resolution_audit_long_chain_stack_safe;
#[path = "g_type/type_resolution_audit_no_unrelated_imports.rs"]
mod type_resolution_audit_no_unrelated_imports;
#[path = "g_type/type_resolution_audit_pathological_recursion.rs"]
// Reads optional audit capture: runs in the instrumentation lane.
#[cfg(feature = "semantic-observe")]
mod type_resolution_audit_pathological_recursion;
#[path = "g_type/type_resolution_audit_read_once.rs"]
mod type_resolution_audit_read_once;
#[path = "g_type/type_resolution_audit_tls_propagation.rs"]
// Reads optional audit capture: runs in the instrumentation lane.
#[cfg(feature = "semantic-observe")]
mod type_resolution_audit_tls_propagation;
#[path = "g_type/typeinfo_graph_query_executor.rs"]
mod typeinfo_graph_query_executor;
#[path = "g_type/typeinfo_request_validation.rs"]
mod typeinfo_request_validation;
#[path = "g_type/typeinfo_two_owner_resolution.rs"]
mod typeinfo_two_owner_resolution;
#[path = "g_type/vue_macro_runtime_oracle.rs"]
mod vue_macro_runtime_oracle;
