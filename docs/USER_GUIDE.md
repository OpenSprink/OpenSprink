# Sprinkler plugin — user guide

This guide is for working with the Sprinkler plugin in Open CAD Studio: importing a
drawing, filling in the project data, calculating, and checking the result against
the established exchange formats. It is written for a fire-protection engineer who is new
to this program.

Everything is on the ribbon tab **Sprinkler**. Every button is also a command you can
type on the command line.

**Conventions**

- `SPRI_CALC` — a command. Type it exactly as shown and press Enter.
- **Bold** — a dialog title, field or button.
- *Not yet* — planned, but not in this build. The guide marks these so you do not
  look for a button that is not there.

**Contents**

1. [Install and start](#1-install-and-start)
2. [Import a SpriCAD drawing](#2-import-a-spricad-drawing)
3. [Project data](#3-project-data)
4. [Calculate, results and report](#4-calculate-results-and-report)
5. [Tables stored in the project](#5-tables-stored-in-the-project)
6. [Pumps](#6-pumps)
7. [Compare with another calculation program](#7-compare-with-another-calculation-program)
8. [Differences from other calculation programs you should know](#8-differences-from-other-calculation-programs-you-should-know)
9. [Command reference](#9-command-reference)
10. [Where your data is stored](#10-where-your-data-is-stored)

---

## 1. Install and start

### Install the plugin (developer install)

1. Open a terminal in the `spri` folder of the source tree.
2. Run `scripts/install-ocs-plugin.sh`.
3. Wait while it builds. It copies two files into the Open CAD Studio plugin folder
   `.../OpenCADStudio/plugins/spri-ocs/` (on Linux
   `~/.config/OpenCADStudio/plugins/spri-ocs/`, on macOS
   `~/Library/Application Support/OpenCADStudio/plugins/spri-ocs/`):
   - `plugin.toml`
   - the plugin library (`libspri_ocs.so` on Linux, `.dylib` on macOS, `.dll` on
     Windows)
4. Start Open CAD Studio (restart it if it was already running).

Set `OCS_PLUGINS_DIR` before the script if Open CAD Studio reads its plugins from a
different folder.

**What you will see.** The script ends with `==> installed:` and both file paths,
followed by `restart Open CAD Studio; the ribbon tab "Sprinkler" and its commands
appear.` After the restart the ribbon has the tab **Sprinkler** with four groups:
**Project**, **Draw**, **Calculate**, **Catalogs**.

**If the tab does not appear:**

- the Open CAD Studio build must support plugin API **v66** (this is the API the
  current plugin build declares); an older host refuses the plugin;
- check that `plugins/spri-ocs/plugin.toml` exists in the folder this Open CAD
  Studio reads, and that the library sits next to it;

Published releases are installed through the Open CAD Studio Plugin Manager. The
script above is the developer route for testing a local build.

### Prepare a drawing

1. Create a new drawing or open an existing one, and **save it once**. Some
   commands (the import, the exchange export) need a file path.
2. Type `SPRI_SETUP`. It creates or refreshes the plugin layers, text styles and
   symbol blocks. It is safe to re-run; on a drawing that is already prepared it
   answers `SPRI_SETUP: drawing already set up (N object(s) present)`.
3. Type `SPRI_PROJECT` and fill in the project data (section 3).

**Check:** the layers and symbols from `SPRI_SETUP` are present, and the dock panel
(`SPRI_PANEL`) shows the project instead of "No sprinkler project in this drawing
yet."

`SPRI_OPTIONS` switches the user interface language between English and German; a
restart of Open CAD Studio refreshes the ribbon labels.

---

## 2. Import a SpriCAD drawing

### Before you import

1. Work on a **copy** of the drawing. The import adds new plugin elements; the
   original drawing objects stay in the drawing untouched.
2. Open the copy in Open CAD Studio and save it. The import re-reads the
   **saved file** from disk. An unsaved drawing is refused with
   `SPRI_IMPORT_SPRICAD: save the drawing to a file first (no document path).`

### Run the import

1. Type `SPRI_IMPORT_SPRICAD` (ribbon: **Project** ▸ **Import SpriCAD**).
2. The whole import is one undo step: **SPRI: import SpriCAD drawing**.
3. Read the report on the command line.

**What you will see.** Lines such as:

- `Imported SpriCAD: 42 pipes, 31 sprinklers, 44 nodes, 380.50 m total pipe length.`
- `Imported hydrants: 2.`
- `Other elements: 3 valves, 1 pumps, 1 supplies.`
- `DN histogram: DN25:8, DN32:14, DN40:20`
- `Mapping: 12 unmapped fields, 4 guessed values (see the command line).`
- `Skipped SpriCAD classes without a field map: …`
- `The original drawing objects are untouched; the imported elements are on the SPRI layers.`

Warnings say exactly what could not be mapped (a field, a class, a record). Read
them; they are the difference between "the import worked" and "the import guessed".

A second run on the same drawing is refused:
`SPRI_IMPORT_SPRICAD: this drawing already contains an import. …`

### What comes across

| Element | What is imported |
|---|---|
| **Pipes** | Geometry (start point, direction, length), nominal diameter DN, pipe role (branch line or distribution pipe), stored fitting counts (mapped as "other" where the stored code is unknown), extra equivalent length. Node elevations come from the drawn geometry; on older drawings a stored elevation profile is applied along the runs. |
| **Sprinklers** | Number, K-factor, minimum pressure, coverage area, design density, type (`pendant`), arm-over connection (DN, C-factor and — when the stored run carries one — its length incl. fittings), label. A sprinkler without a stored minimum pressure gets 0.5 bar — check it if your standard calls for another value. |
| **Hydrants** | Number, required flow, label, design area. |
| **Valves / fittings** | Inline valves become valve elements. A fitting object with no stored valve kind is taken as a **gate valve** (and reported as a guess). |
| **Pumps** | The pump symbol, its label and its curve **reference** (see the next table; older drawings carry only a placeholder that is skipped). |
| **Project data** | Project number, operator, object, building, date, clerk, hazard class, storage type, pipe standard, deluge data, fluid density and viscosity, friction method, results/pipe-list start pages, foam flag, design-area density and area. On newer drawings also the protection matrix (design areas) and the active area's sprinkler membership. |

### What does **not** come across

"Older drawing" below means the 2012-era file format (stored as plain XDATA);
"newer drawing" means the current DWG with typed objects.

| Item | What to do |
|---|---|
| **Supply value** | A drawing that stores a "pressure at pump" becomes a fixed-pressure supply. An older drawing stores no pressure: the import creates the feed-in but marks it **not set** (next section). A newer drawing with a stored pressure of 0 gets no feed-in at all — place one with `SPRI_SUPPLY`. |
| **Pump curve** | The source pump object stores only a reference to a curve, not the curve itself. On newer drawings the pump symbol is placed with a placeholder manual curve (0 l/min → 4.0 bar, 1000 → 3.0, 2000 → 1.5); replace it with the real curve (`SPRI_EDIT` on the pump) or delete the pump before calculating. On older drawings the placeholder pump is skipped and only the feed-in remains. |
| **Design-area membership** | Not restored as a whole. On newer drawings the **active** area's membership is rebuilt from the stored area number; the other areas come from the protection matrix without members. Older drawings carry no membership at all, so the calculation uses **all** sprinklers. Create an area with `SPRI_DESIGNAREA` to choose the heads explicitly. |
| **Inactive sprinklers** | An inactive head in the imported drawing is reported, but the element is placed active. Switch it off in the sprinkler dialog (**Active in the calculation**) or with `SPRI_AREA_TOGGLE`. |
| **Design standard** | VdS CEA 4001 / NFPA 13 / FM DS 3-0 is not part of the drawing data. Set it in `SPRI_PROJECT` (section 3). |
| **Stored results** | Never imported. Results are always recalculated. |
| **Annotations, spray points, unnamed fields** | Not part of the hydraulic model. They are listed as unmapped in the report. |
| **NPSH data** | *Not yet.* The pump model carries no NPSH values. |

### The "Supply: not set" row

After importing an older drawing, the feed-in exists but has no usable pressure.

1. Look at the dock panel (`SPRI_PANEL`), section **Network**. The **Supply:** line
   names the feed-in, for example `Supply: feed-in (no stored pressure)`.
   If there is no **Supply:** line at all, the drawing has no feed point: place one
   with `SPRI_SUPPLY` at the feed node, fill its dialog, and continue with step 4.
2. Select the feed-in symbol and open the **Properties** window. In the plugin
   parameters:
   - **Supply status** reads `not set` (this row is read-only),
   - **Kind** reads `fixed`,
   - **Fixed pressure (bar)** reads `0`.
3. Set the supply — either way:
   - **With the feed-in selected, type `SPRI_EDIT`.** The Supply dialog opens.
     Choose the **Supply kind**:
     - **Fixed pressure** — enter the pressure at the feed point;
     - **Water main / flow test** — static pressure, residual pressure, test flow,
       elevation difference;
     - **Pump from catalog / manual curve** — pick a catalog pump or type 3–6
       curve points, plus suction pressure;
     - **Tank with water level** — enter the water level in metres.
     Confirm with OK.
   - Or edit **Kind** and the matching pressure value directly in the Properties
     window. **Kind** accepts `fixed`, `main`, `pump` or `tank`.
4. **Check:** the Properties row **Supply status** now reads `set`, the panel
   **Supply:** line names the entered supply, and `SPRI_CALC` no longer stops with
   `SPRI_CALC: no supply pressure/pump entered: set the supply first`.

Running `SPRI_SUPPLY` places a **new** feed-in symbol. On an imported drawing, edit
the existing feed-in instead (unless you really want a second feed point).

**Check the import with `SPRI_CHECK`:** it prints the element counts and any
topology errors, for example a feeding point that is not linked, a sprinkler that
is not linked, or a node numbering problem. Fix those before calculating.

---

## 3. Project data

`SPRI_PROJECT` edits the project header and the design basis and saves them
**in the drawing**. It runs as a short series of dialogs; **Next** moves on,
**Cancel** discards the run.

### The dialogs

1. **Project data**
   - **Project** — project number, operator, street, city, object, building, date,
     clerk.
   - **Standard and system** — the **Standard** (VdS CEA 4001, NFPA 13, FM DS 3-0),
     the **System** (wet, dry, deluge, pre-action), the foam-system checkbox and the
     **Calculation method** (prescribed single pass, or worst sprinkler in two
     passes).
   - the **Hazard class**, **Pipe standard**, **Units** and
     **Equivalent-length table (project copy)** fields (section 5).
2. **Storage data** — only when the hazard class is a storage hazard: commodity
   class, storage type, ceiling height, storage height. The values are stored and
   printed in the report. They do not yet derive a K-factor, pressure or flow
   (*not yet*).
3. **Design area, hydrant and pages** — the active design area (number and
   most/least favourable), hydrant allowance (pipe number, sprinkler number, water
   flow), results and pipe-list start pages, deluge description and size.
4. **Cover sheet data** — the four **header blocks** (three lines each):
   installer, operator, building, project number; the **Company from library**
   pickers; floor and cover area number.
5. **Design basis** — design density, design area, discharge duration, hose
   allowance, storage type/class, friction law (Hazen–Williams, Darcy–Weisbach,
   power law for premix foam), default C-factor, pipe roughness, fluid (water,
   premix or custom density/viscosity), the velocity warning limit, the reducer
   equivalent length, and the sprinkler-tee option.
6. **Dry system** — only for dry and pre-action systems; the data of the water
   delivery time (section 4, *Water delivery time*):
   - **Dry pipe valve**: generic 5.5 : 1, Tyco DPV-1, Viking G-6000/G-4000 or
     Reliable DDX-LP. The valve sets the trip ratio and the minimum air pressure.
   - **Air pressure = valve minimum for the static pressure** (default) takes the valve's minimum
     supervisory air pressure for the static water pressure at the valve, from the
     manufacturer's table (generic valve: trip pressure + 20 psi, the NFPA 13
     rule). Clear it to enter your own air pressure (gauge).
   - **Dry pipe valve with quick-opening device** and the **Accelerator trip**: *pressure drop + delay* (default 3.5 psi and
     1 s, the Reliable Model B1 data sheet) or a *fixed trip time*. Use the fixed
     time for devices whose data sheet gives no drop, for example the Tyco ACC-1:
     enter the time from the manufacturer or from a trip test.

**What you will see** after the last dialog:

```
SPRI_PROJECT: VdS CEA 4001 / Wet / hazard OH1 / C=120.0 / density 2.50 mm/min / area 72.0 m² / velocity warning 10.00 m/s
SPRI_PROJECT: saved in the drawing
```

If saving fails, the values apply to the session only and the second line says so —
save the drawing and run `SPRI_PROJECT` again.

### Standard and hazard class

The **Hazard class** list belongs to the chosen standard. Picking a class pre-fills
the design density, design area, discharge duration and hose allowance from the
standard's table (where the table has an entry); you can edit all four afterwards. A
hazard class from another standard is rejected with `hazard class … belongs to
another standard`.

**Check after an import:** the design standard is *not* imported. Set the standard
first, then the hazard class; otherwise the imported hazard text may not belong to
the selected standard.

### Company picker (`SPRI_COMPANYCAT`)

`SPRI_COMPANYCAT` (ribbon: **Catalogs** ▸ **Company records**) manages a library of
company addresses: **New company**, **Copy company**, **Edit company**,
**Delete company**. Each record has a name, street, city and type (installer,
planner, operator, other). The library lives in
`~/.config/OpenSprink/companies.json`.

In `SPRI_PROJECT`, the **Company from library** picker next to the installer and
operator blocks **copies** the selected company's three lines into the project.
The project then owns the text: deleting the library entry later does not change
the project, and the cover prints the same on a PC without the library.

A company logo is *not yet* stored.

### Equivalent-length table choice

The **Equivalent-length table (project copy)** choice in the first dialog selects
the table for this project:

- `Keep the current project table` leaves the project's table unchanged;
- any other entry copies that table into the project record when you finish the
  dialog run with OK.

The calculation works from the **project's copy**, not from the library (section 5).
If you edit the library afterwards, the project keeps working with the copy it has.

---

## 4. Calculate, results and report

### Check, then calculate

1. `SPRI_CHECK` — gathers the drawing, builds the network and prints a digest:
   pipes, sprinklers, hydrants, valves/pumps, feed points, nodes, automatic
   fittings, plus every error and warning. Errors stop the calculation.
2. `SPRI_CALC` (ribbon: **Calculate** ▸ **Calculate**).
   - If the project has several design areas and none is chosen, a **Design area**
     dialog appears; pick one and press **Calculate**.
   - With the calculation method **Worst sprinkler**, the run makes two passes and
     reports the governing head.

**What you will see** on the command line:

```
SPRI_CALC: 44 node(s), 42 pipe(s), 31 emitter(s); total demand 1250.40 l/min; 7 iteration(s)
SPRI_CALC: supply pressure available 4.200 bar, surplus 0.350 bar
SPRI_CALC: sprinkler pressure min/max 0.520/0.610; max velocity 4.80; 0 warning(s)
```

Warnings are printed with a code, for example velocity above the limit, sprinkler
below its minimum pressure, supply insufficient, negative reserve, or an unstable
pump duty point (section 6).

If the drawing stores no results yet, `SPRI_RESULTS` answers
`SPRI_RESULTS: no stored results; run SPRI_CALC first`.

### Water delivery time (`SPRI_DELIVERY`)

> **Unverified – use at your own risk.** The water delivery time has not been
> verified. Unlike the Hazen–Williams calculation, which was tested against a
> baseline of results from established calculation programs, it has **no
> baseline**: it has not been checked against any approved or listed simulator
> or against real-world trip tests. The checks below only show that the model
> reproduces textbook solutions and one published research program; they are not
> a verification. Do not rely on the result; confirm the delivery time with a
> listed program or a trip test.

Dry and pre-action systems only (ribbon: **Calculate** ▸ **Delivery time**).

1. Click **Delivery time**. The plugin calculates the drawing first (`SPRI_CALC`,
   the project's design area), so the delivery time always belongs to the current
   drawing. If the calculation stops with an error, there is no delivery time.
2. The delivery time then runs with the open sprinklers you picked before, or, if
   you have not picked any, with the standard's number chosen automatically: the
   most remote sprinkler by pipe length, the next one on its branch line, and for
   four the two on the adjacent branch line (NFPA 13 Table 8.2.4.3.2: 1 for light
   hazard, 2 for ordinary hazard, 4 for extra hazard and high-piled storage;
   NFPA 13 8.2.4.4).
3. A window shows the result: the delivery time against the standard's limit,
   the valve trip and transit times, the valve and air figures, first water at each
   open sprinkler, and the notes.
4. To choose the open sprinklers yourself, click **Choose open sprinklers…** in the
   window. Pick the most remote sprinklers (the prompt shows how many you picked and
   how many the standard asks for; pick one again to remove it; a window picks
   several) and press **Enter**: the delivery time runs again with them and the
   window opens again.

The picked sprinklers open together at time 0. The calculation then follows the
system: the air vents through the open sprinklers, the valve trips (differential
or accelerator), and the water fills the pipes, pushing the remaining air out. The
**water delivery time** is first water at the last of the open sprinklers, so with
several picked it is the time at the farthest one. The command line shows it, for
example

```
Water delivery time 23.4 s (valve trip 6.1 s; first water at the last of 2 open sprinkler(s)). Limit 50 s (NFPA 13-2025 Table 8.2.4.3.2 (ordinary hazard, 2 sprinklers, 50 s)).
```

The result is stored with the calculation results and appears in the results
window and the report, with the valve, air pressure, trip pressure, open sprinklers
and the method. A new calculation replaces the results and with them the delivery
time: click **Delivery time** again (the picked sprinklers are remembered).

The results window and the report show the unverified notice with every delivery
time. Read the result at most as a rough design check:

- The end point is **first water**, without a safety factor. NFPA 13 and FM time
  until the design pressure is reached and maintained; that build-up is not
  included. Add any margin you need yourself.
- NFPA 13 8.2.4.3 accepts calculated delivery times from a **listed** program
  only; this calculation is not listed.
- Air in dead-end mains and branch lines is treated as trapped and compressed. For
  systems with a large dead-end main this can give a shorter time than other
  programs; see `docs/DELIVERY_TIME.md`.
- Pumps, foam premix and looped (gridded) dry systems are not calculated; the
  command says why.

### The results window (`SPRI_RESULTS`)

`SPRI_RESULTS` opens the results dock panel. It shows:

- a **verdict card** with the feed point (design P/Q), the pump operating point
  (P/Q nominal) and the reserve;
- cards for **Project**, **Network and solver**, **Design area of the run**,
  **Most demanding sprinkler and envelope** and **Supply figures**;
- the standard check and the warnings;
- the result tables (pipes, sprinklers, nodes) in collapsible sections;
- an **Export report…** button.

The same figures are used in the panel, the command line and the report, so a
number cannot differ between them.

If the drawing changed after the calculation, the panel shows
`⚠ Results out of date — the drawing changed. Run SPRI_CALC.`

### Colour overlay (`SPRI_COLOR`)

`SPRI_COLOR` colours the drawing by the stored results:

- without an argument it cycles: velocity → pressure → flow → pressure loss →
  supplied water → off;
- with an argument it sets that mode: `SPRI_COLOR VELOCITY`, `PRESSURE`, `FLOW`,
  `LOSS`, `SUPPLY` or `OFF`. The short forms `S`, `W`, `D`, `F`, `A` are accepted
  too.

**What you will see:** `SPRI_COLOR: velocity` and a range line such as
`Minimum/maximum velocity: 0.40 m/s … 4.80 m/s`. The overlay is display only; it
writes nothing to the model.

`SPRI_LABELS` switches the result labels on and off; `SPRI_LABELS_SETUP` chooses
what they show (node/sprinkler/pipe numbers, DN, flow, velocity, length, pressure,
coverage circles) and the plot scale and text height.

### Export the report (`SPRI_RESULTS_EXPORT`)

Type `SPRI_RESULTS_EXPORT` (ribbon and panel: **Export report…**). `SPRI_REPORT`
opens the same dialog. The dialog has:

- **Format** — **PDF (.pdf)**, **Excel (.xlsx)**, **CSV (.csv)**, **HTML (.html)**;
- **File** — a save-file picker. The extension is adjusted to the format.
- the **page flags** and start pages (below);
- the **value display** settings (below).

Press **Export**. If the file already exists, you are asked
`Overwrite existing file?` before anything is written.

| Format | Content |
|---|---|
| **PDF** | A4 portrait, printable report with page breaks and repeated table headers. |
| **Excel (.xlsx)** | One sheet for the summary and one per result table. |
| **CSV (.csv)** | One UTF-8 file (semicolon separated) with the three result tables. |
| **HTML (.html)** | A self-contained printable report; opens in any browser. |

**Pages.** The dialog has one checkbox per report page: project data and results,
table with calculation data, NFPA node list, NFPA pipe list, equivalent-length
table, pump curve graphic, pump curve table, fittings, pipe lengths, pipe lists.
The two number fields set the first page of the results and of the pipe list.
`SPRI_PAGES` prints the same ten switches on the command line as
`on  Flag_1  Project data and results` and so on.

**Value display.** These rules affect the **printed** values only, never the
calculation, and they are saved in the drawing:

| Setting | Default | Meaning |
|---|---|---|
| **Flow accuracy (l/min)** | `0.1` | The "minimum flow" of the report. A flow smaller than this is the value 0. |
| **Pressure accuracy (bar)** | `0.001` | The same threshold for pressure. |
| **Hide values below the accuracy threshold** | off | Off: a value below the threshold prints as `0.0`. On: the cell is left empty. |
| **Always print out values positively** | off | Off: a real reverse flow keeps its minus sign. |
| **Print values = 0.0 as space** | on | A value that rounds to zero at the printed precision is printed as an empty cell. |

### What to check after a calculation

- **Supply line:** "supply sufficient" with a positive reserve, or the reason why
  not (shortfall, negative reserve).
- **Sprinkler pressures:** every active sprinkler is at or above its minimum
  pressure (the warning names the head and the value).
- **Velocity:** the maximum is below your limit (VdS advisory 10 m/s; NFPA and FM
  have their own limits or none).
- **Design area:** the command line says which area was calculated, or that all
  sprinklers were used.
- **Results are fresh:** no "results are out of date" warning.

---

## 5. Tables stored in the project

The equivalent lengths and inner diameters used by the calculation are stored
**in the project**, as a copy of a table. The calculation works from that copy, not
from the library.

### The project table

- The table is chosen in `SPRI_PROJECT` (**Equivalent-length table (project copy)**)
  or with the table manager's **Use in project** action.
- Choosing a table copies it into the drawing. Editing the library afterwards does
  **not** change the project.
- The table holds, per DN: the inner diameter, and the equivalent lengths for tee,
  elbow, screwed elbow (Winkel), gate valve, check valve, wet/dry alarm valve and
  deluge valve.
- The table is written for Hazen–Williams C = 120. For another C-factor the
  equivalent lengths (table values and manual valve lengths) are corrected by
  `(C / 120)^1.85`. `SPRI_AEQUIVAL_COEFF` shows the factors.

### Checking and updating the project table

| Command | What it does |
|---|---|
| `SPRI_TABLES_CHECK` | Compares the project's copy with the library and prints every difference (up to 40 lines), or `Table data matches the library; nothing to update.` |
| `SPRI_TABLES_UPDATE` | Prints the same review **without changing anything**. Nothing is written. |
| `SPRI_TABLES_UPDATE_APPLY` | Applies the library values to the project table and saves the drawing. |
| `SPRI_TABLES_KEEP` | Keeps the project values and acknowledges the difference, so the notice stops appearing for this library state. |

When a project table differs from the library, the program shows a notice whenever
it gathers the drawing (for example during `SPRI_CHECK` or `SPRI_CALC`):
`SPRI_TABLES: project table '…' differs from the library (…); run SPRI_TABLES_UPDATE
to review, or SPRI_TABLES_KEEP to keep the project values`.

**Check** after an update: `SPRI_TABLES_CHECK` says the table matches, and stored
results are now marked with the previous table hash, so recalculate.

### The table manager (`SPRI_AEQUIVAL`)

`SPRI_AEQUIVAL` (ribbon: **Catalogs** ▸ **Equivalent-length tables**) lists:

- **Built-in** and **open** tables — read-only;
- **user** tables from `~/.config/OpenSprink/aequival.json` — editable.

Actions: **New**, **Copy**, **Edit**, **Delete**, **Import…**, **Export…**,
**Show coefficients**, **Use in project**. Import accepts a native table or an
`AEQUIVAL.dat` (each section becomes a user table with a new id). Copy a read-only
table to make it editable.

**Use in project** copies the selected table into the current drawing and saves it.
Editing the library never changes a project on its own — that is what the
`SPRI_TABLES_*` commands are for.

### Values entered on an element win over the table

A value you enter on an element is used by the calculation, not the table value:

- **Pipe inner diameter.** A diameter entered on the pipe overrides the table. The
  **Pipe standard / series** choice still resolves the diameter from that series; if
  the series has no row for the DN, the calculation reports it instead of using
  another series' diameter. (`SPRI_EDIT` on the pipe, or the Properties row
  **Inner diameter (mm)**.)
- **Valve equivalent length.** A valve has its own **Equivalent length** and a
  checkbox **Equivalent length from table**. The checkbox is **on** by default, so
  the table is used. Clear it to use your own length.
- **Sprinkler arm-over connection.** The **Arm-over equivalent length** entered on
  the sprinkler is used as entered. Its inner diameter still comes from the table
  by the arm-over DN.
- **Stored fittings length.** A pipe read from a WinSprink `.SPR` shows
  **Stored fittings length (m)**, read-only: the run's own fitting length
  (`laenge_gesamt` remainder), which the calculation uses instead of the
  table-priced counts. It is dropped automatically as soon as you change that
  pipe's length, DN or fitting counts, so it can never go stale.

**Check:** `SPRI_CALC` reports a pipe series that has no row for a DN (and names a
series that does); the Properties rows show the values you entered.

---

## 6. Pumps

### The pump catalog (`SPRI_PUMPCAT`)

`SPRI_PUMPCAT` (ribbon: **Catalogs** ▸ **Pump catalog**) manages the user catalog in
`~/.config/OpenSprink/pumps.json`. It starts empty.

- **Add pump**, **Edit pump**, **Delete pump** — name, manufacturer, notes/approval
  number, speed, and the Q/H curve.
- Curve points are entered in **l/min** and **bar** (or metres of water). A catalog
  pump needs at least 3 points; the dialog edits up to 10.
- **Import catalog** — a `PUMPKENN.dat` file or a native JSON file. Id conflicts
  are resolved by **skip**, **replace** or **rename**.
- **Export catalog** — native JSON or `PUMPKENN.dat`.

### Placing a pump (`SPRI_PUMP`)

`SPRI_PUMP` places a pump **element** on a pipe: pick the pipe, the pump snaps to the
nearest point and splits the pipe so the pump sits on a hydraulic node.

In the dialog:

- **Pump group / manufacturer** and **Pump from catalog** — the catalog is grouped
  by manufacturer; choose a pump and its Q/H curve is shown read-only;
- or choose a **manual curve** and type the Q/H points (at least 2);
- **Speed** is relative to nominal (1.0 = 100 %). The curve is scaled: flow × speed,
  head × speed².

Press OK once to show the selected pump's curve, then OK again to place it. The
dialog says so if you try to place before confirming.

A pump element does **not** create a supply. If the feed point needs a suction
pressure, a tank or a system curve, set that on the feed-in as well (section 2,
"Supply: not set").

### The unstable-branch warning

Some published curves rise slightly from shut-off to a peak before they fall. A duty
point on that rising part is hydraulically unstable: a small increase in flow raises
the head, so the operating point can jump.

```
SPRI_CALC: warning [pump-unstable-branch] Pump P1: duty point 512 l/min lies left of the curve peak (480 l/min at 4.80 bar); the rising branch is unstable (Betriebspunkt links vom Scheitelpunkt)
```

The calculation still finishes. Check the curve, the speed and the system; move the
duty point to the falling part, or choose another pump.

Other pump warnings to watch for:

- `Warning: the pump curve does not reach the design flow; the supply will be
  insufficient.`
- a negative reserve (pressure or flow) when the system demand exceeds the curve.

**Not yet:** the NPSH check. The model carries no NPSH data, so the solver cannot
warn about cavitation.

---

## 7. Compare with another calculation program

The comparison runs the same case through another calculation program and through this plugin, then
reports every value outside the engineering tolerance. It is a command-line step;
there is no in-drawing "compare" button.

### Step 1 — export the case

From the plugin:

```
SPRI_EXPORT_SPRICALC
SPRI_EXPORT_SPRICALC <folder>
```

Without a folder the export goes next to the drawing into `ExchangeExport`. The
command writes `Sprink.dat`, `PumpeAkt.DAT` when the project carries a pump-curve
record, and a `README.txt` with the run steps. You will see
`exchange export: N file(s) written to <folder>; run the calculation program on "<folder>" /1
(add /gga for the EPANET solver)`.

From the command line:

```
spri export exchange <project.json> <folder> [--given]
```

`--given` writes the project's fixed supply pressure instead of the
required-pressure search.

### Step 2 — run the calculation program

On the Windows machine:

```
<program> "<folder>" /1
```

Add `/gga` to force the EPANET (global-gradient) solver:

```
<program> "<folder>" /1 /gga
```

`/1` is the non-interactive output mode. Without a solver switch the program uses the
solver selected in its own settings.

The program reads `<folder>\Sprink.dat` and writes into the **same folder**:
`WASSER.DAT` (results), `FERTIG.DAT` (completion marker, `Error No : 0`),
`SPRINK.NEU` (accepted input) and `PumpeAkt.DAT` (pump operating point).

### Step 3 — copy back and compare

Copy `WASSER.DAT` back and run:

```
spri compare-exchange <project.json> <folder>          # required-pressure run
spri compare-exchange <project.json> <folder> --given  # fixed-pressure run
spri compare-exchange <project.json> <folder> --target <bar>
```

The comparison re-imports the exported `Sprink.dat` (its node numbers are the ones
in `WASSER.DAT`) and reports every pipe flow, velocity, friction loss, node
pressure and sprinkler flow/pressure outside the tolerance: 0.01 bar, 1 % flow
(or 0.5 l/min), 0.02 m/s.

**Before you trust a comparison:**

- **No stale `SPRINK.XML`** in the folder. The program prefers `SPRINK.XML` over
  `Sprink.dat`.
- **The same equivalent-length table** must be installed on the Windows machine.
  The exported `Sprink.dat` carries the table id; a different or missing table
  makes the fitting lengths differ.
- **`FERTIG.DAT` present.** If it is missing, the program did not finish; check
  its log and run once without `/1` to see the dialog.
- **One feed point.** The target program accepts exactly one supply. An export with more
  stops with `the project has N supplies; the target program accepts only one
  feeding point`.
- **Pump curves are not inside `Sprink.dat`.** The pump is referenced by id (and
  `PumpeAkt.DAT` is written when the project carries a pump-curve record). The
  Windows installation must have that pump curve; otherwise the run uses the
  fixed supply pressure.
- **`spri compare-exchange` needs the project file** that was exported. The plugin
  writes exchange files, but no project file; a drawing cannot be compared
  directly (*not yet*). Use the project file of the case (as the regression cases
  do).

---

## 8. Differences from other calculation programs you should know

These are deliberate choices, not accidents. They matter when you compare numbers
with an older run from another program.

### 1. Friction constant: about 1.3 % more friction in the GGA solver

Some GGA/EPANET solvers use the EPANET pipe-law constant `4.727`, which in SI
units is 613 119. That is **1.0134 ×** the standard Hazen–Williams constant
6.05·10⁵, so at the same flow it produces about **1.3 % more friction loss** than
the standard formula.

We use the standard formula (6.05·10⁵ in SI units), because the 4.727 value is a
unit-conversion artefact, not a published constant. Consequence: with everything
else equal, our pressures come out slightly **higher** than that GGA run.

The compatibility friction variant exists only for regression tests; no
project or dialog selects it.

### 2. Winkel or bend is decided by DN

At a right-angle turn the fitting is the **screwed elbow (Winkel)** up to and
including **DN 50**; above DN 50 it is the welded **bend (Bogen)**. The decision uses
the larger of the two pipe DNs, and the fitting is charged to the smaller pipe.

Only turns within 10° of a right angle get an elbow. A 45° offset, a straight
coupling or a straight reducer gets no elbow; reducers are listed with equivalent
length 0. At a head sitting straight in the branch line no tee is charged by
default; the project option **Sprinkler tee (Preis am Sprinkler)** prices it. A real
direction change at a head is always priced.

### 3. Darcy uses the full Colebrook equation

Our Darcy–Weisbach law uses the full **Colebrook–White** equation for every
turbulent flow (and `64/Re` below Re = 2350). It is continuous across the whole
range.

Some solvers split the turbulent range into a smooth-pipe law and a fully-rough law,
with a jump of +15…25 % at the switch (`65·D/ε`) and an under-prediction below it.
Near that switch, a Darcy project can therefore differ noticeably from another
run. Colebrook–White is the Moody chart the standards refer to; for water projects
(Hazen–Williams) this difference does not apply.

### 4. Closed branches show exactly 0

A branch whose sprinklers are all closed carries no water. The program sets its
pipes to **exactly 0**, not to a tiny leftover value with a random sign.

- The report prints such a value as a blank cell (the default) or as `0.0` when
  **Print values = 0.0 as space** is switched off.
- Real small flows (loops, nearly balanced paths) are not clamped, so every node's
  mass balance still closes.

### Also worth knowing

- **Velocity limits are warnings**, never errors: VdS advises 10 m/s for ordinary
  pipes; NFPA 13 states no limit (the warning is off unless you set one); FM DS 3-0
  is advisory at 3.048 m/s.
- **Zero-length arm-over connections** add no pipe and no loss in the compatibility profile.
- **The standard is a project choice.** Hazard classes pre-fill density, area,
  duration and hose allowance; you can overwrite every one of them.
- **Report display rules** (accuracy thresholds, sign, zero-as-space) hide values
  only on paper; the stored results stay exact.

---

## 9. Command reference

The command names used in this guide (the exact names the plugin handles):

| Command | What it does | Where |
|---|---|---|
| `SPRI_SETUP` | Create/refresh layers, text styles and symbol blocks | Project |
| `SPRI_PROJECT` | Project data in a series of dialogs; saved in the drawing | Project |
| `SPRI_IMPORT_SPRICAD` | Import the SpriCAD objects of the saved drawing | Project |
| `SPRI_PANEL` | Open/refresh the dock panel | Project |
| `SPRI_CHECK` | Network and fitting check with a digest | Calculate |
| `SPRI_CALC` | Calculate and store the results | Calculate |
| `SPRI_DELIVERY` | Water delivery time of a dry or pre-action system: calculates the drawing, then shows the delivery time in a window (choose the open sprinklers from there) | Calculate |
| `SPRI_RESULTS` | Results dock panel | Calculate |
| `SPRI_RESULTS_EXPORT` | Export dialog (PDF, Excel, CSV, HTML) | Calculate |
| `SPRI_REPORT` | Same export dialog (alias) | Calculate |
| `SPRI_COLOR` | Colour overlay; optional argument `S`/`W`/`D`/`F`/`A` or a long name | Calculate |
| `SPRI_LABELS` | Result labels on/off | Calculate |
| `SPRI_LABELS_SETUP` | Choose what the labels show | Calculate |
| `SPRI_PAGES` | Print the ten output-page flags | Calculate |
| `SPRI_FIND` | Find a node, pipe, sprinkler, valve or supply by number (`12`, `N12`, `R12-1`); selects every hit; a node selects the pipes, sprinklers and valves connected to it (no zoom) | Calculate |
| `SPRI_TABLES_CHECK` | Compare the project table with the library | Catalogs |
| `SPRI_TABLES_UPDATE` | Review the differences (no write) | Catalogs |
| `SPRI_TABLES_UPDATE_APPLY` | Apply the library values to the project | Catalogs |
| `SPRI_TABLES_KEEP` | Keep the project values and acknowledge the notice | Catalogs |
| `SPRI_AEQUIVAL` | Equivalent-length table manager | Catalogs |
| `SPRI_AEQUIVAL_USE` | Copy a library table into the project (dialog action) | Catalogs |
| `SPRI_AEQUIVAL_COEFF` | Show the C-correction factors (dialog action) | Catalogs |
| `SPRI_COMPANYCAT` | Company record library | Catalogs |
| `SPRI_PUMPCAT` | Pump catalog | Catalogs |
| `SPRI_PUMP` | Place a pump element on a pipe | Draw |
| `SPRI_SUPPLY` | Place a feed-in symbol | Draw |
| `SPRI_EDIT` | Edit the selected element (pipe, sprinkler, valve, supply, pump) | Draw |
| `SPRI_PIPE` | Draw a pipe run. Ortho, polar tracking and snaps work as in any drawing command. While drawing: Ctrl+Z undoes the last point, a relative point such as `@0,0,3000` (drawing units) draws a vertical pipe and goes on from its end, a number is a length along the cursor | Draw |
| `SPRI_DESIGNAREA` | Create a design area from selected sprinklers; a sprinkler can belong to several design areas | Draw |
| `SPRI_PROTECTION` | Ceiling/in-rack protection matrix (button in the Project window) | Project |
| `SPRI_EXPORT_SPRICALC` | Write the `Sprink.dat` exchange files | Calculate |
| `SPRI_OPTIONS` | User interface language | Project |

Dialog-driven commands finish through internal `_APPLY` commands (for example
`SPRI_PROJECT_APPLY` and `SPRI_CALC_APPLY`). You do not type those; the dialog sends
them. `SPRI_TABLES_UPDATE_APPLY` is the exception: you run it yourself after
reviewing `SPRI_TABLES_UPDATE`.

Command-line tools outside the drawing:

| Command | What it does |
|---|---|
| `spri export exchange <project.json> <folder> [--given]` | Write the exchange files from a project file |
| `spri compare-exchange <project.json> <folder> [--given] [--target <bar>]` | Compare the project with a `WASSER.DAT` |

---

## 10. Where your data is stored

- **The project and its results live in the drawing** (a record in the DWG file).
  Save and back up the drawing; there is no separate project file to keep.
- **User catalogs** live in `~/.config/OpenSprink/`:
  - `pumps.json` — pump catalog,
  - `companies.json` — company records,
  - `aequival.json` — equivalent-length tables.
  They are created empty on first use.
- **Exchange export** goes next to the drawing into `ExchangeExport`, or into the
  folder you pass to `SPRI_EXPORT_SPRICALC`.
- **Results exports** go wherever you choose in the export dialog; nothing is
  overwritten without confirmation.
