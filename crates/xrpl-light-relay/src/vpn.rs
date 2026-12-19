//! Experimental opt-in Challenger Shield dVPN exit-node control plane (`--enable-vpn-exit`).
//!
//! Disabled by default so core XRPL relays/hubs/validators never expose VPN exit functionality.
//! On dedicated VPN-friendly exit hosts, operators enable `--enable-vpn-exit` to broker
//! zero-account WireGuard + Post-Quantum PSK sessions with transactional peer lifecycle management.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::Semaphore;

/// Maximum concurrent sessions an exit node can allocate from the 10.66.0.0/16 pool.
pub const DEFAULT_VPN_MAX_SESSIONS: usize = 512;
/// Default session TTL (1 hour) before renewal or Payment Channel claim top-up.
pub const DEFAULT_VPN_SESSION_TTL_SECS: u64 = 3600;
/// Default price per GB in XRPL drops (10,000 drops = 0.01 XRP).
pub const DEFAULT_VPN_PRICE_DROPS_PER_GB: u64 = 10_000;
/// Maximum tracked per-IP rate-limiter buckets (strictly bounded).
const MAX_RATE_LIMIT_ENTRIES: usize = 4096;
/// Maximum timeout for any `wg` subprocess invocation.
const WG_CMD_TIMEOUT: Duration = Duration::from_secs(5);

/// Known Curve25519 low-order / small-subgroup points (RFC 7748 + order-8 torsion points).
/// Public keys matching any of these MUST be rejected.
const CURVE25519_LOW_ORDER_POINTS: &[[u8; 32]] = &[
    [0; 32],
    [
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ],
    [
        0xe0, 0xeb, 0x7a, 0x7c, 0x3b, 0x41, 0xb8, 0xae,
        0x16, 0x56, 0xe3, 0xfa, 0xf1, 0x9f, 0xc4, 0x6a,
        0xda, 0x09, 0x8d, 0xeb, 0x9c, 0x32, 0xb1, 0xfd,
        0x86, 0x62, 0x05, 0x16, 0x5f, 0x49, 0xb8, 0x00,
    ],
    [
        0x5f, 0x9c, 0x95, 0xbc, 0xa3, 0x50, 0x8c, 0x24,
        0xb1, 0xd0, 0xb1, 0x55, 0x9c, 0x83, 0xef, 0x5b,
        0x04, 0x44, 0x5c, 0xc4, 0x58, 0x1c, 0x8e, 0x86,
        0xd8, 0x22, 0x4e, 0xdd, 0xd0, 0x9f, 0x11, 0x57,
    ],
    [
        0xec, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f,
    ],
    [
        0xed, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f,
    ],
    [
        0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f,
    ],
];

#[derive(Clone)]
pub struct VpnExitConfig {
    pub enabled: bool,
    pub free_preview: bool,
    pub access_token: Option<String>,
    pub region: String,
    pub endpoint: Option<String>,
    pub wg_pubkey: Option<String>,
    pub wg_interface: String,
    pub wg_bin: String,
    pub wg_manage: bool,
    pub xrpl_address: Option<String>,
    pub price_drops_per_gb: u64,
    pub dns: String,
    pub dns_clean: String,
    pub pq_psk: bool,
    pub multi_hop_entry: Option<String>,
    pub max_sessions: usize,
    pub session_ttl_secs: u64,
}

impl std::fmt::Debug for VpnExitConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VpnExitConfig")
            .field("enabled", &self.enabled)
            .field("free_preview", &self.free_preview)
            .field("access_token", &self.access_token.as_ref().map(|_| "<redacted>"))
            .field("region", &self.region)
            .field("endpoint", &self.endpoint)
            .field("wg_pubkey", &self.wg_pubkey)
            .field("wg_interface", &self.wg_interface)
            .field("wg_bin", &self.wg_bin)
            .field("wg_manage", &self.wg_manage)
            .field("xrpl_address", &self.xrpl_address)
            .field("price_drops_per_gb", &self.price_drops_per_gb)
            .field("dns", &self.dns)
            .field("pq_psk", &self.pq_psk)
            .field("multi_hop_entry", &self.multi_hop_entry)
            .field("max_sessions", &self.max_sessions)
            .field("session_ttl_secs", &self.session_ttl_secs)
            .finish()
    }
}

impl Default for VpnExitConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            free_preview: false,
            access_token: None,
            region: "unknown".to_string(),
            endpoint: None,
            wg_pubkey: None,
            wg_interface: "wg0".to_string(),
            wg_bin: "/usr/bin/wg".to_string(),
            wg_manage: false,
            xrpl_address: None,
            price_drops_per_gb: DEFAULT_VPN_PRICE_DROPS_PER_GB,
            dns: "10.66.0.1".to_string(),
            dns_clean: "1.1.1.1".to_string(),
            pq_psk: true,
            multi_hop_entry: None,
            max_sessions: DEFAULT_VPN_MAX_SESSIONS,
            session_ttl_secs: DEFAULT_VPN_SESSION_TTL_SECS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStatus {
    Provisioning,
    Active,
    Revoking,
    RemovalFailed,
}

