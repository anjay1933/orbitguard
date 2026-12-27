#![no_std]
//! OrbitGuard — a policy vault for AI-agent payments on Stellar.
//!
//! The owner funds the vault and sets hard on-chain rules: a per-transaction
//! cap, a daily cap, a merchant allowlist, and an expiry timestamp. The
//! agent (a separate key the owner hands to an AI agent) can only pay
//! allowlisted merchants within those rules. The owner can revoke the agent
//! instantly or withdraw the remaining balance at any time. The agent never
//! holds the owner's keys and can never move funds outside the policy.

use soroban_sdk::{
    contract, contracterror, contractimpl, contracttype, symbol_short, token, Address, BytesN,
    Env,
};

#[derive(Clone)]
#[contracttype]
pub enum DataKey {
    Owner,
    Agent,
    Token,
    PerTxCap,
    DailyCap,
    Expiry,
    Revoked,
    SpentDay,
    SpentToday,
    Merchant(Address),
    TotalPaid,
    PayCount,
}

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum Error {
    InvalidAmount = 1,
    InvalidPolicy = 2,
    Revoked = 3,
    Expired = 4,
    MerchantNotAllowed = 5,
    OverPerTxCap = 6,
    OverDailyCap = 7,
    InsufficientBalance = 8,
}

const DAY_SECONDS: u64 = 86_400;

#[contract]
pub struct OrbitGuard;

#[contractimpl]
impl OrbitGuard {
    /// Create the vault. `expiry` is a Unix timestamp after which the agent
    /// can no longer pay (0 = no expiry).
    pub fn __constructor(
        env: Env,
        owner: Address,
        agent: Address,
        token: Address,
        per_tx_cap: i128,
        daily_cap: i128,
        expiry: u64,
    ) {
        if per_tx_cap <= 0 || daily_cap <= 0 {
            panic!("caps must be positive");
        }
        let s = env.storage().instance();
        s.set(&DataKey::Owner, &owner);
        s.set(&DataKey::Agent, &agent);
        s.set(&DataKey::Token, &token);
        s.set(&DataKey::PerTxCap, &per_tx_cap);
        s.set(&DataKey::DailyCap, &daily_cap);
        s.set(&DataKey::Expiry, &expiry);
        s.set(&DataKey::Revoked, &false);
        s.set(&DataKey::SpentDay, &0u64);
        s.set(&DataKey::SpentToday, &0i128);
        s.set(&DataKey::TotalPaid, &0i128);
        s.set(&DataKey::PayCount, &0u64);
    }

    // ---- owner actions -------------------------------------------------

