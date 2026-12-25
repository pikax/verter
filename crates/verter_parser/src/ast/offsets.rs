//! Moving a template AST to another text of the same template.

use crate::ast::types::{
    AstNode, AstNodeKind, CommentNode, ElementContent, ElementNode, ElementNodeCondition,
    InterpolationNode, TemplateAst, TextNode,
};
use crate::common::Span;
use crate::parser::types::{RootNodeTemplate, RootNodeTemplateContent};
use crate::types::{NodeProp, NodeTag};

impl TemplateAst {
    /// Replace every source offset the AST records by what `map` gives for
    /// it. The patterns name every field, so a new one has to be placed here.
    pub fn map_offsets(&mut self, mut map: impl FnMut(u32) -> u32) {
        let map = &mut map;
        let Self { nodes, root } = self;
        let RootNodeTemplate {
            tag_open,
            tag_close,
            lang,
            attributes,
            content,
        } = root;
        tag(tag_open, map);
        tag_close.iter_mut().for_each(|close| tag(close, map));
        lang.iter_mut().for_each(|lang| span(lang, map));
        attributes
            .iter_mut()
            .for_each(|attribute| prop(attribute, map));
        if let Some(RootNodeTemplateContent {
            start,
            end,
            children: _,
            v_if_chains: _,
        }) = content
        {
            each([start, end], map);
        }
        for AstNode {
            kind,
            parent: _,
            index_in_parent: _,
        } in nodes
        {
            match kind {
                AstNodeKind::Element(node) => element(node, map),
                AstNodeKind::Text(TextNode {
                    start,
                    end,
                    is_entity: _,
                    is_whitespace_only: _,
                }) => each([start, end], map),
                AstNodeKind::Comment(CommentNode {
                    start,
                    end,
                    content_start,
                    content_end,
                }) => each([start, end, content_start, content_end], map),
                AstNodeKind::Interpolation(InterpolationNode {
                    start,
                    end,
                    inner_start,
                    inner_end,
                }) => each([start, end, inner_start, inner_end], map),
            }
        }
    }
}

fn each<const N: usize>(offsets: [&mut u32; N], map: &mut impl FnMut(u32) -> u32) {
    for offset in offsets {
        *offset = map(*offset);
    }
}

fn span(Span { start, end }: &mut Span, map: &mut impl FnMut(u32) -> u32) {
    each([start, end], map);
}

fn tag(
    NodeTag {
        start,
        end,
        name_end,
    }: &mut NodeTag,
    map: &mut impl FnMut(u32) -> u32,
) {
    each([start, end, name_end], map);
}

fn prop(node: &mut NodeProp, map: &mut impl FnMut(u32) -> u32) {
    let NodeProp {
        start,
        name_end,
        is_directive: _,
        arg_start,
        arg_end,
        value_start,
        value_end,
        modifiers,
        is_dynamic: _,
    } = node;
    each([start, name_end], map);
    for offset in [arg_start, arg_end, value_start, value_end]
        .into_iter()
        .flatten()
    {
        *offset = map(*offset);
    }
    modifiers
        .iter_mut()
        .for_each(|modifier| span(modifier, map));
}

fn element(node: &mut ElementNode, map: &mut impl FnMut(u32) -> u32) {
    let ElementNode {
        tag_open,
        tag_close,
        tag_type: _,
        is_self_closing: _,
        props,
        content,
        v_condition,
        v_for,
        v_slot,
        v_once,
        v_ref,
        prop_flag: _,
        children_flag: _,
        children_mode: _,
        is_fully_static: _,
    } = node;
    tag(tag_open, map);
    tag_close.iter_mut().for_each(|close| tag(close, map));
    props.iter_mut().for_each(|attribute| prop(attribute, map));
    if let Some(ElementContent {
        start,
        end,
        children: _,
        v_if_chains: _,
    }) = content
    {
        each([start, end], map);
    }
    if let Some(ElementNodeCondition {
        kind: _,
        prop: condition,
    }) = v_condition
    {
        prop(condition, map);
    }
    for directive in [v_for, v_slot, v_once, v_ref].into_iter().flatten() {
        prop(directive, map);
    }
}
