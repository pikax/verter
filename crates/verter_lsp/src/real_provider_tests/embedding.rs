//! The library and the language server lead from a position to the same place,
//! where the server asks a type provider and the library needs none.

use verter_workspace::native_fs::NativeFs;

use crate::documents::line_index::LineIndex;
use crate::test_harness::{library_targets, place, real_provider_test, RealProviderTestSession};

/// The files of the fixture, as an embedding program hands them over.
#[derive(Clone)]
struct OnDisk(String);

impl verter_embed::FileAccess for OnDisk {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        let source = NativeFs::new().read_file(&format!("{}/{path}", self.0))?;
        Some(source.as_bytes().to_vec())
    }
}

/// Compares the targets of `spots` in `path`, where `|` marks the position and
/// `warm` is a name that the provider completes there once it is ready.
async fn assert_same_targets(
    session: &RealProviderTestSession,
    path: &str,
    warm: (&str, &str),
    spots: &[&str],
) {
    let root = RealProviderTestSession::uri_to_path(&session.workspace_uri(""));
    let root = root.trim_end_matches('/');
    let files = OnDisk(root.to_owned());
    let read = |path: &str| {
        let bytes = verter_embed::FileAccess::read_file(&files, path);
        String::from_utf8(bytes.expect("a file of the fixture")).expect("UTF-8")
    };
    let source = read(path);
    let uri = session.open_fixture_file(path).await;
    let (needle, name) = warm;
    if !session
        .require_or_skip_ready(&uri, needle, needle.len(), name)
        .await
    {
        return;
    }
    session.settle_import_dependencies(&uri).await;

    let mut library = Vec::new();
    let mut served = Vec::new();
    for spot in spots {
        let (before, after) = spot.split_once('|').expect("a mark");
        let start = source.find(&format!("{before}{after}")).expect(spot);
        let offset = start + before.len();
        let found = library_targets(files.clone(), path, &source, offset);
        assert!(!found.is_empty(), "{spot} leads nowhere");
        library.push((*spot, found));

        let lines = LineIndex::new_utf16(&source);
        let position = lines.offset_to_position(offset as u32).expect("a position");
        let mut places = Vec::new();
        for location in session.definition_locations(&uri, position).await {
            let file = RealProviderTestSession::uri_to_path(&location.uri);
            let name = file.strip_prefix(root).expect("a file of the fixture");
            let name = name.trim_start_matches('/');
            let lines = LineIndex::new_utf16(&read(name));
            let offset = |at| lines.position_to_offset(&at).expect("an offset") as usize;
            let range = location.range;
            places.push(place(name, offset(range.start), offset(range.end)));
        }
        served.push((*spot, places));
    }
    assert_eq!(library, served, "{path}");
}

real_provider_test!(
    embedding_vue_script_targets,
    fixture = "single-project",
    async fn run(session) {
        assert_same_targets(
            session,
            "src/App.vue",
            ("{{ form", "formatted"),
            &["{{ |title", "{{ |doubled", "click=\"|increment", "v-model=\"|inputVal"],
        )
        .await;
    }
);

real_provider_test!(
    embedding_vue_loop_targets,
    fixture = "single-project",
    async fn run(session) {
        assert_same_targets(
            session,
            "src/App.vue",
            ("{{ form", "formatted"),
            &["in |items", ":key=\"|index", "{{ |item }}"],
        )
        .await;
    }
);

real_provider_test!(
    embedding_vue_slot_targets,
    fixture = "single-project",
    async fn run(session) {
        assert_same_targets(
            session,
            "src/TemplateSlotCases.vue",
            ("{{ outerL", "outerLabel"),
            &["<|TypedSlotComp", "{{ |slotIndex", "{{ |slotItem.name", "{{ |outerLabel"],
        )
        .await;
    }
);

real_provider_test!(
    embedding_svelte_targets,
    fixture = "svelte-parity",
    async fn run(session) {
        // `{contractProp}` stands for two things: the server names the parent's
        // binding alone, the library the child's prop as well.
        assert_same_targets(
            session,
            "src/components/PropParent.svelte",
            ("{contract", "contractProp"),
            &["<|PropChild", "|optionalFlag="],
        )
        .await;
    }
);
