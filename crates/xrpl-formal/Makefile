TLA_JAR ?= $(HOME)/.local/share/tla/tla2tools.jar
TLC := java -XX:+UseParallelGC -cp $(TLA_JAR) tlc2.TLC -workers auto -cleanup -deadlock

.PHONY: all kani kani-fast tla miri test

all: test miri tla kani-fast

test:
	cargo test --manifest-path Cargo.toml

miri:
	cargo +nightly miri test --manifest-path Cargo.toml

tla:
	$(TLC) -config specs/XRPLConsensus.cfg specs/XRPLConsensus.tla
	$(TLC) -config specs/PreferredBranch.cfg specs/PreferredBranch.tla
	$(TLC) -config specs/NegativeUNL.cfg specs/NegativeUNL.tla

kani-fast:
	for h in \
		kani_amount::proof_xrp_amount_bounds \
		kani_amount::proof_xrp_wire_roundtrip \
		kani_amount::proof_xrp_decode_arbitrary_bytes_no_panic \
		kani_codec::proof_vl_length_bijection \
		kani_codec::proof_vl_length_rejects_oversized \
		kani_codec::proof_vl_decode_arbitrary_no_panic \
		kani_consensus::proof_quorum_80_byzantine_intersection \
		kani_consensus::proof_avalanche_threshold_monotonic \
		kani_consensus::proof_eff_close_time_strictly_monotonic \
		kani_consensus::proof_time_resolution_stays_in_bounds \
		kani_consensus::proof_seq_enforcer_no_equivocation \
		kani_shamap::proof_shamap_node_id_wire_bijection \
		kani_shamap::proof_shamap_node_id_child_invariants \
		kani_keylet::proof_book_quality_keylet_roundtrip \
		kani_fees::proof_load_fee_track_bounds_and_progress; do \
		cargo kani --manifest-path Cargo.toml --harness "$$h" --output-format=terse || exit 1; \
	done

kani:
	cargo kani --manifest-path Cargo.toml --jobs 4 --output-format=terse
