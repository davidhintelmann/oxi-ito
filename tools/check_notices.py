# SPDX-License-Identifier: BSD-3-Clause
"""Check source headers and that every package carries the license files."""

import itertools
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
NOTICES = ("LICENSE", "THIRD_PARTY_NOTICES.md")
SPDX = "SPDX-License-Identifier: BSD-3-Clause"
ORIGINS = ("Ported from QuantLib v", "Independent implementation", "Original to oxi-ito")


def main() -> int:
    """Return 1 and list the problems if any notice is missing."""
    errors = []
    listed = subprocess.run(
        ["git", "ls-files", "-co", "--exclude-standard"],
        cwd=ROOT, check=True, capture_output=True, text=True,
    ).stdout.split()
    for name in listed:
        path = ROOT / name
        if path.suffix not in {".rs", ".py"} or not path.exists():
            continue
        lines = itertools.takewhile(
            lambda line: line.startswith(("//", "#")), path.read_text().splitlines()
        )
        head = "\n".join(lines)
        if SPDX not in head:
            errors.append(f"{name}: missing SPDX line")
        if path.suffix == ".rs" and not any(o in head for o in ORIGINS):
            errors.append(f"{name}: header does not state the file's origin")
        if "Ported from QuantLib v" in head and "Copyright (C)" not in head:
            errors.append(f"{name}: ported file lacks the original copyright")
    for crate in sorted((ROOT / "crates").iterdir()):
        for notice in NOTICES:
            copy = crate / notice
            if not copy.exists() or copy.read_bytes() != (ROOT / notice).read_bytes():
                errors.append(f"{copy.relative_to(ROOT)}: missing or differs from the root copy")
    print("\n".join(errors) or "notices ok")
    return bool(errors)


if __name__ == "__main__":
    sys.exit(main())
