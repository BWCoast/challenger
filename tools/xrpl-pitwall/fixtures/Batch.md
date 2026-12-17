# Mainnet Batch regressions

These cases replay individual transactions from validated mainnet ledgers. The
original Pitwall slices were incomplete or contained stale state. The restored
slices use earlier transactions and parent ledger entries as inputs. No expected
post-state bytes or outer transaction results were changed.

Both the binary and expanded ledger responses from s2.ripple.com were used.
For each Batch, the expanded metadata identifies the children by ParentBatchID.
Their transaction hashes select the expected binary metadata. An empty child
map asserts that no children committed, even when the parent succeeded.

| Ledger | Transaction index | Restored input and source |
| --- | --- | --- |
| 108710164 | 4 | The preceding Batch at index 0 committed three children. The final offer, book directory, owner, trust line and owner directory were recovered by replaying that Batch and matching all four metadata blobs. |
| 108742072 | 327 | Offer amounts and trust-line balances from the last prior modifications at indices 285 and 319. |
| 108742072 | 353 | Offer amounts, account and trust-line balances from indices 284, 329 and 344. |
| 108777732 | 20 | The AMM account beginning 9AD642 came from ledger 108777731. No preceding transaction in the ledger touched it. The second Payment reads it without modifying it. |
| 108783271 | 152 | Replay of OfferCreate transactions 148–150 from parent entries, including the owner directory root, restored offer 2CF4E7 and its book directory DF621D. Each preceding transaction matched its validated metadata. |
| 108964946 | 72 | Account 4DFFFA used the balance, owner and ticket counts and transaction ID from index 27. |

Preserve untouched order-book liquidity when updating the slices. AffectedNodes
alone omits reads that influence path selection. Passing these tests verifies
execution with the supplied inputs. It does not verify how an earlier version of
the monitor assembled its cache or establish full-ledger parity.
