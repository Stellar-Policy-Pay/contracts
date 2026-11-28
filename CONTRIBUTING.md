# Contributing to Stellar Policy Pay

Run the Rust vault tests and GenLayer checks in the [setup guide](README.md). Test the public contract interface with a new failing case when changing spending or authorization behavior. Use Testnet accounts for integration evidence.

## Suggested issues

- **Add an archive restoration integration test.** Create and settle a payout on a local Stellar Quickstart network. Advance past the replay marker's lifetime, restore the entry through transaction simulation, and prove the original request remains consumed.
- **Check the StudioNet source header in CI.** Exercise the official schema loader against `AgentMandate.py` with a read-only request and report runner-header errors before deployment. Keep the existing local GenVM checks available offline.
- **Add a 64-recipient resource budget fixture.** Simulate deploying and using a vault with one recipient and with all 64 slots filled. Publish the measured resources and verify that only listed recipients can be paid.
