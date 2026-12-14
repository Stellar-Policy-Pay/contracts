use super::{Fixture, PaymentResult, DAY_SECONDS};
use crate::{Policy, VaultError, X402Approval};
use ed25519_dalek::{Signer as _, SigningKey};
use soroban_sdk::{
    address_payload::AddressPayload,
    auth::{Context, ContractContext},
    symbol_short,
    testutils::{Address as _, Events as _, Ledger},
    token, vec,
    xdr::{
        Hash, HashIdPreimage, HashIdPreimageSorobanAuthorization, InvokeContractArgs, Limits,
        ScVal, SorobanAddressCredentials, SorobanAuthorizationEntry, SorobanAuthorizedFunction,
        SorobanAuthorizedInvocation, SorobanCredentials, WriteXdr,
    },
    Address, Bytes, BytesN, IntoVal, TryFromVal, Val,
};

struct MerchantPayment {
    fixture: Fixture,
    signing_key: SigningKey,
}

impl MerchantPayment {
    fn new(balance: i128) -> Self {
        let signing_key = SigningKey::from_bytes(&[15; 32]);
        let fixture =
            Fixture::with_executor_key(balance, Some(signing_key.verifying_key().to_bytes()));
        Self {
            fixture,
            signing_key,
        }
    }

    fn approval(&self, id: u8, version: u32) -> X402Approval {
        X402Approval {
            decision_ref: self.fixture.id(3),
            policy_version: version,
            request_hash: self.fixture.id(2),
            request_id: self.fixture.id(id),
            signature: BytesN::from_array(&self.fixture.env, &[0; 64]),
            valid_until: self.fixture.env.ledger().timestamp() + 60,
        }
    }

    fn auth_entry(
        &self,
        nonce: i64,
        function: &str,
        arguments: &[ScVal],
        mut approval: X402Approval,
    ) -> SorobanAuthorizationEntry {
        let fixture = &self.fixture;
        let env = &fixture.env;
        let root_invocation = SorobanAuthorizedInvocation {
            function: SorobanAuthorizedFunction::ContractFn(InvokeContractArgs {
                contract_address: (&fixture.token).into(),
                function_name: function.try_into().unwrap(),
                args: arguments.to_vec().try_into().unwrap(),
            }),
            sub_invocations: Default::default(),
        };
        let signature_expiration_ledger = env.ledger().sequence() + 20;
        let preimage = HashIdPreimage::SorobanAuthorization(HashIdPreimageSorobanAuthorization {
            network_id: Hash(env.ledger().network_id().to_array()),
            nonce,
            signature_expiration_ledger,
            invocation: root_invocation.clone(),
        });
        let soroban_payload = env.crypto().sha256(&Bytes::from_slice(
            env,
            &preimage.to_xdr(Limits::none()).unwrap(),
        ));
        let input = [
            b"SPP_X402_V1".as_slice(),
            &soroban_payload.to_array(),
            &approval.request_id.to_array(),
            &approval.request_hash.to_array(),
            &approval.decision_ref.to_array(),
            &approval.policy_version.to_be_bytes(),
            &approval.valid_until.to_be_bytes(),
        ]
        .concat();
        let digest = env.crypto().sha256(&Bytes::from_slice(env, &input));
        let signed = self.signing_key.sign(digest.to_array().as_slice());
        approval.signature = BytesN::from_array(env, &signed.to_bytes());
        let signature: Val = approval.into_val(env);
        SorobanAuthorizationEntry {
            credentials: SorobanCredentials::Address(SorobanAddressCredentials {
                address: (&fixture.vault).into(),
                nonce,
                signature_expiration_ledger,
                signature: ScVal::try_from_val(env, &signature).unwrap(),
            }),
            root_invocation,
        }
    }

    fn sign_transfer(
        &self,
        nonce: i64,
        recipient: &Address,
        amount: i128,
        approval: X402Approval,
    ) -> SorobanAuthorizationEntry {
        self.auth_entry(
            nonce,
            "transfer",
            &[
                self.fixture.vault.clone().into(),
                recipient.clone().into(),
                amount.into(),
            ],
            approval,
        )
    }

    fn token(&self) -> token::Client<'_> {
        token::Client::new(&self.fixture.env, &self.fixture.token)
    }

    fn legacy_payment(&self, id: u8, version: u32, amount: i128) -> PaymentResult {
        let fixture = &self.fixture;
        fixture.vault().mock_all_auths().try_pay(
            &fixture.id(id),
            &version,
            &fixture.recipient,
            &amount,
            &(fixture.env.ledger().timestamp() + 60),
            &fixture.id(5),
            &fixture.id(6),
        )
    }
}

