// ============================================================
// RE Platform — Advanced Rental Contract v2.1
// Hybrid Fee Model — مدمج بالكامل
// ============================================================

#![no_std]
use soroban_sdk::{
    contract, contracterror, contractimpl, contracttype,
    symbol_short, token::TokenClient,
    Address, BytesN, Env, String, Vec,
};

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------
const SECS_PER_DAY:          u64  = 86_400;
const GRACE_PERIOD_DAYS:     u64  = 5;
const LATE_FEE_PCT:          u64  = 5;        // 5% غرامة تأخير
const LATE_FEE_PLATFORM_PCT: u64  = 40;       // 40% من الغرامة لـ Platform
const LISTING_FEE:           i128 = 10_000_000; // 10 Pi رسم تسجيل
const TIER1_THRESHOLD:       i128 = 500_000_000;   // 500 Pi
const TIER2_THRESHOLD:       i128 = 2_000_000_000; // 2000 Pi
const TIER1_FEE_PCT:         u64  = 3;
const TIER2_FEE_PCT:         u64  = 2;
const TIER3_FEE_PCT:         u64  = 1;
const INSTANCE_TTL_EXTEND:   u32  = 518_400;
const INSTANCE_TTL_THRESHOLD:u32  = 17_280;
const PERSISTENT_TTL_EXTEND: u32  = 518_400;
const PERSISTENT_TTL_THRESHOLD: u32 = 17_280;

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------
#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum RentalError {
    NotInitialized        = 1,
    AlreadyInitialized    = 2,
    Unauthorized          = 3,
    PropertyNotFound      = 4,
    PropertyNotAvailable  = 5,
    RentalNotFound        = 6,
    AlreadyRented         = 7,
    InsufficientFunds     = 8,
    DepositAlreadyReleased= 9,
    RentalNotExpired      = 10,
    RentalExpired         = 11,
    InvalidAmount         = 12,
    InvalidDuration       = 13,
    AccessRevoked         = 14,
    NotDueYet             = 15,
    TokenNotSupported     = 16,
}

// ---------------------------------------------------------------------------
// Storage Keys
// ---------------------------------------------------------------------------
#[derive(Clone)]
#[contracttype]
pub enum RKey {
    Admin,
    PlatformWallet,
    Property(u64),
    Rental(u64),
    PropertyRental(u64),
    TenantRentals(Address),
    OwnerProperties(Address),
    NextPropertyId,
    NextRentalId,
    SupportedTokens,
    TotalRevenue,          // إجمالي دخل Platform
}

// ---------------------------------------------------------------------------
// Domain Types
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq, Debug)]
#[contracttype]
pub struct Property {
    pub property_id:    u64,
    pub owner:          Address,
    pub title:          String,
    pub location:       String,
    pub monthly_rent:   i128,
    pub deposit_amount: i128,
    pub token:          Address,
    pub is_available:   bool,
    pub created_at:     u64,
    pub legal_hash:     BytesN<32>,
}

