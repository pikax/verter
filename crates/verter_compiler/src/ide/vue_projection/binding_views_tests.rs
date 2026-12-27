use verter_parser::types::BindingType;

use super::binding_views::*;
use super::checking_module::setup_binding_kinds;
use super::script_setup::ScriptBlockInput;
use crate::cursor::ScriptLanguage;
use crate::framework_common::vue_bridge::parse_sfc;

fn block(content: &str) -> ScriptBlockInput<'_> {
    ScriptBlockInput {
        content,
        content_start: 0,
        lang: Some(ScriptLanguage::TypeScript),
    }
}

/// The parser's classification of a setup block, read as the composer reads it.
fn kinds_of(content: &str) -> Vec<(String, BindingType)> {
    let source = format!("<script setup lang=\"ts\">\n{content}</script>\n");
    setup_binding_kinds(&source, &parse_sfc(&source, None, None))
}

fn project_setup(content: &str) -> BindingViewsProjection {
    project_binding_views(None, Some(block(content)), None, &kinds_of(content)).expect("projects")
}

fn read_names(projection: &BindingViewsProjection) -> Vec<&str> {
    projection
        .read
        .bindings
        .iter()
        .map(|binding| binding.name.as_str())
        .collect()
}

const COUNT_SETUP: &str = r#"import { ref, computed } from 'vue';
const count = ref(0);
const nested = { c: ref(0) };
const doubled = computed(() => count.value * 2);
const label = computed({
  get: (): number => count.value,
  set: (v: string) => { count.value = Number(v); },
});
"#;

#[test]
fn stp15_read_ref_unwraps_top_level_ref_only() {
    let projection = project_setup(COUNT_SETUP);
    let count = projection.read.lookup("count").expect("count");
    assert_eq!(count.kind, BindingKind::Ref);
    assert!(
        count.unwrapped,
        "template reads the top-level ref unwrapped"
    );
    assert!(
        count.script_wraps_ref,
        "script still sees the Ref (.value) wrapper"
    );
    let nested = projection.read.lookup("nested").expect("nested");
    assert_eq!(nested.kind, BindingKind::Plain);
    assert!(
        !nested.unwrapped,
        "a ref nested in an object literal stays wrapped"
    );
    // Ranges point back at the authored declarator names.
    assert!(COUNT_SETUP[count.range.start as usize..count.range.end as usize] == *"count");
}

#[test]
fn stp15_readonly_write_rejects_getter_computed_and_readonly_prop() {
    let content = r#"import { computed, readonly } from 'vue';
const count = ref(0);
const doubled = computed(() => count.value * 2);
const { title } = defineProps<{ title: string }>();
const state = readonly({ mode: 'x' });
"#;
    let projection = project_setup(content);
    assert_eq!(
        projection.write.write_target("doubled"),
        Err(WriteRejection::GetterOnlyComputed)
    );
    assert_eq!(
        projection.write.write_target("title"),
        Err(WriteRejection::ReadonlyProp)
    );
    assert_eq!(
        projection.write.write_target("state"),
        Err(WriteRejection::ReadonlyProp)
    );
    assert_eq!(
        projection.write.write_target("missing"),
        Err(WriteRejection::UnknownBinding)
    );
    // No universal mutable alias: exactly the mutable population is writable.
    assert!(projection.write.write_target("count").is_ok());
    assert!(
        !projection
            .write
            .writable
            .iter()
            .any(|w| w.name == "doubled"),
        "getter-only computed must not appear in the writable rows"
    );
}

#[test]
fn stp15_setter_domain_uses_declared_setter_type() {
    let projection = project_setup(COUNT_SETUP);
    let label = projection.write.write_target("label").expect("writable");
    match &label.domain {
        WriteDomain::SetterParam(domain) => assert_eq!(
            domain, "string",
            "the write domain is the declared setter domain, not the number read type"
        ),
        other => panic!("writable computed must carry its setter domain, got {other:?}"),
    }
    let read = projection.read.lookup("label").expect("read");
    assert_eq!(read.kind, BindingKind::Computed { setter: true });
    assert!(!read.unwrapped);
}

