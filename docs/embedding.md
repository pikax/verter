# Embedding Verter

`verter_embed` is Verter as a Rust library. Give it the bytes of a component and
it returns the component's blocks, its public surface, what every identifier in
its template refers to, and the components it uses, each with the range it was
written at. It can also generate the TypeScript module that stands for a
component in type analysis, with a mapping between the two.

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
- A path is what you say it is. If packages are installed as symbolic links, as
  pnpm does, implement `real_path` as well and return where a file is really
  stored: a linked package's own dependencies are found only from there.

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

## Virtual code

TypeScript cannot read a component. `virtual_document` generates the module that
stands for it: the script, the template as type-checked expressions, and the
component as the default export.

```rust
use verter_embed::{virtual_document, ComponentInput};

let source = "<script setup lang=\"ts\">\nconst n = 1\n</script>\n<template>{{ n }}</template>\n";
let document = virtual_document(&ComponentInput::new("src/Count.vue", source))?;

assert_eq!(document.file_name, "src/Count.vue.ts");
```

| Field         | Contents                                                                              |
| ------------- | ------------------------------------------------------------------------------------- |
| `file_name`   | The document's name in a TypeScript program, next to the component                    |
| `script_kind` | `Ts`, `Tsx`, `Js` or `Jsx`, after the script's `lang`; a script without one is `Js`   |
| `text`        | The generated module                                                                  |
| `segments`    | What each part of `text` stands for                                                   |
| `diagnostics` | Why the document may not say everything the component does, such as a syntax error    |
| `complete`    | Whether it covers the whole component; if not, `diagnostics` says why                 |

The document depends only on the component's path and bytes. Its text is meant
for TypeScript, not for people or for running, and changes between versions.

### Mapping

`segments` divides the whole text into runs, in order and without gaps. A run
nobody wrote is synthetic and has no `original`. Any other names the original
range it stands for, the kind of construct it comes from (`origin`: script,
template expression, prop binding, event handler, slot, component tag, element
tag, directive), and whether it is `exact`, a byte-for-byte copy. A run
that is not exact stands for its range only as a whole, as `maxSize` does for
`max-size`.

Look ranges up in either direction:

- `document.to_original(range)` answers the original range, or `None` when
  nothing in the range was written by the author or its parts come from separate
  places.
- `document.to_generated(range)` answers every generated range that stands for
  an original one. There can be several, because generated code repeats some of
  what is written once, or none.

Neither ever answers with the nearest position instead. The type parameters in a
`generic="…"` attribute are checked, but the code generated for them is
synthetic: they have no mapping. No code is generated for a `v-bind()` in a
style, so it is neither checked nor mapped.

All ranges are UTF-8 byte ranges. TypeScript counts in UTF-16 code units:
`document.offsets()` converts for the document, and `Utf16Offsets::new(text)`
for any other text. An offset inside a character has no counterpart.

### A TypeScript program over components

`virtual_project` collects everything a TypeScript program over some components
needs. Pass the components, and any modules that import components:

```rust
use verter_embed::{virtual_project, ComponentInput};

let inputs = [ComponentInput::new("/app/src/App.vue", &source).with_root("/app")];
let project = virtual_project(&inputs, Disk)?;
```

- `documents` holds the virtual document of each component, given or imported.
- `files` holds the text of every other source file of the program: the modules
  you gave, the modules and declaration files they import, and Vue's own
  declarations, which the generated code relies on.
- `imports` says which file each import names. For an import of a component this
  is its virtual file.
- `requested_files` lists every path asked of your `FileAccess`.

So a compiler host needs no file system beyond TypeScript's own `lib.*.d.ts`:

| Compiler host method                      | Answer                                                                    |
| ----------------------------------------- | ------------------------------------------------------------------------- |
| `getSourceFile`, `readFile`, `fileExists` | The text in `documents` or `files`, or TypeScript's own library file      |
| `resolveModuleNameLiterals`               | The entry of `imports` with this importer, `ImportKind::Module` and name  |
| `resolveTypeReferenceDirectiveReferences` | The same with `ImportKind::TypeReference`                                 |

An import without a `target` was not found; answer "not resolved" and TypeScript
reports it. A target that is a package's JavaScript file is not in `files`: the
package has no types.

Vue has to be installed where the components can import it, since its
declarations are read from the project. A diagnostic of a virtual document maps
back with `offsets()` and `to_original`; one that maps to nothing is about
generated code only.
[A complete host](https://github.com/pikax/verter/blob/main/crates/verter_embed/tests/fixtures/typescript_host.cjs)
is part of the tests.

`REQUIRED_COMPILER_OPTIONS` lists the options the program must have:

| Option    | Value                      | Reason                                                                                     |
| --------- | -------------------------- | ------------------------------------------------------------------------------------------ |
| `noEmit`  | `true`                     | The documents are only for checking                                                        |
| `allowJs` | `true`                     | A component without a `lang` is JavaScript; set `checkJs` too for errors in it             |
| `lib`     | At least `ES2015` and `DOM` | The types of elements and events; TypeScript's default has them for a `target` from ES2015 |

Everything else, `strict` included, is the project's choice. A `.tsx` or `.jsx`
document needs the project's `jsx` option. With `module: nodenext` the host has
to set `impliedNodeFormat` on each file itself, as for any other file.

`SUPPORTED_TYPESCRIPT` is the range of versions the documents are written for,
`>=5.4.5 <7.2.0`.

## Limits

- Only `.vue` files are supported.
- A block whose content is in another file (`src="…"`) is listed but not
  followed. Its template is `Unavailable`, and its script leaves the surface
  incomplete. A template in another language (`lang="pug"`) is `Unavailable`
  too. The virtual document of such a component is empty and not `complete`.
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
