//! What a component's markup refers to and which components it uses, for
//! tools that read one component.
//!
//! The shared template facts stay as lean as the editor path needs them: they
//! carry component usages and directives without the expressions inside. This
//! inventory is built on request from the retained parse. It reads every
//! expression of the markup and says, for each name, whether the markup
//! itself declares it.
//!
//! Scoping follows Svelte: a run of siblings sees the names its `{@const}`,
//! `{const}` and `{let}` tags and its snippets declare, wherever they stand
//! in the run; an `{#each}` alias reaches the key and the body; a `let:`
//! directive reaches the children only.

use std::rc::Rc;

use crate::common::Span;
use crate::compile::template_identifiers::{
    DeclaredName, ExpressionRole, IdentifierInventory, TemplateScope,
};
use crate::compile::{
    RawIdentifierAccess, RawIdentifierReference, RawTemplateDeclaration, RawTemplateDeclarationKind,
};

use super::parser::{
    ParsedSvelte, SvelteAttribute, SvelteAttributeKind, SvelteAttributeValue, SvelteAwaitInline,
    SvelteBlock, SvelteBlockClause, SvelteBlockKind, SvelteClauseKind, SvelteDirective,
    SvelteDirectiveKind, SvelteElement, SvelteElementKind, SvelteMixedAttributePart, SvelteNode,
    SvelteSpecialKind, SvelteTag, SvelteTagKind,
};

/// The name of content handed to a component outside every snippet and named
/// slot.
pub const SVELTE_DEFAULT_CONTENT: &str = "default";

/// What one component's markup holds. Every list is in source order and every
/// span is file-absolute.
#[derive(Debug, Clone, Default)]
pub struct SvelteTemplateInventory {
    /// The identifiers the markup's expressions refer to.
    pub references: Vec<RawIdentifierReference>,
    /// Every place that holds one whole name standing for one thing, of the
    /// markup and of its expressions.
    pub names: Vec<Span>,
    /// The components the markup uses.
    pub usages: Vec<SvelteComponentUsage>,
    /// The `<slot>` elements of a legacy component.
    pub outlets: Vec<SvelteSlotOutlet>,
    /// The constructs the parser does not know.
    pub unsupported: Vec<SvelteUnsupportedMarkup>,
    /// The expressions and patterns that do not parse.
    pub unread: Vec<Span>,
    /// The markup nests too deep, so whatever follows that point is missing
    /// from every list, scripts included.
    pub cut_short: bool,
    /// The markup is cut short, an expression could not be read or a construct
    /// is unknown, so names may be missing or resolved in the wrong scope.
    pub incomplete: bool,
}

/// A construct the parser does not know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SvelteUnsupportedMarkup {
    pub kind: SvelteUnsupportedKind,
    /// The opening tag of an element or a block, the whole of anything else.
    pub span: Span,
}

/// Why the inventory leaves something out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvelteMarkupProblem {
    pub code: &'static str,
    pub message: String,
    pub span: Span,
}

/// The code of a construct Verter does not know.
pub const SVELTE_UNSUPPORTED_CONSTRUCT: &str = "svelte-unsupported-construct";

/// The code of an expression that does not parse.
pub const SVELTE_UNREADABLE_EXPRESSION: &str = "svelte-unreadable-expression";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SvelteUnsupportedKind {
    /// `<svelte:unknown>`.
    Element,
    /// `{#unknown}`.
    Block,
    /// `{@unknown}`.
    Tag,
    /// `unknown:name`.
    Directive,
}

