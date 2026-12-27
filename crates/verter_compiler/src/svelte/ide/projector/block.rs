//! The Svelte IDE block-construct projection (`{#if}` / `{#each}` / `{#await}` /
//! `{#key}` / `{#snippet}`).
//!
//! Each block lowers to valid TSX (a ternary, a `.map(...)`, an awaited-state
//! IIFE, a void-checked comma, or a hoisted branded snippet declarator), with
//! block-head store-subs rewritten and markup BLOCK BINDINGS (`as $item`, `then
//! $v`, `catch $e`, snippet params) scoped to their subtree so a `$`-named
//! binding is treated as a local, not a store auto-subscription. This module is a
//! continuation of [`super`]'s `TemplateProjector` impl — extracted for file
//! size; it reaches the parent's private projector type and helpers via
//! `use super::*`.

use super::*;

impl<M: verter_audit::observe::ObserveExec> TemplateProjector<'_, '_, M> {
    /// Project a block construct.
    pub(super) fn project_block(&mut self, block: &SvelteBlock) {
        match &block.kind {
            SvelteBlockKind::If => self.project_if(block),
            SvelteBlockKind::Each { item, index, key } => {
                self.project_each(block, *item, *index, *key)
            }
            SvelteBlockKind::Await {
                then_binding,
                catch_binding,
                ..
            } => self.project_await(block, *then_binding, *catch_binding),
            SvelteBlockKind::Key => self.project_key(block),
            SvelteBlockKind::Snippet {
                name,
                name_text,
                params,
            } => self.project_snippet(block, *name, name_text, *params),
            // An unrecognised `{#keyword}` block has no TSX projection
            // (behaviour-preserving with the pre-classification state: an
            // unknown block projected nothing).
            SvelteBlockKind::Unknown { .. } => {}
        }
    }

    /// `{#if c}A{:else if d}B{:else}C{/if}` → `{c ? (<>A</>) : d ? (<>B</>) : (<>C</>)}`.
    fn project_if(&mut self, block: &SvelteBlock) {
        let Some(head) = block.head_expr else { return };
        // F11: a store-sub in the `{#if $store}` condition is rewritten.
        self.rewrite_store_subs_in(head);
        // Overwrite `{#if ` (from block start to head start) with `{`.
        self.ct.overwrite(block.span.start, head.start, "{");
        // After the condition: `}` (the close of `{#if c}`) becomes ` ? (<>`.
        // The body run follows. We overwrite the single `}` after head.
        let after_head = head.end;
        // Find the `}` closing the if-open.
        let close = self.find_char_after(after_head, '}');
        if let Some(close_idx) = close {
            self.ct.overwrite(after_head, close_idx + 1, " ? (<>");
        }
        // Project children (the true branch body).
        for child in &block.children {
            self.project_node(child);
        }
        // Handle clauses.
        self.project_if_clauses(block);
        // Close the whole block. A conditional chain without a final `{:else}`
        // still needs a false arm to remain valid JSX/TSX.
        let has_final_else = block
            .clauses
            .last()
            .is_some_and(|clause| matches!(clause.kind, SvelteClauseKind::Else));
        let close = if has_final_else {
            "</>)}"
        } else {
            "</>) : null}"
        };
        let end_tag_start = self.find_str_before(block.span.end, "{/if}");
        if let Some(s) = end_tag_start {
            self.ct.overwrite(s, block.span.end, close);
        }
    }

    fn project_if_clauses(&mut self, block: &SvelteBlock) {
        for clause in &block.clauses {
            match clause.kind {
                SvelteClauseKind::ElseIf => {
                    // `{:else if d}` → `</>) : d ? (<>`. The clause-tag head span
                    // (`{:else if ` through the condition start) is rewritten
                    // from the parser-provided `tag_span`, and the closing `}`
                    // (tag_span.end-1..end) re-opens the body fragment.
                    if let Some(expr) = clause.expr {
                        // F11: a store-sub in the `{:else if $store}` condition.
                        self.rewrite_store_subs_in(expr);
                        self.ct
                            .overwrite(clause.tag_span.start, expr.start, "</>) : ");
                        self.ct.overwrite(expr.end, clause.tag_span.end, " ? (<>");
                    } else {
                        // A malformed `{:else if}` with no condition — rewrite the
                        // whole tag to a falsy ternary arm so no raw `{:…}` leaks.
                        self.ct.overwrite(
                            clause.tag_span.start,
                            clause.tag_span.end,
                            "</>) : false ? (<>",
                        );
                    }
                }
                SvelteClauseKind::Else => {
                    // `{:else}` → `</>) : (<>` — overwrite the WHOLE clause-tag
                    // span (braces included). An empty `{:else}` (no expr, no
                    // children) is still rewritten — the `tag_span` is always
                    // present, so no raw `{:else}` leaks (P1-1).
                    self.ct
                        .overwrite(clause.tag_span.start, clause.tag_span.end, "</>) : (<>");
                }
                _ => {}
            }
            for child in &clause.children {
                self.project_node(child);
            }
        }
    }

