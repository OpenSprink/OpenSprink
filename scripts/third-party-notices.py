#!/usr/bin/env python3
"""Generate THIRD_PARTY_NOTICES.md from Cargo.lock and the crate sources.

For every dependency in the lock file the script records the name, version,
the SPDX licence expression, and the copyright line(s) found in the crate's
licence/copyright files. It then appends one full text of every licence that
appears in those expressions.

The crate sources are read from the working tree (path dependencies) and from
the Cargo caches under ``~/.cargo/registry/src`` and
``~/.cargo/git/checkouts``. Run it from anywhere:

    python3 scripts/third-party-notices.py

The output path is the repository-root ``THIRD_PARTY_NOTICES.md``.
"""

from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LOCK = ROOT / "Cargo.lock"
OUTPUT = ROOT / "THIRD_PARTY_NOTICES.md"
HOME = Path.home()
REGISTRY_SRC = HOME / ".cargo" / "registry" / "src"
GIT_CHECKOUTS = HOME / ".cargo" / "git" / "checkouts"

LICENSE_GLOBS = ("LICENSE*", "LICENCE*", "UNLICENSE*", "COPYING*", "COPYRIGHT*", "NOTICE*")
COPYRIGHT_RE = re.compile(
    r"^(?:[#*;/>]\s*)?(?:Copyright\s*(?:\([cC]\)|©)?\s*(?:\d{4}|[A-Z]|©)|©\s*\d{4}|\([cC]\)\s*\d{4})"
)
PLACEHOLDER_RE = re.compile(
    r"copyright\s*\[?yyyy|<year>|year>|name of copyright owner|name of author|all rights reserved\.?$"
    r"|free software foundation",  # the GPL/LGPL text's own notice, not the crate's
    re.IGNORECASE,
)

# The plugin API is built from Open CAD Studio's repository (a path dependency in
# a development checkout, a git dependency in the public build).
OCS_PLUGIN_API_SOURCE = "https://github.com/HakanSeven12/OpenCADStudio (crates/ocs_plugin_api)"
OCS_PLUGIN_API_AUTHORS = "the Open CAD Studio contributors"

# Cargo still accepts these deprecated spellings; present them as SPDX.
ALIASES = {
    "MIT/Apache-2.0": "MIT OR Apache-2.0",
    "Unlicense/MIT": "Unlicense OR MIT",
    "Apache-2.0/MIT": "Apache-2.0 OR MIT",
    "Apache-2.0 / MIT": "Apache-2.0 OR MIT",
}

# Text lookup keys for SPDX variants that share one licence body.
TEXT_ALIASES = {
    "GPL-3.0-only": "GPL-3.0",
    "GPL-3.0-or-later": "GPL-3.0",
    "LGPL-2.1-only": "LGPL-2.1",
    "LGPL-2.1-or-later": "LGPL-2.1",
}


def normalise_license(expression: str | None) -> str:
    expression = (expression or "").strip()
    return ALIASES.get(expression, expression) or "UNKNOWN"


def license_ids(expression: str) -> list[str]:
    """The licence identifiers in an SPDX expression, in first-use order."""
    found: list[str] = []
    for token in re.split(r"\s+(?:OR|AND|WITH)\s+|[()]", expression):
        token = token.strip()
        if not token or token in {"OR", "AND", "WITH"}:
            continue
        if token not in found:
            found.append(token)
    return found


def cargo_metadata() -> dict[tuple[str, str], tuple[Path, str | None, list[str], str | None]]:
    """Map (name, version) to the package directory, declared licence, authors
    and repository URL."""
    cargo = shutil.which("cargo") or str(HOME / ".cargo" / "bin" / "cargo")
    if not Path(cargo).exists():
        return {}
    try:
        result = subprocess.run(
            [cargo, "metadata", "--format-version", "1", "--locked", "--offline"],
            cwd=ROOT,
            check=True,
            capture_output=True,
            text=True,
        )
    except (OSError, subprocess.CalledProcessError):
        return {}
    metadata = json.loads(result.stdout)
    packages: dict[tuple[str, str], tuple[Path, str | None, list[str], str | None]] = {}
    for package in metadata.get("packages", []):
        packages[(package["name"], package["version"])] = (
            Path(package["manifest_path"]).parent,
            package.get("license"),
            list(package.get("authors") or []),
            package.get("repository"),
        )
    return packages


