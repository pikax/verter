//! The library and the language server lead from a position to the same place,
//! wherever the server answers without a type provider.
//! `real_provider_tests::embedding` covers what it asks a provider for.

use super::*;
use crate::test_harness::{library_targets, place};
use verter_embed::FileAccess;

type Fixture = &'static [(&'static str, &'static str, &'static str)];

const VUE: Fixture = &[
    (
        "src/Card.vue",
        "vue",
        r#"<script setup lang="ts">
defineProps<{ title: string }>()
defineEmits<{ close: [] }>()
defineSlots<{ header(props: { label: string }): unknown }>()
</script>
<template><slot name="header" label="é" /></template>
"#,
    ),
    (
        "src/App.vue",
        "vue",
        r#"<script setup lang="ts">
import Card from './Card.vue'
const heading = 'é'
const entries = [1]
const open = () => {}
const vFocus = {}
</script>
<template>
  <p>é</p><Card :title="heading" @close="open" unknown="y" :header="heading" close="y">
    <template #header="{ label }">{{ label }}</template>
  </Card>
  <i v-for="entry in entries" :key="entry">é {{ entry }}</i>
  <input v-focus v-show="heading" @click="open">
</template>
"#,
    ),
];

/// The child names a type of another file, so its own analysis lists nothing.
const IMPORTED: Fixture = &[
    (
        "src/contract.ts",
        "typescript",
        r#"// é
export interface Shared { subtitle?: string }
export interface Props extends Shared { headline: string; count?: number; onSave?: () => void }
export interface Emits { "row-select": [id: number]; "update:page": [page: number] }
export interface Slots { footer(props: { count: number }): unknown }
"#,
    ),
    (
        "src/Row.vue",
        "vue",
        r#"<script setup lang="ts">
import type { Emits, Props, Slots } from './contract'
defineProps<Props>()
defineEmits<Emits>()
defineSlots<Slots>()
</script>
<template><p /></template>
"#,
    ),
    (
        "src/List.vue",
        "vue",
        r#"<script setup lang="ts">
import Row from './Row.vue'
const pick = () => {}
const headline = 'd'
let shown = 1
</script>
<template>
  <Row headline="é" :subtitle="'b'" @row-select="pick" unknown="y">
    <template #footer>c</template>
  </Row>
  <Row headline="a" v-model:count="shown" v-model:page="shown" @save="pick" />
  <Row :headline />
</template>
"#,
    ),
];

const IMPORTED_SPOTS: &[&str] = &[
    "|headline=",
    ":|subtitle",
    // Written once, for the variable and for the prop.
    ":|headline",
    "@|row-select",
    "#|footer",
    "|unknown",
    // A model is a prop and an event, and a listener can be a prop as well.
    "v-model:|count",
    "v-model:|page",
    "@|save",
];

/// Events that are call signatures of two files, at the same bytes in both.
const SIGNATURES: Fixture = &[
    (
        "src/open.ts",
        "typescript",
        "export interface Open { (e: 'open'): void }\n",
    ),
    (
        "src/save.ts",
        "typescript",
        "export interface Save { (e: 'save'): void }\nexport interface Paged { (e: 'update:page' | 'close', page: number): void }\n",
    ),
    (
        "src/Dialog.vue",
        "vue",
        r#"<script setup lang="ts">
import type { Open } from './open'
import type { Paged, Save } from './save'
defineEmits<Open & Save & Paged>()
</script>
<template><p /></template>
"#,
    ),
    (
        "src/Page.vue",
        "vue",
        r#"<script setup lang="ts">
import Dialog from './Dialog.vue'
let shown = 1
</script>
<template><Dialog title="é" @open="1" @save="1" @close="1" v-model:page="shown" /></template>
"#,
    ),
];

/// The template declares a name the script declares as well.
const SHADOWED: Fixture = &[
    (
        "src/Cell.vue",
        "vue",
        r#"<script setup lang="ts">
defineProps<{ item?: string; label?: string }>()
defineSlots<{ default(props: { label: string }): unknown }>()
</script>
<template><slot label="é" /></template>
"#,
    ),
    (
        "src/Grid.vue",
        "vue",
        r#"<script setup lang="ts">
import Cell from './Cell.vue'
const item = 'é'
const label = 'b'
</script>
<template>
  <Cell v-for="item in ['a']" :key="item" :item />
  <Cell v-slot="{ label }"><Cell :label /></Cell>
  <Cell class="outside" :item :label />
</template>
"#,
    ),
];