    /// `{#each xs as x, i (key)}BODY{/each}` → `{xs.map((x, i) => (<>BODY</>))}`.
    fn project_each(
        &mut self,
        block: &SvelteBlock,
        item: Option<Span>,
        index: Option<Span>,
        _key: Option<Span>,
    ) {
        let Some(head) = block.head_expr else { return };
        // F11: a store-sub in the `{#each $store as x}` iterable is rewritten.
        self.rewrite_store_subs_in(head);
        // `{#each ` → `{`
        self.ct.overwrite(block.span.start, head.start, "{");
        // After the list expression, build `.map((item, index) => (<>`.
        // The original ` as x, i (key)}` run (from head.end to the open `}`)
        // is overwritten. The each-open's closing `}` is AFTER every binding
        // span — a DESTRUCTURING `as { x }` / `as [a]` pattern contains its OWN
        // `}`/`]`, so the search must START past the last binding span (item /
        // index / key), else it stops at the pattern's inner `}` and strands the
        // tail (`as { x = $f }` → a malformed `(<>}` projection).
        let search_from = [item, index, _key]
            .into_iter()
            .flatten()
            .map(|s| s.end)
            .chain(std::iter::once(head.end))
            .max()
            .unwrap_or(head.end);
        let open_close = self.find_char_after(search_from, '}');
        if let Some(close_idx) = open_close {
            // The item / index PATTERN text is sliced into the synthesised arrow
            // head, so a store-READ DEFAULT inside it (`as { x = $store }`) is
            // rewritten on the TEXT (`__verter_store_get(store)`) — the bound
            // names stay locals.
            let mut opener = self.synthesized.text();
            opener.push_str(".map((");
            match item {
                Some(item) => {
                    opener.push_str(&self.rewrite_pattern_text_defaults(item));
                    if let Some(index) = index {
                        opener.push_str(", ");
                        opener.push_str(&self.rewrite_pattern_text_defaults(index));
                    }
                }
                None => opener.push_for(
                    "__verter_item",
                    construct(ConstructKind::TemplateExpression, head),
                ),
            }
            opener.push_str(") => (<>");
            let opener = self.synthesized.place(self.ct, &opener);
            self.ct.overwrite_alloc(head.end, close_idx + 1, opener);
        }
        // The `as PATTERN, INDEX` bindings (incl. destructured `as {a,b}` /
        // `as [a,b]`) scope to the each BODY — push their `$`-names so a
        // `$`-named item/index binding is NOT mis-rewritten as a store-sub inside
        // the body. The else body sees NO item binding (each-else
        // runs on an empty list), so the frame is popped before the else clause.
        self.push_block_bindings(&[item, index]);
        for child in &block.children {
            self.project_node(child);
        }
        self.pop_block_bindings();
        // `{:else}` (each-else): close the `.map(...)` items expression and open
        // a SEPARATE sibling `{false && (<>ELSE</>)}` — the else body's
        // expressions stay type-checked (and mapped) but render nothing. This
        // is valid TSX (two sibling JSX expressions), unlike a patched `.map`
        // close.
        let has_else = block
            .clauses
            .iter()
            .any(|c| c.kind == SvelteClauseKind::Else);
        for clause in &block.clauses {
            if clause.kind == SvelteClauseKind::Else {
                // Overwrite the WHOLE `{:else}` clause-tag span (braces
                // included) — an empty each-else still rewrites cleanly (P1-1).
                self.ct.overwrite(
                    clause.tag_span.start,
                    clause.tag_span.end,
                    "</>))}\n{false && (<>",
                );
                for child in &clause.children {
                    self.project_node(child);
                }
            }
        }
        // `{/each}` → close the (items map) OR the (else sibling fragment).
        if let Some(s) = self.find_str_before(block.span.end, "{/each}") {
            if has_else {
                // The else sibling fragment closes with `</>)}`.
                self.ct.overwrite(s, block.span.end, "</>)}");
            } else {
                self.ct.overwrite(s, block.span.end, "</>))}");
            }
        }
    }