#[derive(Clone)]
pub struct VpnSession {
    pub session_id: String,
    pub client_wg_pubkey: String,
    pub assigned_ip: Ipv4Addr,
    /// SHA-256 digest of the 256-bit Bearer management capability (never store plaintext).
    pub mgmt_token_hash: [u8; 32],
    pub status: SessionStatus,
    pub created_at: Instant,
    pub expires_at: Instant,
    pub expires_at_unix: u64,
}

impl std::fmt::Debug for VpnSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VpnSession")
            .field("session_id", &self.session_id)
            .field("assigned_ip", &self.assigned_ip)
            .field("status", &self.status)
            .field("expires_at_unix", &self.expires_at_unix)
            .finish()
    }
}

pub struct VpnExitState {
    pub config: VpnExitConfig,
    sessions: Mutex<HashMap<String, VpnSession>>,
    pubkey_index: Mutex<HashMap<String, String>>,
    next_host_offset: Mutex<u16>,
    per_ip_recent: Mutex<HashMap<IpAddr, (Instant, u32)>>,
    wg_sem: Semaphore,
}

#[derive(Debug, Serialize)]
pub struct VpnInfoResponse {
    pub enabled: bool,
    pub mode: &'static str,
    pub admission_mode: &'static str,
    pub region: String,
    pub endpoint: Option<String>,
    pub wg_pubkey: Option<String>,
    pub xrpl_address: Option<String>,
    pub price_drops_per_gb: u64,
    pub dns: String,
    pub pq_psk: bool,
    pub multi_hop_entry: Option<String>,
    pub wg_managed: bool,
    pub active_sessions: usize,
    pub pending_removals: usize,
    pub max_sessions: usize,
    pub session_ttl_secs: u64,
    pub validated_ledger_seq: u64,
    pub features: Vec<&'static str>,
}

#[derive(Debug, Deserialize)]
pub struct CreateSessionRequest {
    pub client_wg_pubkey: String,
    #[serde(default = "default_true")]
    pub dns_adblock: bool,
    #[serde(default = "default_true")]
    pub full_tunnel_ipv6: bool,
    #[serde(default = "default_true")]
    pub pq_psk: bool,
    #[serde(default)]
    pub split_lan: bool,
}

fn default_true() -> bool {
    true
}

/// Structured WireGuard session response. Never includes raw server-generated `.conf` text
/// so browsers always construct configurations locally from strictly validated typed fields.
#[derive(Serialize)]
pub struct CreateSessionResponse {
    pub session_id: String,
    /// 256-bit Bearer capability required for renewal or DELETE /vpn/session/:id.
    pub management_token: String,
    pub assigned_ip: String,
    pub server_wg_pubkey: String,
    pub endpoint: String,
    pub dns: String,
    pub preshared_key: Option<String>,
    pub expires_at_unix: u64,
    pub wg_provisioned: bool,
}

impl std::fmt::Debug for CreateSessionResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreateSessionResponse")
            .field("session_id", &self.session_id)
            .field("management_token", &"<redacted>")
            .field("assigned_ip", &self.assigned_ip)
            .field("endpoint", &self.endpoint)
            .field("preshared_key", &self.preshared_key.as_ref().map(|_| "<redacted>"))
            .field("wg_provisioned", &self.wg_provisioned)
            .finish()
    }
}

#[derive(Debug, Serialize)]
pub struct VpnErrorResponse {
    pub code: &'static str,
    pub error: String,
}

impl VpnExitState {
    pub fn new(config: VpnExitConfig) -> Self {
        Self {
            config,
            sessions: Mutex::new(HashMap::new()),
            pubkey_index: Mutex::new(HashMap::new()),
            next_host_offset: Mutex::new(2), // 10.66.0.1 reserved for exit gateway/DNS
            per_ip_recent: Mutex::new(HashMap::new()),
            wg_sem: Semaphore::new(4),
        }
    }

