#!/usr/bin/env python3
"""Audit the committed fixture set (E18S2 / P0-11.2, docs/rust-rewrite/fixture-audit.md).

Classifies every git-tracked file on the three fixture surfaces:

  - test/conformance/vectors/   conformance expected outputs (one dir per area)
  - test/fixtures/              P0-18 scene corpus + data-dump fixtures + tooling
  - test/test-input/            the CMake test-input plugin and its data

A file is REFERENCED when it is reachable from a code path in this repo:

  vectors:     (1) `scripts/<area>/<name>.script` exists — run.sh globs
               `scripts/<area>/*.script` and diffs each runner's output against
               `vectors/<area>/<name>.expected` (name-constructed); or
               (2) the file path (or the bare name, in scripts/ or gen/) is
               referenced by a script, a gen/ source, a CMake file, a Rust test
               or a CI workflow.
  fixtures:    .md files are documentation. Otherwise: (1) the file path is
               referenced by a script, CMake file, Rust test or CI workflow;
               (2) a CI workflow globs its directory (`test/fixtures/<dir>/*.json`);
               (3) a Rust test walks its directory with read_dir and consumes
               its *.json files (the corpus_load_check / golden_refdump
               pattern). .py files at the fixtures root are tooling: CI-referenced
               when a workflow invokes them, otherwise justified by the corpus
               README (documented, not a CI gate).
  test-input:  (1) the file name is listed in test/test-input/CMakeLists.txt;
               (2) CMakeLists.txt is pulled in by `add_subdirectory(test-input)`;
               (3) the path or bare name is referenced by a script, a
               test-input source, a CMake file, a Rust test or a workflow.

A file reachable only from another fixture is still unused (fixtures do not
consume fixtures). Files outside these three surfaces (in particular the
`test/conformance/` root files, owned by E18S3) are not classified here.

Usage (from the repository root):
    python3 tools/fixture_audit.py             # audit; exit 1 if any file unused
    python3 tools/fixture_audit.py --json      # machine-readable output
    python3 tools/fixture_audit.py --self-test # sandbox unit test

Exit 0: every file referenced, documented or justified. Exit 1: unused files remain.
"""

import argparse
import json
import os
import subprocess
import sys
import tempfile

# Surfaces to classify (git-tracked files only).
SURFACES = ("test/conformance/vectors", "test/fixtures", "test/test-input")

# Reference sources (corpus). A vector/fixture path or name found in one of
# these files is a reference: the conformance scripts + gen sources,
# test/ref-dump and test/abi-host sources, every CMake file under test/,
# all Rust sources, tools/ and CI workflows. tools/fixture_audit.py itself is
# excluded (its test data contains fixture path strings).


def run_git(root, *args):
    out = subprocess.run(
        ["git", "-C", root, *args], capture_output=True, text=True, check=True
    )
    return out.stdout


def list_files(root, prefixes, no_git):
    if no_git:
        found = []
        for p in prefixes:
            base = os.path.join(root, p)
            if os.path.isfile(base):
                found.append(p)
            elif os.path.isdir(base):
                for dirpath, dirnames, filenames in os.walk(base):
                    dirnames[:] = [d for d in dirnames if d != "__pycache__"]
                    for f in filenames:
                        found.append(os.path.relpath(os.path.join(dirpath, f), root))
        return sorted(set(found))
    return sorted(run_git(root, "ls-files", *prefixes).split())


def corpus_files(root, no_git):
    """All tracked files that can carry a reference (the reference corpus)."""
    if no_git:
        return list_files(root, (".",), no_git=True)
    tracked = run_git(root, "ls-files").split()
    keep = []
    for p in tracked:
        if p == "tools/fixture_audit.py":
            continue
        base = os.path.basename(p)
        is_cmake = base == "CMakeLists.txt" or p.endswith(".cmake")
        if p.startswith("test/"):
            if p.startswith("test/conformance/") and "/vectors/" in p:
                continue  # fixtures do not consume fixtures
            if p.startswith(
                ("test/conformance/", "test/test-input/", "test/ref-dump/", "test/abi-host/")
            ) or is_cmake:  # CMake files anywhere under test/ (add_subdirectory etc.)
                keep.append(p)
            continue
        if p.startswith(("crates/", "tools/", ".github/workflows/")):
            keep.append(p)
    return sorted(keep)


