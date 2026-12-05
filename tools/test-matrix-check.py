#!/usr/bin/env python3
"""Fail when a test file has no matching test matrix (P0-20.4, E18S1).

Usage (from the repository root):
    python3 tools/test-matrix-check.py             # check the current tree
    python3 tools/test-matrix-check.py --self-test # synthetic-tree self-check

Test files (mechanical scope per the 2026-12-03 P0-20.4 re-scope — `src/`
unit tests are out of scope):
  - Rust integration tests: every `crates/*/tests/**/*.rs`. A
    `tests/common/` helper dir (the `mod common;` pattern) is skipped —
    shared helpers have no test cases of their own, so no matrix.
  - C tests: every `test_*.c` anywhere in the repo (e.g. `test/cmocka/`).
    The pinned OBS reference checkout is pruned: `tools/link-obs-source.sh`
    symlinks are never followed, and the `target/` and `obs-studio/`
    directories (CI second checkout) are skipped.

A test file is covered when EITHER:
  (a) a matrix named after it exists in `docs/tests/`: `<basename>.md`
      (basename without extension) or, for a shared basename,
      `<crate>-<basename>.md` (crate = the `crates/<crate>` dir name); OR
  (b) any matrix in `docs/tests/` (incl. `I-<n>-*.md` issue matrices)
      names it in a `Test file(s)` / `Test file / issue:` bullet:
      backtick-quoted paths relative to the repo root, also matched as a
      path-component suffix (e.g. `tests/os_time.rs`), internal
      whitespace collapsed (line-wrapped bullets), brace expansions and
      non-path prose ignored.

Uncovered files are printed and the script exits 1; covered -> exit 0.
--self-test builds a fixed synthetic tree in a temp dir (one file covered
by (a), one by (b), one matrix-less) and asserts the checker reports
exactly the matrix-less one — the "negative test proves it" Done-when.
Stdlib only; no network.
"""
import argparse
import os
import re
import sys
import tempfile

# Directories that are not this repo's test files (see the docstring).
PRUNE_DIRS = {".git", "target", "obs-studio"}

# The bullet that names a matrix's test file(s).
LABEL = re.compile(r"^\s*(?:[-*+]\s+)?Test files?\s*(?:/\s*issue)?:")
# Path-like tokens inside the label text (backticks already stripped).
PATH_TOKEN = re.compile(r"[\w./-]+")


def _rel(root, path):
    return os.path.relpath(path, root).replace(os.sep, "/")


def rust_test_files(root):
    out = []
    crates = os.path.join(root, "crates")
    if not os.path.isdir(crates):
        return out
    for crate in sorted(os.listdir(crates)):
        tests = os.path.join(crates, crate, "tests")
        if not os.path.isdir(tests):
            continue
        for dirpath, dirnames, filenames in os.walk(tests):
            dirnames.sort()
            rel = os.path.relpath(dirpath, tests)
            if rel == "common" or rel.startswith("common" + os.sep):
                dirnames[:] = []  # helper dir, not a test file source
                continue
            for name in sorted(filenames):
                if name.endswith(".rs"):
                    out.append(_rel(root, os.path.join(dirpath, name)))
    return sorted(out)


def c_test_files(root):
    out = []
    for dirpath, dirnames, filenames in os.walk(root, followlinks=False):
        dirnames[:] = sorted(d for d in dirnames if d not in PRUNE_DIRS)
        for name in sorted(filenames):
            if name.startswith("test_") and name.endswith(".c"):
                out.append(_rel(root, os.path.join(dirpath, name)))
    return sorted(out)


def test_files(root):
    return sorted(set(rust_test_files(root) + c_test_files(root)))


def _matrix_label_text(lines):
    """Concatenated text of every Test file(s) bullet (with its indented
    continuation lines), one block per bullet."""
    blocks, i = [], 0
    while i < len(lines):
        if not LABEL.match(lines[i]):
            i += 1
            continue
        text = lines[i]
        j = i + 1
        while j < len(lines) and lines[j].strip() and lines[j][:1] in (" ", "\t"):
            text += " " + lines[j]
            j += 1
        blocks.append(text)
        i = j
    return blocks


