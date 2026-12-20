#!/usr/bin/env python3
"""Mutation check: plant one bug at a time and expect the prover to refuse it.

Run from the crate's root. BAZEL may carry start-up options, for example
BAZEL="bazel --output_base=/tmp/bazel-vault". Exits 0 only if every mutant is refused.
"""
import os
import shlex
import subprocess
import sys

BAZEL = shlex.split(os.environ.get("BAZEL", "bazel"))
VAULT, ESCROW = "src/vault.rt", "src/escrow.rt"

# (name, file, text in the verified code, the planted bug)
MUTANTS = [
    ("deposit rounds up", VAULT,
     "let shares = (assets as u128) * (total_shares as u128) / (total_assets as u128);",
     "let shares = ((assets as u128) * (total_shares as u128) + ((total_assets as u128) - 1)) / (total_assets as u128);"),
    ("deposit without the zero-share guard", VAULT,
     "if shares == 0 || shares > (U64_MAX as u128) {", "if shares > (U64_MAX as u128) {"),
    ("first deposit mints one share whatever is paid", VAULT, "            Some(assets)\n", "            Some(1)\n"),
    ("deposit into a vault with shares but no assets", VAULT,
     "if total_shares != 0 || assets == 0 {", "if assets == 0 {"),
    ("mint rounds down", VAULT,
     "(shares as u128) * (total_assets as u128) + (supply - 1)", "(shares as u128) * (total_assets as u128)"),
    ("withdraw rounds down", VAULT,
     "(assets as u128) * (total_shares as u128) + (pool - 1)", "(assets as u128) * (total_shares as u128)"),
    ("withdraw of more than the vault holds", VAULT,
     "if assets == 0 || assets > total_assets || total_shares == 0 {",
     "if assets == 0 || total_assets == 0 || total_shares == 0 {"),
    ("redeem rounds up", VAULT,
     "let out = (shares as u128) * (total_assets as u128) / (total_shares as u128);",
     "let out = ((shares as u128) * (total_assets as u128) + ((total_shares as u128) - 1)) / (total_shares as u128);"),
    ("redeem of more than the supply", VAULT,
     "if shares == 0 || shares > total_shares {", "if shares == 0 || total_shares == 0 {"),
    ("deposit that isn't credited to the vault", VAULT,
     "Some((total_assets + assets, total_shares + shares, shares))",
     "Some((total_assets, total_shares + shares, shares))"),
    ("redeem that doesn't burn the shares", VAULT,
     "Some((total_assets - out, total_shares - shares, out))", "Some((total_assets - out, total_shares, out))"),
    ("redeem that pays without debiting the vault", VAULT,
     "Some((total_assets - out, total_shares - shares, out))", "Some((total_assets, total_shares - shares, out))"),
    ("after() that isn't strict", ESCROW, "    now > mark\n", "    now >= mark\n"),
    ("finish ignores expiry", ESCROW, "    open && !lapsed\n", "    open\n"),
    ("finish before FinishAfter", ESCROW,
     "        Some(fa) => is_after(now, fa),\n    };\n    let lapsed",
     "        Some(fa) => is_after(fa, now),\n    };\n    let lapsed"),
    ("cancel without CancelAfter", ESCROW,
     "        None => false,\n        Some(ca) => is_after(now, ca),\n    }\n}",
     "        None => true,\n        Some(ca) => is_after(now, ca),\n    }\n}"),
    ("cancel at any time", ESCROW,
     "        None => false,\n        Some(ca) => is_after(now, ca),\n    }\n}",
     "        None => false,\n        Some(ca) => true,\n    }\n}"),
    ("create accepts CancelAfter == FinishAfter", ESCROW, "Some(ca) => ca > fa,", "Some(ca) => ca >= fa,"),
    ("create accepts no time at all", ESCROW,
     "        None => match cancel_after {\n            None => false,",
     "        None => match cancel_after {\n            None => true,"),
    ("phase reports a locked escrow as finishable", ESCROW,
     "    } else {\n        Phase::Locked\n", "    } else {\n        Phase::Finishable\n"),
]


def refused():
    run = subprocess.run(BAZEL + ["run", "//:xrpl_vault.dev"], capture_output=True, text=True)
    out = run.stdout + run.stderr
    if "passes its trial" in out:
        return False, ""
    errors = [line for line in out.splitlines() if line.startswith("error")]
    if not errors:
        sys.exit("the check itself failed:\n" + out[-3000:])
    return True, errors[0]


def main():
    survivors = 0
    for name, path, old, new in MUTANTS:
        original = open(path, encoding="utf-8").read()
        if original.count(old) != 1:
            sys.exit(f"{name}: the text to replace occurs {original.count(old)} times in {path}")
        try:
            open(path, "w", encoding="utf-8").write(original.replace(old, new))
            caught, why = refused()
        finally:
            open(path, "w", encoding="utf-8").write(original)
        if caught:
            print(f"REFUSED   {name}: {why[:150]}", flush=True)
        else:
            survivors += 1
            print(f"SURVIVED  {name}", flush=True)
    print(f"{len(MUTANTS) - survivors} of {len(MUTANTS)} mutants refused")
    sys.exit(1 if survivors else 0)


main()
