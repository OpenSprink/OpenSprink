//! Byte-exact reader/writer for the pump catalog `PUMPKENN.dat`
//! (Pumpenkennlinien-Datei).
//!
//! The format is an INI dialect: CP1252 (older) or UTF-8
//! with BOM (extended), CRLF, section headers `[VERSION]`, `[ALLGEM]`, `[GROUPS]`,
//! `[PUMP_00]`…, one `key=value` line per record field. The writer reproduces
//! the distributed files **byte-for-byte**:
//!
//! * keys are left-aligned and space-padded to the longest key of their own
//!   section in the older dialect (`[ALLGEM]` →
//!   `Aktuell   =`, `[PUMP_nn]` → `W_00   =`), while the extended dialect writes
//!   `<key> = <value>` (whitespace around `=` normalised);
//! * number lists join their elements with `,`; the first element is written
//!   `%.2f` (unpadded) in the 910 "unpadded" records and `%8.2f` in the one
//!   record `[PUMP_910]`, all remaining elements always
//!   `%8.2f` (verified on both distributed files);
//! * integer fields (`Anzahl`, `GroupNr`, `ID`) are plain in "unpadded"
//!   records and `%3i` in padded ones;
//! * the per-record style, the stored key order (7 distinct orders in the
//!   older format)
//!   and the blank-line counts (`[PUMP_00]`/`[PUMP_247]` have 2) are kept in
//!   [`Provenance`] and reused by the writer;
//! * numbers cross the file boundary in the **file units**: l/min and bar
//!   are converted exactly to/from the SI values the
//!   rest of the module stores ([`spri_model`] `Flow`/`Pressure`); the
//!   original text of every numeric field is kept in
//!   [`Provenance::numeric_text`] and written back **while it still parses
//!   to the stored values**, so the round-trip stays byte-for-byte even for
//!   producer quirks a canonical rendering cannot express (full-precision
//!   points like `24.25337`, unusual integer widths) — once a value is
//!   edited, the field falls back to the `%8.2f`/`%3i` rendering of the
//!   record's [`NumberStyle`];
//! * `[VERSION]` is always written first and
//!   section names are `[PUMP_%02i]` renumbered by position.
//!
//! German: *Pumpenkennlinien-Datei* (pump characteristic curve file),
//! *Wassermenge* (water flow), *Druck* (pressure).

use super::{
    Dialect, Encoding, LineEnding, NumberStyle, Provenance, PumpCatalog, PumpCurvePoint, PumpEntry,
    PumpError, Result, BLOCK_LEN,
};
use spri_model::{Flow, Pressure};

