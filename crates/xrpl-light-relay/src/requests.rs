//! Transaction submission and proof requests over the peer overlay.

use super::*;

pub(super) async fn handle_submit_tx(
    state: &Arc<AppState>,
    id: String,
    tx_blob_hex: String,
) -> ServerMsg {
    const MAX_TX_BLOB_BYTES: usize = 7 * 1024;
    let make_err = |msg: String| ServerMsg::SubmitRes {
        id: id.clone(),
        tx_hash: None,
        peers_sent: 0,
        error: Some(msg),
    };
    let trimmed = tx_blob_hex.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_TX_BLOB_BYTES * 2 {
        return make_err("tx_blob is empty or exceeds size limit".to_owned());
    }
    let Ok(raw_tx) = hex::decode(trimmed) else {
        return make_err("malformed hex tx_blob".to_owned());
    };
    let tm_tx = TMTransaction {
        raw_transaction: raw_tx,
        status: TransactionStatus::TsNew,
        receive_timestamp: None,
        deferred: None,
    };
    let tx_obj = match tm_tx.decode_stobject() {
        Ok(o) => o,
        Err(e) => return make_err(format!("invalid canonical XRPL transaction: {e}")),
    };
    if tx_obj.get_account(&sf::ACCOUNT).is_none() {
        return make_err("transaction missing required Account field".to_owned());
    }
    match tx_obj.get_amount(&sf::FEE) {
        Some(xrpl_codec::STAmount::Xrp {
            drops,
            negative: false,
        }) if drops > 0 => {}
        Some(_) => {
            return make_err("transaction Fee must be a positive XRP drops amount".to_owned());
        }
        None => {
            return make_err("transaction missing required Fee field".to_owned());
        }
    }
    if let Some(sig) = tx_obj.get_vl(&sf::TXN_SIGNATURE) {
        if sig.is_empty() || sig.len() > 72 {
            return make_err("invalid TxnSignature length".to_owned());
        }
        let Some(pk) = tx_obj.get_vl(&sf::SIGNING_PUB_KEY) else {
            return make_err("missing SigningPubKey for single-signed transaction".to_owned());
        };
        if pk.len() != 33 {
            return make_err("invalid SigningPubKey length (expected 33 bytes)".to_owned());
        }
        match xrpl_codec::sign::verify_transaction_signature(&tx_obj) {
            Ok(true) => {}
            Ok(false) | Err(_) => {
                return make_err("invalid transaction signature".to_owned());
            }
        }
    } else if let Some(signers) = tx_obj.get_array(&sf::SIGNERS) {
        if signers.is_empty() {
            return make_err("multi-sign transaction has empty Signers array".to_owned());
        }
    } else {
        return make_err("unsigned transaction rejected (sign locally in your wallet)".to_owned());
    }
    let tx_id = tm_tx.transaction_id();
    if state.is_tx_recently_relayed(tx_id).await {
        return make_err("duplicate transaction already relayed recently".to_owned());
    }
    let tx_hash = hex::encode(tx_id.as_bytes()).to_uppercase();
    let peers_sent = state.overlay.broadcast_transaction(tm_tx).await;
    if peers_sent == 0 {
        return make_err("no connected XRPL peers available to broadcast".to_owned());
    }
    let _ = state.record_tx_if_new(tx_id).await;
    info!(tx_hash = %tx_hash, peers_sent, "relayed signed tx_blob to XRPL P2P hubs");
    ServerMsg::SubmitRes {
        id,
        tx_hash: Some(tx_hash),
        peers_sent,
        error: None,
    }
}

