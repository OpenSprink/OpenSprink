//! `SPRI_EXPORT_SPRICALC` end-to-end: gather the drawn tree, write the
//! exchange-file set, and prove the written `Sprink.dat` is readable again.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use std::path::PathBuf;

use ocs_plugin_api::host::BuiltinPlugin;
use spri_io::dat::SprinkDat;

#[test]
fn exports_the_gathered_drawing() {
    let mut host = support::build_tree().expect("tree demo");
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/exchange-export");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(spri_ocs::SpriPlugin::new().dispatch(
        &mut host,
        &format!("SPRI_EXPORT_SPRICALC \"{}\"", dir.display())
    ));
    let bytes = std::fs::read(dir.join("Sprink.dat")).expect("Sprink.dat written");
    let sprink = SprinkDat::parse(&bytes).expect("written Sprink.dat parses");
    assert!(sprink.pipes().count() > 0, "pipes exported");
    assert!(sprink.sprinklers().count() > 0, "sprinklers exported");
    assert!(dir.join("README.txt").is_file(), "README written");
    let _ = std::fs::remove_dir_all(&dir);
}
