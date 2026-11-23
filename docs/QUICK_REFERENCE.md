# Sprinkler plugin for Open CAD Studio — quick reference

Install for testing: `scripts/install-ocs-plugin.sh`, then restart OCS. Run `SPRI_SETUP` once in drawings made with
an older build (rebuilds the symbol blocks in place: NFPA-project and drawing-format symbols, cone 3-D heads).

## Workflow
1. **Project data** `SPRI_PROJECT` (two dialogs): project fields, standard, system type (wet / dry / deluge / pre-action), foam system checkbox, calculation method (prescribed /
   worst-sprinkler two-pass), hazard class (pre-fills density, area, duration, hose from the standard's table; editable), storage type/class;
   design basis: friction law (Hazen–Williams / Darcy–Weisbach / power-law premix), C-factor, pipe roughness, fluid preset
   or custom density/viscosity, dry-system air pressure and accelerator, velocity warning. Saved in the drawing.
   Foam: `SPRI_FOAM` (premix fluid, proportioner, mixing ratio, concentrate tank, operating time, concentrate line, NPSH).
2. **Draw** — `SPRI_PIPE` (DN, series, role, material → roughness, fittings extras, automatic fittings on/off),
   `SPRI_CONVERT` (lines → pipes), `SPRI_RISER` (vertical riser/drop), `SPRI_SPRINKLER` (K, n / Lechler nozzle, min pressure,
   coverage area, type, arm-over equivalent length + DN, drop length), `SPRI_SUPPLY` (fixed / water-main test / pump),
   `SPRI_PUMP` (pump on a pipe; catalog grouped by manufacturer), `SPRI_VALVE` (splits the pipe), `SPRI_HYDRANT`,
   `SPRI_EDIT` (change selected elements), `SPRI_GROUP_SELECT` / `SPRI_GROUP_ERASE` (by kind/role/DN),
   `SPRI_GROUP_COPY` (same filters, base point + destination; copies are new elements with new ids and numbers, one undo group).
   **Fittings are automatic** (elbows, tees, crosses from the geometry); manual counts only add to them.
   Object data is also editable in the **Properties window** section "Plugin class parameters" (single selection).
3. **Design areas** — `SPRI_DESIGNAREA` (pick or window, Enter), `SPRI_AREA_SEARCH worst|best`, `SPRI_AREA_TOGGLE`
   (switch heads on/off), `SPRI_PROTECTION` (ceiling/rack matrix).
4. **Calculate** — `SPRI_CHECK` (topology + fittings summary), `SPRI_CALC`, `SPRI_SCHLUESSEL` (prescribed / two-pass worst
   sprinkler).
5. **Results** — `SPRI_RESULTS` (dock panel with summary and pipe/sprinkler/node tables, **Export…** PDF / Excel / CSV /
   HTML), `SPRI_REPORT` (quick HTML + CSV next to the drawing), `SPRI_LABELS` + `SPRI_LABELS_SETUP` (node / sprinkler /
   pipe numbers, DN, flow, velocity, length, pressure, coverage circles, text height from plot scale), `SPRI_COLOR`
   (velocity / pressure / flow / pressure loss), flow arrows, `SPRI_PANEL`.
6. **Numbering** — automatic (`R1.2`, `S7`, `N12`), `SPRI_RENUMBER`, `SPRI_COMPACT`.
7. **Isometric** — `SPRI_VIEW plan|iso` (freezes `*-PLAN` / `*-3D` layers, sets the view); `SPRI_VIEW iso_left` / `iso_right` cycle the four fixed corners SW/SE/NE/NW and re-orient all labels; `plan` restores plan orientation.
8. **Catalogs** — `SPRI_PUMPCAT` (user catalog `~/.config/OpenSprink/pumps.json`; pumps can be imported from a catalog file).

## Known open points
- Language (`SPRI_OPTIONS`, English/German, add more via `i18n/<code>.toml`) and metric/US units: done.
- Standards pass/fail verdicts and `.SPR`/`.dat` file import into a drawing — low priority by decision.
- Tandem systems: no source defines their hydraulics (open question). Foam priced with the deluge valve column (assumption).
- Fittings as separate 3-D bodies.

## Supply kinds (our extension; `SPRI_SUPPLY`)
There are three supply kinds; each
becomes a solver boundary condition in `spri-calc/src/build.rs`:
- **Fixed pressure** (`FixedPressure(p)`): a `FixedHead` node at gauge pressure `p` (Pa). Used for a
  known residual pressure at the feed point.
- **Tank** (`Tank { level_m }`): a `FixedHead` node at `p = ρ·g·level = 0.0981 bar/m · level_m`
  (`Classic2009` static-head profile). The tank surface is the datum, the node sees the
  static head only (no friction inside the tank).
- **Curve / flow test** (`Curve(points)`): a `FixedHead{0 Pa}` reservoir connected to the feed node by
  a pump link whose Q→p curve is the measured public-main/test curve (`p(Q)` interpolated linearly
  between the points). The solver then finds the operating point where the network demand meets this
  curve; the inlet pressure is the curve value at that flow.

## Fittings at a sprinkler
`SPRI_PROJECT` → *Price the fitting at the sprinkler* (`Preis am Sprinkler`, default **off**). A head
sitting directly in a straight branch line gets **no** fitting loss (stored `TStueckSprinkDB = 0`,
NFPA 13 28.2.4.8.1(5)/(11), VdS G.1.4: only direction changes ≥ 45° are priced). Switch it on to price
the tee as before. A head at an arm-over/drop pipe (real direction change) or at a degree-3 branch is
always priced. Reducers at a straight DN change are listed as `RED` with equivalent length 0 by default
(NFPA 13 28.2.4.8.1(10); the VdS table has no reducer row).

## Reserves
One shared function (`calc/export.rs::reserve_figures`) computes both figures for report, results
window, chart footer and panel:
- **pressure reserve** = `p_op − p_hydr` (operating-point pressure on the available curve minus the
  required pressure at the design flow);
- **flow reserve** = `Q_op − Q_hydr` (operating/nominal flow minus the design flow).

Neither is clamped: a shortfall is printed as a negative number and additionally raises the
`supply-insufficient` warning.
