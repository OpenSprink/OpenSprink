//! Text encoding of the exchange files.
//!
//! **Reading** applies the exchange-file line reader:
//!
//! 1. a UTF-8 `C3 xx` pair whose second byte is one of
//!    `84 9A 9C 9F A4 B6 BC` is replaced by the table value (the table is
//!    inferred; no known file contains such a sequence, so this path is not
//!    exercised by real data);
//! 2. the CP437/CP850 → CP1252 umlaut/ß replacements
//!    `8E→C4, 99→D6, 9A→DC, E1→DF, 84→E4, 94→F6, 81→FC`;
//! 3. the remaining bytes are CP1252 code units.
//!
//! CP1252 has four undefined positions (`8D 8F 90 9D`). They are mapped to the
//! private-use code points `U+E08D U+E08F U+E090 U+E09D` so that
//! `encode(decode(x)) == x` holds for **every** byte string.
//!
//! **Writing** inverts that mapping. [`Encoding`] chooses where the seven
//! umlaut/ß characters go:
//!
//! * [`Encoding::Cp850`] (default) — the OEM bytes the older files use, so
//!   `write(read(x)) == x` byte for byte on the known data;
//! * [`Encoding::Cp1252`] — the ANSI bytes of the current writer. Both are
//!   read back to the same text by the reader and by [`decode_text`].
//!
//! Characters that the reader can never produce (CP1252 `Ž ™ š á`, i.e. the
//! bytes the step-2 table rewrites) are rejected with
//! [`DatError::Unencodable`](crate::DatError) instead of silently changing the
//! text on a rewrite.

use crate::dat::DatError;

/// Target code page of a writer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Encoding {
    /// OEM CP850 — used by the older `FormSt.dat` / `Rohre.dat` files.
    #[default]
    Cp850,
    /// ANSI CP1252 — the system code page of the current writer.
    Cp1252,
}

impl Encoding {
    /// Code-page name used in [`DatError::Unencodable`].
    pub fn name(self) -> &'static str {
        match self {
            Encoding::Cp850 => "CP850",
            Encoding::Cp1252 => "CP1252",
        }
    }
}

/// `C3 xx` replacement table of the reader (2 bytes → 1 byte). The values
/// are inferred; no known file exercises this path.
const UTF8_TABLE: [(u8, u8); 7] = [
    (0x84, 0xE4),
    (0x9A, 0xD6),
    (0x9C, 0xDC),
    (0x9F, 0xDF),
    (0xA4, 0xE4),
    (0xB6, 0xF6),
    (0xBC, 0xFC),
];

/// CP437/CP850 → CP1252 replacements of the reader.
const CP_TABLE: [(u8, u8); 7] = [
    (0x8E, 0xC4),
    (0x99, 0xD6),
    (0x9A, 0xDC),
    (0xE1, 0xDF),
    (0x84, 0xE4),
    (0x94, 0xF6),
    (0x81, 0xFC),
];

/// CP1252 positions that are undefined (they survive step 2 and would otherwise
/// decode to `U+FFFD`); parked in the private-use area to stay reversible.
const PUA: [(u8, char); 4] = [
    (0x8D, '\u{E08D}'),
    (0x8F, '\u{E08F}'),
    (0x90, '\u{E090}'),
    (0x9D, '\u{E09D}'),
];

/// The seven characters whose byte value depends on the chosen code page.
/// `(char, CP850 byte, CP1252 byte)`.
///
/// The CP850 column is the OEM position the reader converts *from* — except
/// `ß`: the known files store it at **`0xDF`** (the CP1252/ISO-8859-1
/// position), so `0xDF` is emitted and an OEM file that used `0xE1`
/// normalises to it on rewrite (same text, one documented byte difference).
const UMLAUTS: [(char, u8, u8); 7] = [
    ('Ä', 0x8E, 0xC4),
    ('Ö', 0x99, 0xD6),
    ('Ü', 0x9A, 0xDC),
    ('ß', 0xDF, 0xDF),
    ('ä', 0x84, 0xE4),
    ('ö', 0x94, 0xF6),
    ('ü', 0x81, 0xFC),
];

/// Decodes file bytes exactly the way the exchange-file reader does. See the
/// module docs for the three steps.
pub fn decode_text(bytes: &[u8]) -> String {
    // Step 1 + 2: collapse to the CP1252 byte stream.
    let mut mapped: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == 0xC3 && i + 1 < bytes.len() {
            if let Some((_, out)) = UTF8_TABLE
                .iter()
                .find(|(second, _)| *second == bytes[i + 1])
            {
                mapped.push(*out);
                i += 2;
                continue;
            }
        }
        mapped.push(
            CP_TABLE
                .iter()
                .find(|(from, _)| *from == b)
                .map(|(_, to)| *to)
                .unwrap_or(b),
        );
        i += 1;
    }

    // Step 3: CP1252 code units, with the four undefined ones parked in the PUA.
    let mut text = String::with_capacity(mapped.len());
    for b in mapped {
        if let Some((_, c)) = PUA.iter().find(|(byte, _)| *byte == b) {
            text.push(*c);
        } else if b < 0x80 {
            text.push(b as char);
        } else {
            let single = [b];
            let (decoded, _) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(&single);
            text.push_str(&decoded);
        }
    }
    text
}

