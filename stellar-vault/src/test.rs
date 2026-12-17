use crate::{Policy, StorageKey, Vault, VaultArgs, VaultClient, VaultError};
#[path = "test_bridge.rs"]
mod bridge;
#[path = "test_x402.rs"]
mod x402;
use soroban_sdk::{
    testutils::{
        storage::{Instance as _, Persistent as _},
        Address as _, Events as _, Ledger, MockAuth, MockAuthInvoke,
    },
    token, vec,
    xdr::{
        AccountId, ContractEventBody, Int128Parts, PublicKey, ScAddress, ScSymbol, ScVal, Uint256,
    },
    Address, BytesN, ConversionError, Env, IntoVal, InvokeError, TryFromVal, Val, Vec,
};

const WEEK_SECONDS: u64 = 604_800;
const DAY_SECONDS: u64 = 86_400;
type PaymentResult = Result<Result<(), ConversionError>, Result<VaultError, InvokeError>>;

struct Fixture {
    env: Env,
    owner: Address,
    executor: Address,
    recipient: Address,
    token: Address,
    messenger: Address,
    vault: Address,
    policy: Policy,
}

impl Fixture {
    fn new(balance: i128) -> Self {
        Self::with_executor_key(balance, None)
    }

    fn with_executor_key(balance: i128, key: Option<[u8; 32]>) -> Self {
        let env = Env::new_with_config(soroban_sdk::testutils::EnvTestConfig {
            capture_snapshot_at_drop: false,
        });
        env.ledger().set_timestamp(2 * WEEK_SECONDS + 10);
        env.mock_all_auths();
        let owner = Address::generate(&env);
        let executor = match key {
            Some(key) => Address::try_from_val(
                &env,
                &ScAddress::Account(AccountId(PublicKey::PublicKeyTypeEd25519(Uint256(key)))),
            )
            .unwrap(),
            None => Address::generate(&env),
        };
        let recipient = Address::generate(&env);
        let token = env
            .register_stellar_asset_contract_v2(owner.clone())
            .address();
        let messenger = env.register(bridge::TestMessenger, ());
        let policy = Policy {
            mandate_hash: BytesN::from_array(&env, &[1; 32]),
            per_payment_limit: 40,
            daily_budget: 60,
            weekly_budget: 60,
            total_budget: 100,
            valid_until: 5 * WEEK_SECONDS,
            recipients: vec![&env, recipient.clone()],
        };
        let vault = env.register(
            Vault,
            VaultArgs::__constructor(&owner, &executor, &token, &policy, &messenger, &vec![&env]),
        );
        let fixture = Self {
            env,
            owner,
            executor,
            recipient,
            token,
            messenger,
            vault,
            policy,
        };
        fixture.env.mock_auths(&[]);
        fixture.fund(balance);
        fixture
    }

    fn fund(&self, amount: i128) {
        token::StellarAssetClient::new(&self.env, &self.token)
            .mock_all_auths()
            .mint(&self.vault, &amount);
    }

    fn vault(&self) -> VaultClient<'_> {
        VaultClient::new(&self.env, &self.vault)
    }

    fn id(&self, byte: u8) -> BytesN<32> {
        BytesN::from_array(&self.env, &[byte; 32])
    }

    fn instance_ttl(&self) -> u32 {
        self.env
            .as_contract(&self.vault, || self.env.storage().instance().get_ttl())
    }

    fn try_payment(
        &self,
        signer: &Address,
        id: u8,
        version: u32,
        recipient: &Address,
        amount: i128,
        expires: u64,
    ) -> PaymentResult {
        let request_id = self.id(id);
        let request_hash = self.id(2);
        let decision_ref = self.id(3);
        let args = (
            &request_id,
            version,
            recipient,
            amount,
            expires,
            &request_hash,
            &decision_ref,
        );
        self.vault()
            .mock_auths(&[MockAuth {
                address: signer,
                invoke: &MockAuthInvoke {
                    contract: &self.vault,
                    fn_name: "pay",
                    args: args.into_val(&self.env),
                    sub_invokes: &[],
                },
            }])
            .try_pay(
                &request_id,
                &version,
                recipient,
                &amount,
                &expires,
                &request_hash,
                &decision_ref,
            )
    }

    fn pay(&self, id: u8, version: u32, amount: i128) -> PaymentResult {
        self.try_payment(
            &self.executor,
            id,
            version,
            &self.recipient,
            amount,
            self.env.ledger().timestamp() + 1000,
        )
    }

    fn owner_action<T>(
        &self,
        name: &str,
        args: impl IntoVal<Env, Vec<Val>>,
        action: impl FnOnce(VaultClient<'_>) -> T,
    ) -> T {
        action(self.vault().mock_auths(&[MockAuth {
            address: &self.owner,
            invoke: &MockAuthInvoke {
                contract: &self.vault,
                fn_name: name,
                args: args.into_val(&self.env),
                sub_invokes: &[],
            },
        }]))
    }
}