/// A component used in the markup.
#[derive(Debug, Clone)]
pub struct SvelteComponentUsage {
    /// The tag name as written.
    pub name: String,
    pub name_span: Span,
    /// The tag name in the closing tag.
    pub closing_name_span: Option<Span>,
    /// The whole element.
    pub span: Span,
    pub kind: SvelteUsageKind,
    /// The markup's own declaration of the tag's first segment, as in
    /// `{#each tabs as Tab}<Tab />{/each}`.
    pub declaration: Option<RawTemplateDeclaration>,
    pub props: Vec<SvelteUsedProp>,
    pub events: Vec<SvelteUsedEvent>,
    pub contents: Vec<SvelteFilledContent>,
    pub directives: Vec<SvelteUsedDirective>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SvelteUsageKind {
    /// `<Button />`.
    Component,
    /// `<svelte:component this={…} />`.
    Dynamic,
    /// `<svelte:self />`.
    SelfReference,
}

#[derive(Debug, Clone)]
pub struct SvelteUsedProp {
    pub name: String,
    pub name_span: Span,
    pub span: Span,
    /// The value without its quotes or braces. `None` for a prop given by
    /// name alone.
    pub value_span: Option<Span>,
    /// Whether the value is an expression.
    pub bound: bool,
}

/// An `on:` directive.
#[derive(Debug, Clone)]
pub struct SvelteUsedEvent {
    pub name: String,
    pub name_span: Span,
    pub span: Span,
    /// `None` for an event passed on (`on:click`).
    pub handler_span: Option<Span>,
    pub modifiers: Vec<String>,
}

/// Content handed to a component.
#[derive(Debug, Clone)]
pub struct SvelteFilledContent {
    /// The snippet's or slot's name, [`SVELTE_DEFAULT_CONTENT`] for the rest.
    pub name: String,
    /// The name, where one is written.
    pub name_span: Option<Span>,
    /// Whether the name is that of a local too, as a snippet's is.
    pub shorthand: bool,
    pub span: Span,
    pub content_span: Span,
}

#[derive(Debug, Clone)]
pub struct SvelteUsedDirective {
    /// The prefix before the colon; `spread` and `attach` for `{...rest}` and
    /// `{@attach …}`.
    pub name: String,
    pub argument: Option<String>,
    pub modifiers: Vec<String>,
    pub span: Span,
    pub value_span: Option<Span>,
}

/// A `<slot>` element.
#[derive(Debug, Clone)]
pub struct SvelteSlotOutlet {
    pub name: String,
    /// The opening tag.
    pub span: Span,
    /// The names of the values handed to the content.
    pub props: Vec<(String, Span)>,
}

impl SvelteTemplateInventory {
    /// Read the markup of `parsed`, whose spans point into `source`.
    #[must_use]
    pub fn read(parsed: &ParsedSvelte, source: &str) -> Self {
        let mut reader = Reader {
            source,
            identifiers: IdentifierInventory::new(source),
            found: Self::default(),
        };
        reader.run(&parsed.template, None);
        let Reader {
            identifiers,
            mut found,
            ..
        } = reader;
        let identifiers = identifiers.finish();
        found.references = identifiers.references;
        found.names = identifiers.names;
        found.unread = identifiers.unread;
        found.cut_short = parsed.nested_too_deep.is_some();
        found.incomplete =
            found.cut_short || identifiers.incomplete || !found.unsupported.is_empty();
        found.usages.sort_by_key(|usage| usage.span.start);
        found
    }

    /// What to tell the author about the parts left out, in source order.
    /// `source` is the text the inventory was read from.
    #[must_use]
    pub fn problems(&self, source: &str) -> Vec<SvelteMarkupProblem> {
        let unsupported = self.unsupported.iter().map(|markup| {
            let text = markup.span.slice(source);
            let head = text
                .split(|end: char| end.is_whitespace() || matches!(end, '>' | '}' | '='))
                .next()
                .unwrap_or(text);
            SvelteMarkupProblem {
                code: SVELTE_UNSUPPORTED_CONSTRUCT,
                message: format!("unsupported Svelte construct `{head}`"),
                span: markup.span,
            }
        });
        let unread = self.unread.iter().map(|span| SvelteMarkupProblem {
            code: SVELTE_UNREADABLE_EXPRESSION,
            message: "this expression does not parse".to_owned(),
            span: *span,
        });
        let mut problems: Vec<_> = unsupported.chain(unread).collect();
        problems.sort_by_key(|problem| (problem.span.start, problem.span.end));
        problems
    }
}

type Scope = Option<Rc<TemplateScope>>;

struct Reader<'s> {
    source: &'s str,
    identifiers: IdentifierInventory<'s>,
    found: SvelteTemplateInventory,
}