/// Read a `PUMPKENN.dat` byte stream into a [`PumpCatalog`].
///
/// Encoding is detected as: UTF-8 BOM → [`Encoding::Utf8Bom`], otherwise
/// valid UTF-8 → [`Encoding::Utf8`], otherwise CP1252.
/// The dialect (padded keys vs. `<key> = <value>`) is detected from the
/// value spacing of the text keys (`Version`, `Charset`, `Name_0`,
/// `Name2_0`, `G_*`), which never start with a space in the older dialect.
///
/// `Anzahl` must equal the number of `W_*`/`D_*` values (consistent in every
/// distributed record), and `Z_01` must hold exactly two
/// numbers — both violations are [`PumpError::Parse`].
pub fn read(bytes: &[u8]) -> Result<PumpCatalog> {
    let (text, encoding) = decode(bytes)?;
    let line_ending = if text.contains("\r\n") {
        LineEnding::CrLf
    } else {
        LineEnding::Lf
    };
    let (sections, header_lines, blank_lines_at_eof) = split_sections(&text)?;
    let dialect = detect_dialect(&sections);

    let version_section = only_section(&sections, "VERSION")?;
    let allgem_section = only_section(&sections, "ALLGEM")?;
    let groups_section = only_section(&sections, "GROUPS")?;

    // [VERSION]
    let mut version = None;
    let mut charset = None;
    for line in &version_section.lines {
        match line.key.as_str() {
            "Version" => version = Some(text_value(&line.raw, dialect)),
            "Charset" => charset = Some(text_value(&line.raw, dialect)),
            _ => {} // unknown [VERSION] keys are not written back
        }
    }
    let version = version.ok_or_else(|| PumpError::Missing {
        what: format!("key `Version` (line {})", version_section.line_no),
    })?;

    // [ALLGEM]
    let mut active_index = None;
    let mut anz_datsatz = None;
    let mut aktuell_text: Option<String> = None;
    let mut anz_text: Option<String> = None;
    for line in &allgem_section.lines {
        match line.key.as_str() {
            "Aktuell" => {
                active_index = Some(parse_usize(&line.key, &line.raw, line.line_no)?);
                aktuell_text = Some(text_value(&line.raw, dialect));
            }
            "AnzDatSatz" => {
                anz_datsatz = Some(parse_usize(&line.key, &line.raw, line.line_no)?);
                anz_text = Some(text_value(&line.raw, dialect));
            }
            _ => {} // unknown [ALLGEM] keys are not written back
        }
    }
    let allgem_numeric_text = match (aktuell_text, anz_text) {
        (Some(aktuell), Some(anz)) => Some((aktuell, anz)),
        _ => None,
    };
    let active_index = active_index.ok_or_else(|| PumpError::Missing {
        what: format!("key `Aktuell` (line {})", allgem_section.line_no),
    })?;
    let anz_datsatz = anz_datsatz.ok_or_else(|| PumpError::Missing {
        what: format!("key `AnzDatSatz` (line {})", allgem_section.line_no),
    })?;

    // [GROUPS] — `G_00`, `G_01`, … contiguous from 0, in file order.
    let mut groups = Vec::new();
    for (index, line) in groups_section.lines.iter().enumerate() {
        let expected = format!("G_{index:02}");
        if line.key != expected {
            return Err(PumpError::Parse {
                line_no: line.line_no,
                message: format!(
                    "[GROUPS] expected key `{expected}` but found `{}` — group indices must \
                     be contiguous from G_00",
                    line.key
                ),
            });
        }
        groups.push(text_value(&line.raw, dialect));
    }

    // [PUMP_*] records in file order.
    let mut pumps = Vec::new();
    for section in &sections {
        if !section.name.starts_with("PUMP_") {
            if !matches!(section.name.as_str(), "VERSION" | "ALLGEM" | "GROUPS") {
                return Err(PumpError::Parse {
                    line_no: section.line_no,
                    message: format!(
                        "unsupported section [{}] — not a PUMPKENN.dat pump catalog",
                        section.name
                    ),
                });
            }
            continue;
        }
        pumps.push(parse_pump(section, dialect, &groups)?);
    }
    if anz_datsatz != pumps.len() {
        return Err(PumpError::Parse {
            line_no: allgem_section.line_no,
            message: format!(
                "AnzDatSatz = {anz_datsatz} but the file contains {} [PUMP_*] section(s)",
                pumps.len()
            ),
        });
    }

    Ok(PumpCatalog {
        dialect,
        encoding,
        line_ending,
        version,
        charset,
        active_index,
        blank_before_allgem: allgem_section.blank_before,
        blank_before_groups: groups_section.blank_before,
        groups,
        pumps,
        // Verbatim [GROUPS] body (comments/blanks included) for byte-exact
        // writing while the labels are unchanged.
        groups_raw: Some(groups_section.content.clone()),
        allgem_numeric_text,
        header_lines,
        blank_lines_at_eof,
    })
}

