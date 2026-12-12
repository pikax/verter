//! Template condition narrowing through the production IDE route, against
//! BOTH real providers.
//!
//! Every fixture is a complete SFC from `verter_compiler::flow_check::
//! ide_fixtures`. It is opened through the language server exactly as an
//! editor opens it: the ordinary `CompileTarget::IDE` emitter generates the
//! carrier, the provider checks it, and the merged diagnostics are mapped back
//! to the SFC. The mapped error set must equal the fixture's exact
//! `(code, authored span)` set — valid callbacks report nothing, invalid twins
//! report exactly their planted errors, and dropping an essential condition
//! reports exactly the reads it guarded. The script canary proves the provider
//! checked the file before a template result is accepted.

use std::future::Future;
use std::panic::AssertUnwindSafe;

use futures_util::FutureExt;
use tower_lsp_server::ls_types::{
    Diagnostic, DiagnosticSeverity, DidChangeTextDocumentParams, DidChangeWatchedFilesParams,
    DidCloseTextDocumentParams, FileChangeType, FileEvent, NumberOrString,
    TextDocumentContentChangeEvent, TextDocumentIdentifier, Uri, VersionedTextDocumentIdentifier,
};
use tower_lsp_server::LanguageServer;
use verter_compiler::flow_check::fixtures::Expected;
use verter_compiler::flow_check::ide_fixtures::{
    component_matrix, flat_matrix, nested_component_matrix, nested_matrix, SfcFixture,
};
use verter_compiler::flow_check::seam::Span;

use crate::flow_fixture_tests::{semantic_partitions, PARTITIONS_PER_SESSION};
use crate::test_harness::{real_provider_test, PublishedWorkspaceFile, RealProviderTestSession};

const FIXTURE: &str = "flow-narrowing";

fn code_of(diagnostic: &Diagnostic) -> u32 {
    match &diagnostic.code {
        Some(NumberOrString::Number(code)) => *code as u32,
        Some(NumberOrString::String(code)) => code.parse().unwrap_or(0),
        None => 0,
    }
}

/// `None` when a stale diagnostic still refers to a longer previous source.
fn try_authored_span(
    session: &RealProviderTestSession,
    uri: &Uri,
    diagnostic: &Diagnostic,
) -> Option<Span> {
    let doc = session.server().test_documents().get(uri)?;
    let start = doc.line_index.position_to_offset(&diagnostic.range.start)?;
    let end = doc.line_index.position_to_offset(&diagnostic.range.end)?;
    Some(Span::new(start, end))
}

/// One project member for a corpus. Each case still opens its complete source
/// through the real watched-file and editor lifecycle. The file remains on
/// disk until all cases close, so old missing roots cannot accumulate.
struct OpenDocument {
    uri: Uri,
    version: i32,
}

struct FixtureSlot {
    relative: String,
    file: PublishedWorkspaceFile,
    change: FileChangeType,
    open: Option<OpenDocument>,
}

impl FixtureSlot {
    fn new(session: &RealProviderTestSession) -> Self {
        let relative = session.scratch_relative("src/Corpus", "vue");
        let file = session.publish_workspace_file(&relative, "<template />");
        Self {
            relative,
            file,
            change: FileChangeType::CREATED,
            open: None,
        }
    }

    async fn close(&mut self, session: &RealProviderTestSession) {
        if let Some(open) = self.open.take() {
            session
                .server()
                .did_close(DidCloseTextDocumentParams {
                    text_document: TextDocumentIdentifier { uri: open.uri },
                })
                .await;
        }
    }