def fallback_dir(name: str, version: str) -> Path | None:
    """Find a package in the Cargo caches when metadata is unavailable."""
    for registry in REGISTRY_SRC.glob("*"):
        candidate = registry / f"{name}-{version}"
        if candidate.is_dir():
            return candidate
    for checkout in GIT_CHECKOUTS.glob("*"):
        for revision in checkout.iterdir():
            candidate = revision / f"{name}-{version}"
            if candidate.is_dir():
                return candidate
            manifest = revision / "Cargo.toml"
            if manifest.is_file():
                try:
                    data = tomllib.loads(manifest.read_text(encoding="utf-8"))
                except (OSError, tomllib.TOMLDecodeError):
                    continue
                package = data.get("package", {})
                if (
                    package.get("name") == name
                    and str(package.get("version")) == version
                ):
                    return revision
    return None


def licence_files(directory: Path) -> list[Path]:
    """Licence-like files in a package directory, including one parent for a
    path dependency that keeps the licence at its repository root."""
    files: list[Path] = []
    for current in (directory, directory.parent, directory.parent.parent):
        if not current.is_dir():
            continue
        for pattern in LICENSE_GLOBS:
            files.extend(sorted(current.glob(pattern)))
        if files:
            break
    unique: list[Path] = []
    seen: set[Path] = set()
    for path in files:
        if path.is_file() and path not in seen:
            seen.add(path)
            unique.append(path)
    return unique


def id_from_filename(path: Path) -> str | None:
    name = path.name.lower()
    if "mit0" in name or "mit-0" in name:
        return "MIT-0"
    if "unicode" in name:
        return "Unicode-3.0"
    if "llvm" in name:
        return "LLVM-exception"
    if "lgpl" in name:
        return "LGPL-2.1"
    if "agpl" in name or "gpl" in name:
        return "GPL-3.0"
    if "apache" in name:
        return "Apache-2.0"
    if "boost" in name or "bsl" in name:
        return "BSL-1.0"
    if "cc0" in name:
        return "CC0-1.0"
    if "unlicense" in name:
        return "Unlicense"
    if "0bsd" in name:
        return "0BSD"
    if "zlib" in name:
        return "Zlib"
    if "isc" in name:
        return "ISC"
    if "bsd" in name:
        return "BSD-2-Clause" if "2" in name else "BSD-3-Clause"
    if "mit" in name:
        return "MIT"
    return None


def classify(text: str) -> str | None:
    low = text.lower()
    if "mozilla public license version 2.0" in low:
        return "MPL-2.0"
    if "gnu lesser general public license" in low:
        return "LGPL-2.1"
    if "gnu general public license" in low and "version 3" in low:
        return "GPL-3.0"
    if "boost software license" in low:
        return "BSL-1.0"
    if "cc0 1.0 universal" in low:
        return "CC0-1.0"
    if "unencumbered software released into the public domain" in low:
        return "Unlicense"
    if "unicode license" in low:
        return "Unicode-3.0"
    if "llvm exception" in low or "llvm-exception" in low:
        return "LLVM-exception"
    if "apache license" in low and "version 2.0" in low:
        return "Apache-2.0"
    if "redistribution and use in source and binary forms" in low:
        return "BSD-3-Clause" if "neither the name" in low else "BSD-2-Clause"
    if "permission to use, copy, modify, and/or distribute this software" in low:
        if "provided that the above copyright notice" in low:
            return "ISC"
        return "0BSD"
    if "this software is provided 'as-is'" in low or "altered source versions must be plainly marked" in low:
        return "Zlib"
    if "mit no attribution" in low:
        return "MIT-0"
    if "permission is hereby granted, free of charge" in low:
        return "MIT"
    return None