    /// `{#await p}P{:then v}T{:catch e}C{/await}` → ternary over a synthetic
    /// promise-state holder. An await-EXPRESSION in the `{#await}` head
    /// (`{#await load()}` vs `{#await await load()}`) is rewritten through the
    /// shared markup-await helper like every other markup-expression position; the
    /// `{#await}` BLOCK structure itself projects to the synthetic holder below.
    fn project_await(
        &mut self,
        block: &SvelteBlock,
        then_binding: Option<Span>,
        catch_binding: Option<Span>,
    ) {
        let Some(head) = block.head_expr else { return };
        // F11: a store-sub in the `{#await $promise}` head is rewritten.
        self.rewrite_store_subs_in(head);
        // Synthetic holder: `{((__verter_await) => __verter_await.pending ? (<>P</>) : __verter_await.error ? (<>C</>) : (<>T</>))(__verter_state(PROMISE))}`
        // For a tractable, type-clean projection: resolve the promise value
        // type via `Awaited<typeof PROMISE>` and bind it.
        let awaited = construct(ConstructKind::TemplateExpression, head);
        let mut header = self.synthesized.text();
        header.push_str("{((");
        header.push_for("__verter_p", awaited);
        header.push_str(") => { ");
        if self.dialect == super::SvelteIdeDialect::TypeScript {
            header.push_str("type ");
            header.push_for("__VA", awaited);
            header.push_str(" = Awaited<typeof __verter_p>; ");
        }
        let header = self.synthesized.place(self.ct, &header);
        self.ct
            .overwrite_alloc(block.span.start, head.start, header);
        // In the INLINE forms `{#await p then v}` / `{#await p catch e}` the block
        // has no separate `{:then}`/`{:catch}` clause — `block.children` IS the
        // then-/catch-body, and the binding lives on the block-level
        // `then_binding`/`catch_binding` span. The binding must be DECLARED (as a
        // const of `__VA` for `then`, `unknown` for `catch`) so the body's
        // references resolve, exactly like the full-clause forms below.
        let has_then_clause = block
            .clauses
            .iter()
            .any(|c| c.kind == SvelteClauseKind::Then);
        let has_catch_clause = block
            .clauses
            .iter()
            .any(|c| c.kind == SvelteClauseKind::Catch);
        let inline_body_binding = if !has_then_clause && then_binding.is_some() {
            then_binding // `{#await p then v}` — children are the then-body
        } else if !has_then_clause && !has_catch_clause && catch_binding.is_some() {
            catch_binding // `{#await p catch e}` — children are the catch-body
        } else {
            None
        };
        // The const declaration for the inline binding (none for the leading
        // pending body of a full-clause form). A DESTRUCTURING binding (`then
        // {a,b}` / `catch {x}`) keeps its pattern text; store-READ defaults
        // inside it are rewritten on the TEXT.
        let inline_decl = match inline_body_binding {
            Some(sp) if !has_then_clause && then_binding == Some(sp) => {
                let binding = self.rewrite_pattern_text_defaults(sp);
                match self.dialect {
                    super::SvelteIdeDialect::TypeScript => {
                        format!("const {binding}: __VA = (null as any); ")
                    }
                    super::SvelteIdeDialect::JavaScript => format!(
                        "const {binding} = /** @type {{Awaited<typeof __verter_p>}} */ (/** @type {{any}} */ (null)); "
                    ),
                }
            }
            Some(sp) => {
                let binding = self.rewrite_pattern_text_defaults(sp);
                match self.dialect {
                    super::SvelteIdeDialect::TypeScript => {
                        format!("const {binding}: unknown = (null as any); ")
                    }
                    super::SvelteIdeDialect::JavaScript => {
                        format!("const {binding} = /** @type {{unknown}} */ (null); ")
                    }
                }
            }
            None => String::new(),
        };
        // The await-open's closing `}` is AFTER every INLINE binding span — an
        // INLINE `{#await p then {a,b}}` / `{#await p catch {x}}` DESTRUCTURING
        // binding lives INSIDE the open tag and contains its OWN `}`, so the
        // search must START past the inline binding span, else it stops at the
        // pattern's inner `}` and strands the tail (invalid TSX). Mirror the
        // `{#each}` fix. ONLY inline bindings count — a `then_binding` /
        // `catch_binding` backed by a SEPARATE `{:then}`/`{:catch}` clause lives
        // AFTER the open tag and must NOT extend this search (it would skip the
        // real open-tag `}` and overwrite into the clause).
        let inline_then = if has_then_clause { None } else { then_binding };
        let inline_catch = if has_catch_clause {
            None
        } else {
            catch_binding
        };
        let search_from = [inline_then, inline_catch]
            .into_iter()
            .flatten()
            .map(|s| s.end)
            .chain(std::iter::once(head.end))
            .max()
            .unwrap_or(head.end);
        let open_close = self.find_char_after(search_from, '}');
        if let Some(c) = open_close {
            self.ct
                .overwrite(head.end, c + 1, &format!("; {inline_decl}return (<>"));
        }
        // Push the applicable inline binding's `$`-names so a `$`-named inline
        // binding is not mis-rewritten as a store-sub inside that body. (The full
        // clause forms scope their binding per-clause below.)
        self.push_block_bindings(&[inline_body_binding]);
        for child in &block.children {
            self.project_node(child);
        }
        self.pop_block_bindings();
        // Project clauses (`:then`, `:catch`) as fragment continuations.
        for clause in &block.clauses {
            match clause.kind {
                SvelteClauseKind::Then => {
                    // Bind the value as a const of the awaited type. Overwrite the
                    // WHOLE `{:then v}` clause-tag span — an empty `{:then}` (no
                    // binding) still rewrites cleanly with a synthetic name (P1-1).
                    self.open_clause(
                        clause,
                        ("__verter_v", awaited),
                        match self.dialect {
                            super::SvelteIdeDialect::TypeScript => ": __VA = (null as any)",
                            super::SvelteIdeDialect::JavaScript => {
                                " = /** @type {Awaited<typeof __verter_p>} */ (/** @type {any} */ (null))"
                            }
                        },
                    );
                    // The `{:then PATTERN}` binding scopes to the THEN body — push
                    // its `$`-names so a `$`-named then binding is not mis-rewritten
                    // as a store-sub inside the body.
                    self.push_block_bindings(&[clause.expr]);
                    for child in &clause.children {
                        self.project_node(child);
                    }
                    self.pop_block_bindings();
                }
                SvelteClauseKind::Catch => {
                    // Declare the catch binding (`{:catch e}` → a typed
                    // `const e: unknown`) so the catch body's `{e}` resolves.
                    // Overwrite the WHOLE `{:catch e}` clause-tag span — an empty
                    // `{:catch}` still rewrites cleanly (P1-1).
                    self.open_clause(
                        clause,
                        ("__verter_e", awaited),
                        match self.dialect {
                            super::SvelteIdeDialect::TypeScript => ": unknown = (null as any)",
                            super::SvelteIdeDialect::JavaScript => {
                                " = /** @type {unknown} */ (null)"
                            }
                        },
                    );
                    // The `{:catch PATTERN}` binding scopes to the CATCH body —
                    // push its `$`-names.
                    self.push_block_bindings(&[clause.expr]);
                    for child in &clause.children {
                        self.project_node(child);
                    }
                    self.pop_block_bindings();
                }
                _ => {}
            }
        }
        if let Some(s) = self.find_str_before(block.span.end, "{/await}") {
            // Move the authored head into the IIFE argument. Passing an `any`
            // placeholder here erased `Awaited<typeof head>` and made every
            // `{:then value}` local `any`. A move keeps the head's exact source
            // identity for hover/navigation and composes with store rewrites
            // already recorded on that span.
            let prefix = self.synthesized.whole(self.ct, "</>); })(", awaited);
            let suffix = self.synthesized.whole(self.ct, ")}", awaited);
            self.ct.move_wrapped_allocated(
                head.start,
                head.end,
                block.span.end,
                Some(prefix),
                Some(suffix),
            );
            self.ct.remove(s, block.span.end);
        }
    }

