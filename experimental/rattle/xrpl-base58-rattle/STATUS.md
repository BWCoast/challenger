# xrpl-base58-rattle — status

Experimental, research-only. Not part of the Cargo workspace; nothing here is committed or pushed.

**State (2026-12-20): everything below is proved.** `bazel test //...` exits 0 with no `unproved`,
`proved = False` or `axioms` in `BUILD.bazel`, `rustc` builds the same `.rs` modules as a `no_std`
library for nine targets with warnings denied, and three million differential cases against
`crates/xrpl-crypto/src/base58.rs` and the `bs58` crate show no mismatch.

## Layout: one body of code, two compilers

| Path | What it is |
|---|---|
| `src/alphabet.rs`, `src/base58.rs` | The code. Plain `no_std` Rust, no Rattle syntax; both Rattle and `rustc` compile these exact files. |
| `src/lib.rt` | Rattle root. Carries what a `.rs` file may not: crate-wide `#![total]`, and each function's contract as a clause of the traits `AlphabetSpec` and `Base58Spec`. The impls in the `.rs` files owe those clauses. |
| `src/theorems.rt` | Proof wrapper: ten functions that compose the `.rs` code, whose `ensures` are the round-trip laws. Rattle only. |
| `src/tests.rt` | Eight run-time tests (Rust dialect, `#[partial]`). |
| `specs/Lib.antt` | The mathematical definitions the contracts are stated in (75 lines). |
| `proofs/` | `Invariants.antt` (8 loop invariants and measures), `Lib.antt` (default tactic and 24 hand-answered goals), and the lemma files `Arith.antt`, `Digits.antt`, `Alphabet.antt`, `Table.antt`, `Encoding.antt`. |
| `rust/lib.rs`, `rust/tests.rs` | What `rustc` compiles. **Generated** by `rust/gen.py` from `src/lib.rt` and `src/tests.rt` (strips the `ensures` lines and Rattle-only marks, adds `no_std`, and `#[path]`s to `src/*.rs`). |
| `rust/check.sh`, `rust/Cargo.toml` | The `rustc` portability check, and a manifest so that the differential test can depend on the same files. |
| `diff/` | The differential test, a Cargo workspace of its own. |

Because both compilers type-check the single impl against their copy of the trait, the two trait
copies cannot drift apart silently; `rust/gen.py --check` (run by `check.sh`) fails if the generated
files are stale.

`src/lib.rt` has no `#![targets(..)]` line, so every proof holds for a 32-bit `usize` as well as a
64-bit one (this matters for `wasm32`). The crate depends only on Rattle's `core`: there is no
allocation anywhere.

## The specification (`specs/Lib.antt`)

| Name | Meaning |
|---|---|
| `alphabet` | The 58 bytes of `rpshnaf39wBUDNEGHJKLM4PQRST7VWXYZ2bcdeCg65jkm8oFqi1tuvAxyz` |
| `enc d` | The character of digit `d`: `alphabet[d]`, or 0 for `d ≥ 58` |
| `dig c` | The digit of character `c`: its position in `alphabet`, or 58 if it isn't there |
| `digs text`, `chars ds` | `dig` and `enc` over a list |
| `val b xs` | The number that `xs` stands for in base `b`, most significant digit first |
| `lead c xs` | The number of leading elements of `xs` that equal `c` |
| `all_lt b xs` | Every element of `xs` is below `b` |
| `Encodes bytes text` | `text` is the Base58 form of `bytes`: every character is in the alphabet (`all_lt 58 (digs text)`), there are as many leading `r`s as leading zero bytes (`lead 114 text ≡ lead 0 bytes`), and the digits and the bytes are the same number (`val 58 (digs text) ≡ val 256 bytes`) |
| `Roomy nb nd nc` | `nd` digits and `nc` characters are room to encode any `nb` bytes |

`Encodes` is a relation and not an algorithm. The two uniqueness theorems below show that it pins
both sides down: bytes have at most one form, and a text is the form of at most one byte string of
a given length.

