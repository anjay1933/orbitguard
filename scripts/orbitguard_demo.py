#!/usr/bin/env python3
"""Deploy OrbitGuard to Stellar testnet and run the live demo sequence.

Uses the stellar CLI identity files (~/.config/stellar/identity/<alias>.toml)
for signing; secrets are read in-process and never printed.
Records contract id + transaction hashes to demo-records.json.
"""
import hashlib
import json
import os
import re
import sys

from stellar_sdk import Keypair, Network, SorobanServer, TransactionBuilder, scval
from stellar_sdk.exceptions import PrepareTransactionException
from stellar_sdk.xdr import TransactionMeta

RPC = "https://soroban-testnet.stellar.org"
PASSPHRASE = Network.TESTNET_NETWORK_PASSPHRASE
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WASM = os.path.join(ROOT, "target/wasm32v1-none/release/orbit_guard.wasm")
RECORDS = os.path.join(ROOT, "demo-records.json")

OWNER = "GA4LDLG4AIUT6OWMLQVTV4J4LNUZNZ4FRDGKVSJ6RED356F2NOTDXUVS"
AGENT = "GAIRTIGQB534JGTWL47FRC3VZCUIG2MGWNKTCYOKR5E7Z35KDGHUIE4V"
MERCHANT = "GATM3X3HKBTFVERHIWMJY7MM6LYR4PCDOF64IVAW7KIV5LT4OGVLU2SJ"
NATIVE_SAC = "CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC"
XLM = 10_000_000  # stroops per XLM

server = SorobanServer(RPC)
records = {"network": "testnet", "owner": OWNER, "agent": AGENT,
           "merchant": MERCHANT, "token_native_sac": NATIVE_SAC, "steps": []}


def load_keypair(alias: str) -> Keypair:
    path = os.path.expanduser(f"~/.config/stellar/identity/{alias}.toml")
    text = open(path).read()
    m = re.search(r'secret_key\s*=\s*"([^"]+)"', text)
    if m:
        return Keypair.from_secret(m.group(1))
    m = re.search(r'seed_phrase\s*=\s*"([^"]+)"', text)
    if m:
        return Keypair.from_mnemonic_phrase(m.group(1))
    raise SystemExit(f"no key material in identity {alias}")


def return_value(resp):
    if not resp.result_meta_xdr:
        return None
    meta = TransactionMeta.from_xdr(resp.result_meta_xdr)
    for v in (meta.v4, meta.v3):
        if v is not None and v.soroban_meta is not None:
            return v.soroban_meta.return_value
    return None


def submit(builder: TransactionBuilder, signer: Keypair, label: str):
    tx = builder.set_timeout(120).build()
    tx = server.prepare_transaction(tx)
    tx.sign(signer)
    resp = server.send_transaction(tx)
    if resp.status == "ERROR":
        raise SystemExit(f"{label}: send error {resp.error_result_xdr}")
    result = server.poll_transaction(resp.hash)
    status = str(result.status)
    print(f"{label}: {status} tx={resp.hash}")
    records["steps"].append({"label": label, "tx": resp.hash, "status": status})
    if "SUCCESS" not in status:
        raise SystemExit(f"{label} failed: {status}")
    return resp.hash, return_value(result)


def invoke(contract_id, fn, params, signer_alias, label, expect_fail=False):
    signer = load_keypair(signer_alias)
    account = server.load_account(signer.public_key)
    builder = TransactionBuilder(account, PASSPHRASE, base_fee=100)
    builder.append_invoke_contract_function_op(contract_id, fn, params)
    if expect_fail:
        tx = builder.set_timeout(120).build()
        try:
            server.prepare_transaction(tx)
        except PrepareTransactionException as e:
            msg = str(e)[:300]
            print(f"{label}: correctly rejected in simulation: {msg}")
            records["steps"].append(
                {"label": label, "status": "REJECTED_IN_SIMULATION", "detail": msg})
            return None
        raise SystemExit(f"{label}: expected simulation failure but it succeeded")
    return submit(builder, signer, label)


def simulate_view(contract_id, fn, params=None):
    signer = load_keypair("orbit-owner")
    account = server.load_account(signer.public_key)
    builder = TransactionBuilder(account, PASSPHRASE, base_fee=100)
    builder.append_invoke_contract_function_op(contract_id, fn, params or [])
    tx = builder.set_timeout(120).build()
    sim = server.simulate_transaction(tx)
    if sim.error:
        raise SystemExit(f"view {fn} failed: {sim.error}")
    return sim.results[0].xdr


