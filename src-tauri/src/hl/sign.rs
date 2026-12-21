//! Signing Hyperliquid exchange actions with the API wallet.
//!
//! A line-by-line translation of `hyperliquid/utils/signing.py` from
//! Hyperliquid's official Python SDK (v0.24.0): the action is MessagePack
//! encoded (field order matters), the nonce and vault flag are appended, the
//! keccak of that becomes the "connectionId" of a phantom `Agent` struct, and
//! that struct is signed with EIP-712 under the "Exchange" domain (chain id
//! 1337). The tests at the bottom check every byte against signatures the SDK
//! itself produced.

use alloy::primitives::{keccak256, B256, U256};
use alloy::signers::{local::PrivateKeySigner, SignerSync};
use serde::Serialize;

#[derive(Serialize, Clone, Debug)]
pub struct Limit {
    pub tif: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct Trigger {
    #[serde(rename = "isMarket")]
    pub is_market: bool,
    #[serde(rename = "triggerPx")]
    pub trigger_px: String,
    pub tpsl: String,
}

/// `{"limit": {...}}` or `{"trigger": {...}}`. A struct with two optional
/// fields rather than an enum, so MessagePack and JSON encode it identically.
#[derive(Serialize, Clone, Debug)]
pub struct OrderType {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<Limit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trigger: Option<Trigger>,
}

#[derive(Serialize, Clone, Debug)]
pub struct OrderWire {
    pub a: u32,
    pub b: bool,
    pub p: String,
    pub s: String,
    pub r: bool,
    pub t: OrderType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub c: Option<String>,
}

#[derive(Serialize, Clone, Debug)]
pub struct Builder {
    pub b: String,
    pub f: u32,
}

#[derive(Serialize, Clone, Debug)]
pub struct OrderAction {
    #[serde(rename = "type")]
    pub kind: String,
    pub orders: Vec<OrderWire>,
    pub grouping: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub builder: Option<Builder>,
}

#[derive(Serialize, Clone, Debug)]
pub struct LeverageAction {
    #[serde(rename = "type")]
    pub kind: String,
    pub asset: u32,
    #[serde(rename = "isCross")]
    pub is_cross: bool,
    pub leverage: u32,
}

#[derive(Serialize, Clone, Debug)]
pub struct CancelWire {
    pub a: u32,
    pub o: u64,
}

#[derive(Serialize, Clone, Debug)]
pub struct CancelAction {
    #[serde(rename = "type")]
    pub kind: String,
    pub cancels: Vec<CancelWire>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Sig {
    pub r: String,
    pub s: String,
    pub v: u8,
}

/// The SDK's `float_to_wire`: at most 8 decimals, no trailing zeros, never
/// an exponent. Refuses a number that 8 decimals cannot hold exactly.
pub fn float_to_wire(x: f64) -> Result<String, String> {
    let rounded = format!("{x:.8}");
    let back: f64 = rounded.parse().map_err(|_| "bad number".to_string())?;
    if (back - x).abs() >= 1e-12 {
        return Err(format!("{x} has more than 8 decimals"));
    }
    let mut s = rounded;
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" {
        s = "0".into();
    }
    Ok(s)
}

/// Price rounding Hyperliquid accepts for perps: 5 significant figures and
/// at most `6 - sz_decimals` decimals (the SDK's `_slippage_price`).
pub fn round_px(px: f64, sz_decimals: u32) -> f64 {
    if px <= 0.0 {
        return 0.0;
    }
    let mag = px.abs().log10().floor() as i32;
    let sig = 10f64.powi(4 - mag);
    let five = (px * sig).round() / sig;
    let dec = (6i32 - sz_decimals as i32).max(0);
    let p = 10f64.powi(dec);
    (five * p).round() / p
}

/// Spot prices: 5 significant figures and at most `8 - sz_decimals` decimals.
pub fn round_px_spot(px: f64, sz_decimals: u32) -> f64 {
    if px <= 0.0 {
        return 0.0;
    }
    let mag = px.abs().log10().floor() as i32;
    let sig = 10f64.powi(4 - mag);
    let five = (px * sig).round() / sig;
    let dec = (8i32 - sz_decimals as i32).max(0);
    let p = 10f64.powi(dec);
    (five * p).round() / p
}

/// `{"type":"twapOrder","twap":{a,b,s,r,m,t}}`.
#[derive(Serialize, Clone, Debug)]
pub struct TwapWire {
    pub a: u32,
    pub b: bool,
    pub s: String,
    pub r: bool,
    pub m: u32,
    pub t: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct TwapAction {
    #[serde(rename = "type")]
    pub kind: String,
    pub twap: TwapWire,
}

#[derive(Serialize, Clone, Debug)]
pub struct TwapCancelAction {
    #[serde(rename = "type")]
    pub kind: String,
    pub a: u32,
    pub t: u64,
}

pub fn round_sz(sz: f64, sz_decimals: u32) -> f64 {
    let p = 10f64.powi(sz_decimals as i32);
    (sz * p).round() / p
}

/// keccak(msgpack(action) ‖ nonce ‖ vault flag).
pub fn action_hash<T: Serialize>(action: &T, nonce: u64) -> Result<B256, String> {
    let mut data = rmp_serde::to_vec_named(action).map_err(|e| e.to_string())?;
    data.extend_from_slice(&nonce.to_be_bytes());
    data.push(0); // no vault / sub-account
    Ok(keccak256(&data))
}

fn eip712_digest(domain_name: &str, chain_id: u64, struct_hash: B256) -> B256 {
    let dom_type = keccak256(b"EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)");
    let mut d = Vec::with_capacity(160);
    d.extend_from_slice(dom_type.as_slice());
    d.extend_from_slice(keccak256(domain_name.as_bytes()).as_slice());
    d.extend_from_slice(keccak256(b"1").as_slice());
    d.extend_from_slice(&U256::from(chain_id).to_be_bytes::<32>());
    d.extend_from_slice(&[0u8; 32]); // verifyingContract = 0x0
    let domain = keccak256(&d);
    let mut m = Vec::with_capacity(66);
    m.extend_from_slice(&[0x19, 0x01]);
    m.extend_from_slice(domain.as_slice());
    m.extend_from_slice(struct_hash.as_slice());
    keccak256(&m)
}

fn to_sig(sig: alloy::primitives::Signature) -> Sig {
    Sig { r: format!("{:#x}", sig.r()), s: format!("{:#x}", sig.s()), v: 27 + sig.v() as u8 }
}

/// Sign an exchange (L1) action with the API wallet.
pub fn sign_l1<T: Serialize>(key: &PrivateKeySigner, action: &T, nonce: u64, mainnet: bool) -> Result<Sig, String> {
    let hash = action_hash(action, nonce)?;
    let agent_type = keccak256(b"Agent(string source,bytes32 connectionId)");
    let mut s = Vec::with_capacity(96);
    s.extend_from_slice(agent_type.as_slice());
    s.extend_from_slice(keccak256(if mainnet { b"a" } else { b"b" }).as_slice());
    s.extend_from_slice(hash.as_slice());
    let digest = eip712_digest("Exchange", 1337, keccak256(&s));
    key.sign_hash_sync(&digest).map(to_sig).map_err(|e| e.to_string())
}


// ------------------------------------------------------------ user-signed

fn u256_word(x: u64) -> [u8; 32] {
    U256::from(x).to_be_bytes::<32>()
}

fn addr_word(a: &str) -> Result<[u8; 32], String> {
    let addr: alloy::primitives::Address = a.parse().map_err(|_| format!("{a} is not an address"))?;
    let mut w = [0u8; 32];
    w[12..].copy_from_slice(addr.as_slice());
    Ok(w)
}

/// EIP-712 digest of `HyperliquidTransaction:ApproveAgent`, the message the
/// user's own wallet signs to let a trading key act for it. `chain_id` is the
/// wallet's active chain (the action's `signatureChainId`).
pub fn approve_agent_digest(chain_id: u64, hyperliquid_chain: &str, agent: &str, name: &str, nonce: u64) -> Result<B256, String> {
    let th = keccak256(b"HyperliquidTransaction:ApproveAgent(string hyperliquidChain,address agentAddress,string agentName,uint64 nonce)");
    let mut d = Vec::with_capacity(160);
    d.extend_from_slice(th.as_slice());
    d.extend_from_slice(keccak256(hyperliquid_chain.as_bytes()).as_slice());
    d.extend_from_slice(&addr_word(agent)?);
    d.extend_from_slice(keccak256(name.as_bytes()).as_slice());
    d.extend_from_slice(&u256_word(nonce));
    Ok(eip712_digest("HyperliquidSignTransaction", chain_id, keccak256(&d)))
}

/// EIP-712 digest of `HyperliquidTransaction:ApproveBuilderFee`.
pub fn approve_builder_digest(chain_id: u64, hyperliquid_chain: &str, max_fee_rate: &str, builder: &str, nonce: u64) -> Result<B256, String> {
    let th = keccak256(b"HyperliquidTransaction:ApproveBuilderFee(string hyperliquidChain,string maxFeeRate,address builder,uint64 nonce)");
    let mut d = Vec::with_capacity(160);
    d.extend_from_slice(th.as_slice());
    d.extend_from_slice(keccak256(hyperliquid_chain.as_bytes()).as_slice());
    d.extend_from_slice(keccak256(max_fee_rate.as_bytes()).as_slice());
    d.extend_from_slice(&addr_word(builder)?);
    d.extend_from_slice(&u256_word(nonce));
    Ok(eip712_digest("HyperliquidSignTransaction", chain_id, keccak256(&d)))
}

/// Split a 65-byte wallet signature (0x… hex) into Hyperliquid's {r, s, v}
/// and recover the address that signed `digest`.
pub fn split_and_recover(sig_hex: &str, digest: &B256) -> Result<(Sig, alloy::primitives::Address), String> {
    let raw = alloy::hex::decode(sig_hex.trim_start_matches("0x")).map_err(|_| "The wallet returned a signature that is not hex.".to_string())?;
    if raw.len() != 65 {
        return Err("The wallet returned a signature of the wrong length.".into());
    }
    let sig = alloy::primitives::Signature::try_from(raw.as_slice()).map_err(|e| format!("Unreadable signature: {e}"))?;
    let who = sig.recover_address_from_prehash(digest).map_err(|e| format!("Could not recover the signer: {e}"))?;
    Ok((to_sig(sig), who))
}

#[cfg(test)]
mod tests {
    //! Expected values were produced by Hyperliquid's own Python SDK
    //! (hyperliquid-python-sdk 0.24.0, utils/signing.py) with this throwaway
    //! test key, which holds nothing.
    use super::*;

