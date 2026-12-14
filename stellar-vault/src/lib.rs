#![no_std]

mod bridge;
mod x402;

pub use bridge::BridgeWithdrawalEvent;
pub use x402::X402Approval;

use soroban_sdk::{
    contract, contracterror, contractevent, contractimpl, contracttype, token, Address, BytesN,
    Env, Vec,
};

const DAY_SECONDS: u64 = 86_400;
const WEEK_SECONDS: u64 = 7 * DAY_SECONDS;
const TTL_TARGET: u32 = 30 * 17_280;
const MAX_RECIPIENTS: u32 = 64;

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Policy {
    pub mandate_hash: BytesN<32>,
    pub per_payment_limit: i128,
    pub daily_budget: i128,
    pub weekly_budget: i128,
    pub total_budget: i128,
    pub valid_until: u64,
    pub recipients: Vec<Address>,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Snapshot {
    pub owner: Address,
    pub executor: Address,
    pub token: Address,
    pub policy: Policy,
    pub policy_version: u32,
    pub active: bool,
    pub paused: bool,
    pub day: u64,
    pub daily_spent: i128,
    pub week: u64,
    pub weekly_spent: i128,
    pub total_spent: i128,
    pub balance: i128,
}

#[contractevent(topics = ["paid"])]
pub struct PaymentEvent {
    #[topic]
    pub request_id: BytesN<32>,
    pub policy_version: u32,
    pub recipient: Address,
    pub amount: i128,
    pub request_hash: BytesN<32>,
    pub decision_ref: BytesN<32>,
}

#[contracterror]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum VaultError {
    InvalidPolicy = 1,
    Inactive = 2,
    Paused = 3,
    StalePolicy = 4,
    Expired = 5,
    RecipientDenied = 6,
    InvalidAmount = 7,
    PerPaymentLimit = 8,
    WeeklyLimit = 9,
    TotalLimit = 10,
    AlreadyPaid = 11,
    VersionExhausted = 12,
    DailyLimit = 13,
    InvalidDestination = 14,
    AlreadyBridged = 15,
    InvalidPaymentAuthorization = 16,
}

#[contracttype]
enum StorageKey {
    State,
    Paid(BytesN<32>),
    Bridged(BytesN<32>),
}

#[contracttype]
struct State {
    owner: Address,
    executor: Address,
    token: Address,
    messenger: Address,
    policy: Policy,
    policy_version: u32,
    active: bool,
    paused: bool,
    day: u64,
    daily_spent: i128,
    week: u64,
    weekly_spent: i128,
    total_spent: i128,
}

impl State {
    fn load(env: &Env) -> Self {
        env.storage().instance().get(&StorageKey::State).unwrap()
    }

    fn load_for_owner(env: &Env) -> Self {
        let state = Self::load(env);
        state.owner.require_auth();
        state
    }

    fn load_for_owner_at_version(env: &Env, expected_version: u32) -> Result<Self, VaultError> {
        let state = Self::load_for_owner(env);
        state.require_version(expected_version)?;
        Ok(state)
    }

    fn require_version(&self, expected_version: u32) -> Result<(), VaultError> {
        if self.policy_version != expected_version {
            return Err(VaultError::StalePolicy);
        }
        Ok(())
    }

    fn save(&self, env: &Env) {
        env.storage().instance().set(&StorageKey::State, self);
        Self::extend_ttl(env);
    }

    fn extend_ttl(env: &Env) {
        let ttl = env.storage().max_ttl().min(TTL_TARGET);
        env.storage().instance().extend_ttl(ttl / 2, ttl);
    }

    fn next_version(&self) -> Result<u32, VaultError> {
        self.policy_version
            .checked_add(1)
            .ok_or(VaultError::VersionExhausted)
    }

    fn spent_in_week(&self, week: u64) -> i128 {
        if self.week == week {
            self.weekly_spent
        } else {
            0
        }
    }

    fn spent_in_day(&self, day: u64) -> i128 {
        if self.day == day {
            self.daily_spent
        } else {
            0
        }
    }

