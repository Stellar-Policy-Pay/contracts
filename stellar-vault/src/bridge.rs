use crate::VaultError;
use soroban_sdk::{contractclient, contractevent, token, Address, BytesN, Env};

const STELLAR_DOMAIN: u32 = 27;
const STANDARD_FINALITY: u32 = 2_000;
const STELLAR_UNITS_PER_CCTP_UNIT: i128 = 10;

#[contractclient(name = "TokenMessengerClient")]
#[allow(dead_code)]
trait TokenMessenger {
    #[allow(clippy::too_many_arguments)]
    fn deposit_for_burn(
        env: Env,
        caller: Address,
        amount: i128,
        destination_domain: u32,
        mint_recipient: BytesN<32>,
        burn_token: Address,
        destination_caller: BytesN<32>,
        max_fee: i128,
        min_finality_threshold: u32,
    );
}

#[contractevent(topics = ["bridge_withdrawal"])]
pub struct BridgeWithdrawalEvent {
    #[topic]
    pub transfer_id: BytesN<32>,
    pub amount: i128,
    pub destination_domain: u32,
    pub mint_recipient: BytesN<32>,
    pub max_fee: i128,
}

impl BridgeWithdrawalEvent {
    pub(crate) fn validate(&self, env: &Env) -> Result<(), VaultError> {
        if self.amount <= 0
            || self.amount % STELLAR_UNITS_PER_CCTP_UNIT != 0
            || self.max_fee < 0
            || self.max_fee % STELLAR_UNITS_PER_CCTP_UNIT != 0
            || self.max_fee >= self.amount
        {
            return Err(VaultError::InvalidAmount);
        }
        if self.destination_domain == STELLAR_DOMAIN
            || self.mint_recipient == BytesN::from_array(env, &[0; 32])
        {
            return Err(VaultError::InvalidDestination);
        }
        Ok(())
    }

    pub(crate) fn burn(&self, env: &Env, token: &Address, messenger: &Address) {
        let vault = env.current_contract_address();
        let allowance_expiry = env.ledger().sequence();
        token::Client::new(env, token).approve(&vault, messenger, &self.amount, &allowance_expiry);
        TokenMessengerClient::new(env, messenger).deposit_for_burn(
            &vault,
            &self.amount,
            &self.destination_domain,
            &self.mint_recipient,
            token,
            &BytesN::from_array(env, &[0; 32]),
            &self.max_fee,
            &STANDARD_FINALITY,
        );
    }
}
