//! Message catalogs and language selection (Sprachen).
//!
//! Every user-visible string of the plugin is a catalog key such as
//! `ribbon.draw.pipe` or `msg.area.no_sprinklers`. The shipped catalogs
//! `i18n/en.toml` and `i18n/de.toml` are embedded with `include_str!`.
//! Adding a language is adding one TOML file:
//! either ship it in `i18n/` and list it in [`SHIPPED`], or drop
//! `~/.config/OpenSprink/i18n/<lang>.toml` next to the settings file. A user
//! file overrides single keys of a shipped language of the same code.
//!
//! Lookup order: chosen language, then English, then the key itself.
//!
//! The chosen language is a process-wide setting. It is **not** picked up
//! implicitly: [`init_from_environment`] (called from the plugin's `on_load`)
//! reads `~/.config/OpenSprink/settings.toml` (`language = "de"`), falling back
//! to the OS locale (`LANG` beginning with `de` selects German). Until then,
//! and in all tests, the language is English.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Display;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};

/// Language code of the fallback catalog.
pub const FALLBACK_LANGUAGE: &str = "en";

/// Shipped catalogs: `(language code, TOML source)`. Add new languages here.
pub const SHIPPED: &[(&str, &str)] = &[
    ("en", include_str!("../i18n/en.toml")),
    ("de", include_str!("../i18n/de.toml")),
];

/// Environment variable overriding the configuration directory (tests, portable use).
pub const CONFIG_DIR_ENV: &str = "OPENSPRINK_CONFIG_DIR";

/// One loaded language: key to message.
#[derive(Debug, Default)]
pub struct Catalog {
    messages: HashMap<String, &'static str>,
}

impl Catalog {
    /// Parse a catalog from TOML text (`key = "message"` lines, optional
    /// `[section]` headers that prefix the keys, `#` comments).
    pub fn parse(source: &str) -> Self {
        let messages = parse_pairs(source)
            .into_iter()
            .map(|(key, value)| (key, &*Box::leak(value.into_boxed_str())))
            .collect();
        Catalog { messages }
    }

    /// Message for a key, if present.
    pub fn get(&self, key: &str) -> Option<&'static str> {
        self.messages.get(key).copied()
    }

    /// All keys of this catalog.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.messages.keys().map(String::as_str)
    }

    fn merge(&mut self, other: Catalog) {
        self.messages.extend(other.messages);
    }
}

/// Parse the supported TOML subset into `(dotted key, string value)` pairs.
///
/// Only single-line basic strings are supported (escapes `\"`, `\\`, `\n`,
/// `\t`, `\uXXXX`); lines that do not parse are skipped.
pub fn parse_pairs(source: &str) -> Vec<(String, String)> {
    let mut prefix = String::new();
    let mut pairs = Vec::new();
    for line in source.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(section) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            prefix = format!("{}.", section.trim());
            continue;
        }
        let Some((key, rest)) = line.split_once('=') else {
            continue;
        };
        if let Some(value) = parse_string(rest.trim()) {
            pairs.push((format!("{prefix}{}", key.trim().trim_matches('"')), value));
        }
    }
    pairs
}

/// Parse one basic string literal (text after `=`), ignoring a trailing comment.
fn parse_string(text: &str) -> Option<String> {
    let mut chars = text.strip_prefix('"')?.chars();
    let mut out = String::new();
    loop {
        match chars.next()? {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                _ => return None,
            },
            c => out.push(c),
        }
    }
}

/// Escape a message for writing back as a TOML basic string.
fn escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
}

/// Configuration directory (`~/.config/OpenSprink`), if it can be determined.
pub fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(CONFIG_DIR_ENV) {
        return Some(PathBuf::from(dir));
    }
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir).join("OpenSprink"));
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config").join("OpenSprink"))
}

fn settings_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("settings.toml"))
}

fn user_catalog_path(language: &str) -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("i18n").join(format!("{language}.toml")))
}

/// Shipped catalog source for a language code.
fn shipped_source(language: &str) -> Option<&'static str> {
    SHIPPED
        .iter()
        .find(|(code, _)| *code == language)
        .map(|(_, source)| *source)
}