/// Serialise a [`PumpCatalog`] back to `PUMPKENN.dat` bytes using its
/// own [`Dialect`], [`Encoding`] and [`LineEnding`] (see the module docs for
/// the formatting rules that make the round-trip byte-exact).
///
/// The file always ends with the line terminator after the last section line
/// and never has a trailing blank line.
pub fn write(catalog: &PumpCatalog) -> Vec<u8> {
    let mut lines: Vec<String> = Vec::new();

    // Comment header before [VERSION], verbatim.
    for line in &catalog.header_lines {
        lines.push(line.clone());
    }

    // [VERSION] first.
    let mut version_fields: Vec<(String, String)> =
        vec![("Version".into(), catalog.version.clone())];
    if let Some(charset) = &catalog.charset {
        version_fields.push(("Charset".into(), charset.clone()));
    }
    emit_section(&mut lines, "VERSION", &version_fields, catalog, 0);

    // [ALLGEM]: the files mix padded (`= 26`) and unpadded (`=0`)
    // integer renderings — reuse the stored text while it still parses to
    // the current values.
    let mut aktuell = catalog.active_index.to_string();
    if let Some((stored, _)) = &catalog.allgem_numeric_text {
        if stored.trim().parse::<usize>().ok() == Some(catalog.active_index) {
            aktuell = stored.clone();
        }
    }
    let mut anz_datsatz = catalog.pumps.len().to_string();
    if let Some((_, stored)) = &catalog.allgem_numeric_text {
        if stored.trim().parse::<usize>().ok() == Some(catalog.pumps.len()) {
            anz_datsatz = stored.clone();
        }
    }
    let allgem_fields: [(String, String); 2] = [
        ("Aktuell".into(), aktuell),
        ("AnzDatSatz".into(), anz_datsatz),
    ];
    emit_section(
        &mut lines,
        "ALLGEM",
        &allgem_fields,
        catalog,
        catalog.blank_before_allgem,
    );

    // [GROUPS]: the stored body (comments and internal blank lines included)
    // while it still parses to exactly `groups`; else render the labels.
    let groups_raw_ok = catalog
        .groups_raw
        .as_deref()
        .and_then(|content| parse_group_labels(content, catalog.dialect))
        .map(|labels| labels == catalog.groups)
        .unwrap_or(false);
    if let (true, Some(content)) = (groups_raw_ok, catalog.groups_raw.as_deref()) {
        emit_raw_section(&mut lines, "GROUPS", content, catalog.blank_before_groups);
    } else {
        let group_fields: Vec<(String, String)> = catalog
            .groups
            .iter()
            .enumerate()
            .map(|(index, label)| (format!("G_{index:02}"), label.clone()))
            .collect();
        emit_section(
            &mut lines,
            "GROUPS",
            &group_fields,
            catalog,
            catalog.blank_before_groups,
        );
    }

    // PUMP records are renumbered by position: [PUMP_00], [PUMP_01], …
    // (the distributed files are contiguous, so this is
    // byte-exact for them).
    for (index, pump) in catalog.pumps.iter().enumerate() {
        let fields = ordered_fields(pump);
        emit_section(
            &mut lines,
            &format!("PUMP_{index:02}"),
            &fields,
            catalog,
            pump.provenance.blank_lines_before,
        );
    }

    // Blank lines after the last line (an update payload ends with one).
    for _ in 0..catalog.blank_lines_at_eof {
        lines.push(String::new());
    }

    let separator = match catalog.line_ending {
        LineEnding::CrLf => "\r\n",
        LineEnding::Lf => "\n",
    };
    let mut text = lines.join(separator);
    text.push_str(separator);
    encode(&text, catalog.encoding)
}

/// Decode file bytes, detecting the encoding (module docs).
fn decode(bytes: &[u8]) -> Result<(String, Encoding)> {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let text =
            std::str::from_utf8(&bytes[3..]).map_err(|err| PumpError::Encoding(err.to_string()))?;
        return Ok((text.to_string(), Encoding::Utf8Bom));
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Ok((text.to_string(), Encoding::Utf8));
    }
    // CP1252 decodes every byte without failing; the
    // distributed file only uses ä/ö/ü, which re-encode to identical bytes.
    let (text, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
    Ok((text.into_owned(), Encoding::Cp1252))
}

/// Encode text with the catalog's encoding.
fn encode(text: &str, encoding: Encoding) -> Vec<u8> {
    match encoding {
        Encoding::Utf8 => text.as_bytes().to_vec(),
        Encoding::Utf8Bom => {
            let mut out = vec![0xEF, 0xBB, 0xBF];
            out.extend_from_slice(text.as_bytes());
            out
        }
        Encoding::Cp1252 => encoding_rs::WINDOWS_1252.encode(text).0.into_owned(),
    }
}

/// One `key=value` line of the raw file.
struct RawLine {
    /// 1-based line number (for error messages).
    line_no: usize,
    /// The key, right-trimmed (the older format pads keys with spaces before `=`).
    key: String,
    /// The raw value after the first `=` (dialect separator not stripped).
    raw: String,
}

/// One `[section]` of the raw file with its lines in order.
struct RawSection {
    /// Section name without brackets.
    name: String,
    /// 1-based line number of the `[name]` header.
    line_no: usize,
    /// Blank lines between the previous section's last line and this header.
    blank_before: usize,
    /// The section's `key=value` lines in file order (comment and blank
    /// lines are not data lines; they live in [`RawSection::content`]).
    lines: Vec<RawLine>,
    /// Every line of the section body verbatim (`\r` stripped), blanks as
    /// empty strings and comments included — the source of
    /// [`PumpCatalog::groups_raw`] for byte-exact `[GROUPS]` reproduction.
    content: Vec<String>,
}