impl Reader<'_> {
    /// Read one run of siblings.
    fn run(&mut self, nodes: &[SvelteNode], scope: Scope) {
        self.run_in(nodes, scope, false);
    }

    /// The same, where a snippet is a prop of the component around it too if
    /// `passed`.
    fn run_in(&mut self, nodes: &[SvelteNode], scope: Scope, passed: bool) {
        let mut names = Vec::new();
        for node in nodes {
            match node {
                SvelteNode::Tag(tag) if declares(tag) => {
                    names.extend(self.identifiers.names_of_declarators(tag.inner));
                }
                SvelteNode::Block(SvelteBlock {
                    kind:
                        SvelteBlockKind::Snippet {
                            name, name_text, ..
                        },
                    ..
                }) => {
                    self.identifiers.written_name(*name, passed);
                    names.push(DeclaredName {
                        name: name_text.clone(),
                        span: *name,
                        shorthand: passed,
                    });
                }
                _ => {}
            }
        }
        let scope = TemplateScope::declaring(scope, RawTemplateDeclarationKind::Markup, names);
        for node in nodes {
            match node {
                SvelteNode::Text(_) | SvelteNode::Comment(_) => {}
                SvelteNode::Interpolation(span) => self.expression(*span, &scope),
                SvelteNode::Element(element) => self.element(element, &scope),
                SvelteNode::Block(block) => self.block(block, &scope),
                SvelteNode::Tag(tag) => self.tag(tag, &scope),
            }
        }
    }

    fn expression(&mut self, span: Span, scope: &Scope) {
        self.identifiers
            .expression_at(span, scope.as_deref(), ExpressionRole::Read);
    }

    fn unsupported(&mut self, kind: SvelteUnsupportedKind, span: Span) {
        self.found
            .unsupported
            .push(SvelteUnsupportedMarkup { kind, span });
    }

    fn tag(&mut self, tag: &SvelteTag, scope: &Scope) {
        if declares(tag) {
            self.identifiers
                .references_of_declarators(tag.inner, scope.as_deref());
            return;
        }
        if tag.kind == SvelteTagKind::Unknown {
            self.unsupported(SvelteUnsupportedKind::Tag, tag.span);
            return;
        }
        self.expression(tag.inner, scope);
    }

    /// The scope below `scope` in which the patterns at `spans` are declared,
    /// after reading what they refer to.
    fn declaring(
        &mut self,
        spans: impl IntoIterator<Item = Span>,
        kind: RawTemplateDeclarationKind,
        scope: &Scope,
    ) -> Scope {
        self.declaring_from(spans, &[], kind, scope)
    }

    /// The same where the patterns at `shorthands` also name what their value
    /// is taken from.
    fn declaring_from(
        &mut self,
        spans: impl IntoIterator<Item = Span>,
        shorthands: &[Span],
        kind: RawTemplateDeclarationKind,
        scope: &Scope,
    ) -> Scope {
        let spans: Vec<Span> = spans.into_iter().collect();
        let mut names: Vec<DeclaredName> = spans
            .iter()
            .flat_map(|span| self.identifiers.names_of_patterns(*span))
            .collect();
        for name in &mut names {
            name.shorthand |= shorthands.contains(&name.span);
        }
        let inner = TemplateScope::declaring(scope.clone(), kind, names);
        for span in spans {
            self.identifiers
                .references_of_patterns(span, inner.as_deref());
        }
        inner
    }

    fn block(&mut self, block: &SvelteBlock, scope: &Scope) {
        if let Some(head) = block.head_expr {
            self.expression(head, scope);
        }
        let body = match &block.kind {
            SvelteBlockKind::If | SvelteBlockKind::Key => scope.clone(),
            SvelteBlockKind::Each { item, index, key } => {
                let body = self.declaring(
                    [*item, *index].into_iter().flatten(),
                    RawTemplateDeclarationKind::ForAlias,
                    scope,
                );
                if let Some(key) = key {
                    self.expression(*key, &body);
                }
                body
            }
            SvelteBlockKind::Await { inline_branch, .. } => {
                let binding = match inline_branch {
                    SvelteAwaitInline::None => None,
                    SvelteAwaitInline::Then { binding, .. }
                    | SvelteAwaitInline::Catch { binding, .. } => *binding,
                };
                self.declaring(binding, RawTemplateDeclarationKind::Markup, scope)
            }
            SvelteBlockKind::Snippet { params, .. } => {
                self.declaring(*params, RawTemplateDeclarationKind::SlotParameter, scope)
            }
            SvelteBlockKind::Unknown { .. } => {
                self.unsupported(SvelteUnsupportedKind::Block, block.head_span);
                scope.clone()
            }
        };
        self.run(&block.children, body);
        for clause in &block.clauses {
            self.clause(clause, scope);
        }
    }

    fn clause(&mut self, clause: &SvelteBlockClause, scope: &Scope) {
        let body = match clause.kind {
            SvelteClauseKind::ElseIf | SvelteClauseKind::Else => {
                if let Some(condition) = clause.expr {
                    self.expression(condition, scope);
                }
                scope.clone()
            }
            SvelteClauseKind::Then | SvelteClauseKind::Catch => {
                self.declaring(clause.expr, RawTemplateDeclarationKind::Markup, scope)
            }
        };
        self.run(&clause.children, body);
    }

    fn element(&mut self, element: &SvelteElement, scope: &Scope) {
        if element.kind == SvelteElementKind::Special(SvelteSpecialKind::Unknown) {
            self.unsupported(SvelteUnsupportedKind::Element, element.open_span);
        }
        self.names_of_tags(element);
        let mut lets = Vec::new();
        let mut own_lets = Vec::new();
        for attribute in &element.attributes {
            match &attribute.kind {
                SvelteAttributeKind::Plain {
                    name_span, value, ..
                } => match value {
                    // `{title}` is its own name.
                    Some(SvelteAttributeValue::Expression(span))
                        if !name_span.is_empty()
                            && span.start <= name_span.start
                            && name_span.end <= span.end =>
                    {
                        let role = ExpressionRole::NamesItsTarget;
                        self.identifiers
                            .expression_at(*span, scope.as_deref(), role);
                    }
                    value => self.value(attribute, value.as_ref(), scope),
                },
                SvelteAttributeKind::Spread(span) => {
                    self.expression(spread_value(*span, self.source), scope);
                }
                SvelteAttributeKind::Attach { expr_span } => {
                    self.expression(*expr_span, scope);
                }
                SvelteAttributeKind::Directive(directive) => {
                    if directive.kind == SvelteDirectiveKind::Let {
                        match directive.value {
                            Some(SvelteAttributeValue::Expression(span)) => lets.push(span),
                            // `let:item` names the prop and the local.
                            _ => {
                                let local = directive.local_span(attribute);
                                own_lets.push(local);
                                self.identifiers.written_name(local, true);
                                lets.push(local);
                            }
                        }
                    } else {
                        self.directive(attribute, directive, scope);
                    }
                }
            }
        }
        let usage = self.usage(element, scope);
        let is_component = usage.is_some();
        self.found.usages.extend(usage);
        if element.kind == SvelteElementKind::Intrinsic && element.name == "slot" {
            self.outlet(element);
        }
        let kind = RawTemplateDeclarationKind::SlotParameter;
        let children = self.declaring_from(lets, &own_lets, kind, scope);
        self.run_in(&element.children, children, is_component);
    }

    /// Note the names an element's own tags spell. What stands for two things
    /// is noted where its expression is read.
    fn names_of_tags(&mut self, element: &SvelteElement) {
        // `svelte:head` is no name of anybody's own.
        if !matches!(element.kind, SvelteElementKind::Special(_)) {
            let name = element.name_span;
            self.identifiers.written_path(name);
            if let Some(close) = element.close_span {
                // After `</`.
                let start = close.start + 2;
                let end = start + (name.end - name.start);
                self.identifiers.written_path(Span::new(start, end));
            }
        }
        for attribute in &element.attributes {
            let value = match &attribute.kind {
                SvelteAttributeKind::Plain {
                    name_span, value, ..
                } => {
                    self.identifiers.written_name(*name_span, false);
                    value.as_ref()
                }
                SvelteAttributeKind::Directive(directive) => {
                    let local = directive.local_span(attribute);
                    self.identifiers.written_path(local);
                    for modifier in &directive.modifier_spans {
                        self.identifiers.written_name(*modifier, false);
                    }
                    directive.value.as_ref()
                }
                SvelteAttributeKind::Spread(_) | SvelteAttributeKind::Attach { .. } => None,
            };
            if let Some(SvelteAttributeValue::Text(span)) = value {
                self.identifiers.written_name(*span, false);
            }
        }
    }

    fn value(
        &mut self,
        attribute: &SvelteAttribute,
        value: Option<&SvelteAttributeValue>,
        scope: &Scope,
    ) {
        match value {
            Some(SvelteAttributeValue::Expression(span)) => self.expression(*span, scope),
            Some(SvelteAttributeValue::Mixed(_)) => {
                for part in &attribute.mixed_parts {
                    if let SvelteMixedAttributePart::Expression(span) = part {
                        self.expression(*span, scope);
                    }
                }
            }
            Some(SvelteAttributeValue::Text(_)) | None => {}
        }
    }

    fn directive(
        &mut self,
        attribute: &SvelteAttribute,
        directive: &SvelteDirective,
        scope: &Scope,
    ) {
        let local = directive.local_span(attribute);
        match directive.kind {
            SvelteDirectiveKind::Bind => match &directive.value {
                Some(SvelteAttributeValue::Expression(span)) => {
                    self.identifiers.expression_at(
                        *span,
                        scope.as_deref(),
                        ExpressionRole::Written,
                    );
                }
                Some(value) => self.value(attribute, Some(value), scope),
                None => self.identifiers.name_at(
                    local,
                    RawIdentifierAccess::Write,
                    true,
                    scope.as_deref(),
                ),
            },
            SvelteDirectiveKind::Class | SvelteDirectiveKind::Style => {
                if directive.value.is_none() {
                    self.identifiers.name_at(
                        local,
                        RawIdentifierAccess::Read,
                        true,
                        scope.as_deref(),
                    );
                }
                self.value(attribute, directive.value.as_ref(), scope);
            }
            SvelteDirectiveKind::Use
            | SvelteDirectiveKind::Transition
            | SvelteDirectiveKind::In
            | SvelteDirectiveKind::Out
            | SvelteDirectiveKind::Animate => {
                // `use:actions.tooltip` refers to `actions`.
                let root = directive.local.split('.').next().unwrap_or_default();
                self.identifiers.name_at(
                    Span::new(local.start, local.start + root.len() as u32),
                    RawIdentifierAccess::Read,
                    false,
                    scope.as_deref(),
                );
                self.value(attribute, directive.value.as_ref(), scope);
            }
            SvelteDirectiveKind::On => self.value(attribute, directive.value.as_ref(), scope),
            SvelteDirectiveKind::Unknown => {
                self.unsupported(SvelteUnsupportedKind::Directive, attribute.span);
                self.value(attribute, directive.value.as_ref(), scope);
            }
            // Declares names for the children; `element` collects them.
            SvelteDirectiveKind::Let => {}
        }
    }

    fn outlet(&mut self, element: &SvelteElement) {
        let mut outlet = SvelteSlotOutlet {
            name: SVELTE_DEFAULT_CONTENT.to_string(),
            span: element.open_span,
            props: Vec::new(),
        };
        for attribute in &element.attributes {
            let SvelteAttributeKind::Plain {
                name,
                name_span,
                value,
            } = &attribute.kind
            else {
                continue;
            };
            match (name.as_str(), value) {
                ("name", Some(SvelteAttributeValue::Text(span))) => {
                    outlet.name = span.slice(self.source).to_string();
                }
                // Names the slot this element itself fills.
                ("slot" | "name", _) => {}
                _ => outlet.props.push((name.clone(), *name_span)),
            }
        }
        self.found.outlets.push(outlet);
    }

    fn usage(&self, element: &SvelteElement, scope: &Scope) -> Option<SvelteComponentUsage> {
        let kind = match element.kind {
            SvelteElementKind::Component => SvelteUsageKind::Component,
            SvelteElementKind::Special(SvelteSpecialKind::Component) => SvelteUsageKind::Dynamic,
            SvelteElementKind::Special(SvelteSpecialKind::SelfRef) => {
                SvelteUsageKind::SelfReference
            }
            _ => return None,
        };
        let root = element.name.split('.').next().unwrap_or_default();
        let mut usage = SvelteComponentUsage {
            name: element.name.clone(),
            name_span: element.name_span,
            // After `</`.
            closing_name_span: element.close_span.map(|close| {
                let start = close.start + 2;
                Span::new(start, start + element.name.len() as u32)
            }),
            span: element_span(element),
            kind,
            declaration: (kind == SvelteUsageKind::Component)
                .then(|| TemplateScope::declaration_of(scope.as_deref(), root))
                .flatten(),
            props: Vec::new(),
            events: Vec::new(),
            contents: self.contents(element),
            directives: Vec::new(),
        };
        for attribute in &element.attributes {
            let span = attribute.span;
            match &attribute.kind {
                SvelteAttributeKind::Plain {
                    name,
                    name_span,
                    value,
                } => {
                    let selects = kind == SvelteUsageKind::Dynamic && name == "this";
                    let places =
                        name == "slot" && matches!(value, Some(SvelteAttributeValue::Text(_)));
                    if selects || places {
                        continue;
                    }
                    usage.props.push(SvelteUsedProp {
                        name: name.clone(),
                        name_span: *name_span,
                        span,
                        value_span: value.as_ref().map(SvelteAttributeValue::span),
                        bound: matches!(
                            value,
                            Some(
                                SvelteAttributeValue::Expression(_)
                                    | SvelteAttributeValue::Mixed(_)
                            )
                        ),
                    });
                }
                SvelteAttributeKind::Spread(value) => usage.directives.push(SvelteUsedDirective {
                    name: "spread".to_string(),
                    argument: None,
                    modifiers: Vec::new(),
                    span,
                    value_span: Some(spread_value(*value, self.source)),
                }),
                SvelteAttributeKind::Attach { expr_span } => {
                    usage.directives.push(SvelteUsedDirective {
                        name: "attach".to_string(),
                        argument: None,
                        modifiers: Vec::new(),
                        span,
                        value_span: Some(*expr_span),
                    });
                }
                SvelteAttributeKind::Directive(directive) => {
                    let name_span = directive.local_span(attribute);
                    let value = directive.value.as_ref().map(SvelteAttributeValue::span);
                    if directive.kind == SvelteDirectiveKind::On {
                        usage.events.push(SvelteUsedEvent {
                            name: directive.local.clone(),
                            name_span,
                            span,
                            handler_span: value,
                            modifiers: directive.modifiers.clone(),
                        });
                        continue;
                    }
                    if directive.kind == SvelteDirectiveKind::Bind && directive.local != "this" {
                        usage.props.push(SvelteUsedProp {
                            name: directive.local.clone(),
                            name_span,
                            span,
                            value_span: value,
                            bound: true,
                        });
                    }
                    usage.directives.push(SvelteUsedDirective {
                        name: directive.prefix.clone(),
                        argument: Some(directive.local.clone()),
                        modifiers: directive.modifiers.clone(),
                        span,
                        value_span: value,
                    });
                }
            }
        }
        Some(usage)
    }

    /// The content between a component's tags, by the snippet or slot it goes
    /// to.
    fn contents(&self, element: &SvelteElement) -> Vec<SvelteFilledContent> {
        let mut contents = Vec::new();
        let mut loose: Option<Span> = None;
        for node in &element.children {
            let span = match node {
                SvelteNode::Text(span) if span.slice(self.source).trim().is_empty() => continue,
                SvelteNode::Comment(_) => continue,
                SvelteNode::Tag(tag) if declares(tag) => continue,
                SvelteNode::Block(
                    block @ SvelteBlock {
                        kind:
                            SvelteBlockKind::Snippet {
                                name, name_text, ..
                            },
                        ..
                    },
                ) => {
                    let end = block.close_tag.map_or(block.span.end, |close| close.start);
                    contents.push(SvelteFilledContent {
                        name: name_text.clone(),
                        name_span: Some(*name),
                        shorthand: true,
                        span: block.span,
                        content_span: Span::new(block.head_span.end, end),
                    });
                    continue;
                }
                SvelteNode::Element(child) => match placed_in(child) {
                    Some(name_span) => {
                        let span = element_span(child);
                        let fragment =
                            child.kind == SvelteElementKind::Special(SvelteSpecialKind::Fragment);
                        contents.push(SvelteFilledContent {
                            name: name_span.slice(self.source).to_string(),
                            name_span: Some(name_span),
                            shorthand: false,
                            span,
                            // A fragment stands for its children.
                            content_span: if fragment { inner_span(child) } else { span },
                        });
                        continue;
                    }
                    None => element_span(child),
                },
                SvelteNode::Text(span) => trimmed(*span, self.source),
                // The span leaves out the braces.
                SvelteNode::Interpolation(span) => Span::new(span.start - 1, span.end + 1),
                SvelteNode::Block(block) => block.span,
                SvelteNode::Tag(tag) => tag.span,
            };
            loose = Some(loose.map_or(span, |loose| Span::new(loose.start, span.end)));
        }
        if let Some(span) = loose {
            contents.push(SvelteFilledContent {
                name: SVELTE_DEFAULT_CONTENT.to_string(),
                name_span: None,
                shorthand: false,
                span,
                content_span: span,
            });
        }
        contents.sort_by_key(|content| content.span.start);
        contents
    }
}

