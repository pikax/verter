//! The cases that run a TypeScript compiler installed in the workspace. They
//! need `pnpm install`, and fail without it.
//!
//! The provider lane of the CI runs this module and the provider-free gate does
//! not, so a case that needs no installed compiler belongs outside it.

mod navigation;
mod synthesized;
mod type_host;
mod type_host_process;
mod typescript;

use std::path::{Path, PathBuf};

use verter_embed::{Compiler, CompilerKind};

use super::support::{node, spelled};

/// The workspace package that declares both Vue and a TypeScript with a
/// JavaScript interface.
fn installed() -> PathBuf {
    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/example");
    let modules = package.join("node_modules");
    let found = modules.join("typescript/lib/typescript.js").is_file()
        && modules.join("vue/package.json").is_file();
    assert!(found, "run `pnpm install` for this case");
    package.canonicalize().expect("the package exists")
}

/// The compiler of `kind` the workspace has, outside every project tested.
fn compiler(kind: CompilerKind) -> Compiler {
    match kind {
        CompilerKind::Classic => {
            let package = installed().join("node_modules/typescript");
            let package = package.canonicalize().expect("the package exists");
            Compiler::classic(spelled(&package), node())
        }
        CompilerKind::Native => {
            let modules = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../node_modules");
            let platform = match std::env::consts::OS {
                "macos" => "darwin",
                "windows" => "win32",
                other => other,
            };
            let arch = match std::env::consts::ARCH {
                "x86_64" => "x64",
                "aarch64" => "arm64",
                other => other,
            };
            let package = modules.join("typescript").canonicalize();
            let package = package.expect("run `pnpm install` for this case");
            let name = format!("tsc{}", std::env::consts::EXE_SUFFIX);
            let platform = format!("@typescript/typescript-{platform}-{arch}/lib");
            let binary = package.with_file_name(platform).join(name);
            assert!(binary.is_file(), "run `pnpm install` for this case");
            Compiler::native(spelled(&binary))
        }
        other => panic!("the case does not know {other:?}"),
    }
}
