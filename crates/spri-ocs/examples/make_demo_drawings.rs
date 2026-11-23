//! Generate the three demo drawings (tree, grid, loop).
//!
//! Run with:
//!
//! ```text
//! cargo run --release -p spri-ocs --example make_demo_drawings -- <out-dir>
//! ```
//!
//! The drawings are produced with the plugin's own `SPRI_SETUP` bootstrap and
//! `SPRI_*_APPLY` commands, so layers, blocks, `SPRINKLER_OCS` XDATA stamps and
//! the NOD project record match what a user would create in OCS.

#![forbid(unsafe_code)]

mod support;

use std::error::Error;
use std::path::PathBuf;

use support::HeadlessHost;

/// A demo builder function from the shared support module.
type DrawingBuilder = fn() -> Result<HeadlessHost, String>;

fn main() -> Result<(), Box<dyn Error>> {
    let out_dir = match std::env::args_os().nth(1) {
        Some(path) => PathBuf::from(path),
        None => {
            return Err("usage: make_demo_drawings <out-dir>".into());
        }
    };
    std::fs::create_dir_all(&out_dir)?;

    let drawings: [(&str, DrawingBuilder); 4] = [
        ("tree", support::build_tree),
        ("grid", support::build_grid),
        ("loop", support::build_loop),
        ("symbols", support::build_symbols),
    ];

    for (name, build) in drawings {
        println!("building demo_{name} …");
        let host = build()?;
        let dxf = out_dir.join(format!("demo_{name}.dxf"));
        support::write_dxf(&dxf, &host)?;
        println!("  wrote {}", dxf.display());

        let dwg = out_dir.join(format!("demo_{name}.dwg"));
        match support::write_dwg(&dwg, &host) {
            Ok(()) => println!("  wrote {}", dwg.display()),
            Err(error) => {
                // We want DWG "if the codec supports writing it";
                // a refusal is reported, not fatal.
                eprintln!("  DWG skipped: {error}");
            }
        }
        report_counts(name, &host);
    }
    Ok(())
}

fn report_counts(name: &str, host: &HeadlessHost) {
    let entities = host.doc.entities().count();
    let pipes = host
        .doc
        .entities()
        .filter(|entity| {
            matches!(
                spri_ocs::persist::read_stamp(host, entity.common().handle),
                Ok(Some(spri_ocs::persist::EntityStamp::Pipe(_)))
            )
        })
        .count();
    let sprinklers = host
        .doc
        .entities()
        .filter(|entity| {
            matches!(
                spri_ocs::persist::read_stamp(host, entity.common().handle),
                Ok(Some(spri_ocs::persist::EntityStamp::Emitter(_)))
            )
        })
        .count();
    let project = spri_ocs::persist::load_project(host)
        .ok()
        .flatten()
        .map(|project| format!("{} design area(s)", project.design_areas.len()))
        .unwrap_or_else(|| "no project record".to_string());
    println!(
        "  {name}: {entities} entities, {pipes} pipe segment(s), {sprinklers} sprinkler(s), {project}"
    );
}
