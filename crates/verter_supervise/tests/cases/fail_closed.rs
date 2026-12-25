//! When containment or telemetry cannot be established the child never
//! runs; when either is lost mid-run the tree is killed. Missing telemetry is
//! `null`, never zero.

use std::process::Stdio;

use super::support::{fixture, scratch, str_field, supervise_in, supervisor};

const LIMITS: &[&str] = &["--mem-mb", "256", "--timeout-ms", "30000"];

fn errors(result: &serde_json::Value) -> Vec<String> {
    result["errors"]
        .as_array()
        .expect("errors array")
        .iter()
        .map(|error| error.as_str().unwrap().to_owned())
        .collect()
}

/// A refused run: exit 125, the program never ran, and nothing reads as a
/// measurement.
fn assert_refused(run: &super::support::Run, marker: &std::path::Path, reason: &str) {
    let result = &run.result;
    let shown = format!("stderr: {}\nresult: {result:#}", run.stderr);
    assert_eq!(run.code, Some(125), "{shown}");
    assert!(
        !marker.exists(),
        "the program ran although launch was refused\n{shown}"
    );
    assert_eq!(result["launched"], false, "{shown}");
    assert!(result["exitCode"].is_null(), "{shown}");
    assert!(result["wallMs"].is_null(), "{shown}");
    assert!(
        result["peakBytes"].is_null(),
        "missing telemetry must be null, never zero\n{shown}"
    );
    assert!(
        errors(result).iter().any(|error| error.contains(reason)),
        "the errors do not mention {reason:?}\n{shown}"
    );
    assert!(
        run.stderr.contains(reason),
        "stderr does not mention {reason:?}\n{shown}"
    );
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "needs a delegated cgroup v2 subtree (systemd-run --user --scope -p Delegate=yes)"
)]
fn a_program_that_cannot_be_spawned_is_reported_not_run() {
    let dir = scratch("spawn-failure");
    let missing = dir.join("no-such-program-verter");
    let output = std::process::Command::new(supervisor())
        .arg("run")
        .args(LIMITS)
        .args(super::support::platform_flags())
        .arg("--out")
        .arg(dir.join("result.json"))
        .arg("--")
        .arg(&missing)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let run = super::support::finish(&dir, output.status.code(), &output.stderr);
    assert_refused(&run, &dir.join("never-created"), "spawn");
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "needs a delegated cgroup v2 subtree (systemd-run --user --scope -p Delegate=yes)"
)]
fn a_failed_telemetry_probe_refuses_to_launch() {
    let dir = scratch("telemetry-refusal");
    let marker = dir.join("ran");
    let marker_text = marker.to_string_lossy().into_owned();
    let run = supervise_in(
        &dir,
        LIMITS,
        &["touch", &marker_text],
        &[(verter_supervise::FAULT_ENV, "telemetry")],
    );
    assert_refused(&run, &marker, "telemetry");
}

#[test]
fn a_failure_to_establish_containment_refuses_to_launch() {
    let dir = scratch("containment-refusal");
    let marker = dir.join("ran");
    let marker_text = marker.to_string_lossy().into_owned();
    let run = supervise_in(
        &dir,
        LIMITS,
        &["touch", &marker_text],
        &[(verter_supervise::FAULT_ENV, "containment")],
    );
    assert_refused(&run, &marker, "containment");
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "needs a delegated cgroup v2 subtree (systemd-run --user --scope -p Delegate=yes)"
)]
fn telemetry_lost_mid_run_kills_the_tree() {
    let dir = scratch("telemetry-midrun");
    let run = supervise_in(
        &dir,
        &[
            "--mem-mb",
            "256",
            "--timeout-ms",
            "30000",
            "--sample-ms",
            "10",
        ],
        &["sleep", "20000"],
        &[(verter_supervise::FAULT_ENV, "telemetry-midrun")],
    );
    assert_eq!(run.code, Some(125), "stderr: {}", run.stderr);
    assert_eq!(str_field(&run.result, "killedBy"), Some("supervisor-error"));
    assert_eq!(run.result["launched"], true);
    assert!(run.result["wallMs"].as_f64().unwrap() < 10_000.0);
    assert!(errors(&run.result)
        .iter()
        .any(|error| error.contains("telemetry")));
}