    fn charge(
        self,
        env: &Env,
        policy_version: u32,
        recipient: &Address,
        amount: i128,
        valid_until: u64,
    ) -> Result<Self, VaultError> {
        if !self.active {
            return Err(VaultError::Inactive);
        }
        if self.paused {
            return Err(VaultError::Paused);
        }
        self.require_version(policy_version)?;
        let now = env.ledger().timestamp();
        if valid_until <= now || self.policy.valid_until <= now {
            return Err(VaultError::Expired);
        }
        if amount <= 0 {
            return Err(VaultError::InvalidAmount);
        }
        if recipient == &env.current_contract_address()
            || !self.policy.recipients.contains(recipient)
        {
            return Err(VaultError::RecipientDenied);
        }
        if amount > self.policy.per_payment_limit {
            return Err(VaultError::PerPaymentLimit);
        }
        let week = now / WEEK_SECONDS;
        let weekly_spent = self.spent_in_week(week) + amount;
        if weekly_spent > self.policy.weekly_budget {
            return Err(VaultError::WeeklyLimit);
        }
        let day = now / DAY_SECONDS;
        let daily_spent = self.spent_in_day(day) + amount;
        if daily_spent > self.policy.daily_budget {
            return Err(VaultError::DailyLimit);
        }
        let total_spent = self.total_spent + amount;
        if total_spent > self.policy.total_budget {
            return Err(VaultError::TotalLimit);
        }
        Ok(Self {
            day,
            daily_spent,
            week,
            weekly_spent,
            total_spent,
            ..self
        })
    }
}

impl Policy {
    fn validate(&self, env: &Env) -> Result<(), VaultError> {
        if self.valid_until <= env.ledger().timestamp()
            || self.per_payment_limit <= 0
            || self.per_payment_limit > self.daily_budget
            || self.daily_budget > self.weekly_budget
            || self.weekly_budget > self.total_budget
            || self.total_budget > i64::MAX as i128
            || !(1..=MAX_RECIPIENTS).contains(&self.recipients.len())
            || self.recipients.iter().enumerate().any(|(index, address)| {
                self.recipients.first_index_of(address) != Some(index as u32)
            })
        {
            return Err(VaultError::InvalidPolicy);
        }
        Ok(())
    }
}

fn transfer(env: &Env, token: &Address, recipient: &Address, amount: i128) {
    token::Client::new(env, token).transfer(&env.current_contract_address(), recipient, &amount);
}

fn mark_once(env: &Env, key: &StorageKey, replay_error: VaultError) -> Result<(), VaultError> {
    let persistent = env.storage().persistent();
    // Archived persistent entries require restoration before reuse.
    if persistent.has(key) {
        return Err(replay_error);
    }
    persistent.set(key, &true);
    let ttl = env.storage().max_ttl().min(TTL_TARGET);
    persistent.extend_ttl(key, ttl / 2, ttl);
    Ok(())
}

#[contract]
pub struct Vault;

#[contractimpl]
impl Vault {
    pub fn __constructor(
        env: Env,
        owner: Address,
        executor: Address,
        token: Address,
        policy: Policy,
        messenger: Address,
    ) -> Result<(), VaultError> {
        owner.require_auth();
        policy.validate(&env)?;
        State {
            owner,
            executor,
            token,
            messenger,
            policy,
            policy_version: 1,
            active: true,
            paused: false,
            day: env.ledger().timestamp() / DAY_SECONDS,
            daily_spent: 0,
            week: env.ledger().timestamp() / WEEK_SECONDS,
            weekly_spent: 0,
            total_spent: 0,
        }
        .save(&env);
        Ok(())
    }

    pub fn configure(env: Env, expected_version: u32, policy: Policy) -> Result<(), VaultError> {
        let state = State::load_for_owner_at_version(&env, expected_version)?;
        policy.validate(&env)?;
        State {
            policy,
            policy_version: state.next_version()?,
            active: true,
            paused: false,
            ..state
        }
        .save(&env);
        Ok(())
    }

