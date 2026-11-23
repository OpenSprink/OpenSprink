# `.SPR` import limitations

## Sprinkler/nozzle discharge exponent (Lechler)

`Sprink.dat` carries an explicit Lechler-nozzle flag (format-E record, column
40), so the `.dat` importer sets the emitter exponent
`n = 0.4` for Lechler nozzles and `n = 0.5` otherwise
(`crates/spri-io/src/import/dat/mod.rs`).

The WinSprink `.SPR` object model has **no equivalent flag**:

- `CSpriObj` (`crates/spri-io/src/spr/model.rs`) stores the type name,
  K-factor, minimum pressure, label and two open trailing doubles, but
  no nozzle-type discriminator is stored.
- The sprinkler instance (`SprinklerStream`) only references a type by name.

Therefore the `.SPR` importer currently pins **n = 0.5** for every sprinkler
type (`crates/spri-io/src/import/spr/mod.rs`, `KFactor::from_l_min_bar(k, 0.5)`).
A `.SPR` file that contains Lechler nozzles would be imported with the wrong
discharge exponent. This is a documented limitation, not an unnoticed default;
it is pinned by `spr_import_pins_the_sprinkler_exponent_to_one_half` in
`crates/spri-io/src/import/spr/tests.rs`.

If `.SPR` can represent nozzles (needs a file that shows a non-0.5 law; no
known file does), `CSpriObj` will need a typed flag and
the importer must choose `0.4`; then remove this note.