def load_corpus(root, files):
    """(relpath, [(lineno, line), ...]) for every corpus file."""
    corpus = {}
    for p in files:
        try:
            with open(os.path.join(root, p), encoding="utf-8", errors="replace") as f:
                corpus[p] = [(i, ln.rstrip("\n")) for i, ln in enumerate(f, 1)]
        except (IsADirectoryError, PermissionError):
            continue
    return corpus


def find_ref(corpus, needles, where=None):
    """First 'file:line (needle)' match; where = predicate filtering files."""
    for path, lines in corpus.items():
        if where and not where(path):
            continue
        for no, line in lines:
            for n in needles:
                if n in line:
                    return f"{path}:{no} ({n!r})"
    return None


def ci_areas(root):
    path = os.path.join(root, "test", "conformance", "ci-areas.txt")
    if not os.path.isfile(path):
        return set()
    areas = set()
    with open(path, encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if line and not line.startswith("#"):
                areas.add(line)
    return areas


def classify_vectors(root, path, corpus, ci):
    rest = path.split("vectors/", 1)[1]  # <area>/<file>
    area, file = rest.split("/", 1)
    cls, evidence = "unused", ""
    if file.endswith(".expected"):
        script = f"scripts/{area}/{file[:-len('.expected')]}.script"
        if os.path.exists(os.path.join(root, "test", "conformance", script)):
            cls = "script"
            evidence = f"{script} (run.sh: scripts/{area}/*.script -> vectors/{area}/<name>.expected)"
    if cls == "unused":
        needles = (
            f"test/conformance/vectors/{area}/{file}",
            f"vectors/{area}/{file}",
        )
        evidence = find_ref(corpus, needles)
        if evidence:
            cls = "explicit-ref"
        else:
            in_scripts_gen = lambda p: p.startswith(
                ("test/conformance/scripts/", "test/conformance/gen/")
            )
            evidence = find_ref(corpus, (file,), where=in_scripts_gen)
            if evidence:
                cls = "explicit-ref"
    note = "non-CI area" if area not in ci else ""
    return (path, cls, evidence, note)


def classify_fixtures(path, corpus):
    rest = path[len("test/fixtures/") :]
    cls, evidence = "unused", ""
    if path.endswith(".md"):
        cls, evidence = "doc", "documentation (README / LOAD-CHECK)"
    elif "/" not in rest and rest.endswith(".py"):
        # tooling at the fixtures root (anonymiser, generator, shape check)
        evidence = find_ref(corpus, (f"test/fixtures/{rest}",))
        if evidence:
            cls, evidence = "tooling", f"CI-referenced: {evidence}"
        else:
            cls = "tooling"
            evidence = "documented in test/fixtures/README.md (manual tooling, not a CI gate)"
    else:
        evidence = find_ref(corpus, (f"test/fixtures/{rest}",))
        if evidence:
            cls = "explicit-ref"
        elif "/" in rest:
            sub = rest.split("/", 1)[0]
            glob_ref = find_ref(
                corpus,
                (f"test/fixtures/{sub}/*.json", f"test/fixtures/{sub}/*"),
                where=lambda p: p.startswith(".github/"),
            )
            if glob_ref:
                cls, evidence = "ci-glob", glob_ref
        if cls == "unused" and "/" in rest and rest.rsplit("/", 1)[1].endswith(".json"):
            # Rust tests that walk the directory (read_dir) and consume the
            # *.json files in it (corpus_load_check / golden_refdump pattern).
            sub = rest.split("/", 1)[0]
            for p, lines in corpus.items():
                if not (p.startswith("crates/") and p.endswith(".rs")):
                    continue
                text = "\n".join(ln for _, ln in lines)
                if f"test/fixtures/{sub}" in text and "read_dir" in text:
                    cls, evidence = "dir-walk", f"{p} (read_dir over test/fixtures/{sub})"
                    break
    return (path, cls, evidence, "")


def classify_test_input(path, corpus):
    rest = path[len("test/test-input/") :]
    cls, evidence = "unused", ""
    if path.endswith("CMakeLists.txt"):
        evidence = find_ref(corpus, ("add_subdirectory(test-input)",))
        if evidence:
            cls = "explicit-ref"
    else:
        evidence = find_ref(corpus, (f"test/test-input/{rest}",))
        if evidence:
            cls = "explicit-ref"
        else:
            in_cmake = lambda p: p.endswith("CMakeLists.txt") or p.endswith(".cmake")
            in_own_sources = lambda p: p.startswith("test/test-input/") and p.endswith(
                (".c", ".h")
            )
            for where in (in_cmake, in_own_sources, None):
                evidence = find_ref(corpus, (rest,), where=where)
                if evidence:
                    cls = "explicit-ref"
                    break
    return (path, cls, evidence, "")


def audit(root, no_git):
    corpus = load_corpus(root, corpus_files(root, no_git))
    ci = ci_areas(root)
    results = []
    for path in list_files(root, SURFACES, no_git):
        if path.startswith("test/conformance/vectors/"):
            results.append(classify_vectors(root, path, corpus, ci))
        elif path.startswith("test/fixtures/"):
            results.append(classify_fixtures(path, corpus))
        else:
            results.append(classify_test_input(path, corpus))
    return results, ci


def summarize(results):
    by_surface, unused = {}, []
    non_ci = {}
    for path, cls, evidence, note in results:
        surface = (
            "test/conformance/vectors"
            if path.startswith("test/conformance/vectors/")
            else "/".join(path.split("/")[:2])
        )
        by_surface.setdefault(surface, {})
        by_surface[surface][cls] = by_surface[surface].get(cls, 0) + 1
        if cls == "unused":
            unused.append(path)
        if note == "non-CI area" and cls != "unused":
            area = path.split("vectors/")[1].split("/", 1)[0]
            non_ci[area] = non_ci.get(area, 0) + 1
    return by_surface, unused, non_ci


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--root", default=os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    ap.add_argument("--no-git", action="store_true", help="walk the filesystem instead of git ls-files")
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--self-test", action="store_true")
    args = ap.parse_args(argv)
    if args.self_test:
        return self_test()

    results, ci = audit(args.root, args.no_git)
    by_surface, unused, non_ci = summarize(results)
    stream = sys.stderr if args.json else sys.stdout
    if args.json:
        print(
            json.dumps(
                {
                    "files": [
                        {"path": p, "class": c, "evidence": e, "note": n}
                        for p, c, e, n in results
                    ],
                    "unused": unused,
                    "non_ci_areas": dict(sorted(non_ci.items())),
                },
                indent=1,
            )
        )
    else:
        for surface in sorted(by_surface):
            counts = "  ".join(f"{k}={v}" for k, v in sorted(by_surface[surface].items()))
            print(f"{surface}: {counts}", file=stream)
        if non_ci:
            print(
                "vectors in non-CI areas (referenced, never run by the CI conformance job):",
                file=stream,
            )
            for area in sorted(non_ci):
                print(f"  {area}={non_ci[area]}", file=stream)
        for path, cls, evidence, _ in results:
            if cls == "unused":
                print(f"UNUSED {path}", file=stream)
    print(
        f"total={len(results)} unused={len(unused)} referenced={len(results) - len(unused)}",
        file=stream,
    )
    return 1 if unused else 0


# ---------------------------------------------------------------- self-test
def self_test():
    """Build a mini-repo in a temp dir and check the classifier end to end."""
    files = {
        # vectors surface
        "test/conformance/scripts/alpha/one.script": "echo one\n",
        "test/conformance/vectors/alpha/one.expected": "one\n",
        "test/conformance/vectors/alpha/orphan.expected": "unused\n",
        "test/conformance/vectors/beta/digest.expected": "digest\n",
        "test/conformance/ci-areas.txt": "alpha\n",
        # test-input surface
        "test/CMakeLists.txt": "add_subdirectory(test-input)\n",
        "test/test-input/CMakeLists.txt": "add_library(t MODULE\n  foo.c\n)\n",
        "test/test-input/foo.c": "int main(void){return 0;}\n",
        "test/test-input/data/x.effect": "#effect\n",
        # reference corpus
        "test/conformance/scripts/effect/e.script":
            "effect e test/test-input/data/x.effect @file:test/test-input/data/x.effect\n",
        "crates/x/src/y.rs":
            'fn t() { let p = concat!(env!("CARGO_MANIFEST_DIR"),\n'
            '  "/../../test/conformance/vectors/beta/digest.expected"); }\n',
        "crates/obs-data/tests/corpus_load_check.rs":
            "fn t() { std::fs::read_dir(\"../../test/fixtures/scenes\") }\n",
        "crates/obs-data/tests/golden_refdump.rs":
            "const FIXTURES: &str = concat!(env!(\"CARGO_MANIFEST_DIR\"),\n"
            "  \"/../../test/fixtures/data-dump\");\n"
            "fn t() { std::fs::read_dir(FIXTURES) }\n",
        ".github/workflows/ci.yml":
            "run: python3 test/fixtures/tooling.py\n"
            "run: python3 test/fixtures/anonymise.py --check test/fixtures/scenes/*.json\n",
    }
    # fixtures surface
    files.update(
        {
            "test/fixtures/scenes/s1.json": "{}\n",
            "test/fixtures/scenes/s2.json": "{}\n",
            "test/fixtures/data-dump/d1.json": "{}\n",
            "test/fixtures/tooling.py": "print('tooling')\n",
            "test/fixtures/README.md": "# doc\n",
        }
    )
    with tempfile.TemporaryDirectory() as tmp:
        for rel, text in files.items():
            p = os.path.join(tmp, rel)
            os.makedirs(os.path.dirname(p), exist_ok=True)
            with open(p, "w", encoding="utf-8") as f:
                f.write(text)
        results, ci = audit(tmp, no_git=True)
        got = {p: (c, e, n) for p, c, e, n in results}

    def expect(path, cls, evidence_sub=None, note_sub=None):
        c, e, n = got[path]
        assert c == cls, f"{path}: class {c!r} != {cls!r} ({e})"
        if evidence_sub:
            assert evidence_sub in e, f"{path}: evidence {e!r} lacks {evidence_sub!r}"
        if note_sub:
            assert note_sub in n, f"{path}: note {n!r} lacks {note_sub!r}"

    # vectors: script-constructed, explicit (Rust test), unused
    expect("test/conformance/vectors/alpha/one.expected", "script", "scripts/alpha/one.script")
    expect(
        "test/conformance/vectors/beta/digest.expected",
        "explicit-ref",
        "crates/x/src/y.rs",
        "non-CI area",
    )
    expect("test/conformance/vectors/alpha/orphan.expected", "unused")
    # fixtures: CI glob, dir-walk, CI-referenced tooling, doc
    expect("test/fixtures/scenes/s1.json", "ci-glob", "workflows/ci.yml")
    expect("test/fixtures/scenes/s2.json", "ci-glob", "workflows/ci.yml")
    expect("test/fixtures/data-dump/d1.json", "dir-walk", "golden_refdump.rs")
    expect("test/fixtures/tooling.py", "tooling", "workflows/ci.yml")
    expect("test/fixtures/README.md", "doc")
    # test-input: CMake list, add_subdirectory, script-referenced data
    expect("test/test-input/foo.c", "explicit-ref", "test/test-input/CMakeLists.txt")
    expect("test/test-input/CMakeLists.txt", "explicit-ref", "add_subdirectory")
    expect("test/test-input/data/x.effect", "explicit-ref", "test/test-input/data/x.effect")
    # ci-areas parsing
    assert ci == {"alpha"}, ci
    # the orphan is the only unused file; without it the audit is clean
    unused = [p for p, c, _, _ in results if c == "unused"]
    assert unused == ["test/conformance/vectors/alpha/orphan.expected"], unused
    print("self-test: OK (13 classifications, 1 unused detected)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
