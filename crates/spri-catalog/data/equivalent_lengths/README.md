# Open equivalent-length tables (`data/equivalent_lengths/`)

These files are the **publishable** replacement for the built-in equivalent-length
tables. They contain only values transcribed from public sources. The loader is `spri-catalog::open_tables`
(`open_equivalent_tables()` / `open_equivalent_table(id)`), which compiles the
files in with `include_str!`.

## Format

A deliberately small TOML subset: top-level `key = value`, strings, numbers and
(nested) arrays. Comments start with `#`.

| key | meaning |
|---|---|
| `id` | 1-based table id (the number a project file stores as `conversionTableID`) |
| `slug` | stable identifier used in code/tests |
| `name` | human title |
| `material` | pipe material |
| `standard`, `edition`, `table` | the published source |
| `source_url`, `retrieved` | public URL and retrieval date |
| `units` | unit of the equivalent lengths (always `m`) |
| `c_factor` | Hazen-Williams C named by the table title (120 / 140 / 150) |
| `base_c` | C the printed values refer to (120 for VdS/FM; the calculator applies `(C/120)^1.85`) |
| `dn_semantics` | what the `dn` key means (`DN` for steel, `OD` for plastic pipe) |
| `columns` | fixed column list, verified by the loader |
| `rows` | arrays of 10 numbers |

Row columns, in order:

```
dn, inner_diameter_mm, tee_m, elbow_welded_m, elbow_m,
gate_m, check_m, wet_alarm_m, dry_alarm_m, deluge_m
```

`dn` and `inner_diameter_mm` are in mm; the six equivalent lengths are in m.
This matches `spri_catalog::aequival::TableRow`. A blank cell in a printed
source table is stored as `0.0` (0 means "no value at this size").

## Sources

* **01–03, 05, 06, 08–11** — VdS CEA 4001:2010-11 (04), equivalent-length table
  "Äquivalentlänge von Formstücken und Ventilen" (C = 120). Printed
  columns DN 20–250; DN 125 is not printed and is linearly interpolated per the
  table's footnote 1. The VdS rows map to `T_`, `B_`, `W_`, `S_` and `K_`; it
  has no separate wet/dry/deluge columns. `N_`/`R_`/`P_` are the Minimax
  NMX/TMX/FSX product values (see `data/valves/minimax.toml`), 0 where the
  product range has no such size. The 45° threaded elbow row is not part of
  this model.
* **04** — FM Global Property Loss Prevention Data Sheet 3-0 (2010-03),
  "Hydraulics of Fire Protection Systems", Table 12(a) "Equivalent Pipe Length
  Table, m (C=120)", pp. 60–61.
* **07** — aquatherm red pipe catalogue, "Equivalent lengths for the aquatherm
  red sprinkler pipe system", pp. 20–21 (C = 150). The catalogue's 90° elbow
  value is used for both `B_` and `W_`; its socket and 45° rows are not part of
  this model.

Inner diameters are computed as `OD − 2·wall` from the cited pipe-dimension
tables:

* EN 10255 medium and EN 10220 seamless/welded normal wall: Sikla "Rohre
  (Abmessungen und Gewichte)", 2019-10, pp. 17.1–17.3.
* DIN 2463 stainless: same document, p. 17.9.
* DIN 8074 PE 100 SDR 11 and DIN 8078 PP series 4: same document, pp. 17.6–17.7.
* ASME B36.10M Schedule 40: public steel-pipe dimensions chart.
* Geberit Mapress Stainless Steel: Geberit Global product page (DN × s table).

Each file's header repeats its exact citation and URL. `REFERENCES.md` lists the
public source of every data point.

## Status

`default.toml` is the candidate replacement for the built-in default table; it
is loaded by `open_default_table()` but is **not** the production default yet.
`REFERENCES.md` names the public source of every data point. The project-file
comparison relies on table id 1, which these files preserve.