#[test]
fn a_usage_error_launches_nothing() {
    let dir = scratch("usage");
    let marker = dir.join("ran");
    let output = std::process::Command::new(supervisor())
        .args(["run", "--mem-mb", "0", "--timeout-ms", "1000", "--out"])
        .arg(dir.join("result.json"))
        .arg("--")
        .arg(fixture())
        .arg("touch")
        .arg(&marker)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(125));
    assert!(!marker.exists());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--mem-mb must be a positive integer"));
}

/// Without explicit consent the sampled macOS backend refuses: sampling is
/// never selected silently.
#[cfg(target_os = "macos")]
#[test]
fn the_sampled_backend_refuses_without_consent() {
    let dir = scratch("no-consent");
    let marker = dir.join("ran");
    let output = std::process::Command::new(supervisor())
        .arg("run")
        .args(LIMITS)
        .arg("--out")
        .arg(dir.join("result.json"))
        .arg("--")
        .arg(fixture())
        .arg("touch")
        .arg(&marker)
        .output()
        .unwrap();
    let run = super::support::finish(&dir, output.status.code(), &output.stderr);
    assert_refused(&run, &marker, "--allow-sampled");
}

/// On Linux without a delegated cgroup v2 subtree the supervisor refuses;
/// with one it launches under a hard cap. Either way it never runs the
/// program uncontained.
#[cfg(target_os = "linux")]
#[test]
fn linux_launches_only_inside_a_cgroup() {
    assert_launched_only_inside_a_cgroup("linux-cgroup", &[]);
}

/// The program runs from the moment it is spawned, so a short one can end
/// before the watchdog answers its release. It ran, and is reported so.
#[cfg(target_os = "linux")]
#[test]
fn a_program_that_ends_before_its_release_is_reported_as_run() {
    assert_launched_only_inside_a_cgroup(
        "ends-before-release",
        &[(verter_supervise::FAULT_ENV, "end-before-release")],
    );
}

#[cfg(target_os = "linux")]
fn assert_launched_only_inside_a_cgroup(name: &str, env: &[(&str, &str)]) {
    let dir = scratch(name);
    let marker = dir.join("ran");
    let marker_text = marker.to_string_lossy().into_owned();
    let run = supervise_in(&dir, LIMITS, &["touch", &marker_text], env);
    if run.code == Some(125) {
        assert_refused(&run, &marker, "cgroup");
    } else {
        let shown = format!("stderr: {}\nresult: {:#}", run.stderr, run.result);
        assert_eq!(run.code, Some(0), "{shown}");
        assert!(marker.exists(), "{shown}");
        assert_eq!(run.result["launched"], true, "{shown}");
        assert_eq!(run.result["exitCode"], 0, "{shown}");
        assert_eq!(str_field(&run.result, "containment"), Some("hard"));
        assert_eq!(str_field(&run.result, "backend"), Some("linux-cgroup-v2"));
    }
}

/// The program is suspended until its release, so a child that ended before
/// it was killed from outside and never ran.
#[cfg(target_os = "macos")]
#[test]
fn a_child_that_ends_before_its_release_is_refused() {
    let dir = scratch("ends-before-release");
    let marker = dir.join("ran");
    let marker_text = marker.to_string_lossy().into_owned();
    let run = supervise_in(
        &dir,
        LIMITS,
        &["touch", &marker_text],
        &[(verter_supervise::FAULT_ENV, "end-before-release")],
    );
    assert_refused(&run, &marker, "ended before its release");
}