    /// Strictly read-only status summary (never mutates session state or triggers reaping).
    pub fn info(&self, validated_ledger_seq: u64) -> VpnInfoResponse {
        let (active, pending) = self
            .sessions
            .lock()
            .map(|m| {
                let a = m.values().filter(|s| s.status == SessionStatus::Active).count();
                let p = m
                    .values()
                    .filter(|s| matches!(s.status, SessionStatus::Revoking | SessionStatus::RemovalFailed))
                    .count();
                (a, p)
            })
            .unwrap_or((0, 0));

        if !self.config.enabled {
            return VpnInfoResponse {
                enabled: false,
                mode: "xrpl-relay-only",
                admission_mode: "disabled",
                region: self.config.region.clone(),
                endpoint: None,
                wg_pubkey: None,
                xrpl_address: None,
                price_drops_per_gb: self.config.price_drops_per_gb,
                dns: self.config.dns.clone(),
                pq_psk: self.config.pq_psk,
                multi_hop_entry: None,
                wg_managed: false,
                active_sessions: 0,
                pending_removals: 0,
                max_sessions: 0,
                session_ttl_secs: self.config.session_ttl_secs,
                validated_ledger_seq,
                features: vec!["xrpl-relay"],
            };
        }

        let admission_mode = if self.config.access_token.is_some() {
            "bearer-token"
        } else if self.config.free_preview {
            "free-preview"
        } else {
            "closed-unconfigured"
        };

        let mut features = vec!["wireguard", "ram-only", "dns-adblock", "full-tunnel-ipv6"];
        if self.config.pq_psk {
            features.push("pq-psk");
        }
        if self.config.multi_hop_entry.is_some() {
            features.push("multi-hop");
        }

        VpnInfoResponse {
            enabled: true,
            mode: "challenger-shield-exit",
            admission_mode,
            region: self.config.region.clone(),
            endpoint: self.config.endpoint.clone(),
            wg_pubkey: self.config.wg_pubkey.clone(),
            xrpl_address: self.config.xrpl_address.clone(),
            price_drops_per_gb: self.config.price_drops_per_gb,
            dns: self.config.dns.clone(),
            pq_psk: self.config.pq_psk,
            multi_hop_entry: self.config.multi_hop_entry.clone(),
            wg_managed: self.config.wg_manage,
            active_sessions: active,
            pending_removals: pending,
            max_sessions: self.config.max_sessions,
            session_ttl_secs: self.config.session_ttl_secs,
            validated_ledger_seq,
            features,
        }
    }

    /// Bounded per-IP rate limiter: max 10 requests per 60s, hard cap on tracked IPs.
    fn check_rate_limit(&self, peer_ip: IpAddr) -> Result<(), (u16, &'static str, String)> {
        let now = Instant::now();
        let mut map = self
            .per_ip_recent
            .lock()
            .map_err(|_| (500, "INTERNAL_ERROR", "rate limiter unavailable".to_string()))?;
        if map.len() >= MAX_RATE_LIMIT_ENTRIES && !map.contains_key(&peer_ip) {
            map.retain(|_, (ts, _)| now.duration_since(*ts) < Duration::from_secs(60));
            if map.len() >= MAX_RATE_LIMIT_ENTRIES {
                return Err((
                    429,
                    "RATE_LIMITED",
                    "global admission rate limit table full; retry shortly".to_string(),
                ));
            }
        }
        let entry = map.entry(peer_ip).or_insert((now, 0));
        if now.duration_since(entry.0) >= Duration::from_secs(60) {
            *entry = (now, 1);
            return Ok(());
        }
        if entry.1 >= 10 {
            return Err((
                429,
                "RATE_LIMITED",
                "rate limit exceeded: max 10 VPN session requests per minute".to_string(),
            ));
        }
        entry.1 += 1;
        Ok(())
    }

    /// Authoritative async lifecycle reaper: transitions expired Active sessions to Revoking,
    /// removes their WireGuard peer (if `wg_manage` is enabled), and releases IP/ownership
    /// records ONLY after confirmed removal. Failed removals stay in RemovalFailed for retry.
    pub async fn reap_expired(&self) -> (usize, usize) {
        let now = Instant::now();
        let candidates: Vec<(String, String)> = {
            let mut sessions = match self.sessions.lock() {
                Ok(g) => g,
                Err(_) => return (0, 0),
            };
            let mut list = Vec::new();
            for sess in sessions.values_mut() {
                let due = (sess.status == SessionStatus::Active && now >= sess.expires_at)
                    || sess.status == SessionStatus::RemovalFailed;
                if due {
                    sess.status = SessionStatus::Revoking;
                    list.push((sess.session_id.clone(), sess.client_wg_pubkey.clone()));
                }
            }
            list
        };

        let mut removed = 0usize;
        let mut failed = 0usize;
        for (sid, pubkey) in candidates {
            let wg_ok = if self.config.wg_manage {
                let _permit = self.wg_sem.acquire().await;
                self.wg_remove_peer(&pubkey).await.is_ok()
            } else {
                true
            };

            if let Ok(mut sessions) = self.sessions.lock() {
                if wg_ok {
                    if let Some(sess) = sessions.remove(&sid) {
                        if let Ok(mut idx) = self.pubkey_index.lock() {
                            if idx.get(&sess.client_wg_pubkey).map(String::as_str) == Some(sid.as_str()) {
                                idx.remove(&sess.client_wg_pubkey);
                            }
                        }
                        removed += 1;
                    }
                } else if let Some(sess) = sessions.get_mut(&sid) {
                    sess.status = SessionStatus::RemovalFailed;
                    failed += 1;
                }
            }
        }
        (removed, failed)
    }

