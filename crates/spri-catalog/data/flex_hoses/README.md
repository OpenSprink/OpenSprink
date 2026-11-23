# Flexible sprinkler hose catalogue

Open catalogue of manufacturer-published **equivalent lengths** for flexible
sprinkler hoses (flexible drops / arm-over hoses).  The hydraulics engine adds
the equivalent length of the selected hose to the sprinkler's arm-over, per the
approval standard in force (VdS, FM or UL/NFPA).

Everything here comes from public manufacturer documents.  No value is
interpolated or invented; where a document prints feet, the value was converted
with **1 ft = 0.3048 m** and the original is kept in `raw` / `notes`.

## File format

One TOML file per manufacturer, `schema_version = 1`:

```toml
schema_version = 1
manufacturer = "Victaulic"

[[model]]
id = "vicflex-ah2-dn15"          # stable, lower-case, unique across the catalogue
name = "VicFlex Series AH2/AH2-CC, DN15 (1/2 in) outlet"
nominal_size = "DN 25 hose / DN 15 outlet"   # hose / outlet size as published
# max_bends = 3                  # optional: only when one value covers the model

[[model.length]]
length_mm = 790                  # nominal hose / assembly length
equivalent_length_m = { ul = 4.9, fm = 4.2, vds = 5.5, lpcb = 1.8 }
max_bends = { ul = 4, fm = 2, vds = 3, lpcb = 2 }
raw = "UL 16.0 ft; FM 13.8 ft; LPCB 6.0 ft; CCC straight 0.87 m / bend 2.70 m"

[model.source]
url = "https://assets.victaulic.com/assets/uploads/literature/10.85.pdf"
retrieved = "2026-11-17"
document = "Victaulic VicFlex Series AH2 and AH2-CC Braided Hose Submittal 10.85, Rev AN"
page = "section 5.0, p. 20"
notes = "Standards as printed: 'UL' (cULus), 'FM Approved', 'VdS', 'LPCB', 'CCC'."
```

### Keys

| Key | Meaning |
|---|---|
| `schema_version` | always `1` |
| `manufacturer` | manufacturer / brand as published |
| `model.id` | stable unique id; `<family>-<variant>-<outlet>` |
| `model.name` | human-readable product name |
| `model.nominal_size` | hose size and outlet size as published |
| `model.max_bends` | optional, integer — only when the source states one limit for the whole model |
| `model.length[].length_mm` | nominal hose/assembly length in mm (inches converted where needed) |
| `model.length[].equivalent_length_m` | map of standard → equivalent length in metres |
| `model.length[].max_bends` | optional; integer, or a map standard → integer when the standards differ |
| `model.length[].raw` | the source values in their original form (ft, per-K-factor variants, Δp, formula, etc.) |
| `model.source.url` | the document used |
| `model.source.retrieved` | date the document was read (`YYYY-MM-DD`) |
| `model.source.document` | document title / revision |
| `model.source.page` | page / table |
| `model.source.notes` | standard names exactly as written, reference pipe, caveats |

### Standard keys

The catalogue defines three standard keys:

* `vds` — VdS (VdS CEA 4001 / VdS 2100-48 approvals)
* `fm` — FM Approvals (FM 1637)
* `ul` — UL / cULus / NFPA-listed values (UL 2443)

Two further keys are used where the source publishes them and they are
hydraulically relevant:

* `lpcb` — LPCB (LPS 1261).  Distinct from VdS; kept separate rather than
  folded into `vds`.
* `ccc` — China CCC (GB 5135.16).  Only Victaulic publishes these in the
  documents found.

If a standard publishes no value for a model/length, the key is omitted.

### Reference pipe and K-factor

Equivalent length is always "length of <reference pipe> with the same pressure
loss".  The reference pipe is named in `notes`, because it is not always the
same:

* UL / FM: 1 in / DN 25 Schedule 40 steel pipe (C = 120).
* VdS: EN 10255 steel pipe — Victaulic AH2/AH4 uses DN 25 (33.7 × 3.25 mm),
  Victaulic AH1 uses DN 20 (26.9 × 2.65 mm), Tyco FastFlex uses DN 20
  (26.9 × 2.3 mm) seamless tube per DIN 2448, Rapidrop uses DN 25
  (33.7 × 2.6 mm).
