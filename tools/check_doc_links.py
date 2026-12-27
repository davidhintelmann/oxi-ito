# SPDX-License-Identifier: BSD-3-Clause
"""Check the links in the Markdown files.

Usage: python tools/check_doc_links.py [--fix] [--online]

Links to files must exist. A link such as [`japan`](../src/holidays.rs#L10) must
point to the line that defines `japan`; --fix corrects the number. With --online,
every web address is tried as well.
"""

import pathlib
import re
import sys
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor

ROOT = pathlib.Path(__file__).resolve().parent.parent
LINK = re.compile(r"\[([^\]]+)\]\(([^)\s]+)\)")
REFUSALS = {401, 403, 429}  # the site answers, but not to programs


def defined_at(path, name):
    """Line on which a Rust or Python name is defined."""
    pattern = re.compile(rf"\b(fn|const|static|struct|enum|def|class) {re.escape(name)}\b")
    for number, line in enumerate(path.read_text().splitlines(), 1):
        if pattern.search(line):
            return number
    return None


def local(document, errors, fix):
    """Check links to files, and correct line numbers if asked to."""
    text = document.read_text()

    def check(match):
        label, target = match.groups()
        name, _, anchor = target.partition("#")
        if target.startswith(("http", "#")):
            return match[0]
        path = (document.parent / name).resolve()
        if not path.exists():
            errors.append(f"{document.relative_to(ROOT)}: {name} does not exist")
        elif re.fullmatch(r"L\d+", anchor):
            line = defined_at(path, label.strip("`"))
            if line is None:
                errors.append(f"{document.relative_to(ROOT)}: {name} does not define {label}")
            elif anchor != f"L{line}":
                if fix:
                    return f"[{label}]({name}#L{line})"
                errors.append(f"{document.relative_to(ROOT)}: {label} is at line {line} of {name}")
        return match[0]

    new = LINK.sub(check, text)
    if new != text:
        document.write_text(new)


def visit(url):
    """Return None if a page opens, or else what went wrong."""
    request = urllib.request.Request(url, headers={"User-Agent": "Mozilla/5.0 (link check)"})
    try:
        with urllib.request.urlopen(request, timeout=30) as reply:
            reply.read(1)
        return None
    except urllib.error.HTTPError as e:
        return "open by hand" if e.code in REFUSALS else f"error {e.code}"
    except OSError as e:
        return f"error {e}"


def main():
    """Return 1 and list the problems if any link is broken."""
    errors, urls = [], set()
    documents = [*ROOT.glob("*.md"), *ROOT.glob("docs/**/*.md"), *ROOT.glob("crates/*/README.md")]
    for document in documents:
        local(document, errors, "--fix" in sys.argv)
        urls |= {t for _, t in LINK.findall(document.read_text()) if t.startswith("http")}
    if "--online" in sys.argv:
        with ThreadPoolExecutor(12) as pool:
            for url, problem in zip(urls, pool.map(visit, urls)):
                if problem == "open by hand":
                    print(f"open by hand: {url}")
                elif problem:
                    errors.append(f"{url}: {problem}")
        print(f"{len(urls)} web links tried")
    print("\n".join(errors) or "links ok")
    return bool(errors)


if __name__ == "__main__":
    sys.exit(main())
