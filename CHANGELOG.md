# Changelog

Every release of the Open Sprink plugin for Open CAD Studio. The newest is first.
Each release needs the Open CAD Studio version it names, or a newer one.

## 0.1.8 — 2026-12-21

Requires Open CAD Studio 2026.52.

- Built for Open CAD Studio 2026.52 (plugin API v81). Builds for 2026.51 do not
  load in 2026.52; earlier releases stay available for older Open CAD Studio versions.

## 0.1.7 — 2026-12-15

Requires Open CAD Studio 2026.51.

- Built for Open CAD Studio 2026.51 (plugin API v66). Builds for 2026.49 do not
  load in 2026.51; earlier releases stay available for older Open CAD Studio versions.

## 0.1.6 — 2026-12-15

Requires Open CAD Studio 2026.49.

- Fixed: **Check system** named one random pipe and sprinkler of a network part that
  has no connection to a water supply. Removing them only moved the message to the
  next pipe of the same part. The message now gives the size of the part (pipes and
  sprinklers), selects all of it, and names the spot where it comes closest to the
  supplied piping, with the gap in mm. A network copied in from another drawing and
  pasted slightly off its riser shows up at once this way.
- Fixed: on a network that is not yet in the project record (for example one copied
  in from another drawing, before its first successful calculation), every check
  numbered the pieces of a split pipe one higher (`R39.11` became `R39.12`, then
  `R39.13`, ...). The numbers now stay put.
- Fixed: the first command after opening such a drawing (often the dock panel) froze
  Open CAD Studio for about 45 seconds while it filled in the missing element
  properties. It now takes well under a second.
- Build: the weekly Open CAD Studio update failed while refreshing the third-party
  notices (the runner's Python was too old). The release workflows now use the
  Node 24 versions of their GitHub actions.

## 0.1.5 — 2026-12-12

Requires Open CAD Studio 2026.49.

- New: **water delivery time** of dry and pre-action systems (**Calculate** ▸
  **Delivery time**, `SPRI_DELIVERY`). After the calculation, pick the most remote
  sprinklers open in the delivery test (NFPA 13 8.2.4.3; the prompt shows the number
  Table 8.2.4.3.2 asks for), or press Enter with none picked for the standard's
  number chosen automatically. A transient simulation (air venting, valve trip,
  water filling the pipes, trapped air in dead ends) gives the trip time and first
  water at the last open sprinkler, without a safety factor. The result is stored
  with the calculation and shown in the results window and the report. Method,
  sources, checks and limits: `docs/DELIVERY_TIME.md`.
  **Unverified – use at your own risk:** unlike the Hazen–Williams calculation,
  which was tested against a baseline of established programs, the delivery time
  has no baseline and has not been checked against any approved or listed
  simulator or real-world trip tests. Every result carries this notice.
- New **Dry system** page in the Project window (dry and pre-action systems): dry
  pipe valve (generic 5.5 : 1, Tyco DPV-1, Viking G-6000/G-4000, Reliable DDX-LP),
  air pressure from the valve's minimum table or entered (gauge), and the
  accelerator as pressure drop + delay or a fixed trip time. The air pressure and
  accelerator fields moved there from the Design basis page; an air pressure stored
  by an older version is not used (the valve minimum applies until you enter one).
- Changed: the old estimated delivery time is gone. Drawings calculated with an
  older version show "not calculated" until you run **Delivery time**.
- Fixed: while drawing pipes, the clicks after the first segment lost ortho and polar
  tracking and fell to elevation 0. The pipe command stays a normal point prompt, so
  the run keeps its elevation. The typed `U` and `E` options of 0.1.4 needed a text
  prompt, which caused this, and are replaced: Ctrl+Z undoes the last point, and a
  relative point such as `@0,0,3000` (or ortho along Z with a typed length in a 3D
  view) draws a vertical pipe and goes on from its end.
- Sprinkler dialog: choosing a flexible hose model fills the length list with that
  model's lengths at once (before, the lengths appeared only after OK).
- Valve dialog: the manufacturer list shows only valves of the chosen valve kind and
  updates when the kind changes.
- Valves: the valve command keeps placing the same valve at every pick until Enter or
  Esc.
- Find number (`SPRI_FIND`): the ribbon button now asks for the number (before, it
  ended without a prompt). Valves and supplies are found too, and a bare number such
  as `12` finds every element with that number (`N12`, `R12`, `S12`, ...) and selects
  them all. A node selects the pipes, sprinklers, valves and supplies connected to
  it. The command no longer zooms: the zoom window around several hits landed on an
  unrelated spot of the drawing.
- The dock panel button (`SPRI_PANEL`) moved from the Calculate group to the Project
  group.
- Fixed: with two water supplies that each have a pump, a calculation could fail with
  "network did not converge". The solver let one pump push water backwards through the
  other pump; a fire pump's discharge check valve prevents that, and the calculation now
  treats it that way. Results of networks whose pumps all deliver forward are unchanged.
- Fixed: check valves on the discharge (and suction) of two pump trains were refused
  with "check-valve-in-loop" although there was no loop, and an idle pump between two
  check valves kept the calculation from converging. The valve's direction is now taken
  from the side without sprinklers, and the error names the real reason.
- Fixed: the project window saved nothing when a value was refused on Apply. The window
  closed, the input was lost and the reason was never shown. Every plugin dialog now
  stays open with the error instead. An imported drawing without a hazard class (design
  density, area and duration 0, "not set") is no longer refused at all.
- Delivery time (`SPRI_DELIVERY`) works like the other calculation buttons: it
  calculates the drawing first, runs the delivery time with the picked (or the
  automatic) open sprinklers and shows the result in a window. **Choose open
  sprinklers…** in that window picks them.
- The network check lists elements that were deleted from the drawing but are still in
  the project record as one line, not one line per element (they are removed by the next
  calculation).

## 0.1.4 — 2026-12-12

Requires Open CAD Studio 2026.49.

- Pipe drawing: while drawing, type `U` to undo the last point, or `E` and a height
  (+ up, − down) to draw a vertical pipe of that length and keep drawing from its end.
  A typed number is a length along the cursor direction.
- A sprinkler can belong to several design areas. Picking it for an area adds it there
  and keeps it in its other areas; picking it again removes it from that area only.
- Side panel: the results show a coloured verdict (green: supply sufficient, red: not)
  and bold label/value rows; reserve and shortfall are coloured, a velocity over the
  limit is amber. The output pages and the result tables moved to the Results window.
- Ribbon: Ceiling/in-rack protection opens from a button in the Project window; Undo
  point (now `U`), Pipe labels (now a checkbox in the Labels window) and Connect
  crossings (done by the network check) have no buttons of their own. The Draw panel
  fits as 2 large and 15 small tools.

## 0.1.3 — 2026-12-11

Requires Open CAD Studio 2026.49.

- Fixed: the pipe dialog (and other plugin dialogs) opened twice and needed OK twice.
- Fixed: after reopening a calculated drawing, clicking a pipe selected the result
  colour line on top of it, so Edit said "the selection contains no editable plugin
  element". The result display is unclickable again, and Edit on it edits the pipe.

## 0.1.2 — 2026-12-10

Requires Open CAD Studio 2026.49.

- Fixed: confirming a drawn pipe failed with "malformed command payload" on Open CAD
  Studio 2026.49.

## 0.1.1 — 2026-12-10

- Built for Open CAD Studio 2026.49 (plugin API v46). Builds for 2026.48 do not load in
  2026.49.

## 0.1.0 — 2026-12-04

- First release, for Open CAD Studio 2026.48.
