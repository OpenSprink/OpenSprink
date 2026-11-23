# References for the open equivalent-length data

This file names the public source of every data point in
`data/equivalent_lengths/default.toml`, the candidate replacement for the
built-in equivalent-length table, and in the pipe-dimension and valve files
it draws on. Only values transcribed from the cited documents are present;
a cell with no public source is marked **no public source** and is not given a
value. No document text or table image is reproduced; the numbers are facts.

Units: equivalent lengths in metres of straight steel pipe at Hazen-Williams
C = 120; nominal diameters and inner diameters in millimetres.

## Source register

| ID | Document, revision, page/table | URL |
|---|---|---|
| S1 | VdS CEA 4001:2010-11 (04), equivalent-length table of fittings and valves (C = 120) | <https://shop.vds.de/publikation/vds-cea-4001> (publisher) |
| S2 | DIN 2440:1978-06, medium-weight threaded steel tubes — dimensions (OD and wall) | <https://www.dinmedia.de/en/standard/din-2440/721621> |
| S3 | EN 10220 seamless normal wall (DIN 2448 series), Sikla "Rohre (Abmessungen und Gewichte)", 2019-10, p. 17.2 | <https://www.sikla.de/fast/600/17%20Rohre%20(Abmessungen%20und%20Gewichte).pdf> |
| S4 | EN 10220 welded normal wall (DIN 2458 series), Sikla "Rohre (Abmessungen und Gewichte)", 2019-10, p. 17.3 | <https://www.sikla.de/fast/600/17%20Rohre%20(Abmessungen%20und%20Gewichte).pdf> |
| S5 | Minimax/Viking EMEA wet-pipe alarm valve set AVW/NMX-GG, product sheet M2-04-01 part 1, amendment 02.22, p. 2 | <https://www.viking-emea.com/app/uploads/2024/09/7162_Wet-pipe-alarm-valve-set-AVW_NMX-GG_Product-Sheet_M2_0400_001_English_German.pdf> |
| S6 | Minimax/Viking EMEA dry-pipe alarm valve set TMX GG, product sheet M2-04-11 part 2, amendment 02.23, p. 2 | <https://www.viking-emea.com/app/uploads/2025/01/26594_Dry-pipe-alarm-valve-set-TMX-GG_-FM_English_German_M2_0411_008-1.pdf> |
| S7 | Minimax filling/drainage station maximat FSX LWT (SPV-FSX), PB12LWT, January 2018, p. 2 | <https://www.minimax-mobile.com/fileadmin/user_upload/public/mm/Downloads/Prospekte_LWT/PB12LWTe-FSX_Sept._2018.pdf> |
| S8 | Georg Fischer malleable cast iron fittings technical catalogue 2016, EN 10255 medium threaded pipe, p. 74 | <https://www.gfps.com/com/en/products-solutions/systems/malleable-cast-iron-fittings.html> |
| S9 | NFPA 13 (2025), Table 27.2.3.1.1 "Equivalent Schedule 40 Steel Pipe Length Chart" (formerly Table 28.2.3.1.1) | <https://www.nfpa.org/product/nfpa-13-standard-for-the-installation-of-sprinkler-systems/p0013code> |
| S10 | ASME B36.10M steel-pipe dimensions chart (Schedule 10/30/40) | <https://www.asme.org/codes-standards/find-codes-standards/welded-and-seamless-wrought-steel-pipe> |
| S11 | EN 12845:2004, Table 23 "Equivalent length of fittings and valves", p. 89 | <https://knowledge.bsigroup.com/products/fixed-firefighting-systems-automatic-sprinkler-systems-design-installation-and-maintenance-4> |

Cross-check for S1: EN 12845 (BS EN 12845:2015+A2:2026, fitting and valve
pressure losses in metres of straight steel pipe at C = 120, DN 20...250, no
DN 125 row) prints the same values in 43 of the 47 cells it shares with the
`default` T/B/W/S/K columns. The four differences: DN 20 W 0.76 (here 0.63),
DN 200 T 11.0 (11.34), DN 250 T 14.0 (14.85), DN 250 K 12.0 (12.3). A public
transcription of that table:
<https://selvi.org/en/blog/en12845/en12845-fitting-and-valve-pressure-losses>.

