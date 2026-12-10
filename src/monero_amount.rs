//! Shared exact XMR input/display arithmetic. No floating-point transfer amounts.
type Result<T> = std::result::Result<T, String>;
/// Exact twelve-decimal XMR arithmetic; never round a transfer or use floating point.
pub fn atomic(value: &str) -> Result<u64> {
    let value = value.trim();
    let mut parts = value.split('.');
    let whole = parts.next().unwrap_or("");
    let fraction = parts.next().unwrap_or("");
    if parts.next().is_some()
        || whole.is_empty()
        || whole.len() > 20
        || fraction.len() > 12
        || !whole.bytes().all(|c| c.is_ascii_digit())
        || !fraction.bytes().all(|c| c.is_ascii_digit())
    {
        return Err("Enter XMR with at most 12 decimal places.".into());
    }
    let whole = whole
        .parse::<u64>()
        .map_err(|_| "XMR amount is too large.")?;
    let decimal = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u64>().map_err(|_| "Invalid XMR amount.")?
            * 10u64.pow(12 - fraction.len() as u32)
    };
    let result = whole
        .checked_mul(1_000_000_000_000)
        .and_then(|n| n.checked_add(decimal))
        .ok_or("XMR amount is too large.")?;
    if result == 0 {
        return Err("Enter a positive XMR amount.".into());
    }
    Ok(result)
}
pub fn xmr(value: u64) -> String {
    let fraction = format!("{:012}", value % 1_000_000_000_000);
    let fraction = fraction.trim_end_matches('0');
    if fraction.is_empty() {
        (value / 1_000_000_000_000).to_string()
    } else {
        format!("{}.{}", value / 1_000_000_000_000, fraction)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn amounts_are_exact_and_bounded() {
        for (s, n) in [
            ("0.000000000001", 1),
            ("1.2048", 1_204_800_000_000),
            ("18446744.073709551615", u64::MAX),
        ] {
            assert_eq!(atomic(s).unwrap(), n);
            assert_eq!(atomic(&xmr(n)).unwrap(), n);
        }
        for s in [
            "0",
            "-1",
            "1e3",
            "1.0000000000001",
            "18446744.073709551616",
            "NaN",
        ] {
            assert!(atomic(s).is_err());
        }
    }
}