#[test]
fn only_executor_can_make_an_allowlisted_payment_once() {
    let fixture = Fixture::new(100);
    let expires = 3 * WEEK_SECONDS;
    assert!(fixture
        .try_payment(&fixture.owner, 1, 1, &fixture.recipient, 30, expires)
        .is_err());
    let other_recipient = Address::generate(&fixture.env);
    assert_eq!(
        fixture.try_payment(&fixture.executor, 1, 1, &other_recipient, 30, expires),
        Err(Ok(VaultError::RecipientDenied)),
    );
    assert_eq!(fixture.pay(1, 1, 30), Ok(Ok(())));
    assert_eq!(fixture.pay(1, 1, 29), Err(Ok(VaultError::AlreadyPaid)));
    assert!(fixture.vault().is_paid(&fixture.id(1)));
    let snapshot = fixture.vault().snapshot();
    assert_eq!(snapshot.policy_version, 1);
    assert_eq!(snapshot.week, 2);
    assert_eq!(
        (
            snapshot.weekly_spent,
            snapshot.total_spent,
            snapshot.balance
        ),
        (30, 30, 70)
    );
    assert_eq!(
        token::Client::new(&fixture.env, &fixture.token).balance(&fixture.recipient),
        30,
    );
}

#[test]
fn payment_to_the_vault_itself_does_not_charge_the_policy() {
    let fixture = Fixture::new(100);
    let policy = Policy {
        recipients: vec![
            &fixture.env,
            fixture.recipient.clone(),
            fixture.vault.clone(),
        ],
        ..fixture.policy.clone()
    };
    fixture.owner_action("configure", (1_u32, &policy), |vault| {
        vault.configure(&1, &policy);
    });
    let before = fixture.vault().snapshot();

    assert_eq!(
        fixture.try_payment(
            &fixture.executor,
            1,
            2,
            &fixture.vault,
            10,
            fixture.env.ledger().timestamp() + 60,
        ),
        Err(Ok(VaultError::RecipientDenied)),
    );
    assert_eq!(fixture.vault().snapshot(), before);
    assert!(!fixture.vault().is_paid(&fixture.id(1)));
    assert_eq!(fixture.pay(1, 2, 10), Ok(Ok(())));
}

#[test]
fn replay_stays_denied_after_the_paid_marker_expires() {
    let fixture = Fixture::new(100);
    assert_eq!(fixture.pay(1, 1, 10), Ok(Ok(())));

    let ledger = fixture.env.ledger();
    let sequence = ledger.sequence();
    let marker = StorageKey::Paid(fixture.id(1));
    let marker_ttl = || {
        fixture.env.as_contract(&fixture.vault, || {
            fixture.env.storage().persistent().get_ttl(&marker)
        })
    };
    let expires_at = sequence + marker_ttl();
    // Renew the vault instance while the existing marker still has its original TTL.
    ledger.set_sequence_number(sequence + (expires_at - sequence) / 2 + 1);
    fixture.owner_action("configure", (1_u32, &fixture.policy), |vault| {
        vault.configure(&1, &fixture.policy);
    });
    assert_eq!(ledger.sequence() + marker_ttl(), expires_at);
    ledger.set_sequence_number(expires_at + 1);

    assert_eq!(fixture.pay(1, 2, 10), Err(Ok(VaultError::AlreadyPaid)));
    assert!(fixture.vault().is_paid(&fixture.id(1)));
    assert_eq!(fixture.vault().snapshot().balance, 90);
    assert_eq!(fixture.pay(4, 2, 10), Ok(Ok(())));
    assert_eq!(fixture.vault().snapshot().balance, 80);
}

#[test]
fn owner_withdrawal_keeps_the_vault_live() {
    let fixture = Fixture::new(100);
    let initial_ttl = fixture.instance_ttl();
    let ledger = fixture.env.ledger();
    ledger.set_sequence_number(ledger.sequence() + initial_ttl / 2 + 1);

    fixture.owner_action("withdraw", (20_i128,), |vault| vault.withdraw(&20));

    assert_eq!(fixture.vault().snapshot().balance, 80);
    assert_eq!(fixture.instance_ttl(), initial_ttl);
}

