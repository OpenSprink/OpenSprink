//! Generate the synthetic benchmark drawings (task BENCHMARK-SYNTH).
//!
//! Every network is drawn through the plugin's own command handlers —
//! `SPRI_SETUP`, `SPRI_PIPE_APPLY`, `SPRI_SPRINKLER_APPLY`,
//! `SPRI_SUPPLY_APPLY`, `SPRI_DESIGNAREA_APPLY` and the project window
//! (`SPRI_PROJECT` → `SPRI_PROJECT_APPLY`) — so layers, blocks,
//! `SPRINKLER_OCS` XDATA stamps, the automatic fittings and the NOD project
//! record are exactly what a user creates. The automatic fittings come from
//! the drawn geometry, as for a user.
//!
//! For every network the example also
//!
//! * stores the hydraulic bore of each pipe as element data (the
//!   Properties "Inner diameter" row), because the two shipped
//!   equivalent-length tables describe different pipe standards for the
//!   bore while their fitting columns agree for DN 20…150;
//! * runs `SPRI_CALC` with the drawing's own calculation method, reads the
//!   required supply pressure and stores the *available* supply as the
//!   network's supply pressure (the pass/fail limit of the benchmark);
//! * runs `SPRI_EXPORT_WINSPRINK <file>` and checks that the export is a
//!   segment-for-segment image of the drawn network (no element merging);
//! * writes the drawing as DXF (and DWG when the codec can).
//!
//! Usage:
//! ```text
//! cargo run --release -p spri-ocs --example make_benchmark_drawings -- \
//!     <drawings-dir> <spr-dir>
//! ```

#![forbid(unsafe_code)]

mod support;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ocs_plugin_api::dialog::{DialogEvent, DialogResponse, DialogValue};
use ocs_plugin_api::host::{BuiltinPlugin, CommandStep};
use spri_ocs::persist::{self, EntityStamp};
use support::HeadlessHost;

// ---------------------------------------------------------------------------
// Design data
// ---------------------------------------------------------------------------

/// Which requirement the run enforces (the two calculation methods).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Method {
    /// Minimum pressure at every sprinkler of the design area.
    MinPressure,
    /// Design density × coverage per sprinkler (the required pressure
    /// follows from it).
    DesignDensity,
}

/// Intended outcome, realised by the available supply pressure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Intent {
    /// Required supply comfortably below the available supply.
    Pass,
    /// Required supply within a few percent below the available supply.
    NarrowPass,
    /// Required supply above the available supply (undersized lines).
    Fail,
}

/// Topology of one network (before the DN sizing).
#[derive(Debug, Clone)]
enum Topology {
    /// Feed riser → main → branches with sprinklers (`riser` m up,
    /// `drop` m down before the branch, 0 = none).
    TreeEnd {
        branches: usize,
        per_branch: usize,
        spacing: f64,
        main_step: f64,
        riser: f64,
        drop: f64,
    },
    /// Feed riser → the middle of the main, branches to both sides.
    TreeCenter {
        branches: usize,
        per_branch: usize,
        spacing: f64,
        main_step: f64,
        riser: f64,
    },
    /// 2–4 cross mains tied together by sprinkler branches.
    Grid {
        mains: usize,
        rows: usize,
        per_gap: usize,
        step_x: f64,
        step_y: f64,
        spacing: f64,
        riser: f64,
    },
    /// Closed ring main with a branch at every ring node.
    Ring {
        sides: usize,
        per_branch: usize,
        sub: bool,
        side: f64,
        spacing: f64,
        riser: f64,
    },
}

/// Which Arbeitsweise the drawing stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Run {
    /// Two passes: the required supply pressure is the result.
    RequiredSupply,
    /// One pass at the drawing's supply pressure.
    GivenSupply,
}

#[derive(Debug, Clone)]
struct Spec {
    id: &'static str,
    file: &'static str,
    system: &'static str,
    method: Method,
    run: Run,
    intent: Intent,
    k: f64,
    p_min: f64,
    coverage_m2: f64,
    density_mm_min: f64,
    topology: Topology,
}