## What is proved of the code

Every function of `alphabet.rs` and `base58.rs` is proved **total**: it terminates, and no bounds
check, overflow check, division check or cast in it can fire, for all inputs. That is the
"panic-free on arbitrary untrusted input" claim. Each is also proved to meet these contracts
(`src/lib.rt`):

### `alphabet` — `Alphabet: AlphabetSpec`

| Function | Proved contract |
|---|---|
| `encode_digit(digit: u8) -> u8` | `result ≡ enc digit` |
| `decode_digit(ch: u8) -> Option<u8>` | `result ≡ Some (dig ch)` if `dig ch < 58`, else `None` |

`decode_digit` reads a 256-entry table, `DIGITS`. The proof checks all 256 entries against `dig`
(`proofs/Table.antt`), so a wrong entry fails the build.

### `base58` — `Base58: Base58Spec`

| Function | Proved contract |
|---|---|
| `leading(bytes: &[u8], value: u8) -> usize` | `result ≡ lead value bytes`; `result ≤ length bytes` |
| `clear(buf: &mut [u8])` | `buf.new` is `length buf.old` zeros |
| `mul256_add(digits: &mut [u8], add: u8) -> u32` | `val 58 digits.new + result * 58 ^ length digits ≡ 256 * val 58 digits.old + add`; every new digit is below 58; the length is kept. Holds for any input, also digits that are not below 58. |
| `mul58_add(bytes: &mut [u8], add: u8) -> u32` | `val 256 bytes.new + result * 256 ^ length bytes ≡ 58 * val 256 bytes.old + add`; the length is kept |
| `encode_into(bytes, digits, out) -> Option<usize>` | `Some n` ⟹ `n ≤ length out` and `Encodes bytes (take n out.new)`; `Roomy (length bytes) (length digits) (length out)` ⟹ the result is not `None` |
| `decode_into(text: &[u8], out: &mut [u8]) -> bool` | `true` ⟹ `Encodes out.new text`; `false` ⟹ no list `b` of bytes with `out`'s length has `Encodes b text` |
| `encode_address(bytes: &[u8; 25], out: &mut [u8; 35]) -> usize` | `result ≤ 35` and `Encodes bytes (take result out.new)`. It can't fail. |
| `decode_address(text: &[u8]) -> Option<[u8; 25]>` | `Some b` ⟹ `Encodes b text`; `None` ⟹ no 25 bytes `b` have `Encodes b text` |
| `encode_seed(bytes: &[u8; 23], out: &mut [u8; 32]) -> usize` | `result ≤ 32` and `Encodes bytes (take result out.new)` |
| `decode_seed(text: &[u8]) -> Option<[u8; 23]>` | `Some b` ⟹ `Encodes b text`; `None` ⟹ no 23 bytes `b` have `Encodes b text` |

`decode_address` and `decode_seed` refuse a text of more than 35 or 32 characters before reading
it, so their work is bounded whatever the caller passes. That early refusal is proved sound: no 25
(or 23) bytes have a longer form.

## Theorems

### Executable round trips (`src/theorems.rt`, proved of the compiled code)

| Function | Proved `ensures` |
|---|---|
| `digit_round_trip(digit)` | for `digit < 58`: `decode_digit(encode_digit(digit)) ≡ Some digit` |
| `char_round_trip(ch)` | if `decode_digit(ch)` is `Some(d)`, `encode_digit(d) ≡ ch` |
| `same_char(a, b)` | for `a, b < 58`: `encode_digit(a) == encode_digit(b)` exactly if `a == b` (injective) |
| `in_alphabet(ch)` | `decode_digit(ch)` is `Some` ⟹ `ch` is the character of the digit `dig ch < 58`; it is `None` ⟹ `ch` is the character of no digit below 58 |
| `address_round_trip(bytes)` | `decode_address(encode_address(bytes)) ≡ Some bytes`, for every 25 bytes |
| `address_reencode(text, out)` | if `decode_address(text)` is `Some(b)`, `encode_address(b)` writes exactly `text` |
| `address_zero_prefix(bytes)` | the encoded text has exactly as many leading `r`s as `bytes` has leading zeros |
| `seed_round_trip`, `seed_reencode`, `seed_zero_prefix` | the same three laws for 23 bytes and 32 characters |

