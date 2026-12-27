# OrbitGuard

**Give your AI agent a wallet with rules, not your keys.**

OrbitGuard is a Soroban smart-contract vault that lets an AI agent pay for
APIs, data, compute, and services on Stellar — inside hard on-chain limits
set by the owner:

- **Per-transaction cap** — no single payment can exceed it
- **Daily cap** — total agent spend per UTC day is bounded
- **Merchant allowlist** — the agent can only pay approved addresses
- **Expiry** — payments stop automatically after a timestamp
- **Instant revoke** — the owner can disable the agent in one transaction
- **Audit trail** — every payment emits an event with amount, merchant, and a
  32-byte memo hash (e.g. hash of the invoice / API request)

The agent holds its own key and signs its own payments, but it can never
move funds outside the policy, and the owner can withdraw the remaining
balance at any time.

Built for **Stellar Hacks: Full Orbit** (DoraHacks) — themes: AI agents +
payments. Prep work started 11 Dec 2026, ahead of the 14–30 Dec submission
window; development continues during the window.

## Live on Stellar testnet

| Item | Value |
| --- | --- |
| Contract ID | `CBGDQKDIYGWWXP5GI3SEKAPIBVLGSB73ZNQZS3RVE5LVLZXNBNOKGFM6` |
| Explorer | https://stellar.expert/explorer/testnet/contract/CBGDQKDIYGWWXP5GI3SEKAPIBVLGSB73ZNQZS3RVE5LVLZXNBNOKGFM6 |
| Token | Native XLM SAC `CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC` |
| Policy | per-tx cap 5 XLM, daily cap 12 XLM, no expiry |
| Owner | `GA4LDLG4AIUT6OWMLQVTV4J4LNUZNZ4FRDGKVSJ6RED356F2NOTDXUVS` |
| Agent | `GAIRTIGQB534JGTWL47FRC3VZCUIG2MGWNKTCYOKR5E7Z35KDGHUIE4V` |
| Merchant (demo) | `GATM3X3HKBTFVERHIWMJY7MM6LYR4PCDOF64IVAW7KIV5LT4OGVLU2SJ` |

### Demo transactions (all successful unless noted)

| Step | Tx hash |
| --- | --- |
| Upload WASM | `e2da52e9b0b9614a63812112b645bf18882c01f06eee1598638056c6f073ee84` |
| Create contract | `8b8778817f4524524b65747b7c6c26497911ab14148db70cccbda61b12345de4` |
| Owner deposits 100 XLM | `ebcae975e562999f624e2df592d66f79b71d90162fa425ae97ca9ab146c1d48a` |
| Owner allowlists merchant | `f34cbd43ac51a8722efe64c8054ef9da0364c850c1eab3fc934ab04d1d0a277b` |
| Agent pays merchant 3 XLM | `824fd21cf1796322a63471c725b4714cadca39a21f01ba6eaa8dba0830568a3a` |
| Agent tries 6 XLM (> cap) | rejected in simulation, no tx submitted |
| Owner revokes agent | `64e7fd2212e44b535a1acb986a888522f14571635c6e83ddc9bc0d13c35484ae` |
| Agent pays while revoked | rejected in simulation, no tx submitted |
| Owner unrevokes | `93849d2819462fa0324756f37cd43594ce11291773bc915c5e12c79ddf4ee65a` |
| Agent pays merchant 2 XLM | `378548c4263ae7baf5cb0d98c1e2a18ae5b7f5286e77b8ca503b884e4b37c631` |
| Owner withdraws 10 XLM | `ed2107a11820e6b138a2c2b9c0d7512db3c8fd6ffe4f66f487510155f65d7b96` |

Final state after the demo: vault balance 85 XLM, spent today 5 XLM,
stats = 5 XLM paid across 2 payments. Full machine-readable record:
[`demo-records.json`](demo-records.json). Static demo page:
[`demo/index.html`](demo/index.html).

## Architecture

```
Owner ──deposit / set_policy / allow_merchant / revoke / withdraw──▶ OrbitGuard vault (Soroban)
Agent ──pay(merchant, amount, memo_hash)──────────────────────────▶        │
                                                              policy checks: revoked?
                                                              expired? allowlisted?
                                                              per-tx cap? daily cap?
                                                              balance?
                                                                           │
Merchant ◀──────────────────── token transfer ─────────────────────────────┘
```

- `contracts/orbit-guard/src/lib.rs` — the Soroban contract (Rust,
  soroban-sdk 29). Works with any SEP-41 token; the demo uses native XLM.
- `contracts/orbit-guard/src/test.rs` — 9 unit tests (happy path, per-tx
  cap, daily cap + next-day reset, allowlist removal, revoke/unrevoke,
  expiry, withdraw, zero amount).
- `scripts/orbitguard_demo.py` — deploys to testnet and runs the full demo
  sequence above via the Python stellar-sdk, writing `demo-records.json`.

## Run it yourself

Prerequisites: Rust 1.84+ with the `wasm32v1-none` target, Stellar CLI,
Python 3.10+.

```sh
# 1. Tests
cargo test -p orbit-guard

# 2. Build the contract WASM
stellar contract build --package orbit-guard

# 3. Create + fund testnet identities (owner, agent, merchant)
stellar keys generate orbit-owner --network testnet --fund
stellar keys generate orbit-agent --network testnet --fund
stellar keys generate orbit-merchant --network testnet --fund

# 4. Deploy + run the live demo (Python SDK; reads the CLI identity files,
#    secrets never printed)
python3 -m venv .venv && .venv/bin/pip install stellar-sdk
.venv/bin/python scripts/orbitguard_demo.py
```

> Note: the demo script deploys a fresh contract each run and records the
> new contract ID + tx hashes in `demo-records.json`. Set `CONTRACT_ID`
> (plus `UPLOAD_TX` / `CREATE_TX`) to resume the demo against an existing
> deployment instead.

## How it maps to the judging criteria

- **Working product (30)** — deployed on Stellar testnet with real
  transactions: deposit, allowlist, two agent payments, two policy
  rejections, revoke/unrevoke, withdraw. 9/9 unit tests pass.
- **Innovation (25)** — agent-native spending guardrails enforced by the
  contract itself, not by trusting the agent or a custodial API key:
  caps + allowlist + expiry + instant revoke + memo-hash audit events.
- **Market fit (25)** — AI agents increasingly need to pay for APIs,
  inference, and data (x402-style flows); owners need bounded, revocable
  budgets. Stellar's fast, cheap payments make per-request agent payments
  practical.
- **Code quality (20)** — small focused contract, typed errors, events on
  every state change, full test coverage of policy branches, reproducible
  deploy/demo script.

## Roadmap (during the submission window)

- Multi-agent policies (per-agent caps on one vault)
- Session keys with scoped merchant + amount + expiry in one grant
- Frontend dashboard (connect wallet, set policy, watch payment events)
- x402-style HTTP 402 payment helper for agent frameworks