/// Split the text into sections (blank-line tracking, key/value splitting).
///
/// Returns `(sections, header_lines, blank_lines_at_eof)`:
/// * `header_lines` — comment lines before the first section
///   (`;` lines);
/// * blank lines between lines of one section attach to that section's
///   content,
///   blanks before a section header to `blank_before`, blanks after the
///   last line to `blank_lines_at_eof`;
/// * `;` comment lines inside a section are content only, not data lines.
fn split_sections(text: &str) -> Result<(Vec<RawSection>, Vec<String>, usize)> {
    let mut sections: Vec<RawSection> = Vec::new();
    let mut header_lines: Vec<String> = Vec::new();
    // `text` ends with the line terminator, which split() turns into a final
    // empty element — that element is the position after the terminator, not
    // a blank line, so drop it before counting.
    let body = text.strip_suffix('\n').unwrap_or(text);
    let mut blanks = 0usize;
    for (index, whole) in body.split('\n').enumerate() {
        let line_no = index + 1;
        let line = whole.strip_suffix('\r').unwrap_or(whole);
        if line.is_empty() {
            blanks += 1;
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            let name = rest.strip_suffix(']').ok_or_else(|| PumpError::Parse {
                line_no,
                message: format!("section header `{line}` does not end with `]`"),
            })?;
            if name.is_empty() {
                return Err(PumpError::Parse {
                    line_no,
                    message: "empty section name".to_string(),
                });
            }
            if sections.iter().any(|s| s.name == name) {
                return Err(PumpError::Parse {
                    line_no,
                    message: format!("section [{name}] appears twice"),
                });
            }
            if sections.is_empty() && blanks > 0 {
                return Err(PumpError::Parse {
                    line_no,
                    message: format!("{blanks} blank line(s) before the first [VERSION] section"),
                });
            }
            sections.push(RawSection {
                name: name.to_string(),
                line_no,
                blank_before: blanks,
                lines: Vec::new(),
                content: Vec::new(),
            });
            blanks = 0;
            continue;
        }
        let Some(section) = sections.last_mut() else {
            // Before the first section only `;` comment lines are allowed
            // (a file header); anything else — blank
            // lines included — is an error.
            if line.starts_with(';') && blanks == 0 {
                header_lines.push(line.to_string());
                continue;
            }
            return Err(PumpError::Parse {
                line_no,
                message: format!("`{line}` appears before the first [section] header"),
            });
        };
        // Pending blanks inside the section precede this content line.
        for _ in 0..blanks {
            section.content.push(String::new());
        }
        blanks = 0;
        if line.starts_with(';') {
            // Comment line inside a section.
            section.content.push(line.to_string());
            continue;
        }
        let equals = line.find('=').ok_or_else(|| PumpError::Parse {
            line_no,
            message: format!("`{line}` is not a key=value line"),
        })?;
        let key = line[..equals].trim_end();
        if key.is_empty() {
            return Err(PumpError::Parse {
                line_no,
                message: "empty key before `=`".to_string(),
            });
        }
        if section.lines.iter().any(|l| l.key == key) {
            return Err(PumpError::Parse {
                line_no,
                message: format!("duplicate key `{key}` in [{}]", section.name),
            });
        }
        section.lines.push(RawLine {
            line_no,
            key: key.to_string(),
            raw: line[equals + 1..].to_string(),
        });
        section.content.push(line.to_string());
    }
    Ok((sections, header_lines, blanks))
}

/// Detect the dialect from text-valued keys (see module docs).
fn detect_dialect(sections: &[RawSection]) -> Dialect {
    for section in sections {
        for line in &section.lines {
            let text_key = matches!(
                line.key.as_str(),
                "Version" | "Charset" | "Name_0" | "Name2_0"
            ) || line.key.starts_with("G_");
            if text_key && line.raw.starts_with(' ') {
                return Dialect::Spaced;
            }
        }
    }
    Dialect::Legacy
}