#[test]
fn owner_withdrawal_rejects_nonpositive_amounts() {
    let fixture = Fixture::new(100);
    for amount in [0_i128, -1] {
        assert_eq!(
            fixture.owner_action("withdraw", (amount,), |vault| vault.try_withdraw(&amount)),
            Err(Ok(VaultError::InvalidAmount)),
        );
    }
    assert_eq!(fixture.vault().snapshot().balance, 100);
}

#[test]
fn payment_event_exposes_the_exact_receipt_fields() {
    let fixture = Fixture::new(100);
    assert_eq!(fixture.pay(1, 1, 30), Ok(Ok(())));
    let events = fixture
        .env
        .events()
        .all()
        .filter_by_contract(&fixture.vault);
    assert_eq!(events.events().len(), 1);
    let ContractEventBody::V0(event) = &events.events()[0].body;
    let symbol = |text: &str| ScVal::Symbol(ScSymbol(text.try_into().unwrap()));
    let bytes = |byte| ScVal::Bytes([byte; 32].to_vec().try_into().unwrap());
    assert_eq!(event.topics.as_slice(), [symbol("paid"), bytes(1)]);
    let ScVal::Map(Some(data)) = &event.data else {
        panic!("Expected payment event map")
    };
    let check_field = |key, expected| {
        let entry = data.iter().find(|entry| entry.key == symbol(key)).unwrap();
        assert_eq!(entry.val, expected);
    };
    assert_eq!(data.len(), 5);
    check_field("policy_version", ScVal::U32(1));
    check_field("recipient", fixture.recipient.clone().into());
    check_field("amount", ScVal::I128(Int128Parts { hi: 0, lo: 30 }));
    check_field("request_hash", bytes(2));
    check_field("decision_ref", bytes(3));
}

#[test]
fn caps_apply_and_periodic_counters_reset_at_the_week_boundary() {
    let fixture = Fixture::new(150);
    assert_eq!(fixture.pay(1, 1, 41), Err(Ok(VaultError::PerPaymentLimit)));
    assert_eq!(fixture.pay(1, 1, 40), Ok(Ok(())));
    assert_eq!(fixture.pay(2, 1, 20), Ok(Ok(())));
    assert_eq!(fixture.pay(3, 1, 1), Err(Ok(VaultError::WeeklyLimit)));
    fixture.env.ledger().set_timestamp(3 * WEEK_SECONDS);
    let snapshot = fixture.vault().snapshot();
    assert_eq!(
        (
            snapshot.week,
            snapshot.daily_spent,
            snapshot.weekly_spent,
            snapshot.total_spent
        ),
        (3, 0, 0, 60)
    );
    assert_eq!(fixture.pay(3, 1, 40), Ok(Ok(())));
    assert_eq!(fixture.pay(4, 1, 1), Err(Ok(VaultError::TotalLimit)));
    assert_eq!(fixture.vault().snapshot().balance, 50);
}

#[test]
fn daily_budget_resets_at_utc_midnight_and_survives_policy_changes() {
    let fixture = Fixture::new(150);
    let policy = Policy {
        daily_budget: 45,
        ..fixture.policy.clone()
    };
    fixture.owner_action("configure", (1_u32, &policy), |vault| {
        vault.configure(&1, &policy);
    });
    assert_eq!(fixture.pay(1, 2, 40), Ok(Ok(())));
    fixture.owner_action("configure", (2_u32, &policy), |vault| {
        vault.configure(&2, &policy);
    });
    assert_eq!(fixture.pay(2, 3, 6), Err(Ok(VaultError::DailyLimit)));
    assert_eq!(fixture.vault().snapshot().daily_spent, 40);
    assert!(!fixture.vault().is_paid(&fixture.id(2)));

    fixture.env.ledger().set_timestamp(15 * DAY_SECONDS);
    let snapshot = fixture.vault().snapshot();
    assert_eq!(
        (
            snapshot.day,
            snapshot.daily_spent,
            snapshot.weekly_spent,
            snapshot.total_spent
        ),
        (15, 0, 40, 40)
    );
    assert_eq!(fixture.pay(2, 3, 6), Ok(Ok(())));
    assert_eq!(fixture.vault().snapshot().daily_spent, 6);
}