const SHADOWED_SPOTS: &[&str] = &[
    ":key=\"item\" :|item",
    "<Cell :|label",
    "class=\"outside\" :|item",
    "class=\"outside\" :item :|label",
];

/// The child has a property of its own with the name the parent gives another.
const RENAMED: Fixture = &[
    (
        "src/Pair.vue",
        "vue",
        r#"<script setup lang="ts">
defineSlots<{ default(props: { title: string; local: number; size: number; user: object }): unknown }>()
</script>
<template><slot title="é" /></template>
"#,
    ),
    (
        "src/Page.vue",
        "vue",
        r#"<script setup lang="ts">
import Pair from './Pair.vue'
const local = 'é'
</script>
<template><Pair v-slot="{ title: local, user: { size } }">{{ local }}</Pair></template>
"#,
    ),
];

const PARTS: (&str, &str, &str) = (
    "src/parts.ts",
    "typescript",
    "export { default as OtherCard } from './OtherCard.vue'\nexport { default as UserCard } from './UserCard.vue'\n",
);
const OTHER_CARD: (&str, &str, &str) = (
    "src/OtherCard.vue",
    "vue",
    r#"<script setup lang="ts">
defineProps<{ title: string }>()
defineEmits<{ close: [] }>()
</script>
<template><slot name="header" /></template>
"#,
);
const USER_CARD: (&str, &str, &str) = (
    "src/UserCard.vue",
    "vue",
    r#"<script setup lang="ts">
// é
defineProps<{ title: string }>()
defineEmits<{ close: [] }>()
</script>
<template><p /><slot name="header" /></template>
"#,
);

/// Two components come from one module, in one import or in two.
const BARRELS: [Fixture; 2] = [
    &[
        PARTS,
        OTHER_CARD,
        USER_CARD,
        (
            "src/Page.vue",
            "vue",
            r#"<script setup lang="ts">
import { OtherCard, UserCard as OwnCard } from './parts'
const ownCard = 1
</script>
<template>
  <own-card ref="ownCard" :title="'é'" @close="1"><template #header>a</template></own-card>
  <OwnCard class="pascal" title="b" />
  <OtherCard class="other" title="c" />
</template>
"#,
        ),
    ],
    &[
        PARTS,
        OTHER_CARD,
        USER_CARD,
        (
            "src/Page.vue",
            "vue",
            r#"<script setup lang="ts">
import { OtherCard } from './parts'
import { UserCard as OwnCard } from './parts'
const ownCard = 1
</script>
<template>
  <own-card ref="ownCard" :title="'é'" @close="1"><template #header>a</template></own-card>
  <OwnCard class="pascal" title="b" />
  <OtherCard class="other" title="c" />
</template>
"#,
        ),
    ],
];

/// The name of a default import is no name of the module, which exports another
/// component by it.
const DEFAULT_IMPORT: Fixture = &[
    (
        "src/parts.ts",
        "typescript",
        "export { default as Card } from './OtherCard.vue'\nexport { default } from './UserCard.vue'\n",
    ),
    OTHER_CARD,
    USER_CARD,
    (
        "src/Page.vue",
        "vue",
        r#"<script setup lang="ts">
import Card from './parts'
</script>
<template><Card title="b" @close="1"><template #header>a</template></Card></template>
"#,
    ),
];

/// Slots whose content is written under another spelling, which never shows.
const MISSPELLED: Fixture = &[
    (
        "src/Typed.vue",
        "vue",
        r#"<script setup lang="ts">
defineSlots<{ rowItem(props: { title: string }): unknown }>()
</script>
<template><slot name="rowItem" title="a" /></template>
"#,
    ),
    (
        "src/Plain.vue",
        "vue",
        "<template><slot name=\"rowItem\" /></template>\n",
    ),
    (
        "src/Page.vue",
        "vue",
        r#"<script setup lang="ts">
import Typed from './Typed.vue'
import Plain from './Plain.vue'
</script>
<template>
  <Typed><template #row-item="{ title }">{{ title }}</template></Typed>
  <Plain><template #row-item>x</template></Plain>
</template>
"#,
    ),
];

