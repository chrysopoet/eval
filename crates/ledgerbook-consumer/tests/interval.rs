use ledgerbook::summary::{difference_interval, FlagSummary};

#[test]
fn reference_intervals() {
    // Independent Newcombe calculation with B as sample 1 and A as sample 2.
    // Reference formula and units are documented in the project README.
    let flags = |completed, total| FlagSummary { completed, total };
    for (a, b, low, high) in [
        (flags(0, 10), flags(0, 10), -27.7532799863, 27.7532799863),
        (flags(10, 10), flags(10, 10), -27.7532799863, 27.7532799863),
        (flags(0, 10), flags(10, 10), 60.7509350431, 100.0),
        (flags(10, 10), flags(2, 10), -94.3317848546, -38.4038764974),
        (flags(12, 37), flags(29, 53), 1.4220722303, 40.2628794298),
    ] {
        let bounds = difference_interval(&a, &b).unwrap();
        assert!((bounds.0 - low).abs() < 1e-9, "{bounds:?}");
        assert!((bounds.1 - high).abs() < 1e-9, "{bounds:?}");
        let reversed = difference_interval(&b, &a).unwrap();
        assert_eq!(bounds, (-reversed.1, -reversed.0));
    }
    assert_eq!(difference_interval(&flags(0, 0), &flags(1, 1)), None);
    assert_eq!(difference_interval(&flags(0, 1), &flags(2, 1)), None);
}