/// Whether the tag declares names for its siblings.
fn declares(tag: &SvelteTag) -> bool {
    matches!(
        tag.kind,
        SvelteTagKind::LegacyConst | SvelteTagKind::Const | SvelteTagKind::Let
    )
}

/// The expression after the dots of a spread.
fn spread_value(span: Span, source: &str) -> Span {
    let text = span.slice(source);
    let value = text.trim_start();
    let value = value.strip_prefix("...").unwrap_or(value);
    Span::new(span.end - value.len() as u32, span.end)
}

/// Where an element names its slot (`slot="footer"`).
fn placed_in(element: &SvelteElement) -> Option<Span> {
    element
        .attributes
        .iter()
        .find_map(|attribute| match &attribute.kind {
            SvelteAttributeKind::Plain {
                name,
                value: Some(SvelteAttributeValue::Text(span)),
                ..
            } if name == "slot" => Some(*span),
            _ => None,
        })
}

/// From the opening tag to the closing one, or to the last child of an
/// element that is not closed.
fn element_span(element: &SvelteElement) -> Span {
    let end = match element.close_span {
        Some(close) => close.end,
        None => inner_span(element).end,
    };
    Span::new(element.open_span.start, end)
}

/// What stands between an element's tags.
fn inner_span(element: &SvelteElement) -> Span {
    let start = element.open_span.end;
    let end = match (element.close_span, element.children.last()) {
        (Some(close), _) => close.start,
        (None, Some(last)) => node_end(last),
        (None, None) => start,
    };
    Span::new(start, end)
}

fn node_end(node: &SvelteNode) -> u32 {
    match node {
        SvelteNode::Text(span) | SvelteNode::Comment(span) => span.end,
        SvelteNode::Interpolation(span) => span.end + 1,
        SvelteNode::Element(element) => element_span(element).end,
        SvelteNode::Block(block) => block.span.end,
        SvelteNode::Tag(tag) => tag.span.end,
    }
}

fn trimmed(span: Span, source: &str) -> Span {
    let text = span.slice(source);
    let start = span.start + (text.len() - text.trim_start().len()) as u32;
    Span::new(start, start + text.trim().len() as u32)
}

#[cfg(test)]
#[path = "template_inventory_tests.rs"]
mod tests;