Retrieval dates: S1 2026-11-12; S2 2026-11-14; S3/S4 2026-11-14 (edition
2019-10); S5/S6/S7 2026-11-13 (manufacturer revisions as printed above);
S8 2026-11-13; S9/S10 2026-11-14.

## `default.toml` — one row per data point

Column keys: `U` = inner diameter; `T` = tee, flow through branch; `B` = 90°
welded bend r/d = 1.5; `W` = 90° threaded elbow; `S` = gate valve, straight
way; `K` = alarm/check valve (disc type); `N` = wet alarm valve; `R` = dry
alarm valve; `P` = deluge valve.

| Table | DN | Column | Value | Source | Method |
|---|---:|---|---:|---|---|
| default | 20 | U | 21.6 | S2 | derived: ID = OD − 2·e = 26.9 − 2×2.65 = 21.6 |
| default | 20 | T | 1.25 | S1 | printed |
| default | 20 | B | 0.3 | S1 | printed |
| default | 20 | W | 0.63 | S1 | printed |
| default | 20 | S | 0 | S1 | printed as a blank cell in the VdS table; stored as 0 (no value at this DN) |
| default | 20 | K | 0 | S1 | printed as a blank cell in the VdS table; stored as 0 (no value at this DN) |
| default | 20 | N | 0 | — | no public source at this DN; stored as 0 |
| default | 20 | R | 0 | — | no public source at this DN; stored as 0 |
| default | 20 | P | 0 | — | no public source at this DN; stored as 0 |
| default | 25 | U | 27.2 | S2 | derived: ID = OD − 2·e = 33.7 − 2×3.25 = 27.2 |
| default | 25 | T | 1.54 | S1 | printed |
| default | 25 | B | 0.36 | S1 | printed |
| default | 25 | W | 0.77 | S1 | printed |
| default | 25 | S | 0 | S1 | printed as a blank cell in the VdS table; stored as 0 (no value at this DN) |
| default | 25 | K | 0 | S1 | printed as a blank cell in the VdS table; stored as 0 (no value at this DN) |
| default | 25 | N | 0 | — | no public source at this DN; stored as 0 |
| default | 25 | R | 0 | — | no public source at this DN; stored as 0 |
| default | 25 | P | 0 | — | no public source at this DN; stored as 0 |
| default | 32 | U | 35.9 | S2 | derived: ID = OD − 2·e = 42.4 − 2×3.25 = 35.9 |
| default | 32 | T | 2.13 | S1 | printed |
| default | 32 | B | 0.49 | S1 | printed |
| default | 32 | W | 1.04 | S1 | printed |
| default | 32 | S | 0 | S1 | printed as a blank cell in the VdS table; stored as 0 (no value at this DN) |
| default | 32 | K | 0 | S1 | printed as a blank cell in the VdS table; stored as 0 (no value at this DN) |
| default | 32 | N | 0 | — | no public source at this DN; stored as 0 |
| default | 32 | R | 0 | — | no public source at this DN; stored as 0 |
| default | 32 | P | 0 | — | no public source at this DN; stored as 0 |
| default | 40 | U | 41.8 | S2 | derived: ID = OD − 2·e = 48.3 − 2×3.25 = 41.8 |
| default | 40 | T | 2.44 | S1 | printed |
| default | 40 | B | 0.56 | S1 | printed |
| default | 40 | W | 1.22 | S1 | printed |
| default | 40 | S | 0 | S1 | printed as a blank cell in the VdS table; stored as 0 (no value at this DN) |
| default | 40 | K | 0 | S1 | printed as a blank cell in the VdS table; stored as 0 (no value at this DN) |
| default | 40 | N | 0 | — | no public source at this DN; stored as 0 |
| default | 40 | R | 0 | — | no public source at this DN; stored as 0 |
| default | 40 | P | 0 | — | no public source at this DN; stored as 0 |
| default | 50 | U | 53 | S2 | derived: ID = OD − 2·e = 60.3 − 2×3.65 = 53 |
| default | 50 | T | 2.91 | S1 | printed |
| default | 50 | B | 0.69 | S1 | printed |
| default | 50 | W | 1.46 | S1 | printed |
| default | 50 | S | 0.38 | S1 | printed |
| default | 50 | K | 2.42 | S1 | printed (row: alarm valve or check valve, disc type) |
| default | 50 | N | 0 | — | no public source at this DN; stored as 0 |
| default | 50 | R | 0 | — | no public source at this DN; stored as 0 |
| default | 50 | P | 3.1 | S7 | printed |
| default | 65 | U | 70.3 | S3 | derived: ID = OD − 2·e = 76.1 − 2×2.9 = 70.3 |
| default | 65 | T | 3.81 | S1 | printed |
| default | 65 | B | 0.88 | S1 | printed |
| default | 65 | W | 1.89 | S1 | printed |
| default | 65 | S | 0.51 | S1 | printed |
| default | 65 | K | 3.18 | S1 | printed (row: alarm valve or check valve, disc type) |
| default | 65 | N | 0 | — | no public source at this DN; stored as 0 |
| default | 65 | R | 0 | — | no public source at this DN; stored as 0 |
| default | 65 | P | 0 | — | no public source at this DN; stored as 0 |
| default | 80 | U | 82.5 | S3 | derived: ID = OD − 2·e = 88.9 − 2×3.2 = 82.5 |
| default | 80 | T | 4.75 | S1 | printed |
| default | 80 | B | 1.1 | S1 | printed |
| default | 80 | W | 2.37 | S1 | printed |
| default | 80 | S | 0.63 | S1 | printed |
| default | 80 | K | 3.94 | S1 | printed (row: alarm valve or check valve, disc type) |
| default | 80 | N | 4.6 | S5 | printed |
| default | 80 | R | 0 | — | no public source at this DN; stored as 0 |
| default | 80 | P | 7.1 | S7 | printed |
| default | 100 | U | 107.1 | S3 | derived: ID = OD − 2·e = 114.3 − 2×3.6 = 107.1 |
| default | 100 | T | 6.1 | S1 | printed |
| default | 100 | B | 1.43 | S1 | printed |
| default | 100 | W | 3.04 | S1 | printed |
| default | 100 | S | 0.81 | S1 | printed |
| default | 100 | K | 5.07 | S1 | printed (row: alarm valve or check valve, disc type) |
| default | 100 | N | 5.4 | S5 | printed |
| default | 100 | R | 7.89 | S6 | printed |
| default | 100 | P | 12 | S7 | printed |
| default | 125 | U | 131.7 | S3 | derived: ID = OD − 2·e = 139.7 − 2×4 = 131.7 |
| default | 125 | T | 7.36 | S1 | derived: linear interpolation between DN 100 and DN 150 per the VdS table's footnote: (6.1 + 8.61) / 2 = 7.36 |
| default | 125 | B | 1.72 | S1 | derived: linear interpolation between DN 100 and DN 150 per the VdS table's footnote: (1.43 + 2) / 2 = 1.72 |
| default | 125 | W | 3.67 | S1 | derived: linear interpolation between DN 100 and DN 150 per the VdS table's footnote: (3.04 + 4.3) / 2 = 3.67 |
| default | 125 | S | 0.97 | S1 | derived: linear interpolation between DN 100 and DN 150 per the VdS table's footnote: (0.81 + 1.13) / 2 = 0.97 |
| default | 125 | K | 6.12 | S1 | derived: linear interpolation between DN 100 and DN 150 per the VdS table's footnote: (5.07 + 7.17) / 2 = 6.12 |
| default | 125 | N | 0 | — | no public source at this DN; stored as 0 |
| default | 125 | R | 0 | — | no public source at this DN; stored as 0 |
| default | 125 | P | 0 | — | no public source at this DN; stored as 0 |
| default | 150 | U | 159.3 | S3 | derived: ID = OD − 2·e = 168.3 − 2×4.5 = 159.3 |
| default | 150 | T | 8.61 | S1 | printed |
| default | 150 | B | 2 | S1 | printed |
| default | 150 | W | 4.3 | S1 | printed |
| default | 150 | S | 1.13 | S1 | printed |
| default | 150 | K | 7.17 | S1 | printed (row: alarm valve or check valve, disc type) |
| default | 150 | N | 9.6 | S5 | printed |
| default | 150 | R | 11.59 | S6 | printed |
| default | 150 | P | 0 | — | no public source at this DN; stored as 0 |
| default | 200 | U | 207.3 | S3 | derived: ID = OD − 2·e = 219.1 − 2×5.9 = 207.3 |
| default | 200 | T | 11.34 | S1 | printed |
| default | 200 | B | 2.64 | S1 | printed |
| default | 200 | W | 5.67 | S1 | printed |
| default | 200 | S | 1.5 | S1 | printed |
| default | 200 | K | 9.4 | S1 | printed (row: alarm valve or check valve, disc type) |
| default | 200 | N | 11.2 | S5 | printed |
| default | 200 | R | 0 | — | no public source at this DN; stored as 0 |
| default | 200 | P | 0 | — | no public source at this DN; stored as 0 |
| default | 250 | U | 260.4 | S3 | derived: ID = OD − 2·e = 273 − 2×6.3 = 260.4 |
| default | 250 | T | 14.85 | S1 | printed |
| default | 250 | B | 3.35 | S1 | printed |
| default | 250 | W | 7.42 | S1 | printed |
| default | 250 | S | 1.97 | S1 | printed |
| default | 250 | K | 12.3 | S1 | printed (row: alarm valve or check valve, disc type) |
| default | 250 | N | 0 | — | no public source at this DN; stored as 0 |
| default | 250 | R | 0 | — | no public source at this DN; stored as 0 |
| default | 250 | P | 0 | — | no public source at this DN; stored as 0 |

