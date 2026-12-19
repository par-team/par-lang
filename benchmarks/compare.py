#!/usr/bin/env python3
"""Time the runtime benchmarks on the working tree against a base revision.

Usage: python3 benchmarks/compare.py [--base main] [--runs 11] [Target ...]

Builds a release `par` for the base revision (in a temporary worktree, cached
by commit under target/bench-base) and for the working tree, compiles the
benchmark package with each, then runs every target with `par run-vm`,
alternating between the two binaries. Prints median times, the speedup, and the
run-to-run spread.
"""

import argparse
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BENCH_DIR = os.path.join(REPO, "benchmarks")
DEFAULT_TARGETS = [
    "Arith",
    "Binary",
    "Pure.TreeMain",
    "Pure.ListMain",
    "Quicksort",
    "Sieve",
]
NOISY_SPREAD = 3.0  # percent


def run(cmd, **kwargs):
    return subprocess.run(cmd, check=True, **kwargs)


def build_base(rev):
    sha = run(
        ["git", "rev-parse", "--short", rev], cwd=REPO, capture_output=True, text=True
    ).stdout.strip()
    target_dir = os.path.join(REPO, "target", "bench-base")
    binary = os.path.join(target_dir, "par-" + sha)
    if os.path.exists(binary):
        print(f"base {rev} ({sha}): cached", file=sys.stderr)
        return binary, sha
    print(f"base {rev} ({sha}): building", file=sys.stderr)
    worktree = tempfile.mkdtemp(prefix="par-bench-base-")
    os.rmdir(worktree)
    run(["git", "worktree", "add", "--detach", "-q", worktree, sha], cwd=REPO)
    try:
        env = dict(os.environ, CARGO_TARGET_DIR=target_dir)
        run(["cargo", "build", "--release", "--bin", "par", "-q"], cwd=worktree, env=env)
        shutil.copy2(os.path.join(target_dir, "release", "par"), binary)
    finally:
        run(["git", "worktree", "remove", "--force", worktree], cwd=REPO)
    return binary, sha


def build_head():
    print("working tree: building", file=sys.stderr)
    run(["cargo", "build", "--release", "--bin", "par", "-q"], cwd=REPO)
    binary = os.path.join(tempfile.mkdtemp(prefix="par-bench-head-"), "par")
    shutil.copy2(os.path.join(REPO, "target", "release", "par"), binary)
    return binary


def compile_package(binary, workdir, name):
    package = os.path.join(workdir, name)
    shutil.copytree(BENCH_DIR, package, ignore=shutil.ignore_patterns("*.pvm", "*.py"))
    run([binary, "compile", "--package", package], capture_output=True)
    return os.path.join(package, "compiled.pvm")


def time_once(binary, pvm, target):
    start = time.perf_counter()
    proc = subprocess.run(
        [binary, "run-vm", "--file", pvm, target], capture_output=True, text=True
    )
    elapsed = time.perf_counter() - start
    if proc.returncode != 0:
        sys.exit(f"{target} failed with {binary}:\n{proc.stdout}{proc.stderr}")
    lines = (proc.stdout + proc.stderr).strip().splitlines()
    return elapsed, lines[-1] if lines else ""


def spread(samples):
    return (max(samples) - min(samples)) / statistics.median(samples) * 50


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--base", default="main", help="base revision (default: main)")
    parser.add_argument("--runs", type=int, default=11, help="runs per target (default: 11)")
    parser.add_argument("targets", nargs="*", default=DEFAULT_TARGETS)
    args = parser.parse_args()

    base_bin, base_sha = build_base(args.base)
    head_bin = build_head()

    with tempfile.TemporaryDirectory(prefix="par-bench-") as workdir:
        binaries = [
            ("base", base_bin, compile_package(base_bin, workdir, "base")),
            ("head", head_bin, compile_package(head_bin, workdir, "head")),
        ]
        results = []
        for target in args.targets:
            samples = {name: [] for name, _, _ in binaries}
            outputs = {}
            for _ in range(args.runs):
                for name, binary, pvm in binaries:
                    elapsed, output = time_once(binary, pvm, target)
                    samples[name].append(elapsed)
                    outputs[name] = output
            if outputs["base"] != outputs["head"]:
                sys.exit(
                    f"{target}: outputs differ\n  base: {outputs['base']}\n  head: {outputs['head']}"
                )
            results.append((target, samples["base"], samples["head"]))
            print(f"  {target} done", file=sys.stderr)
    shutil.rmtree(os.path.dirname(head_bin), ignore_errors=True)

    print(f"\nbase: {args.base} ({base_sha}), head: working tree, {args.runs} runs, median\n")
    print(f"{'benchmark':<16}{'base':>10}{'head':>10}{'speedup':>10}{'spread':>14}")
    noisy = False
    for target, base, head in results:
        b, h = statistics.median(base), statistics.median(head)
        sb, sh = spread(base), spread(head)
        noisy |= max(sb, sh) > NOISY_SPREAD
        print(
            f"{target:<16}{b * 1000:>8.0f}ms{h * 1000:>8.0f}ms{b / h:>9.2f}x"
            f"{f'±{sb:.0f}%/±{sh:.0f}%':>14}"
        )
    if noisy:
        print(f"\nwarning: spread above ±{NOISY_SPREAD:.0f}%; rerun on an idle machine")


if __name__ == "__main__":
    main()