/// Exactly one section with this name, else an error.
fn only_section<'a>(sections: &'a [RawSection], name: &str) -> Result<&'a RawSection> {
    let mut found = sections.iter().filter(|s| s.name == name);
    let first = found.next().ok_or_else(|| PumpError::Missing {
        what: format!("section [{name}]"),
    })?;
    if found.next().is_some() {
        return Err(PumpError::Parse {
            line_no: first.line_no,
            message: format!("section [{name}] appears twice"),
        });
    }
    Ok(first)
}

/// Strip the dialect's separator space (`Spaced` writes `<key> = <value>`).
fn strip_separator(raw: &str, dialect: Dialect) -> &str {
    match dialect {
        Dialect::Spaced => raw.strip_prefix(' ').unwrap_or(raw),
        Dialect::Legacy => raw,
    }
}

/// The value of a free-text key with the dialect separator removed.
fn text_value(raw: &str, dialect: Dialect) -> String {
    strip_separator(raw, dialect).to_string()
}

/// Does this (numeric) value carry padding spaces, i.e. the record uses the
/// `%8.2f`/`%3i` style?
fn has_padding(raw: &str, dialect: Dialect) -> bool {
    strip_separator(raw, dialect).starts_with(' ')
}

/// `(column, block index)` if `key` is a curve block key `W_00`, `D_01`, …
fn block_key(key: &str) -> Option<(u8, usize)> {
    let rest = key.strip_prefix("W_").or_else(|| key.strip_prefix("D_"))?;
    let column = key.as_bytes()[0];
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    rest.parse::<usize>().ok().map(|index| (column, index))
}

/// Is `key` one of the numeric record keys (used for style detection)?
fn is_numeric_key(key: &str) -> bool {
    matches!(key, "Anzahl" | "GroupNr" | "ID" | "Z_01") || block_key(key).is_some()
}