    /// Owner funds the vault.
    pub fn deposit(env: Env, amount: i128) -> Result<(), Error> {
        let owner = Self::owner(env.clone());
        owner.require_auth();
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }
        let token = Self::token(env.clone());
        token::Client::new(&env, &token).transfer(
            &owner,
            &env.current_contract_address(),
            &amount,
        );
        env.events()
            .publish((symbol_short!("deposit"), owner), amount);
        Ok(())
    }

    /// Owner updates the spending policy.
    pub fn set_policy(
        env: Env,
        per_tx_cap: i128,
        daily_cap: i128,
        expiry: u64,
    ) -> Result<(), Error> {
        Self::owner(env.clone()).require_auth();
        if per_tx_cap <= 0 || daily_cap <= 0 {
            return Err(Error::InvalidPolicy);
        }
        let s = env.storage().instance();
        s.set(&DataKey::PerTxCap, &per_tx_cap);
        s.set(&DataKey::DailyCap, &daily_cap);
        s.set(&DataKey::Expiry, &expiry);
        env.events().publish(
            (symbol_short!("policy"),),
            (per_tx_cap, daily_cap, expiry),
        );
        Ok(())
    }

    /// Owner rotates the agent key (also clears a revocation).
    pub fn set_agent(env: Env, agent: Address) {
        Self::owner(env.clone()).require_auth();
        let s = env.storage().instance();
        s.set(&DataKey::Agent, &agent);
        s.set(&DataKey::Revoked, &false);
        env.events().publish((symbol_short!("agent"),), agent);
    }

    /// Owner adds or removes a merchant from the allowlist.
    pub fn allow_merchant(env: Env, merchant: Address, allowed: bool) {
        Self::owner(env.clone()).require_auth();
        env.storage()
            .instance()
            .set(&DataKey::Merchant(merchant.clone()), &allowed);
        env.events()
            .publish((symbol_short!("allow"), merchant), allowed);
    }

    /// Owner instantly disables agent payments.
    pub fn revoke(env: Env) {
        Self::owner(env.clone()).require_auth();
        env.storage().instance().set(&DataKey::Revoked, &true);
        env.events().publish((symbol_short!("revoke"),), true);
    }

    /// Owner re-enables agent payments after a revocation.
    pub fn unrevoke(env: Env) {
        Self::owner(env.clone()).require_auth();
        env.storage().instance().set(&DataKey::Revoked, &false);
        env.events().publish((symbol_short!("revoke"),), false);
    }

    /// Owner withdraws vault funds back to their own account.
    pub fn withdraw(env: Env, amount: i128) -> Result<(), Error> {
        let owner = Self::owner(env.clone());
        owner.require_auth();
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }
        if amount > Self::balance(env.clone()) {
            return Err(Error::InsufficientBalance);
        }
        let token = Self::token(env.clone());
        token::Client::new(&env, &token).transfer(
            &env.current_contract_address(),
            &owner,
            &amount,
        );
        env.events()
            .publish((symbol_short!("withdraw"), owner), amount);
        Ok(())
    }

    // ---- agent action --------------------------------------------------

    /// Agent pays an allowlisted merchant within the policy.
    /// `memo` is a 32-byte hash/reference (e.g. hash of an invoice or API
    /// request) recorded in the payment event for auditability.
    pub fn pay(
        env: Env,
        merchant: Address,
        amount: i128,
        memo: BytesN<32>,
    ) -> Result<(), Error> {
        Self::agent(env.clone()).require_auth();
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }
        let s = env.storage().instance();
        if s.get::<_, bool>(&DataKey::Revoked).unwrap_or(false) {
            return Err(Error::Revoked);
        }
        let expiry: u64 = s.get(&DataKey::Expiry).unwrap_or(0);
        if expiry != 0 && env.ledger().timestamp() > expiry {
            return Err(Error::Expired);
        }
        if !Self::is_allowed(env.clone(), merchant.clone()) {
            return Err(Error::MerchantNotAllowed);
        }
        let per_tx_cap: i128 = s.get(&DataKey::PerTxCap).unwrap_or(0);
        if amount > per_tx_cap {
            return Err(Error::OverPerTxCap);
        }
        // Daily window, keyed by UTC day of the ledger timestamp.
        let today = env.ledger().timestamp() / DAY_SECONDS;
        let spent_day: u64 = s.get(&DataKey::SpentDay).unwrap_or(0);
        let spent_today: i128 = if spent_day == today {
            s.get(&DataKey::SpentToday).unwrap_or(0)
        } else {
            0
        };
        let daily_cap: i128 = s.get(&DataKey::DailyCap).unwrap_or(0);
        if spent_today + amount > daily_cap {
            return Err(Error::OverDailyCap);
        }
        if amount > Self::balance(env.clone()) {
            return Err(Error::InsufficientBalance);
        }

        let token = Self::token(env.clone());
        token::Client::new(&env, &token).transfer(
            &env.current_contract_address(),
            &merchant,
            &amount,
        );

        s.set(&DataKey::SpentDay, &today);
        s.set(&DataKey::SpentToday, &(spent_today + amount));
        let total: i128 = s.get(&DataKey::TotalPaid).unwrap_or(0);
        s.set(&DataKey::TotalPaid, &(total + amount));
        let count: u64 = s.get(&DataKey::PayCount).unwrap_or(0);
        s.set(&DataKey::PayCount, &(count + 1));

        env.events()
            .publish((symbol_short!("pay"), merchant), (amount, memo));
        Ok(())
    }

    // ---- views ---------------------------------------------------------

    pub fn owner(env: Env) -> Address {
        env.storage().instance().get(&DataKey::Owner).unwrap()
    }

    pub fn agent(env: Env) -> Address {
        env.storage().instance().get(&DataKey::Agent).unwrap()
    }

    pub fn token(env: Env) -> Address {
        env.storage().instance().get(&DataKey::Token).unwrap()
    }

    /// (per_tx_cap, daily_cap, expiry, revoked)
    pub fn policy(env: Env) -> (i128, i128, u64, bool) {
        let s = env.storage().instance();
        (
            s.get(&DataKey::PerTxCap).unwrap_or(0),
            s.get(&DataKey::DailyCap).unwrap_or(0),
            s.get(&DataKey::Expiry).unwrap_or(0),
            s.get(&DataKey::Revoked).unwrap_or(false),
        )
    }

    pub fn spent_today(env: Env) -> i128 {
        let s = env.storage().instance();
        let today = env.ledger().timestamp() / DAY_SECONDS;
        let spent_day: u64 = s.get(&DataKey::SpentDay).unwrap_or(0);
        if spent_day == today {
            s.get(&DataKey::SpentToday).unwrap_or(0)
        } else {
            0
        }
    }

    pub fn balance(env: Env) -> i128 {
        let token = Self::token(env.clone());
        token::Client::new(&env, &token).balance(&env.current_contract_address())
    }

    pub fn is_allowed(env: Env, merchant: Address) -> bool {
        env.storage()
            .instance()
            .get(&DataKey::Merchant(merchant))
            .unwrap_or(false)
    }

    /// (total_paid, payment_count)
    pub fn stats(env: Env) -> (i128, u64) {
        let s = env.storage().instance();
        (
            s.get(&DataKey::TotalPaid).unwrap_or(0),
            s.get(&DataKey::PayCount).unwrap_or(0),
        )
    }
}

mod test;