### Rows outside the VdS table (DN 15, DN 300...600)

The VdS table prints DN 20...250 only. The other rows use manufacturer data
where a manufacturer prints the same fitting family, and otherwise a
power-law extrapolation `L = a·d^b` fitted per column to the DN 20...250 rows
(least squares in log-log; r² = 0.9975...0.9991). Manufacturer lengths are
converted to our bore with `L = L_pub · (d_ours / d_pub)^4.87`.

| DN | U mm | T m | B m | W m | S m | K m |
|---:|---:|---|---|---|---|---|
| 15 | 16.0 (S2) | 1.08 (M2: 3.33 ft × 0.3048 × 1.0632) | 0.22 (fit) | 0.54 (M2: 1.67 ft) | 0.13 (M2: 0.41 ft) | 0.74 (fit) |
| 300 | 309.7 (S3) | 16.43 (M1: 15.2 m × 1.0808) | 3.91 (fit) | 8.50 (fit) | 2.29 (fit) | 14.36 (fit) |
| 350 | 339.6 (S3) | 20.48 (M1: 19.6 m × 1.0449) | 4.28 (fit) | 9.30 (fit) | 2.52 (fit) | 15.75 (fit) |
| 400 | 388.8 (S3) | 22.91 (M1: 22.5 m × 1.0184) | 4.88 (fit) | 10.63 (fit) | 2.88 (fit) | 18.04 (fit) |
| 450 | 437 (S3) | 26.26 (M1: 26.6 m × 0.9873) | 5.47 (fit) | 11.92 (fit) | 3.24 (fit) | 20.28 (fit) |
| 500 | 486 (S3) | 28.84 (M1: 29.7 m × 0.9710) | 6.06 (fit) | 13.23 (fit) | 3.61 (fit) | 22.57 (fit) |
| 600 | 585 (S3) | 32.85 (M1: 34.4 m × 0.9551) | 7.26 (fit) | 15.87 (fit) | 4.35 (fit) | 27.18 (fit) |

