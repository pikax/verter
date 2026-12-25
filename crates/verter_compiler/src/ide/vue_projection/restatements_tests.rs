//! Unit tests for the restatements module.

use super::checking_module_tests::composed;
use crate::code_transform::MappingSpan;

/// What the author wrote for each place `generated` stands at in the module
/// of `source` that repeats something, each once.
fn authored(source: &str, generated: &str) -> Vec<(usize, String)> {
    let module = composed(source);
    let text = module.checking_text();
    let mut found = Vec::new();
    for (at, _) in text.match_indices(generated) {
        let asked = MappingSpan {
            start: at as u32,
            end: (at + generated.len()) as u32,
        };
        let Some(span) = module.restatements.authored(text, source, asked) else {
            continue;
        };
        let (start, end) = (span.start as usize, span.end as usize);
        let written = (start, source[start..end].to_owned());
        if !found.contains(&written) {
            found.push(written);
        }
    }
    found
}

fn component(lang: &str, setup: &str) -> String {
    format!("<template>😀</template>\n<script setup{lang}>\n{setup}\n</script>\n")
}

#[test]
fn a_repeated_macro_argument_leads_to_where_it_is_written() {
    let ts = " lang=\"ts\"";
    let cases = [
        // (language, script, in the module, as written)
        (
            ts,
            "defineProps<{ a: 1; label: string }>()",
            "label: string",
            "label: string",
        ),
        (
            ts,
            "withDefaults(defineProps<{ label?: string }>(), { label: 'x' })",
            "label?: string",
            "label?: string",
        ),
        (
            ts,
            "defineProps({ label: String })",
            "label: String",
            "label: String",
        ),
        (
            "",
            "defineProps({ label: String })",
            "label: String",
            "label: String",
        ),
        (
            ts,
            "defineProps(['label', \"other\"])",
            "\"other\"",
            "\"other\"",
        ),
        // Spelled another way, the whole name is what was written.
        (ts, "defineProps(['label'])", "\"label\"", "'label'"),
        (
            ts,
            "defineEmits<{ picked: [n: number] }>()",
            "picked",
            "picked",
        ),
        (ts, "defineEmits({ picked: null })", "picked", "picked"),
        (
            ts,
            "defineSlots<{ head(p: { n: 1 }): any }>()",
            "head",
            "head",
        ),
        // A model's name is given to the call.
        (
            ts,
            "defineModel<number>()",
            "\"modelValue\"",
            "defineModel<number>()",
        ),
        (ts, "defineModel<{ deep: 1 }>('open')", "deep", "deep"),
        // A value Vue hoists out of setup.
        (
            ts,
            "const on = true\ndefineModel({ required: on as boolean })",
            "on as boolean",
            "on as boolean",
        ),
    ];
    for (lang, setup, generated, written) in cases {
        let source = component(lang, setup);
        let at = source
            .find(written)
            .expect("the case names what is written");
        assert_eq!(
            authored(&source, generated),
            [(at, written.to_owned())],
            "{setup}"
        );
    }
}

/// Two macros may be given the same text: each repetition leads to its own.
#[test]
fn equal_arguments_of_two_macros_are_told_apart() {
    let cases = [
        "defineProps<{ same: [] }>()\ndefineEmits<{ same: [] }>()",
        "const a = defineModel<{ same: [] }>('a')\nconst b = defineModel<{ same: [] }>('b')",
    ];
    for setup in cases {
        let source = component(" lang=\"ts\"", setup);
        let first = source.find("same").expect("the first argument");
        let second = source.rfind("same").expect("the second argument");
        let mut found = authored(&source, "same");
        found.sort();
        assert_eq!(
            found,
            [(first, "same".into()), (second, "same".into())],
            "{setup}"
        );
    }
}

/// The author's own code may read exactly as a repetition does.
#[test]
fn authored_code_that_reads_like_a_repetition_repeats_nothing() {
    let source = concat!(
        "<script lang=\"ts\">\nexport const other = ({ same: 1 })\n</script>\n",
        "<script setup lang=\"ts\">\ndefineProps<{ same: 1 }>()\n</script>\n",
    );
    let module = composed(source);
    let text = module.checking_text();
    let lead = "other = ({ ";
    let at = text.find(lead).expect("the normal script is kept") + lead.len();
    let asked = MappingSpan {
        start: at as u32,
        end: (at + "same".len()) as u32,
    };
    assert_eq!(module.restatements.authored(text, source, asked), None);
}

#[test]
fn what_nobody_wrote_leads_nowhere() {
    let source = component(" lang=\"ts\"", "defineProps<{ label: string }>()");
    assert_eq!(authored(&source, "__VerterPublicComponent"), []);
    assert_eq!(authored(&source, "__VerterPublicProps"), []);
    assert_eq!(authored(&component("", "const a = 1"), "a = 1"), []);
}
