#!/usr/bin/env python3
"""Compares what the Rattle CLI answered with what crates/xrpl-codec answered.

usage: compare.py cases.txt expected.txt actual.txt

Every line must be equal, except for `SC` (scan) lines where the reference refused the blob
(`REJ <Variant>`). The framing kernel has no field registry and does not interpret values, so:
  * a refusal for framing (FRAMING below) must be shared: the kernel has to answer `ERR`;
  * a refusal for content (unknown field, bad amount or currency, ...) may go either way,
    and is counted separately.
"""
import collections
import sys

FRAMING = {
    "UnexpectedEof", "NonCanonicalFieldOrder", "UnexpectedTerminator", "MissingTerminator",
    "InvalidFieldHeader", "InvalidVlLength", "VlLengthTooLarge", "TrailingBytes",
}

cases, expected, actual = (open(p).read().splitlines() for p in sys.argv[1:4])
if not (len(cases) == len(expected) == len(actual)):
    sys.exit(f"line counts differ: {len(cases)} cases, {len(expected)} expected, {len(actual)} actual")

equal = collections.Counter()
mismatch = collections.Counter()
shared_refusal = collections.Counter()
content_refusal_err = collections.Counter()
content_refusal_ok = collections.Counter()
shown = 0
for case, want, got in zip(cases, expected, actual):
    op = case[:2]
    if want.startswith("REJ "):
        reason = want[4:]
        if got.startswith("ERR"):
            (shared_refusal if reason in FRAMING else content_refusal_err)[reason] += 1
        elif reason in FRAMING:
            mismatch[op] += 1
            if shown < 20:
                shown += 1
                print(f"MISMATCH {case[:120]}\n  reference: {want}\n  rattle:    {got[:200]}")
        else:
            content_refusal_ok[reason] += 1
    elif want == got:
        equal[op] += 1
    else:
        mismatch[op] += 1
        if shown < 20:
            shown += 1
            print(f"MISMATCH {case[:120]}\n  reference: {want[:200]}\n  rattle:    {got[:200]}")

names = {"VE": "vl encode", "VD": "vl decode", "FE": "field id encode", "FD": "field id decode",
         "SK": "sort key", "SC": "object scan (reference accepts)", "SF": "object re-serialize",
         "SS": "signing bytes", "NI": "IOU normalize", "XE": "XRP word encode", "XD": "XRP word decode",
         "IE": "IOU word encode", "ID": "IOU word decode"}
print("identical answers:")
for op, count in sorted(equal.items()):
    print(f"  {names.get(op, op):34} {count:8}")
print(f"scan, reference refuses for framing, kernel refuses too: {sum(shared_refusal.values())}")
for reason, count in sorted(shared_refusal.items()):
    print(f"  {reason:34} {count:8}")
print(f"scan, reference refuses for content, kernel refuses too: {sum(content_refusal_err.values())}")
print(f"scan, reference refuses for content, kernel frames it:   {sum(content_refusal_ok.values())}")
for reason, count in sorted(content_refusal_ok.items()):
    print(f"  {reason:34} {count:8}")
total = sum(mismatch.values())
print(f"mismatches: {total} {dict(mismatch) if total else ''}")
sys.exit(1 if total else 0)