* LPCB: EN 10255 DN 25 or DN 25 Schedule 40, as stated per file.

Most manufacturers publish separate values per **outlet size** and per
**sprinkler K-factor**.  The catalogue therefore splits models by outlet size
(DN15 / DN20) and records the K-factor that the published number belongs to in
`raw` / `notes`.  Where a table has several K-factor columns, the value for the
K-factor named in the model is in `equivalent_length_m` and the other columns
are in `raw`.

## Manufacturers covered

| File | Manufacturer / brand | Models | Standards with data |
|---|---|---|---|
| `victaulic.toml` | Victaulic VicFlex (incl. legacy AquaFlex 10.85) | AH1, AH2, AH2-300, AH4, GH1-C2C-48-AB6W (AB6 bracket), AH2-AB13, AH4-AB13 | `ul`, `fm`, `vds`, `lpcb`, `ccc` |
| `reliable.toml` | Reliable RASCOFLEX | braided + unbraided, DN15/DN20, FM elbow variants, LPCB | `ul`, `fm`, `lpcb` |
| `viking.toml` | Viking / Fireking | VK27B, VK27N, VK25B, VK25N, FPSJ, VKFD28B, VKFD25U, VK970/VK971 (no equivalent length) | `ul`, `fm`, `vds`, `lpcb` |
| `tyco.toml` | Tyco (Johnson Controls) | FastFlex YN25/YB25/YB28, FH-1A braided/unbraided | `ul`, `fm`, `vds`, `lpcb` |
| `sprinkflex.toml` | SprinkFlex | HB-7 braided, HB-7 elbow outlet, HN-7 unbraided | `ul`, `fm` |
| `rapidrop.toml` | Rapidrop | RD-SMB braided, RD-SPB flexible connection | `fm`, `vds`, `lpcb` |
| `easyflex.toml` | Easyflex | EFB braided, straight + 90° elbow | `ul`, `fm` |
| `flexhead.toml` | FlexHead (ASC) | SuperFlex SF, standard tall T | `ul`, `fm` |
| `hdfire.toml` | HD Fire Protect | HD-28B braided, HD-UB unbraided | `ul`, `fm` |
| `witzenmann.toml` | Witzenmann HYDRA | DN20/DN25, straight + 90° bend | `fm`, `vds` |

Rapidrop publishes FM, VdS and LPCB values but no UL column for these two
families.

### Not covered / not found

* **FlexiDrop** — no manufacturer document found; "flexi drop" appears to be a
  generic trade term (mostly Indian distributors), not a brand with published
  equivalent lengths.
* **Aquaflex** — legacy Victaulic name for the flexible hose line; the values
  are the Victaulic AH1/AH2 values in `victaulic.toml` (submittal 10.85 is the
  AquaFlex/VicFlex document).
* **Globe, Senju, Minimax, Spinnaker** — no flexible sprinkler hose with
  published equivalent length found (they make sprinklers/valves, or their flex
  drops are OEM products).
* **Metraflex** — makes general flexible metal hose and pump connectors, not
  sprinkler drops; no equivalent-length table found.
* **Viking VK982** — not found in Viking's current or archived documentation;
  VK970/VK971/VK972 are the pre-calibrated flex assemblies.

## Caveats

* Values are **as printed**, including a few non-monotonic rows in the source
  tables (e.g. FlexHead K-factor columns, Viking/Rapidrop outlet-size columns).
  Those rows carry a note in `raw`; they were not "corrected".
* Some source tables print both feet and metres that disagree (Reliable braided
  790 mm, 3/4 in: "16 ft (3.9 m)").  The printed metre value is used and the
  discrepancy is noted.
* Pre-calibrated assemblies (Viking VK970/VK971) have **no** `equivalent_length_m`
  entry: the manufacturer states that the whole sprinkler/hose assembly is
  calibrated to its K-factor, so no equivalent length is added.
* Models whose source gives only a rule (Tyco FastFlex VdS: "length × 12") carry
  the evaluated value in `equivalent_length_m` and the rule in `raw`.
* This catalogue is data only; the loader is `spri_catalog::flex_hoses`.