/// Parse one `[PUMP_ii]` section into a [`PumpEntry`].
fn parse_pump(section: &RawSection, dialect: Dialect, groups: &[String]) -> Result<PumpEntry> {
    let mut notes: Option<String> = None;
    let mut approval: Option<String> = None;
    let mut group_nr: Option<u32> = None;
    let mut id: Option<u32> = None;
    let mut anzahl: Option<usize> = None;
    let mut duty_point: Option<(f64, f64)> = None;
    let mut blocks: Vec<((u8, usize), Vec<f64>)> = Vec::new();
    let mut raw_fields: Vec<(String, String)> = Vec::new();
    let mut key_order: Vec<String> = Vec::with_capacity(section.lines.len());
    let mut numeric_text: Vec<(String, String)> = Vec::new();
    let mut style = NumberStyle::Unpadded;

    for line in &section.lines {
        key_order.push(line.key.clone());
        if is_numeric_key(&line.key) {
            // Original value text for the verbatim-if-unchanged writer
            // (full-precision points, producer-specific integer widths).
            numeric_text.push((line.key.clone(), text_value(&line.raw, dialect)));
        }
        if is_numeric_key(&line.key) && has_padding(&line.raw, dialect) {
            style = NumberStyle::Padded;
        }
        match line.key.as_str() {
            "Name_0" => notes = Some(text_value(&line.raw, dialect)),
            "Name2_0" => approval = Some(text_value(&line.raw, dialect)),
            "GroupNr" => group_nr = Some(parse_u32(&line.key, &line.raw, line.line_no)?),
            "ID" => id = Some(parse_u32(&line.key, &line.raw, line.line_no)?),
            "Anzahl" => anzahl = Some(parse_usize(&line.key, &line.raw, line.line_no)?),
            "Z_01" => {
                let values = parse_number_list(&line.raw, line.line_no)?;
                if values.len() != 2 {
                    return Err(PumpError::Parse {
                        line_no: line.line_no,
                        message: format!(
                            "Z_01 must hold exactly 2 numbers, found {}",
                            values.len()
                        ),
                    });
                }
                duty_point = Some((values[0], values[1]));
            }
            key => match block_key(key) {
                Some(indexed) => {
                    blocks.push((indexed, parse_number_list(&line.raw, line.line_no)?))
                }
                None => raw_fields.push((key.to_string(), text_value(&line.raw, dialect))),
            },
        }
    }

    let required = |what: &str| PumpError::Missing {
        what: format!("[{}] key `{what}` (line {})", section.name, section.line_no),
    };
    let notes = notes.ok_or_else(|| required("Name_0"))?;
    let approval = approval.unwrap_or_default();
    let group_nr = group_nr.ok_or_else(|| required("GroupNr"))?;
    let id = id.ok_or_else(|| required("ID"))?;
    let anzahl = anzahl.ok_or_else(|| required("Anzahl"))?;
    let duty_point = duty_point
        .ok_or_else(|| required("Z_01"))
        .map(|(flow, pressure)| PumpCurvePoint {
            // Legacy units → SI at the file boundary: l/min → m³/s,
            // bar → Pa (spri_model conversion constants are exact).
            flow: Flow::from_l_min(flow),
            pressure: Pressure::from_bar(pressure),
        })?;

    // Concatenate the `W_*` / `D_*` blocks in index order.
    let column_values = |column: u8| -> Result<Vec<f64>> {
        let mut column_blocks: Vec<&((u8, usize), Vec<f64>)> =
            blocks.iter().filter(|((c, _), _)| *c == column).collect();
        column_blocks.sort_by_key(|((_, index), _)| *index);
        if column_blocks.is_empty() {
            return Err(required(&format!("{}_00", char::from(column))));
        }
        Ok(column_blocks
            .into_iter()
            .flat_map(|(_, values)| values.iter().copied())
            .collect())
    };
    let flows = column_values(b'W')?;
    let pressures = column_values(b'D')?;
    if flows.len() != anzahl || pressures.len() != anzahl {
        return Err(PumpError::Parse {
            line_no: section.line_no,
            message: format!(
                "[{}] Anzahl = {anzd} but W_* holds {} and D_* holds {} value(s)",
                section.name,
                flows.len(),
                pressures.len(),
                anzd = anzahl
            ),
        });
    }
    // Legacy units → SI at the file boundary (l/min → m³/s, bar → Pa).
    let curve: Vec<PumpCurvePoint> = flows
        .into_iter()
        .zip(pressures)
        .map(|(flow, pressure)| PumpCurvePoint {
            flow: Flow::from_l_min(flow),
            pressure: Pressure::from_bar(pressure),
        })
        .collect();

    // `[PUMP_ii]` → ii (informational; the writer renumbers by position).
    let section_index = section.name["PUMP_".len()..].parse::<usize>().ok();

    // The group label's first word is the manufacturer
    // (the group is "manufacturer + pump series").
    let manufacturer = groups
        .get(group_nr as usize)
        .and_then(|label| label.split_whitespace().next())
        .map(str::to_string);

    Ok(PumpEntry {
        id,
        manufacturer,
        model: None,
        speed_rpm: None,
        curve,
        npsh_m: None,
        power_kw: None,
        source: None,
        notes,
        approval,
        group_nr,
        duty_point,
        raw_fields,
        provenance: Provenance {
            source: None,
            section_index,
            number_style: style,
            blank_lines_before: section.blank_before,
            key_order: Some(key_order),
            numeric_text: Some(numeric_text),
        },
        favourite: false,
    })
}

/// Read a required unsigned integer key.
fn parse_u32(key: &str, raw: &str, line_no: usize) -> Result<u32> {
    raw.trim().parse::<u32>().map_err(|_| PumpError::Parse {
        line_no,
        message: format!("key `{key}` = `{raw}` is not an unsigned integer"),
    })
}

/// Read a required `usize` key.
fn parse_usize(key: &str, raw: &str, line_no: usize) -> Result<usize> {
    raw.trim().parse::<usize>().map_err(|_| PumpError::Parse {
        line_no,
        message: format!("key `{key}` = `{raw}` is not an unsigned integer"),
    })
}

/// Split a comma-separated number list; every element must be a finite float.
fn parse_number_list(raw: &str, line_no: usize) -> Result<Vec<f64>> {
    let mut values = Vec::new();
    for token in raw.split(',') {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        let value = token.parse::<f64>().map_err(|_| PumpError::Parse {
            line_no,
            message: format!("`{token}` is not a number"),
        })?;
        if !value.is_finite() {
            return Err(PumpError::Parse {
                line_no,
                message: format!("`{token}` is not a finite number"),
            });
        }
        values.push(value);
    }
    Ok(values)
}