    /// Write over the whole tag of a `{:then}` or `{:catch}` clause: the end of
    /// the body before it, the declaration of its binding with `value`, and the
    /// start of its own body. Without a binding of the author's, `unnamed` is
    /// the name and what it stands for.
    fn open_clause(&mut self, clause: &SvelteBlockClause, unnamed: (&str, StandsFor), value: &str) {
        let mut opener = self.synthesized.text();
        opener.push_str("</>); const ");
        match clause.expr {
            Some(binding) => opener.push_str(&self.rewrite_pattern_text_defaults(binding)),
            None => opener.push_for(unnamed.0, unnamed.1),
        }
        opener.push_str(value);
        opener.push_str("; return (<>");
        let opener = self.synthesized.place(self.ct, &opener);
        self.ct
            .overwrite_alloc(clause.tag_span.start, clause.tag_span.end, opener);
    }

    /// `{#key e}BODY{/key}` → `{(__verter_void(e), <>BODY</>)}` — the key
    /// expression `e` stays mapped and type-checked (the comma operator's left
    /// operand), the body renders. Valid TSX, no IIFE arity mismatch.
    fn project_key(&mut self, block: &SvelteBlock) {
        let Some(head) = block.head_expr else { return };
        // F11: a store-sub in the `{#key $store}` expression is rewritten.
        self.rewrite_store_subs_in(head);
        // `{#key ` → `{(__verter_void(` — the head `e` stays in place, mapped.
        self.ct
            .overwrite(block.span.start, head.start, "{(__verter_void(");
        // The `}` closing `{#key e}` → `), <>` (close the void call, comma, open
        // the body fragment).
        if let Some(c) = self.find_char_after(head.end, '}') {
            self.ct.overwrite(head.end, c + 1, "), <>");
        }
        for child in &block.children {
            self.project_node(child);
        }
        // `{/key}` → `</>)}`
        if let Some(s) = self.find_str_before(block.span.end, "{/key}") {
            self.ct.overwrite(s, block.span.end, "</>)}");
        }
    }

