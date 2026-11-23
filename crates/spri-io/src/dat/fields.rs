//! Fixed-width field helpers.
//!
//! Two directions live here:
//!
//! * **readers** apply the fixed-column `CString::Mid` + `atoi`/`atof`
//!   semantics — 0-based column offsets, missing fields yield `0`, German
//!   decimal commas are normalised to `.`;
//! * **writers** reproduce the C `printf` field shapes (`%5i`, `%10.3lf`,
//!   `%9.4f`, …) with Rust's `format!`.
//!
//! All offsets are **character** offsets into the decoded line. The exchange
//! files are single-byte encoded (CP850/CP1252), so character offsets equal the
//! file's byte offsets; the only exception is a line containing a UTF-8 `C3 xx`
//! sequence, which the reader collapses to one character (see `encoding.rs`)
//! — no known file does this.

/// Extracts `width` characters starting at `off` (0-based), clamped to the line.
pub(crate) fn slice(line: &[char], off: usize, width: usize) -> String {
    if off >= line.len() {
        return String::new();
    }
    let end = off.saturating_add(width).min(line.len());
    line[off..end].iter().collect()
}

/// `atoi(line.Mid(off, width))` — leading whitespace skipped, stops at the
/// first non-digit, missing/garbage field → `0`.
pub(crate) fn read_int(line: &[char], off: usize, width: usize) -> i32 {
    parse_int(&slice(line, off, width))
}

/// `atof(line.Mid(off, width))` — same rules as [`read_int`], plus the locale
/// fix that converts a decimal comma to `.`.
pub(crate) fn read_double(line: &[char], off: usize, width: usize) -> f64 {
    parse_double(&slice(line, off, width))
}

/// Like [`read_double`], but also reports whether the field was numeric.
///
/// `false` means the field contained non-whitespace text that `atof` would
/// silently turn into `0.0`; callers keep the `atof` value for compatibility
/// but record a diagnostic.
pub(crate) fn read_double_checked(line: &[char], off: usize, width: usize) -> (f64, bool) {
    parse_double_report(&slice(line, off, width))
}

/// `CString::Mid(off, width)` trimmed at both ends (`ReadTrimmed`).
pub(crate) fn read_str(line: &[char], off: usize, width: usize) -> String {
    slice(line, off, width).trim().to_string()
}

/// `atoi` over an arbitrary string.
fn parse_int(s: &str) -> i32 {
    let t = s.trim_start();
    let (negative, digits) = match t.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let digits: String = digits.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return 0;
    }
    let value: i64 = digits.parse().unwrap_or(i64::MAX);
    let value = if negative { -value } else { value };
    value.clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

/// `atof` over an arbitrary string: takes the longest leading number, with an
/// optional exponent, after replacing `,` with `.`.
fn parse_double(s: &str) -> f64 {
    parse_double_report(s).0
}

/// [`parse_double`] plus a flag: `false` when non-whitespace text yielded no
/// number (the silent `atof` → `0.0` case).
fn parse_double_report(s: &str) -> (f64, bool) {
    let t = s.trim_start().replace(',', ".");
    let b: Vec<char> = t.chars().collect();
    let mut i = 0;
    if i < b.len() && (b[i] == '+' || b[i] == '-') {
        i += 1;
    }
    let int_start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let mut digits = i > int_start;
    if i < b.len() && b[i] == '.' {
        i += 1;
        let frac_start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        digits |= i > frac_start;
    }
    if !digits {
        return (0.0, t.trim().is_empty());
    }
    if i < b.len() && (b[i] == 'e' || b[i] == 'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == '+' || b[j] == '-') {
            j += 1;
        }
        let exp_start = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j > exp_start {
            i = j;
        }
    }
    match b[..i].iter().collect::<String>().parse() {
        Ok(value) => (value, true),
        // The scanner produced a token `f64::from_str` rejects (e.g. a lone
        // sign) — still 0 for compatibility, but reported as invalid.
        Err(_) => (0.0, false),
    }
}

/// `%5i` / `%4i` / `%6ld` … — right-aligned integer field.
pub(crate) fn w_int(value: i32, width: usize) -> String {
    format!("{:>width$}", value, width = width)
}

/// `%10.3lf` / `%9.4f` / `%8.1lf` … — right-aligned float field with a fixed
/// number of decimals. Rust and the C runtime both round the exact binary value
/// of the `f64`, so the printed digits are identical.
pub(crate) fn w_double(value: f64, width: usize, precision: usize) -> String {
    format!(
        "{:>width$.precision$}",
        value,
        width = width,
        precision = precision
    )
}