fn specs() -> Vec<Spec> {
    let tree_end = |branches, per_branch, spacing, main_step, riser, drop| Topology::TreeEnd {
        branches,
        per_branch,
        spacing,
        main_step,
        riser,
        drop,
    };
    vec![
        Spec {
            id: "01",
            file: "01_tree_end_riser",
            system: "tree, end-fed",
            method: Method::MinPressure,
            run: Run::RequiredSupply,
            intent: Intent::Pass,
            k: 80.0,
            p_min: 0.5,
            coverage_m2: 0.0,
            density_mm_min: 0.0,
            topology: tree_end(4, 2, 3.0, 6.0, 4.0, 0.0),
        },
        Spec {
            id: "02",
            file: "02_tree_centre",
            system: "tree, centre-fed",
            method: Method::DesignDensity,
            run: Run::RequiredSupply,
            intent: Intent::Pass,
            k: 80.0,
            p_min: 0.5,
            coverage_m2: 9.0,
            density_mm_min: 10.0,
            topology: Topology::TreeCenter {
                branches: 3,
                per_branch: 2,
                spacing: 3.0,
                main_step: 5.0,
                riser: 4.0,
            },
        },
        Spec {
            id: "03",
            file: "03_grid_2_mains",
            system: "gridded, 2 cross mains",
            method: Method::MinPressure,
            run: Run::RequiredSupply,
            intent: Intent::NarrowPass,
            k: 115.0,
            p_min: 0.5,
            coverage_m2: 0.0,
            density_mm_min: 0.0,
            topology: Topology::Grid {
                mains: 2,
                rows: 6,
                per_gap: 1,
                step_x: 12.0,
                step_y: 6.0,
                spacing: 3.0,
                riser: 4.0,
            },
        },
        Spec {
            id: "04",
            file: "04_grid_3_mains",
            system: "gridded, 3 cross mains",
            method: Method::DesignDensity,
            run: Run::RequiredSupply,
            intent: Intent::Fail,
            k: 80.0,
            p_min: 0.5,
            coverage_m2: 12.0,
            density_mm_min: 9.0,
            topology: Topology::Grid {
                mains: 3,
                rows: 3,
                per_gap: 1,
                step_x: 12.0,
                step_y: 6.0,
                spacing: 3.0,
                riser: 3.0,
            },
        },
        Spec {
            id: "05",
            file: "05_ring_8",
            system: "looped, ring main",
            method: Method::MinPressure,
            run: Run::RequiredSupply,
            intent: Intent::NarrowPass,
            k: 80.0,
            p_min: 0.5,
            coverage_m2: 0.0,
            density_mm_min: 0.0,
            topology: Topology::Ring {
                sides: 2,
                per_branch: 1,
                sub: false,
                side: 14.0,
                spacing: 3.0,
                riser: 4.0,
            },
        },
        Spec {
            id: "06",
            file: "06_ring_branches",
            system: "looped, ring with branches",
            method: Method::DesignDensity,
            run: Run::RequiredSupply,
            intent: Intent::Fail,
            k: 115.0,
            p_min: 0.5,
            coverage_m2: 12.0,
            density_mm_min: 12.0,
            topology: Topology::Ring {
                sides: 1,
                per_branch: 2,
                sub: true,
                side: 10.0,
                spacing: 3.0,
                riser: 3.0,
            },
        },
        Spec {
            id: "07",
            file: "07_tree_end_drop",
            system: "tree, end-fed",
            method: Method::MinPressure,
            run: Run::RequiredSupply,
            intent: Intent::Pass,
            k: 80.0,
            p_min: 0.5,
            coverage_m2: 0.0,
            density_mm_min: 0.0,
            topology: tree_end(3, 2, 3.0, 6.0, 0.0, 3.0),
        },
        Spec {
            id: "08",
            file: "08_tree_centre",
            system: "tree, centre-fed",
            method: Method::DesignDensity,
            run: Run::RequiredSupply,
            intent: Intent::Pass,
            k: 80.0,
            p_min: 0.5,
            coverage_m2: 9.0,
            density_mm_min: 10.0,
            topology: Topology::TreeCenter {
                branches: 3,
                per_branch: 2,
                spacing: 3.0,
                main_step: 5.0,
                riser: 4.0,
            },
        },
        Spec {
            id: "09",
            file: "09_grid_4_mains",
            system: "gridded, 4 cross mains",
            method: Method::MinPressure,
            run: Run::RequiredSupply,
            intent: Intent::Pass,
            k: 115.0,
            p_min: 0.5,
            coverage_m2: 0.0,
            density_mm_min: 0.0,
            topology: Topology::Grid {
                mains: 4,
                rows: 2,
                per_gap: 1,
                step_x: 10.0,
                step_y: 6.0,
                spacing: 3.0,
                riser: 4.0,
            },
        },
        Spec {
            id: "10",
            file: "10_tree_end_60",
            system: "tree, end-fed",
            method: Method::MinPressure,
            run: Run::RequiredSupply,
            intent: Intent::Pass,
            k: 80.0,
            p_min: 0.5,
            coverage_m2: 0.0,
            density_mm_min: 0.0,
            topology: tree_end(10, 6, 3.0, 5.0, 5.0, 0.0),
        },
        Spec {
            id: "11",
            file: "11_grid_150",
            system: "gridded, 4 cross mains",
            method: Method::DesignDensity,
            run: Run::RequiredSupply,
            intent: Intent::Pass,
            k: 80.0,
            p_min: 0.5,
            coverage_m2: 12.0,
            density_mm_min: 8.0,
            topology: Topology::Grid {
                mains: 4,
                rows: 10,
                per_gap: 5,
                step_x: 12.0,
                step_y: 5.0,
                spacing: 3.0,
                riser: 5.0,
            },
        },
        Spec {
            id: "12",
            file: "12_ring_64",
            system: "looped, ring main",
            method: Method::MinPressure,
            run: Run::RequiredSupply,
            intent: Intent::Fail,
            k: 80.0,
            p_min: 0.5,
            coverage_m2: 0.0,
            density_mm_min: 0.0,
            topology: Topology::Ring {
                sides: 2,
                per_branch: 8,
                sub: false,
                side: 20.0,
                spacing: 3.0,
                riser: 4.0,
            },
        },
        Spec {
            id: "13",
            file: "13_tree_end_96",
            system: "tree, end-fed",
            method: Method::DesignDensity,
            run: Run::RequiredSupply,
            intent: Intent::Pass,
            k: 80.0,
            p_min: 0.5,
            coverage_m2: 12.0,
            density_mm_min: 10.0,
            topology: tree_end(8, 12, 3.0, 5.0, 6.0, 0.0),
        },
        Spec {
            id: "14",
            file: "14_tree_centre_128",
            system: "tree, centre-fed",
            method: Method::MinPressure,
            run: Run::RequiredSupply,
            intent: Intent::NarrowPass,
            k: 80.0,
            p_min: 0.5,
            coverage_m2: 0.0,
            density_mm_min: 0.0,
            topology: Topology::TreeCenter {
                branches: 8,
                per_branch: 8,
                spacing: 3.0,
                main_step: 5.0,
                riser: 5.0,
            },
        },
        Spec {
            id: "15",
            file: "15_grid_144",
            system: "gridded, 3 cross mains",
            method: Method::MinPressure,
            run: Run::RequiredSupply,
            intent: Intent::Pass,
            k: 115.0,
            p_min: 0.5,
            coverage_m2: 0.0,
            density_mm_min: 0.0,
            topology: Topology::Grid {
                mains: 3,
                rows: 12,
                per_gap: 6,
                step_x: 14.0,
                step_y: 5.0,
                spacing: 3.0,
                riser: 5.0,
            },
        },
        Spec {
            id: "16",
            file: "16_grid_144_density",
            system: "gridded, 4 cross mains",
            method: Method::DesignDensity,
            run: Run::RequiredSupply,
            intent: Intent::Fail,
            k: 80.0,
            p_min: 0.5,
            coverage_m2: 12.0,
            density_mm_min: 12.0,
            topology: Topology::Grid {
                mains: 4,
                rows: 8,
                per_gap: 6,
                step_x: 12.0,
                step_y: 5.0,
                spacing: 3.0,
                riser: 5.0,
            },
        },
        Spec {
            id: "17",
            file: "17_ring_sub_128",
            system: "looped, ring with branches",
            method: Method::MinPressure,
            run: Run::RequiredSupply,
            intent: Intent::Pass,
            k: 80.0,
            p_min: 0.5,
            coverage_m2: 0.0,
            density_mm_min: 0.0,
            topology: Topology::Ring {
                sides: 2,
                per_branch: 8,
                sub: true,
                side: 20.0,
                spacing: 3.0,
                riser: 4.0,
            },
        },
        Spec {
            id: "18",
            file: "18_tree_end_120_risers",
            system: "tree, end-fed, risers",
            method: Method::DesignDensity,
            run: Run::RequiredSupply,
            intent: Intent::NarrowPass,
            k: 115.0,
            p_min: 0.5,
            coverage_m2: 12.0,
            density_mm_min: 10.0,
            topology: tree_end(8, 15, 3.0, 5.0, 6.0, 3.0),
        },
        Spec {
            id: "19",
            file: "19_grid_100",
            system: "gridded, 2 cross mains",
            method: Method::MinPressure,
            run: Run::RequiredSupply,
            intent: Intent::Pass,
            k: 80.0,
            p_min: 0.5,
            coverage_m2: 0.0,
            density_mm_min: 0.0,
            topology: Topology::Grid {
                mains: 2,
                rows: 20,
                per_gap: 5,
                step_x: 16.0,
                step_y: 5.0,
                spacing: 3.0,
                riser: 5.0,
            },
        },
        Spec {
            id: "20",
            file: "20_ring_128_density",
            system: "looped, ring main",
            method: Method::DesignDensity,
            run: Run::RequiredSupply,
            intent: Intent::Fail,
            k: 80.0,
            p_min: 0.5,
            coverage_m2: 12.0,
            density_mm_min: 9.0,
            topology: Topology::Ring {
                sides: 4,
                per_branch: 8,
                sub: false,
                side: 18.0,
                spacing: 3.0,
                riser: 5.0,
            },
        },
        Spec {
            id: "21",
            file: "21_tree_end_12",
            system: "tree, end-fed",
            method: Method::MinPressure,
            run: Run::RequiredSupply,
            intent: Intent::Pass,
            k: 80.0,
            p_min: 0.5,
            coverage_m2: 0.0,
            density_mm_min: 0.0,
            topology: tree_end(3, 4, 3.0, 6.0, 4.0, 0.0),
        },
        Spec {
            id: "22",
            file: "22_grid_24_density",
            system: "gridded, 3 cross mains",
            method: Method::DesignDensity,
            run: Run::RequiredSupply,
            intent: Intent::Pass,
            k: 80.0,
            p_min: 0.5,
            coverage_m2: 9.0,
            density_mm_min: 12.0,
            topology: Topology::Grid {
                mains: 3,
                rows: 4,
                per_gap: 3,
                step_x: 12.0,
                step_y: 6.0,
                spacing: 3.0,
                riser: 4.0,
            },
        },
        // --- given supply pressure (Arbeitsweise "Druck am Einspeisepunkt") ---
        Spec {
            id: "23",
            file: "23_tree_end_given_pass",
            system: "tree, end-fed, given supply",
            method: Method::MinPressure,
            run: Run::GivenSupply,
            intent: Intent::Pass,
            k: 80.0,
            p_min: 0.5,
            coverage_m2: 0.0,
            density_mm_min: 0.0,
            topology: tree_end(5, 2, 3.0, 6.0, 4.0, 0.0),
        },
        Spec {
            id: "24",
            file: "24_grid_given_narrow",
            system: "gridded, 3 cross mains, given supply",
            method: Method::DesignDensity,
            run: Run::GivenSupply,
            intent: Intent::NarrowPass,
            k: 80.0,
            p_min: 0.5,
            coverage_m2: 12.0,
            density_mm_min: 9.0,
            topology: Topology::Grid {
                mains: 3,
                rows: 3,
                per_gap: 2,
                step_x: 12.0,
                step_y: 6.0,
                spacing: 3.0,
                riser: 4.0,
            },
        },
        Spec {
            id: "25",
            file: "25_ring_given_fail",
            system: "looped, ring main, given supply",
            method: Method::MinPressure,
            run: Run::GivenSupply,
            intent: Intent::Fail,
            k: 80.0,
            p_min: 0.5,
            coverage_m2: 0.0,
            density_mm_min: 0.0,
            topology: Topology::Ring {
                sides: 2,
                per_branch: 5,
                sub: false,
                side: 16.0,
                spacing: 3.0,
                riser: 4.0,
            },
        },
    ]
}

