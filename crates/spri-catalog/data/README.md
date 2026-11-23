# Open manufacturer data (`spri-catalog/data`)

This directory holds the open replacement data built from manufacturers'
public datasheets. Nothing here is copied from a vendor's shipped data file.

## Pumps — `pumps/<manufacturer>.json`

Each file is the **native pump-catalog JSON format** of
`spri_catalog::pumps` (`{"schema_version": 2, "catalog": {…}}`), so it loads
directly with `PumpCatalog::from_json`. Curves are stored in SI, exactly like
the native format requires:

* `flow` in m³/s,
* `pressure` in Pa (water, ρ = 1000 kg/m³, g = 9.80665 m/s²: `p = H · 9806.65`),
* `npsh_m` in m, `power_kw` in kW, `speed_rpm` in 1/min.

On top of the native entry fields, every pump carries a `source` object:

```json
"source": {
  "url": "https://…",
  "retrieved": "2026-11-12",
  "document": "manufacturer document title",
  "revision": "document revision",
  "method": "table" | "digitised",
  "page": "printed page (digitised curves)",
  "table": "table name (tabulated values)",
  "notes": "how the curve was obtained"
}
```

The current loader ignores unknown JSON keys (the struct has no
`deny_unknown_fields`), so these files load unchanged; see
the open-data loader for the small change that would keep
`source` when a catalog is re-serialised.

IDs are unique **inside one file** and use fixed ranges so the files can later
be concatenated without collisions:

| file | manufacturer | ids |
|---|---|---|
| `ksb.json` | KSB | 1–99 |
| `grundfos.json` | Grundfos | 101–199 |
| `wilo.json` | Wilo | 201–299 |
| `ebara.json` | Ebara | 301–399 |
| `spp.json` | SPP | 401–499 |

`group_nr` always points at `groups[1]`; `groups[0]` is `"Alle"` for compatibility
with the legacy catalogs.

### Curve provenance

* **`table`** — every point was copied from a flow/head table in the cited
  PDF (Grundfos impeller/motor table only supplies speed/power; see
  `digitised` below for their curves). Wilo, Ebara and SPP files are fully
  tabulated. Blank cells in an Ebara row mean the model is not published at
  that flow and are omitted, not interpolated.
* **`digitised`** — KSB Multitec A SX and Grundfos Fire NKF curves were read
  from the vector paths of the published Q-H charts (`pdftocairo -svg`),
  calibrated against the printed gridlines, and sampled at fixed intervals
  (KSB 250 l/min, Grundfos at the printed flow ticks). The `source.notes`
  field of each record states this; no point was extrapolated beyond the
  printed curve.

`duty_point` is `(0, 0)` where the document does not publish a rated duty
point; for SPP it is the published rated point (2500 US gpm / 103 psi).
`approval` contains the published VdS/EN/FM identifier, or the applicable
standard when no approval number is printed.

## Premix — `premix/<manufacturer>.toml`

A deliberately small TOML subset (no inline tables, no dates) so a loader can
reuse the same style as `open_tables.rs`:

```toml
schema = 1
manufacturer = "…"

[[product]]
name = "…"
concentrate_type = "…"
mixing_ratio_percent = 3.0
mixing_ratio_note = "…"
density_kg_m3 = 1020.0
density_temperature_c = 20.0
density_note = "…"
# optional when the datasheet prints a range:
density_min_kg_m3 = …
density_max_kg_m3 = …
viscosity_basis = "dynamic" | "kinematic"
viscosity_newtonian = true | false
viscosity_note = "…"
viscosity_temperature_c = [ … ]
viscosity_shear_rate_1_s = [ … ]
viscosity_pa_s = [ … ]        # dynamic basis
# or, for a kinematic basis:
viscosity_mm2_s = [ … ]
# or a printed range without individual points:
kinematic_viscosity_mm2_s_min = …
kinematic_viscosity_mm2_s_max = …

[product.source]
url = "https://…"
retrieved = "2026-11-12"
document = "…"
revision = "…"
method = "table"
table = "…"
```

