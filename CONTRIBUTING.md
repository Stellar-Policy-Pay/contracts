# Contributing to Stellar Policy Pay

Run the Rust vault tests and GenLayer checks in the [setup guide](README.md). Test the public contract interface with a new failing case when changing spending or authorization behavior. Use Testnet accounts for integration evidence.

## Document a contract change

- Describe the changed entry point, who may call it, and which token transfers or events a reviewer should expect. Include a diagram when a change affects the flow between the vault, executor, and reviewer. [Contract architecture](README.md#architecture-and-authorization)
- For a new Testnet deployment, publish the network, full contract address, WASM hash, upload transaction, and source commit. For a payout, link a successful ledger operation and identify the asset issuer, amount, sender, and recipient. The Drips contracts README ties releases to source history, and the RouteDock README links deployment and payment evidence separately. [Drips deployment notes](https://github.com/drips-network/contracts#deploying-and-updating-on-public-networks) · [RouteDock verification examples](https://github.com/winsznx/routedock#readme)
- Record the behavior change under **Changes since the previous commit** and link the comparison that reviewers should inspect. Link the build and authorization checks used for the change. [Current change notes](README.md#changes-since-the-previous-commit)

## Review spending and recovery changes

Use the public vault methods to cover the relevant owner, executor, and third-party calls. Check the token balance, spend counters, and replay marker on both sides of the operation. For an incident-control change, show that once pause or revocation is confirmed, an earlier policy version cannot pay and the owner can still withdraw. Check the current authorization regression locally with the command below.

```sh
cargo test --locked -p stellar-vault only_owner_can_configure_pause_revoke_rotate_and_withdraw
```

## Suggested issues

- **Add an archive restoration integration test.** Create and settle a payout on a local Stellar Quickstart network. Advance past the replay marker's lifetime, restore the entry through transaction simulation, and prove the original request remains consumed.
- **Check the StudioNet source header in CI.** Exercise the official schema loader against `AgentMandate.py` with a read-only request and report runner-header errors before deployment. Keep the existing local GenVM checks available offline.
- **Add a 64-recipient resource budget fixture.** Simulate deploying and using a vault with one recipient and with all 64 slots filled. Publish the measured resources and verify that only listed recipients can be paid.