#[test]
fn direct_usdc_transfer_charges_daily_budget_and_preserves_exact_x402_receipt() {
    let payment = MerchantPayment::new(100);
    let fixture = &payment.fixture;
    let policy = Policy {
        daily_budget: 45,
        ..fixture.policy.clone()
    };
    fixture.owner_action("configure", (1_u32, &policy), |vault| {
        vault.configure(&1, &policy);
    });
    assert_eq!(payment.legacy_payment(1, 2, 25), Ok(Ok(())));
    let reused_request = payment.sign_transfer(11, &fixture.recipient, 5, payment.approval(1, 2));
    assert!(payment
        .token()
        .set_auths(&[reused_request])
        .try_transfer(&fixture.vault, &fixture.recipient, &5)
        .is_err());

    let auth = payment.sign_transfer(1, &fixture.recipient, 20, payment.approval(2, 2));
    payment
        .token()
        .set_auths(&[auth])
        .transfer(&fixture.vault, &fixture.recipient, &20);
    let events = fixture.env.events().all();
    assert_eq!(events.filter_by_contract(&fixture.vault).events().len(), 0);
    assert_eq!(events.filter_by_contract(&fixture.token).events().len(), 1);

    assert!(fixture.vault().is_paid(&fixture.id(2)));
    let snapshot = fixture.vault().snapshot();
    assert_eq!(
        (
            snapshot.daily_spent,
            snapshot.weekly_spent,
            snapshot.total_spent
        ),
        (45, 45, 45)
    );
    assert_eq!(snapshot.balance, 55);
    assert_eq!(
        payment.legacy_payment(2, 2, 1),
        Err(Ok(VaultError::AlreadyPaid))
    );
    assert_eq!(
        payment.legacy_payment(3, 2, 1),
        Err(Ok(VaultError::DailyLimit))
    );

    let over_cap = payment.sign_transfer(2, &fixture.recipient, 1, payment.approval(3, 2));
    assert!(payment
        .token()
        .set_auths(&[over_cap])
        .try_transfer(&fixture.vault, &fixture.recipient, &1)
        .is_err());
    assert!(!fixture.vault().is_paid(&fixture.id(3)));
    fixture.env.ledger().set_timestamp(15 * DAY_SECONDS);
    let next_day = payment.sign_transfer(3, &fixture.recipient, 1, payment.approval(3, 2));
    payment
        .token()
        .set_auths(&[next_day])
        .transfer(&fixture.vault, &fixture.recipient, &1);
    assert_eq!(fixture.vault().snapshot().daily_spent, 1);
}

#[test]
fn x402_payment_to_the_vault_itself_does_not_charge_the_policy() {
    let payment = MerchantPayment::new(100);
    let fixture = &payment.fixture;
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

    let approval = payment.sign_transfer(1, &fixture.vault, 10, payment.approval(1, 2));
    assert!(payment
        .token()
        .set_auths(&[approval])
        .try_transfer(&fixture.vault, &fixture.vault, &10)
        .is_err());
    assert_eq!(fixture.vault().snapshot(), before);
    assert!(!fixture.vault().is_paid(&fixture.id(1)));

    let approval = payment.sign_transfer(2, &fixture.recipient, 10, payment.approval(1, 2));
    payment
        .token()
        .set_auths(&[approval])
        .transfer(&fixture.vault, &fixture.recipient, &10);
    assert_eq!(fixture.vault().snapshot().balance, 90);
}

#[test]
fn x402_proof_cannot_approve_an_allowance_or_transfer_to_an_unapproved_recipient() {
    let payment = MerchantPayment::new(100);
    let fixture = &payment.fixture;
    let recipient = Address::generate(&fixture.env);
    let auth = payment.sign_transfer(1, &recipient, 10, payment.approval(1, 1));
    assert!(payment
        .token()
        .set_auths(&[auth])
        .try_transfer(&fixture.vault, &recipient, &10)
        .is_err());

    let ledger = fixture.env.ledger().sequence();
    let auth = payment.auth_entry(
        2,
        "approve",
        &[
            fixture.vault.clone().into(),
            fixture.recipient.clone().into(),
            10_i128.into(),
            ScVal::U32(ledger),
        ],
        payment.approval(2, 1),
    );
    assert!(payment
        .token()
        .set_auths(&[auth])
        .try_approve(&fixture.vault, &fixture.recipient, &10, &ledger)
        .is_err());
    assert_eq!(
        payment
            .token()
            .allowance(&fixture.vault, &fixture.recipient),
        0
    );
    assert_eq!(fixture.vault().snapshot().balance, 100);
    assert_eq!(fixture.vault().snapshot().daily_spent, 0);
}

