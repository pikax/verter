//! Registration and shadowing behavior of the shared ambient-library harness.
use std::sync::Arc;

use verter_session_query::resolution::ProjectId;

use super::harness::{build_hermetic_host_with_lib, STUB_LIB_ES5};

/// `Pick` is the canonical mapped-type test marker. After the harness
/// builds a host with `STUB_LIB_ES5` registered, the workspace MUST
/// resolve `Pick` through `lookup_ambient_symbol`.
#[test]
fn stub_lib_pick_resolves() {
    let host = build_hermetic_host_with_lib(&[], &[("lib.es5.d.ts", STUB_LIB_ES5)]);
    // Read consumers route through `host.workspace_read()` (the
    // `WorkspaceRead` trait surface).
    let workspace = host.workspace_read();
    let key = workspace
        .project_stable_key(ProjectId(0))
        .expect("hermetic host with lib MUST have a configured project");
    let hit = workspace
        .lookup_ambient_symbol(key, "Pick")
        .expect("STUB_LIB_ES5 MUST expose Pick to the symbol_index");
    assert_eq!(hit.canonical_id.as_ref(), "lib.es5.d.ts");
    // Registry hit virtual id is project-scoped.
    let v: &str = &hit.virtual_id;
    assert!(v.starts_with("ambient:/"), "got {v}");
    assert!(v.ends_with("/lib.es5.d.ts"));

    // `read_ambient_lib` returns the source while `read_file` does not
    // (ambient registry is a separate surface from the snapshot).
    let s = workspace
        .read_ambient_lib(key, "lib.es5.d.ts")
        .expect("ambient registry MUST expose source");
    assert!(s.contains("type Pick"), "got source = {s:?}");
}

/// Independent hosts resolve the same registered symbol under the same project key.
#[test]
fn register_ambient_lib_idempotent() {
    let host_a = build_hermetic_host_with_lib(&[], &[("lib.es5.d.ts", STUB_LIB_ES5)]);
    let host_b = build_hermetic_host_with_lib(&[], &[("lib.es5.d.ts", STUB_LIB_ES5)]);
    // Read consumers route through `host.workspace_read()`.
    let key_a = host_a
        .workspace_read()
        .project_stable_key(ProjectId(0))
        .unwrap();
    let key_b = host_b
        .workspace_read()
        .project_stable_key(ProjectId(0))
        .unwrap();
    // Same configured project (same workspace_root + tsconfig) → same
    // ProjectStableKey across hosts.
    assert_eq!(key_a, key_b);
    // Both registries expose Pick. Read consumers route through
    // `host.workspace_read()`.
    assert!(host_a
        .workspace_read()
        .lookup_ambient_symbol(key_a, "Pick")
        .is_some());
    assert!(host_b
        .workspace_read()
        .lookup_ambient_symbol(key_b, "Pick")
        .is_some());
}

/// A user file at the same canonical_id wins over the ambient
/// lib through `read_ambient_lib`'s overlay/snapshot shadowing check.
#[test]
fn vfs_shadowing_overlay_wins() {
    let host = build_hermetic_host_with_lib(&[], &[("lib.es5.d.ts", STUB_LIB_ES5)]);
    // Read consumers route through `host.workspace_read()`; mutators
    // (`notify_upsert`) go through the dedicated host wrapper.
    let workspace = host.workspace_read();
    let key = workspace.project_stable_key(ProjectId(0)).unwrap();
    // Initial state: ambient lib reachable.
    assert!(workspace.read_ambient_lib(key, "lib.es5.d.ts").is_some());
    // Open an editor buffer at the same canonical_id.
    host.notify_upsert("lib.es5.d.ts", Arc::from("// user override"));
    assert!(
        workspace.read_ambient_lib(key, "lib.es5.d.ts").is_none(),
        "user overlay MUST shadow ambient lib via read_ambient_lib"
    );
    // The user file is what `read_file` returns.
    let s = workspace.read_file("lib.es5.d.ts").unwrap();
    assert_eq!(&*s, "// user override");
}
