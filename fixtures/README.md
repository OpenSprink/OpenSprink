# Demo drawings (tree, grid, loop)

Three sprinkler drawings generated with the plugin's own code, for opening in
**Open CAD Studio 2026.47** with the `spri-ocs` plugin loaded. Drawing units are
**metres**, nominal pipe diameters are **millimetres**, pressures are **bar**.

| File | System | Design area (Wirkfläche) |
|---|---|---|
| `demo_tree.dxf` / `.dwg` | Tree (Baum) | 4 sprinklers, farthest branch |
| `demo_grid.dxf` / `.dwg` | Grid (Gitter) | 8 sprinklers, two far branches |
| `demo_loop.dxf` / `.dwg` | Loop (Ring) | 6 sprinklers, two far branches |

## What each drawing contains

Every drawing is built with the plugin's `SPRI_SETUP` bootstrap and the same
`SPRI_PIPE` / `SPRI_SPRINKLER` / `SPRI_SUPPLY` / `SPRI_DESIGNAREA` command
handlers a user drives interactively, so it carries:

* the layer scheme `SPRI-PIPE-R/V/H/F/Z`, `SPRI-SPRINKLER`, `SPRI-SUPPLY`,
  `SPRI-VALVE`, `SPRI-AREA`, `SPRI-RESULT`;
* the text style `SPRI-LABELS` and the symbol blocks `SPRI_SPRINKLER`,
  `SPRI_SUPPLY`, `SPRI_VALVE`;
* one `SPRINKLER_OCS` XDATA identity stamp per pipe, sprinkler and supply;
* the `SPRINKLER_OCS/PROJECT` NOD XRecord with the authoritative project model
  (supply pressure, design areas, stored results after `SPRI_CALC`).

### 1. `demo_tree` — tree system (Baum)

* Supply (Einspeisung) at the origin, 5.0 bar.
* Riser (Fall-/Steigrohr, DN100) from ±0 to elevation **4 m**.
* Main (Hauptverteilerleitung, DN100), 20 m long, at elevation 4 m.
* Four branch lines (Strangrohr): DN32 for the first 6 m, DN25 for the last
  6 m (tapering), at x = 5, 10, 15 and 20 m.
* Four sprinklers per branch at 3 m spacing (16 total), K80.
* Design area 1: the four sprinklers on the farthest branch (x = 20 m).

### 2. `demo_grid` — grid system (Gitter)

* Supply at one cross-main end, 5.0 bar.
* Two cross mains (Verteilerleitung, DN65) 12 m apart.
* Five branch lines (Strangrohr, DN32) spanning between the cross mains.
* Four sprinklers per branch (20 total), K80.
* Design area 1: the eight sprinklers on the two branches farthest from the
  supply (y = 9 m and y = 12 m).

### 3. `demo_loop` — loop system (Ring)

* Supply at one ring corner, 5.0 bar.
* Rectangular ring main (Verteilerleitung, DN80), 15 m × 12 m.
* Six branch lines (Strangrohr, DN32), three sprinklers each (18 total), K80;
  three branches enter from the bottom ring side and three from the top.
* Design area 1: the six sprinklers on the two right-hand branches near the
  remote corner.

## Opening and testing in OCS

1. Load the `spri-ocs` plugin in Open CAD Studio 2026.47 (the manifest is
   `plugin.toml`; plugin API v28).
2. Open one of the `.dxf` files (or the `.dwg` file).
3. Run **`SPRI_CHECK`** (ribbon *Sprinkler → Calculation → Check*). The command
   line should end with `SPRI_CHECK: OK — … node(s), … pipe(s), … emitter(s)`.
   Dead-end branch warnings are expected; there are **no errors**.
4. Run **`SPRI_CALC`** (ribbon *Calculation → Calculate*). It gathers the
   drawing, builds the network, solves the design area and stores the results in
   the NOD project record. The command line prints the supply flow and the
   minimum/maximum sprinkler pressure.
5. Run **`SPRI_RESULTS`** to show the stored results again, and **`SPRI_LABELS`**
   to toggle reference-only result labels.

## Reference results

Measured by `cargo test -p spri-ocs --test demo_drawings` (5.0 bar supply,
design area only; all values from the stored solver results):

| Drawing | Supply flow | Sprinkler pressure min/max | Independent cycles |
|---|---|---|---|
| tree | 552.52 l/min | 2.379 / 3.758 bar | 0 |
| grid | 1325.18 l/min | 4.238 / 4.388 bar | 4 |
| loop | 1023.36 l/min | 4.476 / 4.648 bar | 1 |

The supplied flow equals the design-area demand in every drawing (mass
balance). Full-drawing calculations differ because only the design area is
active, as in the real `SPRI_CALC` workflow.

## Regenerating

```bash
cargo run --release -p spri-ocs --example make_demo_drawings -- fixtures
cargo test -p spri-ocs --test demo_drawings
```

The integration test reads the committed DXF files back through the OCS codec,
runs the plugin's `SPRI_CHECK` and `SPRI_CALC` logic, and asserts convergence,
positive design-area pressures, mass balance and the grid/loop cycles.