impl Spec {
    fn method_label(&self) -> &'static str {
        match self.method {
            Method::MinPressure => "minimum-pressure",
            Method::DesignDensity => "design-density",
        }
    }

    /// Nominal discharge of one sprinkler of this design, l/min (used only
    /// to size the pipes).
    /// Coverage (m²) and design density (mm/min) stored on every sprinkler.
    ///
    /// Method A asks for the *minimum pressure*: the density demand is set
    /// equal to the K-law demand `K·√p_min`, so the required discharge — and
    /// with it the required pressure — is exactly the sprinkler's minimum
    /// pressure. Method B asks for the design density, which then exceeds the
    /// K-law demand and drives the required pressure above `p_min`.
    fn requirement(&self) -> (f64, f64) {
        match self.method {
            Method::MinPressure => {
                const COVERAGE_M2: f64 = 9.0;
                (COVERAGE_M2, self.k * self.p_min.sqrt() / COVERAGE_M2)
            }
            Method::DesignDensity => (self.coverage_m2, self.density_mm_min),
        }
    }

    fn nominal_flow(&self) -> f64 {
        let by_pressure = self.k * self.p_min.sqrt();
        let (coverage, density) = self.requirement();
        let by_density = coverage * density;
        1.6 * by_pressure.max(by_density)
    }
}

// ---------------------------------------------------------------------------
// Nominal sizes
// ---------------------------------------------------------------------------

/// Nominal sizes the benchmark draws with. DN 32 is the smallest: below it the
/// shipped tables differ in the last tenth of a millimetre (DN 20/25:
/// 21.7/27.3 mm here, 21.6/27.2 mm there), and the benchmark compares the
/// calculation, not the pipe data.
const DN_LADDER: [i32; 10] = [32, 40, 50, 65, 80, 100, 125, 150, 200, 250];

