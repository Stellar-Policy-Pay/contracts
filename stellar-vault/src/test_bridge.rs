use super::Fixture;
use crate::{BridgeDestination, VaultError};
use soroban_sdk::{
    contract, contractimpl,
    testutils::{Events as _, Ledger as _, MockAuth, MockAuthInvoke},
    token, vec,
    xdr::{ContractEventBody, Int128Parts, ScSymbol, ScVal},
    Address, BytesN, Env, IntoVal,
};

fn bridge_destinations(env: &Env, recipient: BytesN<32>) -> soroban_sdk::Vec<BridgeDestination> {
    vec![
        env,
        BridgeDestination {
            domain: 26,
            recipient,
        },
    ]
}

fn configure_bridge(fixture: &Fixture, recipient: BytesN<32>, version: u32) {
    let destinations = bridge_destinations(&fixture.env, recipient);
    fixture.owner_action(
        "configure_v3",
        (version, &fixture.policy, &destinations),
        |vault| vault.configure_v3(&version, &fixture.policy, &destinations),
    );
}

fn try_bridge_pay(
    fixture: &Fixture,
    id: BytesN<32>,
    version: u32,
    domain: u32,
    recipient: BytesN<32>,
    amount: i128,
    max_fee: i128,
) -> Result<Result<(), soroban_sdk::ConversionError>, Result<VaultError, soroban_sdk::InvokeError>>
{
    let valid_until = fixture.env.ledger().timestamp() + 60;
    fixture
        .vault()
        .mock_auths(&[MockAuth {
            address: &fixture.executor,
            invoke: &MockAuthInvoke {
                contract: &fixture.vault,
                fn_name: "bridge_pay",
                args: (
                    &id,
                    version,
                    domain,
                    &recipient,
                    amount,
                    valid_until,
                    max_fee,
                    &fixture.id(8),
                    &fixture.id(9),
                )
                    .into_val(&fixture.env),
                sub_invokes: &[],
            },
        }])
        .try_bridge_pay(
            &id,
            &version,
            &domain,
            &recipient,
            &amount,
            &valid_until,
            &max_fee,
            &fixture.id(8),
            &fixture.id(9),
        )
}

#[test]
fn executor_bridge_pay_charges_budget_and_requires_an_allowed_destination() {
    let fixture = Fixture::new(100);
    let recipient = fixture.id(2);
    let denied = fixture.id(3);
    configure_bridge(&fixture, recipient.clone(), 1);
    let snapshot = fixture.vault().snapshot();
    assert_eq!(snapshot.policy_version, 2);
    assert_eq!(snapshot.bridge_destinations.len(), 1);
    assert_eq!(
        try_bridge_pay(&fixture, fixture.id(1), 2, 26, denied, 30, 10),
        Err(Ok(VaultError::DestinationDenied))
    );
    assert_eq!(
        try_bridge_pay(&fixture, fixture.id(1), 2, 26, recipient.clone(), 30, 10),
        Ok(Ok(()))
    );
    let events = fixture
        .env
        .events()
        .all()
        .filter_by_contract(&fixture.vault);
    let ContractEventBody::V0(event) = &events.events()[0].body;
    assert_eq!(
        event.topics.as_slice()[0],
        ScVal::Symbol(ScSymbol("bridge_paid".try_into().unwrap()))
    );
    let snapshot = fixture.vault().snapshot();
    assert_eq!(snapshot.weekly_spent, 30);
    assert_eq!(snapshot.daily_spent, 30);
    assert_eq!(snapshot.balance, 70);
    assert!(fixture.vault().is_paid(&fixture.id(1)));
    assert_eq!(
        try_bridge_pay(&fixture, fixture.id(1), 2, 26, recipient, 30, 10),
        Err(Ok(VaultError::AlreadyPaid))
    );
}

#[contract]
pub(super) struct TestMessenger;

#[contractimpl]
impl TestMessenger {
    #[allow(clippy::too_many_arguments)]
    pub fn deposit_for_burn(
        env: Env,
        caller: Address,
        amount: i128,
        destination_domain: u32,
        mint_recipient: BytesN<32>,
        token: Address,
        destination_caller: BytesN<32>,
        max_fee: i128,
        min_finality_threshold: u32,
    ) {
        caller.require_auth();
        assert_eq!(min_finality_threshold, 2_000);
        assert_eq!(destination_caller.to_array(), [0; 32]);
        assert_eq!(destination_domain, 26);
        assert_eq!(max_fee, 10);
        let messenger = env.current_contract_address();
        let usdc = token::Client::new(&env, &token);
        assert_eq!(usdc.allowance(&caller, &messenger), amount);
        usdc.transfer_from(&messenger, &caller, &messenger, &amount);
        usdc.burn(&messenger, &amount);

        // Exercise rollback after the allowance, debit, and burn have run.
        assert_ne!(mint_recipient.to_array(), [4; 32]);
    }
}