    const KEY: &str = "0x0123456789012345678901234567890123456789012345678901234567890123";

    fn key() -> PrivateKeySigner {
        KEY.parse().unwrap()
    }
    fn lim(tif: &str) -> OrderType {
        OrderType { limit: Some(Limit { tif: tif.into() }), trigger: None }
    }
    fn trig(px: &str, tpsl: &str) -> OrderType {
        OrderType { limit: None, trigger: Some(Trigger { is_market: true, trigger_px: px.into(), tpsl: tpsl.into() }) }
    }
    fn o(a: u32, b: bool, p: &str, s: &str, r: bool, t: OrderType) -> OrderWire {
        OrderWire { a, b, p: p.into(), s: s.into(), r, t, c: None }
    }

    #[test]
    fn address_matches_sdk() {
        assert_eq!(format!("{}", key().address()), "0x14791697260E4c9A71f18484C9f997B308e59325");
    }

    #[test]
    fn float_to_wire_matches_sdk() {
        for (x, want) in [(1670.1, "1670.1"), (0.0147, "0.0147"), (61000.0, "61000"), (64050.5, "64050.5"), (0.00012345, "0.00012345"), (100.0, "100"), (1e-8, "0.00000001")] {
            assert_eq!(float_to_wire(x).unwrap(), want, "{x}");
        }
        assert!(float_to_wire(0.123456789).is_err());
    }