The first four are the alphabet's bijection between the digits `0..58` and its 58 characters, with
`None` for the other 198 bytes. The `*_round_trip` and `*_reencode` laws are round-trip
bijectivity in both directions: encoding is injective, and the decoder accepts exactly the
encoder's image, so no two texts decode to the same bytes.

### Specification theorems

`proofs/Encoding.antt`:

- `encodes_built` — `r`s for the leading zero bytes, then the characters of the digits from the
  first non-zero one, is a form of the bytes (what `encode_into` writes satisfies `Encodes`)
- `encoded_fits`, `encoded_len` — a form of `b` has at most `nc` characters, if
  `256 ^ (length b - z) ≤ 58 ^ (nc - z)` for every count `z` of leading zeros
- `address_room`, `seed_room` — that bound for 25 bytes in 35 characters and 23 bytes in 32,
  checked for every `z` by evaluation
- `decodes_once` — byte strings of one length with the same form are equal
- `canonical` — digits with the same number of leading zeros and the same number are equal
- `encodes_once` — two forms of the same bytes are equal
- supporting: `digs_chars`, `chars_digs` (the two maps are inverse on lists), `lead_digs` (leading
  `r`s are leading zero digits), `digs_bad`, `digs_append`, `chars_append`, `val_digs_take`, and
  smaller lemmas

`proofs/Alphabet.antt` and `proofs/Table.antt`:

- `dig_enc` — `d < 58 → dig (enc d) ≡ d`, checked for all 58 digits by evaluation
- `enc_injective` — `a < 58 → b < 58 → enc a ≡ enc b → a ≡ b`
- `enc_dig` — `dig c < 58 → enc (dig c) ≡ c`, for every number `c`
- `dig_miss` — `d < 58 → enc d ≡ c → dig c ≡ d`: a byte without a digit is no digit's character
- `dig_zero` — `r` is the only character of digit 0
- `table_is_dig` — the code's table agrees with `dig` at all 256 bytes

`proofs/Digits.antt` (positional numbers) and `proofs/Arith.antt`:

- `val_append`, `val_snoc`, `val_lt` (digits below `b` stand for a number below `b ^ length`),
  `val_injective` (same length, same number, so the same digits), `val_ge` (a non-zero first digit
  gives at least `b ^ (length - 1)`), `val_prefix`, `val_take`, `val_zeros`, `val_drop_lead`
- `lead_le`, `lead_split`, `lead_drop_lead`, `lead_replicate_append`
- `mul_step_58`, `mul_step_256` — one step of the two carry loops, from `carry_step_58` and
  `carry_step_256`
- `digit_split`, `pow_lt_inv`, `mul_ge`

## `bazel test` result

On the Linux build host, with Rattle at `$HOME/rattle` and this directory copied beside it
(`MODULE.bazel` finds Rattle at `../rattle/rattle`), Bazel 9.3.1:

```
$ bazel test //... --test_output=all --nocache_test_results
ok      xrpl_base58::tests::digits_and_characters_are_inverse
ok      xrpl_base58::tests::exactly_the_alphabet_decodes
ok      xrpl_base58::tests::known_addresses_encode_and_decode
ok      xrpl_base58::tests::known_seed_encodes_and_decodes
ok      xrpl_base58::tests::extremes_fill_and_empty_the_buffers
ok      xrpl_base58::tests::leading_zeros_are_leading_rs
ok      xrpl_base58::tests::decoding_rejects_what_is_no_form
ok      xrpl_base58::tests::short_buffers_are_refused
8 passed, 0 failed
INFO: Build completed successfully
//:xrpl_base58_test                                                      PASSED in 0.1s
Executed 1 out of 1 test: 1 test passes.
```