#[test]
fn stp15_unused_reports_only_authored_references() {
    let projection = project_setup(COUNT_SETUP);
    let declared: Vec<String> = read_names(&projection)
        .into_iter()
        .map(str::to_string)
        .collect();
    // No references anywhere: nothing is used, nothing is hidden by
    // synthetic reads, and every declared binding surfaces as unused.
    let usage = BindingUsageSet::from_authored_references(&declared, &[], &[], &[]);
    assert!(usage.used.is_empty());
    assert_eq!(
        usage.unused(),
        declared.iter().map(String::as_str).collect::<Vec<_>>()
    );
    // Real references account per region; unknown names never join.
    let usage = BindingUsageSet::from_authored_references(
        &declared,
        &["count", "ghost"],
        &["label"],
        &["doubled"],
    );
    assert!(usage.is_used("count"));
    assert!(!usage.is_used("ghost"));
    assert!(!usage.is_used("nested"));
    // Import rows (`ref`, `computed`) are template-visible bindings too:
    // they stay in the declared population with no synthetic references.
    assert_eq!(usage.unused(), vec!["ref", "computed", "nested"]);
    let count = usage
        .used
        .iter()
        .find(|u| u.name == "count")
        .expect("count");
    assert!(count.regions.template && !count.regions.script && !count.regions.style);
}

#[test]
fn stp15_mutation_uses_live_views_without_snapshots() {
    let projection = project_setup(COUNT_SETUP);
    assert_eq!(projection.read.snapshot_kind(), ViewSnapshotKind::Live);
    // An authored script-side mutation is an ordinary script reference:
    // the live view keeps pointing at the source binding.
    let declared: Vec<String> = read_names(&projection)
        .into_iter()
        .map(str::to_string)
        .collect();
    let usage = BindingUsageSet::from_authored_references(&declared, &["count"], &["count"], &[]);
    let count = usage
        .used
        .iter()
        .find(|u| u.name == "count")
        .expect("count");
    assert!(count.regions.template && count.regions.script);
    assert!(usage.unused().contains(&"nested"));
}

#[test]
fn stp15_model_refs_and_reactive_members_stay_writable() {
    let content = r#"import { reactive } from 'vue';
const model = defineModel<string>();
const state = reactive({ items: [1], table: new Map() });
const { a, b } = toRefs(state);
const { x } = reactive({ x: 1 });
"#;
    let projection = project_setup(content);
    assert_eq!(
        projection
            .write
            .write_target("model")
            .expect("model")
            .domain,
        WriteDomain::ModelValue
    );
    assert!(projection.read.lookup("model").expect("model").unwrapped);
    assert_eq!(
        projection
            .write
            .write_target("state")
            .expect("state")
            .domain,
        WriteDomain::ReactiveMember
    );
    // `toRefs` members stay refs: unwrapped in the template, writable.
    for name in ["a", "b"] {
        let read = projection.read.lookup(name).expect(name);
        assert_eq!(read.kind, BindingKind::Ref);
        assert!(read.unwrapped);
        assert!(projection.write.write_target(name).is_ok());
    }
    // Plain destructuring out of `reactive(...)` copies: direct, not a ref.
    let x = projection.read.lookup("x").expect("x");
    assert_eq!(x.kind, BindingKind::Plain);
    assert!(!x.unwrapped);
}

#[test]
fn stp15_shadowed_factory_is_an_ordinary_binding() {
    let content = r#"function ref(value: number) { return value; }
const count = ref(0);
"#;
    let projection = project_setup(content);
    let count = projection.read.lookup("count").expect("count");
    assert_eq!(
        count.kind,
        BindingKind::Plain,
        "a setup-local `ref` shadows the factory: no unwrapping"
    );
    assert!(!count.unwrapped);
}

#[test]
fn stp15_destructured_reactive_props_read_directly() {
    let content = r#"const { title, initial = 0 } = defineProps<{ title: string; initial?: number }>();
"#;
    let projection = project_setup(content);
    for name in ["title", "initial"] {
        let read = projection.read.lookup(name).expect(name);
        assert_eq!(read.kind, BindingKind::Readonly);
        assert!(!read.unwrapped);
        assert_eq!(
            projection.write.write_target(name),
            Err(WriteRejection::ReadonlyProp)
        );
    }
}

#[test]
fn stp15_setup_row_wins_over_options_prop() {
    let normal = block("export default { props: ['count'] };");
    let setup = block("import { ref } from 'vue';\nconst count = ref(0);\n");
    let projection = project_binding_views(Some(normal), Some(setup), None, &[]).expect("projects");
    let count = projection.read.lookup("count").expect("count");
    assert_eq!(
        count.kind,
        BindingKind::Ref,
        "the setup `ref` wins over the Options prop of the same name"
    );
    assert!(count.unwrapped);
    assert_eq!(
        projection
            .write
            .write_target("count")
            .expect("count")
            .domain,
        WriteDomain::RefValue
    );
    assert_eq!(
        projection
            .read
            .bindings
            .iter()
            .filter(|binding| binding.name == "count")
            .count(),
        1,
        "one earliest row is kept, not an Options shadow plus a setup row"
    );
}