#[derive(Clone, PartialEq, Debug)]
#[contracttype]
pub struct RentalAgreement {
    pub rental_id:          u64,
    pub property_id:        u64,
    pub owner:              Address,
    pub tenant:             Address,
    pub monthly_rent:       i128,
    pub deposit_amount:     i128,
    pub deposit_released:   bool,
    pub token:              Address,
    pub start_ts:           u64,
    pub end_ts:             u64,
    pub next_charge_ts:     u64,
    pub grace_end_ts:       u64,
    pub auto_renew:         bool,
    pub access_granted:     bool,
    pub late_fee_applied:   bool,
    pub total_paid:         i128,
    pub total_platform_fee: i128,  // إجمالي العمولة المدفوعة لـ Platform
    pub payment_count:      u32,
    pub created_at:         u64,
    pub agreement_hash:     BytesN<32>,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------
fn bump_instance(env: &Env) {
    env.storage().instance()
        .extend_ttl(INSTANCE_TTL_THRESHOLD, INSTANCE_TTL_EXTEND);
}

fn bump_persistent(env: &Env, key: &RKey) {
    env.storage().persistent()
        .extend_ttl(key, PERSISTENT_TTL_THRESHOLD, PERSISTENT_TTL_EXTEND);
}

fn get_admin(env: &Env) -> Address {
    env.storage().instance().get(&RKey::Admin).unwrap()
}

fn get_platform_wallet(env: &Env) -> Address {
    env.storage().instance().get(&RKey::PlatformWallet).unwrap()
}

fn next_property_id(env: &Env) -> u64 {
    let id: u64 = env.storage().instance()
        .get(&RKey::NextPropertyId).unwrap_or(0);
    env.storage().instance().set(&RKey::NextPropertyId, &(id + 1));
    id
}

fn next_rental_id(env: &Env) -> u64 {
    let id: u64 = env.storage().instance()
        .get(&RKey::NextRentalId).unwrap_or(0);
    env.storage().instance().set(&RKey::NextRentalId, &(id + 1));
    id
}

/// Hybrid Fee — حساب عمولة Platform حسب قيمة الإيجار
fn calc_platform_fee(monthly_rent: i128) -> i128 {
    let pct = if monthly_rent < TIER1_THRESHOLD {
        TIER1_FEE_PCT  // 3% للإيجارات الصغيرة
    } else if monthly_rent < TIER2_THRESHOLD {
        TIER2_FEE_PCT  // 2% للإيجارات المتوسطة
    } else {
        TIER3_FEE_PCT  // 1% للإيجارات الكبيرة
    };
    monthly_rent * pct as i128 / 100
}

fn add_platform_revenue(env: &Env, amount: i128) {
    let current: i128 = env.storage().instance()
        .get(&RKey::TotalRevenue).unwrap_or(0);
    env.storage().instance().set(&RKey::TotalRevenue, &(current + amount));
}

fn is_token_supported(env: &Env, token: &Address) -> bool {
    let tokens: Vec<Address> = env.storage().instance()
        .get(&RKey::SupportedTokens)
        .unwrap_or_else(|| Vec::new(env));
    for i in 0..tokens.len() {
        if &tokens.get(i).unwrap() == token { return true; }
    }
    false
}

// ---------------------------------------------------------------------------
// Contract
// ---------------------------------------------------------------------------
#[contract]
pub struct AdvancedRentalContract;

#[contractimpl]
impl AdvancedRentalContract {

    // ════════════════════════════════════════════════════════
    // INIT
    // ════════════════════════════════════════════════════════
    pub fn initialize(
        env:             Env,
        admin:           Address,
        platform_wallet: Address,
        initial_token:   Address,
    ) -> Result<(), RentalError> {
        if env.storage().instance().has(&RKey::Admin) {
            return Err(RentalError::AlreadyInitialized);
        }
        admin.require_auth();

        env.storage().instance().set(&RKey::Admin,          &admin);
        env.storage().instance().set(&RKey::PlatformWallet, &platform_wallet);
        env.storage().instance().set(&RKey::NextPropertyId, &0u64);
        env.storage().instance().set(&RKey::NextRentalId,   &0u64);
        env.storage().instance().set(&RKey::TotalRevenue,   &0i128);

        let mut tokens: Vec<Address> = Vec::new(&env);
        tokens.push_back(initial_token);
        env.storage().instance().set(&RKey::SupportedTokens, &tokens);

        bump_instance(&env);

        env.events().publish(
            (symbol_short!("init"),),
            (admin, platform_wallet),
        );
        Ok(())
    }

