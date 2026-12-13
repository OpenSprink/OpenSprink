<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/branding/opensprink-wordmark-dark.svg">
    <img alt="Open Sprink: fire sprinkler hydraulic calculations" src="docs/branding/opensprink-wordmark-light.svg" width="600">
  </picture>
</p>

# Open Sprink

**Sprinkler system design and hydraulic calculation, open source, inside a 3-D CAD program.**

Open Sprink is a plugin for [Open CAD Studio](https://github.com/HakanSeven12/OpenCADStudio),
the open-source CAD program. You draw the pipe network and the sprinklers in the
drawing, in plan or in 3-D; Open Sprink builds the hydraulic network from the
drawing, calculates pressures and flows for every design area, checks the result
against the selected standard and prints a complete hydraulic calculation report.

To our knowledge, Open Sprink is the **first open-source 3-D sprinkler design and
hydraulic calculation program**: the drawing, the calculation, the data tables
and the report are all open source, under the GPL.

> [!CAUTION]
> **Open Sprink is not approved, listed or certified by any recognized agency**
> (UL, FM Approvals, VdS, LPCB or any other), it is not likely ever to be, and
> its calculation has not been independently peer reviewed. Always check its
> results with a recognized, approved calculation program before you rely on
> them — see [Checking results with another program](#checking-results-with-another-program)
> and the [Disclaimer](#disclaimer).

## What it does

* **Draw the system** – mains, cross mains, branch lines, risers and drops;
  sprinklers with arm-overs, drops and flexible hoses; valves, pumps, water
  supplies, hydrants and design areas. Elbows, tees and crosses are placed
  automatically from the drawn geometry.
* **Calculate it** – tree, looped and gridded networks (global gradient
  algorithm), static head, pumps on their curves (also in parallel), check and
  alarm valves, fitting and valve equivalent lengths with C-factor correction.
  Either the required supply pressure is calculated, or the network is solved
  for a given supply or supply curve.
* **Several design areas** per drawing, each calculated on its own, with a search
  for the hydraulically most demanding sprinkler.
* **Check it against the standard** – VdS CEA 4001, NFPA 13 and FM Global
  DS 3-0: design density and area, minimum pressures, velocity limits.
* **Report** – PDF, HTML, CSV and spreadsheet: cover page, pipe and fitting table,
  sprinkler table, node pressures, supply and pump curves, standard check.
* **Exchange files** with established programs – import WinSprink `.SPR`
  projects and SpriCAD drawings; export WinSprink `.SPR` and SpriCalc `.DAT`
  files (see below).

## Install

You need **Open CAD Studio 2026.49 or newer** (plugin API v46).

1. Download and install the latest
   [Open CAD Studio release](https://github.com/HakanSeven12/OpenCADStudio/releases/latest).
2. In Open CAD Studio run the **`PLUGINS`** command (or open **Plugin Manager**
   from the Start page).
3. Find **Sprinkler (Open Sprink)** in the list of available plugins and press
   **Install**. If it is not listed yet, choose **Add a repository**, enter
   `OpenSprink/OpenSprink`, pick the latest release and press **Install**.
4. Restart Open CAD Studio. The **Sprinkler** ribbon tab appears.

The [user guide](docs/USER_GUIDE.md) walks through a first project.

### Manual install

1. From the [latest release](../../releases/latest) download `plugin.toml` and
   the library for your system:

   | System | File | Rename to |
   |---|---|---|
   | Linux x86-64 / ARM64 | `spri-ocs-linux-x86_64.so` / `spri-ocs-linux-aarch64.so` | `libspri_ocs.so` |
   | macOS Intel / Apple silicon | `spri-ocs-macos-x86_64.dylib` / `spri-ocs-macos-aarch64.dylib` | `libspri_ocs.dylib` |
   | Windows x86-64 / ARM64 | `spri-ocs-windows-x86_64.dll` / `spri-ocs-windows-aarch64.dll` | `spri_ocs.dll` |

2. Put both files into the plugin folder (create it if it does not exist):
   * Linux: `~/.config/OpenCADStudio/plugins/spri-ocs/`
   * macOS: `~/Library/Application Support/OpenCADStudio/plugins/spri-ocs/`
   * Windows: `%APPDATA%\OpenCADStudio\plugins\spri-ocs\`
3. Restart Open CAD Studio.

## How the calculation was tested

**Hazen-Williams (water).** Compared with 25 synthetic benchmark networks
calculated in a licensed commercial program: average agreement 99.992 %.

| | Result |
|---|---|
| Networks | 25 (trees, gridded and looped systems, 6–150 sprinklers) |
| Total sprinkler demand | mean deviation 0.008 % |
| Required supply pressure | mean deviation 0.10 %, largest 1.21 % |
| Sprinkler pressure | largest deviation 0.023 bar |
| Pass / fail verdict | the same in all 25 networks |

Both programs calculated the same drawings with the same pipe table and the
same fittings. Two large gridded networks differ by about 1 % in the required
supply pressure although every pipe, fitting and length agrees; they are listed
with their cause in [`benchmarks/README.md`](benchmarks/README.md).

The benchmark networks are fictitious and published as drawings in
[`benchmarks/`](benchmarks/): tree, gridded and looped systems, calculated for a
minimum pressure at a number of sprinklers, for a design density over a design
area and for a given supply pressure, including cases that pass narrowly and
cases that fail because a main or a branch line is undersized. You can open
them in Open CAD Studio as sample projects, and the same drawings run in the
test suite on every pull request.

The test suite also checks the engine against independent hand calculations,
published formula values and an independent re-calculation of every
stored result (pipe friction, static head, sprinkler discharge, velocities and
pump operating points).

> **The Darcy-Weisbach calculation is implemented but has NOT been tested for
> accuracy against another program.**
>
> **The foam premix (power-law) friction, the foam concentrate data and every
> other foam-related calculation are implemented but have NOT been tested for
> accuracy.** Do not use them for a real design without an independent check.
>
> Open Sprink calculates a project with these methods only after **Allow untested
> methods** is ticked in the project dialog, and prints a warning on every such
> report.

## Checking results with another program

Because Open Sprink is not approved and not peer reviewed, it can **export a
project to established programs**, so that every calculation can be checked
with a recognized, approved program before it is used:

* **WinSprink** – `.SPR` project export;
* **SpriCalc** (the calculation program of SpriCAD) – `.DAT` input export.

Export for **Elite Fire** is planned. Until Open Sprink has matured, always
check its results with a recognized program.

## Known issues and reporting errors

Every known problem that can affect a result is listed in
[KNOWN_ISSUES.md](KNOWN_ISSUES.md) — check it before you rely on a result. If you
find a wrong or suspicious result, report it with the **Calculation error** issue
form; calculation errors are handled first and confirmed ones are announced in
`KNOWN_ISSUES.md` straight away. The process is described in
[docs/CALCULATION_ERRORS.md](docs/CALCULATION_ERRORS.md). Watch the repository's
releases to be told about fixes.

## Data sources

Every table value comes from a published source and is cited next to the data:
the standards' equivalent-length tables (VdS CEA 4001, NFPA 13, FM DS 3-0),
pipe dimensions from the pipe standards and manufacturers' catalogues, and
valve, flexible-hose, pump and foam-concentrate data from the manufacturers'
published data sheets. Values the sources do not print (for example fittings
at DN 15 and DN 300…600) are derived by a stated method and marked as such. See
`crates/spri-catalog/data/` and
[`REFERENCES.md`](crates/spri-catalog/data/equivalent_lengths/REFERENCES.md).

## Build from source

Requires a current stable Rust toolchain.

```console
git clone https://github.com/OpenSprink/OpenSprink.git
cd OpenSprink
cargo test --workspace          # the full test suite
cargo build --release -p spri-ocs
scripts/install-ocs-plugin.sh   # build and copy into the local plugins folder
```

Cargo fetches the Open CAD Studio plugin API (`ocs_plugin_api`) from Git at the
revision pinned in `crates/spri-ocs/Cargo.toml`; no local Open CAD Studio
checkout is needed.

| Crate | Contents |
|---|---|
| `spri-model` | Network model (nodes, pipes, sprinklers, pumps, supplies, valves), units, design inputs, results |
| `spri-hydraulics` | Solver and loss laws |
| `spri-calc` | Calculation engine: fittings, equivalent lengths, pumps, design areas |
| `spri-design` | Standard checks and design basis |
| `spri-geom` | Network topology and fittings from the drawing geometry |
| `spri-catalog` | Equivalent-length tables, pipe series, valves, flexible hoses, pumps, premix |
| `spri-io` | File formats (import/export) |
| `spri-symbols` | Symbol libraries |
| `spri-ocs` | The Open CAD Studio plugin |
| `spri-cli` | Command-line tool `spri` |

## Contributing

Bug reports and pull requests are welcome. Every pull request runs the test
suite on Linux, Windows and macOS; please add a test with every fix. See
[CONTRIBUTING.md](CONTRIBUTING.md).

## Disclaimer

Open Sprink is a **calculation aid, not an engineering or design service**. The qualified fire-protection designer remains responsible for the model and geometry, input data and assumptions, standard and edition selected, interpretation of the results, the final design, and compliance with applicable standards, project requirements and the requirements of the authority having jurisdiction and the insurer. **Independently check every design and result** using a recognized calculation program accepted for the project and a qualified professional review before relying on or submitting it. A passing check in Open Sprink is not proof of compliance or acceptance.

Open Sprink is **not approved, listed or certified** by VdS, NFPA, FM Global, UL, LPCB or any authority, and it has not been independently peer reviewed. The Hazen–Williams benchmark comparison is limited testing, not proof that a particular result is correct. **Darcy–Weisbach and all foam/premix calculations are untested.** **The water delivery time of dry and pre-action systems is unverified:** unlike the Hazen–Williams calculation, which was tested against a baseline of results from established programs, it has no baseline and has not been checked against any approved or listed simulator or real-world trip tests. Do not use those calculations for a real design without independent validation; use the delivery time at your own risk. Export to WinSprink or SpriCalc is an option for checking, not an endorsement or guarantee.

Reports are outputs of the user’s model, not a certification, approval or independent assurance to a client, insurer, authority or other third party. A recipient must not treat a report as a substitute for its own review or the responsible designer’s sign-off. Design errors or unsuitable assumptions can result in rejection, rework, delay, penalties, insurance disputes, property damage or injury.

**THE PROGRAM IS PROVIDED “AS IS,” WITHOUT WARRANTY OF ANY KIND. USE IT AT YOUR OWN RISK.** To the maximum extent permitted by applicable law, the author and contributors disclaim warranties and liability for loss or damage arising from use or inability to use the program or its outputs. Nothing here excludes or limits liability to the extent it cannot lawfully be excluded or limited, including liability for intentional misconduct, fraudulent concealment, gross negligence where non-excludable, death or personal injury caused by negligence where non-excludable, and mandatory product liability. See [GPL-3.0-only, §§ 15–17](LICENSE).

Names of standards, authorities, manufacturers and commercial programs identify standards, data sources or file formats only; Open Sprink is not affiliated with, sponsored by or endorsed by them. See [Trademarks](#trademarks).

## Trademarks

SpriCAD, SpriCalc, WinSprink, Elite Fire, VdS, NFPA, FM Global, UL, LPCB,
Open CAD Studio and all manufacturer and product names mentioned in this
repository are trademarks of their respective owners. Open Sprink is not
affiliated with, sponsored by or endorsed by any of them. The names are used
only to identify file formats, standards, approval bodies or the source of a
value.

## License

GPL-3.0-only, see [LICENSE](LICENSE). Third-party licences of the dependencies
are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