/// Smallest DN whose bore keeps the velocity at or below `DESIGN_VELOCITY`,
/// using Open Sprink's own default pipe table.
fn pick_dn(flow_l_min: f64) -> i32 {
    const DESIGN_VELOCITY: f64 = 4.0;
    let flow = flow_l_min.abs().max(1.0);
    DN_LADDER
        .iter()
        .copied()
        .find(|dn| {
            spri_catalog::seamless_inner_diameter_mm(*dn)
                .map(|bore| 21.22065848840076 * flow / (bore * bore) <= DESIGN_VELOCITY)
                .unwrap_or(false)
        })
        .unwrap_or(250)
}

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

/// One drawn pipe: two node indices, a legacy role letter and a DN.
#[derive(Debug, Clone)]
struct Pipe {
    from: usize,
    to: usize,
    role: char,
    dn: i32,
}

/// Node coordinates, pipes and sprinkler nodes of one network.
#[derive(Debug, Default)]
struct Layout {
    nodes: Vec<[f64; 3]>,
    pipes: Vec<Pipe>,
    sprinklers: Vec<usize>,
    supply: Option<usize>,
}

impl Layout {
    fn node(&mut self, point: [f64; 3]) -> usize {
        self.nodes.push(point);
        self.nodes.len() - 1
    }

    fn pipe(&mut self, from: usize, to: usize, role: char) -> usize {
        self.pipes.push(Pipe {
            from,
            to,
            role,
            dn: 0,
        });
        self.pipes.len() - 1
    }

    fn sprinkler(&mut self, node: usize) {
        self.sprinklers.push(node);
    }

    /// Assigns every pipe a DN from the sprinkler count behind it
    /// (breadth-first tree from the supply; a loop-closing pipe takes the
    /// larger of its two ends), at least `min_main_dn` for the lines that
    /// carry a 90° bend (the screwed/welded elbow column is a joint-size
    /// decision: DN ≤ 50 would be exported as the other column).
    fn size(&mut self, q_each: f64, min_main_dn: i32) {
        let supply = self.supply.expect("supply node");
        let mut adjacency: Vec<Vec<(usize, usize)>> = vec![Vec::new(); self.nodes.len()];
        for (index, pipe) in self.pipes.iter().enumerate() {
            adjacency[pipe.from].push((index, pipe.to));
            adjacency[pipe.to].push((index, pipe.from));
        }
        let mut parent: Vec<Option<(usize, usize)>> = vec![None; self.nodes.len()];
        let mut seen = vec![false; self.nodes.len()];
        seen[supply] = true;
        let mut queue = vec![supply];
        let mut order = Vec::new();
        while let Some(node) = queue.pop() {
            order.push(node);
            for &(index, other) in &adjacency[node] {
                if !seen[other] {
                    seen[other] = true;
                    parent[other] = Some((index, node));
                    queue.push(other);
                }
            }
        }
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); self.nodes.len()];
        for (node, entry) in parent.iter().enumerate() {
            if let Some((_, up)) = entry {
                children[*up].push(node);
            }
        }
        let mut count = vec![0.0f64; self.nodes.len()];
        for &node in order.iter().rev() {
            let mut total = if self.sprinklers.contains(&node) {
                1.0
            } else {
                0.0
            };
            for &child in &children[node] {
                total += count[child];
            }
            count[node] = total;
        }
        for (index, pipe) in self.pipes.iter_mut().enumerate() {
            let a = count[pipe.from];
            let b = count[pipe.to];
            let downstream = match parent[pipe.to] {
                Some((owner, _)) if owner == index => b,
                _ => match parent[pipe.from] {
                    Some((owner, _)) if owner == index => a,
                    _ => a.max(b),
                },
            };
            let mut dn = pick_dn((downstream + 1.0) * q_each);
            if pipe.role != 'R' && dn < min_main_dn {
                dn = min_main_dn;
            }
            pipe.dn = dn;
        }
    }
}

// ---------------------------------------------------------------------------
// Topologies
// ---------------------------------------------------------------------------

fn build(spec: &Spec) -> Layout {
    let mut layout = Layout::default();
    match &spec.topology {
        Topology::TreeEnd {
            branches,
            per_branch,
            spacing,
            main_step,
            riser,
            drop,
        } => tree_end(
            &mut layout,
            *branches,
            *per_branch,
            *spacing,
            *main_step,
            *riser,
            *drop,
        ),
        Topology::TreeCenter {
            branches,
            per_branch,
            spacing,
            main_step,
            riser,
        } => tree_center(
            &mut layout,
            *branches,
            *per_branch,
            *spacing,
            *main_step,
            *riser,
        ),
        Topology::Grid {
            mains,
            rows,
            per_gap,
            step_x,
            step_y,
            spacing,
            riser,
        } => grid(
            &mut layout,
            *mains,
            *rows,
            *per_gap,
            *step_x,
            *step_y,
            *spacing,
            *riser,
        ),
        Topology::Ring {
            sides,
            per_branch,
            sub,
            side,
            spacing,
            riser,
        } => {
            // The square must keep the outward branches (and the secondary
            // chain of a "ring with branches") apart: one ring segment has to
            // be longer than the secondary chain.
            let secondary = if *sub {
                ((*per_branch / 2).max(1) as f64) * spacing
            } else {
                0.0
            };
            let safe = (secondary * *sides as f64 + 6.0).max(*side);
            ring(
                &mut layout,
                *sides,
                *per_branch,
                *sub,
                safe,
                *spacing,
                *riser,
            )
        }
    }
    layout
}