#[test]
fn stp15_functions_and_imports_are_not_writable_targets() {
    let content = r#"import { ref } from 'vue';
import { store } from './store';
function increment(step: number) { return step + 1; }
const count = ref(0);
"#;
    let projection = project_setup(content);
    for name in ["increment", "ref", "store"] {
        assert!(
            projection.read.lookup(name).is_some(),
            "{name} stays a template-visible read"
        );
        assert_eq!(
            projection.write.write_target(name),
            Err(WriteRejection::UnknownBinding),
            "{name} is immutable in scope, never a writable assignment target"
        );
    }
    assert!(projection.write.write_target("count").is_ok());
}

#[test]
fn stp15_partially_bound_pattern_keeps_earliest_row() {
    let content = r#"import { ref, toRefs } from 'vue';
const { title } = defineProps<{ title: string }>();
const { title: _again, extra } = toRefs(state);
const count = ref(0);
"#;
    let projection = project_setup(content);
    let title_rows: Vec<_> = projection
        .read
        .bindings
        .iter()
        .filter(|binding| binding.name == "title")
        .collect();
    assert_eq!(title_rows.len(), 1, "no duplicate read row for title");
    assert_eq!(title_rows[0].kind, BindingKind::Readonly);
    assert_eq!(
        projection.write.write_target("title"),
        Err(WriteRejection::ReadonlyProp),
        "the earlier readonly classification is not overridden by the later pattern"
    );
    assert!(projection.read.lookup("extra").is_some());
    assert!(projection.read.lookup("count").is_some());
}

#[test]
fn stp15_renamed_destructured_props_register_locals() {
    let content = r#"const { title: heading, count } = defineProps<{ title: string; count: number }>();
"#;
    let projection = project_setup(content);
    let heading = projection.read.lookup("heading").expect("heading");
    assert_eq!(heading.kind, BindingKind::Readonly);
    assert_eq!(
        content[heading.range.start as usize..heading.range.end as usize],
        *"heading",
        "the range points at the bound local, not the prop key"
    );
    assert_eq!(
        projection.write.write_target("heading"),
        Err(WriteRejection::ReadonlyProp)
    );
    assert!(projection.read.lookup("count").is_some());
}

#[test]
fn stp15_standalone_define_props_binds_template_rows() {
    let content = "defineProps<{ title: string; count: number }>();\n";
    let projection = project_setup(content);
    for name in ["title", "count"] {
        let read = projection.read.lookup(name).expect(name);
        assert_eq!(read.kind, BindingKind::Readonly);
        assert_eq!(
            projection.write.write_target(name),
            Err(WriteRejection::ReadonlyProp)
        );
    }
}

#[test]
fn a_macro_in_parentheses_or_a_type_cast_binds_the_same_rows() {
    for content in [
        "(defineProps<{ title: string }>());\n",
        "defineProps<{ title: string }>()!;\n",
        "const { title } = withDefaults((defineProps<{ title: string }>()), {});\n",
    ] {
        let projection = project_setup(content);
        let read = projection.read.lookup("title").expect(content);
        assert_eq!(read.kind, BindingKind::Readonly, "{content}");
        assert_eq!(
            projection.write.write_target("title"),
            Err(WriteRejection::ReadonlyProp),
            "{content}"
        );
    }
}

#[test]
fn stp15_with_defaults_keeps_inner_type_arguments() {
    let content = r#"const { title, extra } = withDefaults(defineProps<{ title: string }>(), {});
"#;
    let projection = project_setup(content);
    let title = projection.read.lookup("title").expect("title");
    assert_eq!(title.kind, BindingKind::Readonly);
    assert_eq!(
        content[title.range.start as usize..title.range.end as usize],
        *"title"
    );
    assert_eq!(
        projection.write.write_target("title"),
        Err(WriteRejection::ReadonlyProp)
    );
    assert!(
        projection.read.lookup("extra").is_none(),
        "only declared props become rows, not sibling pattern names"
    );
}

/// The `Counter.vue.d.ts` tsc fixture pins the contract shape exercised
/// by the STP15 probes; this test ties that static file to the live
/// compiler projection so fixture drift fails here instead of passing
/// silently against a stale copy.
#[test]
fn stp15_counter_fixture_matches_projection() {
    const FIXTURE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/sfc-projection/STP15/probes/components/Counter.vue.d.ts"
    ));
    for pinned in [
        "countRef",
        "CounterProps",
        "set label",
        "get label",
        "doubled",
        "modelValue",
        "ComponentPublicInstance",
    ] {
        assert!(
            FIXTURE.contains(pinned),
            "fixture still pins the probed shape {pinned:?}"
        );
    }
    let content = r#"import { ref, computed } from 'vue';
