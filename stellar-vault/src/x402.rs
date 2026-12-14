use crate::{mark_once, State, StorageKey, Vault, VaultArgs, VaultClient, VaultError};
use soroban_sdk::{
    address_payload::AddressPayload,
    auth::{Context, CustomAccountInterface},
    contractimpl, contracttype,
    crypto::Hash,
    symbol_short, Address, Bytes, BytesN, Env, TryFromVal, Vec,
};

#[contracttype]
pub struct X402Approval {
    pub decision_ref: BytesN<32>,
    pub policy_version: u32,
    pub request_hash: BytesN<32>,
    pub request_id: BytesN<32>,
    pub signature: BytesN<64>,
    pub valid_until: u64,
}

impl X402Approval {
    fn verify(
        &self,
        env: &Env,
        executor: &Address,
        signature_payload: Hash<32>,
    ) -> Result<(), VaultError> {
        // The owner pins this public key for x402 when installing the executor.
        // Rotating the vault executor revokes that key for future approvals.
        let Some(AddressPayload::AccountIdPublicKeyEd25519(key)) = executor.to_payload() else {
            return Err(VaultError::InvalidPaymentAuthorization);
        };
        let mut input = Bytes::from_slice(env, b"SPP_X402_V1");
        input.append(&signature_payload.into());
        input.append(self.request_id.as_bytes());
        input.append(self.request_hash.as_bytes());
        input.append(self.decision_ref.as_bytes());
        input.extend_from_array(&self.policy_version.to_be_bytes());
        input.extend_from_array(&self.valid_until.to_be_bytes());
        let digest = env.crypto().sha256(&input);
        env.crypto()
            .ed25519_verify(&key, &digest.into(), &self.signature);
        Ok(())
    }
}

#[contractimpl]
impl CustomAccountInterface for Vault {
    type Signature = X402Approval;
    type Error = VaultError;

    fn __check_auth(
        env: Env,
        signature_payload: Hash<32>,
        approval: Self::Signature,
        auth_contexts: Vec<Context>,
    ) -> Result<(), Self::Error> {
        let state = State::load(&env);
        let Some(Context::Contract(call)) = auth_contexts.get(0) else {
            return Err(VaultError::InvalidPaymentAuthorization);
        };
        if auth_contexts.len() != 1
            || call.contract != state.token
            || call.fn_name != symbol_short!("transfer")
            || call.args.len() != 3
        {
            return Err(VaultError::InvalidPaymentAuthorization);
        }
        let (from, recipient, amount) =
            <(Address, Address, i128)>::try_from_val(&env, &call.args.to_val())
                .map_err(|_| VaultError::InvalidPaymentAuthorization)?;
        if from != env.current_contract_address() {
            return Err(VaultError::InvalidPaymentAuthorization);
        }

        approval.verify(&env, &state.executor, signature_payload)?;
        mark_once(
            &env,
            &StorageKey::Paid(approval.request_id),
            VaultError::AlreadyPaid,
        )?;
        state
            .charge(
                &env,
                approval.policy_version,
                &recipient,
                amount,
                approval.valid_until,
            )?
            .save(&env);
        // The x402 facilitator verifies the asset contract's transfer event.
        Ok(())
    }
}