* **M1** — ASC Engineered Solutions (Gruvlok), submittal
  PS-SUB-7050-7051-7052-v02, 2026-09-01, p. 2, "Flow Data – Frictional
  Resistance (Expressed as Equivalent Straight Pipe)", tee branch column; pipe
  wall 0.375 in for 12...24 in.
  <https://www.asc-es.com/resource/7050+Standard+90%C2%BA+Elbow+Submittal>.
  Its tee values agree with the VdS tee column within −6...+5 % at DN 100...250.
* **M2** — Cat Pumps, "Resistance of Valves and Fittings" (993421A), p. 1,
  equivalent length of standard pipe in feet, ½ in row (bore 0.622 in = 15.8 mm).
  <https://catpumps.com/sites/default/files/2019-09/993421A_REF_Resistance%20of%20Valves%20and%20Fittings.pdf>.
* **fit** — extrapolation as above. Manufacturer tables for welded bends,
  threaded elbows, gate and disc check valves at these sizes were not found; the
  grooved standard elbows printed by Gruvlok/Victaulic/Shurjoint belong to a
  different family (0.72...0.84 × the VdS elbow column) and are not used. The
  Gruvlok 7800 swing check valve at DN 300 (11.3 m at C = 120, Sch 40;
  12.5 m converted) is smaller than the fit; the larger fitted value is kept.

