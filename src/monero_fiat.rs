//! Approximate display only. Signing amounts always use monero_amount's exact integers.
use serde_json::Value;
use std::{
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
#[derive(Clone)]
pub struct Rate {
    pub code: String,
    pub per_xmr: f64,
    pub updated: i64,
}
impl Rate {
    pub fn fresh(&self) -> bool {
        let now = chrono::Utc::now().timestamp();
        self.updated > 0 && self.updated <= now + 120 && now - self.updated <= 900
    }
    pub fn display(&self, atoms: u64) -> String {
        let digits = match self.code.as_str() {
            "JPY" | "KRW" | "VND" | "CLP" => 0,
            "BHD" | "KWD" | "OMR" | "JOD" => 3,
            _ => 2,
        };
        format!(
            "≈ {:.*} {}{}",
            digits,
            atoms as f64 / 1e12 * self.per_xmr,
            self.code,
            if self.fresh() { "" } else { " · stale rate" }
        )
    }
}
pub const CODES: &[&str] = &[
    "AED", "ARS", "AUD", "BDT", "BHD", "BMD", "BRL", "CAD", "CHF", "CLP", "CNY", "CZK", "DKK",
    "EUR", "GBP", "GEL", "HKD", "HUF", "IDR", "ILS", "INR", "JPY", "KRW", "KWD", "LKR", "MMK",
    "MXN", "MYR", "NGN", "NOK", "NZD", "PHP", "PKR", "PLN", "RUB", "SAR", "SEK", "SGD", "THB",
    "TRY", "TWD", "UAH", "USD", "VND", "ZAR",
];
pub async fn rate(code: &str) -> Result<Rate, String> {
    if !CODES.contains(&code) {
        return Err("Choose a supported fiat currency.".into());
    }
    static CACHE: OnceLock<
        Mutex<std::collections::BTreeMap<String, (Instant, Result<Rate, String>)>>,
    > = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some((at, value)) = cache.lock().unwrap().get(code) {
        if at.elapsed() < Duration::from_secs(if value.is_ok() { 900 } else { 60 }) {
            return value.clone();
        }
    }
    let code = code.to_owned();
    let key = code.clone();
    let result = gtk::gio::spawn_blocking(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| "Price worker unavailable.".to_owned())?
            .block_on(async move {
                let client = reqwest::Client::builder()
                    .https_only(true)
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_secs(15))
                    .build()
                    .map_err(|_| "Price lookup unavailable.")?;
                let mut response = client
                    .get(format!("https://api.coingecko.com/api/v3/simple/price?ids=monero&vs_currencies={}&include_last_updated_at=true&precision=full",code.to_lowercase()))
                    .send()
                    .await
                    .map_err(|_| "Could not update the CoinGecko rate.")?;
                if !response.status().is_success() {
                    return Err(format!(
                        "CoinGecko returned HTTP {}. Retry shortly.",
                        response.status().as_u16()
                    ));
                }
                let mut bytes = Vec::new();
                while let Some(chunk) = response
                    .chunk()
                    .await
                    .map_err(|_| "Incomplete price response.")?
                {
                    if bytes.len() + chunk.len() > 256 * 1024 {
                        return Err("Price response too large.".into());
                    }
                    bytes.extend_from_slice(&chunk);
                }
                let v: Value =
                    serde_json::from_slice(&bytes).map_err(|_| "Invalid price response.")?;
                let r = Rate {
                    code: code.clone(),
                    per_xmr: v["monero"][code.to_lowercase()]
                        .as_f64()
                        .filter(|n| n.is_finite() && *n > 0.)
                        .ok_or("Price unavailable for this currency.")?,
                    updated: v["monero"]["last_updated_at"]
                        .as_i64()
                        .ok_or("Price timestamp missing.")?,
                };
                if !r.fresh() {
                    return Err("CoinGecko returned an outdated rate.".into());
                }
                Ok(r)
            })
    })
    .await
    .map_err(|_| "Price worker stopped.".to_owned())?;
    cache
        .lock()
        .unwrap()
        .insert(key, (Instant::now(), result.clone()));
    result
}