    pub async fn create_session(
        &self,
        peer_ip: IpAddr,
        bearer_token: Option<&str>,
        req: CreateSessionRequest,
    ) -> Result<CreateSessionResponse, (u16, &'static str, String)> {
        if !self.config.enabled {
            return Err((
                404,
                "VPN_DISABLED",
                "VPN exit mode is disabled on this node".to_string(),
            ));
        }

        // Fail-closed admission control: require either --vpn-access-token or explicit --vpn-free-preview.
        if let Some(ref expected) = self.config.access_token {
            let supplied = bearer_token.unwrap_or("");
            // Renewal may supply a session management token; check access_token first, else verify renewal below.
            let is_access_ok = ct_eq_bytes(supplied.as_bytes(), expected.as_bytes());
            if !is_access_ok {
                // Allow through ONLY if it matches an existing session's management token for this pubkey.
                let renewal_ok = self.verify_renewal_token(req.client_wg_pubkey.trim(), supplied);
                if !renewal_ok {
                    return Err((
                        401,
                        "UNAUTHORIZED",
                        "valid Bearer admission or session management token required".to_string(),
                    ));
                }
            }
        } else if !self.config.free_preview {
            return Err((
                503,
                "ADMISSION_UNCONFIGURED",
                "exit node requires --vpn-access-token or explicit --vpn-free-preview".to_string(),
            ));
        }

        self.check_rate_limit(peer_ip)?;

        let client_pubkey = req.client_wg_pubkey.trim().to_string();
        if !is_valid_wg_pubkey_b64(&client_pubkey) {
            return Err((
                400,
                "INVALID_WG_PUBKEY",
                "invalid client_wg_pubkey: expected canonical 44-char base64 non-low-order Curve25519 key"
                    .to_string(),
            ));
        }

        let server_pubkey = self.config.wg_pubkey.clone().ok_or_else(|| {
            (
                503,
                "EXIT_UNCONFIGURED",
                "exit node missing --vpn-wg-pubkey configuration".to_string(),
            )
        })?;
        let endpoint = self.config.endpoint.clone().ok_or_else(|| {
            (
                503,
                "EXIT_UNCONFIGURED",
                "exit node missing --vpn-endpoint configuration".to_string(),
            )
        })?;

        let ttl = Duration::from_secs(self.config.session_ttl_secs.max(60));
        let now = Instant::now();
        let expires_at = now + ttl;
        let expires_at_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            + ttl.as_secs();

        let (new_mgmt_token, new_mgmt_hash) = generate_management_token();
        let new_session_id = generate_session_id();

        // Phase 1: Reserve slot/IP atomically before invoking WireGuard.
        let (assigned_ip, replaced_session): (Ipv4Addr, Option<VpnSession>) = {
            let mut sessions = self
                .sessions
                .lock()
                .map_err(|_| (500, "INTERNAL_ERROR", "session store lock error".to_string()))?;
            let mut pubkey_idx = self
                .pubkey_index
                .lock()
                .map_err(|_| (500, "INTERNAL_ERROR", "pubkey index lock error".to_string()))?;

            if let Some(existing_id) = pubkey_idx.get(&client_pubkey).cloned() {
                let existing = sessions.get(&existing_id).cloned().ok_or_else(|| {
                    (500, "INTERNAL_ERROR", "inconsistent session index".to_string())
                })?;
                if existing.status != SessionStatus::Active {
                    return Err((
                        409,
                        "SESSION_BUSY",
                        "peer session is currently transitioning; retry shortly".to_string(),
                    ));
                }
                // Explicit ownership check: renewing an existing pubkey requires its Bearer management token.
                let supplied = bearer_token.unwrap_or("");
                if !verify_token_hash(supplied, &existing.mgmt_token_hash) {
                    return Err((
                        409,
                        "PUBKEY_ALREADY_ACTIVE",
                        "client_wg_pubkey already has an active session; supply its Bearer management_token to renew"
                            .to_string(),
                    ));
                }
                let ip = existing.assigned_ip;
                sessions.remove(&existing_id);
                sessions.insert(
                    new_session_id.clone(),
                    VpnSession {
                        session_id: new_session_id.clone(),
                        client_wg_pubkey: client_pubkey.clone(),
                        assigned_ip: ip,
                        mgmt_token_hash: new_mgmt_hash,
                        status: SessionStatus::Provisioning,
                        created_at: now,
                        expires_at,
                        expires_at_unix,
                    },
                );
                pubkey_idx.insert(client_pubkey.clone(), new_session_id.clone());
                (ip, Some(existing))
            } else {
                if sessions.len() >= self.config.max_sessions {
                    return Err((
                        503,
                        "EXIT_AT_CAPACITY",
                        "exit node at max VPN session capacity; try another region".to_string(),
                    ));
                }
                let ip = self.allocate_ip(&sessions)?;
                sessions.insert(
                    new_session_id.clone(),
                    VpnSession {
                        session_id: new_session_id.clone(),
                        client_wg_pubkey: client_pubkey.clone(),
                        assigned_ip: ip,
                        mgmt_token_hash: new_mgmt_hash,
                        status: SessionStatus::Provisioning,
                        created_at: now,
                        expires_at,
                        expires_at_unix,
                    },
                );
                pubkey_idx.insert(client_pubkey.clone(), new_session_id.clone());
                (ip, None)
            }
        };

        // Generate per-session PQ PSK in a zeroized stack buffer (never stored in VpnSession).
        let mut psk_raw = [0u8; 32];
        let psk_b64 = if self.config.pq_psk && req.pq_psk {
            rand::rngs::OsRng.fill_bytes(&mut psk_raw);
            let encoded = b64_encode(&psk_raw);
            zeroize_bytes(&mut psk_raw);
            Some(encoded)
        } else {
            None
        };

        // Phase 2: Provision WireGuard peer (bounded concurrency + timeout).
        let mut wg_provisioned = false;
        if self.config.wg_manage {
            let _permit = self
                .wg_sem
                .acquire()
                .await
                .map_err(|_| (503, "WG_BUSY", "WireGuard semaphore closed".to_string()))?;
            if let Err(err) = self
                .wg_add_peer(&client_pubkey, assigned_ip, psk_b64.as_deref())
                .await
            {
                tracing::warn!(session_id = %new_session_id, error = %err, "wg set peer failed; rolling back reservation");
                // Roll back reservation atomically.
                if let Ok(mut sessions) = self.sessions.lock() {
                    sessions.remove(&new_session_id);
                    if let Ok(mut idx) = self.pubkey_index.lock() {
                        if let Some(prev) = replaced_session {
                            idx.insert(prev.client_wg_pubkey.clone(), prev.session_id.clone());
                            sessions.insert(prev.session_id.clone(), prev);
                        } else {
                            idx.remove(&client_pubkey);
                        }
                    }
                }
                return Err((
                    500,
                    "WG_PROVISION_FAILED",
                    "failed to provision WireGuard peer on exit interface".to_string(),
                ));
            }
            wg_provisioned = true;
        }

        // Phase 3: Commit Active state only after WireGuard confirms success.
        if let Ok(mut sessions) = self.sessions.lock() {
            if let Some(sess) = sessions.get_mut(&new_session_id) {
                sess.status = SessionStatus::Active;
            }
        }

        let dns = if req.dns_adblock {
            self.config.dns.clone()
        } else {
            self.config.dns_clean.clone()
        };

        Ok(CreateSessionResponse {
            session_id: new_session_id,
            management_token: new_mgmt_token,
            assigned_ip: format!("{assigned_ip}/32"),
            server_wg_pubkey: server_pubkey,
            endpoint,
            dns,
            preshared_key: psk_b64,
            expires_at_unix,
            wg_provisioned,
        })
    }