const count = ref(0);
const doubled = computed(() => count.value * 2);
const label = computed({
  get: (): number => count.value,
  set: (v: string) => { count.value = Number(v); },
});
const modelValue = defineModel<string>();
const { title } = defineProps<{ title: string }>();
function increment(step?: number) { count.value += step ?? 1; }
"#;
    let projection = project_setup(content);
    let count = projection.read.lookup("count").expect("count");
    assert_eq!(count.kind, BindingKind::Ref);
    assert!(count.unwrapped && count.script_wraps_ref);
    assert_eq!(
        projection.write.write_target("doubled"),
        Err(WriteRejection::GetterOnlyComputed)
    );
    match &projection
        .write
        .write_target("label")
        .expect("label")
        .domain
    {
        WriteDomain::SetterParam(domain) => assert_eq!(domain, "string"),
        other => panic!("setter domain must be the declared type, got {other:?}"),
    }
    assert_eq!(
        projection
            .write
            .write_target("modelValue")
            .expect("model")
            .domain,
        WriteDomain::ModelValue
    );
    assert_eq!(
        projection.write.write_target("title"),
        Err(WriteRejection::ReadonlyProp)
    );
    assert!(projection.read.lookup("increment").is_some());
    assert_eq!(
        projection.write.write_target("increment"),
        Err(WriteRejection::UnknownBinding)
    );
}

#[test]
fn stp15_non_literal_computed_getter_stays_getter_only() {
    let content = r#"import { computed } from 'vue';
declare function getDoubled(): number;
declare function createGetter(): () => number;
const fromRef = computed(getDoubled);
const fromCall = computed(createGetter());
"#;
    let projection = project_setup(content);
    for name in ["fromRef", "fromCall"] {
        let read = projection.read.lookup(name).expect(name);
        assert_eq!(
            read.kind,
            BindingKind::Computed { setter: false },
            "{name} is a getter-only computed, never a plain writable row"
        );
        assert_eq!(
            projection.write.write_target(name),
            Err(WriteRejection::GetterOnlyComputed)
        );
    }
    assert!(
        !projection
            .write
            .writable
            .iter()
            .any(|w| w.name == "fromRef" || w.name == "fromCall"),
        "non-literal computed getters must not appear in the writable rows"
    );
}

#[test]
fn stp15_renamed_prop_with_default_binds_local() {
    let content = "const { title: heading = \"Default\" } = defineProps<{ title?: string }>();\n";
    let projection = project_setup(content);
    let heading = projection.read.lookup("heading").expect("heading");
    assert_eq!(heading.kind, BindingKind::Readonly);
    assert_eq!(
        content[heading.range.start as usize..heading.range.end as usize],
        *"heading",
        "the range points at the bound local, not the prop key"
    );
    assert_eq!(
        projection.write.write_target("heading"),
        Err(WriteRejection::ReadonlyProp)
    );
}

#[test]
fn stp15_options_methods_are_reads_not_write_targets() {
    let normal = block("export default { methods: { increment() {} } };");
    let projection = project_binding_views(Some(normal), None, None, &[]).expect("projects");
    assert!(
        projection.read.lookup("increment").is_some(),
        "an Options method stays a template-visible read"
    );
    assert_eq!(
        projection.write.write_target("increment"),
        Err(WriteRejection::UnknownBinding),
        "an Options method is callable, never a writable assignment target"
    );
}

#[test]
fn stp15_standalone_runtime_object_props_bind_template_rows() {
    let content = "defineProps({ title: String, count: { type: Number, required: true } });\n";
    let projection = project_setup(content);
    for name in ["title", "count"] {
        let read = projection.read.lookup(name).expect(name);
        assert_eq!(read.kind, BindingKind::Readonly);
        assert_eq!(
            content[read.range.start as usize..read.range.end as usize],
            *name,
            "the range points at the declared runtime prop key"
        );
        assert_eq!(
            projection.write.write_target(name),
            Err(WriteRejection::ReadonlyProp)
        );
    }
}

