//! Which name of the script a directive in a template stands for:
//! `v-focus` for the binding `vFocus`, and the `click` of
//! `@click="open"` for the handler `open`.

use crate::analysis::component_contract::camelized;
use crate::analysis::template::{TemplateAnalysisSnapshot, TemplateDirective, TemplateElement};
use verter_span::Span;

/// The directives Vue provides. `.` is what `.prop` is read as.
const BUILT_IN: &[&str] = &[
    ".", "bind", "cloak", "else", "else-if", "for", "html", "if", "memo", "model", "on", "once",
    "pre", "show", "slot", "text",
];

/// Whether `name`, without its `v-`, is a directive Vue provides.
pub fn is_built_in(name: &str) -> bool {
    BUILT_IN.contains(&name)
}

/// The binding that declares the directive `name` in `<script setup>`:
/// `vMyThing` for `my-thing`.
pub fn binding_name(name: &str) -> String {
    camelized(&format!("v-{name}"))
}

/// The directive's name with its `v-`, up to an argument.
pub fn name_span(directive: &TemplateDirective) -> Span {
    let end = directive
        .arg_span
        .map_or(directive.name_end, |argument| argument.start);
    Span::new(directive.span.start, end)
}

/// The directive of the project whose name is at `offset`.
pub fn custom_directive_at(
    template: &TemplateAnalysisSnapshot,
    offset: u32,
) -> Option<&TemplateDirective> {
    directives(template)
        .map(|(_, directive)| directive)
        .find(|directive| !is_built_in(&directive.name) && holds(name_span(directive), offset))
}

/// The listener whose event is named at `offset`, and the element it is on.
pub fn listener_at(
    template: &TemplateAnalysisSnapshot,
    offset: u32,
) -> Option<(&TemplateElement, &TemplateDirective)> {
    directives(template).find(|(_, directive)| {
        directive.name == "on" && directive.arg_span.is_some_and(|span| holds(span, offset))
    })
}

/// Where the handler of `listener` is named, unless it is more than a name.
pub fn named_handler(source: &str, listener: &TemplateDirective) -> Option<Span> {
    let value = listener.expression_span?;
    let written = source.get(value.start as usize..value.end as usize)?;
    let name = written.trim();
    let is_name = !name.is_empty()
        && !name.starts_with(|first: char| first.is_ascii_digit())
        && name
            .chars()
            .all(|part| part.is_alphanumeric() || matches!(part, '_' | '$'));
    let start = value.start + (written.len() - written.trim_start().len()) as u32;
    is_name.then(|| Span::new(start, start + name.len() as u32))
}

fn directives(
    template: &TemplateAnalysisSnapshot,
) -> impl Iterator<Item = (&TemplateElement, &TemplateDirective)> {
    template.elements.iter().flat_map(|element| {
        let directives = element.directives.iter();
        directives.map(move |directive| (element, directive))
    })
}

fn holds(span: Span, offset: u32) -> bool {
    (span.start..span.end).contains(&offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_directive_is_declared_under_its_name_in_camel_case() {
        for (written, declared) in [
            ("focus", "vFocus"),
            ("my-thing", "vMyThing"),
            ("click-outside", "vClickOutside"),
        ] {
            assert_eq!(binding_name(written), declared);
        }
    }

    #[test]
    fn a_handler_is_named_only_by_a_lone_identifier() {
        for (value, named) in [
            ("open", Some("open")),
            (" open ", Some("open")),
            ("$öffne", Some("$öffne")),
            ("open()", None),
            ("menu.open", None),
            ("1", None),
            (" ", None),
        ] {
            let source = format!("@click=\"{value}\"");
            let listener = TemplateDirective {
                name: "on".to_owned(),
                raw_name: "@click".to_owned(),
                argument: Some("click".to_owned()),
                modifiers: Vec::new(),
                expression: Some(value.to_owned()),
                span: Span::new(0, source.len() as u32),
                name_end: 1,
                arg_span: Some(Span::new(1, 6)),
                expression_span: Some(Span::new(8, 8 + value.len() as u32)),
                modifier_spans: Vec::new(),
            };
            let found = named_handler(&source, &listener);
            let text = found.map(|span| &source[span.start as usize..span.end as usize]);
            assert_eq!(text, named, "{value:?}");
        }
    }
}
