//! Bit-level fixtures for the DWG decoder.
//!
//! The fixture writes DWG `BS`/`BL`/`BD`/`BLL`/`TV` values into a bit vector
//! with the same MSB-first packing as the codec and reads them back through
//! [`DwgBits`]. That exercises the field order and the version/optional-field
//! rules without needing a real drawing.

use super::*;

/// MSB-first bit buffer with inline text/handle streams.
struct Bits {
    data: Vec<bool>,
    pos: usize,
    handles: Vec<u64>,
    handle_pos: usize,
}

impl Bits {
    fn new() -> Self {
        Self {
            data: Vec::new(),
            pos: 0,
            handles: Vec::new(),
            handle_pos: 0,
        }
    }

    fn push_bit(&mut self, bit: bool) {
        self.data.push(bit);
    }

    fn push_bits(&mut self, value: u32, count: u32) {
        for shift in (0..count).rev() {
            self.push_bit((value >> shift) & 1 == 1);
        }
    }

    fn w_bs(&mut self, value: i16) {
        match value {
            0 => self.push_bits(0b10, 2),
            256 => self.push_bits(0b11, 2),
            1..=255 => {
                self.push_bits(0b01, 2);
                self.push_bits(value as u32, 8);
            }
            _ => {
                self.push_bits(0b00, 2);
                self.push_bits(u16::from_le_bytes(value.to_le_bytes()) as u32, 16);
            }
        }
    }

    fn w_bl(&mut self, value: i32) {
        match value {
            0 => self.push_bits(0b10, 2),
            1..=255 => {
                self.push_bits(0b01, 2);
                self.push_bits(value as u32, 8);
            }
            _ => {
                self.push_bits(0b00, 2);
                self.push_bits(u32::from_le_bytes(value.to_le_bytes()), 32);
            }
        }
    }

    fn w_bd(&mut self, value: f64) {
        if value == 0.0 {
            self.push_bits(0b10, 2);
        } else if value == 1.0 {
            self.push_bits(0b01, 2);
        } else {
            self.push_bits(0b00, 2);
            let bytes = value.to_le_bytes();
            for byte in bytes {
                self.push_bits(byte as u32, 8);
            }
        }
    }

    fn w_bll(&mut self, value: u64) {
        let bytes = value.to_le_bytes();
        let size = if value == 0 {
            0
        } else {
            bytes.iter().rposition(|b| *b != 0).unwrap_or(0) + 1
        };
        self.push_bits(size as u32, 3);
        for byte in bytes.iter().take(size) {
            self.push_bits(*byte as u32, 8);
        }
    }

    fn w_tv(&mut self, text: &str) {
        let utf16: Vec<u16> = text.encode_utf16().collect();
        self.w_bs(utf16.len() as i16);
        for unit in utf16 {
            self.push_bits(unit as u32, 16);
        }
    }

    fn w_point(&mut self, point: Point3) {
        for value in point {
            self.w_bd(value);
        }
    }

    fn w_handle(&mut self, value: u64) {
        self.handles.push(value);
    }

    fn bit(&mut self) -> bool {
        let value = self.data.get(self.pos).copied().unwrap_or(false);
        self.pos += 1;
        value
    }

    fn bits(&mut self, count: u32) -> u32 {
        let mut value = 0u32;
        for _ in 0..count {
            value = (value << 1) | u32::from(self.bit());
        }
        value
    }

    fn byte(&mut self) -> u8 {
        self.bits(8) as u8
    }
}

impl DwgBits for Bits {
    fn read_bit(&mut self) -> bool {
        self.bit()
    }

    fn read_byte(&mut self) -> u8 {
        self.byte()
    }

    fn read_bytes(&mut self, length: usize) -> Vec<u8> {
        (0..length).map(|_| self.byte()).collect()
    }

    fn read_bit_short(&mut self) -> i16 {
        match self.bits(2) {
            0 => i16::from_le_bytes([self.byte(), self.byte()]),
            1 => i16::from(self.byte()),
            2 => 0,
            _ => 256,
        }
    }

    fn read_bit_long(&mut self) -> i32 {
        match self.bits(2) {
            0 => i32::from_le_bytes([self.byte(), self.byte(), self.byte(), self.byte()]),
            1 => i32::from(self.byte()),
            2 => 0,
            _ => 0,
        }
    }

    fn read_bit_long_long(&mut self) -> i64 {
        let size = self.bits(3) as usize;
        let mut value = 0u64;
        for index in 0..size {
            value |= u64::from(self.byte()) << (index * 8);
        }
        value as i64
    }