def pure_text(license_id: str, text: str) -> bool:
    """Whether a file appears to contain this licence and no other."""
    low = text.lower()
    if license_id == "MIT":
        return (
            "permission is hereby granted" in low
            and "apache license" not in low
            and "redistribution and use" not in low
            and "mozilla public" not in low
        )
    if license_id == "Apache-2.0":
        return (
            "apache license" in low
            and "end of terms and conditions" in low
            and "mit license" not in low
        )
    if license_id == "BSD-2-Clause":
        return "redistribution and use" in low and "neither the name" not in low
    if license_id == "BSD-3-Clause":
        return "redistribution and use" in low and "neither the name" in low
    if license_id == "ISC":
        return "permission to use, copy, modify, and/or distribute" in low and "provided that the above copyright notice" in low
    if license_id == "0BSD":
        return "permission to use, copy, modify, and/or distribute" in low and "provided that the above copyright notice" not in low
    if license_id == "Unicode-3.0":
        return "unicode license" in low
    if license_id == "MPL-2.0":
        return "mozilla public license version 2.0" in low and "exhibit a" in low
    if license_id == "GPL-3.0":
        return "gnu general public license" in low and "version 3" in low
    if license_id == "LGPL-2.1":
        return "gnu lesser general public license" in low
    return True


def collect_texts(directories: list[Path]) -> dict[str, str]:
    """One full text per licence id, using the dependency sources first."""
    candidates: dict[str, list[tuple[str, bool]]] = {}

    def remember(license_id: str, text: str, dedicated: bool) -> None:
        cleaned = text.strip() + "\n"
        if cleaned.strip():
            candidates.setdefault(license_id, []).append((cleaned, dedicated))

    for directory in directories:
        for path in licence_files(directory):
            try:
                text = path.read_text(encoding="utf-8", errors="replace")
            except OSError:
                continue
            if not text.strip():
                continue
            name_id = id_from_filename(path)
            found = {name_id, classify(text)}
            if "llvm exception" in text.lower() or "llvm-exception" in text.lower():
                found.add("LLVM-exception")
            for license_id in found:
                if not license_id:
                    continue
                if license_id == "LLVM-exception":
                    index = text.lower().find("llvm exception")
                    if index < 0:
                        index = text.lower().find("llvm-exception")
                    remember(license_id, text[index:], name_id == license_id)
                elif license_id == "BSD-3-Clause" and "neither the name" not in text.lower():
                    continue
                elif license_id == "BSD-2-Clause" and "neither the name" in text.lower():
                    continue
                else:
                    remember(license_id, text, name_id == license_id)

    # The project's own LICENSE is the GPL-3.0 text for ocs_plugin_api.
    repo_license = (ROOT / "LICENSE").read_text(encoding="utf-8", errors="replace")
    remember("GPL-3.0", repo_license, True)

    # Text that no dependency ships but a licence expression mentions: search
    # the whole cache once for a representative complete file.
    wanted = {
        "LGPL-2.1": "gnu lesser general public license",
        "Unlicense": "unencumbered software released into the public domain",
    }
    for license_id, marker in wanted.items():
        if license_id in candidates:
            continue
        for root in (REGISTRY_SRC, GIT_CHECKOUTS):
            if not root.is_dir():
                continue
            for pattern in ("LICENSE*", "LICENCE*", "UNLICENSE*", "COPYING*"):
                for path in root.rglob(pattern):
                    try:
                        text = path.read_text(encoding="utf-8", errors="replace")
                    except OSError:
                        continue
                    if marker in text.lower():
                        remember(license_id, text, id_from_filename(path) == license_id)
                        break
                if license_id in candidates:
                    break
            if license_id in candidates:
                break

    texts: dict[str, str] = {}
    for license_id, found in candidates.items():
        dedicated_pure = [
            text for text, dedicated in found if dedicated and pure_text(license_id, text)
        ]
        pure = [text for text, _ in found if pure_text(license_id, text)]
        texts[license_id] = max(dedicated_pure or pure or [text for text, _ in found], key=len)
    return texts

def copyright_lines(files: list[Path]) -> list[str]:
    lines: list[str] = []
    for path in files:
        try:
            text = path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        for line in text.splitlines():
            stripped = line.strip()
            if not stripped or not COPYRIGHT_RE.search(stripped):
                continue
            if PLACEHOLDER_RE.search(stripped):
                continue
            if stripped not in lines:
                lines.append(stripped)
    return lines


def source_of(package: dict, repository: str | None) -> str:
    """Where the exact source of a locked package can be obtained."""
    name, version = package["name"], package["version"]
    source = package.get("source") or ""
    if source.startswith("registry+"):
        return f"https://crates.io/crates/{name}/{version}"
    if source.startswith("git+"):
        url, _, rev = source[4:].partition("#")
        url = url.split("?", 1)[0]
        return f"{url} (commit {rev})" if rev else url
    if name == "ocs_plugin_api":
        return OCS_PLUGIN_API_SOURCE
    return repository or "not recorded"


