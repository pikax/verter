//! Moving raw template data to another text of the same template.

use verter_semantic::analysis::type_eval_build::map_indexed_value_expression_spans;
use verter_type_expr::IndexedValueExpression;

use super::template_data::*;
use super::template_identifiers::{RawIdentifierReference, RawSlotName, RawTemplateDeclaration};
use crate::common::Span;

impl RawTemplateData {
    /// Replace every range the data records by what `map` gives for it; a
    /// lone offset is an empty range, or the end of the range it closes. The
    /// patterns name every field, so a new one has to be placed here.
    pub(crate) fn map_spans(&mut self, mut map: impl FnMut(Span) -> Span) {
        let map = &mut map;
        let Self {
            components,
            binding_occurrences,
            elements,
            slot_definitions,
            has_expression_errors: _,
            has_dynamic_slot_outlet: _,
            member_reads,
            identifier_references,
            names,
            slot_names,
            template_refs,
            event_handlers,
            v_for_directives,
            v_model_directives,
            if_chains,
            comment_directives,
            snippet_definitions,
            svelte_directives,
            max_nesting_depth: _,
        } = self;
        for usage in components {
            component(usage, map);
        }
        for RawBindingOccurrence {
            name: _,
            span,
            is_in_bindings_map: _,
            usage_kind: _,
        } in binding_occurrences
        {
            *span = map(*span);
        }
        for data in elements {
            element(data, map);
        }
        for RawSlotDef {
            name: _,
            has_bindings: _,
            binding_names: _,
            binding_expressions: _,
            binding_value_spans,
            has_fallback_content: _,
            span,
        } in slot_definitions
        {
            *span = map(*span);
            each(binding_value_spans, map);
        }
        for RawMemberRead {
            root: _,
            member: _,
            root_span,
        } in member_reads
        {
            *root_span = map(*root_span);
        }
        for RawIdentifierReference {
            name: _,
            span,
            access: _,
            shorthand: _,
            declaration,
        } in identifier_references
        {
            *span = map(*span);
            if let Some(RawTemplateDeclaration {
                kind: _,
                span,
                shorthand: _,
            }) = declaration
            {
                *span = map(*span);
            }
        }
        each(names, map);
        for RawSlotName { span, property: _ } in slot_names {
            *span = map(*span);
        }
        for RawTemplateRef {
            name: _,
            is_dynamic: _,
            target_tag: _,
            span,
        } in template_refs
        {
            *span = map(*span);
        }
        for RawEventHandler {
            event_name: _,
            handler_expression: _,
            is_inline: _,
            target_tag: _,
            span,
        } in event_handlers
        {
            *span = map(*span);
        }
        for RawVForData {
            variable: _,
            index: _,
            iterable: _,
            has_key: _,
            key_expression: _,
            key_uses_index: _,
            span,
        } in v_for_directives
        {
            *span = map(*span);
        }
        for RawVModelData {
            binding_name: _,
            modifiers: _,
            target_is_component: _,
            target_tag: _,
            span,
        } in v_model_directives
        {
            *span = map(*span);
        }
        for RawIfChain { conditions } in if_chains {
            for (_, start, end) in conditions {
                let span = map(Span::new(*start, *end));
                (*start, *end) = (span.start, span.end);
            }
        }
        for RawCommentDirective {
            kind: _,
            rule_or_message: _,
            span,
            affects_next_line: _,
        } in comment_directives
        {
            *span = map(*span);
        }
        for RawSnippetDef {
            name: _,
            name_span,
            params_text: _,
        } in snippet_definitions
        {
            *name_span = map(*name_span);
        }
        for RawSvelteDirective {
            keyword: _,
            local: _,
            span,
            keyword_end,
            local_span,
            value_span,
        } in svelte_directives
        {
            *keyword_end = map(Span::new(span.start, *keyword_end)).end;
            each([span, local_span].into_iter().chain(value_span), map);
        }
    }
}

fn each<'a>(spans: impl IntoIterator<Item = &'a mut Span>, map: &mut impl FnMut(Span) -> Span) {
    for span in spans {
        *span = map(*span);
    }
}

fn indexed(expression: &mut Option<IndexedValueExpression>, map: &mut impl FnMut(Span) -> Span) {
    if let Some(expression) = expression {
        map_indexed_value_expression_spans(expression, map);
    }
}

fn component(usage: &mut RawComponentUsage, map: &mut impl FnMut(Span) -> Span) {
    let RawComponentUsage {
        tag_name: _,
        is_dynamic: _,
        props,
        has_spread: _,
        slots_used: _,
        static_classes: _,
        has_dynamic_class: _,
        dynamic_class_expr: _,
        bindings,
        events,
        span,
    } = usage;
    *span = map(*span);
    for RawPropData {
        name: _,
        is_bound: _,
        expression: _,
        indexed_expression,
        referenced_bindings: _,
        all_bindings_static: _,
        from_spread: _,
        span,
        name_span,
        is_same_name_shorthand: _,
    } in props
    {
        each([span, name_span], map);
        indexed(indexed_expression, map);
    }
    for RawComponentBindingUsage {
        name: _,
        modifiers: _,
        span,
    } in bindings
    {
        *span = map(*span);
    }
    for RawComponentEventUsage {
        name: _,
        handler_expression: _,
        is_inline: _,
        modifiers: _,
        span,
    } in events
    {
        *span = map(*span);
    }
}

fn element(data: &mut RawElementData, map: &mut impl FnMut(Span) -> Span) {
    let RawElementData {
        tag: _,
        is_component: _,
        is_self_closing: _,
        has_v_if: _,
        has_v_else: _,
        has_v_else_if: _,
        v_if_condition: _,
        has_v_show: _,
        has_v_html: _,
        has_v_text: _,
        has_text_content: _,
        has_bare_text: _,
        has_element_children: _,
        nesting_depth: _,
        parent_tag: _,
        parent_index: _,
        span,
        tag_span_end,
        content_end,
        attributes,
        directives,
        v_for_idx: _,
        v_model_idx: _,
        text_children,
    } = data;
    *tag_span_end = map(Span::new(span.start, *tag_span_end)).end;
    *content_end = map(Span::new(*content_end, *content_end)).start;
    *span = map(*span);
    for RawAttributeData {
        name: _,
        value: _,
        is_dynamic: _,
        span,
        name_end,
        value_span,
    } in attributes
    {
        *name_end = map(Span::new(span.start, *name_end)).end;
        each([span].into_iter().chain(value_span), map);
    }
    for RawDirectiveData {
        name: _,
        raw_name: _,
        argument: _,
        modifiers: _,
        expression: _,
        indexed_expression,
        span,
        name_end,
        arg_span,
        expression_span,
        modifier_spans,
    } in directives
    {
        *name_end = map(Span::new(span.start, *name_end)).end;
        each(
            [span]
                .into_iter()
                .chain(arg_span)
                .chain(expression_span)
                .chain(modifier_spans),
            map,
        );
        indexed(indexed_expression, map);
    }
    for segment in text_children {
        match segment {
            RawTextSegment::Text { span, is_entity: _ } => *span = map(*span),
            RawTextSegment::Interpolation {
                span,
                expression_span,
            } => each([span, expression_span], map),
        }
    }
}
