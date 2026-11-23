//! Stage 3: reduce the graph to the solver network.
//!
//! 1. **Supply connectivity:** a node with no path over any link to a fixed head can never be
//!    supplied. Such parts are removed (and reported by the results stage), so the solver never
//!    sees them.
//! 2. **Contraction:** a lossless link between two nodes at the same elevation is contracted. A
//!    contraction is skipped when the merged node would carry two fixed heads, or a fixed head
//!    together with an outlet or a demand; the link then stays a static-only [`LinkLaw::Ideal`],
//!    as does a lossless link across an elevation difference.
//! 3. The survivors become the [`HydNetwork`]; [`Reduced`] maps every graph node and link to it.

use spri_hydraulics::types::{HydEmitter, HydLink, HydNetwork, HydNode, HydNodeKind, LinkLaw};

use super::graph::{Graph, Law};

/// Elevations closer than this (m) count as equal for a contraction.
const SAME_ELEVATION_M: f64 = 1e-6;

/// The solver network plus the map back to the graph.
#[derive(Debug, Clone)]
pub(crate) struct Reduced {
    pub network: HydNetwork,
    /// Graph node → solver node (`None`: removed, not connected to a supply).
    pub node: Vec<Option<usize>>,
    /// Graph link → solver link (`None`: contracted or removed).
    pub link: Vec<Option<usize>>,
    /// Graph links that were contracted (lossless, same elevation).
    pub contracted: Vec<bool>,
    /// Graph links whose two ends were merged by *other* contractions although the link itself
    /// carries a loss: it is short-circuited by a lossless path and carries no flow.
    pub shorted: Vec<bool>,
    /// Graph outlet → solver emitter index (`None`: removed).
    pub outlet: Vec<Option<usize>>,
}

/// Union-find over graph nodes; the root of a set is its smallest index.
struct Sets {
    parent: Vec<usize>,
    fixed: Vec<u32>,
    loaded: Vec<bool>,
}

impl Sets {
    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }

    /// Merges the sets of `a` and `b` unless the result would hold two fixed heads or a fixed
    /// head together with a load. Returns whether they are (now) one set.
    fn try_union(&mut self, a: usize, b: usize) -> bool {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra == rb {
            return true;
        }
        let fixed = self.fixed[ra] + self.fixed[rb];
        let loaded = self.loaded[ra] || self.loaded[rb];
        if fixed > 1 || (fixed == 1 && loaded) {
            return false;
        }
        let (root, child) = if ra < rb { (ra, rb) } else { (rb, ra) };
        self.parent[child] = root;
        self.fixed[root] = fixed;
        self.loaded[root] = loaded;
        true
    }
}

/// Graph nodes reachable over any link from a fixed head.
pub(crate) fn supplied_nodes(graph: &Graph) -> Vec<bool> {
    let n = graph.nodes.len();
    let mut adjacency: Vec<Vec<usize>> = vec![Vec::new(); n];
    for link in &graph.links {
        adjacency[link.from].push(link.to);
        adjacency[link.to].push(link.from);
    }
    let mut seen = vec![false; n];
    let mut stack: Vec<usize> = (0..n)
        .filter(|&i| graph.nodes[i].fixed_pa.is_some())
        .collect();
    for &i in &stack {
        seen[i] = true;
    }
    while let Some(i) = stack.pop() {
        for &j in &adjacency[i] {
            if !seen[j] {
                seen[j] = true;
                stack.push(j);
            }
        }
    }
    seen
}

/// Reduces `graph` to the solver network.
pub(crate) fn reduce(graph: &Graph) -> Reduced {
    let n = graph.nodes.len();
    let supplied = supplied_nodes(graph);

    let mut loaded = vec![false; n];
    for (i, node) in graph.nodes.iter().enumerate() {
        loaded[i] = node.demand_m3s > 0.0;
    }
    for outlet in &graph.outlets {
        loaded[outlet.node] = true;
    }
    let mut sets = Sets {
        parent: (0..n).collect(),
        fixed: graph
            .nodes
            .iter()
            .map(|node| u32::from(node.fixed_pa.is_some()))
            .collect(),
        loaded,
    };

    // --- contraction -----------------------------------------------------------------------------
    let mut contracted = vec![false; graph.links.len()];
    for (i, link) in graph.links.iter().enumerate() {
        if link.law != Law::Lossless || !supplied[link.from] {
            continue;
        }
        let dz = (graph.nodes[link.from].elevation_m - graph.nodes[link.to].elevation_m).abs();
        if dz <= SAME_ELEVATION_M && sets.try_union(link.from, link.to) {
            contracted[i] = true;
        }
    }

    // --- solver nodes, in order of their smallest graph node --------------------------------------
    let mut node: Vec<Option<usize>> = vec![None; n];
    let mut nodes: Vec<HydNode> = Vec::new();
    let mut root_index: Vec<Option<usize>> = vec![None; n];
    for i in 0..n {
        if !supplied[i] {
            continue;
        }
        let root = sets.find(i);
        let index = match root_index[root] {
            Some(index) => index,
            None => {
                let index = nodes.len();
                root_index[root] = Some(index);
                nodes.push(HydNode {
                    elevation_m: graph.nodes[root].elevation_m,
                    kind: HydNodeKind::Junction { demand_m3s: 0.0 },
                });
                index
            }
        };
        node[i] = Some(index);
        let graph_node = &graph.nodes[i];
        if let Some(pa) = graph_node.fixed_pa {
            nodes[index].kind = HydNodeKind::FixedHead { pressure_pa: pa };
        } else if graph_node.demand_m3s > 0.0 {
            if let HydNodeKind::Junction { demand_m3s } = &mut nodes[index].kind {
                *demand_m3s += graph_node.demand_m3s;
            }
        }
    }

    // --- solver links ----------------------------------------------------------------------------
    let mut links: Vec<HydLink> = Vec::new();
    let mut link: Vec<Option<usize>> = vec![None; graph.links.len()];
    let mut shorted = vec![false; graph.links.len()];
    for (i, graph_link) in graph.links.iter().enumerate() {
        if contracted[i] {
            continue;
        }
        let (Some(from), Some(to)) = (node[graph_link.from], node[graph_link.to]) else {
            continue;
        };
        if from == to {
            // Both ends merged by other lossless links: this link is short-circuited.
            shorted[i] = true;
            continue;
        }
        let law = match &graph_link.law {
            Law::Pipe {
                length_m,
                equiv_m,
                diameter_m,
                friction,
            } => LinkLaw::Pipe {
                length_m: *length_m,
                equiv_length_m: *equiv_m,
                diameter_m: *diameter_m,
                friction: friction.clone(),
            },
            Law::Lossless => LinkLaw::Ideal,
            Law::Check => LinkLaw::CheckValve,
            Law::Pump(curve) => LinkLaw::Pump {
                curve: curve.clone(),
            },
        };
        link[i] = Some(links.len());
        links.push(HydLink { from, to, law });
    }

    // --- outlets ---------------------------------------------------------------------------------
    let mut emitters = Vec::new();
    let mut outlet = vec![None; graph.outlets.len()];
    for (i, graph_outlet) in graph.outlets.iter().enumerate() {
        if let Some(index) = node[graph_outlet.node] {
            outlet[i] = Some(emitters.len());
            emitters.push(HydEmitter {
                node: index,
                k: graph_outlet.k_si,
                exponent: graph_outlet.exponent,
            });
        }
    }

    Reduced {
        network: HydNetwork {
            nodes,
            links,
            emitters,
        },
        node,
        link,
        contracted,
        shorted,
        outlet,
    }
}