All values are transcribed as printed. `density_kg_m3` is the published
single value, or the midpoint of a printed range when the sheet gives only a
range; the midpoint is marked in `density_note` and the bounds are kept. A
kinematic viscosity is left kinematic; a loader that needs dynamic viscosity
must multiply it by the published density (the `viscosity_note` says so).
Where a sheet prints no shear rate (e.g. a single Cannon–Fenske value), the
point carries `shear_rate = 0.0`, meaning "not stated", rather than an
invented rate.

The files are data only and are read by `spri_catalog::open_premix`.
`tests/open_mfr_data.rs` defines the format contract.

## Sources

See the open-data loader notes for the per-manufacturer source table.

## Valves — `valves/<manufacturer>.toml`

Open equivalent lengths for check valves (`check`), wet alarm valves
(`wet_alarm`), dry alarm valves (`dry_alarm`) and deluge valves (`deluge`),
transcribed from public manufacturer datasheets. The
loader is `spri_catalog::open_valves` (`open_valves()`,
`open_valves_by_kind()`, `open_valves_by_manufacturer()`, `open_valve()`).

```toml
schema = 1
manufacturer = "Viking"

[[valve]]
name = "Swing Check Valve Model D-1/G-1"
kind = "check"                 # check | wet_alarm | dry_alarm | deluge
dn = 65
equivalent_length_m = 1.8      # as printed
basis_c = 120                  # C the printed value refers to
cv = 0.0                       # optional, US gpm at 1 psi
kv_m3_h = 0.0                  # optional, m3/h at 1 bar
source_url = "https://…"
source_retrieved = "2026-11-13"
source_document = "…"
source_revision = "…"
source_page = "p. 1"
source_table = "Table 1"
source_method = "published"    # or converted_hw120
notes = "…"
```

Every record carries its own source. `OpenValve::as_c120()` converts a
C = 100 record to the C = 120 basis with
`L120 = L100 · (120/100)^1.852`; stored values are never rewritten. Records
marked `converted_hw120` (Victaulic Series 716) publish only Kv, so the file
stores the C = 120 length computed at the EN 10220 normal-wall bore with the
formula in the file header.

The Minimax sheets cover the wet (NMX), dry (TMX) and deluge (FSX/SPV-FSX)
families. The check-valve values are not reproduced by one public product;
the candidate families are listed in `equivalent_lengths/REFERENCES.md`.

## Pipes — `pipes/<manufacturer>.toml`

Published outside diameter, wall and inside diameter per DN and series. The
loader is `spri_catalog::open_pipes` (`open_pipes()`, `open_pipe_series()`,
`inner_diameter_mm()`).

```toml
schema = 1
manufacturer = "Georg Fischer"
standard = "EN 10255"
series = "medium"
source_url = "https://…"
source_retrieved = "2026-11-13"
source_document = "…"
source_revision = "…"
source_page = "p. 74"
source_table = "…"
source_method = "table"

[[pipe]]
dn = 25
od_mm = 33.7
wall_mm = 3.2
id_mm = 27.3
```

Files: `georg_fischer.toml` and `georg_fischer_heavy.toml` (EN 10255,
DN6–DN100), `tata_steel.toml` and `tata_steel_heavy.toml` (EN 10255,
DN15–DN150), `en10220_normal_wall.toml` (DIN 2458 welded normal wall,
DN10–DN600), `en10220_seamless_normal_wall.toml` (DIN 2448 seamless normal
wall, DN6–DN600) and `din_2440_medium.toml` (DIN 2440 medium threaded tube,
DN6–DN125).
The DN25 value is `33.7 − 2 × 3.2 = 27.3 mm`, the EN 10255 medium bore. The
normal-wall file reproduces the DN32–DN600 bores used by sprinkler practice.
Nothing here changes a calculation default.
