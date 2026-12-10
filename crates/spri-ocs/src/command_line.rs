//! Command lines the plugin hands back to the host (`CommandStep::Dispatch`, panel buttons).
//!
//! OCS offers a whole command line with arguments to the plugin, and when the plugin handled
//! it, also feeds the arguments as answers to the prompts of the command the line started,
//! then presses Enter (`finish_active_command`). An interactive command started by a line such
//! as `SPRI_DESIGNAREA_PICK 1|104` therefore received `1|104` and an Enter and ended at once:
//! the pick loop stopped after one pick, a dialog opened from a pick closed its command.
//!
//! Lines built here are one whitespace-free token, `VERB:payload` with `%`-escaped blanks, so
//! the host has nothing to feed. [`decode`] turns them back into `VERB payload` before the
//! plugin's dispatch.

/// `verb` with `payload` as one token (`verb` alone when the payload is empty).
///
/// Since 2026.49 the host uppercases the first word of a command line, and the first word of
/// this token is all of it: a `f=` field arrived as `F=`, a remark in capitals. Every byte that
/// uppercasing could change (lowercase and non-ASCII letters), blanks and `%` are therefore
/// written as `%HH` with uppercase hex digits, which uppercasing leaves alone.
pub fn line(verb: &str, payload: impl AsRef<str>) -> String {
    let payload = payload.as_ref().trim();
    if payload.is_empty() {
        return verb.to_string();
    }
    let mut out = String::with_capacity(verb.len() + payload.len() * 2 + 1);
    out.push_str(verb);
    out.push(':');
    for byte in payload.bytes() {
        let keep = byte.is_ascii_graphic() && byte != b'%' && !byte.is_ascii_lowercase();
        if keep {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `VERB:payload` back to `VERB payload`; any other line unchanged.
pub fn decode(cmd: &str) -> String {
    let trimmed = cmd.trim();
    let Some((verb, payload)) = trimmed.split_once(':') else {
        return cmd.to_string();
    };
    if !verb.starts_with("SPRI_") || verb.contains(char::is_whitespace) {
        return cmd.to_string();
    }
    let bytes = payload.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = bytes.get(index + 1..index + 3).and_then(|pair| {
                std::str::from_utf8(pair)
                    .ok()
                    .and_then(|text| u8::from_str_radix(text, 16).ok())
            });
            if let Some(value) = hex {
                out.push(value);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    format!("{verb} {}", String::from_utf8_lossy(&out))
}

/// A `VERB rest` line as one token ([`line`]).
pub fn single(command: impl AsRef<str>) -> String {
    let command = command.as_ref().trim();
    match command.split_once(char::is_whitespace) {
        Some((verb, rest)) if verb.starts_with("SPRI_") => line(verb, rest),
        _ => command.to_string(),
    }
}

/// `CommandStep::Dispatch` of `command` as one token.
pub fn dispatch(command: impl AsRef<str>) -> ocs_plugin_api::host::CommandStep {
    ocs_plugin_api::host::CommandStep::Dispatch(single(command))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_one_token_and_round_trip() {
        let encoded = line("SPRI_CALC_ALL", "Hall A 100%");
        assert!(!encoded.contains(' '), "{encoded}");
        assert_eq!(decode(&encoded), "SPRI_CALC_ALL Hall A 100%");
        assert_eq!(line("SPRI_CALC", ""), "SPRI_CALC");
        assert_eq!(decode("SPRI_CALC"), "SPRI_CALC");
        assert_eq!(decode("SPRI_DESIGNAREA 2"), "SPRI_DESIGNAREA 2");
        assert_eq!(
            decode(&line("SPRI_DESIGNAREA_PICK", "1|104,105")),
            "SPRI_DESIGNAREA_PICK 1|104,105"
        );
        // A payload keeps its own colons.
        assert_eq!(decode(&line("SPRI_X", "a:b c")), "SPRI_X a:b c");
    }

    /// OCS 2026.49 uppercases a command line's first word, which is the whole token.
    #[test]
    fn a_token_survives_the_host_uppercasing_it() {
        let payload = "R|50|EN10255|f=-;-;0.000000;2;1;0.045~c=120;;0.000000;Nr 1;a;Straße 5%";
        let encoded = line("SPRI_PIPE_SEGMENT", payload);
        assert!(!encoded.contains(' '), "{encoded}");
        assert_eq!(encoded.to_uppercase(), encoded, "nothing left to uppercase");
        assert_eq!(
            decode(&encoded.to_uppercase()),
            format!("SPRI_PIPE_SEGMENT {payload}")
        );
        // Tokens written by the previous encoding still decode.
        assert_eq!(decode("SPRI_X:Hall%20A%20100%25"), "SPRI_X Hall A 100%");
    }
}
