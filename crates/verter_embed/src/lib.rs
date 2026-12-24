//! Verter as a library.
//!
//! [`analyze`] reads one component and returns what Verter knows about it:
//! its blocks, its public surface, what every identifier in its template
//! refers to, and the components it uses. Each fact carries the range it was
//! written at.
//!
//! ```
//! use verter_embed::{analyze, ComponentInput, NoFiles};
//!
//! let source = "<script setup>\nconst msg = 'hi'\n</script>\n<template>{{ msg }}</template>\n";
//! let analysis = analyze(&ComponentInput::new("Hello.vue", source), NoFiles)?;
//!
//! let msg = &analysis.references[0];
//! assert_eq!(msg.range.slice(source), "msg");
//! # Ok::<(), verter_embed::AnalyzeError>(())
//! ```
//!
//! # Ranges
//!
//! Every range is a half-open pair of zero-based **UTF-8 byte offsets** into
//! the bytes the file was given as: `&source[range.start..range.end]` is the
//! text the range names, whatever line endings, multibyte characters or byte
//! order mark the file has. A name's range covers the name as written, so a
//! quoted name's range includes its quotes.
//!
//! # Files
//!
//! The library reads no file system, environment or network, and runs no
//! project code. The other files an analysis needs (imported modules,
//! `tsconfig.json`, package manifests) are asked for through [`FileAccess`],
//! and [`ComponentAnalysis::requested_files`] lists every path asked for,
//! including those that were not found.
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
mod input;
mod model;
mod paths;
mod references;
mod session;
mod surface;
mod usages;

pub use analyze::analyze;
pub use input::{AnalyzeError, ComponentInput, FileAccess, NoFiles, RequestOutcome, RequestedFile};
pub use model::*;