/// Feed riser → main along +x, one branch per main node.
fn tree_end(
    layout: &mut Layout,
    branches: usize,
    per_branch: usize,
    spacing: f64,
    main_step: f64,
    riser: f64,
    drop: f64,
) {
    let supply = layout.node([0.0, 0.0, -riser]);
    layout.supply = Some(supply);
    let mut head = supply;
    if riser > 0.0 {
        let top = layout.node([0.0, 0.0, 0.0]);
        layout.pipe(supply, top, 'F');
        head = top;
    }
    let mut previous = head;
    for index in 1..=branches {
        let node = layout.node([f64::from(index as u32) * main_step, 0.0, 0.0]);
        layout.pipe(previous, node, 'H');
        let (start, z) = if drop > 0.0 {
            let low = layout.node([f64::from(index as u32) * main_step, 0.0, -drop]);
            layout.pipe(node, low, 'F');
            (low, -drop)
        } else {
            (node, 0.0)
        };
        branch(layout, start, per_branch, spacing, z, [0.0, 1.0, 0.0]);
        previous = node;
    }
}

/// Feed riser → the middle of the main; branches to both sides.
fn tree_center(
    layout: &mut Layout,
    branches: usize,
    per_branch: usize,
    spacing: f64,
    main_step: f64,
    riser: f64,
) {
    let supply = layout.node([0.0, 0.0, -riser]);
    layout.supply = Some(supply);
    let mut centre = supply;
    if riser > 0.0 {
        let top = layout.node([0.0, 0.0, 0.0]);
        layout.pipe(supply, top, 'F');
        centre = top;
    }
    for sign in [-1.0, 1.0] {
        let mut previous = centre;
        for index in 1..=branches {
            let node = layout.node([sign * f64::from(index as u32) * main_step, 0.0, 0.0]);
            layout.pipe(previous, node, 'H');
            branch(layout, node, per_branch, spacing, 0.0, [0.0, 1.0, 0.0]);
            previous = node;
        }
    }
}

/// Cross mains along +y, sprinkler branches along +x between them.
#[allow(clippy::too_many_arguments, clippy::needless_range_loop)]
fn grid(
    layout: &mut Layout,
    mains: usize,
    rows: usize,
    per_gap: usize,
    step_x: f64,
    step_y: f64,
    spacing: f64,
    riser: f64,
) {
    // The feed comes in from outside the grid: a riser (or a short stub)
    // lands beside cross main 0, so no pipe has zero length.
    const FEED: f64 = 6.0;
    let supply = layout.node([-FEED, 0.0, -riser]);
    layout.supply = Some(supply);
    let mut head = supply;
    if riser > 0.0 {
        let top = layout.node([-FEED, 0.0, 0.0]);
        layout.pipe(supply, top, 'F');
        head = top;
    }
    // Cross mains: main 0 starts at the feed head, the others at row 0.
    let mut columns: Vec<Vec<usize>> = Vec::with_capacity(mains);
    for main in 0..mains {
        let x = f64::from(main as u32) * step_x;
        let mut column = Vec::with_capacity(rows);
        for row in 0..rows {
            let y = f64::from(row as u32) * step_y;
            column.push(layout.node([x, y, 0.0]));
        }
        columns.push(column);
    }
    // Feed head → main 0 row 0 (a bore change keeps it a separate element).
    layout.pipe(head, columns[0][0], 'H');
    for (main, column) in columns.iter().enumerate() {
        let role = if main == 0 { 'H' } else { 'V' };
        for row in 1..rows {
            layout.pipe(column[row - 1], column[row], role);
        }
    }
    // Sprinkler branches between neighbouring cross mains.
    for row in 0..rows {
        for main in 0..mains - 1 {
            let from = columns[main][row];
            let to = columns[main + 1][row];
            gap(layout, from, to, per_gap, spacing, step_x);
        }
    }
}

/// A straight branch with `per` sprinklers from `from` towards `to`.
///
/// `spacing` is the distance between the first sprinkler and `from`; the
/// remaining sprinklers are spread over the rest of the run.
fn gap(layout: &mut Layout, from: usize, to: usize, per: usize, spacing: f64, span: f64) {
    if per == 0 {
        layout.pipe(from, to, 'R');
        return;
    }
    let a = layout.nodes[from];
    let b = layout.nodes[to];
    let mut previous = from;
    for index in 1..=per {
        let along = spacing + (span - spacing) * (index as f64 - 1.0) / (per as f64).max(1.0);
        let t = (along / span).clamp(0.0, 1.0);
        let node = layout.node([
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
        ]);
        layout.pipe(previous, node, 'R');
        layout.sprinkler(node);
        previous = node;
    }
    layout.pipe(previous, to, 'R');
}

/// A branch leaving `from` in `direction`, `per` sprinklers along it.
fn branch(layout: &mut Layout, from: usize, per: usize, spacing: f64, z: f64, direction: [f64; 3]) {
    let start = layout.nodes[from];
    let mut previous = from;
    for index in 1..=per {
        let along = spacing * index as f64;
        let node = layout.node([
            start[0] + direction[0] * along,
            start[1] + direction[1] * along,
            z,
        ]);
        layout.pipe(previous, node, 'R');
        layout.sprinkler(node);
        previous = node;
    }
}

