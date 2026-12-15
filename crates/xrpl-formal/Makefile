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
	$(TLC) -config specs/BonnevilleCrash.cfg specs/BonnevilleCrash.tla
	$(TLC) -config specs/LedgerSync.cfg specs/LedgerSync.tla
	$(TLC) -config specs/PaymentSandbox.cfg specs/PaymentSandbox.tla
	$(TLC) -config specs/TicketPool.cfg specs/TicketPool.tla
	$(TLC) -config specs/OnlineDelete.cfg specs/OnlineDelete.tla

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
		kani_dispute::proof_disputed_tx_vote_tally_no_double_count \
		kani_dispute::proof_disputed_tx_unanimous_never_flips \
		kani_dispute::proof_disputed_tx_avalanche_flip_requires_threshold \
		kani_shamap::proof_shamap_node_id_wire_bijection \
		kani_shamap::proof_shamap_node_id_child_invariants \
		kani_keylet::proof_book_quality_keylet_roundtrip \
		kani_fees::proof_load_fee_track_bounds_and_progress \
		kani_light::proof_light_decode_header_rejects_truncated_no_panic \
		kani_light::proof_light_quorum_80_threshold_bft_safety \
		kani_light::proof_light_is_unl_expired_monotonic \
		kani_light::proof_light_format_xrp_drops_no_panic_all_i64 \
		kani_overlay::proof_overlay_try_decode_header_arbitrary_no_panic \
		kani_archive::proof_archive_decode_footer_arbitrary_no_panic \
		kani_archive::proof_archive_read_ledger_corrupt_slot_no_panic \
		kani_archive::proof_archive_bloom_index_in_bounds; do \
		cargo kani -Z stubbing --manifest-path Cargo.toml --harness "$$h" --output-format=terse || exit 1; \
	done

kani:
	cargo kani --manifest-path Cargo.toml --jobs 4 --output-format=terse
