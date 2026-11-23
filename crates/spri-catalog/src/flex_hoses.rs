//! Flexible sprinkler hoses (flexible drops): manufacturer-published equivalent lengths per
//! hose length and approval standard, from `data/flex_hoses/<maker>.toml` (public documents,
//! sources in each file; format described beside the data files).
//!
//! The files use a small TOML subset read here line by line (like `open_valves`): top-level
//! `manufacturer`, `[[model]]` with `id`/`name`/`nominal_size`, `[[model.length]]` with
//! `length_mm` and the inline table `equivalent_length_m = { ul = …, fm = …, vds = … }`.
//! Every other key and the `[model.source]` section are documentation and skipped.

use std::collections::BTreeMap;
use std::sync::OnceLock;

/// One hose length of a model.
#[derive(Debug, Clone, PartialEq)]
pub struct FlexLength {
    /// Nominal hose length, mm.
    pub length_mm: u32,
    /// Equivalent length in metres per standard key (`ul`, `fm`, `vds`, `lpcb`, …).
    pub equivalent_length_m: BTreeMap<String, f64>,
}

/// One hose model.
#[derive(Debug, Clone, PartialEq)]
pub struct FlexModel {
    /// Stable id, unique across the catalogue.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Manufacturer.
    pub manufacturer: String,
    /// Hose/outlet size as published.
    pub nominal_size: String,
    /// The lengths, as published.
    pub lengths: Vec<FlexLength>,
}

const FILES: &[(&str, &str)] = &[
    (
        "easyflex.toml",
        include_str!("../data/flex_hoses/easyflex.toml"),
    ),
    (
        "flexhead.toml",
        include_str!("../data/flex_hoses/flexhead.toml"),
    ),
    (
        "hdfire.toml",
        include_str!("../data/flex_hoses/hdfire.toml"),
    ),
    (
        "rapidrop.toml",
        include_str!("../data/flex_hoses/rapidrop.toml"),
    ),
    (
        "reliable.toml",
        include_str!("../data/flex_hoses/reliable.toml"),
    ),
    (
        "sprinkflex.toml",
        include_str!("../data/flex_hoses/sprinkflex.toml"),
    ),
    ("tyco.toml", include_str!("../data/flex_hoses/tyco.toml")),
    (
        "victaulic.toml",
        include_str!("../data/flex_hoses/victaulic.toml"),
    ),
    (
        "viking.toml",
        include_str!("../data/flex_hoses/viking.toml"),
    ),
    (
        "witzenmann.toml",
        include_str!("../data/flex_hoses/witzenmann.toml"),
    ),
];

/// Every hose model, sorted by manufacturer then name.
pub fn flex_hoses() -> &'static [FlexModel] {
    static MODELS: OnceLock<Vec<FlexModel>> = OnceLock::new();
    MODELS.get_or_init(|| {
        let mut models: Vec<FlexModel> = FILES.iter().flat_map(|(_, text)| parse(text)).collect();
        models.sort_by(|a, b| (&a.manufacturer, &a.name).cmp(&(&b.manufacturer, &b.name)));
        models
    })
}

/// The model with `id`.
pub fn flex_hose(id: &str) -> Option<&'static FlexModel> {
    flex_hoses().iter().find(|model| model.id == id)
}

/// Standard key of a project standard label (`VdS` → `vds`, `NFPA …` → `ul`, `FM …` → `fm`).
pub fn standard_key(standard_label: &str) -> &'static str {
    let label = standard_label.to_ascii_lowercase();
    if label.contains("fm") {
        "fm"
    } else if label.contains("nfpa") || label.contains("ul") {
        "ul"
    } else {
        "vds"
    }
}

/// Equivalent length (m) of hose `id` at `length_mm` for the project standard, if published.
pub fn flex_equivalent_length_m(id: &str, length_mm: u32, standard_label: &str) -> Option<f64> {
    let key = standard_key(standard_label);
    flex_hose(id)?
        .lengths
        .iter()
        .find(|length| length.length_mm == length_mm)?
        .equivalent_length_m
        .get(key)
        .copied()
}

fn string_value(value: &str) -> String {
    value.trim().trim_matches('"').to_string()
}

fn parse(text: &str) -> Vec<FlexModel> {
    let mut manufacturer = String::new();
    let mut models: Vec<FlexModel> = Vec::new();
    // 0 = top level, 1 = model, 2 = model length, 3 = other section (skipped).
    let mut section = 0;
    for raw in text.lines() {
        let line = raw.split(" #").next().unwrap_or("").trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match line {
            "[[model]]" => {
                models.push(FlexModel {
                    id: String::new(),
                    name: String::new(),
                    manufacturer: manufacturer.clone(),
                    nominal_size: String::new(),
                    lengths: Vec::new(),
                });
                section = 1;
                continue;
            }
            "[[model.length]]" => {
                if let Some(model) = models.last_mut() {
                    model.lengths.push(FlexLength {
                        length_mm: 0,
                        equivalent_length_m: BTreeMap::new(),
                    });
                }
                section = 2;
                continue;
            }
            _ if line.starts_with('[') => {
                section = 3;
                continue;
            }
            _ => {}
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        match (section, key) {
            (0, "manufacturer") => manufacturer = string_value(value),
            (1, "id") => {
                if let Some(model) = models.last_mut() {
                    model.id = string_value(value);
                }
            }
            (1, "name") => {
                if let Some(model) = models.last_mut() {
                    model.name = string_value(value);
                }
            }
            (1, "nominal_size") => {
                if let Some(model) = models.last_mut() {
                    model.nominal_size = string_value(value);
                }
            }
            (2, "length_mm") => {
                if let Some(length) = models.last_mut().and_then(|m| m.lengths.last_mut()) {
                    length.length_mm = value.parse::<f64>().map(|v| v.round() as u32).unwrap_or(0);
                }
            }
            (2, "equivalent_length_m") => {
                if let Some(length) = models.last_mut().and_then(|m| m.lengths.last_mut()) {
                    let inner = value.trim_start_matches('{').trim_end_matches('}');
                    for pair in inner.split(',') {
                        if let Some((standard, number)) = pair.split_once('=') {
                            if let Ok(number) = number.trim().parse::<f64>() {
                                if number.is_finite() && number > 0.0 {
                                    length
                                        .equivalent_length_m
                                        .insert(standard.trim().to_ascii_lowercase(), number);
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    // A model without an id or without any usable length is not offered.
    for model in &mut models {
        model
            .lengths
            .retain(|length| length.length_mm > 0 && !length.equivalent_length_m.is_empty());
    }
    models.retain(|model| !model.id.is_empty() && !model.lengths.is_empty());
    models
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_loads_with_unique_ids() {
        let models = flex_hoses();
        assert!(models.len() >= 40, "{} models", models.len());
        let mut ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), before, "duplicate model ids");
        for (file, text) in FILES {
            assert!(!parse(text).is_empty(), "{file} yields no model");
        }
    }

    #[test]
    fn lookup_by_standard() {
        let model = flex_hoses()
            .iter()
            .find(|m| {
                m.lengths
                    .iter()
                    .any(|l| l.equivalent_length_m.contains_key("ul"))
            })
            .expect("a UL-listed hose");
        let length = model
            .lengths
            .iter()
            .find(|l| l.equivalent_length_m.contains_key("ul"))
            .expect("length");
        assert_eq!(
            flex_equivalent_length_m(&model.id, length.length_mm, "NFPA 13"),
            length.equivalent_length_m.get("ul").copied()
        );
        assert_eq!(standard_key("VdS CEA 4001"), "vds");
        assert_eq!(standard_key("FM Global"), "fm");
    }
}