## Pipe-dimension tables

These files back the inner diameters (`U`) used by the pipe-size variants.
Every row is a printed OD and wall; the inside diameter is `OD − 2·e`.

| File | DN | OD (mm) | Wall (mm) | ID (mm) | Source |
|---|---:|---:|---:|---:|---|
| en10220_seamless_normal_wall.toml | 6 | 10.2 | 1.6 | 7 | S3 |
| en10220_seamless_normal_wall.toml | 8 | 13.5 | 1.8 | 9.9 | S3 |
| en10220_seamless_normal_wall.toml | 10 | 17.2 | 1.8 | 13.6 | S3 |
| en10220_seamless_normal_wall.toml | 15 | 21.3 | 2 | 17.3 | S3 |
| en10220_seamless_normal_wall.toml | 20 | 26.9 | 2.3 | 22.3 | S3 |
| en10220_seamless_normal_wall.toml | 25 | 33.7 | 2.6 | 28.5 | S3 |
| en10220_seamless_normal_wall.toml | 32 | 42.4 | 2.6 | 37.2 | S3 |
| en10220_seamless_normal_wall.toml | 40 | 48.3 | 2.6 | 43.1 | S3 |
| en10220_seamless_normal_wall.toml | 50 | 60.3 | 2.9 | 54.5 | S3 |
| en10220_seamless_normal_wall.toml | 65 | 76.1 | 2.9 | 70.3 | S3 |
| en10220_seamless_normal_wall.toml | 80 | 88.9 | 3.2 | 82.5 | S3 |
| en10220_seamless_normal_wall.toml | 100 | 114.3 | 3.6 | 107.1 | S3 |
| en10220_seamless_normal_wall.toml | 125 | 139.7 | 4 | 131.7 | S3 |
| en10220_seamless_normal_wall.toml | 150 | 168.3 | 4.5 | 159.3 | S3 |
| en10220_seamless_normal_wall.toml | 200 | 219.1 | 5.9 | 207.3 | S3 |
| en10220_seamless_normal_wall.toml | 250 | 273 | 6.3 | 260.4 | S3 |
| en10220_seamless_normal_wall.toml | 300 | 323.9 | 7.1 | 309.7 | S3 |
| en10220_seamless_normal_wall.toml | 350 | 355.6 | 8 | 339.6 | S3 |
| en10220_seamless_normal_wall.toml | 400 | 406.4 | 8.8 | 388.8 | S3 |
| en10220_seamless_normal_wall.toml | 450 | 457 | 10 | 437 | S3 |
| en10220_seamless_normal_wall.toml | 500 | 508 | 11 | 486 | S3 |
| en10220_seamless_normal_wall.toml | 600 | 610 | 12.5 | 585 | S3 |
| en10220_normal_wall.toml | 10 | 17.2 | 1.8 | 13.6 | S4 |
| en10220_normal_wall.toml | 15 | 21.3 | 2 | 17.3 | S4 |
| en10220_normal_wall.toml | 20 | 26.9 | 2 | 22.9 | S4 |
| en10220_normal_wall.toml | 25 | 33.7 | 2 | 29.7 | S4 |
| en10220_normal_wall.toml | 32 | 42.4 | 2.3 | 37.8 | S4 |
| en10220_normal_wall.toml | 40 | 48.3 | 2.3 | 43.7 | S4 |
| en10220_normal_wall.toml | 50 | 60.3 | 2.3 | 55.7 | S4 |
| en10220_normal_wall.toml | 65 | 76.1 | 2.6 | 70.9 | S4 |
| en10220_normal_wall.toml | 80 | 88.9 | 2.9 | 83.1 | S4 |
| en10220_normal_wall.toml | 100 | 114.3 | 3.2 | 107.9 | S4 |
| en10220_normal_wall.toml | 125 | 139.7 | 3.6 | 132.5 | S4 |
| en10220_normal_wall.toml | 150 | 168.3 | 4 | 160.3 | S4 |
| en10220_normal_wall.toml | 200 | 219.1 | 4.5 | 210.1 | S4 |
| en10220_normal_wall.toml | 250 | 273 | 5 | 263 | S4 |
| en10220_normal_wall.toml | 300 | 323.9 | 5.6 | 312.7 | S4 |
| en10220_normal_wall.toml | 350 | 355.6 | 5.6 | 344.4 | S4 |
| en10220_normal_wall.toml | 400 | 406.4 | 6.3 | 393.8 | S4 |
| en10220_normal_wall.toml | 450 | 457 | 6.3 | 444.4 | S4 |
| en10220_normal_wall.toml | 500 | 508 | 6.3 | 495.4 | S4 |
| en10220_normal_wall.toml | 600 | 610 | 6.3 | 597.4 | S4 |
| din_2440_medium.toml | 6 | 10.2 | 2 | 6.2 | S2 |
| din_2440_medium.toml | 8 | 13.5 | 2.35 | 8.8 | S2 |
| din_2440_medium.toml | 10 | 17.2 | 2.35 | 12.5 | S2 |
| din_2440_medium.toml | 15 | 21.3 | 2.65 | 16 | S2 |
| din_2440_medium.toml | 20 | 26.9 | 2.65 | 21.6 | S2 |
| din_2440_medium.toml | 25 | 33.7 | 3.25 | 27.2 | S2 |
| din_2440_medium.toml | 32 | 42.4 | 3.25 | 35.9 | S2 |
| din_2440_medium.toml | 40 | 48.3 | 3.25 | 41.8 | S2 |
| din_2440_medium.toml | 50 | 60.3 | 3.65 | 53 | S2 |
| din_2440_medium.toml | 65 | 76.1 | 3.65 | 68.8 | S2 |
| din_2440_medium.toml | 80 | 88.9 | 4.05 | 80.8 | S2 |
| din_2440_medium.toml | 100 | 114.3 | 4.5 | 105.3 | S2 |
| din_2440_medium.toml | 125 | 139.7 | 4.85 | 130 | S2 |
| georg_fischer.toml | 6 | 10.2 | 2 | 6.2 | S8 |
| georg_fischer.toml | 8 | 13.5 | 2.3 | 8.9 | S8 |
| georg_fischer.toml | 10 | 17.2 | 2.3 | 12.6 | S8 |
| georg_fischer.toml | 15 | 21.3 | 2.6 | 16.1 | S8 |
| georg_fischer.toml | 20 | 26.9 | 2.6 | 21.7 | S8 |
| georg_fischer.toml | 25 | 33.7 | 3.2 | 27.3 | S8 |
| georg_fischer.toml | 32 | 42.4 | 3.2 | 36 | S8 |
| georg_fischer.toml | 40 | 48.3 | 3.2 | 41.8 | S8 |
| georg_fischer.toml | 50 | 60.3 | 3.6 | 53.1 | S8 |
| georg_fischer.toml | 65 | 76.1 | 3.6 | 68.9 | S8 |
| georg_fischer.toml | 80 | 88.9 | 4 | 80.9 | S8 |
| georg_fischer.toml | 100 | 114.3 | 4.5 | 105.3 | S8 |
| tata_steel.toml | 15 | 21.3 | 2.6 | 16.1 | S8 |
| tata_steel.toml | 20 | 26.9 | 2.6 | 21.7 | S8 |
| tata_steel.toml | 25 | 33.7 | 3.2 | 27.3 | S8 |
| tata_steel.toml | 32 | 42.4 | 3.2 | 36 | S8 |
| tata_steel.toml | 40 | 48.3 | 3.2 | 41.9 | S8 |
| tata_steel.toml | 50 | 60.3 | 3.6 | 53.1 | S8 |
| tata_steel.toml | 65 | 76.1 | 3.6 | 68.9 | S8 |
| tata_steel.toml | 80 | 88.9 | 4 | 80.9 | S8 |
| tata_steel.toml | 100 | 114.3 | 4.5 | 105.3 | S8 |
| tata_steel.toml | 125 | 139.7 | 5 | 129.7 | S8 |
| tata_steel.toml | 150 | 165.1 | 5 | 155.1 | S8 |