/// Closed ring around a `sides × sides` square with a branch at every ring
/// node except the feed node.
fn ring(
    layout: &mut Layout,
    sides: usize,
    per_branch: usize,
    sub: bool,
    side: f64,
    spacing: f64,
    riser: f64,
) {
    // Node positions: `sides` segments per side, corners included.
    let step = side / sides as f64;
    let mut points: Vec<[f64; 3]> = Vec::new();
    for index in 0..sides {
        points.push([index as f64 * step, 0.0, 0.0]);
    }
    for index in 0..sides {
        points.push([side, index as f64 * step, 0.0]);
    }
    for index in 0..sides {
        points.push([side - index as f64 * step, side, 0.0]);
    }
    for index in 0..sides {
        points.push([0.0, side - index as f64 * step, 0.0]);
    }
    let mut nodes = Vec::with_capacity(points.len());
    for point in points {
        nodes.push(layout.node(point));
    }
    if riser > 0.0 {
        let supply = layout.node([0.0, 0.0, -riser]);
        layout.supply = Some(supply);
        layout.pipe(supply, nodes[0], 'F');
    } else {
        layout.supply = Some(nodes[0]);
    }
    for index in 0..nodes.len() {
        layout.pipe(nodes[index], nodes[(index + 1) % nodes.len()], 'V');
    }
    // A branch at every ring node but the feed node (that one is the root of
    // the export when there is no riser, and an element that is exported
    // reversed must not carry sprinklers). Branches point **outward**: one
    // quadrant per side, so no two branches can collide.
    for &node in nodes.iter().skip(1) {
        let point = layout.nodes[node];
        let mut outward = [point[0] - side / 2.0, point[1] - side / 2.0, 0.0];
        let length = (outward[0] * outward[0] + outward[1] * outward[1]).sqrt();
        if length < 1e-9 {
            outward = [1.0, 0.0, 0.0];
        } else {
            outward[0] /= length;
            outward[1] /= length;
        }
        if sub {
            // primary chain, a tee in the middle, the rest of the primary,
            // and a secondary chain off the tee (perpendicular)
            let half = (per_branch / 2).max(1);
            let rest = per_branch.saturating_sub(half);
            let mut previous = node;
            let mut along = 0.0;
            for _ in 0..half {
                along += spacing;
                let next = layout.node([
                    point[0] + outward[0] * along,
                    point[1] + outward[1] * along,
                    0.0,
                ]);
                layout.pipe(previous, next, 'R');
                layout.sprinkler(next);
                previous = next;
            }
            along += spacing;
            let tee = layout.node([
                point[0] + outward[0] * along,
                point[1] + outward[1] * along,
                0.0,
            ]);
            layout.pipe(previous, tee, 'R');
            let mut previous = tee;
            for _ in 0..rest {
                along += spacing;
                let next = layout.node([
                    point[0] + outward[0] * along,
                    point[1] + outward[1] * along,
                    0.0,
                ]);
                layout.pipe(previous, next, 'R');
                layout.sprinkler(next);
                previous = next;
            }
            let side_dir = [-outward[1], outward[0], 0.0];
            let tee_point = layout.nodes[tee];
            let mut previous = tee;
            let mut side_along = 0.0;
            for _ in 0..half {
                side_along += spacing;
                let next = layout.node([
                    tee_point[0] + side_dir[0] * side_along,
                    tee_point[1] + side_dir[1] * side_along,
                    0.0,
                ]);
                layout.pipe(previous, next, 'R');
                layout.sprinkler(next);
                previous = next;
            }
        } else if per_branch == 0 {
            // A ring main: one sprinkler directly on every ring node.
            layout.sprinkler(node);
        } else {
            branch(layout, node, per_branch, spacing, 0.0, outward);
        }
    }
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

fn dispatch(host: &mut HeadlessHost, command: &str) -> Result<(), String> {
    let before = host.errors.len();
    if !spri_ocs::SpriPlugin::new().dispatch(host, command) {
        return Err(format!("unhandled plugin command {command:?}"));
    }
    if host.errors.len() > before {
        return Err(format!("{command}: {}", host.errors[before..].join("; ")));
    }
    Ok(())
}

fn point_text(point: [f64; 3]) -> String {
    format!("{:.6},{:.6},{:.6}", point[0], point[1], point[2])
}

/// Draw one network: setup, pipes, sprinklers, supply, design area, then
/// the project window (calculation method + design inputs).
fn draw(spec: &Spec, layout: &Layout) -> Result<HeadlessHost, String> {
    let mut host = HeadlessHost::new();
    // The same bootstrap the demo drawings use (`SPRI_SETUP`'s handler).
    spri_ocs::setup::bootstrap(&mut host).map_err(|error| format!("SPRI_SETUP: {error}"))?;
    for pipe in &layout.pipes {
        let command = format!(
            // The grooved EN 10220 thin-wall series: the same published data as
            // the project's equivalent-length table choice (EN 10220 normal
            // wall), which is what the reference program used.
            "SPRI_PIPE_APPLY {}|{}|en10217|{}|{}",
            pipe.role,
            pipe.dn,
            point_text(layout.nodes[pipe.from]),
            point_text(layout.nodes[pipe.to]),
        );
        dispatch(&mut host, &command)?;
    }
    let mut sprinkler_handles = Vec::with_capacity(layout.sprinklers.len());
    for &node in &layout.sprinklers {
        let (coverage, density) = spec.requirement();
        let command = format!(
            "SPRI_SPRINKLER_APPLY {}|0.5|{}|1|pendant|0|25|{}|{}|{}",
            spec.k,
            spec.p_min,
            coverage,
            density,
            point_text(layout.nodes[node]),
        );
        dispatch(&mut host, &command)?;
        sprinkler_handles.push(sprinkler_handle(&host, layout.nodes[node])?);
    }
    let supply_point = layout.nodes[layout.supply.expect("supply")];
    dispatch(
        &mut host,
        &format!("SPRI_SUPPLY_APPLY 5.000000|{}", point_text(supply_point)),
    )?;
    let list = sprinkler_handles
        .iter()
        .map(|handle| handle.value().to_string())
        .collect::<Vec<_>>()
        .join(",");
    dispatch(&mut host, &format!("SPRI_DESIGNAREA_APPLY 1|{list}"))?;
    apply_project_settings(&mut host, spec, true)?;
    Ok(host)
}

fn sprinkler_handle(
    host: &HeadlessHost,
    point: [f64; 3],
) -> Result<ocs_plugin_api::host::Handle, String> {
    support::sprinkler_handle_at(host, point)
        .ok_or_else(|| format!("no sprinkler insert at {}", point_text(point)))
}

/// Open the project window, switch to the design-basis page and apply it:
/// the calculation method (`Berechnungsart`) plus the design inputs the
/// dialog checks. This is the real `SPRI_PROJECT` → `SPRI_PROJECT_APPLY`
/// path a user drives.
fn apply_project_settings(
    host: &mut HeadlessHost,
    spec: &Spec,
    worst_sprinkler: bool,
) -> Result<(), String> {
    dispatch(host, "SPRI_PROJECT")?;
    let mut window = host
        .interactive
        .take()
        .ok_or_else(|| "SPRI_PROJECT opened no window".to_string())?;
    let response = window.on_dialog_action(DialogEvent {
        control_id: "page_basis".to_string(),
        action: "click".to_string(),
        value: None,
        current_values: HashMap::new(),
    });
    if matches!(response, ocs_plugin_api::dialog::DialogActionResponse::None) {
        return Err("the project window refused the design-basis page (header rules)".to_string());
    }
    let mut values: HashMap<String, DialogValue> = HashMap::new();
    values.insert(
        "design_density_mm_min".to_string(),
        DialogValue::Number(5.0),
    );
    values.insert("design_area_m2".to_string(), DialogValue::Number(200.0));
    values.insert("design_duration_min".to_string(), DialogValue::Number(60.0));
    values.insert("hose_allowance_l_min".to_string(), DialogValue::Number(0.0));
    // `Berechnungsart`: 0 = one pass at the given supply, 1 = two passes
    // (worst sprinkler → required supply pressure). The benchmark's
    // required-supply runs store 1.
    values.insert(
        "calculation_mode".to_string(),
        DialogValue::Choice {
            index: usize::from(worst_sprinkler),
            text: String::new(),
        },
    );
    // The project's equivalent-length table choice. Index 0 is "keep the
    // current table"; the open table "VdS CEA 4001 ... steel welded" (the one
    // the reference program used for these broadcasts) follows the built-in
    // ones in the list.
    let table_index = (1..=64)
        .find(|index| {
            spri_ocs::features::aequival_manager::project_table_key(*index).as_deref()
                == Some("o-vds_cea4001_welded")
        })
        .ok_or_else(|| {
            "the steel-welded equivalent-length table is not in the library".to_string()
        })?;
    values.insert(
        "equivalent_table".to_string(),
        DialogValue::Choice {
            index: table_index,
            text: String::new(),
        },
    );
    let step = window.on_dialog_response(DialogResponse::Submitted(values));
    host.interactive = None;
    match step {
        CommandStep::Dispatch(line) => dispatch(host, &spri_ocs::command_line::decode(&line)),
        CommandStep::Done => Ok(()),
        other => Err(format!("project window finished with {other:?}")),
    }
    .map_err(|error| format!("{error} (method {})", spec.method_label()))
}

/// Pressure the supply node carries after a two-pass (worst sprinkler)
/// `SPRI_CALC`: the required supply pressure of the network.
fn required_supply_bar(host: &mut HeadlessHost) -> Result<f64, String> {
    dispatch(host, "SPRI_CALC")?;
    let project = persist::load_project(host)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "no project record".to_string())?;
    let results = project
        .results
        .as_ref()
        .ok_or_else(|| "SPRI_CALC stored no results".to_string())?;
    if !results.summary.converged {
        return Err("the solver did not converge".to_string());
    }
    let supply = project
        .network
        .supplies
        .values()
        .next()
        .ok_or_else(|| "no supply".to_string())?;
    results
        .node
        .get(&supply.node)
        .map(|node| node.pressure.bar())
        .ok_or_else(|| "no result for the supply node".to_string())
}

