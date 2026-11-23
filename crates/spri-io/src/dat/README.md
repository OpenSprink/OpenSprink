# `spri-io::dat` — exchange files (`Sprink.dat` and companions)

Typed, lossless readers and writers for the calculation exchange file set.
Mapping of **file → struct → module**:

| file | struct(s) | direction |
|---|---|---|
| `Sprink.dat` | `SprinkDat`, `ProjectStrings`, `Line17`, `RegelschutzRows`, `Line27`, `KeyNode`, `Record` = `PipeRecord` \| `SprinklerRecord` | read + write (two historical variants, `SprinkVariant`) |
| `Rohre.dat` | `RohreDat`, `RohreRow` | read + write |
| `PumpeAkt.DAT` | `PumpeAktDat` = `Single` \| `V523`, `PumpCurveGrid`, `PumpCurveGroup` | read + write |
| `FormSt.dat` | `FormStDat`, `FormStEntry` | read + write |
| `WASSER.DAT` | `WasserDat`, `WasserRecord` | read + write |
| `FERTIG.DAT` | `FertigDat` | read + write |
| `SPRINK.NEU` | `SprinkNeu` | **read only** |

## Modules

| module | contents |
|---|---|
| `encoding` | the exchange format's line-reader decode (UTF-8 `C3 xx` table → CP850/CP437 → CP1252 → CP1252) and the inverse writer with `Encoding::Cp850` / `Encoding::Cp1252` |
| `fields` | fixed-width field readers (`atoi`/`atof` over `Mid`) and the `%5i` / `%10.3lf`-style writers |
| `sprink` | `Sprink.dat` |
| `sprink_neu` | `SPRINK.NEU` |
| `rohre` | `Rohre.dat` |
| `formst` | `FormSt.dat` |
| `pumpeakt` | `PumpeAkt.DAT` |
| `wasser` | `WASSER.DAT` |
| `fertig` | `FERTIG.DAT` |
| `tests` | synthetic unit tests plus an optional external-data test (`SPRI_TEST_CORPUS`) |

## Conventions and documented normalisations

* **Units** are the units of the exchange format: pressures in **bar**, flows
  in **l/min**, velocities in **m/s**, lengths in **m**, diameters in **mm**,
  densities in **kg/m³**, viscosities in **mm²/s**. Field names carry the unit.
* **Line endings** are always `\r\n`. A source file with bare `\n` normalises
  to CRLF on rewrite.
* **Text** defaults to CP850 on write. A file that used CP1252 bytes for
  `Ä Ö Ü ß ä ö ü` normalises to the CP850 positions of the same characters
  (text unchanged) — the only byte difference the writer can produce for a
  file it did not read as CP850.
* **Free-form fields** are kept verbatim: the 15 project strings,
  `Sprink.dat` line 29, the 7 report header lines of `Rohre.dat`/`FormSt.dat`,
  the trailing `FERTIG.DAT` lines and the `SPRINK.NEU` trailer line.
* **`SprinkNeu` has no writer**: re-serialising the file needs its
  8-character spacer *and* the one format-D record per project that carries
  no prefix; the reader is provided without the writer.
* **Not modelled** (documented, never hit by a real file):
  * `Sprink.dat` with `Version ≤ 1.99`;
  * the `n = 4` `FormSt.dat` token mode (only reachable when line 28 field 7
    is `1`, which no writer emits);
  * the XML form of the exchange set (`SPRINK.XML`, UTF-8 + BOM) — except the
    meaning of `Sprink.dat` line 27 field 6 (`Method` 0/1/2) and the premix id
    in field 9 (column 50), which this module reads and writes as
    `Line27::method()` / `Line27::premix_id`.

## Record shapes (`Sprink.dat`)

| kind | letter @ col 77 | older length | later length | notes |
|---|---|---|---|---|
| A — Strangrohr (branch pipe) | `R` | 93 | 103 | the later variant adds 9 spaces + `%s`; `*` marker at col 68 |
| B — Zuleitung (connection) stub | `R` | 93 | 93 | 12 conversions, no tail; recognised by the trailing `*` (in `SPRINK.NEU`) or as a short `R` record |
| C — regular pipe (`F V H Z`) | `F/V/H/Z` | 98 | 100 | the later variant adds `" "` + `%s`; `%5i` fitting type at 93–97; water field at 17–23 |
| D — zero stub | space | 84 | 84 | no total-length / fitting-type field |
| E — sprinkler | `S` @ col 10 | variable | variable | 81 characters + curve name |

DN is written right-aligned in **three** columns followed by a space
(` 32 `, `125 `). Both the older real files and `SPRINK.NEU` print the
three-column form, and `atoi(Mid(64,4))` reads either, so the observed shape
is reproduced.