    #[test]
    fn ioc_order_hash_and_signatures_match_sdk() {
        let a = OrderAction { kind: "order".into(), orders: vec![o(4, true, "1670.1", "0.0147", false, lim("Ioc"))], grouping: "na".into(), builder: None };
        assert_eq!(format!("{:x}", action_hash(&a, 1700000000000).unwrap()), "4acafd9c8abbc161776588812c25b32a2c7705ee699b8c03544a9b8f84db9ce2");
        let m = sign_l1(&key(), &a, 1700000000000, true).unwrap();
        assert_eq!(m, Sig { r: "0x1844a361fce437b6e5fa4242082818116b1c0ce286e46d2448afd7d30a882944".into(), s: "0x24128091d144659b5658e09b098444e3a49c043c390f76634a3cce9f26873b8e".into(), v: 27 });
        let t = sign_l1(&key(), &a, 1700000000000, false).unwrap();
        assert_eq!(t, Sig { r: "0xf0d7c1819e33da60858597368a4a4a26fc075479b30b62bc4cdce0c2ae101673".into(), s: "0x113557e6d0ac8dd21628d2d801cca6bbaadd055afb7e6442d3d2df19c3e098d3".into(), v: 28 });
    }

    #[test]
    fn entry_with_stop_target_and_builder_matches_sdk() {
        let a = OrderAction {
            kind: "order".into(),
            orders: vec![
                o(0, false, "61000", "0.001", false, lim("Gtc")),
                o(0, true, "64050.5", "0.001", true, trig("64050.5", "sl")),
                o(0, true, "55000", "0.001", true, trig("55000", "tp")),
            ],
            grouping: "normalTpsl".into(),
            builder: Some(Builder { b: "0x00000000000000000000000000000000000000aa".into(), f: 50 }),
        };
        let t = sign_l1(&key(), &a, 1700000000123, false).unwrap();
        assert_eq!(t, Sig { r: "0x6331a2e6a291d0fd9eed9588ec15b5b2104ec2fbb07c7561e43d87ddc50b09aa".into(), s: "0x192efbdf9c5524489290bf298aa02800115264f45ccbe201f87e74518363e0e8".into(), v: 28 });
    }