    pub async fn revoke_session(
        &self,
        session_id: &str,
        bearer_token: Option<&str>,
    ) -> Result<bool, (u16, &'static str, String)> {
        let supplied = bearer_token.unwrap_or("");
        if supplied.is_empty() {
            return Err((
                401,
                "UNAUTHORIZED",
                "Authorization: Bearer <management_token> required".to_string(),
            ));
        }

        let target_pubkey = {
            let mut sessions = self
                .sessions
                .lock()
                .map_err(|_| (500, "INTERNAL_ERROR", "session store lock error".to_string()))?;
            let Some(sess) = sessions.get_mut(session_id) else {
                return Ok(false);
            };
            if !verify_token_hash(supplied, &sess.mgmt_token_hash) {
                return Err((
                    403,
                    "FORBIDDEN",
                    "invalid management_token for this session".to_string(),
                ));
            }
            if sess.status == SessionStatus::Provisioning {
                return Err((
                    409,
                    "SESSION_BUSY",
                    "session is still provisioning; retry shortly".to_string(),
                ));
            }
            sess.status = SessionStatus::Revoking;
            sess.client_wg_pubkey.clone()
        };

        if self.config.wg_manage {
            let _permit = self
                .wg_sem
                .acquire()
                .await
                .map_err(|_| (503, "WG_BUSY", "WireGuard semaphore closed".to_string()))?;
            if let Err(err) = self.wg_remove_peer(&target_pubkey).await {
                tracing::warn!(session_id = %session_id, error = %err, "wg remove peer failed; marking RemovalFailed for retry");
                if let Ok(mut sessions) = self.sessions.lock() {
                    if let Some(sess) = sessions.get_mut(session_id) {
                        sess.status = SessionStatus::RemovalFailed;
                    }
                }
                return Err((
                    500,
                    "WG_REVOKE_FAILED",
                    "failed to remove WireGuard peer; scheduled for background retry".to_string(),
                ));
            }
        }

        // Release IP and ownership only after confirmed removal.
        if let Ok(mut sessions) = self.sessions.lock() {
            if let Some(sess) = sessions.remove(session_id) {
                if let Ok(mut idx) = self.pubkey_index.lock() {
                    if idx.get(&sess.client_wg_pubkey).map(String::as_str) == Some(session_id) {
                        idx.remove(&sess.client_wg_pubkey);
                    }
                }
            }
        }
        Ok(true)
    }