#[test]
fn stp15_const_plain_bindings_refuse_template_writes() {
    let content = r#"import { ref } from 'vue';
const count = ref(0);
const nested = { c: ref(0) };
const frozen = 1;
let loose = 2;
"#;
    let projection = project_setup(content);
    // Immutable lexical plains keep their direct read row ...
    for name in ["nested", "frozen"] {
        let read = projection.read.lookup(name).expect(name);
        assert_eq!(read.kind, BindingKind::Plain);
        assert!(!read.unwrapped);
        // ... but template reassignment of a `const` name must not typecheck.
        assert_eq!(
            projection.write.write_target(name),
            Err(WriteRejection::ConstBinding),
            "{name} is immutable in scope"
        );
    }
    // The mutable twin stays writable: mutability follows the declaration.
    assert!(projection.write.write_target("loose").is_ok());
    // Refs are unaffected by declaration mutability: the wrapper is mutable.
    assert!(projection.write.write_target("count").is_ok());
}

#[test]
fn stp15_whole_torefs_result_reads_directly() {
    let content = r#"import { reactive, toRefs } from 'vue';
const state = reactive({ count: 0 });
const refs = toRefs(state);
const { count } = toRefs(state);
"#;
    let projection = project_setup(content);
    // The whole `toRefs(...)` object is not itself a ref: direct read, and
    // (declared `const`) refused as a write target.
    let refs = projection.read.lookup("refs").expect("refs");
    assert_eq!(
        refs.kind,
        BindingKind::Plain,
        "the whole toRefs result is an object of refs, not an unwrapped ref"
    );
    assert!(!refs.unwrapped);
    assert!(!refs.script_wraps_ref);
    assert_eq!(
        projection.write.write_target("refs"),
        Err(WriteRejection::ConstBinding)
    );
    // Control twin: destructured `toRefs` members stay unwrapped refs.
    let count = projection.read.lookup("count").expect("count");
    assert_eq!(count.kind, BindingKind::Ref);
    assert!(count.unwrapped && count.script_wraps_ref);
    assert!(projection.write.write_target("count").is_ok());
}

#[test]
fn stp15_usage_collects_authored_region_references() {
    let script = r#"import { ref, computed } from 'vue';
const count = ref(0);
const doubled = computed(() => count.value * 2);
const nested = { c: ref(0) };
const theme = ref('red');
function bump() { count.value++; }
"#;
    let template = r#"<button @click="bump(); count++">{{ doubled }}</button>"#;
    let style = r#".accent { color: v-bind(theme); }"#;
    let projection = project_setup(script);
    let declared: Vec<String> = read_names(&projection)
        .into_iter()
        .map(str::to_string)
        .collect();
    // No caller-supplied slices: regions come from authored bytes only.
    let usage = BindingUsageSet::from_region_text(&declared, template, script, style);
    let count = usage
        .used
        .iter()
        .find(|u| u.name == "count")
        .expect("count");
    assert!(
        count.regions.template && count.regions.script,
        "count is referenced in authored template and script"
    );
    let doubled = usage
        .used
        .iter()
        .find(|u| u.name == "doubled")
        .expect("doubled");
    assert!(
        doubled.regions.template && !doubled.regions.script && !doubled.regions.style,
        "doubled is a template-only reference"
    );
    let theme = usage
        .used
        .iter()
        .find(|u| u.name == "theme")
        .expect("theme");
    assert!(
        theme.regions.style && !theme.regions.template,
        "theme is a style v-bind reference"
    );
    // Declarations never count as uses and nothing is seeded: a binding
    // unreferenced in every region stays visible as unused.
    assert!(
        usage.unused().contains(&"nested"),
        "nested has no authored reference in any region"
    );
    assert!(
        !usage.used.iter().any(|u| u.name == "ghost"),
        "unmentioned names never join the population"
    );
}

#[test]
fn stp15_defineprops_rest_spread_binds_a_readonly_row() {
    let content = "const { title, ...rest } = defineProps<{ title: string }>();\n";
    let projection = project_setup(content);
    let rest = projection.read.lookup("rest").expect("rest");
    assert_eq!(
        rest.kind,
        BindingKind::Readonly,
        "a rest-spread local holds readonly prop copies"
    );
    assert_eq!(
        projection.write.write_target("rest"),
        Err(WriteRejection::ReadonlyProp),
        "a rest-spread local is never a writable assignment target"
    );
}

#[test]
fn stp15_type_only_imports_bind_no_read_row() {
    let content = "import type { Foo } from './types';\nimport { type Bar, ref } from 'vue';\nconst count = ref(0);\n";
    let projection = project_setup(content);
    assert!(
        projection.read.lookup("Foo").is_none(),
        "`import type` names are not template-visible reads"
    );
    assert!(
        projection.read.lookup("Bar").is_none(),
        "inline `type` specifiers are not template-visible reads"
    );
    assert!(
        projection.read.lookup("count").is_some(),
        "runtime bindings still bind"
    );
    assert!(
        projection.read.lookup("ref").is_some(),
        "runtime imports still bind"
    );
}