/// The `%7.7s` water field of pipe format C: the
/// value is formatted with `"%7.1lf"` and then **truncated to 7 characters** by
/// the `%7.7s` precision, right-aligned in 7 columns. `None` = the empty string
/// the writer passes for pipes that do not touch the key node (7 spaces).
///
/// Column 16 in front of it is a literal space of the `P1     ` prefix and is
/// written by the caller, so this returns exactly 7 characters.
pub(crate) fn w_water(value: Option<f64>) -> String {
    match value {
        None => "       ".to_string(),
        Some(v) => {
            let text = format!("{:.1}", v);
            let truncated: String = text.chars().take(7).collect();
            format!("{:>7}", truncated)
        }
    }
}

/// Reads the `%7.7s` water field (columns 16–23) and returns `None` when the
/// writer left it empty.
#[cfg(test)]
pub(crate) fn read_water(line: &[char]) -> Option<f64> {
    read_water_checked(line).0
}

/// [`read_water`] plus the numeric flag; `None` and `true` for an empty
/// field, `Some(0.0)` and `false` for corrupt text.
pub(crate) fn read_water_checked(line: &[char]) -> (Option<f64>, bool) {
    let text = slice(line, 16, 8);
    if text.trim().is_empty() {
        (None, true)
    } else {
        let (value, ok) = parse_double_report(&text);
        (Some(value), ok)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn int_reads_like_atoi() {
        let line: Vec<char> = "  12  -3  42".chars().collect();
        assert_eq!(read_int(&line, 0, 4), 12);
        assert_eq!(read_int(&line, 4, 4), -3);
        assert_eq!(read_int(&line, 8, 4), 42);
        assert_eq!(read_int(&line, 100, 5), 0); // past the end → 0
                                                // atoi stops at the first character that is not a digit …
        let junk: Vec<char> = "12x34".chars().collect();
        assert_eq!(read_int(&junk, 0, 5), 12);
        // … and a field without any digit reads as 0.
        let blank: Vec<char> = "     ".chars().collect();
        assert_eq!(read_int(&blank, 0, 5), 0);
    }

    #[test]
    fn double_reads_like_atof() {
        let line: Vec<char> = " -12.500  1,5   .5".chars().collect();
        assert_eq!(read_double(&line, 0, 8), -12.5);
        assert_eq!(read_double(&line, 9, 4), 1.5); // decimal comma (§1.6)
        assert_eq!(read_double(&line, 15, 4), 0.5);
        assert_eq!(read_double(&line, 99, 10), 0.0);
    }

    #[test]
    fn checked_double_flags_corrupt_text() {
        // Non-numeric text stays atof-0.0 for compatibility but is reported;
        // empty fields are legitimate zeros.
        let line: Vec<char> = "1.5   abc      ".chars().collect();
        assert_eq!(read_double_checked(&line, 0, 5), (1.5, true));
        let (value, ok) = read_double_checked(&line, 6, 5);
        assert_eq!(value, 0.0);
        assert!(!ok, "`abc` must be reported as non-numeric");
        assert_eq!(read_double_checked(&line, 12, 5), (0.0, true));
    }

    #[test]
    fn width_shapes_match_printf() {
        assert_eq!(w_int(32, 4), "  32");
        assert_eq!(w_double(0.0, 10, 3), "     0.000");
        assert_eq!(w_double(-115.2, 8, 1), "  -115.2");
        assert_eq!(w_double(48.0, 9, 3), "   48.000");
        assert_eq!(w_double(6460.621, 9, 3), " 6460.621");
    }

    #[test]
    fn water_field_is_seven_columns() {
        assert_eq!(w_water(None), "       ");
        assert_eq!(w_water(Some(6151.2)), " 6151.2");
        // `%7.7s` truncates what `%7.1lf` produced with 8 characters.
        assert_eq!(w_water(Some(123456.7)), "123456.");
        // The reader sees columns 16–23 (column 16 is the prefix's last blank).
        let mut line = " ".repeat(16);
        line.push_str("  6151.2");
        assert_eq!(read_water(&line.chars().collect::<Vec<_>>()), Some(6151.2));
        let blank = " ".repeat(24);
        assert_eq!(read_water(&blank.chars().collect::<Vec<_>>()), None);
    }
}