/// Store the available supply pressure in the supply symbol's stamp.
fn set_available_supply(host: &mut HeadlessHost, bar: f64) -> Result<(), String> {
    let found = persist::find_stamped_entities(host).map_err(|error| error.to_string())?;
    for item in found {
        if let EntityStamp::Supply(mut stamp) = item.stamp {
            stamp.extra.insert("p".to_string(), format!("{bar:.6}"));
            stamp.extra.remove("unset");
            return persist::write_stamp(host, item.handle, &EntityStamp::Supply(stamp))
                .map_err(|error| error.to_string());
        }
    }
    Err("no supply stamp found".to_string())
}

// ---------------------------------------------------------------------------
// Export check
// ---------------------------------------------------------------------------

/// Runs the plugin's own `.SPR` export and checks that it is a
/// segment-for-segment image of the drawn network: every exported segment
/// longer than the 1 mm separator must correspond to exactly one drawn pipe
/// (same DN and same length), so no two drawn pipes merged into one element.
fn check_export(host: &mut HeadlessHost, path: &Path) -> Result<(), String> {
    dispatch(host, &format!("SPRI_EXPORT_WINSPRINK {}", path.display()))?;
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    let file = spri_io::spr::read_bytes(&bytes).map_err(|error| error.to_string())?;
    let imported =
        spri_io::import::spr::spr_to_project(&file, 0).map_err(|error| error.to_string())?;
    let project = persist::load_project(host)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "no project record".to_string())?;
    let mut drawn: Vec<(i32, u64)> = project
        .network
        .pipes
        .values()
        .map(|pipe| (pipe.nominal_dn, pipe.length.m().to_bits()))
        .collect();
    drawn.sort();
    let mut segments: Vec<(i32, u64)> = imported
        .project
        .network
        .pipes
        .values()
        .filter(|pipe| pipe.length.m() > 0.002)
        .map(|pipe| (pipe.nominal_dn, pipe.length.m().to_bits()))
        .collect();
    segments.sort();
    if drawn != segments {
        let missing: Vec<String> = drawn
            .iter()
            .filter(|entry| !segments.contains(entry))
            .take(5)
            .map(|(dn, bits)| format!("DN{dn} {:.3} m", f64::from_bits(*bits)))
            .collect();
        let extra: Vec<String> = segments
            .iter()
            .filter(|entry| !drawn.contains(entry))
            .take(5)
            .map(|(dn, bits)| format!("DN{dn} {:.3} m", f64::from_bits(*bits)))
            .collect();
        return Err(format!(
            "the export merges or splits pipes: {} drawn vs {} exported (missing: {}; extra: {})",
            drawn.len(),
            segments.len(),
            missing.join(", "),
            extra.join(", ")
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// main
// ---------------------------------------------------------------------------

fn main() {
    let mut args = std::env::args().skip(1);
    let drawings = PathBuf::from(
        args.next()
            .unwrap_or_else(|| "spri/benchmarks/drawings".to_string()),
    );
    let spr_dir = PathBuf::from(args.next().unwrap_or_else(|| "benchmark-spr".to_string()));
    std::fs::create_dir_all(&drawings).expect("create drawings dir");
    std::fs::create_dir_all(&spr_dir).expect("create .SPR dir");

    let only: Option<String> = args.next();
    let mut rows: Vec<String> = Vec::new();
    let mut design: Vec<serde_json::Value> = Vec::new();
    for spec in specs() {
        if only.as_deref().is_some_and(|id| id != spec.id) {
            continue;
        }
        let dxf = drawings.join(format!("{}.dxf", spec.file));
        let mut built = None;
        let mut last_error = String::new();
        // A network whose lines are too small needs a higher supply
        // pressure than the starting pressure the reference program's
        // two-pass run uses; grow one DN step and draw again.
        for attempt in 0..4 {
            let mut layout = build(&spec);
            layout.size(spec.nominal_flow(), 65);
            if attempt > 0 {
                for pipe in &mut layout.pipes {
                    let index = DN_LADDER.iter().position(|dn| *dn == pipe.dn).unwrap_or(0);
                    pipe.dn = DN_LADDER[(index + 1).min(DN_LADDER.len() - 1)];
                }
            }
            match prepare(&spec, &layout, &dxf) {
                Ok((host, required)) => {
                    if required <= 5.2 || attempt == 3 {
                        built = Some((host, layout, required));
                        break;
                    }
                    last_error = format!(
                        "required supply {:.3} bar above the 5.20 bar budget (attempt {attempt})",
                        required
                    );
                }
                Err(error) => {
                    last_error = error;
                    break;
                }
            }
        }
        let (mut host, layout, required) =
            built.unwrap_or_else(|| panic!("{}: {last_error}", spec.id));

        // The available supply is the benchmark's pass/fail limit.
        let available = match spec.intent {
            Intent::Pass => required * 1.25,
            Intent::NarrowPass => {
                if spec.run == Run::GivenSupply {
                    // The reference program reports a shortfall only above its
                    // own tolerance; keep the margin clear of it.
                    required * 1.05
                } else {
                    required * 1.02
                }
            }
            Intent::Fail => required * 0.90,
        };
        set_available_supply(&mut host, available).expect("available supply");
        match spec.run {
            Run::RequiredSupply => {
                required_supply_bar(&mut host).expect("final SPRI_CALC");
            }
            Run::GivenSupply => {
                // Store the given-supply Arbeitsweise and solve at the
                // available supply.
                apply_project_settings(&mut host, &spec, false).expect("given-supply settings");
                dispatch(&mut host, "SPRI_CALC").expect("given-supply SPRI_CALC");
            }
        }

        let spr = spr_dir.join(format!("{}.SPR", spec.id));
        check_export(&mut host, &spr).expect("export check");

        support::write_dxf(&dxf, &host).expect("write DXF");
        match support::write_dwg(&drawings.join(format!("{}.dwg", spec.file)), &host) {
            Ok(()) => {}
            Err(error) => println!("  {} DWG skipped: {error}", spec.id),
        }

        println!(
            "{id}: {sprinklers} sprinklers, {pipes} pipes, DN≤{max_dn}, required {required:.3} bar, \
             available {available:.3} bar ({intent})",
            id = spec.id,
            sprinklers = layout.sprinklers.len(),
            pipes = layout.pipes.len(),
            max_dn = layout.pipes.iter().map(|pipe| pipe.dn).max().unwrap_or(0),
            intent = match spec.intent {
                Intent::Pass => "pass",
                Intent::NarrowPass => "pass, narrow",
                Intent::Fail => "fail",
            },
        );
        design.push(serde_json::json!({
            "id": spec.id,
            "file": spec.file,
            "system": spec.system,
            "sprinklers": layout.sprinklers.len(),
            "method": spec.method_label(),
            "run": match spec.run {
                Run::RequiredSupply => "required-supply",
                Run::GivenSupply => "given-supply",
            },
            "intent": match spec.intent {
                Intent::Pass => "pass",
                Intent::NarrowPass => "pass (narrow)",
                Intent::Fail => "fail",
            },
            "required_bar": required,
            "available_bar": available,
        }));
        rows.push(format!(
            "| {} | {} | {} | {} | {} | {:.3} | {:.3} |",
            spec.id,
            spec.system,
            layout.sprinklers.len(),
            spec.method_label(),
            match spec.intent {
                Intent::Pass => "pass",
                Intent::NarrowPass => "pass (narrow)",
                Intent::Fail => "fail",
            },
            required,
            available
        ));
    }
    let design_path = drawings.parent().unwrap_or(&drawings).join("design.json");
    std::fs::write(
        &design_path,
        serde_json::to_string_pretty(&design).expect("design json") + "\n",
    )
    .expect("write design.json");
    println!();
    println!("| id | system | sprinklers | method | outcome | required [bar] | available [bar] |");
    println!("|---|---|---:|---|---|---:|---:|");
    for row in rows {
        println!("{row}");
    }
}

/// Draw the network, select the project's equivalent-length table and return
/// the host plus the required supply pressure.
///
/// The reference program calculated these networks with the published VdS
/// table "steel welded, EN 10255 (<=DN25) / EN 10220 (>DN32)". A user selects
/// it with the project's table choice, which the project record stores as the
/// legacy conversion-table id — id 1 is exactly that table (DN 32 = 37.8 mm,
/// DN 65 = 70.9 mm). No per-pipe bore is written.
fn prepare(spec: &Spec, layout: &Layout, dxf: &Path) -> Result<(HeadlessHost, f64), String> {
    let mut host = draw(spec, layout)?;
    host.path = Some(dxf.to_path_buf());
    let required = required_supply_bar(&mut host)?;
    // The project dialog's table choice is the project's own snapshot; no
    // importer key must be left behind (that key marks a SpriCAD import).
    let project = persist::load_project(&host)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "no project record after the project dialog".to_string())?;
    if let Some(key) = project.legacy.keys().find(|key| key.starts_with("dwg.")) {
        return Err(format!("the drawing carries the importer key {key:?}"));
    }
    let expected = spri_catalog::open_equivalent_table(1)
        .map_err(|error| error.to_string())?
        .table;
    for pipe in project.network.pipes.values() {
        if let Some(row) = expected.row(pipe.nominal_dn) {
            if (pipe.inner_diameter.mm() - row.inner_diameter_mm).abs() > 1e-6 {
                return Err(format!(
                    "pipe {} DN{} solves with {:.1} mm, the chosen table has {:.1} mm",
                    pipe.number,
                    pipe.nominal_dn,
                    pipe.inner_diameter.mm(),
                    row.inner_diameter_mm
                ));
            }
        }
    }
    Ok((host, required))
}