#[test]
fn owner_signs_exact_bridge_withdrawal_and_receipt_records_the_burn_intent() {
    let fixture = Fixture::new(101);
    let id = fixture.id(1);
    let recipient = fixture.id(2);
    let domain = 26_u32;
    let valid_until = fixture.env.ledger().timestamp() + 60;
    assert!(fixture
        .vault()
        .try_bridge_withdraw(&id, &50, &domain, &recipient, &10, &valid_until)
        .is_err());
    fixture.owner_action(
        "bridge_withdraw",
        (&id, 50_i128, domain, &recipient, 10_i128, valid_until),
        |vault| vault.bridge_withdraw(&id, &50, &domain, &recipient, &10, &valid_until),
    );

    let events = fixture
        .env
        .events()
        .all()
        .filter_by_contract(&fixture.vault);
    let ContractEventBody::V0(event) = &events.events()[0].body;
    let symbol = |text: &str| ScVal::Symbol(ScSymbol(text.try_into().unwrap()));
    let bytes = |byte| ScVal::Bytes([byte; 32].to_vec().try_into().unwrap());
    assert_eq!(events.events().len(), 1);
    assert_eq!(
        event.topics.as_slice(),
        [symbol("bridge_withdrawal"), bytes(1)]
    );
    let ScVal::Map(Some(data)) = &event.data else {
        panic!("Expected withdrawal event map")
    };
    let check_field = |key, expected| {
        let entry = data.iter().find(|entry| entry.key == symbol(key)).unwrap();
        assert_eq!(entry.val, expected);
    };
    assert_eq!(data.len(), 4);
    check_field("amount", ScVal::I128(Int128Parts { hi: 0, lo: 50 }));
    check_field("destination_domain", ScVal::U32(domain));
    check_field("max_fee", ScVal::I128(Int128Parts { hi: 0, lo: 10 }));
    check_field("mint_recipient", bytes(2));

    assert_eq!(fixture.vault().snapshot().balance, 51);
    assert_eq!(fixture.vault().snapshot().daily_spent, 0);
    let usdc = token::Client::new(&fixture.env, &fixture.token);
    assert_eq!(usdc.allowance(&fixture.vault, &fixture.messenger), 0);
    assert_eq!(
        fixture.owner_action(
            "bridge_withdraw",
            (&id, 50_i128, domain, &recipient, 10_i128, valid_until),
            |vault| vault.try_bridge_withdraw(&id, &50, &domain, &recipient, &10, &valid_until),
        ),
        Err(Ok(VaultError::AlreadyBridged)),
    );
}

#[test]
fn bridge_withdrawal_reverts_the_allowance_and_can_retry_after_a_failed_burn() {
    let fixture = Fixture::new(100);
    let id = fixture.id(1);
    let valid_until = fixture.env.ledger().timestamp() + 60;
    let withdraw = |recipient: &BytesN<32>| {
        fixture.owner_action(
            "bridge_withdraw",
            (&id, 50_i128, 26_u32, recipient, 10_i128, valid_until),
            |vault| vault.try_bridge_withdraw(&id, &50, &26, recipient, &10, &valid_until),
        )
    };
    assert!(withdraw(&fixture.id(4)).is_err());
    assert_eq!(fixture.vault().snapshot().balance, 100);
    let usdc = token::Client::new(&fixture.env, &fixture.token);
    assert_eq!(usdc.allowance(&fixture.vault, &fixture.messenger), 0);

    assert_eq!(withdraw(&fixture.id(2)), Ok(Ok(())));
    assert_eq!(fixture.vault().snapshot().balance, 50);
}

#[test]
fn bridge_withdrawal_keeps_the_vault_live() {
    let fixture = Fixture::new(100);
    let initial_ttl = fixture.instance_ttl();
    let ledger = fixture.env.ledger();
    ledger.set_sequence_number(ledger.sequence() + initial_ttl / 2 + 1);

    let (id, recipient) = (fixture.id(1), fixture.id(2));
    let valid_until = ledger.timestamp() + 60;
    fixture.owner_action(
        "bridge_withdraw",
        (&id, 50_i128, 26_u32, &recipient, 10_i128, valid_until),
        |vault| vault.bridge_withdraw(&id, &50, &26, &recipient, &10, &valid_until),
    );

    assert_eq!(fixture.vault().snapshot().balance, 50);
    assert_eq!(fixture.instance_ttl(), initial_ttl);
}

#[test]
fn bridge_withdrawal_rejects_unrepresentable_amounts_and_invalid_destinations() {
    let fixture = Fixture::new(100);
    let now = fixture.env.ledger().timestamp();
    let id = fixture.id(1);
    for (amount, domain, recipient, fee, valid_until, expected) in [
        (0, 26, fixture.id(2), 0, now + 60, VaultError::InvalidAmount),
        (
            31,
            26,
            fixture.id(2),
            0,
            now + 60,
            VaultError::InvalidAmount,
        ),
        (
            30,
            26,
            fixture.id(2),
            1,
            now + 60,
            VaultError::InvalidAmount,
        ),
        (
            30,
            26,
            fixture.id(2),
            30,
            now + 60,
            VaultError::InvalidAmount,
        ),
        (
            30,
            27,
            fixture.id(2),
            0,
            now + 60,
            VaultError::InvalidDestination,
        ),
        (
            30,
            26,
            fixture.id(0),
            0,
            now + 60,
            VaultError::InvalidDestination,
        ),
        (30, 26, fixture.id(2), 0, now, VaultError::Expired),
    ] {
        assert_eq!(
            fixture.owner_action(
                "bridge_withdraw",
                (&id, amount, domain, &recipient, fee, valid_until),
                |vault| vault.try_bridge_withdraw(
                    &id,
                    &amount,
                    &domain,
                    &recipient,
                    &fee,
                    &valid_until
                ),
            ),
            Err(Ok(expected)),
        );
    }
    assert_eq!(fixture.vault().snapshot().balance, 100);
}