/// Encodes text with the given code page, inverting [`decode_text`].
///
/// Returns [`DatError::Unencodable`] for characters the reader could not have
/// produced, so a rewrite never changes the meaning of a line.
pub fn encode_text(text: &str, encoding: Encoding) -> Result<Vec<u8>, DatError> {
    let mut out = Vec::with_capacity(text.len());
    for character in text.chars() {
        if let Some(entry) = PUA.iter().find(|entry| entry.1 == character) {
            out.push(entry.0);
            continue;
        }
        if let Some(entry) = UMLAUTS.iter().find(|entry| entry.0 == character) {
            out.push(match encoding {
                Encoding::Cp850 => entry.1,
                Encoding::Cp1252 => entry.2,
            });
            continue;
        }
        let buffer = character.to_string();
        let (encoded, _, had_errors) = encoding_rs::WINDOWS_1252.encode(&buffer);
        if had_errors {
            return Err(DatError::Unencodable {
                character,
                encoding: encoding.name(),
            });
        }
        let byte = encoded[0];
        // `8E 99 9A E1` decode to Ä/Ö/Ü/ß (step 2), so writing them would
        // silently turn the character into a different one.
        if matches!(byte, 0x8E | 0x99 | 0x9A | 0xE1) {
            return Err(DatError::Unencodable {
                character,
                encoding: encoding.name(),
            });
        }
        out.push(byte);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_cp850_umlauts_like_the_exchange_format() {
        // "Formstückliste für" in CP850.
        let raw = b"Formst\x81ckliste f\x81r";
        assert_eq!(decode_text(raw), "Formstückliste für");
        assert_eq!(
            encode_text("Formstückliste für", Encoding::Cp850).unwrap(),
            raw
        );
    }

    #[test]
    fn decodes_cp1252_passthrough() {
        // Ä/ö written as CP1252 bytes are not touched by the replacement table.
        assert_eq!(decode_text(&[0xC4, 0xF6]), "Äö");
        assert_eq!(
            encode_text("Äö", Encoding::Cp1252).unwrap(),
            vec![0xC4, 0xF6]
        );
        // …and normalise to CP850 on rewrite (documented normalisation).
        assert_eq!(
            encode_text("Äö", Encoding::Cp850).unwrap(),
            vec![0x8E, 0x94]
        );
    }

    #[test]
    fn text_round_trips_every_byte() {
        for byte in 0u8..=255 {
            let decoded = decode_text(&[byte]);
            for encoding in [Encoding::Cp850, Encoding::Cp1252] {
                let back = encode_text(&decoded, encoding).unwrap();
                assert_eq!(
                    decode_text(&back),
                    decoded,
                    "byte {byte:#04x} via {:?}",
                    encoding
                );
            }
        }
    }

    #[test]
    fn cp850_is_byte_exact_except_for_the_documented_normalisations() {
        // Bytes that decode to a character the CP850 writer stores elsewhere:
        // the CP1252 umlauts (C4 D6 DC E4 F6 FC) and the OEM `ß` position E1.
        let normalises = [0xC4u8, 0xD6, 0xDC, 0xE4, 0xF6, 0xFC, 0xE1];
        for byte in 0u8..=255 {
            let decoded = decode_text(&[byte]);
            let back = encode_text(&decoded, Encoding::Cp850).unwrap();
            if normalises.contains(&byte) {
                assert_ne!(back, vec![byte], "byte {byte:#04x}");
            } else {
                assert_eq!(back, vec![byte], "byte {byte:#04x}");
            }
        }
    }

    #[test]
    fn golden_sharp_s_lands_on_the_df_byte() {
        // A known `FormSt.dat` stores `Naßalarmventil` with `ß` at 0xDF.
        assert_eq!(encode_text("ß", Encoding::Cp850).unwrap(), vec![0xDF]);
        assert_eq!(decode_text(&[0xDF]), "ß");
        assert_eq!(decode_text(&[0xE1]), "ß"); // OEM input, normalised on write
    }

    #[test]
    fn rejects_characters_the_reader_cannot_produce() {
        // CP1252 Ž/™/š/á sit on bytes the replacement table rewrites.
        for c in ['Ž', '™', 'š', 'á'] {
            assert!(matches!(
                encode_text(&c.to_string(), Encoding::Cp850),
                Err(DatError::Unencodable { .. })
            ));
        }
    }

    #[test]
    fn utf8_c3_sequences_follow_the_reference_table() {
        // The inferred replacement table — kept identical on purpose.
        assert_eq!(decode_text(&[0xC3, 0xA4]), decode_text(&[0xE4]));
        assert_eq!(decode_text(&[0xC3, 0x84]), "ä");
    }
}