/// Emit `[name]` + its `key=value` lines into the output line list.
fn emit_section(
    out: &mut Vec<String>,
    name: &str,
    fields: &[(String, String)],
    catalog: &PumpCatalog,
    blank_before: usize,
) {
    for _ in 0..blank_before {
        out.push(String::new());
    }
    out.push(format!("[{name}]"));
    // Keys are padded to the longest key of this section
    // in the Legacy dialect; the extended dialect writes `<key> = <value>` instead.
    let width = fields
        .iter()
        .map(|(key, _)| key.chars().count())
        .max()
        .unwrap_or(0);
    for (key, value) in fields {
        match catalog.dialect {
            Dialect::Legacy => out.push(format!("{key:w$}={value}", w = width)),
            Dialect::Spaced => out.push(format!("{key} = {value}")),
        }
    }
}

/// Emit `[name]` + verbatim content lines (no field processing): used for
/// `[GROUPS]` so comment lines and internal blanks survive.
fn emit_raw_section(out: &mut Vec<String>, name: &str, content: &[String], blank_before: usize) {
    for _ in 0..blank_before {
        out.push(String::new());
    }
    out.push(format!("[{name}]"));
    out.extend(content.iter().cloned());
}

/// The group labels a verbatim `[GROUPS]` body decodes to, in order —
/// comment and blank lines skipped, keys must be the positional `G_ii`.
/// `None` = the body no longer matches the canonical shape.
fn parse_group_labels(content: &[String], dialect: Dialect) -> Option<Vec<String>> {
    let mut labels = Vec::new();
    for line in content {
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        let equals = line.find('=')?;
        let key = line[..equals].trim_end();
        if key != format!("G_{:02}", labels.len()) {
            return None;
        }
        labels.push(text_value(&line[equals + 1..], dialect));
    }
    Some(labels)
}

/// The record's fields in the stored key order (or canonical order if the
/// entry was not read from a file). Keys that no longer have a value are
/// skipped; values whose key is not in the stored order are appended.
fn ordered_fields(pump: &PumpEntry) -> Vec<(String, String)> {
    let mut remaining = canonical_fields(pump);
    let Some(order) = &pump.provenance.key_order else {
        return remaining;
    };
    let mut ordered = Vec::with_capacity(remaining.len());
    for key in order {
        if let Some(position) = remaining.iter().position(|(k, _)| k == key) {
            ordered.push(remaining.remove(position));
        }
    }
    ordered.append(&mut remaining);
    ordered
}

/// Canonical field order (matches the most common shipped order):
/// `Name_0, Anzahl, ID, GroupNr, W_*, D_*, Z_01, Name2_0`, then raw fields.
fn canonical_fields(pump: &PumpEntry) -> Vec<(String, String)> {
    let style = pump.provenance.number_style;
    let curve_len = pump.curve.len() as u64;
    let mut fields: Vec<(String, String)> = vec![
        ("Name_0".into(), pump.notes.clone()),
        (
            "Anzahl".into(),
            verbatim_int(pump, "Anzahl", curve_len, || fmt_int(curve_len, style)),
        ),
        (
            "ID".into(),
            verbatim_int(pump, "ID", u64::from(pump.id), || {
                fmt_int(u64::from(pump.id), style)
            }),
        ),
        (
            "GroupNr".into(),
            verbatim_int(pump, "GroupNr", u64::from(pump.group_nr), || {
                fmt_int(u64::from(pump.group_nr), style)
            }),
        ),
    ];
    // Curve columns: the stored block partitioning when unchanged (extended
    // records pack more than BLOCK_LEN values into one block), else the
    // canonical 10-per-block rendering.
    for column in *b"WD" {
        if let Some(blocks) = verbatim_blocks(pump, column) {
            fields.extend(blocks);
            continue;
        }
        for (index, chunk) in pump.curve.chunks(BLOCK_LEN).enumerate() {
            // SI → legacy l/min (or bar) at the file boundary (exact
            // conversion factors, `spri_model::units`); `fmt_numbers`
            // renders `%8.2f` as the file does.
            let key = format!("{}_{:02}", char::from(column), index);
            let legacy: Vec<f64> = chunk
                .iter()
                .map(|point| match column {
                    b'W' => point.flow.l_min(),
                    _ => point.pressure.bar(),
                })
                .collect();
            fields.push((key, fmt_numbers(&legacy, style)));
        }
    }
    let duty = pump.duty_point;
    fields.push((
        "Z_01".into(),
        verbatim_numbers(
            pump,
            "Z_01",
            || fmt_numbers(&[duty.flow.l_min(), duty.pressure.bar()], style),
            |values| {
                values.len() == 2
                    && Flow::from_l_min(values[0]) == duty.flow
                    && Pressure::from_bar(values[1]) == duty.pressure
            },
        ),
    ));
    fields.push(("Name2_0".into(), pump.approval.clone()));
    for (key, value) in &pump.raw_fields {
        if !fields.iter().any(|(known, _)| known == key) {
            fields.push((key.clone(), value.clone()));
        }
    }
    fields
}

