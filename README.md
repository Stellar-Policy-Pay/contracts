# Stellar Policy Pay Contracts

When an agent can sign for a funded wallet, a wrong amount or recipient can become an on-chain transfer. These contracts let the owner fund a separate Soroban vault and set the conditions under which its configured executor can move USDC. GenLayer evaluates purchase intent against the owner’s written mandate, and the vault applies the numerical and recipient rules at settlement. [Why agent spending needs a policy](https://stellar-policy-pay.vercel.app/docs#why-policy)

[Developer docs](https://stellar-policy-pay.vercel.app/docs) · [Request explorer](https://stellar-policy-pay.vercel.app/scan) · [Wallet workspace](https://stellar-policy-pay.vercel.app/workspace) · [Backend and MCP](https://github.com/Stellar-Policy-Pay/backend) · [Submission dossier](https://github.com/Stellar-Policy-Pay/backend/blob/main/SUBMISSION.md) · [Frontend](https://github.com/Stellar-Policy-Pay/frontend)

## Changes made for Stellar Hacks: Full Orbit

The reported Testnet transaction below uses the original vault. The current V3 vault adds `daily_budget` to the policy, reports `day` and `daily_spent` in the snapshot, and stores cross-chain bridge destinations. The UTC day is `floor(ledger_timestamp / 86400)`. A policy update keeps the accrued daily, weekly, and lifetime spend. A passkey-owned vault is created with the configured Circle TokenMessengerMinter and bridge destinations in the constructor.

- `bridge_withdraw` verifies the owner’s authorization, allows the exact amount for one Circle burn, and records a unique withdrawal ID. The source operation and allowance are atomic. CCTP supports six decimals. Seven-decimal dust stays in the vault.
- `__check_auth` validates one approved x402 USDC transfer using the configured executor’s signature and the exact Soroban invocation. It shares the recipient and budget checks with `pay`. Both payment paths require the recipient and the paying vault to have different addresses. The on-chain replay marker is written in the same transaction as settlement. The x402 transfer emits the USDC asset contract’s transfer event.

Run `cargo test --locked` to verify the vault. Use Stellar CLI 30.0.1 to build the vault WASM. The V3 WASM (`2e3dc722e5d11027d438b392fb77666cd769dd0623008da19da5bcac1920c109`) is uploaded on Stellar Testnet and instantiated by the live V3 vaults; the upload, setup, funding, direct payout, and Base Sepolia CCTP payout transactions are listed in the [submission dossier](https://github.com/Stellar-Policy-Pay/backend/blob/main/SUBMISSION.md). [Stellar CLI](https://developers.stellar.org/docs/tools/cli/install-cli)

- [Verified payment and deployment](#verified-payment-and-deployment)
- [Architecture and authorization](#architecture-and-authorization)
- [What Soroban enforces](#what-soroban-enforces)
- [Integration and contract interface](#integration-and-contract-interface)
- [Build and test](#build-and-test)
- [Changes since the previous commit](#changes-since-the-previous-commit)

## Verified payment and deployment

**The hosted application transferred 0.01 Circle Testnet USDC on Stellar.** Horizon reports a successful `invoke_host_function` operation in ledger **5977074** on November 28, 2026 at **23:36:55 UTC**. Its asset balance changes show a transfer of `0.0100000` USDC from the vault to the allowlisted recipient.

| What to verify | Full identifier | Evidence |
| --- | --- | --- |
| **USDC payout** | `4656e117e325f5cf1c5bcc7669af477182f8707533ed225b8916b42eac254013` | [Stellar Explorer transaction](https://stellar.expert/explorer/testnet/tx/4656e117e325f5cf1c5bcc7669af477182f8707533ed225b8916b42eac254013) · [Horizon transfer record](https://horizon-testnet.stellar.org/transactions/4656e117e325f5cf1c5bcc7669af477182f8707533ed225b8916b42eac254013/operations) |
| Vault creation | `da478f67233cb1bb9911378d44bbd88148706cba2277ff139489548cb84e57b3` | [Owner-signed deployment](https://stellar.expert/explorer/testnet/tx/da478f67233cb1bb9911378d44bbd88148706cba2277ff139489548cb84e57b3) |
| Deposit of 0.08 USDC | `0f7cd3bfac6b23c7f37aad2af103034960e4d0337ddba024e4a742e7ba9f1ae1` | [Horizon funding transfer](https://horizon-testnet.stellar.org/transactions/0f7cd3bfac6b23c7f37aad2af103034960e4d0337ddba024e4a742e7ba9f1ae1/operations) |
| Soroban vault that paid | `CBR2JT2TBCPKKP6KSH6AGFXDDG4L2IG3AD3MHZ2FTEWQDV6D4D7SS6FQ` | [Vault on Stellar Testnet](https://stellar.expert/explorer/testnet/contract/CBR2JT2TBCPKKP6KSH6AGFXDDG4L2IG3AD3MHZ2FTEWQDV6D4D7SS6FQ) |
| Recipient | `GBEDYAIRWCFSCTQZGFXS56BJEKJRJPUP6P3BYC3PJ7WUQ2RKVJM4AOH7` | [Recipient transfer in Horizon](https://horizon-testnet.stellar.org/transactions/4656e117e325f5cf1c5bcc7669af477182f8707533ed225b8916b42eac254013/operations) |
| Circle Testnet USDC issuer | `GBBD47IF6LWK7P7MDEVSCWR7DPUWV3NY3DTQEVFL4NAT4AQH3ZLLFLA5` | [Circle asset registry](https://developers.circle.com/stablecoins/usdc-contract-addresses) |
| Stellar Asset Contract | `CBIELTK6YBZJU5UP2WWQEUCYKLPU6AUNZ2BQ4WWFEIE3USCIHMXQDAMA` | [USDC contract on Stellar Testnet](https://stellar.expert/explorer/testnet/contract/CBIELTK6YBZJU5UP2WWQEUCYKLPU6AUNZ2BQ4WWFEIE3USCIHMXQDAMA) |
| Vault WASM SHA-256 | `008fe4db6e979fa828b6aee17a0f50163f0b7fe51f7b79d5ed4354dc6527441b` | [Vault artifact record](https://github.com/Stellar-Policy-Pay/backend/blob/main/docs/deployments/testnet.json) |
| WASM upload transaction | `f358e2887766e90759fc7f697cde90f4864a6582e5a4671512892a8ae13e5489` | [Stellar upload in ledger 5975957](https://stellar.expert/explorer/testnet/tx/f358e2887766e90759fc7f697cde90f4864a6582e5a4671512892a8ae13e5489) |
| GenLayer reviewer on StudioNet (chain 61999) | `0xdaE11F3080Cd0491ED97a19538011a32983392ea` | [Reviewer deployment transaction and finality](https://github.com/Stellar-Policy-Pay/backend/blob/main/docs/deployments/testnet.json) |
| GenLayer deployment transaction | `0x96d8a493db4d94fd0f395b914a6a0ed7d13ede3db470856a78f5abe020b386dd` | [Finalized StudioNet deployment record](https://github.com/Stellar-Policy-Pay/backend/blob/main/docs/deployments/testnet.json) |
| Finalized GenLayer approval for this payout | `0xad9a16b5801d29d575a1ccf6a57ae19d4db65f2aca059ca378aae38ebc4d68b6` | [Request ID, decision, and Stellar transaction](https://github.com/Stellar-Policy-Pay/backend/blob/main/docs/deployments/hosted-testnet.json) |

To reproduce the ledger check with `curl` and `jq`, inspect the official Horizon operation. Check that the transaction succeeded and that the issuer, sender, recipient, and amount match the table.

```sh
tx=4656e117e325f5cf1c5bcc7669af477182f8707533ed225b8916b42eac254013
curl -fsS "https://horizon-testnet.stellar.org/transactions/$tx/operations" \
  | jq '._embedded.records[] | select(.transaction_successful) | .asset_balance_changes[] | select(.asset_code == "USDC")'
```

The same hosted run returned `rejected` for an entertainment purchase and `needs_information` for an incomplete request. The original approved request returned the same Stellar hash when retried. The transfer used faucet-issued USDC on Stellar Testnet. [Hosted verification record](https://github.com/Stellar-Policy-Pay/backend/blob/main/docs/deployments/hosted-testnet.json)

## Architecture and authorization

```mermaid
sequenceDiagram
    actor Owner
    actor Agent
    participant API as Payment API and executor
    participant Review as GenLayer AgentMandate
    participant RPC as Stellar RPC
    participant Vault as Soroban vault
    participant SAC as Stellar Asset Contract
    Owner->>Vault: Sign vault creation and policy
    Owner->>SAC: Deposit USDC to vault address
    Agent->>API: Submit scoped payment request
    API->>Review: Register policy and evaluate exact request
    Review-->>API: Finalized decision bound to policy and request
    alt Approved and still within on-chain policy
        API->>Vault: Executor signs pay
        Vault->>SAC: Transfer vault USDC to recipient
        API->>RPC: Read successful transaction result
        RPC-->>API: Return paid and token transfer events
    else Rejected or more evidence needed
        API-->>Agent: Return review status
    end
```

The owner signs changes to the spending authority and can withdraw available funds. The agent credential grants access to the request API for one vault. The backend executor verifies the finalized GenLayer verdict against the exact request and current policy before it signs a payout. The vault checks executor authorization, policy version, expiry, recipients, spending caps, and replay protection when the payout runs. The backend checks both the vault's `paid` event and the matching asset transfer before reporting `settled`. [Settlement verification source](https://github.com/Stellar-Policy-Pay/backend/blob/main/src/stellar.ts)

| Component | Source | Responsibility |
| --- | --- | --- |
| Soroban vault | [`stellar-vault/src/lib.rs`](stellar-vault/src/lib.rs) | Holds the configured token and enforces the policy at settlement |
| GenLayer reviewer | [`genlayer/AgentMandate.py`](genlayer/AgentMandate.py) | Records versioned mandates and reviews exact payment requests |
| API and worker | [Backend repository](https://github.com/Stellar-Policy-Pay/backend) | Authenticates wallet and agent calls, waits for finality, submits payouts, and checks receipts |

## What Soroban enforces

An executor signature authorizes a payout only while the policy is active. `pay` checks the current policy version, the payout and policy expiry, the recipient allowlist, a positive amount, available balance, per-payment, daily, weekly, and lifetime caps, and an unused request ID. These rules still apply if the configured executor signs a payout outside the backend. [Soroban payout implementation](stellar-vault/src/lib.rs)

The worker validates the finalized GenLayer decision before it signs. The vault records the supplied request hash and decision reference in its `paid` event. To audit a payout, match that event to the successful USDC transfer on Stellar, then resolve the decision reference on StudioNet and check the finalized verdict against the request ID, request hash, mandate hash, and policy version. [Worker verification](https://github.com/Stellar-Policy-Pay/backend/blob/main/src/worker.ts) · [Published payout and review](https://github.com/Stellar-Policy-Pay/backend/blob/main/docs/deployments/hosted-testnet.json)

If the executor is exposed, an owner-signed pause or revocation advances the policy version and stops future payouts once confirmed. The owner can still withdraw funds. The owner can also rotate the executor. A subsequent policy configuration reactivates the vault and keeps accumulated spend. [Owner authorization and vault methods](stellar-vault/src/lib.rs)

## Integration and contract interface

To integrate at the application level, create and fund a vault in the workspace, issue a key for that vault, and call the payment API or MCP tools. The workspace prepares Soroban XDR for owner operations, and the wallet signs it before submission. Use the hosted guide for complete requests, status handling, and local setup. [REST and MCP integration](https://stellar-policy-pay.vercel.app/docs#rest)

| Soroban entry point | Caller | Contract behavior |
| --- | --- | --- |
| `__constructor(owner, executor, token, policy, messenger, bridge_destinations)` | Owner | Initializes a V3 vault with the Circle TokenMessengerMinter and cross-chain destinations |
| `configure(expected_version, policy)` | Owner | Installs the next active policy and clears a pause or revocation |
| `configure_v3(expected_version, policy, bridge_destinations)` | Owner | Installs the next active policy and replaces the cross-chain destinations |
| `pause(expected_version)` and `revoke(expected_version)` | Owner | Stops agent payouts and advances the policy version |
| `rotate_executor(expected_version, executor)` | Owner | Changes the signer for future payouts and advances the version |
| `withdraw(amount)` | Owner | Transfers the configured token back to the owner |
| `bridge_withdraw(transfer_id, amount, destination_domain, mint_recipient, max_fee, valid_until)` | Owner | Atomically approves and burns USDC through Circle CCTP |
| `pay(request_id, policy_version, recipient, amount, valid_until, request_hash, decision_ref)` | Executor | Checks limits, records the request as paid, transfers the token, and emits `paid` |
| `__check_auth(signature_payload, approval, auth_contexts)` | Soroban auth | Validates one exact x402 USDC transfer using the executor signature, allowlist, and budgets |
| `snapshot()` and `is_paid(request_id)` | Read access | Return current vault state and check the persistent replay marker |

Fund a deployed vault by transferring the configured token to its contract address. Amounts use integer base units, with `10,000,000` units per USDC on Stellar. The policy accepts 1–64 unique recipients and requires per-payment limit ≤ daily budget ≤ weekly budget ≤ total budget. Daily spend uses `floor(ledger_timestamp / 86400)` buckets and weekly spend uses `floor(ledger_timestamp / 604800)` buckets. Policy changes preserve accumulated spend. A failed token transfer reverts the charge and replay marker together. An archived replay marker must be restored before it can be accessed. CCTP destinations store `(domain, recipient)` pairs. In the workspace, one bare EVM address is expanded to an allowlist entry for each supported CCTP EVM chain; `chain:address` is used for chain-specific or non-EVM destinations. [Vault interface and policy validation](stellar-vault/src/lib.rs)

The GenLayer operator registers the exact UTF-8 mandate and its SHA-256 hash with `register_policy`. The worker calls `evaluate` with the exact request JSON and request hash. The stored decision binds the request ID, policy key, policy version, mandate hash, and request hash. For integration, use `get_policy` and `get_decision` to inspect those records. Mandate and payment context are sent to StudioNet. [GenLayer implementation](genlayer/AgentMandate.py)

## Build and test

Use Rust 1.91 or newer and Stellar CLI 30 or newer for the vault. Run the commands from this repository root. [Stellar CLI installation](https://developers.stellar.org/docs/tools/cli/install-cli)

```sh
rustup target add wasm32v1-none
cargo fmt --all -- --check
cargo test --locked
stellar contract build --package stellar-vault
```

The build writes `target/wasm32v1-none/release/stellar_vault.wasm`. To use your own WASM on Testnet, upload it with your funded Stellar CLI identity and set the printed hash as `SPP_TREASURY_WASM_HASH` on the backend. The wallet setup flow then instantiates a vault for each owner.

```sh
stellar contract upload --network testnet \
  --wasm target/wasm32v1-none/release/stellar_vault.wasm \
  --source-account testnet-executor
```

Test and lint the GenLayer source before deploying it with the backend script. Use a funded StudioNet operator to deploy and to write policy reviews. [Reviewer deployment instructions](https://github.com/Stellar-Policy-Pay/backend#local-setup)

```sh
python3 -B -m unittest discover -s genlayer/tests
python3 -m venv .venv
.venv/bin/pip install -r genlayer/requirements.txt
.venv/bin/genvm-lint check genlayer/AgentMandate.py
```

## Full Orbit delivery notes

- **V3 vault and x402.** Added `daily_budget`, `bridge_withdraw`, `configure_v3` with cross-chain destinations, x402 `__check_auth`, and persistent replay markers. [`1c28689`](https://github.com/Stellar-Policy-Pay/contracts/commit/1c28689)
- **CCTP domain zero.** Allowed Ethereum CCTP domain 0 in vault destinations with regression coverage. [`88e134b`](https://github.com/Stellar-Policy-Pay/contracts/commit/88e134b)
- **Live verification.** The V3 WASM is uploaded on Stellar Testnet and instantiated by live vaults; direct Stellar and Base Sepolia CCTP payouts are recorded in the [submission dossier](https://github.com/Stellar-Policy-Pay/backend/blob/main/SUBMISSION.md).

See the contribution guide for reproducible tests and open work. Both contracts use the MIT license. `AgentMandate.py` adapts code from AgentPay under its original notice. [Contributing](CONTRIBUTING.md) · [Vault license](LICENSE) · [GenLayer license](genlayer/LICENSE)