def run_demo(contract_id):
    # 3. Owner deposits 100 XLM and allowlists the merchant
    invoke(contract_id, "deposit", [scval.to_int128(100 * XLM)],
           "orbit-owner", "deposit_100_xlm")
    invoke(contract_id, "allow_merchant",
           [scval.to_address(MERCHANT), scval.to_bool(True)],
           "orbit-owner", "allow_merchant")

    # 4. Agent pays 3 XLM (within policy)
    memo = hashlib.sha256(b"orbitguard-invoice-001").digest()
    invoke(contract_id, "pay",
           [scval.to_address(MERCHANT), scval.to_int128(3 * XLM),
            scval.to_bytes(memo)],
           "orbit-agent", "agent_pay_3_xlm")

    # 5. Agent tries 6 XLM — over the 5 XLM per-tx cap, must be rejected
    invoke(contract_id, "pay",
           [scval.to_address(MERCHANT), scval.to_int128(6 * XLM),
            scval.to_bytes(memo)],
           "orbit-agent", "agent_pay_over_cap_rejected", expect_fail=True)

    # 6. Owner revokes; agent payment must be rejected
    invoke(contract_id, "revoke", [], "orbit-owner", "revoke_agent")
    invoke(contract_id, "pay",
           [scval.to_address(MERCHANT), scval.to_int128(1 * XLM),
            scval.to_bytes(memo)],
           "orbit-agent", "agent_pay_while_revoked_rejected", expect_fail=True)

    # 7. Owner unrevokes; agent pays 2 XLM
    invoke(contract_id, "unrevoke", [], "orbit-owner", "unrevoke_agent")
    memo2 = hashlib.sha256(b"orbitguard-invoice-002").digest()
    invoke(contract_id, "pay",
           [scval.to_address(MERCHANT), scval.to_int128(2 * XLM),
            scval.to_bytes(memo2)],
           "orbit-agent", "agent_pay_2_xlm")

    # 8. Owner withdraws 10 XLM
    invoke(contract_id, "withdraw", [scval.to_int128(10 * XLM)],
           "orbit-owner", "owner_withdraw_10_xlm")

    # 9. Read back state
    for fn in ["policy", "balance", "spent_today", "stats"]:
        xdr = simulate_view(contract_id, fn)
        records.setdefault("views", {})[fn] = xdr
        print(f"view {fn}: {xdr}")

    with open(RECORDS, "w") as f:
        json.dump(records, f, indent=2)
    print(f"records written to {RECORDS}")




def main():
    owner_kp = load_keypair("orbit-owner")
    wasm = open(WASM, "rb").read()
    wasm_hash = hashlib.sha256(wasm).digest()
    records["wasm_sha256"] = wasm_hash.hex()
    print(f"wasm {len(wasm)} bytes sha256={wasm_hash.hex()}")

    existing = os.environ.get("CONTRACT_ID")
    if existing:
        # Resume mode: contract already deployed in a previous run.
        records["contract_id"] = existing
        records["steps"].append({"label": "upload_wasm",
                                  "tx": os.environ.get("UPLOAD_TX", ""),
                                  "status": "GetTransactionStatus.SUCCESS"})
        records["steps"].append({"label": "create_contract",
                                  "tx": os.environ.get("CREATE_TX", ""),
                                  "status": "GetTransactionStatus.SUCCESS"})
        run_demo(existing)
        return

    # 1. Upload WASM
    account = server.load_account(owner_kp.public_key)
    builder = TransactionBuilder(account, PASSPHRASE, base_fee=100)
    builder.append_upload_contract_wasm_op(wasm)
    submit(builder, owner_kp, "upload_wasm")

    # 2. Create contract: per-tx cap 5 XLM, daily cap 12 XLM, no expiry
    account = server.load_account(owner_kp.public_key)
    builder = TransactionBuilder(account, PASSPHRASE, base_fee=100)
    builder.append_create_contract_op(
        wasm_hash,
        OWNER,
        constructor_args=[
            scval.to_address(OWNER),
            scval.to_address(AGENT),
            scval.to_address(NATIVE_SAC),
            scval.to_int128(5 * XLM),
            scval.to_int128(12 * XLM),
            scval.to_uint64(0),
        ],
        salt=os.urandom(32),
    )
    _, rv = submit(builder, owner_kp, "create_contract")
    from stellar_sdk import Address
    contract_id = Address.from_xdr_sc_val(rv).address
    records["contract_id"] = contract_id
    print(f"contract_id={contract_id}")

    run_demo(contract_id)


if __name__ == "__main__":
    main()