#[test]
fn request_expiry_policy_expiry_and_positive_amount_are_enforced() {
    let fixture = Fixture::new(100);
    let now = fixture.env.ledger().timestamp();
    assert_eq!(
        fixture.try_payment(&fixture.executor, 1, 1, &fixture.recipient, 30, now),
        Err(Ok(VaultError::Expired)),
    );
    for amount in [0, -1] {
        assert_eq!(
            fixture.pay(1, 1, amount),
            Err(Ok(VaultError::InvalidAmount))
        );
    }
    fixture
        .env
        .ledger()
        .set_timestamp(fixture.policy.valid_until);
    assert_eq!(fixture.pay(1, 1, 30), Err(Ok(VaultError::Expired)));
    assert!(!fixture.vault().is_paid(&fixture.id(1)));
    assert_eq!(fixture.vault().snapshot().balance, 100);
}

#[test]
fn only_owner_can_configure_pause_revoke_rotate_and_withdraw() {
    let fixture = Fixture::new(100);
    let next_executor = Address::generate(&fixture.env);
    assert!(fixture.vault().try_configure(&1, &fixture.policy).is_err());
    assert!(fixture.vault().try_pause(&1).is_err());
    assert!(fixture.vault().try_revoke(&1).is_err());
    assert!(fixture
        .vault()
        .try_rotate_executor(&1, &next_executor)
        .is_err());
    assert!(fixture.vault().try_withdraw(&20).is_err());
    assert_eq!(fixture.pay(1, 1, 40), Ok(Ok(())));

    fixture.owner_action("pause", (1_u32,), |vault| vault.pause(&1));
    assert!(fixture.vault().snapshot().paused);
    assert_eq!(fixture.pay(2, 2, 15), Err(Ok(VaultError::Paused)));
    fixture.owner_action("configure", (2_u32, &fixture.policy), |vault| {
        vault.configure(&2, &fixture.policy)
    });
    assert!(!fixture.vault().snapshot().paused);
    assert_eq!(fixture.pay(2, 1, 15), Err(Ok(VaultError::StalePolicy)));
    assert_eq!(fixture.pay(2, 3, 21), Err(Ok(VaultError::WeeklyLimit)));
    assert_eq!(fixture.pay(2, 3, 20), Ok(Ok(())));

    fixture.owner_action("rotate_executor", (3_u32, &next_executor), |vault| {
        vault.rotate_executor(&3, &next_executor)
    });
    assert_eq!(fixture.vault().snapshot().executor, next_executor);
    assert!(fixture.pay(3, 4, 1).is_err());
    assert_eq!(
        fixture.try_payment(
            &next_executor,
            3,
            3,
            &fixture.recipient,
            1,
            3 * WEEK_SECONDS
        ),
        Err(Ok(VaultError::StalePolicy)),
    );
    fixture.owner_action("revoke", (4_u32,), |vault| vault.revoke(&4));
    assert_eq!(
        fixture.try_payment(
            &next_executor,
            3,
            5,
            &fixture.recipient,
            1,
            3 * WEEK_SECONDS
        ),
        Err(Ok(VaultError::Inactive)),
    );
    fixture.owner_action("withdraw", (20_i128,), |vault| vault.withdraw(&20));
    let snapshot = fixture.vault().snapshot();
    assert_eq!(snapshot.policy_version, 5);
    assert!(!snapshot.active);
    assert_eq!(
        (
            snapshot.weekly_spent,
            snapshot.total_spent,
            snapshot.balance
        ),
        (60, 60, 20)
    );
    assert_eq!(
        token::Client::new(&fixture.env, &fixture.token).balance(&fixture.owner),
        20
    );
}

#[test]
fn confirmed_policy_change_rejects_owner_actions_signed_for_an_older_version() {
    let fixture = Fixture::new(100);
    let revised = Policy {
        mandate_hash: fixture.id(4),
        ..fixture.policy.clone()
    };
    fixture.owner_action("configure", (1_u32, &revised), |vault| {
        vault.configure(&1, &revised)
    });
    let current = fixture.vault().snapshot();
    assert_eq!(current.policy_version, 2);
    assert_eq!(current.policy, revised);

    let stale = Err(Ok(VaultError::StalePolicy));
    let next_executor = Address::generate(&fixture.env);
    assert_eq!(
        fixture.owner_action("configure", (1_u32, &fixture.policy), |vault| {
            vault.try_configure(&1, &fixture.policy)
        }),
        stale
    );
    assert_eq!(
        fixture.owner_action("pause", (1_u32,), |vault| vault.try_pause(&1)),
        stale
    );
    assert_eq!(
        fixture.owner_action("revoke", (1_u32,), |vault| vault.try_revoke(&1)),
        stale
    );
    assert_eq!(
        fixture.owner_action("rotate_executor", (1_u32, &next_executor), |vault| {
            vault.try_rotate_executor(&1, &next_executor)
        }),
        stale
    );
    assert_eq!(fixture.vault().snapshot(), current);
}

