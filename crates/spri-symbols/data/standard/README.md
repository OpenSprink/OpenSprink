# Standard symbol library

The fifteen drawings `std_01…std_15` are the project's own work. They were
designed for Open Sprink from basic geometry (circles, lines, arcs, triangles,
bow-ties and Y shapes); they are **not** traced, scanned or otherwise copied
from any vendor, manufacturer or standards-body artwork, and no drawing in this
directory reproduces a published symbol table figure.

Each file is a plain JSON description of primitives in a nominal symbol space.
`crates/spri-symbols/build.rs` embeds every file at compile time, and
`scripts/sync-symbols.sh` validates the set before a build. The insertion point
is the file's `attach` field, and the pipe runs along +x.

## Licence

These drawings are part of Open Sprink and are licensed under the repository
licence, **GPL-3.0-only**. See the repository-root `LICENSE` file.
