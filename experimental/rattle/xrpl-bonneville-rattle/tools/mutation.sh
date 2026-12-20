#!/usr/bin/env bash
# Mutation checks: plant one bug at a time and confirm that the verifying build refuses it.
# Run from the crate root on the Linux build host:  tools/mutation.sh [bazel flags...]
# Every mutant must be KILLED (the build fails). Files are restored after each mutant.
set -euo pipefail
cd "$(dirname "$0")/.."
BAZEL=(bazel "$@")
backup=$(mktemp -d)
cp -r src specs "$backup/"
test -d "$backup/src" && test -d "$backup/specs"
restore() {
    if [ -d "$backup/src" ] && [ -d "$backup/specs" ]; then
        rm -rf src specs
        cp -r "$backup/src" "$backup/specs" .
    fi
}
trap 'restore; rm -rf "$backup"' EXIT

# Verify baseline passes before running any mutants (prevents infra errors counting as kills).
"${BAZEL[@]}" build //:xrpl_bonneville >/dev/null

killed=0; survived=0
mutant() { # name file sed-expression
    local name=$1 file=$2 expr=$3
    restore
    sed -i -E "$expr" "$file"
    if cmp -s "$file" "$backup/$file"; then
        echo "BROKEN   $name (the pattern did not match $file)"; survived=$((survived + 1)); return
    fi
    local log rc=0
    log=$("${BAZEL[@]}" build //:xrpl_bonneville 2>&1) || rc=$?
    if [ "$rc" -eq 0 ]; then
        echo "SURVIVED $name"; survived=$((survived + 1))
    else
        local err_line
        err_line=$(grep -m1 -E '^error|proof failed|failed to prove|obligation' <<<"$log" | cut -c1-150 || true)
        if [ -z "$err_line" ]; then
            echo "INFRA_ERR $name (no recognizable compiler/prover error)"; survived=$((survived + 1))
        else
            echo "KILLED   $name -- $err_line"; killed=$((killed + 1))
        fi
    fi
}

# ---- code mutants: the contract in specs/ no longer holds, or a read may go out of bounds
mutant wal-crc-polynomial        src/wal.rt 's/0x82F63B78/0x82F63B79/'
mutant wal-crc-no-final-xor      src/wal.rt 's/^    !c$/    c/'
mutant wal-le-byte-order         src/wal.rt 's/out\.push\(\(v % 256\) as u8\);/out.push(((v \/ 256) % 256) as u8);/'
mutant wal-read-weights          src/wal.rt 's/b0 \+ 256 \* b1 \+ 65536 \* b2/b0 + 256 * b2 + 65536 * b1/'
mutant wal-header-magic-byte     src/wal.rt 's/bytes\[pos \+ 3\] != 0x45/bytes[pos + 3] != 0x46/'
mutant wal-header-short-read     src/wal.rt 's/bytes\.len\(\) - pos < 8/bytes.len() - pos < 7/'
mutant wal-header-no-pos-check   src/wal.rt '/pub fn decode_header/,/^}/ s/if pos > bytes\.len\(\)/if pos > bytes.len() + 1/'
mutant wal-frame-short-read      src/wal.rt 's/if avail < 12/if avail < 11/'
mutant wal-frame-crc-out-of-range src/wal.rt 's/if avail - 12 < len/if avail - 8 < len/'
mutant wal-frame-exact-fit       src/wal.rt 's/if avail - 12 < len/if avail - 12 <= len/'
mutant wal-frame-no-length-limit src/wal.rt 's/if len > MAX_ENTRY_BODY \{/if len > MAX_ENTRY_BODY + 1 {/'
mutant wal-frame-accepts-bad-crc src/wal.rt 's/\]\) != stored/]) == stored/'
mutant wal-frame-crc-wrong-range src/wal.rt 's/crc32c\(&bytes\[pos \+ 8\.\.pos \+ 8 \+ len\]\)/crc32c(\&bytes[pos + 4..pos + 8 + len])/'
mutant wal-frame-torn-is-corrupt src/wal.rt '/if avail - 12 < len/,/}/ s/Frame::Truncated/Frame::Corrupt/'
mutant wal-encode-no-limit       src/wal.rt 's/if body\.len\(\) > MAX_ENTRY_BODY \{/if body.len() > 4294967295 {/'
mutant wal-encode-drops-crc      src/wal.rt 's/put_u32_le\(&mut out, crc32c\(body\)\);/put_u32_le(\&mut out, 0);/'
mutant wal-scan-wrong-stride     src/wal.rt 's/pos \+= 12 \+ len;/pos += 8 + len;/'
mutant wal-scan-miscounts        src/wal.rt 's/count \+= 1;/count += 2;/'
mutant retention-cutoff-off-by-one src/retention.rt 's/\{ validated_seq - retention \}/{ validated_seq - retention + 1 }/'
mutant retention-boundary-inclusive src/retention.rt 's/seq < prune_cutoff\(validated_seq, retention\)$/seq <= prune_cutoff(validated_seq, retention)/'
mutant retention-ignores-pin     src/retention.rt 's/if seq == pinned_seq \{/if seq == pinned_seq \&\& false {/'
mutant retention-all-ignores-window src/retention.rt 's/if seq >= prune_cutoff\(validated_seq, retention\) \{/if seq > validated_seq {/'
mutant retention-all-wrong-pin   src/retention.rt 's/if p == seq \{/if p == validated_seq {/'
mutant checkpoint-apply-min      src/checkpoint.rt 's/if ckpt_seq > durable \{ ckpt_seq \}/if ckpt_seq < durable { ckpt_seq }/'
mutant checkpoint-replay-any-prev src/checkpoint.rt 's/if e\.0 == d \{/if e.0 <= d {/'
mutant checkpoint-replay-backwards src/checkpoint.rt 's/if e\.1 > d \{/if e.1 != d {/'
mutant checkpoint-replay-skips-gap src/checkpoint.rt 's/return d;/continue;/'
mutant checkpoint-recover-no-ckpt src/checkpoint.rt 's/replay\(apply_checkpoint\(durable, ckpt_seq\), entries\)/replay(durable, entries)/'

# ---- spec mutants: the code no longer meets its contract, a theorem in proofs/ no longer holds, or both
mutant spec-cutoff-off-by-one    specs/Retention.antt 's/^cutoff validated retention = validated - retention$/cutoff validated retention = validated - retention + 1/'
mutant spec-prunable-ignores-pin specs/Retention.antt 's/ && not \(eqb seq pinned\)$//'
mutant spec-apply-min            specs/Checkpoint.antt 's/^apply durable ckpt = max durable ckpt$/apply durable ckpt = min durable ckpt/'
mutant spec-replay-skips-gap     specs/Checkpoint.antt 's/\(cond \(eqb e\.0 d\) \(replay e\.1 rest\) d\)/(cond (eqb e.0 d) (replay e.1 rest) (replay d rest))/'
mutant spec-parse-ignores-crc    specs/Wal.antt 's/^            Corrupt\)\)\)$/            (Valid (u32_at bs (p + 4))))))/'
mutant spec-parse-no-limit       specs/Wal.antt 's/cond \(ltb 2147483648 \(u32_at bs \(p \+ 4\)\)\) Corrupt/cond (ltb 4294967296 (u32_at bs (p + 4))) Corrupt/'
mutant spec-frame-no-length      specs/Wal.antt 's/^frame body = header \(length body\)/frame body = header 0/'

restore
echo "killed $killed, survived $survived"
[ "$survived" -eq 0 ]
