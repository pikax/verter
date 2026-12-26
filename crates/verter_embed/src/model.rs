//! The result types: plain owned data with no reference to the engine.

use std::ops::Range;

use crate::input::RequestedFile;
use crate::location::Location;

/// A half-open range of zero-based UTF-8 byte offsets into a file as given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ByteRange {
    pub start: usize,
    pub end: usize,
}

impl ByteRange {
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    /// The text this range names in the file it belongs to.
    ///
    /// # Panics
    ///
    /// If `source` is not the text of that file.
    pub fn slice(self, source: &str) -> &str {
        &source[self.start..self.end]
    }

    pub const fn is_empty(self) -> bool {
        self.start == self.end
    }
}

impl From<ByteRange> for Range<usize> {
    fn from(range: ByteRange) -> Self {
        range.start..range.end
    }
}

/// Everything known about one component.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ComponentAnalysis {
    /// The component's path as results spell it: forward slashes, no `.` or
    /// `..` parts, a lower-case drive letter.
    pub path: String,
    /// The top-level blocks in source order.
    pub blocks: Vec<Block>,
    /// Problems in the component's code, in source order.
    pub diagnostics: Vec<Diagnostic>,
    /// What the component offers to its users.
    pub surface: ComponentSurface,
    /// How much of the template `references` and `usages` cover.
    pub template_status: TemplateStatus,
    /// Every identifier reference in template expressions, in source order.
    /// One that resolves to nothing is listed as
    /// [`ReferenceTarget::Unresolved`].
    pub references: Vec<TemplateReference>,
    /// Every component used in the template, in source order.
    pub usages: Vec<ComponentUsage>,
    /// Every path asked of [`FileAccess`](crate::FileAccess), in path order.
    pub requested_files: Vec<RequestedFile>,
}

/// How much of the template was understood.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TemplateStatus {
    /// The component has no template: no `<template>` block in Vue, no markup
    /// in Svelte.
    Absent,
    /// References and usages are complete.
    Complete,
    /// Some markup or an expression did not parse, or is a construct Verter
    /// does not support. What was understood is covered.
    Partial,
    /// The template is in another file (`src`) or in a language other than
    /// HTML, so there are no references or usages.
    Unavailable,
}

/// A problem in the component's code.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Diagnostic {
    pub severity: Severity,
    /// A stable machine-readable name of the problem.
    pub code: String,
    pub message: String,
    pub range: ByteRange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Severity {
    Error,
    Warning,
    Info,
}

/// A top-level block.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Block {
    pub kind: BlockKind,
    /// The tag name as written; empty for [`BlockKind::Markup`].
    pub name: String,
    pub attributes: Vec<Attribute>,
    /// From `<` of the opening tag to `>` of the closing tag.
    pub range: ByteRange,
    /// Between the tags; empty for a self-closing block. The markup of a
    /// Svelte component has no tags, so there it equals `range`.
    pub content_range: ByteRange,
}

impl Block {
    /// The attribute called `name`.
    pub fn attribute(&self, name: &str) -> Option<&Attribute> {
        self.attributes
            .iter()
            .find(|attribute| attribute.name == name)
    }