    // ════════════════════════════════════════════════════════
    // 1. تسجيل عقار — مع رسم التسجيل الفوري
    // ════════════════════════════════════════════════════════
    pub fn register_property(
        env:            Env,
        owner:          Address,
        title:          String,
        location:       String,
        monthly_rent:   i128,
        deposit_amount: i128,
        token:          Address,
        legal_hash:     BytesN<32>,
    ) -> Result<u64, RentalError> {
        owner.require_auth();

        if monthly_rent <= 0    { return Err(RentalError::InvalidAmount); }
        if deposit_amount < 0   { return Err(RentalError::InvalidAmount); }
        if !is_token_supported(&env, &token) {
            return Err(RentalError::TokenNotSupported);
        }

        // ① رسم التسجيل الفوري — Hybrid Fee
        let token_client     = TokenClient::new(&env, &token);
        let platform_wallet  = get_platform_wallet(&env);
        token_client.transfer(&owner, &platform_wallet, &LISTING_FEE);
        add_platform_revenue(&env, LISTING_FEE);

        let property_id = next_property_id(&env);
        let now         = env.ledger().timestamp();

        let property = Property {
            property_id,
            owner: owner.clone(),
            title,
            location: location.clone(),
            monthly_rent,
            deposit_amount,
            token,
            is_available: true,
            created_at: now,
            legal_hash,
        };

        let prop_key = RKey::Property(property_id);
        env.storage().persistent().set(&prop_key, &property);
        bump_persistent(&env, &prop_key);

        let op_key = RKey::OwnerProperties(owner.clone());
        let mut props: Vec<u64> = env.storage().persistent()
            .get(&op_key).unwrap_or_else(|| Vec::new(&env));
        props.push_back(property_id);
        env.storage().persistent().set(&op_key, &props);
        bump_persistent(&env, &op_key);

        bump_instance(&env);

        env.events().publish(
            (symbol_short!("prop_reg"),),
            (owner, property_id, monthly_rent, LISTING_FEE, location),
        );

        Ok(property_id)
    }

    // ════════════════════════════════════════════════════════
    // 2. توقيع عقد الإيجار
    //    - التأمين → Escrow في العقد
    //    - أول شهر → المالك (بعد خصم عمولة Tiered)
    // ════════════════════════════════════════════════════════
    pub fn sign_rental(
        env:             Env,
        tenant:          Address,
        property_id:     u64,
        duration_months: u64,
        auto_renew:      bool,
        agreement_hash:  BytesN<32>,
    ) -> Result<u64, RentalError> {
        tenant.require_auth();

        if duration_months == 0 { return Err(RentalError::InvalidDuration); }

        let prop_key = RKey::Property(property_id);
        let mut property: Property = env.storage().persistent()
            .get(&prop_key).ok_or(RentalError::PropertyNotFound)?;

        if !property.is_available { return Err(RentalError::PropertyNotAvailable); }

        if env.storage().persistent().has(&RKey::PropertyRental(property_id)) {
            return Err(RentalError::AlreadyRented);
        }

        let now         = env.ledger().timestamp();
        let month_secs  = 30 * SECS_PER_DAY;
        let period_end  = now + (duration_months * month_secs);
        let next_charge = now + month_secs;
        let grace_end   = next_charge + (GRACE_PERIOD_DAYS * SECS_PER_DAY);

        let token_client    = TokenClient::new(&env, &property.token);
        let contract_addr   = env.current_contract_address();
        let platform_wallet = get_platform_wallet(&env);

        // ① التأمين → محجوز في العقد (Escrow)
        if property.deposit_amount > 0 {
            token_client.transfer(&tenant, &contract_addr, &property.deposit_amount);
        }

        // ② أول شهر — Tiered Fee
        let platform_fee = calc_platform_fee(property.monthly_rent);
        let owner_amount = property.monthly_rent - platform_fee;

        token_client.transfer(&tenant, &property.owner,    &owner_amount);
        token_client.transfer(&tenant, &platform_wallet,   &platform_fee);
        add_platform_revenue(&env, platform_fee);

        let rental_id = next_rental_id(&env);

        let rental = RentalAgreement {
            rental_id,
            property_id,
            owner:              property.owner.clone(),
            tenant:             tenant.clone(),
            monthly_rent:       property.monthly_rent,
            deposit_amount:     property.deposit_amount,
            deposit_released:   false,
            token:              property.token.clone(),
            start_ts:           now,
            end_ts:             period_end,
            next_charge_ts:     next_charge,
            grace_end_ts:       grace_end,
            auto_renew,
            access_granted:     true,
            late_fee_applied:   false,
            total_paid:         property.monthly_rent + property.deposit_amount,
            total_platform_fee: platform_fee + LISTING_FEE,
            payment_count:      1,
            created_at:         now,
            agreement_hash,
        };

        let r_key = RKey::Rental(rental_id);
        env.storage().persistent().set(&r_key, &rental);
        bump_persistent(&env, &r_key);

        let pr_key = RKey::PropertyRental(property_id);
        env.storage().persistent().set(&pr_key, &rental_id);
        bump_persistent(&env, &pr_key);

        let tr_key = RKey::TenantRentals(tenant.clone());
        let mut rentals: Vec<u64> = env.storage().persistent()
            .get(&tr_key).unwrap_or_else(|| Vec::new(&env));
        rentals.push_back(rental_id);
        env.storage().persistent().set(&tr_key, &rentals);
        bump_persistent(&env, &tr_key);

        property.is_available = false;
        env.storage().persistent().set(&prop_key, &property);
        bump_persistent(&env, &prop_key);

        bump_instance(&env);

        // سجل قضائي دائم على البلوكشين
        env.events().publish(
            (symbol_short!("signed"),),
            (tenant, property_id, rental_id, property.monthly_rent,
             platform_fee, now, agreement_hash),
        );

        Ok(rental_id)
    }

