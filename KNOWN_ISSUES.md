# Known issues and calculation warnings

This page lists every known problem that can affect a **calculation result**, with
the versions it affects and what to do. Check it before you rely on a result, and
again whenever you update. How errors are reported and handled is described in
[docs/CALCULATION_ERRORS.md](docs/CALCULATION_ERRORS.md).

Open Sprink is not approved, listed or certified by any agency and has not been
peer reviewed. Always check results with an approved calculation program.

## Confirmed calculation errors

None known.

<!--
Template for a confirmed error (newest first):

### CE-001 — <short description>  (affects vX.Y.Z … vX.Y.Z, fixed in vX.Y.Z)

* **What is wrong:** which value, in which situation, how large the error can be
  and in which direction (unsafe = too low required pressure/flow).
* **Who is affected:** standard, friction law, network type, feature.
* **What to do:** update to vX.Y.Z and recalculate; until then: workaround.
* **Reported:** #issue, date. **Fixed:** commit/release, date.
-->

## Untested calculation methods

* **Darcy-Weisbach** friction, the **foam premix (power-law) model** and every
  **foam calculation** (concentrate demand, proportioner, concentrate line) are
  implemented but have **not** been verified against another program. Open Sprink
  only calculates such a project after *Allow untested methods* is ticked in the
  project dialog, and every report of such a calculation carries a warning.

## Known limitations (by design, documented)

* **Values outside the published tables:** fitting equivalent lengths at DN 15
  and DN 300…600 in the default VdS table are taken from manufacturer data where
  available and otherwise extrapolated from the published DN 20…250 rows. The
  method and every value are listed in
  [`REFERENCES.md`](crates/spri-catalog/data/equivalent_lengths/REFERENCES.md).
* **WinSprink `.SPR` import:** a project with a second pipe group, Lechler
  nozzles (discharge exponent 0.4) or per-run data that the file does not store
  (arm-over data, loop flow split of the stored run) is not reproduced exactly.
  See [docs/SPR_IMPORT_LIMITATIONS.md](docs/SPR_IMPORT_LIMITATIONS.md).
