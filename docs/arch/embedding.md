# The embedding library

`crates/verter_embed` is Verter for programs that are not Verter: a library call
for component analysis, compilation, virtual code, template navigation and type
queries. [Embedding Verter](../embedding.md) is its guide.

## What it owns

The crate owns its public types, the coordinate rules (UTF-8 byte ranges in the
bytes given) and the process of a type host. Parsing, semantic analysis, code
generation and the matching of a component's use with its declaration are the
shared ones:

| Question                                              | Owner                                                 |
| ----------------------------------------------------- | ----------------------------------------------------- |
| What a component declares, and what a template uses   | `verter_session` over the caller's files in memory    |
| Which prop, event or slot of a child a position names | `verter_session_query::analysis::component_contract`  |
| What a directive name stands for                      | `verter_session_query::analysis::template_directives` |
| Compiled output and its source map                    | `VerterHost::compile_request`                         |

The language server uses the same modules for the same questions. Tests run both
over one fixture, with and without a type provider, and require the same targets.

One answer differs. A Svelte shorthand such as `{title}` on a component stands for
the parent's binding and the child's prop. The library names both; the server
names what its type provider does, which is the binding.

## Decisions

Both confirmed by the maintainer on 26 December 2026.

- **Process supervisor.** The change to `verter_supervise`, how the watchdog
  releases a program and reports its exit, belongs to the work that adds this
  library.
- **Replacement of the compiler.** A type host looks at the compiler's files before
  every start and after loading, and does nothing more. Whoever can write where the
  compiler lies, outside the root, is not something the check protects from.