#[test]
fn invalid_policy_cannot_replace_the_active_policy() {
    let fixture = Fixture::new(100);
    let mut many_recipients = Vec::new(&fixture.env);
    for _ in 0..65 {
        many_recipients.push_back(Address::generate(&fixture.env));
    }
    for policy in [
        Policy {
            per_payment_limit: 61,
            ..fixture.policy.clone()
        },
        Policy {
            daily_budget: 61,
            ..fixture.policy.clone()
        },
        Policy {
            weekly_budget: 101,
            ..fixture.policy.clone()
        },
        Policy {
            total_budget: i64::MAX as i128 + 1,
            ..fixture.policy.clone()
        },
        Policy {
            per_payment_limit: 0,
            ..fixture.policy.clone()
        },
        Policy {
            valid_until: fixture.env.ledger().timestamp(),
            ..fixture.policy.clone()
        },
        Policy {
            recipients: vec![&fixture.env],
            ..fixture.policy.clone()
        },
        Policy {
            recipients: vec![
                &fixture.env,
                fixture.recipient.clone(),
                fixture.recipient.clone(),
            ],
            ..fixture.policy.clone()
        },
        Policy {
            recipients: many_recipients,
            ..fixture.policy.clone()
        },
    ] {
        assert_eq!(
            fixture.owner_action("configure", (1_u32, &policy), |vault| vault
                .try_configure(&1, &policy)),
            Err(Ok(VaultError::InvalidPolicy)),
        );
    }
    let snapshot = fixture.vault().snapshot();
    assert_eq!(snapshot.policy_version, 1);
    assert_eq!(snapshot.policy, fixture.policy);
}

#[test]
fn failed_token_transfer_rolls_back_spending_and_replay_marker() {
    let fixture = Fixture::new(5);
    assert!(fixture.pay(1, 1, 15).is_err());
    assert!(!fixture.vault().is_paid(&fixture.id(1)));
    let snapshot = fixture.vault().snapshot();
    assert_eq!(
        (
            snapshot.weekly_spent,
            snapshot.total_spent,
            snapshot.balance
        ),
        (0, 0, 5)
    );
    fixture.fund(10);
    assert_eq!(fixture.pay(1, 1, 15), Ok(Ok(())));
    assert!(fixture.vault().is_paid(&fixture.id(1)));
    assert_eq!(fixture.vault().snapshot().balance, 0);
}

#[test]
fn vaults_sharing_a_token_have_isolated_balances_and_replay_markers() {
    let first = Fixture::new(100);
    let other_owner = Address::generate(&first.env);
    let other_executor = Address::generate(&first.env);
    let second = Fixture {
        vault: first.env.register(
            Vault,
            VaultArgs::__constructor(
                &other_owner,
                &other_executor,
                &first.token,
                &first.policy,
                &first.messenger,
                &vec![&first.env],
            ),
        ),
        env: first.env.clone(),
        owner: other_owner,
        executor: other_executor,
        recipient: first.recipient.clone(),
        token: first.token.clone(),
        messenger: first.messenger.clone(),
        policy: first.policy.clone(),
    };
    second.fund(90);
    assert_eq!(first.pay(1, 1, 30), Ok(Ok(())));
    assert!(!second.vault().is_paid(&second.id(1)));
    assert_eq!(second.vault().snapshot().balance, 90);
    assert!(second
        .try_payment(
            &first.executor,
            1,
            1,
            &second.recipient,
            20,
            3 * WEEK_SECONDS
        )
        .is_err());
    assert_eq!(second.pay(1, 1, 20), Ok(Ok(())));
    assert_eq!(first.vault().snapshot().balance, 70);
    assert_eq!(second.vault().snapshot().balance, 70);
    assert_eq!(first.vault().snapshot().total_spent, 30);
    assert_eq!(second.vault().snapshot().total_spent, 20);
}
