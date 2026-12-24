# Embedding Verter

`verter_embed` is Verter as a Rust library. Give it the bytes of a component and
it returns the component's blocks, its public surface, what every identifier in
its template refers to, and the components it uses, each with the range it was
written at.

It does not need the language server, Node.js or a project on disk.

## Add the crate

The crate is used from a checkout of Verter or by Git tag; it is not on
crates.io.

```toml
[dependencies]
verter_embed = { path = "../verter/crates/verter_embed" }
```

It builds on Windows, Linux and macOS with the Rust version named in Verter's
root `Cargo.toml`. It is the only Verter crate to depend on: the others are
internal.

## Example

```rust
use verter_embed::{analyze, ComponentInput, FileAccess, ReferenceTarget};

struct Disk;

impl FileAccess for Disk {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        std::fs::read(path).ok()
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = "/app/src/Cart.vue";
    let source = std::fs::read_to_string(path)?;
    let analysis = analyze(&ComponentInput::new(path, &source), Disk)?;

    for prop in &analysis.surface.props {
        println!("prop {}: {:?}", prop.name, prop.type_text);
    }
    for reference in &analysis.references {
        if reference.target == ReferenceTarget::Unresolved {
            println!("{} is not defined", reference.range.slice(&source));
        }
    }
    Ok(())
}
```

[`examples/embedding`](https://github.com/pikax/verter/tree/main/examples/embedding)
is a complete program that prints the analysis of a component:

```sh
cargo run --manifest-path examples/embedding/Cargo.toml
```

## Files

The library never reads the file system, the environment or the network, and
never runs project code. It asks the `FileAccess` you pass for each file it
needs: imported modules, `tsconfig.json`, `package.json` and type declarations.

- Paths look like the component's own path, with forward slashes. If you name
  the component `src/App.vue`, you are asked for paths such as `src/types.ts`.
- Each path is asked for at most once per call.
- `None` means there is no such file and is an ordinary answer. Resolving one
  import tries many candidate names, several hundred when the module is missing,
  so keep `read_file` cheap.
- Lookups for configuration and packages go up to the root of the file system,
  or up to the directory you pass to `ComponentInput::with_root`.
- Symbolic links are not followed: a path is what you say it is.

`requested_files` in the result lists every path asked for with its outcome,
including the ones not found. Analyse again when one of them changes, appears or
disappears.

Pass `NoFiles` to analyse a component on its own. What depends on another file
is then missing, and `surface.complete` is `false` if that affects the surface.

## Ranges

Every range is half-open and holds zero-based **UTF-8 byte offsets** into the
bytes you passed. `&source[range.start..range.end]` is the text it names,
whatever the line endings, multibyte characters or byte order mark. A
`Location` adds the path of the file, because a prop may be declared in another
file.

- The range of a name covers the name as written, with its quotes if it has any.
- A diagnostic's range can be empty, at the point where something is missing. A
  diagnostic with no known position covers the whole component.

## What is reported

| Field             | Contents                                                                                             |
| ----------------- | ---------------------------------------------------------------------------------------------------- |
| `blocks`          | Every top-level block, custom ones included, with attributes and content range                       |
| `diagnostics`     | Errors in the component's code; the rest of the result holds what could still be understood          |
| `surface`         | Name, props, events, slots, exposed members, models and type parameters, for every declaration style |
| `references`      | Every identifier in a template expression, how it is used and what it refers to                      |
| `usages`          | Every component in the template with its props, events, slots and directives                         |
| `template_status` | Whether `references` and `usages` cover the whole template                                           |
| `requested_files` | Every path asked for                                                                                 |

`type_text` is a type as its author wrote it, such as `string | undefined` or
`[String, Number]`. Nothing is inferred: it is absent where no type is written.

## Limits

- Only `.vue` files are supported.
- A block whose content is in another file (`src="…"`) is listed but not
  followed. Its template is `Unavailable`, and its script leaves the surface
  incomplete. A template in another language (`lang="pug"`) is `Unavailable`
  too.
- `mixins` and `extends` are not followed.
- A name the project adds to every component (`app.config.globalProperties`,
  such as `$t` or `$route`), a browser global that Vue does not allow in
  templates (`window`) and a type from TypeScript's own library are reported as
  `Unresolved`. So is a component that is registered globally.
- While a script has a syntax error its bindings are unknown, so template
  references to them are `Unresolved`.

## Concurrency

A call shares nothing with any other call. Analyse as many files as you like, or
several versions of one file, from any threads at once. Equal inputs give equal
results.

## Stability

Everything `verter_embed` exports is a stable API. A breaking change to it comes
only with a new version and has an entry in the changelog.
[API Stability](/api-stability) has the details.