    // ════════════════════════════════════════════════════════
    // 3. تحصيل الإيجار الشهري
    //    - Tiered Fee تلقائياً
    //    - غرامة تأخير بعد فترة السماح
    //    - إخلاء رقمي فوري عند الفشل
    // ════════════════════════════════════════════════════════
    pub fn collect_rent(
        env:       Env,
        caller:    Address,
        rental_id: u64,
    ) -> Result<i128, RentalError> {
        caller.require_auth();

        let r_key = RKey::Rental(rental_id);
        let mut rental: RentalAgreement = env.storage().persistent()
            .get(&r_key).ok_or(RentalError::RentalNotFound)?;

        let admin = get_admin(&env);
        if caller != rental.owner && caller != admin {
            return Err(RentalError::Unauthorized);
        }

        let now = env.ledger().timestamp();

        if now < rental.next_charge_ts {
            return Err(RentalError::NotDueYet);
        }

        // Auto_renew إيقاف → إخلاء رقمي
        if !rental.auto_renew {
            rental.access_granted = false;
            env.storage().persistent().set(&r_key, &rental);
            env.events().publish(
                (symbol_short!("evicted"),),
                (rental.tenant.clone(), rental_id, now),
            );
            return Err(RentalError::AccessRevoked);
        }

        // حساب المبلغ + غرامة تأخير إذا تجاوز فترة السماح
        let mut charge = rental.monthly_rent;
        let mut late_fee: i128 = 0;

        if now > rental.grace_end_ts {
            late_fee  = rental.monthly_rent * LATE_FEE_PCT as i128 / 100;
            charge   += late_fee;
            rental.late_fee_applied = true;
        }

        // Tiered Platform Fee
        let platform_fee = calc_platform_fee(rental.monthly_rent);
        let owner_amount = charge - platform_fee;

        let token_client    = TokenClient::new(&env, &rental.token);
        let contract_addr   = env.current_contract_address();
        let platform_wallet = get_platform_wallet(&env);

        // محاولة السحب من محفظة المستأجر
        let result = token_client.try_transfer_from(
            &contract_addr,
            &rental.tenant,
            &rental.owner,
            &owner_amount,
        );

        if result.is_err() {
            // فشل → إخلاء رقمي فوري
            rental.access_granted = false;
            rental.auto_renew     = false;
            env.storage().persistent().set(&r_key, &rental);
            env.events().publish(
                (symbol_short!("evicted"),),
                (rental.tenant.clone(), rental_id, now),
            );
            return Err(RentalError::InsufficientFunds);
        }

        // تحويل عمولة Platform
        token_client.transfer_from(
            &contract_addr,
            &rental.tenant,
            &platform_wallet,
            &platform_fee,
        );

        // 40% من الغرامة لـ Platform
        if late_fee > 0 {
            let platform_late = late_fee * LATE_FEE_PLATFORM_PCT as i128 / 100;
            token_client.transfer(&rental.owner, &platform_wallet, &platform_late);
            add_platform_revenue(&env, platform_late);
        }

        add_platform_revenue(&env, platform_fee);

        // تحديث العقد
        let month_secs          = 30 * SECS_PER_DAY;
        rental.next_charge_ts   = rental.next_charge_ts + month_secs;
        rental.grace_end_ts     = rental.next_charge_ts + (GRACE_PERIOD_DAYS * SECS_PER_DAY);
        rental.end_ts           = rental.next_charge_ts;
        rental.total_paid      += charge;
        rental.total_platform_fee += platform_fee;
        rental.payment_count   += 1;
        rental.late_fee_applied = false;
        rental.access_granted   = true;

        env.storage().persistent().set(&r_key, &rental);
        bump_persistent(&env, &r_key);
        bump_instance(&env);

        // سجل دفع — مرجع قضائي
        env.events().publish(
            (symbol_short!("rent_pd"),),
            (rental.tenant.clone(), rental_id, charge, platform_fee, late_fee, now),
        );

        Ok(charge)
    }

