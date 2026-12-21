#!/usr/bin/env python3
"""Refuse text that should not be in a public repository. Standard library only.

  python3 -I scripts/private-scan.py                    every tracked file
  python3 -I scripts/private-scan.py --range A..B       only lines added in A..B
  python3 -I scripts/private-scan.py --terms-file FILE  also the terms in FILE

Always refused: a path in someone's home directory, an e-mail address, a
12-digit account number, an access-key id and a private-network host name.
A line that needs one of these on
purpose carries the marker `private-scan: allow` in a comment.

--terms-file names a file OUTSIDE the repository with one term per line
(names, addresses, machine names: whatever must never be published). Matching
ignores case and accents. The terms are never printed: a finding names the
file, the line number and the term's line number in the terms file. The
pre-push hook (docs/releasing.md) passes this file; CI runs without it.
"""

import argparse
import re
import subprocess
import sys
import unicodedata

ALLOW = "private-scan: allow"
RULES = [
    ("a home-directory path", re.compile(r"(?:/Users|/home)/(?!runner\b|you\b|me\b|user\b|name\b|USER\b|\$|<|\{|\.\.\.)[A-Za-z][\w.-]*")),
    ("an e-mail address", re.compile(r"[A-Za-z0-9._%+-]+@(?!example\.(?:com|org|net)\b|users\.noreply\.github\.com\b)[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}\b")),
    ("a 12-digit account number", re.compile(r"(?<![\w.])\d{12}(?![\w.])")),
    ("an access-key id", re.compile(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b")),
    ("a private-network host name", re.compile(r"\b[\w-]+\.(?:ts\.net|internal|local|lan)\b")),
]
SKIP = {"Cargo.lock", "THIRD-PARTY-LICENSES"}


def fold(text):
    text = unicodedata.normalize("NFKD", text)
    return "".join(c for c in text if not unicodedata.combining(c)).casefold()


def git(*args):
    return subprocess.run(["git", *args], check=True, capture_output=True).stdout


def lines_to_scan(rev_range):
    """(path, line number, text) for every line in scope."""
    if rev_range:
        diff = git("diff", "--unified=0", "--no-color", "--diff-filter=AMR", rev_range).decode("utf-8", "replace")
        path, number = None, 0
        for line in diff.splitlines():
            if line.startswith("+++ "):
                path = line[6:] if line.startswith("+++ b/") else None
            elif line.startswith("@@"):
                number = int(re.search(r"\+(\d+)", line).group(1)) - 1
            elif line.startswith("+") and path:
                number += 1
                yield path, number, line[1:]
        return
    for path in git("ls-files", "-z").decode().split("\0"):
        if not path:
            continue
        try:
            data = open(path, "rb").read()
        except OSError:
            continue
        if b"\0" in data[:8192]:
            continue
        for number, text in enumerate(data.decode("utf-8", "replace").splitlines(), 1):
            yield path, number, text


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--range", dest="rev_range")
    p.add_argument("--terms-file")
    args = p.parse_args()
    terms = []
    if args.terms_file:
        with open(args.terms_file, encoding="utf-8") as f:
            for number, line in enumerate(f, 1):
                term = fold(line.strip())
                if len(term) >= 3 and not line.lstrip().startswith("#"):
                    terms.append((number, term))
    findings = 0
    for path, number, text in lines_to_scan(args.rev_range):
        if path.rsplit("/", 1)[-1] in SKIP:
            continue
        folded = fold(text) if terms else ""
        for line_no, term in terms:
            if term in folded:
                findings += 1
                print(f"{path}:{number}: term {line_no} of the terms file")
        if ALLOW in text:
            continue
        for what, rule in RULES:
            if rule.search(text):
                findings += 1
                print(f"{path}:{number}: {what}")
    if findings:
        print(f"private-scan: {findings} finding(s)", file=sys.stderr)
        return 1
    print("private-scan: nothing found")
    return 0


if __name__ == "__main__":
    sys.exit(main())