    async fn with_fixture<T, Fut>(
        &mut self,
        session: &RealProviderTestSession,
        fixture: &SfcFixture,
        body: impl FnOnce(Uri) -> Fut,
    ) -> T
    where
        Fut: Future<Output = T>,
    {
        self.file.replace_contents(&fixture.source);
        let change = self.change;
        self.change = FileChangeType::CHANGED;
        session
            .server()
            .did_change_watched_files(DidChangeWatchedFilesParams {
                changes: vec![FileEvent {
                    uri: session.workspace_uri(&self.relative),
                    typ: change,
                }],
            })
            .await;
        let uri = if let Some(open) = &mut self.open {
            open.version += 1;
            let uri = open.uri.clone();
            let version = open.version;
            session
                .server()
                .did_change(DidChangeTextDocumentParams {
                    text_document: VersionedTextDocumentIdentifier {
                        uri: uri.clone(),
                        version,
                    },
                    content_changes: vec![TextDocumentContentChangeEvent {
                        range: None,
                        range_length: None,
                        text: fixture.source.clone(),
                    }],
                })
                .await;
            uri
        } else {
            // The watcher sees the published file. didOpen can use the bytes
            // we just wrote without another filesystem read.
            let uri = session.open_virtual(&self.relative, &fixture.source).await;
            self.open = Some(OpenDocument {
                uri: uri.clone(),
                version: 1,
            });
            uri
        };
        let outcome = AssertUnwindSafe(body(uri)).catch_unwind().await;
        if outcome.is_err() {
            // A failed case must not leave an open document whose file is
            // about to be deleted with the slot.
            self.close(session).await;
        }
        match outcome {
            Ok(value) => value,
            Err(payload) => std::panic::resume_unwind(payload),
        }
    }
}

/// The mapped error diagnostics of the open `fixture` once its own canary
/// proves the provider checked this source. A previous case's TS2322 does
/// not count: the canary span is part of this fixture.
async fn checked_errors(
    session: &RealProviderTestSession,
    fixture: &SfcFixture,
    uri: &Uri,
) -> Vec<Expected> {
    session.ensure_synced(uri).await;
    // Most opens already have the synced result. If the project is still
    // warming up, wait for the coordinator's publication receipt.
    for settled in [false, true] {
        if settled {
            session.server().test_settle_open_document(uri).await;
        }
        let diagnostics = session.server().test_merged_diagnostics(uri).await;
        let errors: Vec<Expected> = diagnostics
            .iter()
            .filter(|d| d.severity == Some(DiagnosticSeverity::ERROR))
            .filter_map(|d| {
                Some(Expected {
                    code: code_of(d),
                    authored: try_authored_span(session, uri, d)?,
                })
            })
            .collect();
        if errors.contains(&Expected {
            code: 2322,
            authored: fixture.canary,
        }) {
            return errors;
        }
    }
    panic!(
        "[{}] {}: the provider never reported the canary, so the template was not checked",
        session.provider_kind().label(),
        fixture.name
    );
}