def main() -> int:
    if not LOCK.is_file():
        print(f"error: {LOCK} not found", file=sys.stderr)
        return 1

    lock = tomllib.loads(LOCK.read_text(encoding="utf-8"))
    packages = [p for p in lock.get("package", []) if p.get("source") is not None]
    # Path dependencies outside the workspace (ocs_plugin_api) are third-party
    # for this notice even though Cargo.lock gives them no `source`.
    for package in lock.get("package", []):
        if package.get("source") is None and not package["name"].startswith("spri-"):
            if package["name"] == "ocs_plugin_api":
                packages.append(package)

    packages.sort(key=lambda p: (p["name"].lower(), p["version"]))
    locations = cargo_metadata()

    directories: list[Path] = []
    rows: list[tuple[dict, str, Path | None, list[str], str | None]] = []
    for package in packages:
        name = package["name"]
        version = package["version"]
        located = locations.get((name, version))
        directory = (located[0] if located else None) or fallback_dir(name, version)
        expression = (located[1] if located else None) or package.get("license")
        authors = located[2] if located else []
        repository = located[3] if located else None
        if not expression and directory is not None:
            manifest = directory / "Cargo.toml"
            if manifest.is_file():
                try:
                    expression = (
                        tomllib.loads(manifest.read_text(encoding="utf-8"))
                        .get("package", {})
                        .get("license")
                    )
                except (OSError, tomllib.TOMLDecodeError):
                    expression = None
        if directory is not None:
            directories.append(directory)
        rows.append((package, normalise_license(expression), directory, authors, repository))

    texts = collect_texts(directories)

    out: list[str] = []
    out.append("# Third-party notices")
    out.append("")
    out.append(
        "This file lists the third-party crates in `Cargo.lock` with the licence "
        "each one declares, the copyright line(s) from its licence or copyright "
        "file, and one full text of every licence used. It is generated by "
        "`scripts/third-party-notices.py`; do not edit it by hand."
    )
    out.append("")
    out.append("Open Sprink itself is licensed under **GPL-3.0-only**; see `LICENSE`.")
    out.append("")
    out.append("## Dependencies")
    out.append("")

    used: list[str] = []
    for package, expression, directory, authors, repository in rows:
        name = package["name"]
        version = package["version"]
        out.append(f"- **{name} {version}** — `{expression}`")
        for license_id in license_ids(expression):
            if license_id not in used:
                used.append(license_id)
        lines = copyright_lines(licence_files(directory)) if directory is not None else []
        if lines:
            for line in lines:
                out.append(f"  - {line}")
        elif name == "ocs_plugin_api":
            out.append(f"  - Copyright: {OCS_PLUGIN_API_AUTHORS}")
        elif authors:
            out.append(f"  - Copyright: {', '.join(authors)}")
        else:
            out.append(f"  - Copyright: the {name} authors")
        out.append(f"  - Source: {source_of(package, repository)}")

    out.append("")
    out.append("## Source code")
    out.append("")
    out.append(
        "Open Sprink uses every dependency unmodified. The complete source of each "
        "one, at the exact version or commit built into the plugin, is available "
        "from the address listed under *Source* above (crates.io for registry "
        "crates, the named repository and commit for git dependencies). This "
        "covers the source-availability terms of the MPL-2.0 and LGPL-2.1 crates; "
        "on request the maintainers will also provide those sources directly."
    )
    out.append("")
    out.append("## Licence texts")
    out.append("")
    for license_id in sorted(used):
        text = texts.get(TEXT_ALIASES.get(license_id, license_id))
        out.append(f"### {license_id}")
        out.append("")
        if text is None:
            out.append(
                "The full text of this licence was not found in the Cargo cache. "
                "See the licence file of the crate that uses it."
            )
        else:
            out.append("```text")
            out.append(text.rstrip())
            out.append("```")
        out.append("")

    OUTPUT.write_text("\n".join(out).rstrip() + "\n", encoding="utf-8")
    print(f"wrote {OUTPUT} ({len(rows)} packages, {len(used)} licence texts)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
