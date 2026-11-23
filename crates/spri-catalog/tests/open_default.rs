//! The candidate default equivalent-length table (`data/equivalent_lengths/default.toml`).
//!
//! It is the production default ([`spri_catalog::default_equivalent_table`] returns it).

use spri_catalog::open_default_table;

#[test]
fn the_default_table_is_the_expected_shape() {
    let open = open_default_table().expect("default.toml parses");
    assert_eq!(open.file, "default.toml");
    assert_eq!(open.table.id, 2, "keeps the built-in table id");
    assert_eq!(open.table.rows().len(), 19);
    assert_eq!(
        open.table
            .rows()
            .iter()
            .map(|row| row.dn)
            .collect::<Vec<_>>(),
        vec![15, 20, 25, 32, 40, 50, 65, 80, 100, 125, 150, 200, 250, 300, 350, 400, 450, 500, 600]
    );
    assert_eq!(open.source.c_factor, 120.0);
    assert!(open.source.url.starts_with("https://"));
}

#[test]
fn inner_diameters_come_from_the_open_pipe_tables() {
    use spri_catalog::{inner_diameter_mm, open_pipes};

    let open = open_default_table().expect("default.toml parses");
    assert!(open_pipes().expect("pipe data").len() >= 60);
    for row in open.table.rows() {
        let (standard, series) = if row.dn <= 50 {
            ("DIN 2440", "medium")
        } else {
            ("EN 10220", "normal wall (DIN 2458, seamless)")
        };
        let published = inner_diameter_mm(standard, series, row.dn)
            .expect("pipe lookup")
            .unwrap_or_else(|| panic!("DN {} missing from {standard} {series}", row.dn));
        assert_eq!(
            row.inner_diameter_mm, published,
            "DN {}: default table and {standard} {series} disagree",
            row.dn
        );
    }
}