The Tata Steel file (INSTALL PLUS 235, July 2021, p. 5) is a second
manufacturer corroboration of the same EN 10255 medium walls; its URL is in
`data/pipes/tata_steel.toml`.

## Vendor valve records

The alarm-valve values used by `default.toml` are the records in
`data/valves/minimax.toml`; each record carries its own source block. The
values are:

| Kind | DN | Value (m) | Source | Page/table |
|---|---:|---:|---|---|
| wet alarm valve | 80 | 4.6 | S5 | product sheet, technical data |
| wet alarm valve | 100 | 5.4 | S5 | product sheet, technical data |
| wet alarm valve | 150 | 9.6 | S5 | product sheet, technical data |
| wet alarm valve | 200 | 11.2 | S5 | product sheet, technical data |
| deluge valve | 50 | 3.1 | S7 | product sheet, technical data |
| deluge valve | 80 | 7.1 | S7 | product sheet, technical data |
| deluge valve | 100 | 12 | S7 | product sheet, technical data |
| dry alarm valve | 100 | 7.89 | S6 | product sheet, technical data |
| dry alarm valve | 150 | 11.59 | S6 | product sheet, technical data |

No public source was found that reproduces the built-in check-valve (`K`) row:
the VdS table's alarm/check-valve row is used instead. Candidate product
families with published C = 120 lengths are Victaulic Series 716 (Kv-derived),
Reliable Models CVE/G, and Viking D-1/G-1; none matches the built-in curve.
The same applies to the wet valve at DN 50/65, the dry valve at DN 65/80 and
the deluge valve at DN 65/150; those cells are 0 in `default.toml`.

The same Minimax records fill the `N`/`R`/`P` columns of the steel pipe-series
files `01.toml`...`05.toml`. Tables `06.toml` and `08.toml`...`11.toml` keep those
columns at 0, as their published pipe/fitting source defines no valve values;
`07.toml` (aquatherm) likewise has no valve columns. No value is duplicated: the
records in `data/valves/minimax.toml` are the single product-data source.

## NFPA 13 pipe-size variant (not a `default.toml` source)

The NFPA pipe variants in `spri-catalog::aequival` use NFPA 13 Table
27.2.3.1.1. The table is public (S9); the Schedule 40 inside diameters are
from ASME B36.10M (S10). Schedule 10 and 30 variants are derived from the
Schedule 40 row with `(ID / ID_sch40)^4.87`, the adjustment method of
NFPA 13 27.2.3.1.3.1. This table is not part of the VdS/EN default file.

## Verification

`cargo test -p spri-catalog` runs `tests/open_default.rs`, which compares the
table cell by cell with the built-in table still used in production and fails
on any difference that is not listed there with its reason.