const BARREL_SPOTS: &[&str] = &[
    "<|own-card",
    "<own|-card",
    "</own-|card",
    ":|title",
    "@|close",
    "#|header",
    "<|OwnCard",
    "class=\"pascal\" |title",
    "<|OtherCard",
    "class=\"other\" |title",
];

const VUE_SPOTS: &[&str] = &[
    "<|Card",
    "</|Card",
    ":|title",
    "@|close",
    "|unknown",
    // Attributes with the name of a slot and of an event.
    ":|header",
    "|close=\"y",
    "#|header",
    ":title=\"|heading",
    "close=\"|open",
    "in |entries",
    "v-|focus",
    "v-|show",
    "click=\"|open",
];

const SVELTE: Fixture = &[
    (
        "src/Card.svelte",
        "svelte",
        r#"<script lang="ts">
  let { title }: { title: string } = $props()
</script>
<h1>{title}</h1>
"#,
    ),
    (
        "src/App.svelte",
        "svelte",
        r#"<script lang="ts">
  import Card from './Card.svelte'
</script>
<p>é</p><Card title="é"></Card>
"#,
    ),
];

const SVELTE_SPOTS: &[&str] = &["<|Card", "</|Card"];

/// The files of a fixture, as an embedding program hands them over.
struct Given(Fixture);

impl FileAccess for Given {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        let file = self.0.iter().find(|(name, ..)| *name == path)?;
        Some(file.2.as_bytes().to_vec())
    }
}

async fn server_targets(
    server: &VerterLanguageServer,
    workspace_id: &str,
    files: Fixture,
    path: &str,
    offset: usize,
) -> Vec<String> {
    let text = |path: &str| {
        let file = files.iter().find(|(name, ..)| *name == path);
        LineIndex::new_utf16(file.expect("a file of the fixture").2)
    };
    let position = text(path)
        .offset_to_position(offset as u32)
        .expect("a position");
    let uri = workspace_uri(workspace_id, path);
    let response = server
        .goto_definition(goto_definition_params(&uri, position))
        .await
        .expect("an answer");
    let mut places = Vec::new();
    for location in response.map(definition_locations).unwrap_or_default() {
        let known = files
            .iter()
            .find(|(name, ..)| workspace_uri(workspace_id, name) == location.uri);
        let (name, ..) = known.expect("a file of the fixture");
        let lines = text(name);
        let offset = |position| lines.position_to_offset(&position).expect("an offset") as usize;
        places.push(place(
            name,
            offset(location.range.start),
            offset(location.range.end),
        ));
    }
    places
}