pub(super) async fn handle_proof_request(
    state: &Arc<AppState>,
    client_ip: IpAddr,
    id: String,
    ledger_hash_hex: String,
    key_hex: String,
    map_type_str: String,
) -> ServerMsg {
    let make_err = |msg: String| ServerMsg::ProofRes {
        id: id.clone(),
        ledger_hash: ledger_hash_hex.clone(),
        key: key_hex.clone(),
        map_type: map_type_str.clone(),
        ledger_header_hex: None,
        path_hex: Vec::new(),
        error: Some(msg),
    };

    let Ok(lh_bytes) = hex::decode(&ledger_hash_hex) else {
        return make_err("invalid ledger_hash hex".to_owned());
    };
    let Ok(lh_arr): Result<[u8; 32], _> = lh_bytes.try_into() else {
        return make_err("ledger_hash must be 32 bytes".to_owned());
    };
    let Ok(key_bytes) = hex::decode(&key_hex) else {
        return make_err("invalid key hex".to_owned());
    };
    let Ok(key_arr): Result<[u8; 32], _> = key_bytes.try_into() else {
        return make_err("key must be 32 bytes".to_owned());
    };
    let map_type = match map_type_str.as_str() {
        "state" => TMLedgerMapType::LmAccountState,
        "tx" | "transaction" => TMLedgerMapType::LmTransaction,
        other => return make_err(format!("invalid map_type '{other}' (expected state or tx)")),
    };

    // Reject ledger hashes the relay has not seen quorum-validated (prevents upstream DoS
    // with random/unvalidated ledger hashes).
    if !state
        .edge_verifier
        .read()
        .await
        .is_quorum_validated(&lh_arr)
    {
        return make_err("ledger_hash has not been quorum-validated by this relay".to_owned());
    }

    let ledger_hash = Hash256(lh_arr);
    let key = Hash256(key_arr);
    let proof_key = (ledger_hash, key, map_type);

    // Track hot external state keys for proactive next-ledger pre-warming
    if map_type == TMLedgerMapType::LmAccountState && !id.starts_with("prewarm-") {
        if let Ok(mut hot) = state.hot_state_keys.lock() {
            let norm_key = key_hex.to_ascii_uppercase();
            if hot.len() >= 256 && !hot.contains_key(&norm_key) {
                let now = Instant::now();
                hot.retain(|_, (ts, _)| now.duration_since(*ts) <= Duration::from_secs(90));
                if hot.len() >= 256 {
                    hot.clear();
                }
            }
            let entry = hot.entry(norm_key).or_insert((Instant::now(), 0));
            entry.0 = Instant::now();
            entry.1 = entry.1.saturating_add(1);
        }
    }

    // 1. Fast path: serve from verified 25s positive cache or 20s negative cache BEFORE taking
    //    any per-IP/global inflight slot or charging the global upstream proof budget.
    if let Some(resp) = state.get_cached_proof(&proof_key).await {
        state.proofs_served.fetch_add(1, Ordering::Relaxed);
        state.proof_cache_hits.fetch_add(1, Ordering::Relaxed);
        return format_proof_res(id, ledger_hash_hex, key_hex, map_type_str, resp);
    }
    if let Some(cached_err) = state.get_neg_cached_proof(&proof_key).await {
        state.proof_cache_hits.fetch_add(1, Ordering::Relaxed);
        return make_err(cached_err);
    }

    let peers = state.overlay.peers().await;
    if peers.is_empty() {
        return make_err("relay has no connected XRPL peers yet".to_owned());
    }

    // RAII guard ensures cancellation (e.g. client disconnect mid-await) never leaks
    // `pending_proofs` or `cookie_to_proof` entries or poisons singleflight coalescing.
    // The generation token prevents a late-cancelling leader from removing a newer entry
    // for the same `proof_key` (`PPV-02`).
    struct ProofInflightGuard {
        state: Arc<AppState>,
        proof_key: ProofKey,
        generation: u64,
        cookie: Option<u32>,
        active: bool,
    }
    impl Drop for ProofInflightGuard {
        fn drop(&mut self) {
            if let Some(c) = self.cookie.take() {
                self.state
                    .cookie_to_proof
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&c);
            }
            if self.active {
                let mut pending = self
                    .state
                    .pending_proofs
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if pending
                    .get(&self.proof_key)
                    .is_some_and(|(gen_id, _)| *gen_id == self.generation)
                {
                    pending.remove(&self.proof_key);
                }
            }
        }
    }

    // 2. Coalesce onto an already-in-flight leader if one exists; otherwise acquire
    //    per-IP and global inflight permits BEFORE registering as singleflight leader
    //    so a saturated attacker cannot become leader and cancel victims' coalesced requests.
    let (tx, mut rx) = oneshot::channel();
    let mut tx_opt = Some(tx);
    let coalesced = {
        let mut pending = state
            .pending_proofs
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = pending.get_mut(&proof_key) {
            if !entry.1.is_empty() {
                if let Some(t) = tx_opt.take() {
                    entry.1.push(t);
                }
                true
            } else {
                false
            }
        } else {
            false
        }
    };

    if coalesced {
        state.proof_coalesced.fetch_add(1, Ordering::Relaxed);
        return match tokio::time::timeout(PROOF_TIMEOUT, rx).await {
            Ok(Ok(resp)) => {
                state.proofs_served.fetch_add(1, Ordering::Relaxed);
                format_proof_res(id, ledger_hash_hex, key_hex, map_type_str, resp)
            }
            Ok(Err(_)) => make_err("proof request cancelled".to_owned()),
            Err(_) => make_err("timed out waiting for peer proof response".to_owned()),
        };
    }

    // 3. Acquire per-IP inflight and global inflight permits before registering as leader.
    let Some(_per_ip_permit) = state.try_acquire_per_ip_inflight(client_ip) else {
        state.rate_limited_requests.fetch_add(1, Ordering::Relaxed);
        return make_err("too many concurrent upstream proof requests from this IP".to_owned());
    };
    let Ok(_global_permit) = Arc::clone(&state.inflight_upstream).try_acquire_owned() else {
        state.rate_limited_requests.fetch_add(1, Ordering::Relaxed);
        return make_err("relay busy; try again shortly".to_owned());
    };

    let (is_first, generation) = {
        let mut pending = state
            .pending_proofs
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let entry = pending.entry(proof_key).or_insert_with(|| {
            let gen_id = state.next_cookie.fetch_add(1, Ordering::Relaxed);
            (gen_id, Vec::new())
        });
        let first = entry.1.is_empty();
        let gen_id = entry.0;
        if let Some(t) = tx_opt.take() {
            entry.1.push(t);
        }
        (first, gen_id)
    };

    if !is_first {
        drop(_global_permit);
        drop(_per_ip_permit);
        state.proof_coalesced.fetch_add(1, Ordering::Relaxed);
        return match tokio::time::timeout(PROOF_TIMEOUT, rx).await {
            Ok(Ok(resp)) => {
                state.proofs_served.fetch_add(1, Ordering::Relaxed);
                format_proof_res(id, ledger_hash_hex, key_hex, map_type_str, resp)
            }
            Ok(Err(_)) => make_err("proof request cancelled".to_owned()),
            Err(_) => make_err("timed out waiting for peer proof response".to_owned()),
        };
    }

    let mut inflight_guard = ProofInflightGuard {
        state: Arc::clone(state),
        proof_key,
        generation,
        cookie: None,
        active: true,
    };

    if !state.is_ip_allowlisted(client_ip) && !state.try_charge_global_proof_budget().await {
        return make_err("rate limit exceeded".to_owned());
    }

    // 3. Request depths 0..=63 along `key` in a single 1-RTT packet with unpredictable cookie.
    let itype = match map_type {
        TMLedgerMapType::LmAccountState => TMLedgerInfoType::LiAsNode,
        TMLedgerMapType::LmTransaction => TMLedgerInfoType::LiTxNode,
    };
    let mut node_ids = Vec::with_capacity(64);
    for depth in 0u8..=63 {
        if let Ok(nid) = SHAMapNodeID::new(depth, *key.as_bytes()) {
            node_ids.push(nid.to_bytes());
        }
    }
    let sent_at = Instant::now();
    let cookie = {
        let mut guard = state
            .cookie_to_proof
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut c = state.next_unpredictable_cookie();
        while guard.contains_key(&c) {
            c = state.next_unpredictable_cookie();
        }
        guard.insert(c, (proof_key, peers.len() > 1, sent_at));
        c
    };
    inflight_guard.cookie = Some(cookie);

    let msg = PeerMessage::GetLedger(TMGetLedger {
        itype,
        ltype: Some(TMLedgerType::LtClosed),
        ledger_hash: Some(ledger_hash),
        ledger_seq: None,
        node_ids,
        request_cookie: Some(u64::from(cookie)),
        query_type: None,
        query_depth: Some(1),
    });

    let rr = state.proof_rr.fetch_add(1, Ordering::Relaxed);
    let local_indices: Vec<usize> = peers
        .iter()
        .enumerate()
        .filter_map(|(i, p)| is_local_peer_ip(p.addr.ip()).then_some(i))
        .collect();
    let (idx, secondary_idx, adaptive_first_ms, use_fast_hedge, dual_cast_now) =
        if !local_indices.is_empty() {
            (
                local_indices[rr % local_indices.len()],
                None,
                PROOF_FIRST_TRY_TIMEOUT.as_millis() as u64,
                false,
                false,
            )
        } else {
            let pm = state.peer_model.lock().ok();
            let ctx = PeerContext {
                overlay_rtt_ms: 120,
                seq_lag: 0.0,
                is_backfill: false,
                stalled: false,
            };
            let mut ranked: Vec<(usize, f64)> = peers
                .iter()
                .enumerate()
                .map(|(i, p)| (i, pm.as_ref().map_or(0.0, |m| m.score(p.id, ctx))))
                .collect();
            ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
            let best_i = ranked.first().map(|x| x.0).unwrap_or(0);
            let second_i = ranked.get(1).map(|x| x.0);
            let primary_rtt = pm
                .as_ref()
                .and_then(|m| m.peer_rtt_ms(peers[best_i].id))
                .unwrap_or(100.0);
            let first_ms = pm
                .as_ref()
                .map_or(PROOF_FIRST_TRY_TIMEOUT.as_millis() as u64, |m| {
                    m.slot_timeout_ms(peers[best_i].id, PROOF_FIRST_TRY_TIMEOUT.as_millis() as u64)
                });
            // If best peer is >40ms away (e.g. APAC/GCC), dual-cast to top-2 peers immediately (0ms hedge)
            let dual_now = second_i.is_some() && primary_rtt > 40.0;
            (
                best_i,
                second_i,
                first_ms,
                second_i.is_some() && !dual_now,
                dual_now,
            )
        };
    let primary = peers[idx].id;

    let outcome: Result<TMProofPathResponse, String> = async {
        let primary_ok = state.overlay.send_to(primary, &msg).await.is_ok();
        if dual_cast_now {
            let sec_ok = if let Some(sec_i) = secondary_idx {
                state.overlay.send_to(peers[sec_i].id, &msg).await.is_ok()
            } else {
                false
            };
            if !primary_ok && !sec_ok {
                return Err("failed to send proof request to peers".to_owned());
            }
        } else if !primary_ok {
            if let Some(sec_i) = secondary_idx {
                if state.overlay.send_to(peers[sec_i].id, &msg).await.is_err() {
                    return Err("failed to send proof request to peers".to_owned());
                }
            } else if peers.len() > 1 {
                let fallback = peers[(idx + 1) % peers.len()].id;
                if state.overlay.send_to(fallback, &msg).await.is_err() {
                    return Err("failed to send proof request to peers".to_owned());
                }
            } else {
                return Err("failed to send proof request to peer".to_owned());
            }
        }

        // Speculative 60ms hedge to 2nd-best peer for non-local relays (cuts APAC/GCC tail RTT in half).
        let mut waited_ms: u64 = 0;
        if use_fast_hedge && adaptive_first_ms > PROOF_HEDGE_DELAY.as_millis() as u64 {
            match tokio::time::timeout(PROOF_HEDGE_DELAY, &mut rx).await {
                Ok(Ok(resp)) => return Ok(resp),
                Ok(Err(_)) => return Err("proof request cancelled".to_owned()),
                Err(_) => {
                    waited_ms = PROOF_HEDGE_DELAY.as_millis() as u64;
                    if let Some(sec_i) = secondary_idx {
                        let _ = state.overlay.send_to(peers[sec_i].id, &msg).await;
                    }
                }
            }
        }

        let first_wait = if peers.len() > 1 {
            Duration::from_millis(adaptive_first_ms.saturating_sub(waited_ms).max(40))
        } else {
            PROOF_TIMEOUT
        };

        match tokio::time::timeout(first_wait, &mut rx).await {
            Ok(Ok(resp)) => return Ok(resp),
            Ok(Err(_)) => return Err("proof request cancelled".to_owned()),
            Err(_) if peers.len() > 1 => {
                if let Ok(mut pm) = state.peer_model.lock() {
                    pm.record_timeout(primary, adaptive_first_ms);
                }
                if let Some(entry) = state
                    .cookie_to_proof
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get_mut(&cookie)
                {
                    entry.1 = false;
                }
                for (i, p) in peers.iter().enumerate() {
                    if i != idx && Some(i) != secondary_idx {
                        let _ = state.overlay.send_to(p.id, &msg).await;
                    }
                }
            }
            Err(_) => return Err("timed out waiting for peer proof response".to_owned()),
        }

        let remaining = PROOF_TIMEOUT.saturating_sub(PROOF_FIRST_TRY_TIMEOUT);
        match tokio::time::timeout(remaining, rx).await {
            Ok(Ok(resp)) => Ok(resp),
            Ok(Err(_)) => Err("proof request cancelled".to_owned()),
            Err(_) => Err("timed out waiting for peer proof response".to_owned()),
        }
    }
    .await;

    match outcome {
        Ok(resp) => {
            inflight_guard.active = false;
            drop(inflight_guard);
            state.proofs_served.fetch_add(1, Ordering::Relaxed);
            format_proof_res(id, ledger_hash_hex, key_hex, map_type_str, resp)
        }
        Err(err) => {
            drop(inflight_guard);
            if err != "proof request cancelled" && !err.starts_with("failed to send proof request")
            {
                state.put_neg_cached_proof(proof_key, err.clone()).await;
            }
            make_err(err)
        }
    }
}