Exit status 0, and the build prints no axiom. The build is what checks the proofs. The first full
build took about three minutes. The final sources were rebuilt after the last edit, and the local
and build-host trees have the same SHA-256 over `src/ specs/ proofs/ rust/ BUILD.bazel`.

The test vectors are `ACCOUNT_ZERO` (`rrrrrrrrrrrrrrrrrrrrrhoLvTp`), `ACCOUNT_ONE`
(`rrrrrrrrrrrrrrrrrrrrBZbvji`), the genesis account (`rHb9CJAWyB4rj91VRWn96DkukG4bwdtyTh`), the
Ed25519 seed `sEdTM1uX8pu2do5XvTnutH6HsouMaM2`, and the all-zero and all-ones byte strings of both
sizes. Their bytes and checksums were computed with a separate Python model.

### The build refuses broken code

Six deliberate bugs, each one built with `bazel build //:xrpl_base58` and then reverted. Every
build failed with exit status 1:

| Mutation | What the build said |
|---|---|
| `DIGITS`: the entry for `1` is 51, not 50 | the table's check by evaluation fails: expected type `false ≡ true`, but this has type `false ≡ false` |
| `mul256_add`: `carry % 58` → `carry % 57` | the loop invariant's proof no longer goes through (`grind` finds no proof) |
| `decode_into`: compares with `leading(out, 1)` instead of `leading(out, 0)` | type error in the proof of `returns`: `lead 1 out` where `lead 0 out` is needed |
| `encode_into`: room check `count > out.len() - zeros` → `count > out.len()` (an out-of-bounds write) | goal `check_bound-4-allowed` (`zeros + k < length out`) unproved |
| `ADDRESS_CHARS`: 35 → 34 (refuses valid 35-character addresses) | goal `returns-then-len-gt34` of `decode_address` unproved |
| A false lemma added to `proofs/Encoding.antt` | `grind`: the goal does not follow |

In the fourth and fifth rows the hand-written answers also stop matching the renamed goals; the
unproved goals listed are what the build reports beside that.

## `rustc` portability check

`rust/check.sh`, on the host (`rustc 1.100.0`), for each target:
`rustc --edition 2024 --crate-type lib -D warnings --target T -C opt-level=2 -C panic=abort rust/lib.rs`

```
ok  lib   x86_64-unknown-linux-gnu
ok  lib   aarch64-unknown-linux-gnu
ok  lib   aarch64-apple-darwin
ok  lib   aarch64-apple-ios
ok  lib   aarch64-linux-android
ok  lib   riscv64gc-unknown-linux-gnu
ok  lib   armv7-unknown-linux-gnueabihf
ok  lib   wasm32-unknown-unknown
ok  lib   wasm32-wasip1
ok  no_std: src/*.rs name neither std nor alloc
test result: ok. 8 passed; 0 failed   (rustc --test, native x86_64, same vectors as src/tests.rt)
```

`rust/lib.rs` begins with `#![cfg_attr(not(test), no_std)]`, so each library build above is a
`no_std` build; only the test harness links `std`. `wasm32` and `armv7` are 32-bit targets.
`src/alphabet.rs` and `src/base58.rs` name `crate::AlphabetSpec` / `crate::Base58Spec`, so they
compile as modules of `rust/lib.rs` rather than as stand-alone crate roots.

## Differential test

`diff/` builds the same `.rs` files (through `rust/Cargo.toml`) beside `crates/xrpl-crypto`, which
it reads by path, and the `bs58` crate with its Ripple alphabet. `xrpl-crypto` encodes tokens (a
version byte, a payload, a double-SHA-256 checksum) and the kernel encodes raw bytes, so the
harness adds and checks the checksum itself. All inputs come from a fixed-seed generator that
favours leading zeros.

