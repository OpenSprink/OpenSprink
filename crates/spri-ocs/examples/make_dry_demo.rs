//! Generate the dry-system demo drawing for the water delivery time.
//!
//! Run with:
//!
//! ```text
//! cargo run --release -p spri-ocs --example make_dry_demo -- <out-dir>
//! ```
//!
//! Writes `demo_dry.dxf` and `demo_dry.dwg` (not calculated), then calculates
//! a copy and runs the delivery time with the automatic open sprinklers, and
//! prints the result as a reference for the same steps in Open CAD Studio.

#![forbid(unsafe_code)]

mod support;

use std::error::Error;
use std::path::PathBuf;

use ocs_plugin_api::host::BuiltinPlugin;

fn main() -> Result<(), Box<dyn Error>> {
    let out_dir = match std::env::args_os().nth(1) {
        Some(path) => PathBuf::from(path),
        None => return Err("usage: make_dry_demo <out-dir>".into()),
    };
    std::fs::create_dir_all(&out_dir)?;
    let host = support::build_dry()?;
    let dxf = out_dir.join("demo_dry.dxf");
    support::write_dxf(&dxf, &host)?;
    println!("wrote {}", dxf.display());
    let dwg = out_dir.join("demo_dry.dwg");
    match support::write_dwg(&dwg, &host) {
        Ok(()) => println!("wrote {}", dwg.display()),
        Err(error) => eprintln!("DWG skipped: {error}"),
    }

    // Reference run on a copy.
    let mut host = host;
    let plugin = spri_ocs::SpriPlugin::new();
    for command in ["SPRI_CALC", "SPRI_DELIVERY_APPLY auto"] {
        host.info.clear();
        plugin.dispatch(&mut host, command);
        if !host.errors.is_empty() {
            return Err(host.errors.join("; ").into());
        }
        for line in &host.info {
            println!("{command}: {line}");
        }
    }
    Ok(())
}