/// Load a language: the shipped catalog, overlaid by the user file if present.
fn load_catalog(language: &str) -> Catalog {
    let mut catalog = shipped_source(language)
        .map(Catalog::parse)
        .unwrap_or_default();
    if let Some(text) = user_catalog_path(language).and_then(|p| std::fs::read_to_string(p).ok()) {
        catalog.merge(Catalog::parse(&text));
    }
    catalog
}

type CatalogCache = Mutex<HashMap<String, &'static Catalog>>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Loaded catalog for a language (cached; catalogs live for the process).
pub fn catalog(language: &str) -> &'static Catalog {
    static CACHE: OnceLock<CatalogCache> = OnceLock::new();
    let mut cache = lock(CACHE.get_or_init(Default::default));
    cache
        .entry(language.to_string())
        .or_insert_with(|| Box::leak(Box::new(load_catalog(language))))
}

fn current_cell() -> &'static Mutex<String> {
    static CURRENT: OnceLock<Mutex<String>> = OnceLock::new();
    CURRENT.get_or_init(|| Mutex::new(FALLBACK_LANGUAGE.to_string()))
}

/// The active language code.
pub fn language() -> String {
    lock(current_cell()).clone()
}

/// Select the active language (a code from [`available_languages`]; unknown
/// codes simply fall back to English per key).
pub fn set_language(code: &str) {
    *lock(current_cell()) = code.trim().to_ascii_lowercase();
}

/// Language codes that can be chosen: shipped plus user override files.
pub fn available_languages() -> Vec<String> {
    let mut codes: BTreeSet<String> = SHIPPED.iter().map(|(c, _)| c.to_string()).collect();
    let dir = config_dir().map(|d| d.join("i18n"));
    for entry in dir
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .flatten()
    {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "toml") {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                codes.insert(stem.to_ascii_lowercase());
            }
        }
    }
    let mut ordered: Vec<String> = SHIPPED.iter().map(|(c, _)| c.to_string()).collect();
    for code in codes {
        if !ordered.contains(&code) {
            ordered.push(code);
        }
    }
    ordered
}

/// Display name of a language in its own language (`lang.name` key).
pub fn language_name(code: &str) -> String {
    catalog(code)
        .get("lang.name")
        .map_or_else(|| code.to_string(), str::to_string)
}