#[test]
fn stp15_non_factory_import_is_an_ordinary_binding() {
    let content = "import { watch } from 'vue';\nconst stop = watch(count);\n";
    let projection = project_setup(content);
    let stop = projection.read.lookup("stop").expect("stop");
    assert_eq!(
        stop.kind,
        BindingKind::Plain,
        "`watch` is outside the cited factory table, so the call is ordinary"
    );
    assert!(
        !stop.unwrapped,
        "a non-factory result never reads unwrapped"
    );
}

#[test]
fn stp15_options_writable_computed_uses_declared_setter_domain() {
    let normal = block(
        "export default { computed: { label: { get(): number { return 1; }, set(v: string) {} } } };\n",
    );
    let projection = project_binding_views(Some(normal), None, None, &[]).expect("projects");
    let label = projection.read.lookup("label").expect("label");
    assert_eq!(
        label.kind,
        BindingKind::Computed { setter: true },
        "an Options computed with `set` is writable"
    );
    match &projection
        .write
        .write_target("label")
        .expect("label")
        .domain
    {
        WriteDomain::SetterParam(domain) => assert_eq!(
            domain, "string",
            "an Options setter records its declared annotation, not the read type"
        ),
        other => panic!("Options setter domain must be the declared type, got {other:?}"),
    }
}

#[test]
fn stp15_destructured_ref_result_is_a_plain_binding() {
    let projection = project_setup("import { ref } from 'vue';\nconst { value } = ref(0);\n");
    let value = projection.read.lookup("value").expect("value");
    assert_eq!(
        value.kind,
        BindingKind::Plain,
        "a destructured `ref(...)` result holds the extracted value, not the ref object"
    );
    assert_eq!(
        projection.write.write_target("value"),
        Err(WriteRejection::ConstBinding),
        "the `const` destructured value refuses template reassignment"
    );
}

#[test]
fn stp15_usage_ignores_static_markup_and_member_properties() {
    let declared = ["foo".to_string(), "user".to_string()];
    let template = r#"<p class="foo">foo {{ user.foo }}</p>"#;
    let usage = BindingUsageSet::from_region_text(&declared, template, "", "");
    let user = usage.used.iter().find(|u| u.name == "user").expect("user");
    assert!(
        user.regions.template,
        "`{{ user.foo }}` counts as a template use of the root `user`"
    );
    assert!(
        !usage.is_used("foo"),
        "static markup text, static attributes and member properties never count as uses"
    );
}

#[test]
fn stp15_usage_ignores_shadowed_script_identifiers() {
    let declared = ["foo".to_string()];
    let script = "import { ref } from 'vue';\nconst foo = ref(0);\nfunction f(foo: number) { return foo + 1; }\n";
    let usage = BindingUsageSet::from_region_text(&declared, "", script, "");
    assert!(
        !usage.is_used("foo"),
        "a reference resolving to a shadowing parameter never marks the top-level binding as used"
    );
}

#[test]
fn stp15_usage_keeps_braces_inside_strings_and_comments() {
    let declared = ["ok".to_string(), "count".to_string()];
    // A `}` inside a string literal must not close the interpolation early:
    // the full expression still names both bindings.
    let template = r#"{{ ok ? '}' : count }}"#;
    let usage = BindingUsageSet::from_region_text(&declared, template, "", "");
    assert!(usage.is_used("ok"), "the condition binding stays used");
    assert!(
        usage.is_used("count"),
        "a binding after a `}}` string literal stays used"
    );
    // Same for template literals, regex literals and comments.
    let template =
        r#"{{ label + `}` + suffix }} {{ text.replace(/}/g, cleaned) }} {{ /* } */ trailing }}"#;
    let declared = [
        "label".to_string(),
        "suffix".to_string(),
        "text".to_string(),
        "cleaned".to_string(),
        "trailing".to_string(),
    ];
    let usage = BindingUsageSet::from_region_text(&declared, template, "", "");
    for name in ["label", "suffix", "text", "cleaned", "trailing"] {
        assert!(
            usage.is_used(name),
            "{name} survives a lexical `}}` that is not a delimiter"
        );
    }
}

