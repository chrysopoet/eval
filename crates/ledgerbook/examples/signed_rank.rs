//! One exact signed-rank test. Use the adjacent Ledgerbook spec for repetition.
fn main() {
    let count: u32 = std::env::args().nth(1).unwrap().parse().unwrap();
    let differences: Vec<_> = (1..=count).map(f64::from).collect();
    let p = ledgerbook::pairing::signed_rank_p(&differences).unwrap();
    assert!(p > 0.0 && p <= 1.0);
}
