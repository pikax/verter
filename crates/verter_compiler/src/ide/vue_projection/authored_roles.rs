//! What each authored range of a component is for.
//!
//! The checking module's mapping says which authored bytes a generated region
//! stands for. This says what those bytes are: script text, a template
//! expression, a prop binding and so on. It reads the admitted parse only, so
//! a composer that needs no roles pays nothing for them. The roles are the
//! same for every component format; the Svelte reading of them stands with
//! the Svelte projection.

use smallvec::SmallVec;
use verter_parser::ast::types::{AstNodeKind, ElementNode};
use verter_parser::types::{BuiltinDirective, DirectiveKind, NodeProp};

use crate::code_transform::MappingSpan;
use crate::parser::types::{ParsedSfc, RootNodeScript};

/// What an authored range is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuthoredRole {
    /// A script block, its tag's type parameters included.
    Script,
    /// An interpolation.
    TemplateExpression,
    /// An attribute, static or bound, name and value.
    PropBinding,
    /// An event listener, name and handler.
    EventHandler,
    /// A slot outlet's tag and name, or the slot a `v-slot` provides.
    Slot,
    /// A component's tag, or what `is` names.
    ComponentTag,
    /// A native element's tag.
    ElementTag,
    /// Any directive with none of the roles above.
    Directive,
}

/// One authored construct and the names and values written in it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Construct {
    span: MappingSpan,
    role: AuthoredRole,
    tokens: SmallVec<[MappingSpan; 3]>,
}

/// The roles of one component's authored ranges.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuthoredRoles {
    /// In source order, never overlapping.
    constructs: Vec<Construct>,
}

impl AuthoredRoles {
    pub(crate) fn of(source: &str, parsed: &ParsedSfc) -> Self {
        let mut roles = Self::default();
        for script in [parsed.script(), parsed.script_setup()]
            .into_iter()
            .flatten()
        {
            roles.push(script_extent(script), AuthoredRole::Script, []);
        }
        for node in parsed.template_ast().into_iter().flat_map(|ast| &ast.nodes) {
            match &node.kind {
                AstNodeKind::Interpolation(node) => roles.push(
                    (node.start, node.end),
                    AuthoredRole::TemplateExpression,
                    [Some((node.inner_start, node.inner_end))],
                ),
                AstNodeKind::Element(element) => roles.push_element(source, element),
                AstNodeKind::Text(_) | AstNodeKind::Comment(_) => {}
            }
        }
        roles.ordered()
    }

    /// Finish a collection made in any order.
    pub(crate) fn ordered(mut self) -> Self {
        self.constructs
            .sort_by_key(|construct| (construct.span.start, construct.span.end));
        // The Vue parser keeps some directives both apart and in the list.
        self.constructs.dedup();
        self
    }

    /// The role of the authored `span`, or `None` when it lies outside every
    /// construct or reaches over the edge of one.
    #[must_use]
    pub fn role_of(&self, span: MappingSpan) -> Option<AuthoredRole> {
        self.construct(span).map(|construct| construct.role)
    }

    /// The name or value written from `offset` on: the authored extent of
    /// generated text that stands at a point, such as `fooBar` for `foo-bar`.
    /// `None` when none begins exactly there.
    #[must_use]
    pub fn token_at(&self, offset: u32) -> Option<MappingSpan> {
        let point = MappingSpan {
            start: offset,
            end: offset,
        };
        self.construct(point)?
            .tokens
            .iter()
            .find(|token| token.start == offset)
            .copied()
    }

    fn construct(&self, span: MappingSpan) -> Option<&Construct> {
        let after = self
            .constructs
            .partition_point(|construct| construct.span.start <= span.start);
        self.constructs[..after]
            .last()
            .filter(|construct| span.end <= construct.span.end)
    }

    pub(crate) fn push<const N: usize>(
        &mut self,
        (start, end): (u32, u32),
        role: AuthoredRole,
        tokens: [Option<(u32, u32)>; N],
    ) {
        self.constructs.push(Construct {
            span: MappingSpan { start, end },
            role,
            tokens: tokens
                .into_iter()
                .flatten()
                .filter(|(start, end)| start < end)
                .map(|(start, end)| MappingSpan { start, end })
                .collect(),
        });
    }

    fn push_element(&mut self, source: &str, element: &ElementNode) {
        let tag = (element.tag_open.start + 1, element.tag_open.name_end);
        let role = if element.is_component() {
            Some(AuthoredRole::ComponentTag)
        } else if element.is_slot_outlet() {
            Some(AuthoredRole::Slot)
        } else if element.is_template() {
            None
        } else {
            Some(AuthoredRole::ElementTag)
        };
        if let Some(role) = role {
            self.push(tag, role, [Some(tag)]);
        }
        let apart = [
            element
                .v_condition
                .as_ref()
                .map(|condition| &condition.prop),
            element.v_for.as_ref(),
            element.v_slot.as_ref(),
            element.v_once.as_ref(),
            element.v_ref.as_ref(),
        ];
        for prop in element.props.iter().chain(apart.into_iter().flatten()) {
            let argument = prop.arg_start.zip(prop.arg_end);
            let value = prop.value_start.zip(prop.value_end);
            let end = value.map_or(prop.name_end, |(_, end)| end.max(prop.name_end));
            self.push(
                (prop.start, end),
                attribute_role(source, element, prop),
                [
                    Some((prop.start, prop.name_end)),
                    argument.filter(|(start, _)| *start != prop.start),
                    value,
                ],
            );
        }
    }
}

fn attribute_role(source: &str, element: &ElementNode, prop: &NodeProp) -> AuthoredRole {
    let kind = prop.kind(source.as_bytes());
    let name = match kind {
        DirectiveKind::Bind => prop.arg_start.zip(prop.arg_end),
        _ => Some((prop.start, prop.name_end)),
    }
    .and_then(|(start, end)| source.get(start as usize..end as usize));
    match kind {
        DirectiveKind::Static | DirectiveKind::Bind => match name {
            Some("is") if element.is_component() => AuthoredRole::ComponentTag,
            Some("name") if element.is_slot_outlet() => AuthoredRole::Slot,
            _ => AuthoredRole::PropBinding,
        },
        DirectiveKind::On => AuthoredRole::EventHandler,
        DirectiveKind::Builtin(BuiltinDirective::Slot) => AuthoredRole::Slot,
        DirectiveKind::Builtin(_) | DirectiveKind::Custom => AuthoredRole::Directive,
    }
}

fn script_extent(script: &RootNodeScript) -> (u32, u32) {
    let content_end = script
        .content
        .map_or(script.tag_open.end, |content| content.end);
    (script.tag_open.start, content_end.max(script.tag_open.end))
}
