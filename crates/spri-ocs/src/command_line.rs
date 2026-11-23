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
pub fn line(verb: &str, payload: impl AsRef<str>) -> String {
    let payload = payload.as_ref().trim();
    if payload.is_empty() {
        return verb.to_string();
    }
    let mut out = String::with_capacity(verb.len() + payload.len() + 1);
    out.push_str(verb);
    out.push(':');
    for character in payload.chars() {
        match character {
            '%' => out.push_str("%25"),
            ' ' => out.push_str("%20"),
            '\t' => out.push_str("%09"),
            '\n' => out.push_str("%0A"),
            '\r' => out.push_str("%0D"),
            other => out.push(other),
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
    let mut out = String::with_capacity(trimmed.len());
    out.push_str(verb);
    out.push(' ');
    let mut chars = payload.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '%' {
            let code: String = chars.clone().take(2).collect();
            let decoded = match code.as_str() {
                "25" => Some('%'),
                "20" => Some(' '),
                "09" => Some('\t'),
                "0A" => Some('\n'),
                "0D" => Some('\r'),
                _ => None,
            };
            if let Some(decoded) = decoded {
                out.push(decoded);
                chars.next();
                chars.next();
                continue;
            }
        }
        out.push(character);
    }
    out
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
}