    /// The value of the `lang` attribute.
    pub fn lang(&self) -> Option<&str> {
        self.attribute("lang")?.value.as_deref()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BlockKind {
    Template,
    /// Vue's `<script>`, or the instance script of a Svelte component.
    Script,
    /// `<script setup>`.
    ScriptSetup,
    /// Svelte's `<script module>`, also written `<script context="module">`.
    ScriptModule,
    Style,
    /// What a Svelte component has outside its scripts and styles: one block
    /// for each stretch between them, without the space around it.
    Markup,
    /// Any other block, such as `<i18n>`.
    Custom,
}

/// An attribute of a block's opening tag.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Attribute {
    /// The name as written.
    pub name: String,
    /// The value with character references decoded; `None` without a value.
    pub value: Option<String>,
    /// Name and value, including quotes.
    pub range: ByteRange,
    pub name_range: ByteRange,
    /// The value without its quotes.
    pub value_range: Option<ByteRange>,
}

/// What a component offers to its users.
///
/// Members are listed once each, whichever declaration style declares them.
/// `type_text` is a type as its author wrote it: a TypeScript type, or the
/// constructors of a runtime declaration (`[String, Number]`). It is absent
/// where nothing is written. A `declaration` covers the member's name as
/// written, and is absent for a member no single place declares, such as one
/// a mapped type produces.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ComponentSurface {
    pub name: Option<ComponentName>,
    pub props: Vec<Prop>,
    pub events: Vec<Event>,
    pub slots: Vec<Slot>,
    pub exposed: Vec<Exposed>,
    /// `defineModel` calls. Each also contributes a prop and an event. A
    /// `$bindable` prop of a Svelte component is among the props only.
    pub models: Vec<Model>,
    /// Type parameters of the component.
    pub generics: Vec<Generic>,
    /// Whether every member is known. `false` when a type the surface depends
    /// on could not be resolved, for example because its file was not found.
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ComponentName {
    pub name: String,
    /// Where the name is declared; `None` for a name taken from the file name.
    pub declaration: Option<Location>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Prop {
    pub name: String,
    pub type_text: Option<String>,
    pub required: bool,
    pub default: Option<DefaultValue>,
    pub declaration: Option<Location>,
}

/// The default of a prop or model.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DefaultValue {
    /// The value's code; `None` for a default whose value is not written in
    /// the component.
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Event {
    pub name: String,
    /// The payload's type.
    pub type_text: Option<String>,
    pub declaration: Option<Location>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Slot {
    /// `default` for the unnamed slot.
    pub name: String,
    pub type_text: Option<String>,
    pub required: bool,
    /// What the slot hands to its content: the declared props, then those only
    /// a `<slot>` element passes.
    pub props: Vec<SlotProp>,
    /// The `defineSlots` member or snippet prop, or else the first `<slot>`
    /// element.
    pub declaration: Option<Location>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SlotProp {
    pub name: String,
    pub type_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Exposed {
    pub name: String,
    pub type_text: Option<String>,
    pub declaration: Option<Location>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Model {
    /// `modelValue` for the unnamed model.
    pub name: String,
    pub type_text: Option<String>,
    pub required: bool,
    pub default: Option<DefaultValue>,
    /// The `defineModel(…)` call.
    pub declaration: Location,
}

/// A type parameter, as in `generic="T extends string = 'a'"` (`generics` in
/// Svelte).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Generic {
    pub name: String,
    /// `string` in the example.
    pub constraint: Option<String>,
    /// `'a'` in the example.
    pub default: Option<String>,
    pub declaration: Location,
}

/// An identifier in a template expression.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct TemplateReference {
    /// The identifier. For the shorthand `:item-id` it is `itemId`, and the
    /// location that of `item-id`. A Svelte store subscription keeps its `$`;
    /// its target is the store.
    pub name: String,
    pub location: Location,
    pub access: Access,
    pub target: ReferenceTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Access {
    Read,
    /// Assigned or updated (`count++`), including through `v-model` and
    /// Svelte's `bind:`.
    Write,
    Call,
    /// Named in a type position.
    Type,
}

/// What an identifier refers to.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReferenceTarget {
    /// A binding the script makes visible to the template.
    Script(ScriptBinding),
    /// A name the template itself declares.
    Template(TemplateBinding),
    /// A name available to every template: a JavaScript global, or a member
    /// of the component instance such as `$emit` in Vue and `$$props` in
    /// Svelte. Vue templates see the globals its compiler allows.
    Builtin,
    /// Nothing visible has this name.
    Unresolved,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ScriptBinding {
    pub name: String,
    pub kind: BindingKind,
    /// `None` for a prop no single place declares.
    pub declaration: Option<Location>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BindingKind {
    Const,
    Let,
    Var,
    Function,
    Class,
    Enum,
    Import,
    Prop,
    /// An alias or interface, or a type parameter of the component.
    Type,
    /// Options API: returned from `setup()`.
    Setup,
    /// Options API: returned from `data()`.
    Data,
    /// Options API: a `computed` member.
    Computed,
    /// Options API: a `methods` member.
    Method,
    /// Options API: an `inject` member.
    Inject,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct TemplateBinding {
    pub kind: TemplateBindingKind,
    pub declaration: Location,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TemplateBindingKind {
    /// Declared by `v-for`, or by `{#each}`.
    ForAlias,
    /// Declared by `v-slot`, or by `let:` or a snippet's parameters.
    SlotProp,
    /// Declared by the markup itself: `{@const}`, the name of a `{#snippet}`,
    /// or the value of an `{#await}`.
    Markup,
    /// Declared inside the expression, such as an arrow function's parameter.
    Local,
}

/// A component used in the template.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ComponentUsage {
    /// The tag name as written.
    pub name: String,
    /// The tag name in the opening tag. Exact when it is spelled as the
    /// target's name is.
    pub name_location: Location,
    /// The tag name in the closing tag, if there is one.
    pub closing_name_location: Option<Location>,
    /// The whole element.
    pub range: ByteRange,
    pub target: ComponentTarget,
    /// Every attribute and `v-bind` argument, whether or not the component
    /// declares a prop of that name (`class`, `key` and `ref` included), and
    /// the prop of each `v-model`. In Svelte also the name of each `bind:`.
    pub props: Vec<UsedProp>,
    /// Every listener, that of each `v-model` for its update included.
    pub events: Vec<UsedEvent>,
    pub slots: Vec<FilledSlot>,
    /// Every other directive on the element, `v-model` included. In Svelte
    /// every directive but `on:`, with `{...rest}` as `spread` and
    /// `{@attach}` as `attach`.
    pub directives: Vec<UsedDirective>,
}

/// What a tag name refers to.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ComponentTarget {
    /// An imported binding.
    #[non_exhaustive]
    Import {
        binding: ScriptBinding,
        /// The module specifier as written.
        specifier: String,
        /// The module's file, when it was found.
        path: Option<String>,
    },
    /// Another binding of the script.
    Script(ScriptBinding),
    /// A name the template itself declares, as in
    /// `{#each tabs as Tab}<Tab />{/each}`.
    Template(TemplateBinding),
    /// Listed in the `components` option.
    #[non_exhaustive]
    Registered {
        /// The name it is registered under.
        name: String,
        declaration: Location,
        /// The module specifier, for a component that was imported.
        specifier: Option<String>,
        /// The module's file, when it was found.
        path: Option<String>,
    },
    /// A component Vue provides, such as `KeepAlive`.
    Builtin,
    /// `<component>`, whose target its `is` attribute decides, or
    /// `<svelte:component>`, whose target its `this` attribute decides.
    Dynamic,
    /// The component itself, by its declared name or its file name, or by
    /// `<svelte:self>`.
    SelfReference,
    /// Nothing the component declares; it may be registered globally.
    Unresolved,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct UsedProp {
    /// The name as written; `None` for a dynamic argument (`:[name]`). A
    /// `v-model` without an argument passes `modelValue`.
    pub name: Option<String>,
    /// The name, or `v-model` itself where it has no argument. Not exact for a
    /// `v-model`, whose name is that of an event too, nor in kebab-case, which
    /// may stand for a name in camelCase, nor where one name says both what is
    /// passed and what it is passed as (`:open`, `{open}`, `bind:open`).
    pub name_location: Location,
    /// The whole attribute.
    pub range: ByteRange,
    /// The value without its quotes: text, or code if `bound`.
    pub value_range: Option<ByteRange>,
    /// Whether the value is an expression.
    pub bound: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct UsedEvent {
    /// The name as written; `None` for a dynamic argument (`@[name]`). A
    /// `v-model:title` listens for `update:title`, one without an argument
    /// for `update:modelValue`.
    pub name: Option<String>,
    /// The name, the argument of a `v-model`, or `v-model` itself where it
    /// has none. Exact as [`UsedProp::name_location`] is.
    pub name_location: Location,
    pub range: ByteRange,
    /// The handler without its quotes; `None` for a `v-model`, which has no
    /// written handler.
    pub handler_range: Option<ByteRange>,
    pub modifiers: Vec<String>,
}

/// Slot content a usage provides.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct FilledSlot {
    /// `None` for a dynamic name (`#[name]`).
    pub name: Option<String>,
    /// The name, where one is written.
    pub name_location: Option<Location>,
    /// The `v-slot` directive, or the content itself for a default slot
    /// filled without one.
    pub range: ByteRange,
    /// The content the slot receives. Default content written around named
    /// slots reaches from its first to its last piece.
    pub content_range: ByteRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct UsedDirective {
    /// The name without `v-`: `model`, `if`, `bind` for a whole-object
    /// binding, or a custom directive's name.
    pub name: String,
    /// The argument as written, a dynamic one with its brackets.
    pub argument: Option<String>,
    pub modifiers: Vec<String>,
    pub range: ByteRange,
    /// The expression without its quotes.
    pub value_range: Option<ByteRange>,
}