/// `nowhere` are the spots neither side finds anything for.
async fn assert_same_targets(files: Fixture, path: &str, spots: &[&str], nowhere: &[&str]) {
    let source = files.iter().find(|(name, ..)| *name == path).unwrap().2;
    let (_temp, service, drain_handle, _provider, workspace_id) =
        make_definition_test_server(files).await;
    let server = service.inner();
    let names = files.iter().map(|(name, ..)| *name);
    let carriers = names.filter(|name| *name != path && !name.ends_with(".ts"));
    let carriers: Vec<_> = carriers.collect();
    let uri = workspace_uri(&workspace_id, path);
    settle_child_contracts(server, &uri, &workspace_id, &carriers).await;

    let mut library = Vec::new();
    let mut served = Vec::new();
    for spot in spots {
        let (before, after) = spot.split_once('|').expect("a mark");
        let start = source.find(&format!("{before}{after}")).expect(spot);
        let offset = start + before.len();
        library.push((*spot, library_targets(Given(files), path, source, offset)));
        served.push((
            *spot,
            server_targets(server, &workspace_id, files, path, offset).await,
        ));
    }
    drain_handle.abort();
    assert_eq!(library, served);
    // Nothing found on either side would compare equal as well.
    let empty = library.iter().filter(|(_, places)| places.is_empty());
    let empty: Vec<_> = empty.map(|(spot, _)| *spot).collect();
    assert_eq!(empty, nowhere, "{library:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_vue_position_leads_to_the_same_places_as_in_the_library() {
    let nowhere = ["|unknown", ":|header", "|close=\"y", "v-|show"];
    assert_same_targets(VUE, "src/App.vue", VUE_SPOTS, &nowhere).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_of_an_imported_type_leads_to_the_same_places_as_in_the_library() {
    assert_same_targets(IMPORTED, "src/List.vue", IMPORTED_SPOTS, &["|unknown"]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_imported_call_signature_leads_to_the_same_places_as_in_the_library() {
    let spots = ["@|open", "@|save", "@|close", "v-model:|page"];
    assert_same_targets(SIGNATURES, "src/Page.vue", &spots, &[]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shorthand_leads_to_the_declaration_in_scope_as_in_the_library() {
    assert_same_targets(SHADOWED, "src/Grid.vue", SHADOWED_SPOTS, &[]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_renamed_slot_prop_leads_to_the_same_places_as_in_the_library() {
    // The last one reads a property of `user`, whatever the child has itself.
    let spots = ["{ |title: local", "title: |local", "{ |size }"];
    assert_same_targets(RENAMED, "src/Page.vue", &spots, &["{ |size }"]).await;
    // Both could be wrong in the same way.
    let [(child, _, pair), (parent, _, page)] = RENAMED else {
        panic!("two files");
    };
    let at = |path: &str, source: &str, text: &str, name: &str| {
        let start = source.find(text).expect(text);
        place(path, start, start + name.len())
    };
    let title = page.find("title: local").expect("the key");
    let local = title + "title: ".len();
    assert_eq!(
        [title, local].map(|offset| library_targets(Given(RENAMED), parent, page, offset)),
        [
            vec![at(child, pair, "title: string", "title")],
            vec![at(parent, page, "local, user", "local")],
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn one_of_several_components_of_a_module_is_told_as_in_the_library() {
    for files in BARRELS {
        assert_same_targets(files, "src/Page.vue", BARREL_SPOTS, &[]).await;
        // Both could be wrong in the same way.
        let (path, _, page) = files[3];
        let title = page.find("title=").expect("the attribute");
        let declared = USER_CARD.2.find("title: string").expect("the prop");
        assert_eq!(
            library_targets(Given(files), path, page, title),
            [place(USER_CARD.0, declared, declared + "title".len())]
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_default_import_is_told_from_an_export_of_its_name_as_in_the_library() {
    let spots = ["<|Card", "</|Card", "|title=", "@|close", "#|header"];
    assert_same_targets(DEFAULT_IMPORT, "src/Page.vue", &spots, &[]).await;
    // Both could be wrong in the same way.
    let (path, _, page) = DEFAULT_IMPORT[3];
    let user_card = [place(USER_CARD.0, 0, 0)];
    let tag = page.find("Card title").expect("the tag");
    assert_eq!(
        library_targets(Given(DEFAULT_IMPORT), path, page, tag),
        user_card
    );
    // The library leads nowhere from a script, the editor does.
    let (_temp, service, drain_handle, _provider, workspace_id) =
        make_definition_test_server(DEFAULT_IMPORT).await;
    let name = page.find("Card from").expect("the import");
    let served = server_targets(service.inner(), &workspace_id, DEFAULT_IMPORT, path, name).await;
    drain_handle.abort();
    assert_eq!(served, user_card);
}

/// The library's answer may be edited, so it leads to the declaration or
/// nowhere. The editor shows its reader the slot that was likely meant.
#[tokio::test(flavor = "multi_thread")]
async fn only_the_editor_leads_to_a_slot_of_another_spelling() {
    let (_temp, service, drain_handle, _provider, workspace_id) =
        make_definition_test_server(MISSPELLED).await;
    let server = service.inner();
    let (path, _, page) = MISSPELLED[2];
    let uri = workspace_uri(&workspace_id, path);
    let children = ["src/Typed.vue", "src/Plain.vue"];
    settle_child_contracts(server, &uri, &workspace_id, &children).await;
    let mut found = Vec::new();
    for (spot, child, declared) in [
        ("row-item=", 0, "rowItem(props: { title: string })"),
        ("title }\">", 0, "title: string"),
        ("row-item>", 1, "<slot name=\"rowItem\" />"),
    ] {
        let offset = page.find(spot).expect(spot);
        assert_eq!(
            library_targets(Given(MISSPELLED), path, page, offset),
            Vec::<String>::new(),
            "{spot}"
        );
        let (child, _, source) = MISSPELLED[child];
        let start = source.find(declared).expect(declared);
        let served = server_targets(server, &workspace_id, MISSPELLED, path, offset).await;
        let leads = served
            .iter()
            .any(|place| place.starts_with(&format!("{child}:{start}..")));
        found.push((spot, leads, served));
    }
    drain_handle.abort();
    assert!(found.iter().all(|(_, leads, _)| *leads), "{found:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_svelte_position_leads_to_the_same_places_as_in_the_library() {
    assert_same_targets(SVELTE, "src/App.svelte", SVELTE_SPOTS, &[]).await;
}

const FIRST: &str = "app/First.vue";
const SECOND: &str = "app/deep/Second.vue";
/// Of the nested configuration, which is another program.
const OTHER: &str = "app/deep/Other.vue";
const HELPER: &str =
    "export { default as Body } from '@/Body.vue'\nexport { default as Part } from './Part.vue'\n";
const PART: &str = r#"<script setup lang="ts">
import type { Dep } from 'dep'
import type { Leaf } from '@/leaf'
defineProps<Leaf & Dep>()
</script>
<template><p /></template>
"#;
const DEP: &str = "node_modules/dep/index.d.ts";
const BODY: &str = "<template><p /></template>\n";
const LEAF: &str =
    "import type { Next } from '@/next'\nexport interface Leaf extends Next { leaf?: string }\n";
const NEXT: &str = "export interface Next { next?: string }\n";
const GIVEN: &str = "export interface Given { given?: string }\n";
/// A component that reaches everything by two barrels, both lying where given.
macro_rules! component {
    ($far:literal, $near:literal) => {
        concat!(
            "<script setup lang=\"ts\">\nimport { Body as FarBody, Part as FarPart } from '",
            $far,
            "'\nimport { Body, Part } from '",
            $near,
            r#"'
</script>
<template>
  <FarBody />
  <FarPart leaf="far" next="far" given="far" />
  <Body />
  <Part leaf="near" next="near" given="near" />
</template>
"#
        )
    };
}
const IN_FIRST: (&str, &str, &str) = (FIRST, "vue", component!("../lib/helper", "./deep/helper"));
const IN_SECOND: (&str, &str, &str) = (SECOND, "vue", component!("../../lib/helper", "./helper"));
const IN_OTHER: (&str, &str, &str) = (
    OTHER,
    "vue",
    "<script setup lang=\"ts\">\nimport Body from '@/Body.vue'\n</script>\n<template><Body /></template>\n",
);

/// Two components of `app/tsconfig.json` share two helpers, which no
/// configuration lists. Another one lies beside the second helper and gives `@`
/// a directory of its own.
const fn sharing(
    opened: [(&'static str, &'static str, &'static str); 3],
) -> [(&'static str, &'static str, &'static str); 18] {
    [
        opened[0],
        opened[1],
        opened[2],
        (
            "app/tsconfig.json",
            "json",
            r#"{ "files": ["First.vue", "deep/Second.vue"], "compilerOptions": { "paths": { "@/*": ["./right/*"] } } }"#,
        ),
        (
            "app/deep/tsconfig.json",
            "json",
            r#"{ "files": ["Other.vue"], "compilerOptions": { "paths": { "@/*": ["./wrong/*"] } } }"#,
        ),
        ("lib/helper.ts", "typescript", HELPER),
        ("lib/Part.vue", "vue", PART),
        ("app/deep/helper.ts", "typescript", HELPER),
        ("app/deep/Part.vue", "vue", PART),
        ("app/right/Body.vue", "vue", BODY),
        ("app/right/leaf.ts", "typescript", LEAF),
        ("app/right/next.ts", "typescript", NEXT),
        ("app/right/given.ts", "typescript", GIVEN),
        ("app/deep/wrong/Body.vue", "vue", BODY),
        ("app/deep/wrong/leaf.ts", "typescript", LEAF),
        ("app/deep/wrong/next.ts", "typescript", NEXT),
        ("app/deep/wrong/given.ts", "typescript", GIVEN),
        (
            DEP,
            "typescript",
            "import type { Given } from '@/given'\nexport interface Dep extends Given { dep?: string }\n",
        ),
    ]
}

/// The configuration that lists each component and the directory it gives `@`.
const PROGRAMS: [(&str, &str, &str); 3] = [
    (FIRST, "app/tsconfig.json", "app/right"),
    (SECOND, "app/tsconfig.json", "app/right"),
    (OTHER, "app/deep/tsconfig.json", "app/deep/wrong"),
];

/// Each spot of a component, the import its answer hangs on and the file that
/// names. `@` is the directory of the program.
const SHARING_SPOTS: [(&str, &str, &str, &str); 8] = [
    ("<|FarBody", "lib/helper.ts", "@/Body.vue", "@/Body.vue"),
    ("|leaf=\"far", "lib/Part.vue", "@/leaf", "@/leaf.ts"),
    ("|next=\"far", "@/leaf.ts", "@/next", "@/next.ts"),
    ("|given=\"far", DEP, "@/given", "@/given.ts"),
    ("<|Body", "app/deep/helper.ts", "@/Body.vue", "@/Body.vue"),
    ("|leaf=\"near", "app/deep/Part.vue", "@/leaf", "@/leaf.ts"),
    ("|next=\"near", "@/leaf.ts", "@/next", "@/next.ts"),
    ("|given=\"near", DEP, "@/given", "@/given.ts"),
];
const OTHER_SPOTS: [(&str, &str, &str, &str); 1] = [("<|Body", OTHER, "@/Body.vue", "@/Body.vue")];

/// Every answer is held to the file written above, so two that agree on a wrong
/// one fail as well.
async fn assert_leads_through_the_program(files: Fixture) {
    let opened = &files[..3];
    let inputs = opened.iter();
    let inputs = inputs.map(|(path, _, text)| verter_embed::ComponentInput::new(path, *text));
    let inputs: Vec<_> = inputs.collect();
    let projects = verter_embed::virtual_projects(&inputs, Given(files)).expect("projects");
    assert_eq!(projects.len(), 2);

    let (_temp, service, drain_handle, _provider, workspace_id) =
        make_definition_test_server_with_projects(
            files,
            crate::TypeProviderKind::Tsserver,
            HostConfig::default(),
            true,
            TestProjects::Discovered,
        )
        .await;
    let server = service.inner();
    for (path, ..) in opened {
        let uri = workspace_uri(&workspace_id, path);
        settle_child_contracts(server, &uri, &workspace_id, &[]).await;
    }
    let mut wrong = Vec::new();
    for (path, configuration, directory) in PROGRAMS {
        let source = opened.iter().find(|(name, ..)| *name == path);
        let source = source.expect(path).2;
        let project = projects
            .iter()
            .find(|project| project.configuration.as_deref() == Some(configuration))
            .expect(configuration);
        let spelled = |path: &str| match path.strip_prefix('@') {
            Some(rest) => format!("{directory}{rest}"),
            None => path.to_owned(),
        };
        let spots = if path == OTHER {
            &OTHER_SPOTS[..]
        } else {
            &SHARING_SPOTS[..]
        };
        for (spot, importer, specifier, expected) in spots {
            let (importer, expected) = (spelled(importer), spelled(expected));
            let what = format!("{configuration} {importer} {specifier}, from {path}");
            let document = if importer.ends_with(".vue") {
                format!("{importer}.ts")
            } else {
                importer
            };
            let mut named = project
                .imports
                .iter()
                .filter(|import| import.importer == document && import.specifier == *specifier);
            let target = named.next().and_then(|import| import.target.as_ref());
            let target = target.map(|target| &*target.path);
            if target != Some(&*expected) {
                wrong.push(format!("project: {what}: {target:?}, not {expected}"));
            }
            let (before, after) = spot.split_once('|').expect("a mark");
            let start = source.find(&format!("{before}{after}")).expect(spot);
            let offset = start + before.len();
            let library = library_targets(Given(files), path, source, offset);
            let served = server_targets(server, &workspace_id, files, path, offset).await;
            for (who, places) in [("library", &library), ("server", &served)] {
                let leads: Vec<_> = places
                    .iter()
                    .map(|place| place.rsplit_once(':').expect("a place").0)
                    .collect();
                if leads != [&*expected] {
                    wrong.push(format!("{who}: {what}: {places:?}, not {expected}"));
                }
            }
            if library != served {
                wrong.push(format!("{path} {spot}: {library:?} is not {served:?}"));
            }
        }
    }
    drain_handle.abort();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn shared_files_lead_through_the_configuration_of_their_program() {
    const FILES: Fixture = &sharing([IN_FIRST, IN_SECOND, IN_OTHER]);
    assert_leads_through_the_program(FILES).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn shared_files_lead_through_their_program_when_another_is_opened_first() {
    const FILES: Fixture = &sharing([IN_OTHER, IN_SECOND, IN_FIRST]);
    assert_leads_through_the_program(FILES).await;
}
