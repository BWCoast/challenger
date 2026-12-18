# Joining Challenger Alphanet

> **Notice (Paused):** Challenger Alphanet (`NetworkID: 21339`) is currently paused in replacement of dedicated hubs on XRPL Mainnet (`hub.challenger.sh:51235`) to help strengthen the core network. The observer instructions below are preserved for reference when Alphanet is re-enabled.

Challenger Alphanet is a public XRPL test network (`NetworkID: 21339`) run by this project: four `challenger` validators and one `rippled` validator. This guide connects a `challenger` node to it as an **observer**: the node follows the network and serves RPC, but does not validate.

It is not Mainnet, and it is not the Challenger Mesh (`wss://mesh.lukejudges.com/`, a Mainnet RPC service). Test XRP from the faucet has no value.

## Before you start

- The validator list is published as plain JSON at <https://vl.alphanet.lukejudges.com/>. It is not a signed validator list, so `[validator_list_sites]` cannot use it. Copy the keys into a static `[validators]` section (below), and update them by hand if the list changes.
- The quorum is 4 of 5. The network has no fault margin: if one validator stops, ledgers stop validating until it returns. An observer cannot cause or prevent this.
- An observer needs no keys. Do not add `[validation_seed]` or `[validator_token]`: either one makes the node propose and sign validations. Without them it uses a random node identity that is not written to disk.

## 1. Build

```bash
cargo build --release --locked -p xrpl-validator
```

The binary is `target/release/challenger`. The workspace needs Rust 1.89 or later. A 2 vCPU / 8 GB machine builds it in about 7 minutes.

## 2. Get a starting ledger

The node syncs from one recent validated ledger hash. Take it from the public RPC:

```bash
curl -s https://alphanet.lukejudges.com/rpc \
  -d '{"method":"ledger","params":[{"ledger_index":"validated"}]}' \
  | jq -r .result.ledger_hash
```

## 3. Write `xrpld.cfg`

Replace `/srv/challenger` with your data directory and `<HASH>` with the hash from step 2.

```ini
[server]
port_rpc_admin_local
port_peer

[port_rpc_admin_local]
port = 5005
ip = 127.0.0.1
admin = 127.0.0.1
protocol = http

[port_peer]
port = 51235
ip = 0.0.0.0
protocol = peer

[peer_tls]
tls

[node_db]
type=bonneville
path=/srv/challenger/db
online_delete=2048

[debug_logfile]
/srv/challenger/debug.log

[network_id]
21339

[bootstrap_ledger]
<HASH>

[ips_fixed]
46.224.12.107 51235
5.222.74.88 51235
87.99.136.108 51235
5.78.202.77 51235
5.223.48.157 51235

[validators]
n9JoXqQRQrpzS1R9RYbdjJ6RCfmBbvvKoCXgnzzEjF6qRNWappHA
n9Juz4mw6dZ59mDMehySmNLK4gwG8ENTUmYG5esLnJMVzxtdoDUY
n9L8dNKQm4mdpBdABF1ELKo4m5DtL1nFoKZRjfynsy8my7jKXWfK
n9MspW3ZGncj6rsjUk1bYswfwomxcakfrx8ACMsJgfrEgyz6oupz
n9LNskYVh1mNHbsWXrU5LqvdNRVDTfYrqaQdNxneQeoW6LYmk1fM
```

The peers and keys above match <https://vl.alphanet.lukejudges.com/> as of 2026-12-13. All five peers accept TLS 1.3 on port 51235.

The RPC port binds to loopback only. It has no authentication: do not expose it.

The node only dials out, so you do not need to open port 51235 inbound.

## 4. Run

```bash
target/release/challenger --conf /srv/challenger/xrpld.cfg --fg
```

## 5. Check it is following

```bash
curl -s 127.0.0.1:5005/ -d '{"method":"server_info","params":[{}]}' \
  | jq '.result.info | {server_state, peers, complete_ledgers, seq: .validated_ledger.seq, pubkey_validator}'
```

In our test (see [Measuring](#measuring)), the first peer connected within a second and the first ledger was built about 4 seconds after start. You should see:

- `server_state`: `full`
- `peers`: `5`
- `validated_ledger.seq` equal to the public tip, or 1 behind it
- `pubkey_validator`: `none`, which confirms the node is not validating

The node logs each ledger it builds in `debug.log`:

```text
INFO xrpl_validator::node: closed ledger seq=47593 hash=DA7C… tx_set_len=0 … close_ms=0 …
```

Ledgers close about every 2.2 seconds.

## Measuring

Use the timestamps in `debug.log`, written when the node closes a ledger. Two kinds of timestamp do not measure arrival time:

- A ledger's `close_time` is rounded to the close-time resolution (10 s on Alphanet) and must be at least the parent's close time plus 1 s, so it drifts from wall-clock time.
- The WebSocket `ledgerClosed` stream is pushed when the telemetry snapshot refreshes, not when the ledger validates.

To compare locations, sync clocks (for example with chrony) and compare when each node first logs the same `seq`.

Observed on 2026-12-13 with commit `ffdba01`, from Google Cloud `us-east4` and `asia-southeast1` observers:

| | |
|---|---|
| Ledger interval | p50 2.2 s, p99 2.4 s |
| Singapore minus Virginia, same ledger | p50 111 ms, p90 158 ms |
| Ledger hash mismatches between the two observers | 0 of 116 |

Most Alphanet ledgers carry no transactions, so these numbers describe an idle network.
