# Contracts

## Stellar vault

The Soroban vault holds the configured Stellar Asset Contract token. The owner signs policy changes, executor rotation, and withdrawals. The executor signs payments, which must match the current policy version and satisfy the recipient allowlist, expiry, and per-payment, weekly, and total limits.

Requests to configure, pause, revoke, or rotate the executor carry the policy version the owner expects and fail if another action has already changed that version.

Amounts use the token's base units. Weekly usage resets at ledger timestamps divisible by 604800. Policy changes and funding preserve total usage. Paid request IDs are persistent ledger entries. If a replay marker is archived, its entry must be restored before it can be accessed.

Build with Rust 1.91 or newer and Stellar CLI 30 or newer. Run these commands from the repository root.

```sh
rustup target add wasm32v1-none
cargo test --locked
stellar contract build --package stellar-vault
```

The build writes `target/wasm32v1-none/release/stellar_vault.wasm`. The Stellar CLI processes the generated contract spec.

## GenLayer AgentMandate

The operator registers the exact UTF-8 mandate and its SHA-256 hash. The governance contract validates the hash and policy binding of each exact payment request JSON before requesting independent reviews. The stored decision references the request and policy hashes.

```sh
python3 -B -m unittest discover -s genlayer/tests
python3 -m venv .venv
.venv/bin/pip install -r genlayer/requirements.txt
.venv/bin/genvm-lint check genlayer/AgentMandate.py
```

`AgentMandate.py` is adapted from AgentPay's governance contract under the MIT license. [License](genlayer/LICENSE)
