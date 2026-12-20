#!/usr/bin/env python3
"""Compares what the Rattle light CLI answered with what the reference crates answered.

usage: compare-light.py light-cases.txt light-expected.txt light-actual.txt

`D`, `H` and `V` lines must be equal. For `P` (proofs) an acceptance must be equal, depth and
all; a refusal is `ERR` on the reference side and `ERR <why>` on the kernel's, and the reasons
are counted.
"""
import collections
import sys

cases, expected, actual = (open(p).read().splitlines() for p in sys.argv[1:4])
if not (len(cases) == len(expected) == len(actual)):
    sys.exit(f"line counts differ: {len(cases)} cases, {len(expected)} expected, {len(actual)} actual")

equal = collections.Counter()
mismatch = collections.Counter()
refusals = collections.Counter()
shown = 0
for case, want, got in zip(cases, expected, actual):
    op = case[:1]
    same = want == got
    if op == "P" and want == "ERR" and got.startswith("ERR "):
        same = True
        refusals[got[4:]] += 1
    if same:
        equal[(op, "accepted" if want.startswith("OK") else "refused" if want.startswith("ERR") else "equal")] += 1
    else:
        mismatch[op] += 1
        if shown < 20:
            shown += 1
            print(f"MISMATCH {case[:120]}\n  reference: {want[:200]}\n  rattle:    {got[:200]}")

names = {"D": "sha512-half", "H": "header decode", "V": "header against trusted hash", "P": "inclusion proof"}
print("identical answers:")
for (op, kind), count in sorted(equal.items()):
    print(f"  {names.get(op, op):30} {kind:9} {count:8}")
print("why the Rattle-built kernel (through the CLI's adapter) refused proofs:")
for reason, count in sorted(refusals.items()):
    print(f"  {reason:30} {count:8}")
total = sum(mismatch.values())
print(f"mismatches: {total} {dict(mismatch) if total else ''}")
sys.exit(1 if total else 0)
