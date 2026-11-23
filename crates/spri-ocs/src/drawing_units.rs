//! Drawing units (`$INSUNITS`): the plugin works in metres, a drawing may be in millimetres.
//!
//! Every calculation value is in metres. A drawing whose header says millimetres (for
//! example an architect's plan with `$INSUNITS = 4`) holds its coordinates in mm, so
//! the drawing → model path scales by [`metres_per_unit`] and every size the plugin draws
//! (symbol scale, label height, snap distance) scales by [`units_per_metre`]. A unitless
//! drawing (`$INSUNITS = 0`) stays in metres.

use ocs_plugin_api::host::acadrust::types::Transform;
use ocs_plugin_api::host::{Document, EntityType, HostApi};

/// Metres per drawing unit for an `$INSUNITS` code (unitless and unknown codes: metres).
pub fn metres_per_unit_code(code: i16) -> f64 {
    match code {
        1 => 0.0254,
        2 => 0.3048,
        4 => 0.001,
        5 => 0.01,
        6 => 1.0,
        10 => 0.9144,
        14 => 0.1,
        _ => 1.0,
    }
}

/// Metres per drawing unit of `doc`.
pub fn metres_per_unit_of(doc: &Document) -> f64 {
    metres_per_unit_code(doc.header.insertion_units)
}

/// Metres per drawing unit of the host's drawing.
pub fn metres_per_unit(host: &dyn HostApi) -> f64 {
    metres_per_unit_of(host.document())
}

/// Drawing units per metre of the host's drawing (1000 in a millimetre drawing).
pub fn units_per_metre(host: &dyn HostApi) -> f64 {
    1.0 / metres_per_unit(host)
}

/// Scale an entity built in metres (about the origin) into drawing units.
pub fn entity_from_metres(entity: &mut EntityType, units_per_metre: f64) {
    if (units_per_metre - 1.0).abs() > 1e-12 {
        entity
            .as_entity_mut()
            .apply_transform(&Transform::from_scale(units_per_metre));
    }
}

/// A model point (metres) in drawing units.
pub fn point_from_metres(point: [f64; 3], units_per_metre: f64) -> [f64; 3] {
    [
        point[0] * units_per_metre,
        point[1] * units_per_metre,
        point[2] * units_per_metre,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn millimetre_and_unitless_drawings() {
        assert_eq!(metres_per_unit_code(4), 0.001);
        assert_eq!(metres_per_unit_code(0), 1.0);
        assert_eq!(metres_per_unit_code(6), 1.0);
        assert!((metres_per_unit_code(1) - 0.0254).abs() < 1e-12);
    }
}