    // ════════════════════════════════════════════════════════
    // 4. تحرير التأمين — Admin فقط
    // ════════════════════════════════════════════════════════
    pub fn release_deposit(
        env:       Env,
        admin:     Address,
        rental_id: u64,
        to_tenant: bool,
    ) -> Result<(), RentalError> {
        admin.require_auth();
        if admin != get_admin(&env) { return Err(RentalError::Unauthorized); }

        let r_key = RKey::Rental(rental_id);
        let mut rental: RentalAgreement = env.storage().persistent()
            .get(&r_key).ok_or(RentalError::RentalNotFound)?;

        if rental.deposit_released   { return Err(RentalError::DepositAlreadyReleased); }
        if rental.deposit_amount == 0 { return Err(RentalError::InvalidAmount); }

        let token_client  = TokenClient::new(&env, &rental.token);
        let contract_addr = env.current_contract_address();
        let recipient     = if to_tenant { rental.tenant.clone() } else { rental.owner.clone() };

        token_client.transfer(&contract_addr, &recipient, &rental.deposit_amount);

        rental.deposit_released = true;
        env.storage().persistent().set(&r_key, &rental);
        bump_persistent(&env, &r_key);
        bump_instance(&env);

        env.events().publish(
            (symbol_short!("dep_rel"),),
            (admin, rental_id, recipient, rental.deposit_amount, to_tenant),
        );

        Ok(())
    }

    // ════════════════════════════════════════════════════════
    // 5. إنهاء العقد
    // ════════════════════════════════════════════════════════
    pub fn terminate_rental(
        env:       Env,
        caller:    Address,
        rental_id: u64,
    ) -> Result<(), RentalError> {
        caller.require_auth();

        let r_key = RKey::Rental(rental_id);
        let mut rental: RentalAgreement = env.storage().persistent()
            .get(&r_key).ok_or(RentalError::RentalNotFound)?;

        let admin = get_admin(&env);
        if caller != rental.owner && caller != rental.tenant && caller != admin {
            return Err(RentalError::Unauthorized);
        }

        rental.auto_renew     = false;
        rental.access_granted = false;
        env.storage().persistent().set(&r_key, &rental);
        bump_persistent(&env, &r_key);

        let prop_key = RKey::Property(rental.property_id);
        if let Some(mut property) = env.storage().persistent()
            .get::<_, Property>(&prop_key)
        {
            property.is_available = true;
            env.storage().persistent().set(&prop_key, &property);
            bump_persistent(&env, &prop_key);
        }

        env.storage().persistent().remove(&RKey::PropertyRental(rental.property_id));
        bump_instance(&env);

        env.events().publish(
            (symbol_short!("term"),),
            (caller, rental_id, env.ledger().timestamp()),
        );

        Ok(())
    }