/// Converts a `TMLedgerData(LiAsNode/LiTxNode)` reply into a `TMProofPathResponse` ordered from
/// terminal node (`path[0]`) to root (`path[last]`), matching `SHAMapProof::verify`.
pub(super) fn ledger_data_to_proof_response(
    proof_key: ProofKey,
    data: TMLedgerData,
) -> TMProofPathResponse {
    let (ledger_hash, key, map_type) = proof_key;
    if let Some(err) = data.error {
        return TMProofPathResponse {
            key,
            ledger_hash,
            map_type,
            ledger_header: None,
            path: Vec::new(),
            error: Some(err),
        };
    }

    let mut by_depth: Vec<(u8, Vec<u8>)> = Vec::with_capacity(data.nodes.len());
    for node in data.nodes {
        let Ok(decoded) = DecodedNode::from_wire_bytes(&node.nodedata) else {
            continue;
        };
        let nid = if let Some(raw_id) = node.id.as_deref().or(node.nodeid.as_deref()) {
            let Ok(nid) = SHAMapNodeID::from_bytes(raw_id) else {
                continue;
            };
            nid
        } else if let (Some(d), DecodedNode::Leaf { key: leaf_key, .. }) = (node.depth, &decoded) {
            let Ok(nid) = SHAMapNodeID::new(d.min(255) as u8, *leaf_key) else {
                continue;
            };
            nid
        } else {
            continue;
        };
        if !nid.is_prefix_of(key.as_bytes()) {
            continue;
        }
        if !by_depth.iter().any(|(d, _)| *d == nid.depth()) {
            by_depth.push((nid.depth(), node.nodedata));
        }
    }

    by_depth.sort_by_key(|a| std::cmp::Reverse(a.0));
    let path: Vec<Vec<u8>> = by_depth.into_iter().map(|(_, blob)| blob).collect();

    TMProofPathResponse {
        key,
        ledger_hash,
        map_type,
        ledger_header: None,
        path,
        error: None,
    }
}

fn format_proof_res(
    id: String,
    ledger_hash: String,
    key: String,
    map_type: String,
    resp: TMProofPathResponse,
) -> ServerMsg {
    ServerMsg::ProofRes {
        id,
        ledger_hash,
        key,
        map_type,
        ledger_header_hex: resp.ledger_header.map(hex::encode),
        path_hex: resp.path.into_iter().map(hex::encode).collect(),
        error: resp.error.map(|e| format!("{e:?}")),
    }
}
