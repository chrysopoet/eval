//! One exact signed-rank test. Use the adjacent poet-eval spec for repetition.
fn main() {
    let count: u32 = std::env::args()
        .nth(1)
        .expect("provide the sample count")
        .parse()
        .expect("sample count must be an unsigned integer");
    let differences: Vec<_> = (1..=count).map(f64::from).collect();
    let p = poet_eval::pairing::signed_rank_p(&differences)
        .expect("the sample must support an exact signed-rank test");
    assert!(p > 0.0 && p <= 1.0);
}