    pub fn pause(env: Env, expected_version: u32) -> Result<(), VaultError> {
        let state = State::load_for_owner_at_version(&env, expected_version)?;
        State {
            policy_version: state.next_version()?,
            paused: true,
            ..state
        }
        .save(&env);
        Ok(())
    }

    pub fn revoke(env: Env, expected_version: u32) -> Result<(), VaultError> {
        let state = State::load_for_owner_at_version(&env, expected_version)?;
        State {
            policy_version: state.next_version()?,
            active: false,
            paused: false,
            ..state
        }
        .save(&env);
        Ok(())
    }

    pub fn rotate_executor(
        env: Env,
        expected_version: u32,
        executor: Address,
    ) -> Result<(), VaultError> {
        let state = State::load_for_owner_at_version(&env, expected_version)?;
        State {
            executor,
            policy_version: state.next_version()?,
            ..state
        }
        .save(&env);
        Ok(())
    }

    pub fn withdraw(env: Env, amount: i128) -> Result<(), VaultError> {
        let state = State::load_for_owner(&env);
        if amount <= 0 {
            return Err(VaultError::InvalidAmount);
        }
        transfer(&env, &state.token, &state.owner, amount);
        State::extend_ttl(&env);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn bridge_withdraw(
        env: Env,
        transfer_id: BytesN<32>,
        amount: i128,
        destination_domain: u32,
        mint_recipient: BytesN<32>,
        max_fee: i128,
        valid_until: u64,
    ) -> Result<(), VaultError> {
        let state = State::load_for_owner(&env);
        if valid_until <= env.ledger().timestamp() {
            return Err(VaultError::Expired);
        }
        let request = BridgeWithdrawalEvent {
            transfer_id,
            amount,
            destination_domain,
            mint_recipient,
            max_fee,
        };
        request.validate(&env)?;
        mark_once(
            &env,
            &StorageKey::Bridged(request.transfer_id.clone()),
            VaultError::AlreadyBridged,
        )?;
        request.burn(&env, &state.token, &state.messenger);
        State::extend_ttl(&env);
        request.publish(&env);
        Ok(())
    }

    pub fn snapshot(env: Env) -> Snapshot {
        let state = State::load(&env);
        let day = env.ledger().timestamp() / DAY_SECONDS;
        let daily_spent = state.spent_in_day(day);
        let week = env.ledger().timestamp() / WEEK_SECONDS;
        let weekly_spent = state.spent_in_week(week);
        let balance =
            token::Client::new(&env, &state.token).balance(&env.current_contract_address());
        Snapshot {
            owner: state.owner,
            executor: state.executor,
            token: state.token,
            policy: state.policy,
            policy_version: state.policy_version,
            active: state.active,
            paused: state.paused,
            day,
            daily_spent,
            week,
            weekly_spent,
            total_spent: state.total_spent,
            balance,
        }
    }

    pub fn is_paid(env: Env, request_id: BytesN<32>) -> bool {
        env.storage()
            .persistent()
            .has(&StorageKey::Paid(request_id))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn pay(
        env: Env,
        request_id: BytesN<32>,
        policy_version: u32,
        recipient: Address,
        amount: i128,
        valid_until: u64,
        request_hash: BytesN<32>,
        decision_ref: BytesN<32>,
    ) -> Result<(), VaultError> {
        let state = State::load(&env);
        state.executor.require_auth();
        mark_once(
            &env,
            &StorageKey::Paid(request_id.clone()),
            VaultError::AlreadyPaid,
        )?;
        let next_state = state.charge(&env, policy_version, &recipient, amount, valid_until)?;
        next_state.save(&env);

        // A failed SAC call reverts the spend and replay marker with the payment.
        transfer(&env, &next_state.token, &recipient, amount);
        PaymentEvent {
            request_id,
            policy_version,
            recipient,
            amount,
            request_hash,
            decision_ref,
        }
        .publish(&env);
        Ok(())
    }
}

#[cfg(test)]
mod test;