/// The reported errors equal the fixture's, with multiplicity.
fn check_exact(fixture: &SfcFixture, reported: &[Expected]) -> Result<(), String> {
    let mut reported = reported.to_vec();
    reported.sort();
    if reported == fixture.expected {
        return Ok(());
    }
    let describe = |items: &[Expected]| -> String {
        items
            .iter()
            .map(|e| {
                format!(
                    "TS{}@{}..{} `{}`",
                    e.code,
                    e.authored.start,
                    e.authored.end,
                    fixture
                        .source
                        .get(e.authored.start as usize..e.authored.end as usize)
                        .unwrap_or("<outside>")
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    Err(format!(
        "{}: diagnostics differ\n  expected: [{}]\n  reported: [{}]",
        fixture.name,
        describe(&fixture.expected),
        describe(&reported)
    ))
}

/// Open `fixture`, require its exact error set, run `after` against the still
/// open document, and close it.
async fn assert_fixture<Fut>(
    session: &RealProviderTestSession,
    slot: &mut FixtureSlot,
    fixture: &SfcFixture,
    after: impl FnOnce(Uri) -> Fut,
) where
    Fut: Future<Output = ()>,
{
    slot.with_fixture(session, fixture, |uri| async move {
        let reported = checked_errors(session, fixture, &uri).await;
        if let Err(mismatch) = check_exact(fixture, &reported) {
            panic!("[{}] {mismatch}", session.provider_kind().label());
        }
        after(uri).await;
    })
    .await;
}

async fn assert_semantic_fixture(
    session: &RealProviderTestSession,
    slot: &mut FixtureSlot,
    fixture: &SfcFixture,
) {
    assert_fixture(session, slot, fixture, |uri| async move {
        for hover in &fixture.hovers {
            let doc_position = {
                let doc = session
                    .server()
                    .test_documents()
                    .get(&uri)
                    .expect("the fixture is open");
                doc.line_index
                    .offset_to_position(hover.authored.start)
                    .expect("a hovered identifier lies inside the source")
            };
            let text = match session.hover_text(&uri, doc_position).await {
                Some(text) => text,
                None => {
                    session.server().test_settle_open_document(&uri).await;
                    session
                        .hover_text(&uri, doc_position)
                        .await
                        .unwrap_or_default()
                }
            };
            assert!(
                text.contains(hover.contains),
                "[{}] {}: the contextually typed parameter `{}` must hover as `{}`; got {text:?}",
                session.provider_kind().label(),
                fixture.name,
                &fixture.source[hover.authored.start as usize..hover.authored.end as usize],
                hover.contains,
            );
        }
    })
    .await;
}

// Keep the original open/edit/close boundaries, but amortize project
// initialization across several independent document lifetimes.
macro_rules! semantic_batch {
    ($index:literal) => {
        paste::paste! {
            real_provider_test!(
                [<flow_narrowing_semantics_batch_ $index>],
                fixture = FIXTURE,
                async fn run(session) {
                    let partitions = semantic_partitions();
                    let batch = partitions.chunks(PARTITIONS_PER_SESSION).nth($index)
                        .expect("every registered flow batch must have fixtures");
                    let mut slot = FixtureSlot::new(session);
                    for fixtures in batch {
                        for fixture in fixtures {
                            assert_semantic_fixture(session, &mut slot, fixture).await;
                        }
                        slot.close(session).await;
                    }
                }
            );
        }
    };
}

macro_rules! semantic_batches {
    ($($index:literal),+) => {
        pub(crate) const REGISTERED_BATCHES: &[usize] = &[$($index),+];
        $(semantic_batch!($index);)+
    };
}

semantic_batches!(0, 1, 2, 3, 4, 5);

async fn run_narrowing_matrix(
    session: &RealProviderTestSession,
    build: fn(usize, bool) -> SfcFixture,
    sizes: &[usize],
) {
    let mut slot = FixtureSlot::new(session);
    for &size in sizes {
        for broken in [false, true] {
            let fixture = build(size, broken);
            assert_eq!(fixture.guarded_callbacks, size, "{}", fixture.name);
            assert_fixture(session, &mut slot, &fixture, |_| async {}).await;
            slot.close(session).await;
            if broken {
                // One planted error per callback, plus the canary.
                assert_eq!(
                    fixture.expected.len(),
                    fixture.guarded_callbacks + 1,
                    "{}: one planted error per callback",
                    fixture.name
                );
            }
        }
    }
}

// Each shape uses one project for the small sweep. The real provider
// checks both twins of every size with a fresh open and exact authored spans.
const LIVE_MATRIX_SIZES: [usize; 4] = [16, 32, 64, 128];

// Each component branch guards both an onPick prop and a slot click.
// Keep all live sizes in callbacks, including the original 1,024-branch case.
fn component_callbacks(callbacks: usize, broken: bool) -> SfcFixture {
    component_matrix(callbacks / 2, broken)
}

macro_rules! live_matrix {
    ($name:ident, $build:ident) => {
        real_provider_test!(
            $name,
            fixture = FIXTURE,
            async fn run(session) {
                run_narrowing_matrix(session, $build, &LIVE_MATRIX_SIZES).await;
            }
        );
    };
}

live_matrix!(flow_narrowing_every_callback, flat_matrix);
live_matrix!(flow_narrowing_nested_callbacks, nested_matrix);
live_matrix!(flow_narrowing_component_callbacks, component_callbacks);
live_matrix!(
    flow_narrowing_nested_component_callbacks,
    nested_component_matrix
);

// The full provider lane also runs the large shapes in separate projects.
// The compiler's work-counter tests exercise 128 through 1024 on every PR.
mod nightly_scale {
    use super::*;

    macro_rules! large_matrix {
        ($name:ident, $build:ident, $($size:literal),+) => {
            paste::paste! {
                $(
                    real_provider_test!(
                        [<$name _ $size>],
                        fixture = FIXTURE,
                        async fn run(session) {
                            run_narrowing_matrix(session, $build, &[$size]).await;
                        }
                    );
                )+
            }
        };
    }

    large_matrix!(flow_narrowing_every_callback, flat_matrix, 256, 512, 1024);
    large_matrix!(
        flow_narrowing_nested_callbacks,
        nested_matrix,
        256,
        512,
        1024
    );
    large_matrix!(
        flow_narrowing_component_callbacks,
        component_callbacks,
        256,
        512,
        1024,
        2048
    );
    large_matrix!(
        flow_narrowing_nested_component_callbacks,
        nested_component_matrix,
        256,
        512,
        1024
    );
}
