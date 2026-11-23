//! Bidirectional mapping between model ids and CAD entity handles.
//!
//! The plugin needs this to label/colour a model pipe, and to rewrite XDATA
//! (`id=<uuid>`) after a rebuild. One source `LINE` can produce several
//! hydraulic pipes because a T-junction splits it (§3.2 step 3); those pieces
//! are recorded in [`LineSplit`] so the plugin can split the actual entity.

use serde::{Deserialize, Serialize};
use spri_model::{EmitterId, NodeId, PipeId, SupplyId, ValveId};
use std::collections::BTreeMap;
use uuid::Uuid;

/// Model-id ↔ entity-handle maps produced by [`crate::build_network`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityMap {
    /// Node id → entity handles that touch the node (pipe `LINE` handles and
    /// symbol `INSERT` handles), sorted and deduplicated.
    pub node_entities: BTreeMap<NodeId, Vec<u64>>,
    /// Hydraulic pipe id → source `LINE` entity handle.
    pub pipe_entity: BTreeMap<PipeId, u64>,
    /// Source `LINE` handle → all hydraulic pipe ids it produced, in order
    /// from the drawn `a` end to the drawn `b` end (one entry unless split).
    pub pipes_of_entity: BTreeMap<u64, Vec<PipeId>>,
    /// Emitter id → source `INSERT` handle.
    pub emitter_entity: BTreeMap<EmitterId, u64>,
    /// Source `INSERT` handle → emitter id.
    pub emitter_of_entity: BTreeMap<u64, EmitterId>,
    /// Supply id → source `INSERT` handle.
    pub supply_entity: BTreeMap<SupplyId, u64>,
    /// Source `INSERT` handle → supply id.
    pub supply_of_entity: BTreeMap<u64, SupplyId>,
    /// Valve id → source `INSERT` handle.
    pub valve_entity: BTreeMap<ValveId, u64>,
    /// Source `INSERT` handle → valve id.
    pub valve_of_entity: BTreeMap<u64, ValveId>,
    /// Symbol `INSERT` handle → node it was attached to.
    pub symbol_node: BTreeMap<u64, NodeId>,
}

/// A source `LINE` that was split at one or more T-junction/symbol points.
///
/// `split_points` are in order from `a` to `b`; `split_nodes`
/// are the node ids created at those points; `pieces` are the hydraulic pipe
/// ids of the resulting pieces in the same order (so `pieces.len()` is
/// normally `split_points.len() + 1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LineSplit {
    /// Source `LINE` entity handle.
    pub entity: u64,
    /// UUID that was stored in XDATA before the rebuild, if any.
    pub original_id: Option<Uuid>,
    /// Interior split points `[x, y, z]` in metres, in drawn order.
    pub split_points: Vec<[f64; 3]>,
    /// Node ids at the split points, same order as `split_points`.
    pub split_nodes: Vec<NodeId>,
    /// Hydraulic pipe ids of every piece, in drawn order.
    pub pieces: Vec<PipeId>,
}
