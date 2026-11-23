//! Replays one recording through both engines and prints the emitter and node results.
fn main() {
    let path = std::env::args().nth(1).expect("recording path");
    let rec = spri_calc::record::load(std::path::Path::new(&path)).expect("load");
    let opts = rec.options.to_options().expect("profile");
    let old = spri_calc::solve_project(&rec.project, &opts);
    let new = spri_calc::solve_project_engine(&rec.project, &opts);
    for (label, r) in [("old", &old), ("new", &new)] {
        match r {
            Ok(r) => {
                println!(
                    "== {label}: supply {} l/min, warnings {:?}",
                    r.summary.total_supply.l_min(),
                    r.warnings.iter().map(|w| &w.code).collect::<Vec<_>>()
                );
                for (id, e) in &r.emitter {
                    println!(
                        "  emitter {id}: q {} l/min p {} bar conn {}",
                        e.flow.l_min(),
                        e.pressure.bar(),
                        e.connected
                    );
                }
                for (id, n) in &r.node {
                    println!(
                        "  node {id}: p {} bar conn {}",
                        n.pressure.bar(),
                        n.connected
                    );
                }
                for (id, p) in &r.pipe {
                    println!(
                        "  pipe {id}: q {} v {} dpf {}",
                        p.flow.l_min(),
                        p.velocity_m_s,
                        p.friction_loss.bar()
                    );
                }
            }
            Err(e) => println!("== {label}: error {e}"),
        }
    }
}
