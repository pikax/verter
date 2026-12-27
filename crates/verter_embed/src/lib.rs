//! Verter as a library.
//!
//! [`analyze`] reads one component and returns what Verter knows about it:
//! its blocks, its public surface, what every identifier in its template
//! refers to, and the components it uses. Each fact carries the place it was
//! written at.
//!
//! ```
//! use verter_embed::{analyze, ComponentInput, NoFiles};
//!
//! let source = "<script setup>\nconst msg = 'hi'\n</script>\n<template>{{ msg }}</template>\n";
//! let analysis = analyze(&ComponentInput::new("Hello.vue", source), NoFiles)?;
//!
//! let msg = &analysis.references[0];
//! let place = msg.location.original().expect("written in the component");
//! assert_eq!(place.range.slice(source), "msg");
//! # Ok::<(), verter_embed::AnalyzeError>(())
//! ```
//!
//! [`virtual_document`] generates the TypeScript module that stands for a
//! component in type analysis, with a mapping between the two.
//! [`virtual_project`] adds every other file such a TypeScript program needs, and
//! [`virtual_projects`] does so for files of several `tsconfig.json`.
//!
//! [`compile`] gives the module and the styles a build puts in place of a
//! component, and the way back from any position of them.
//!
//! [`TypeHost`] answers what TypeScript resolves at a position of a component
//! or a module, with a compiler the caller supplies.
//!
//! [`navigate`] leads from a position in a template to the binding, component,
//! prop, event or slot named there, with or without a type host.
//!
//! Components are written in Vue or in Svelte, and both are read by the same
//! calls. [`support`] tells what is answered for each, and how far it can be
//! relied on: the support for Svelte is experimental.
//!
//! # Ranges
//!
//! Every range is a half-open pair of zero-based **UTF-8 byte offsets** into
//! the bytes the file was given as: `&source[range.start..range.end]` is the
//! text the range names, whatever line endings, multibyte characters or byte
//! order mark the file has. A name's range covers the name as written, so a
//! quoted name's range includes its quotes.
//!
//! # Locations
//!
//! A [`Location`] says where something is: in a file its author wrote, or in
//! generated text only. A generated one has no range, so it cannot be taken
//! for a place in a source file. [`edit_targets`] keeps of several locations
//! the ranges an edit of the name can replace, and says why it leaves out the
//! others.
//!
//! # Files
//!
//! The library reads no file system, environment or network, and runs no
//! project code. The other files a call needs (imported modules,
//! `tsconfig.json`, package manifests) are asked for through [`FileAccess`],
//! and each result's `requested_files` lists every path asked for, including those
//! that were not found.
//!
//! [`TypeHost`] is the one exception: it starts the compiler it is given as a
//! process, which reads its own library from disk. It runs code of the project
//! only when an option of [`TypeHostOptions`] says so.
//!
//! # Concurrency
//!
//! A call shares nothing with any other call. Any number of files, and
//! several versions of one path, can be analysed at the same time from any
//! threads, and equal inputs give equal results.
//!
//! # Stability
//!
//! The items exported here are the supported surface. A breaking change to
//! them comes only with a new version, following Verter's versioning policy,
//! and has an entry in the changelog. Result types and enums are
//! `#[non_exhaustive]`, so a new field or variant is not a breaking change.

mod analyze;
mod blocks;
mod compile;
mod input;
mod location;
mod model;
mod names;
mod navigate;
mod offsets;
mod output_map;
mod paths;
mod references;
mod session;
mod support;
mod surface;
mod template;
mod type_host;
mod usages;
mod virtual_code;
mod virtual_project;

pub use analyze::analyze;
pub use compile::*;
pub use input::{AnalyzeError, ComponentInput, FileAccess, NoFiles, RequestOutcome, RequestedFile};
pub use location::{
    edit_targets, EditTarget, EditTargets, GeneratedLocation, Location, NotEditable,
    OriginalLocation, RefusedEdit,
};
pub use model::*;
pub use navigate::*;
pub use offsets::Utf16Offsets;
pub use support::{support, ComponentLanguage, Support, SupportLevel};
pub use type_host::{
    AllowedOptions, Answer, CancelToken, Capabilities, Compiler, CompilerKind, Declaration,
    FileSupport, HostProcess, ProcessSpec, Query, QueryKind, RequestOptions, SelectedSignature,
    StartProcess, TypeHost, TypeHostError, TypeHostOptions, Unavailable,
};
pub use virtual_code::*;
pub use virtual_project::*;
