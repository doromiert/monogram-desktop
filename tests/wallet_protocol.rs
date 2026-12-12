//! Public vectors shared with mobile's MoneroPaymentTest; never use these addresses for funds.
#[path = "../src/monero_amount.rs"]
mod monero_amount;
#[path = "../src/monero_payment.rs"]
mod monero_payment;
use monero_payment::*;
use zeroize::Zeroizing;
const MAIN: &str = "42ey1afDFnn4886T7196doS9GPMzexD9gXpsZJDwVjeRVdFCSoHnv7KPbBeGpzJBzHRCAs9UxqeoyFQMYbqSWYTfJJQAWDm";
const SUB: &str = "85oYs3QM9oBJ8QgRfFWTzmJ8QgRfFWTzmJ8QgRfFWTzmJ7suhUXwdrDJ8QgRfFWTzmJ8QgRfFWTzmJ8QgRfFWTzmCa641Hz";
const INTEGRATED: &str = "A4A1uPj4qaxj7xoVXytVH32R1pLZBk4VV4mZFGEh4wkXhDWqw1soPyf3fGixf1kni31VznEZkWNEza9d5TvjWwq5acaPMJfMbn3ReTsBpp";
const SEED: &str = "velvet lymph giddy number token physics poetry unquoted nibs useful sabotage limits benches lifestyle eden nitrogen anvil fewest avoid batch vials washing fences goat unquoted";
#[test]
fn mobile_request_vectors() {
    assert_eq!(address_network(SUB).unwrap(), "MAINNET");
    assert_eq!(address_network(INTEGRATED).unwrap(), "TESTNET");
    let p = Payment::new(SUB, Some(12345678901), "Lunch ☕ + cake\nfor two").unwrap();
    let restored = Payment::parse(&p.uri()).unwrap();
    assert_eq!(restored.address, SUB);
    assert_eq!(restored.note, p.note);
    assert_eq!(restored.amount, p.amount);
    assert!(matches!(parse(&p.body()), Some(Message::Request(_))));
    for uri in [
        format!("monero:{SUB}?tx_amount=1&tx_amount=2"),
        format!("monero:{SUB}?tx_description=%zz"),
        format!("monero:{SUB}?tx_description=%FF"),
        format!("monero:{SUB}?tx_amount=0"),
        format!("monero:{SUB}?unsupported=1"),
        format!("monero:{SUB}#anything"),
    ] {
        assert!(parse(&uri).is_none());
    }
    assert!(address_network(&format!("{}1", &MAIN[..94])).is_err());
}
#[test]
fn mobile_claim_and_external_restore_roundtrip() {
    let c = Claim::new(
        Payment::new(MAIN, Some(12345678901), "").unwrap(),
        12345,
        Zeroizing::new(SEED.into()),
    )
    .unwrap();
    let body = c.body("Coffee ☕").unwrap();
    assert!(body.contains("monero-wallet:?seed=velvet+lymph"));
    assert!(bearer(&body));
    let Some(Message::Claim(restored)) = parse(&body) else {
        panic!("mobile-compatible claim did not parse")
    };
    assert_eq!(restored.seed.as_str(), SEED);
    assert_eq!(restored.height, 12345);
    assert_eq!(restored.id(), c.id());
    assert_eq!(restored.payment.note, "Coffee ☕");
    assert!(parse(&body.replace("Restore height: 12345", "Restore height: 12346")).is_none());
    assert!(parse(&c.uri().replace("v=1&", "v=2&")).is_none());
    assert!(parse(&c.uri().replace("network=MAINNET", "network=TESTNET")).is_none());
    assert!(parse(&c.uri().replace("height=12345", "height=012345")).is_none());
    assert!(c.body("\u{202e}hidden").is_err());
    assert!(c.body(&"x".repeat(961)).is_err());
    assert!(bearer(
        "malformed monogram-xmr:claim? cannot fall back to plaintext"
    ));
}