def _path_candidates(docs_tests):
    """Normalized path candidates named in every matrix's Test file(s) line."""
    cands = []
    if not os.path.isdir(docs_tests):
        return cands
    for name in sorted(os.listdir(docs_tests)):
        if not name.endswith(".md"):
            continue
        with open(os.path.join(docs_tests, name), encoding="utf-8") as fh:
            lines = fh.read().splitlines()
        for block in _matrix_label_text(lines):
            for token in PATH_TOKEN.findall(block.replace("`", "")):
                norm = token.replace(" ", "")
                if "/" in norm and "{" not in norm and norm.endswith((".rs", ".c")):
                    cands.append(norm)
    return cands


def _covered(path, crate, cands, docs_tests):
    base = os.path.splitext(os.path.basename(path))[0]
    for stem in (base, f"{crate}-{base}") if crate else (base,):
        if os.path.isfile(os.path.join(docs_tests, stem + ".md")):
            return True
    target = path.replace(" ", "")
    return any(target == c or target.endswith("/" + c) for c in cands)


def uncovered(root):
    docs_tests = os.path.join(root, "docs", "tests")
    cands = _path_candidates(docs_tests)
    out = []
    for path in test_files(root):
        crate = path.split("/")[1] if path.startswith("crates/") else None
        if not _covered(path, crate, cands, docs_tests):
            out.append(path)
    return out


def self_test():
    checks = 0
    failures = []

    def check(cond, msg):
        nonlocal checks
        checks += 1
        if not cond:
            failures.append(msg)

    with tempfile.TemporaryDirectory() as tmp:
        def w(rel, text=""):
            p = os.path.join(tmp, rel)
            os.makedirs(os.path.dirname(p), exist_ok=True)
            with open(p, "w", encoding="utf-8") as fh:
                fh.write(text)

        # Fixed tree: covered by matrix name (a), covered by Test files:
        # reference (b), and one matrix-less file.
        w("crates/alpha/tests/covered.rs")
        w("crates/alpha/tests/referenced.rs")
        w("crates/alpha/tests/uncovered.rs")
        w("docs/tests/covered.md", "# Test matrix: covered\n")
        w("docs/tests/i-7-example.md",
          "# Test matrix: I-7\n\n- Test files: `crates/alpha/tests/referenced.rs`\n")

        un = uncovered(tmp)
        check(un == ["crates/alpha/tests/uncovered.rs"],
              f"matrix-less file must be the only uncovered one, got {un}")

        # The same tree with the missing matrix added must be clean.
        w("docs/tests/uncovered.md", "# Test matrix: uncovered\n")
        check(uncovered(tmp) == [], "fully covered tree must report nothing")

    if failures:
        for f in failures:
            print(f"self-test FAIL: {f}")
        return 1
    print(f"self-test: OK ({checks} checks)")
    return 0


def main(argv):
    ap = argparse.ArgumentParser(
        description="fail when a test file has no matching test matrix (P0-20.4)")
    ap.add_argument("--self-test", action="store_true",
                    help="run the synthetic-tree self-check and exit")
    args = ap.parse_args(argv)
    if args.self_test:
        return self_test()

    root = os.getcwd()
    files = test_files(root)
    un = uncovered(root)
    n_rust = sum(p.startswith("crates/") for p in files)
    if un:
        print(f"test-matrix-check: {len(files)} test files "
              f"({n_rust} Rust integration, {len(files) - n_rust} C), "
              f"{len(un)} without a matching matrix in docs/tests/:")
        for p in un:
            print("  " + p)
        return 1
    print(f"test-matrix-check: {len(files)} test files "
          f"({n_rust} Rust integration, {len(files) - n_rust} C), all covered")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