    fn verify_renewal_token(&self, client_pubkey: &str, supplied: &str) -> bool {
        if supplied.is_empty() {
            return false;
        }
        let Ok(idx) = self.pubkey_index.lock() else {
            return false;
        };
        let Some(sid) = idx.get(client_pubkey) else {
            return false;
        };
        let Ok(sessions) = self.sessions.lock() else {
            return false;
        };
        sessions
            .get(sid)
            .map(|s| verify_token_hash(supplied, &s.mgmt_token_hash))
            .unwrap_or(false)
    }

    fn allocate_ip(
        &self,
        sessions: &HashMap<String, VpnSession>,
    ) -> Result<Ipv4Addr, (u16, &'static str, String)> {
        let mut cursor = self
            .next_host_offset
            .lock()
            .map_err(|_| (500, "INTERNAL_ERROR", "IP pool lock error".to_string()))?;
        for _ in 0..65000 {
            let offset = *cursor;
            *cursor = if offset >= 65530 { 2 } else { offset + 1 };
            let candidate = Ipv4Addr::new(10, 66, (offset >> 8) as u8, (offset & 0xff) as u8);
            if candidate.octets()[3] == 0 || candidate.octets()[3] == 255 {
                continue;
            }
            if !sessions.values().any(|s| s.assigned_ip == candidate) {
                return Ok(candidate);
            }
        }
        Err((503, "POOL_EXHAUSTED", "VPN IP address pool exhausted".to_string()))
    }

    async fn wg_add_peer(
        &self,
        client_pubkey: &str,
        assigned_ip: Ipv4Addr,
        psk: Option<&str>,
    ) -> Result<(), String> {
        let allowed = format!("{assigned_ip}/32");
        let fut = async {
            if let Some(psk_val) = psk {
                let mut child = Command::new(&self.config.wg_bin)
                    .args([
                        "set",
                        &self.config.wg_interface,
                        "peer",
                        client_pubkey,
                        "preshared-key",
                        "/dev/stdin",
                        "allowed-ips",
                        &allowed,
                    ])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|e| format!("spawn wg failed: {e}"))?;
                if let Some(mut stdin) = child.stdin.take() {
                    stdin
                        .write_all(psk_val.as_bytes())
                        .await
                        .map_err(|e| format!("write psk failed: {e}"))?;
                    stdin
                        .write_all(b"\n")
                        .await
                        .map_err(|e| format!("write psk newline failed: {e}"))?;
                }
                let out = child
                    .wait_with_output()
                    .await
                    .map_err(|e| format!("wait wg failed: {e}"))?;
                if !out.status.success() {
                    return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
                }
            } else {
                // Explicitly clear any prior PSK using `/dev/null` per wg(8).
                let out = Command::new(&self.config.wg_bin)
                    .args([
                        "set",
                        &self.config.wg_interface,
                        "peer",
                        client_pubkey,
                        "preshared-key",
                        "/dev/null",
                        "allowed-ips",
                        &allowed,
                    ])
                    .output()
                    .await
                    .map_err(|e| format!("exec wg failed: {e}"))?;
                if !out.status.success() {
                    return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
                }
            }
            Ok(())
        };

        tokio::time::timeout(WG_CMD_TIMEOUT, fut)
            .await
            .map_err(|_| "wg set peer timed out".to_string())?
    }

    async fn wg_remove_peer(&self, client_pubkey: &str) -> Result<(), String> {
        let fut = async {
            let out = Command::new(&self.config.wg_bin)
                .args([
                    "set",
                    &self.config.wg_interface,
                    "peer",
                    client_pubkey,
                    "remove",
                ])
                .output()
                .await
                .map_err(|e| format!("exec wg remove failed: {e}"))?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
            }
            Ok(())
        };

        tokio::time::timeout(WG_CMD_TIMEOUT, fut)
            .await
            .map_err(|_| "wg remove peer timed out".to_string())?
    }
}

