//! Builds the host executable from the pinned Bend compiler output.

use std::{env, io, path::PathBuf};

fn main() -> io::Result<()> {
    let source = "../../contracts/workspace-task/generated.c";
    println!("cargo:rerun-if-changed={source}");
    let target = env::var("CARGO_CFG_TARGET_OS").map_err(io::Error::other)?;
    if matches!(target.as_str(), "linux" | "macos") {
        let output = PathBuf::from(env::var_os("OUT_DIR").ok_or_else(|| {
            io::Error::other("Cargo did not supply the verifier build directory")
        })?)
        .join("task-bend");
        let compiler = cc::Build::new().opt_level(2).try_get_compiler();
        let status = compiler
            .map_err(io::Error::other)?
            .to_command()
            .args([source, "-lm", "-pthread", "-o"])
            .arg(output)
            .status()?;
        if !status.success() {
            return Err(io::Error::other(
                "Could not build the bundled Bend task verifier",
            ));
        }
    }
    Ok(())
}