/// The stored original text of a numeric field of this record, if any.
fn stored_numeric_text<'a>(pump: &'a PumpEntry, key: &str) -> Option<&'a str> {
    pump.provenance
        .numeric_text
        .as_ref()?
        .iter()
        .find(|(stored_key, _)| stored_key == key)
        .map(|(_, text)| text.as_str())
}

/// Reuse the stored integer text if it still parses to `value`, else render.
fn verbatim_int(
    pump: &PumpEntry,
    key: &str,
    value: u64,
    render: impl FnOnce() -> String,
) -> String {
    if let Some(text) = stored_numeric_text(pump, key) {
        if text.trim().parse::<u64>().ok() == Some(value) {
            return text.to_string();
        }
    }
    render()
}

/// Reuse the stored number-list text if it still parses (same rules as the
/// reader) to the values `matches` accepts — i.e. the typed data is
/// unchanged — else render canonically. This keeps producer quirks
/// byte-exact: full-precision curve points (`24.25337`), mixed separators.
fn verbatim_numbers(
    pump: &PumpEntry,
    key: &str,
    render: impl FnOnce() -> String,
    matches: impl FnOnce(&[f64]) -> bool,
) -> String {
    if let Some(text) = stored_numeric_text(pump, key) {
        if let Ok(values) = parse_number_list(text, 0) {
            if matches(&values) {
                return text.to_string();
            }
        }
    }
    render()
}

/// The stored block texts of one curve column (`W` = flow, `D` =
/// pressure), in the stored block partitioning, iff the blocks concatenate
/// to exactly the entry's typed values. The extended records pack more
/// than [`BLOCK_LEN`] values into a single block (e.g. `[PUMP_1413]` has 14
/// in `W_00`), so the stored keys *and* sizes are reused while unchanged;
/// `None` = render the canonical 10-per-block layout.
fn verbatim_blocks(pump: &PumpEntry, column: u8) -> Option<Vec<(String, String)>> {
    let prefix = char::from(column);
    let mut blocks: Vec<(usize, &str, &str)> = Vec::new();
    for (key, text) in pump.provenance.numeric_text.as_ref()? {
        let Some(rest) = key.strip_prefix(prefix).filter(|r| r.starts_with('_')) else {
            continue;
        };
        blocks.push((
            rest[1..].parse::<usize>().ok()?,
            key.as_str(),
            text.as_str(),
        ));
    }
    if blocks.is_empty() {
        return None;
    }
    blocks.sort_by_key(|(index, _, _)| *index);
    let mut values: Vec<f64> = Vec::new();
    let mut texts = Vec::with_capacity(blocks.len());
    for (_, key, text) in blocks {
        values.extend(parse_number_list(text, 0).ok()?);
        texts.push((key.to_string(), text.to_string()));
    }
    if values.len() != pump.curve.len() {
        return None;
    }
    let unchanged = pump
        .curve
        .iter()
        .zip(&values)
        .all(|(point, value)| match column {
            b'W' => Flow::from_l_min(*value) == point.flow,
            _ => Pressure::from_bar(*value) == point.pressure,
        });
    unchanged.then_some(texts)
}

/// Format an integer field in the record's style (`%3i` when padded).
fn fmt_int(value: u64, style: NumberStyle) -> String {
    match style {
        NumberStyle::Unpadded => value.to_string(),
        NumberStyle::Padded => format!("{value:3}"),
    }
}

/// Format a number list: elements joined with `,`; the first element is
/// unpadded (`%.2f`) in the `Unpadded` style, all other elements (and every
/// element of the `Padded` style) use `%8.2f`.
fn fmt_numbers(values: &[f64], style: NumberStyle) -> String {
    values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            if index == 0 && style == NumberStyle::Unpadded {
                format!("{value:.2}")
            } else {
                format!("{value:8.2}")
            }
        })
        .collect::<Vec<String>>()
        .join(",")
}