/// Validates a Linux WireGuard interface name (1..=15 ASCII chars, starts with alphanumeric).
pub fn is_valid_wg_interface(s: &str) -> bool {
    let bytes = s.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 15
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Strictly validates a canonical 44-char Base64 WireGuard Curve25519 public key:
/// - Exact canonical Base64 decoding to 32 bytes (re-encode matches input byte-for-byte)
/// - Rejects all-zero and known Curve25519 low-order / small-subgroup points.
pub fn is_valid_wg_pubkey_b64(s: &str) -> bool {
    let Some(decoded) = b64_decode_32_canonical(s) else {
        return false;
    };
    !CURVE25519_LOW_ORDER_POINTS.iter().any(|bad| ct_eq_bytes(&decoded, bad))
}

fn generate_management_token() -> (String, [u8; 32]) {
    let mut raw = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut raw);
    let token = hex::encode(raw);
    zeroize_bytes(&mut raw);
    let digest = sha256_bytes(token.as_bytes());
    (token, digest)
}

fn verify_token_hash(supplied: &str, expected_hash: &[u8; 32]) -> bool {
    if supplied.is_empty() {
        return false;
    }
    let got = sha256_bytes(supplied.as_bytes());
    ct_eq_bytes(&got, expected_hash)
}

fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let out = hasher.finalize();
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&out);
    arr
}

fn ct_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn zeroize_bytes(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        *b = 0;
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

fn generate_session_id() -> String {
    let mut raw = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut raw);
    let id = hex::encode(raw);
    zeroize_bytes(&mut raw);
    id
}