#[test]
fn stp15_usage_supports_vue_directive_forms() {
    // Same-name shorthand names the binding with no `=`.
    let declared = ["count".to_string(), "other".to_string()];
    let usage = BindingUsageSet::from_region_text(&declared, r#"<div :count></div>"#, "", "");
    assert!(usage.is_used("count"), "`:count` shorthand counts as a use");
    assert!(!usage.is_used("other"));
    // A dynamic argument is itself a root expression.
    let declared = ["key".to_string(), "value".to_string()];
    let usage =
        BindingUsageSet::from_region_text(&declared, r#"<div :[key]="value"></div>"#, "", "");
    assert!(usage.is_used("key"), "the dynamic argument names a use");
    assert!(usage.is_used("value"), "the bound value names a use");
    // A `v-for` alias is template-local: only the source counts.
    let declared = ["items".to_string(), "todo".to_string()];
    let template = r#"<li v-for="todo in items">{{ items.length }}</li>"#;
    let usage = BindingUsageSet::from_region_text(&declared, template, "", "");
    assert!(usage.is_used("items"), "the `v-for` source counts as a use");
    assert!(
        !usage.is_used("todo"),
        "the `v-for` alias never marks a top-level binding as used"
    );
    // Destructured and indexed aliases stay local too.
    let declared = ["rows".to_string(), "row".to_string(), "index".to_string()];
    let template = r#"<tr v-for="(row, index) in rows">{{ rows.length }}</tr>"#;
    let usage = BindingUsageSet::from_region_text(&declared, template, "", "");
    assert!(usage.is_used("rows"));
    assert!(!usage.is_used("row") && !usage.is_used("index"));
    // A `v-slot` value declares slot-prop aliases, never root uses; a
    // dynamic slot name still counts.
    let declared = ["props".to_string(), "name".to_string()];
    let template = r#"<template #[name]="props"><span>static</span></template>"#;
    let usage = BindingUsageSet::from_region_text(&declared, template, "", "");
    assert!(
        usage.is_used("name"),
        "the dynamic slot name counts as a use"
    );
    assert!(
        !usage.is_used("props"),
        "the slot-prop alias never marks a top-level binding as used"
    );
}

#[test]
fn stp15_usage_reads_multi_key_class_object() {
    // A two-key object literal is an expression, never a statement block:
    // both values count as uses.
    let declared = [
        "isActive".to_string(),
        "isDisabled".to_string(),
        "other".to_string(),
    ];
    let template = r#"<div :class="{ active: isActive, disabled: isDisabled }"></div>"#;
    let usage = BindingUsageSet::from_region_text(&declared, template, "", "");
    assert!(usage.is_used("isActive"));
    assert!(usage.is_used("isDisabled"));
    assert!(!usage.is_used("other"));
    // The same holds for object literals in interpolations.
    let template = r#"<div>{{ { active: isActive, disabled: isDisabled }.active }}</div>"#;
    let usage = BindingUsageSet::from_region_text(&declared, template, "", "");
    assert!(usage.is_used("isActive"));
    assert!(usage.is_used("isDisabled"));
}

#[test]
fn stp15_usage_scopes_v_for_alias_to_subtree() {
    // The alias is locally bound: a child use never marks a top-level
    // binding of the same name as used.
    let declared = ["items".to_string(), "todo".to_string()];
    let template = r#"<li v-for="todo in items">{{ todo.title }}</li>"#;
    let usage = BindingUsageSet::from_region_text(&declared, template, "", "");
    assert!(usage.is_used("items"), "the `v-for` source counts as a use");
    assert!(
        !usage.is_used("todo"),
        "a child use of the `v-for` alias never marks a top-level binding as used"
    );
}

#[test]
fn stp15_usage_scopes_v_slot_alias_to_subtree() {
    let declared = ["props".to_string()];
    let template = r#"<template #default="props">{{ props.x }}</template>"#;
    let usage = BindingUsageSet::from_region_text(&declared, template, "", "");
    assert!(
        !usage.is_used("props"),
        "a child use of the `v-slot` alias never marks a top-level binding as used"
    );
}

#[test]
fn stp15_usage_camelizes_kebab_shorthand() {
    // A valueless `:text-content` binds the camelCase local.
    let declared = ["textContent".to_string(), "other".to_string()];
    let usage =
        BindingUsageSet::from_region_text(&declared, r#"<div :text-content></div>"#, "", "");
    assert!(
        usage.is_used("textContent"),
        "kebab-case shorthand counts as a use of the camelCase binding"
    );
    assert!(!usage.is_used("other"));
}

#[test]
fn stp15_usage_parses_tsx_script_blocks() {
    let declared = ["count".to_string()];
    let script = "import { ref } from 'vue';\nconst count = ref(0);\nconst node = <div />;\nfunction bump() { count.value++; }\n";
    let usage = BindingUsageSet::from_region_text(&declared, "", script, "");
    assert!(
        usage.is_used("count"),
        "valid references in an admitted TSX block count under the TSX fallback"
    );
}

#[test]
fn stp15_usage_resolves_v_for_source_against_parent_scope() {
    // The source sits outside the alias's iteration scope: `item in item`
    // reads the outer binding even though the alias shadows it inside.
    let declared = ["item".to_string()];
    let template = r#"<li v-for="item in item">{{ item }}</li>"#;
    let usage = BindingUsageSet::from_region_text(&declared, template, "", "");
    assert!(
        usage.is_used("item"),
        "the `v-for` source resolves against the enclosing scope, not its own alias"
    );
    // A nested `v-for` source reading an outer alias stays local.
    let declared = ["row".to_string(), "rows".to_string()];
    let template = r#"<tr v-for="row in rows"><td v-for="cell in row">{{ cell }}</td></tr>"#;
    let usage = BindingUsageSet::from_region_text(&declared, template, "", "");
    assert!(usage.is_used("rows"));
    assert!(
        !usage.is_used("row"),
        "an inner source naming an outer alias never marks the top-level binding as used"
    );
}

#[test]
fn stp15_usage_keeps_object_brace_before_interpolation_close() {
    let declared = ["label".to_string()];
    let usage = BindingUsageSet::from_region_text(&declared, "<p>{{ { title: label}}}</p>", "", "");
    assert!(
        usage.is_used("label"),
        "an object literal's closing brace is not half of the interpolation delimiter"
    );
    // A `}}` that closes two nested braces still balances both.
    let declared = ["a".to_string(), "b".to_string()];
    let usage =
        BindingUsageSet::from_region_text(&declared, "{{ { x: { y: a }}.x }} {{ b }}", "", "");
    assert!(usage.is_used("a") && usage.is_used("b"));
}

#[test]
fn stp15_usage_tolerates_unicode_v_for_aliases() {
    let declared = ["items".to_string()];
    let template = r#"<li v-for="café in items">{{ café }}</li>"#;
    let usage = BindingUsageSet::from_region_text(&declared, template, "", "");
    assert!(
        usage.is_used("items"),
        "a non-ASCII alias splits at its separator without panicking"
    );
}

#[test]
fn stp15_usage_reads_quoted_style_vbind_expressions() {
    let declared = ["theme".to_string(), "size".to_string(), "other".to_string()];
    let style = ".a { color: v-bind('theme.color'); width: v-bind(size); }";
    let usage = BindingUsageSet::from_region_text(&declared, "", "", style);
    assert!(
        usage.is_used("theme"),
        "a quoted `v-bind` expression counts its root reference"
    );
    assert!(usage.is_used("size"), "bare `v-bind(name)` still counts");
    assert!(!usage.is_used("other"));
    let style = r#".a { width: v-bind("scale(other)"); }"#;
    let usage = BindingUsageSet::from_region_text(&declared, "", "", style);
    assert!(
        usage.is_used("other"),
        "a `)` inside the quoted expression does not end it"
    );
}

#[test]
fn stp15_destructured_computed_result_is_a_plain_binding() {
    let projection = project_setup(
        "import { computed } from 'vue';\nconst { value } = computed({ get: () => ({ value: 1 }), set(v: { value: number }) {} });\nconst { other } = computed(() => ({ other: 1 }));\n",
    );
    for name in ["value", "other"] {
        let binding = projection.read.lookup(name).expect(name);
        assert_eq!(
            binding.kind,
            BindingKind::Plain,
            "a destructured `computed(...)` result holds the extracted value"
        );
        assert_eq!(
            projection.write.write_target(name),
            Err(WriteRejection::ConstBinding),
            "the `const` destructured value refuses template reassignment"
        );
    }
}

#[test]
fn a_const_holding_a_call_result_is_written_through_the_ref() {
    let projection = project_setup(concat!(
        "import { queryField } from './query';\n",
        "const search = queryField('q', '');\n",
        "const { page } = useRouteState();\n",
        "const alias = search;\n",
        "const limit = 5;\n",
    ));
    for name in ["search", "page", "alias"] {
        assert_eq!(
            projection.write.write_target(name).map(|row| &row.domain),
            Ok(&WriteDomain::RefValue),
            "{name} may hold a ref, so the template writes through it"
        );
        let read = projection.read.lookup(name).expect(name);
        assert_eq!(read.kind, BindingKind::Plain);
        assert!(!read.unwrapped);
    }
    assert_eq!(
        projection.write.write_target("limit"),
        Err(WriteRejection::ConstBinding),
        "a literal constant is never a ref"
    );
}
