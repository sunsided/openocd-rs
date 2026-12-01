//! Puts `memory.x` where the linker finds it: the output directory of the build.

use std::env;
use std::error::Error;
use std::fs;
use std::path::PathBuf;

/// Copies `memory.x` to `OUT_DIR` and adds that directory to the linker search path.
fn main() -> Result<(), Box<dyn Error>> {
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("OUT_DIR is not set")?);

    fs::copy("memory.x", out.join("memory.x"))?;

    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rerun-if-changed=memory.x");
    println!("cargo:rerun-if-changed=build.rs");

    Ok(())
}