fn b64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i] as u32;
        let b1 = if i + 1 < input.len() { input[i + 1] as u32 } else { 0 };
        let b2 = if i + 2 < input.len() { input[i + 2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if i + 1 < input.len() {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < input.len() {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

fn b64_val(c: u8) -> Option<u32> {
    match c {
        b'A'..=b'Z' => Some((c - b'A') as u32),
        b'a'..=b'z' => Some((c - b'a' + 26) as u32),
        b'0'..=b'9' => Some((c - b'0' + 52) as u32),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn b64_decode_32_canonical(s: &str) -> Option<[u8; 32]> {
    let bytes = s.as_bytes();
    if bytes.len() != 44 || bytes[43] != b'=' {
        return None;
    }
    let mut out = [0u8; 32];
    let mut oi = 0usize;
    let mut i = 0usize;
    while i < 40 {
        let v0 = b64_val(bytes[i])?;
        let v1 = b64_val(bytes[i + 1])?;
        let v2 = b64_val(bytes[i + 2])?;
        let v3 = b64_val(bytes[i + 3])?;
        let triple = (v0 << 18) | (v1 << 12) | (v2 << 6) | v3;
        out[oi] = ((triple >> 16) & 0xff) as u8;
        out[oi + 1] = ((triple >> 8) & 0xff) as u8;
        out[oi + 2] = (triple & 0xff) as u8;
        oi += 3;
        i += 4;
    }
    // Final 4 chars: 3 data chars + '=' -> 2 bytes, last 2 bits MUST be zero (canonical).
    let v0 = b64_val(bytes[40])?;
    let v1 = b64_val(bytes[41])?;
    let v2 = b64_val(bytes[42])?;
    if (v2 & 0x03) != 0 {
        return None;
    }
    let triple = (v0 << 18) | (v1 << 12) | (v2 << 6);
    out[30] = ((triple >> 16) & 0xff) as u8;
    out[31] = ((triple >> 8) & 0xff) as u8;

    // Canonical re-encode check
    if b64_encode(&out) != s {
        return None;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn random_valid_pubkey() -> String {
        let mut raw = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut raw);
        raw[0] |= 2; // ensure not low-order
        b64_encode(&raw)
    }

    #[test]
    fn disabled_by_default_reports_xrpl_relay_only() {
        let state = VpnExitState::new(VpnExitConfig::default());
        let info = state.info(109_000_000);
        assert!(!info.enabled);
        assert_eq!(info.mode, "xrpl-relay-only");
        assert_eq!(info.admission_mode, "disabled");
    }

    #[test]
    fn wg_pubkey_validation_rejects_low_order_and_non_canonical_b64() {
        let valid = random_valid_pubkey();
        assert!(is_valid_wg_pubkey_b64(&valid));

        // All-zero key MUST be rejected
        let all_zero = b64_encode(&[0u8; 32]);
        assert!(!is_valid_wg_pubkey_b64(&all_zero));

        // Low-order point [1, 0, ...] MUST be rejected
        let mut one = [0u8; 32];
        one[0] = 1;
        assert!(!is_valid_wg_pubkey_b64(&b64_encode(&one)));

        // Non-canonical trailing bits MUST be rejected
        let mut non_canon = valid.into_bytes();
        non_canon[42] = b'B'; // sets low bit
        let non_canon_str = String::from_utf8(non_canon).unwrap();
        assert!(!is_valid_wg_pubkey_b64(&non_canon_str));
    }

    #[test]
    fn wg_interface_rejects_leading_hyphen() {
        assert!(is_valid_wg_interface("wg0"));
        assert!(is_valid_wg_interface("wg-shield_1"));
        assert!(!is_valid_wg_interface("-wg0"));
        assert!(!is_valid_wg_interface(""));
        assert!(!is_valid_wg_interface("waytoolonginterfacename"));
    }

    #[tokio::test]
    async fn session_ownership_renewal_and_revocation_enforced() {
        let cfg = VpnExitConfig {
            enabled: true,
            free_preview: true,
            region: "eu-ch".to_string(),
            endpoint: Some("vpn-ch.challenger.sh:51820".to_string()),
            wg_pubkey: Some(random_valid_pubkey()),
            xrpl_address: Some("rHb9CJAWyB4rj91VRWn96DkukG4bwdtyTh".to_string()),
            ..VpnExitConfig::default()
        };
        let state = VpnExitState::new(cfg);
        let client_key = random_valid_pubkey();
        let peer_ip: IpAddr = "203.0.113.10".parse().unwrap();

        let resp = state
            .create_session(
                peer_ip,
                None,
                CreateSessionRequest {
                    client_wg_pubkey: client_key.clone(),
                    dns_adblock: true,
                    full_tunnel_ipv6: true,
                    pq_psk: true,
                    split_lan: false,
                },
            )
            .await
            .expect("session created");

        assert!(resp.assigned_ip.starts_with("10.66."));
        assert!(resp.preshared_key.is_some());
        assert_eq!(resp.management_token.len(), 64);
        assert_eq!(state.info(1).active_sessions, 1);

        // Unauthenticated hijack/renewal of same pubkey MUST fail with 409
        let hijack = state
            .create_session(
                peer_ip,
                None,
                CreateSessionRequest {
                    client_wg_pubkey: client_key.clone(),
                    dns_adblock: true,
                    full_tunnel_ipv6: true,
                    pq_psk: true,
                    split_lan: false,
                },
            )
            .await;
        assert_eq!(hijack.unwrap_err().0, 409);

        // Unauthenticated revocation MUST fail with 401
        let bad_del = state.revoke_session(&resp.session_id, None).await;
        assert_eq!(bad_del.unwrap_err().0, 401);

        // Wrong token revocation MUST fail with 403
        let wrong_del = state.revoke_session(&resp.session_id, Some("deadbeef")).await;
        assert_eq!(wrong_del.unwrap_err().0, 403);

        // Valid Bearer renewal succeeds and rotates token
        let renewed = state
            .create_session(
                peer_ip,
                Some(&resp.management_token),
                CreateSessionRequest {
                    client_wg_pubkey: client_key,
                    dns_adblock: true,
                    full_tunnel_ipv6: true,
                    pq_psk: true,
                    split_lan: false,
                },
            )
            .await
            .expect("renewal succeeded");
        assert_eq!(renewed.assigned_ip, resp.assigned_ip);
        assert_ne!(renewed.management_token, resp.management_token);

        // Revoking with rotated token succeeds
        let revoked = state
            .revoke_session(&renewed.session_id, Some(&renewed.management_token))
            .await
            .unwrap();
        assert!(revoked);
        assert_eq!(state.info(1).active_sessions, 0);
    }

    #[tokio::test]
    async fn closed_admission_rejects_without_free_preview_or_token() {
        let cfg = VpnExitConfig {
            enabled: true,
            free_preview: false,
            access_token: None,
            endpoint: Some("vpn-ch.challenger.sh:51820".to_string()),
            wg_pubkey: Some(random_valid_pubkey()),
            ..VpnExitConfig::default()
        };
        let state = VpnExitState::new(cfg);
        let res = state
            .create_session(
                "203.0.113.10".parse().unwrap(),
                None,
                CreateSessionRequest {
                    client_wg_pubkey: random_valid_pubkey(),
                    dns_adblock: true,
                    full_tunnel_ipv6: true,
                    pq_psk: true,
                    split_lan: false,
                },
            )
            .await;
        assert_eq!(res.unwrap_err().0, 503);
    }
}
