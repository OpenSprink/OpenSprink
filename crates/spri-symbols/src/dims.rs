//! Real dimensions the 3-D bodies are built from, by nominal size DN (mm).
//!
//! Sources (published standards, not copied CAD geometry):
//! - pipe outside diameter: EN 10255 / ISO 65 medium series (DN 15…150) and EN 10220 (DN 200…300);
//! - flange outside diameter and thickness: EN 1092-1 type 01/11, PN 16;
//! - face-to-face lengths: EN 558 basic series 14 (gate valves, short), 20 (wafer butterfly
//!   valves) and 1 (swing check and alarm valves);
//! - grooved-fitting centre-to-end: the common AWWA C606 / manufacturer catalogue values for
//!   90° elbows and tees (the same figures across the major grooved-fitting makers).
//!
//! Between table rows the value is interpolated linearly in DN; outside the table the nearest
//! row is scaled with DN.

/// `(DN, value)` rows, ascending DN.
type Table = &'static [(f64, f64)];

/// Pipe outside diameter, mm.
const PIPE_OD: Table = &[
    (15.0, 21.3),
    (20.0, 26.9),
    (25.0, 33.7),
    (32.0, 42.4),
    (40.0, 48.3),
    (50.0, 60.3),
    (65.0, 76.1),
    (80.0, 88.9),
    (100.0, 114.3),
    (125.0, 139.7),
    (150.0, 168.3),
    (200.0, 219.1),
    (250.0, 273.0),
    (300.0, 323.9),
];

/// Flange outside diameter, mm (EN 1092-1 PN 16).
const FLANGE_D: Table = &[
    (15.0, 95.0),
    (20.0, 105.0),
    (25.0, 115.0),
    (32.0, 140.0),
    (40.0, 150.0),
    (50.0, 165.0),
    (65.0, 185.0),
    (80.0, 200.0),
    (100.0, 220.0),
    (125.0, 250.0),
    (150.0, 285.0),
    (200.0, 340.0),
    (250.0, 405.0),
    (300.0, 460.0),
];

/// Flange thickness, mm (EN 1092-1 PN 16).
const FLANGE_B: Table = &[
    (15.0, 16.0),
    (25.0, 18.0),
    (50.0, 19.0),
    (65.0, 20.0),
    (80.0, 20.0),
    (100.0, 22.0),
    (150.0, 24.0),
    (200.0, 26.0),
    (250.0, 29.0),
    (300.0, 32.0),
];

/// Gate valve face-to-face, mm (EN 558 series 14).
const GATE_FTF: Table = &[
    (40.0, 140.0),
    (50.0, 150.0),
    (65.0, 170.0),
    (80.0, 180.0),
    (100.0, 190.0),
    (125.0, 200.0),
    (150.0, 210.0),
    (200.0, 230.0),
    (250.0, 250.0),
    (300.0, 270.0),
];

/// Wafer butterfly valve face-to-face, mm (EN 558 series 20).
const BUTTERFLY_FTF: Table = &[
    (40.0, 33.0),
    (50.0, 43.0),
    (65.0, 46.0),
    (80.0, 46.0),
    (100.0, 52.0),
    (125.0, 56.0),
    (150.0, 56.0),
    (200.0, 60.0),
    (250.0, 68.0),
    (300.0, 78.0),
];

/// Swing check / alarm valve face-to-face, mm (EN 558 series 1).
const LONG_FTF: Table = &[
    (40.0, 200.0),
    (50.0, 230.0),
    (65.0, 290.0),
    (80.0, 310.0),
    (100.0, 350.0),
    (125.0, 400.0),
    (150.0, 480.0),
    (200.0, 600.0),
    (250.0, 730.0),
    (300.0, 850.0),
];

/// Grooved 90° elbow / tee centre-to-end, mm.
const GROOVED_CTE: Table = &[
    (25.0, 57.0),
    (32.0, 70.0),
    (40.0, 70.0),
    (50.0, 83.0),
    (65.0, 95.0),
    (80.0, 108.0),
    (100.0, 127.0),
    (125.0, 140.0),
    (150.0, 165.0),
    (200.0, 197.0),
    (250.0, 241.0),
    (300.0, 279.0),
];

fn lookup(table: Table, dn: f64) -> f64 {
    let dn = if dn.is_finite() && dn > 0.0 {
        dn
    } else {
        100.0
    };
    let (first, last) = (table[0], table[table.len() - 1]);
    if dn <= first.0 {
        return first.1 * dn / first.0;
    }
    if dn >= last.0 {
        return last.1 * dn / last.0;
    }
    for pair in table.windows(2) {
        let ((d0, v0), (d1, v1)) = (pair[0], pair[1]);
        if dn <= d1 {
            return v0 + (v1 - v0) * (dn - d0) / (d1 - d0);
        }
    }
    last.1
}

/// Pipe outside diameter in metres.
pub fn pipe_od_m(dn: f64) -> f64 {
    lookup(PIPE_OD, dn) / 1000.0
}

/// Flange outside diameter in metres.
pub fn flange_d_m(dn: f64) -> f64 {
    lookup(FLANGE_D, dn) / 1000.0
}

/// Flange thickness in metres.
pub fn flange_b_m(dn: f64) -> f64 {
    lookup(FLANGE_B, dn) / 1000.0
}

/// Gate valve face-to-face in metres.
pub fn gate_ftf_m(dn: f64) -> f64 {
    lookup(GATE_FTF, dn) / 1000.0
}

/// Wafer butterfly valve face-to-face in metres.
pub fn butterfly_ftf_m(dn: f64) -> f64 {
    lookup(BUTTERFLY_FTF, dn) / 1000.0
}

/// Swing check / alarm valve face-to-face in metres.
pub fn long_ftf_m(dn: f64) -> f64 {
    lookup(LONG_FTF, dn) / 1000.0
}

/// Grooved elbow / tee centre-to-end in metres.
pub fn grooved_cte_m(dn: f64) -> f64 {
    lookup(GROOVED_CTE, dn) / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_rows_and_interpolation() {
        assert!((pipe_od_m(100.0) - 0.1143).abs() < 1e-12);
        assert!((flange_d_m(80.0) - 0.200).abs() < 1e-12);
        assert!((gate_ftf_m(100.0) - 0.190).abs() < 1e-12);
        // Between DN 50 (60.3) and DN 65 (76.1).
        let od = pipe_od_m(57.5);
        assert!(od > 0.0603 && od < 0.0761);
        // Below the table: scaled from the first row.
        assert!(grooved_cte_m(20.0) < grooved_cte_m(25.0));
    }
}
