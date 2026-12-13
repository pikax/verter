//! Prints what Verter knows about one component.
//!
//! ```text
//! cargo run --manifest-path examples/embedding/Cargo.toml [component.vue]
//! ```

use std::fmt::{self, Write as _};
use std::process::ExitCode;

use verter_embed::{
    analyze, ByteRange, ComponentAnalysis, ComponentInput, ComponentTarget, FileAccess,
    ReferenceTarget, RequestOutcome,
};

/// Verter reads no files itself. This is where a program decides what it may
/// see: here, whatever is on disk.
struct Disk;

impl FileAccess for Disk {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        std::fs::read(path).ok()
    }
}

fn main() -> ExitCode {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| concat!(env!("CARGO_MANIFEST_DIR"), "/fixture/Cart.vue").to_owned());
    match report(&path) {
        Ok(report) => {
            print!("{report}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{path}: {error}");
            ExitCode::FAILURE
        }
    }
}

fn report(path: &str) -> Result<String, Box<dyn std::error::Error>> {
    let source = std::fs::read_to_string(path)?;
    let analysis = analyze(&ComponentInput::new(path, &source), Disk)?;
    let mut out = String::new();
    write_report(&mut out, &analysis, &source)?;
    Ok(out)
}

fn write_report(out: &mut String, analysis: &ComponentAnalysis, source: &str) -> fmt::Result {
    let line = |range: ByteRange| source[..range.start].matches('\n').count() + 1;

    writeln!(out, "blocks")?;
    for block in &analysis.blocks {
        writeln!(out, "  {:<4} <{}>", line(block.range), block.name)?;
    }

    let surface = &analysis.surface;
    writeln!(out, "props")?;
    for prop in &surface.props {
        let optional = if prop.required { "" } else { "?" };
        let type_text = prop.type_text.as_deref().unwrap_or("unknown");
        writeln!(out, "  {}{optional}: {type_text}", prop.name)?;
    }
    writeln!(out, "events")?;
    for event in &surface.events {
        writeln!(out, "  {}", event.name)?;
    }
    writeln!(out, "slots")?;
    for slot in &surface.slots {
        writeln!(out, "  {}", slot.name)?;
    }

    writeln!(out, "references")?;
    for reference in &analysis.references {
        let target = match &reference.target {
            ReferenceTarget::Script(binding) => format!("{:?} in the script", binding.kind),
            ReferenceTarget::Template(binding) => {
                format!("{:?} on line {}", binding.kind, line(binding.declaration))
            }
            ReferenceTarget::Builtin => "built in".to_owned(),
            _ => "not found".to_owned(),
        };
        writeln!(
            out,
            "  {:<4} {} ({:?}): {target}",
            line(reference.range),
            reference.range.slice(source),
            reference.access,
        )?;
    }

    writeln!(out, "components")?;
    for usage in &analysis.usages {
        let from = match &usage.target {
            ComponentTarget::Import { specifier, .. } => specifier.as_str(),
            _ => "elsewhere",
        };
        writeln!(
            out,
            "  {:<4} <{}> from {from}",
            line(usage.range),
            usage.name
        )?;
        for prop in &usage.props {
            writeln!(out, "       prop {}", prop.name_range.slice(source))?;
        }
        for event in &usage.events {
            writeln!(out, "       event {}", event.name_range.slice(source))?;
        }
        for slot in &usage.slots {
            writeln!(out, "       slot {}", slot.name.as_deref().unwrap_or("?"))?;
        }
    }

    writeln!(out, "problems")?;
    for diagnostic in &analysis.diagnostics {
        writeln!(
            out,
            "  {:<4} {}",
            line(diagnostic.range),
            diagnostic.message
        )?;
    }

    writeln!(out, "files read")?;
    for file in &analysis.requested_files {
        if file.outcome == RequestOutcome::Found {
            writeln!(out, "  {}", file.path)?;
        }
    }
    Ok(())
}