/// Message for `key` in an explicit language (chosen, then English, then the key).
pub fn t_in(language: &str, key: &'static str) -> &'static str {
    catalog(language)
        .get(key)
        .or_else(|| catalog(FALLBACK_LANGUAGE).get(key))
        .unwrap_or(key)
}

/// Message for `key` in the active language.
pub fn t(key: &'static str) -> &'static str {
    t_in(&language(), key)
}

/// Replace `{name}` placeholders in `template` with the given values in a
/// single pass (a value that itself contains `{x}` is never expanded again;
/// unknown placeholders stay as they are).
pub fn substitute(template: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let tail = &rest[open..];
        match tail.find('}') {
            Some(close) => {
                let name = &tail[1..close];
                match args.iter().find(|(candidate, _)| *candidate == name) {
                    Some((_, value)) => out.push_str(&value.to_string()),
                    None => out.push_str(&tail[..=close]),
                }
                rest = &tail[close + 1..];
            }
            None => {
                out.push_str(tail);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// Message with `{name}` placeholders filled, in an explicit language.
pub fn tf_in(language: &str, key: &'static str, args: &[(&str, &dyn Display)]) -> String {
    substitute(t_in(language, key), args)
}

/// Message with `{name}` placeholders filled, in the active language.
pub fn tf(key: &'static str, args: &[(&str, &dyn Display)]) -> String {
    substitute(t(key), args)
}

/// `german` when the active language is German, else `english`. For data that
/// ships exactly two texts (an English and a German one); every other language
/// falls back to English.
pub fn pick<'a>(english: &'a str, german: &'a str) -> &'a str {
    if language() == "de" {
        german
    } else {
        english
    }
}

/// Language from the OS locale value (`de_DE.UTF-8` gives `de`, anything else `en`).
pub fn language_from_locale(locale: &str) -> &'static str {
    if locale.to_ascii_lowercase().starts_with("de") {
        "de"
    } else {
        FALLBACK_LANGUAGE
    }
}

/// Language stored in the user settings file, if any.
pub fn stored_language() -> Option<String> {
    let text = std::fs::read_to_string(settings_path()?).ok()?;
    parse_pairs(&text)
        .into_iter()
        .find(|(key, _)| key == "language")
        .map(|(_, value)| value)
        .filter(|value| !value.is_empty())
}

/// Language the plugin should start with: settings file, else OS locale.
pub fn preferred_language() -> String {
    stored_language().unwrap_or_else(|| {
        let locale = std::env::var("LC_ALL")
            .ok()
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var("LANG").ok())
            .unwrap_or_default();
        language_from_locale(&locale).to_string()
    })
}

/// Select the preferred language (call once when the plugin loads).
pub fn init_from_environment() {
    set_language(&preferred_language());
}

/// [`init_from_environment`] at most once per process (the plugin entry points
/// call this; later [`set_language`] calls from the options dialog win).
///
/// Unit tests skip the environment lookup so they stay deterministic (English).
pub fn init_once() {
    static DONE: std::sync::Once = std::sync::Once::new();
    if !cfg!(test) {
        DONE.call_once(init_from_environment);
    }
}

/// Make `code` the active language and store it as `language = "<code>"` in the
/// user settings file (other keys kept). The language stays active for the
/// session even when saving fails; the error text is returned.
pub fn save_language(code: &str) -> Result<(), String> {
    set_language(code);
    let path = settings_path().ok_or_else(|| "no configuration directory".to_string())?;
    write_language(&path, code)
}

/// Write `language = "<code>"` into the settings file at `path`, keeping
/// every other key and creating the directory when needed.
pub fn write_language(path: &std::path::Path, code: &str) -> Result<(), String> {
    let mut pairs: Vec<(String, String)> = std::fs::read_to_string(path)
        .map(|text| parse_pairs(&text))
        .unwrap_or_default();
    pairs.retain(|(key, _)| key != "language");
    pairs.insert(
        0,
        ("language".to_string(), code.trim().to_ascii_lowercase()),
    );
    let body: String = pairs
        .iter()
        .map(|(k, v)| format!("{k} = \"{}\"\n", escape(v)))
        .collect();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, body).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sections_escapes_and_comments() {
        let c = Catalog::parse("# c\na.b = \"x\\ty \\\"q\\\" \\u00e4\"\n[sec]\nk = \"v\"\n");
        assert_eq!(c.get("a.b"), Some("x\ty \"q\" ä"));
        assert_eq!(c.get("sec.k"), Some("v"));
    }

    #[test]
    fn every_key_exists_in_every_shipped_language() {
        let catalogs: Vec<(&str, Catalog)> = SHIPPED
            .iter()
            .map(|(code, src)| (*code, Catalog::parse(src)))
            .collect();
        let all: BTreeSet<&str> = catalogs.iter().flat_map(|(_, c)| c.keys()).collect();
        for (code, catalog) in &catalogs {
            for key in &all {
                assert!(catalog.get(key).is_some(), "key {key} missing in {code}");
            }
        }
    }

    #[test]
    fn placeholders_match_between_languages() {
        let names = |message: &str| {
            let mut found: Vec<String> = message
                .split('{')
                .skip(1)
                .filter_map(|s| s.split_once('}').map(|(n, _)| n.to_string()))
                .collect();
            found.sort();
            found.dedup();
            found
        };
        let en = Catalog::parse(shipped_source("en").unwrap_or(""));
        let mut mismatches = Vec::new();
        for (code, src) in SHIPPED {
            let other = Catalog::parse(src);
            for key in en.keys() {
                let (left, right) = (en.get(key).unwrap_or(""), other.get(key).unwrap_or(""));
                if names(left) != names(right) {
                    mismatches.push(format!("{key} ({code}): {left:?} vs {right:?}"));
                }
            }
        }
        assert!(
            mismatches.is_empty(),
            "placeholder mismatches:\n{}",
            mismatches.join("\n")
        );
    }

    /// Every `"area.topic"` literal in the sources whose first segment is a
    /// catalog area must be a catalog key (catches typos and missing entries).
    #[test]
    fn every_key_used_in_the_sources_exists_in_the_english_catalog() {
        fn visit(dir: &std::path::Path, files: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    visit(&path, files);
                } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("i18n.rs")
                {
                    files.push(path);
                }
            }
        }
        // Dotted literals that are persisted data keys, not catalog keys.
        const DATA_KEYS: &[&str] = &[
            "design.report",
            "design.check",
            "calc.results_stale",
            "calc.stamped_ids",
        ];
        let en = Catalog::parse(shipped_source("en").unwrap_or(""));
        let areas: BTreeSet<&str> = en.keys().filter_map(|key| key.split('.').next()).collect();
        let mut files = Vec::new();
        visit(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        let mut missing = Vec::new();
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            for line in text.lines().filter(|l| !l.trim_start().starts_with("//")) {
                for literal in line.split('"').skip(1).step_by(2) {
                    let is_key = literal.contains('.')
                        && literal.chars().all(|c| {
                            c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.'
                        })
                        && !literal.starts_with('.')
                        && !literal.ends_with('.')
                        && literal.split('.').next().is_some_and(|a| areas.contains(a));
                    if is_key && en.get(literal).is_none() && !DATA_KEYS.contains(&literal) {
                        missing.push(format!("{}: {literal}", file.display()));
                    }
                }
            }
        }
        assert!(
            missing.is_empty(),
            "keys missing in en.toml:\n{}",
            missing.join("\n")
        );
    }

    #[test]
    fn fallback_chain_ends_at_the_key() {
        assert_eq!(t_in("xx", "no.such.key"), "no.such.key");
        assert_eq!(t_in("xx", "lang.name"), "English");
        assert_eq!(t_in("de", "lang.name"), "Deutsch");
    }

    #[test]
    fn substitutes_named_placeholders() {
        assert_eq!(
            substitute("a {x} b {y}", &[("x", &1), ("y", &"z")]),
            "a 1 b z"
        );
    }

    #[test]
    fn substitution_is_single_pass_and_keeps_unknown_placeholders() {
        // A value containing a placeholder is not expanded a second time.
        assert_eq!(
            substitute("{a} {b}", &[("a", &"{b}"), ("b", &"B")]),
            "{b} B"
        );
        assert_eq!(substitute("{missing} {a", &[("a", &1)]), "{missing} {a");
    }

    #[test]
    fn german_messages_come_from_the_german_catalog() {
        assert_eq!(
            tf_in("de", "report.no_results", &[]),
            "SPRI: keine Ergebnisse"
        );
        assert_eq!(tf_in("en", "report.no_results", &[]), "SPRI: no results");
    }

    #[test]
    fn settings_writer_keeps_other_keys_and_replaces_the_language() {
        let dir = std::env::temp_dir().join(format!("spri-i18n-test-{}", std::process::id()));
        let path = dir.join("settings.toml");
        let _ = std::fs::remove_dir_all(&dir);
        write_language(&path, "DE").expect("write");
        std::fs::write(
            &path,
            format!(
                "{}other = \"x\"\n",
                std::fs::read_to_string(&path).unwrap_or_default()
            ),
        )
        .expect("append");
        write_language(&path, "en").expect("rewrite");
        let pairs = parse_pairs(&std::fs::read_to_string(&path).unwrap_or_default());
        assert_eq!(
            pairs,
            vec![
                ("language".to_string(), "en".to_string()),
                ("other".to_string(), "x".to_string())
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn locale_detection() {
        assert_eq!(language_from_locale("de_DE.UTF-8"), "de");
        assert_eq!(language_from_locale("en_US.UTF-8"), "en");
        assert_eq!(language_from_locale(""), "en");
    }
}
