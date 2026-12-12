//! Mobile MoneroPayment / MoneroClaim v1 wire format (GPL-3.0-or-later).
use crate::monero_amount::{atomic, xmr};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use std::collections::BTreeMap;
use zeroize::Zeroizing;
pub const CLAIM_HEADER: &str = "XMR claim link — anyone with this link can claim the funds\n";
const COMPAT: &str = "\n\nClaim with another wallet:\n";
pub struct Payment {
    pub address: String,
    pub network: String,
    pub amount: Option<u64>,
    pub note: String,
}
pub struct Claim {
    pub payment: Payment,
    pub height: u64,
    pub seed: Zeroizing<String>,
}
pub enum Message {
    Request(Payment),
    Claim(Claim),
}
fn invalid() -> String {
    "Invalid Monero payment link.".into()
}
pub fn address_network(address: &str) -> Result<String, String> {
    if !matches!(address.len(), 95 | 106) {
        return Err(invalid());
    }
    let alphabet = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let mut data = Vec::with_capacity(77);
    for block in address.as_bytes().chunks(11) {
        let size = match block.len() {
            11 => 8,
            7 => 5,
            4 => 3,
            _ => return Err(invalid()),
        };
        let mut number = 0u64;
        for c in block {
            let digit = alphabet.iter().position(|v| v == c).ok_or_else(invalid)?;
            number = number
                .checked_mul(58)
                .and_then(|n| n.checked_add(digit as u64))
                .ok_or_else(invalid)?;
        }
        if size < 8 && number >= 1u64 << (size * 8) {
            return Err(invalid());
        }
        data.extend_from_slice(&number.to_be_bytes()[8 - size..]);
    }
    let network = match data.first() {
        Some(18 | 19 | 42) => "MAINNET",
        Some(24 | 25 | 36) => "STAGENET",
        Some(53 | 54 | 63) => "TESTNET",
        _ => return Err(invalid()),
    };
    let integrated = matches!(data[0], 19 | 25 | 54);
    if data.len() != if integrated { 77 } else { 69 } {
        return Err(invalid());
    }
    use tiny_keccak::Hasher;
    let mut h = tiny_keccak::Keccak::v256();
    h.update(&data[..data.len() - 4]);
    let mut hash = [0; 32];
    h.finalize(&mut hash);
    if hash[..4] != data[data.len() - 4..] {
        return Err(invalid());
    }
    for key in [&data[1..33], &data[33..65]] {
        let bytes = <[u8; 32]>::try_from(key).unwrap();
        let point = curve25519_dalek::edwards::CompressedEdwardsY(bytes)
            .decompress()
            .ok_or_else(invalid)?;
        if point.compress().as_bytes() != key || point.is_small_order() {
            return Err(invalid());
        }
    }
    Ok(network.into())
}
pub fn note(value: &str) -> Result<String, String> {
    if value.len() > 960
        || value.chars().any(|c| {
            c.is_control() && c != '\n'
                || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        || value.contains(COMPAT)
    {
        return Err("Use a note of at most 960 bytes without hidden control characters.".into());
    }
    Ok(value.into())
}
fn encode(value: &str) -> String {
    percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC).to_string()
}
fn decode(value: &str) -> Result<String, String> {
    if !value.is_ascii() {
        return Err(invalid());
    }
    let bytes = value.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'%'
            && (i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit())
        {
            return Err(invalid());
        }
    }
    percent_encoding::percent_decode_str(&value.replace('+', " "))
        .decode_utf8()
        .map(|s| s.into_owned())
        .map_err(|_| invalid())
}
fn fields(value: &str) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for pair in value.split('&') {
        let (k, v) = pair.split_once('=').ok_or_else(invalid)?;
        if k.is_empty() || out.insert(decode(k)?, decode(v)?).is_some() {
            return Err(invalid());
        }
    }
    Ok(out)
}
impl Payment {
    pub fn new(address: &str, amount: Option<u64>, description: &str) -> Result<Self, String> {
        if amount == Some(0) {
            return Err(invalid());
        }
        Ok(Self {
            address: address.into(),
            network: address_network(address)?,
            amount,
            note: note(description)?,
        })
    }
    pub fn uri(&self) -> String {
        let mut fields = Vec::new();
        if let Some(n) = self.amount {
            fields.push(format!("tx_amount={}", xmr(n)));
        }
        if !self.note.is_empty() {
            fields.push(format!("tx_description={}", encode(&self.note)));
        }
        format!(
            "monero:{}{}{}",
            self.address,
            if fields.is_empty() { "" } else { "?" },
            fields.join("&")
        )
    }
    pub fn body(&self) -> String {
        format!("XMR payment request\n{}", self.uri())
    }
    pub fn parse(uri: &str) -> Result<Self, String> {
        if uri.len() > 8192
            || uri.chars().any(char::is_control)
            || uri.contains('#')
            || !uri
                .get(..7)
                .is_some_and(|s| s.eq_ignore_ascii_case("monero:"))
        {
            return Err(invalid());
        }
        let rest = &uri[7..];
        let (a, f) = rest.split_once('?').unwrap_or((rest, ""));
        let mut p = Self::new(a, None, "")?;
        if rest.contains('?') {
            let f = fields(f)?;
            for (k, v) in f {
                match k.as_str() {
                    "tx_amount" => p.amount = Some(atomic(&v)?),
                    "tx_description" => p.note = note(&v)?,
                    "recipient_name" => {
                        if v.len() > 1024
                            || v.chars().any(|c| {
                                c.is_control()
                                    || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                            })
                        {
                            return Err(invalid());
                        }
                    }
                    _ => return Err(invalid()),
                }
            }
        }
        Ok(p)
    }
}
impl Claim {
    pub fn new(payment: Payment, height: u64, seed: Zeroizing<String>) -> Result<Self, String> {
        if payment.amount.is_none()
            || !payment.note.is_empty()
            || height > 100000000
            || seed.len() < 100
            || seed.len() > 400
            || seed.split(' ').count() != 25
            || seed
                .split(' ')
                .any(|s| s.is_empty() || !s.bytes().all(|c| c.is_ascii_lowercase()))
        {
            return Err(invalid());
        }
        Ok(Self {
            payment,
            height,
            seed,
        })
    }
    pub fn id(&self) -> String {
        openssl::sha::sha256(
            format!("{}:{}", self.payment.network, self.payment.address).as_bytes(),
        )
        .iter()
        .map(|n| format!("{n:02x}"))
        .collect()
    }
    pub fn uri(&self) -> Zeroizing<String> {
        Zeroizing::new(format!(
            "monogram-xmr:claim?v=1&network={}&height={}&address={}&amount={}#{}",
            self.payment.network,
            self.height,
            self.payment.address,
            xmr(self.payment.amount.unwrap()),
            B64.encode(self.seed.as_bytes())
        ))
    }
    pub fn compatibility(&self) -> Zeroizing<String> {
        Zeroizing::new(format!(
            "Claim with another wallet:\n{}Restore a separate Monero wallet using this Legacy (25 words) recovery phrase:\n{}\nNetwork: {}\nRestore height: {}\nAfter syncing, send its available balance to your own wallet. Anyone with this recovery phrase can spend the funds; do not reuse this wallet.",
            if self.payment.network == "MAINNET" {
                format!(
                    "monero-wallet:?seed={}&height={}\n\n",
                    self.seed.replace(' ', "+"),
                    self.height
                )
            } else {
                String::new()
            },
            self.seed.as_str(),
            self.payment.network,
            self.height
        ))
    }
    pub fn body(&self, description: &str) -> Result<Zeroizing<String>, String> {
        let n = note(description)?;
        Ok(Zeroizing::new(format!(
            "{CLAIM_HEADER}{}{}\n\n{}",
            self.uri().as_str(),
            if n.is_empty() { n } else { format!("\n\n{n}") },
            self.compatibility().as_str()
        )))
    }
    pub fn parse(uri: &str) -> Result<Self, String> {
        if uri.len() > 2048 {
            return Err(invalid());
        }
        let rest = uri
            .strip_prefix("monogram-xmr:claim?")
            .ok_or_else(invalid)?;
        let (q, s) = rest.split_once('#').ok_or_else(invalid)?;
        let f = fields(q)?;
        if f.len() != 5 || f.get("v").map(String::as_str) != Some("1") {
            return Err(invalid());
        }
        let height = f.get("height").ok_or_else(invalid)?;
        let h = height.parse::<u64>().map_err(|_| invalid())?;
        if h.to_string() != *height {
            return Err(invalid());
        }
        let p = Payment::new(
            f.get("address").ok_or_else(invalid)?,
            Some(atomic(f.get("amount").ok_or_else(invalid)?)?),
            "",
        )?;
        if Some(&p.network) != f.get("network") {
            return Err(invalid());
        }
        let bytes = Zeroizing::new(B64.decode(s).map_err(|_| invalid())?);
        if B64.encode(&bytes) != s {
            return Err(invalid());
        }
        let seed = Zeroizing::new(
            std::str::from_utf8(&bytes)
                .map_err(|_| invalid())?
                .to_owned(),
        );
        Self::new(p, h, seed)
    }
}
pub fn parse(body: &str) -> Option<Message> {
    if body.len() > 20 * 1024 {
        return None;
    }
    let body = body
        .strip_prefix(CLAIM_HEADER)
        .or_else(|| body.strip_prefix("XMR payment request\n"))
        .unwrap_or(body);
    if body.starts_with("monogram-xmr:claim?") {
        let (raw, fallback) = body
            .split_once(COMPAT)
            .map(|(r, f)| (r, Some(format!("Claim with another wallet:\n{f}"))))
            .unwrap_or((body, None));
        let (uri, n) = raw.split_once("\n\n").unwrap_or((raw, ""));
        note(n).ok()?;
        let mut c = Claim::parse(uri).ok()?;
        if fallback
            .as_ref()
            .is_some_and(|f| f != c.compatibility().as_str())
        {
            return None;
        }
        c.payment.note = n.into();
        Some(Message::Claim(c))
    } else {
        Payment::parse(body).ok().map(Message::Request)
    }
}
/// Detect the envelope independently of parsing: malformed bearer text must not downgrade.
pub fn bearer(body: &str) -> bool {
    body.contains("monogram-xmr:claim?")
        || body.contains("monero-wallet:?seed=")
        || body.starts_with(CLAIM_HEADER)
}