#[test]
fn x402_authorization_rejects_calls_outside_the_expected_transfer_context() {
    let payment = MerchantPayment::new(100);
    let fixture = &payment.fixture;
    let env = &fixture.env;
    let transfer = ContractContext {
        contract: fixture.token.clone(),
        fn_name: symbol_short!("transfer"),
        args: (&fixture.vault, &fixture.recipient, 10_i128).into_val(env),
    };
    for (case, contexts) in [
        ("empty context", vec![env]),
        (
            "multiple invocations",
            vec![
                env,
                Context::Contract(transfer.clone()),
                Context::Contract(transfer.clone()),
            ],
        ),
        (
            "different token contract",
            vec![
                env,
                Context::Contract(ContractContext {
                    contract: fixture.messenger.clone(),
                    ..transfer.clone()
                }),
            ],
        ),
        (
            "missing transfer arguments",
            vec![
                env,
                Context::Contract(ContractContext {
                    args: vec![env],
                    ..transfer.clone()
                }),
            ],
        ),
        (
            "extra transfer arguments",
            vec![
                env,
                Context::Contract(ContractContext {
                    args: (&fixture.vault, &fixture.recipient, 10_i128, 0_u32).into_val(env),
                    ..transfer.clone()
                }),
            ],
        ),
        (
            "invalid transfer argument types",
            vec![
                env,
                Context::Contract(ContractContext {
                    args: (0_u32, &fixture.recipient, 10_i128).into_val(env),
                    ..transfer.clone()
                }),
            ],
        ),
        (
            "another sending account",
            vec![
                env,
                Context::Contract(ContractContext {
                    args: (&fixture.owner, &fixture.recipient, 10_i128).into_val(env),
                    ..transfer
                }),
            ],
        ),
    ] {
        assert_eq!(
            env.try_invoke_contract_check_auth::<VaultError>(
                &fixture.vault,
                &fixture.id(0),
                payment.approval(1, 1).into_val(env),
                &contexts,
            ),
            Err(Ok(VaultError::InvalidPaymentAuthorization)),
            "{case}",
        );
    }
    assert_eq!(fixture.vault().snapshot().daily_spent, 0);
    assert!(!fixture.vault().is_paid(&fixture.id(1)));
}

#[test]
fn x402_rejects_the_old_signer_after_executor_rotation() {
    let payment = MerchantPayment::new(100);
    let fixture = &payment.fixture;
    let signing_key = SigningKey::from_bytes(&[17; 32]);
    let next_executor = Address::from_payload(
        &fixture.env,
        AddressPayload::AccountIdPublicKeyEd25519(BytesN::from_array(
            &fixture.env,
            &signing_key.verifying_key().to_bytes(),
        )),
    );
    fixture.owner_action("rotate_executor", (1_u32, &next_executor), |vault| {
        vault.rotate_executor(&1, &next_executor)
    });

    let proof = payment.sign_transfer(1, &fixture.recipient, 10, payment.approval(1, 2));
    assert!(payment
        .token()
        .set_auths(&[proof])
        .try_transfer(&fixture.vault, &fixture.recipient, &10)
        .is_err());
    assert!(!fixture.vault().is_paid(&fixture.id(1)));
    assert_eq!(fixture.vault().snapshot().balance, 100);

    let updated = MerchantPayment {
        signing_key,
        ..payment
    };
    let fixture = &updated.fixture;
    let proof = updated.sign_transfer(1, &fixture.recipient, 10, updated.approval(1, 2));
    updated
        .token()
        .set_auths(&[proof])
        .transfer(&fixture.vault, &fixture.recipient, &10);
    assert!(fixture.vault().is_paid(&fixture.id(1)));
    assert_eq!(fixture.vault().snapshot().balance, 90);
}

#[test]
fn x402_requires_an_ed25519_executor() {
    let payment = MerchantPayment::new(100);
    let fixture = &payment.fixture;
    let next_executor = Address::generate(&fixture.env);
    fixture.owner_action("rotate_executor", (1_u32, &next_executor), |vault| {
        vault.rotate_executor(&1, &next_executor)
    });
    let proof = payment.sign_transfer(1, &fixture.recipient, 10, payment.approval(1, 2));
    assert!(payment
        .token()
        .set_auths(&[proof])
        .try_transfer(&fixture.vault, &fixture.recipient, &10)
        .is_err());
    assert!(!fixture.vault().is_paid(&fixture.id(1)));
}

#[test]
fn x402_authorization_rolls_back_with_the_asset_transfer_and_stops_at_revocation() {
    let payment = MerchantPayment::new(5);
    let fixture = &payment.fixture;
    let auth = payment.sign_transfer(1, &fixture.recipient, 10, payment.approval(1, 1));
    assert!(payment
        .token()
        .set_auths(core::slice::from_ref(&auth))
        .try_transfer(&fixture.vault, &fixture.recipient, &10)
        .is_err());
    assert!(!fixture.vault().is_paid(&fixture.id(1)));
    fixture.fund(20);
    payment
        .token()
        .set_auths(&[auth])
        .transfer(&fixture.vault, &fixture.recipient, &10);

    let pending = payment.sign_transfer(2, &fixture.recipient, 1, payment.approval(2, 1));
    fixture.owner_action("revoke", (1_u32,), |vault| vault.revoke(&1));
    assert!(payment
        .token()
        .set_auths(&[pending])
        .try_transfer(&fixture.vault, &fixture.recipient, &1)
        .is_err());
    assert!(!fixture.vault().is_paid(&fixture.id(2)));
    assert_eq!(fixture.vault().snapshot().balance, 15);
}