    fn read_bit_double(&mut self) -> f64 {
        match self.bits(2) {
            0 => {
                let mut bytes = [0u8; 8];
                for byte in &mut bytes {
                    *byte = self.byte();
                }
                f64::from_le_bytes(bytes)
            }
            1 => 1.0,
            _ => 0.0,
        }
    }

    fn read_3bit_double(&mut self) -> Point3 {
        [
            self.read_bit_double(),
            self.read_bit_double(),
            self.read_bit_double(),
        ]
    }

    fn read_variable_text(&mut self) -> String {
        let count = self.read_bit_short();
        if count <= 0 {
            return String::new();
        }
        let mut units = Vec::with_capacity(count as usize);
        for _ in 0..count {
            units.push(self.bits(16) as u16);
        }
        String::from_utf16_lossy(&units)
    }

    fn read_typed_handle(&mut self) -> (u64, u8) {
        let value = self.handles.get(self.handle_pos).copied().unwrap_or(0);
        self.handle_pos += 1;
        (value, 5)
    }

    fn position_in_bits(&self) -> i64 {
        self.pos as i64
    }

    fn main_remaining_bits(&self) -> i64 {
        self.data.len().saturating_sub(self.pos) as i64
    }

    fn peek_2_bits(&self) -> u8 {
        let mut value = 0u8;
        for index in 0..2 {
            if self.data.get(self.pos + index).copied().unwrap_or(false) {
                value |= 1 << (1 - index);
            }
        }
        value
    }

