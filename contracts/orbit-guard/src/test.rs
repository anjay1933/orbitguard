#![cfg(test)]

use super::*;
use soroban_sdk::testutils::{Address as _, Ledger};
use soroban_sdk::{token, Address, BytesN, Env};

struct Fixture {
    env: Env,
    client: OrbitGuardClient<'static>,
    token: token::Client<'static>,
    owner: Address,
    agent: Address,
    merchant: Address,
    stranger: Address,
}

fn setup() -> Fixture {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_timestamp(1_700_000_000);

    let owner = Address::generate(&env);
    let agent = Address::generate(&env);
    let merchant = Address::generate(&env);
    let stranger = Address::generate(&env);

    // Native-style asset administered by owner, minted to owner.
    let sac = env.register_stellar_asset_contract_v2(owner.clone());
    let token_id = sac.address();
    let token_admin = token::StellarAssetClient::new(&env, &token_id);
    token_admin.mint(&owner, &10_000);

    // per-tx cap 100, daily cap 250, no expiry
    let contract_id = env.register(
        OrbitGuard,
        (owner.clone(), agent.clone(), token_id.clone(), 100i128, 250i128, 0u64),
    );
    let client = OrbitGuardClient::new(&env, &contract_id);
    client.deposit(&1_000);
    client.allow_merchant(&merchant, &true);

    Fixture {
        token: token::Client::new(&env, &token_id),
        env,
        client,
        owner,
        agent,
        merchant,
        stranger,
    }
}

fn memo(env: &Env) -> BytesN<32> {
    BytesN::from_array(env, &[7u8; 32])
}

#[test]
fn happy_path_pay_within_policy() {
    let f = setup();
    f.client.pay(&f.merchant, &60, &memo(&f.env));
    assert_eq!(f.token.balance(&f.merchant), 60);
    assert_eq!(f.client.balance(), 940);
    assert_eq!(f.client.spent_today(), 60);
    assert_eq!(f.client.stats(), (60, 1));
}

#[test]
fn rejects_over_per_tx_cap() {
    let f = setup();
    let res = f.client.try_pay(&f.merchant, &101, &memo(&f.env));
    assert_eq!(res, Err(Ok(Error::OverPerTxCap)));
    assert_eq!(f.token.balance(&f.merchant), 0);
}

#[test]
fn rejects_non_allowlisted_merchant() {
    let f = setup();
    let res = f.client.try_pay(&f.stranger, &10, &memo(&f.env));
    assert_eq!(res, Err(Ok(Error::MerchantNotAllowed)));
}

#[test]
fn daily_cap_accumulates_and_resets_next_day() {
    let f = setup();
    f.client.pay(&f.merchant, &100, &memo(&f.env));
    f.client.pay(&f.merchant, &100, &memo(&f.env));
    // 200 spent, +100 would exceed the 250 daily cap
    let res = f.client.try_pay(&f.merchant, &100, &memo(&f.env));
    assert_eq!(res, Err(Ok(Error::OverDailyCap)));
    // +50 exactly hits the cap and succeeds
    f.client.pay(&f.merchant, &50, &memo(&f.env));
    assert_eq!(f.client.spent_today(), 250);
    // Next UTC day resets the window
    f.env.ledger().set_timestamp(1_700_000_000 + 86_400);
    assert_eq!(f.client.spent_today(), 0);
    f.client.pay(&f.merchant, &100, &memo(&f.env));
    assert_eq!(f.client.spent_today(), 100);
}

#[test]
fn revoke_blocks_and_unrevoke_restores() {
    let f = setup();
    f.client.revoke();
    let res = f.client.try_pay(&f.merchant, &10, &memo(&f.env));
    assert_eq!(res, Err(Ok(Error::Revoked)));
    f.client.unrevoke();
    f.client.pay(&f.merchant, &10, &memo(&f.env));
    assert_eq!(f.token.balance(&f.merchant), 10);
}

#[test]
fn expiry_blocks_payments() {
    let f = setup();
    f.client.set_policy(&100, &250, &1_700_000_100);
    f.env.ledger().set_timestamp(1_700_000_101);
    let res = f.client.try_pay(&f.merchant, &10, &memo(&f.env));
    assert_eq!(res, Err(Ok(Error::Expired)));
}

#[test]
fn withdraw_returns_funds_to_owner() {
    let f = setup();
    f.client.pay(&f.merchant, &40, &memo(&f.env));
    f.client.withdraw(&960);
    assert_eq!(f.client.balance(), 0);
    assert_eq!(f.token.balance(&f.owner), 10_000 - 40);
    let res = f.client.try_withdraw(&1);
    assert_eq!(res, Err(Ok(Error::InsufficientBalance)));
}

#[test]
fn removing_merchant_blocks_payment() {
    let f = setup();
    f.client.allow_merchant(&f.merchant, &false);
    assert!(!f.client.is_allowed(&f.merchant));
    let res = f.client.try_pay(&f.merchant, &10, &memo(&f.env));
    assert_eq!(res, Err(Ok(Error::MerchantNotAllowed)));
}

#[test]
fn rejects_zero_amount() {
    let f = setup();
    let res = f.client.try_pay(&f.merchant, &0, &memo(&f.env));
    assert_eq!(res, Err(Ok(Error::InvalidAmount)));
}