    /// `{#snippet name(params)}BODY{/snippet}` → hoisted branded declarator.
    fn project_snippet(
        &mut self,
        block: &SvelteBlock,
        name_span: Span,
        name: &str,
        params: Option<Span>,
    ) {
        let snip = self.prepare_snippet_move(block, name_span, name, params);
        self.snippet_moves.push(snip);
    }

    /// Prepare a snippet declarator without choosing its destination scope.
    /// The caller can hoist it to the render scope or emit it in an element's
    /// lexical IIFE. All boundaries come from the parser-owned block spans.
    pub(super) fn prepare_snippet_move(
        &mut self,
        block: &SvelteBlock,
        name_span: Span,
        name: &str,
        params: Option<Span>,
    ) -> SnippetMove {
        let close_len = "{/snippet}".len() as u32;
        let end_tag = block.span.end.saturating_sub(close_len);
        let body_span = Span::new(block.head_span.end, end_tag.max(block.head_span.end));
        let params_rewrite = params.and_then(|span| {
            let rewritten = self.rewrite_pattern_text_defaults(span);
            (rewritten != self.slice(span)).then_some(rewritten)
        });
        // Preserve the authored name as its own Original chunk: remove the two
        // surrounding portions of the head, then MOVE the name and unchanged
        // parameter bytes into the declaration. This keeps provider identity.
        self.ct.remove(block.head_span.start, name_span.start);
        if let Some(params) = params {
            self.ct.remove(name_span.end, params.start);
            if params_rewrite.is_some() {
                self.ct.remove(params.start, params.end);
            }
            self.ct.remove(params.end, block.head_span.end);
        } else {
            self.ct.remove(name_span.end, block.head_span.end);
        }
        self.ct.remove(end_tag, block.span.end);
        // The snippet PARAMS scope to the snippet body — push their `$`-names so
        // a `$`-named snippet param is not mis-rewritten as a store-sub inside the
        // body. Project the body's children before moving (transforms
        // apply to the moved bytes).
        self.push_block_bindings(&[params]);
        for child in &block.children {
            self.project_node(child);
        }
        self.pop_block_bindings();
        SnippetMove {
            name: name.to_string(),
            name_span,
            params,
            params_rewrite,
            body_span,
        }
    }
}