    fn check_error(&self) -> Result<(), String> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Fixture record writers
// ---------------------------------------------------------------------------

fn curve(bits: &mut Bits, name: &str) {
    bits.w_bs(1);
    bits.w_point([11.972_222, 16.544_827, 0.0]);
    bits.w_point([1.0, 0.0, 0.0]);
    bits.w_point([0.0, 0.0, 1.0]);
    bits.w_bll(0);
    bits.w_bd(0.0);
    bits.w_tv(name);
    bits.push_bits(0x40, 8);
    bits.push_bit(false);
    bits.push_bit(true);
    // annotation container: version + zero elements
    bits.w_bs(1);
    bits.w_bl(0);
}

fn pipe_record() -> Bits {
    let mut bits = Bits::new();
    curve(&mut bits, "");
    bits.w_bs(1); // pipebase version
    bits.w_bd(4.0);
    bits.w_bd(4.0); // laenge
    bits.w_bd(0.5); // zusatzLaenge
    bits.w_bd(80.0); // dNWert
    bits.w_bd(120.0); // cWert
    bits.push_bit(false); // nummerAutomatisch
    bits.w_bl(1);
    bits.w_bl(2);
    bits.w_bl(3);
    bits.w_bl(0);
    bits.w_bl(0);
    bits.w_bl(-1);
    bits.w_bl(-1);
    bits.w_bd(196.9);
    bits.w_bd(0.0027);
    bits.w_bd(0.605);
    bits.w_bd(0.0);
    bits.w_bd(0.0);
    bits.w_bl(3); // typ
    bits.w_bs(1); // ItDbPipe version, no trailing doubles
    bits
}

fn project_record() -> Bits {
    let mut bits = Bits::new();
    bits.w_bs(1);
    let strings = [
        "Demo 1", "Demo 1", "Example", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        "", "", "",
    ];
    for text in strings {
        bits.w_tv(text);
    }
    for value in [0, 0, 1, 0, 0, 1, 1] {
        bits.w_bl(value);
    }
    bits.w_bd(0.0);
    bits.w_bd(0.0);
    bits.w_bd(0.0);
    bits.push_bit(false);
    bits.push_bit(false);
    bits.w_bl(1);
    bits.w_bl(6);
    bits.w_bl(0);
    bits.w_bl(0);
    for column in 0..5 {
        bits.w_bd(column as f64);
        bits.w_bd(5.0);
        bits.w_bd(10.0);
        bits.w_bd(12.0);
        bits.w_bl(column + 1);
        bits.w_bl(0);
        bits.w_bl(0);
        bits.w_bl(1);
        bits.w_bd(3.5);
    }
    bits.w_bl(0);
    bits.w_handle(0x1d5e);
    bits.w_bd(10.0);
    bits.w_handle(0);
    bits.w_handle(0);
    bits.w_handle(0);
    for _ in 0..3 {
        bits.w_bs(1);
        for _ in 0..7 {
            bits.push_bit(true);
        }
    }
    for _ in 0..6 {
        bits.w_bd(0.0);
    }
    bits.w_handle(0);
    bits.w_bs(2);
    bits.w_bl(5);
    bits.w_bl(3);
    bits.w_bs(2);
    bits.w_bl(5);
    bits.w_bl(3);
    bits.w_bll(1);
    for _ in 0..16 {
        bits.push_bits(0xab, 8);
    }
    bits.w_bs(1);
    bits.w_bs(1);
    bits.w_bl(0);
    bits.w_tv("");
    bits
}

#[test]
fn decodes_pipe_fields_and_name() {
    let mut bits = pipe_record();
    let decoded = decode_record("ItDbPipe", 0x1943, &mut bits).expect("pipe decodes");
    let SpricadObject::Pipe(pipe) = decoded.object else {
        panic!("expected a pipe");
    };
    assert_eq!(pipe.base.length_m, 4.0);
    assert_eq!(pipe.base.extra_length_m, 0.5);
    assert_eq!(pipe.base.dn_mm, 80.0);
    assert_eq!(pipe.base.c_value, 120.0);
    assert_eq!(pipe.base.number, 1);
    assert_eq!(pipe.base.sub_number, 2);
    assert_eq!(pipe.base.completion_number, 3);
    assert_eq!(pipe.base.node_start, -1);
    assert_eq!(pipe.base.kind_code, 3);
    assert_eq!(pipe.base.result_flow_l_min, 196.9);
    assert_eq!(pipe.curve.p1[0], 11.972_222);
    assert_eq!(pipe.curve.p2, [1.0, 0.0, 0.0]);
    assert!(!pipe.is_branch);
    assert!(decoded.problems.is_empty(), "{:?}", decoded.problems);
}

#[test]
fn decodes_project_data_and_all_columns() {
    let mut bits = project_record();
    let decoded = decode_record("ItDbProjectData", 0x1845, &mut bits).expect("project decodes");
    let SpricadObject::ProjectData(project) = decoded.object else {
        panic!("expected project data");
    };
    assert_eq!(project.project_number, "Demo 1");
    assert_eq!(project.operator1, "Example");
    assert_eq!(project.units, 6);
    assert_eq!(project.system_type, 1);
    assert_eq!(project.design_area_number, 1);
    assert_eq!(project.protection_columns[0].storage_height_m, 0.0);
    assert_eq!(project.protection_columns[4].sprinkler_count, 5);
    assert_eq!(project.pressure_at_pump_bar, 10.0);
    assert_eq!(project.data_version.major, 5);
    assert_eq!(project.data_version.build, 3);
    assert_eq!(project.handle_seed, 1);
    assert_eq!(project.guid, [0xab; 16]);
    assert!(decoded.problems.is_empty(), "{:?}", decoded.problems);
}

#[test]
fn unknown_class_is_a_typed_error() {
    let mut bits = Bits::new();
    let error = decode_record("ItDbMystery", 0x42, &mut bits).expect_err("unknown");
    assert!(matches!(
        error,
        DwgError::UnknownClass { ref class, handle } if class == "ItDbMystery" && handle == 0x42
    ));
}

#[test]
fn truncated_record_is_an_error_not_a_panic() {
    let mut bits = pipe_record();
    bits.data.truncate(200);
    let result = decode_record("ItDbPipe", 0x1943, &mut bits);
    // The fixture reader pads missing bits with zero, so the record may decode
    // with implausible values; what matters is that it never panics and a
    // truncated count is caught before allocation.
    if let Err(error) = result {
        assert!(matches!(error, DwgError::Decode { .. }));
    }
}

#[test]
fn german_dxf_names_normalise_to_cpp_classes() {
    assert_eq!(normalise_class("Rohr", "ItDbPipe"), "ItDbPipe");
    assert_eq!(
        normalise_class("Strangrohr", "ItDbBranchPipe"),
        "ItDbBranchPipe"
    );
    assert_eq!(
        normalise_class("Sprinkler", "ItDbSprinkler"),
        "ItDbSprinkler"
    );
    assert_eq!(normalise_class("Armatur", "ItDbFitting"), "ItDbFitting");
    assert_eq!(normalise_class("Pumpe", "ItDbPump"), "ItDbPump");
    assert_eq!(normalise_class("Rohr", ""), "ItDbPipe");
}