```
$ cd diff && cargo run -- 500000
ok: 1000000 tokens against xrpl-crypto, 1000000 raw byte strings against bs58, 1000000 mutated texts against both (208491 accepted as raw bytes, 2887 as tokens)
```

| Cases | Check |
|---|---|
| 1,000,000 tokens (all six `TokenType`s; 20-byte payloads for 25 bytes, 18-byte payloads for 23) | `encode_base58_token` and the kernel give the same text; the kernel decodes it to the same bytes; `decode_base58_token` decodes the kernel's text to the payload |
| 1,000,000 raw byte strings (25 and 23 bytes, no checksum) | `bs58` and the kernel give the same text, and the kernel decodes it back |
| 1,000,000 mutated texts (changed, added and dropped characters, bytes outside the alphabet, extra `r`s, unrelated texts of 0 to 40 characters) | the kernel and `bs58` accept the same texts and give the same bytes; what the kernel accepts it encodes back to the same text; for each `TokenType`, `decode_base58_token` accepts exactly when the kernel's bytes carry that version byte and a valid checksum, or when the text is a token of another length, which the kernel must then refuse |

No mismatch. The reference was the working tree's `crates/xrpl-crypto/src/base58.rs` on
2026-12-20, which had uncommitted changes at the time.

## Limits and choices to know about

- **No checksum.** This is the Base58 layer only. `decode_address` accepts any text that is the
  form of 25 bytes; the caller still has to check the version byte and the 4-byte double-SHA-256
  checksum. SHA-256 is out of scope.
- **Which seeds.** 23 bytes is the Ed25519 seed (`sEd…`: a 3-byte version, 16 bytes, checksum).
  The secp256k1 family seed (`s…`) is 21 bytes and has no fixed-size function here.
  `encode_into` and `decode_into` take any sizes, but `Roomy` is proved only for 25 → 35 and
  23 → 32.
- **`Option`, not `Result`.** The decoders return `None` for every refusal and don't say why.
- **Not constant-time, and nothing is zeroized.** The loops over the buffers have fixed bounds,
  but the leading-zero scans and the early returns depend on the data, and `encode_address` and
  `encode_seed` leave the digits in a stack buffer. `crates/xrpl-crypto` zeroizes its buffers;
  this kernel must not replace it for secret seeds without that.
- **Speed.** Every byte is carried through the whole buffer (`25 × 35` steps to encode an
  address), where `crates/xrpl-crypto` tracks the live prefix. Nothing was measured.
- **Out of range.** `encode_digit(d)` returns 0 for `d ≥ 58`, which is in its contract. After
  `encode_address`, `out[result..]` keeps the caller's bytes. After a failed `decode_into`, `out`
  holds a partial value.
- **What the proofs are about.** Rattle proves its own compilation of the `.rs` files (x86-64
  Linux). The `rustc` builds share the source but not the verdict: they rely on `rustc` giving that
  source the same meaning. The differential test runs the `rustc` build.
- **Trust.** Rattle is an unaudited research preview; see its `docs/THREAT_MODEL.md`.

## Side effects outside this directory

- A Bazel output base (`/tmp/bazel-base58`) and a few log files under `/tmp` on the build host;
  scratch scripts under `/tmp/base58-w` on the host.
- `cargo` built `diff/` with the host's registry cache; its `target/` is inside `diff/` and is
  ignored by git. The host's `rustup` toolchain was not changed.
- Nothing in `crates/`, the main Cargo workspace or git was touched.

## Reproduce

```sh
# Proofs and tests (on the Linux build host, in a copy of this directory beside $HOME/rattle)
bazel test //...
# Fast iteration on open goals
bazel run //:xrpl_base58.dev -- --only base58
# rustc portability (on any host with rustc and the targets, from this directory)
./rust/check.sh
# Differential test against crates/xrpl-crypto and bs58
cd diff && cargo run -- 500000
```