    // ════════════════════════════════════════════════════════
    // 6. إضافة عملة جديدة — Multi-currency
    // ════════════════════════════════════════════════════════
    pub fn add_token(
        env:   Env,
        admin: Address,
        token: Address,
    ) -> Result<(), RentalError> {
        admin.require_auth();
        if admin != get_admin(&env) { return Err(RentalError::Unauthorized); }

        let mut tokens: Vec<Address> = env.storage().instance()
            .get(&RKey::SupportedTokens).unwrap_or_else(|| Vec::new(&env));
        tokens.push_back(token.clone());
        env.storage().instance().set(&RKey::SupportedTokens, &tokens);
        bump_instance(&env);

        env.events().publish((symbol_short!("tok_add"),), token);
        Ok(())
    }

    // ════════════════════════════════════════════════════════
    // QUERIES
    // ════════════════════════════════════════════════════════

    pub fn get_rental(env: Env, rental_id: u64)
        -> Result<RentalAgreement, RentalError>
    {
        env.storage().persistent().get(&RKey::Rental(rental_id))
            .ok_or(RentalError::RentalNotFound)
    }

    pub fn get_property(env: Env, property_id: u64)
        -> Result<Property, RentalError>
    {
        env.storage().persistent().get(&RKey::Property(property_id))
            .ok_or(RentalError::PropertyNotFound)
    }

    pub fn has_access(env: Env, tenant: Address, property_id: u64) -> bool {
        let rental_id: u64 = match env.storage().persistent()
            .get(&RKey::PropertyRental(property_id)) {
            Some(id) => id,
            None     => return false,
        };
        let rental: RentalAgreement = match env.storage().persistent()
            .get(&RKey::Rental(rental_id)) {
            Some(r) => r,
            None    => return false,
        };
        rental.tenant == tenant && rental.access_granted
    }

    pub fn is_in_grace_period(env: Env, rental_id: u64) -> bool {
        let rental: RentalAgreement = match env.storage().persistent()
            .get(&RKey::Rental(rental_id)) {
            Some(r) => r,
            None    => return false,
        };
        let now = env.ledger().timestamp();
        now >= rental.next_charge_ts && now <= rental.grace_end_ts
    }

    /// إجمالي دخل Platform — للـ Admin Dashboard
    pub fn get_platform_revenue(env: Env, admin: Address)
        -> Result<i128, RentalError>
    {
        admin.require_auth();
        if admin != get_admin(&env) { return Err(RentalError::Unauthorized); }
        Ok(env.storage().instance().get(&RKey::TotalRevenue).unwrap_or(0))
    }

    pub fn get_supported_tokens(env: Env) -> Vec<Address> {
        env.storage().instance()
            .get(&RKey::SupportedTokens)
            .unwrap_or_else(|| Vec::new(&env))
    }

    pub fn get_fee_preview(env: Env, monthly_rent: i128) -> (i128, i128, i128) {
        // (listing_fee, monthly_platform_fee, late_fee_if_applied)
        let _ = env;
        let platform_fee = calc_platform_fee(monthly_rent);
        let late_fee     = monthly_rent * LATE_FEE_PCT as i128 / 100;
        (LISTING_FEE, platform_fee, late_fee)
    }

    pub fn version(_env: Env) -> u32 { 21 }
}