    #[test]
    fn leverage_and_cancel_match_sdk() {
        let l = LeverageAction { kind: "updateLeverage".into(), asset: 1, is_cross: false, leverage: 3 };
        let t = sign_l1(&key(), &l, 1700000000456, false).unwrap();
        assert_eq!(t, Sig { r: "0xb893e459fb53a93709e585cc90e2fe851d3f82665f0f175f30648bcb28d82dc5".into(), s: "0x208b61ceef07af883e7208d06ec6a18d66d4e0863240af7a17574f4123a02537".into(), v: 27 });
        let c = CancelAction { kind: "cancel".into(), cancels: vec![CancelWire { a: 1, o: 123456 }] };
        let t = sign_l1(&key(), &c, 1700000000789, false).unwrap();
        assert_eq!(t.r, "0x9396902493f263626301474af801bdd1b27e845e95705ed2060e82e10cd520f1");
        assert_eq!(t.s, "0x56cca77e06a8e226029082d073cf8598046295aca2c29952f5287e332913307a");
    }

    #[test]
    fn price_rounding_like_sdk() {
        assert_eq!(round_px(61826.37, 5), 61826.0);
        assert_eq!(round_px(1752.716, 4), 1752.7);
        assert_eq!(round_px(21.01456, 2), 21.015);
        assert_eq!(round_px(0.0574731, 0), 0.057473);
        assert_eq!(round_sz(0.0147123, 4), 0.0147);
    }

    #[test]
    fn approve_agent_and_builder_match_sdk() {
        // The SDK signs user actions with signatureChainId 0x66eee. The agent
        // signature is cross-checked with Foundry's `cast wallet sign --data`
        // over the same EIP-712 typed data.
        let d = approve_agent_digest(0x66eee, "Testnet", "0x00000000000000000000000000000000000000bb", "BotBun", 1700000001000).unwrap();
        let sig = key().sign_hash_sync(&d).map(to_sig).unwrap();
        assert_eq!(sig, Sig { r: "0x2f881e0bf9d43bbffc330ae8a69f8c504265faba42da0c1ec8e4b1f37dacf02f".into(), s: "0x6f468838928531af2ecf82abcb2f98d55692f926103822a62fff678c9490cf8f".into(), v: 28 });
        let b = approve_builder_digest(0x66eee, "Testnet", "0.05%", "0x00000000000000000000000000000000000000aa", 1700000002000).unwrap();
        let sig = key().sign_hash_sync(&b).map(to_sig).unwrap();
        assert_eq!(sig, Sig { r: "0x9e008b99e76720d89935ace6164824c336e74fae311433f876906db2c1fcf416".into(), s: "0x51b98c52e1a34af2ffc630ec5aad7ff0c3bb4914a6d0f78c42d6830aa557ec56".into(), v: 27 });
    }

    #[test]
    fn wallet_signature_recovers_the_signer() {
        let d = approve_agent_digest(42161, "Testnet", "0x00000000000000000000000000000000000000bb", "BotBun", 1700000001000).unwrap();
        let raw = key().sign_hash_sync(&d).unwrap();
        let hex = format!("0x{}", alloy::hex::encode(raw.as_bytes()));
        let (sig, who) = split_and_recover(&hex, &d).unwrap();
        assert_eq!(who, key().address());
        assert!(sig.v == 27 || sig.v == 28);
    }
}
