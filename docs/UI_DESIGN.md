# Sprinkler plugin: interface design (Open CAD Studio 2026.47, plugin API v28)

Goal: an interface that feels native to OCS and is far more readable than a conventional CAD drawing workflow, built only from the
controls the plugin API offers (dockable panels with fields/tables/buttons, dialogs, ribbon with SVG icons,
coloured preview wires, display-only entities, quad panels).

## 1. Ribbon tab "Sprinkler"
Three groups, OCS icon style (`crates/spri-ocs/icons/`):
- **Project:** Project (large), Setup, Panel (opens the dock panel).
- **Draw:** Pipe (large), Branch, Convert, Sprinkler (large, dropdown: upright / pendent / sidewall / ESFR / dry),
  Supply, Valve, Design area.
- **Calculate:** Check, Calculate (large), Results, Labels, Colour mode (dropdown: off / velocity / pressure / flow).

## 2. Dock panel "Sprinkler" (`SPRI_PANEL`, right side, 340 px)
Always reflects the current drawing; refreshed after every plugin command.
1. **Project** (collapsible fields): standard · hazard class · density/area · pipe series · C · fluid; button
   *Edit project…*
2. **Network:** counts (pipes / sprinklers / nodes / supplies) and a status line: `✓ network valid` or
   `✗ 3 problems`, plus button *Check*. Problems listed as one line each (code, short text); a button next to each
   issue zooms/selects it (`SPRI_SHOW <handle>`).
3. **Design areas:** table (name, sprinklers, area m², density); buttons *New area*, *Calculate selected*.
4. **Result** (after a calculation), a clear verdict first:
   `✓ Supply sufficient: 4.21 bar required at 1,234 l/min (available 5.00 bar, reserve 0.79 bar)` or `✗ …`.
   Key figures: required pressure and flow at the supply, min/max sprinkler pressure (with the sprinkler named),
   max velocity (pipe named), iterations. Then the warning list (velocity above limit, pressure below minimum,
   pressure above maximum). Buttons *Pipe table*, *Sprinkler table*, *Report…* (later).
5. **Display:** labels on/off, colour mode choice, label content (Q / v / p / DN) checkboxes, text height.

## 3. Results in the drawing (regenerated, display-only, never saved)
- **Colour overlay:** each pipe re-drawn as a slightly wider coloured line on layer `SPRI-RESULT`, colour from a
  4-step scale with a legend block at the supply (velocity: < 2, 2–5, 5–10, > 10 m/s; pressure and flow scales
  computed from the result range). Green → amber → red; a colour-blind-safe palette (blue / teal / amber / red).
- **Labels:** small, uncluttered, one line per pipe placed at mid-segment above the pipe, rotated with it,
  `DN50 · 312 l/min · 2.6 m/s`; sprinklers get `1.23 bar · 88.7 l/min` next to the head. Collision avoidance: skip a
  label if it overlaps a previous one by more than 30 % (pipes shorter than the label get no label). Text height
  follows the drawing scale setting.
- **Critical path:** the hydraulically most remote sprinkler gets a ring marker; the path from supply to it is
  highlighted (thicker overlay).

## 4. Drawing feedback
- Pipe drawing: the preview wire is coloured by role (main / cross main / branch); segments snap to existing pipe
  ends and onto pipes (T-junction) within the topology tolerance; the command line shows `DN50 · 3.20 m` after each
  segment.
- Sprinkler placement: snaps onto the nearest pipe end or onto a pipe (splits it); preview shows the symbol.
- Quad panel on a selected pipe or sprinkler: DN / role / K quick edit, "Show result".

## 5. Not available in plugin API v28 (host additions later)
Persistent overlays that survive regeneration without re-creating entities, editable properties for arbitrary
entities, text in preview wires. Workarounds above use display-only entities and the panel.
