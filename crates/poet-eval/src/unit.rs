//! Units that convert into each other. A number in one unit is given in another only when the rule
//! here says how, so every program that reads runs converts the same way (ADR 23x5).

/// The memory units, each with its size in bytes. They go by powers of 1,024.
pub const MEMORY_UNITS: &[(&str, f64)] = &[
    ("bytes", 1.0),
    ("KiB", 1_024.0),
    ("MiB", 1_048_576.0),
    ("GiB", 1_073_741_824.0),
];

/// The size of a memory unit in bytes, or `None` when the unit is not a memory unit.
fn bytes_in(unit: &str) -> Option<f64> {
    MEMORY_UNITS
        .iter()
        .find(|(name, _)| *name == unit)
        .map(|(_, bytes)| *bytes)
}

/// Whether `unit` is a memory unit.
pub fn is_memory(unit: &str) -> bool {
    bytes_in(unit).is_some()
}

/// Whether a number in unit `from` can be given in unit `to`: the units are the same, or both are
/// memory units.
pub fn convertible(from: &str, to: &str) -> bool {
    from == to || (bytes_in(from).is_some() && bytes_in(to).is_some())
}

/// The number `value` in unit `from`, given in unit `to`. `None` when the units do not convert
/// ([`convertible`]). The same unit gives the number back unchanged.
pub fn convert(value: f64, from: &str, to: &str) -> Option<f64> {
    if from == to {
        return Some(value);
    }
    Some(value * (bytes_in(from)? / bytes_in(to)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_units_convert_by_powers_of_1024() {
        assert_eq!(convert(1.0, "GiB", "MiB"), Some(1024.0));
        assert_eq!(convert(2_097_152.0, "bytes", "MiB"), Some(2.0));
        assert_eq!(convert(512.0, "KiB", "MiB"), Some(0.5));
        assert_eq!(convert(3.0, "MiB", "bytes"), Some(3.0 * 1_048_576.0));
    }

    #[test]
    fn the_same_unit_gives_the_number_back_whatever_it_is() {
        assert_eq!(convert(7.5, "ms", "ms"), Some(7.5));
        assert!(convertible("tokens", "tokens"));
    }

    #[test]
    fn other_units_do_not_convert() {
        assert_eq!(convert(1.0, "ms", "s"), None);
        assert_eq!(
            convert(1.0, "GB", "MiB"),
            None,
            "GB is not a power of 1,024"
        );
        assert_eq!(convert(1.0, "MiB", "ms"), None);
        assert!(!convertible("MiB", "ms"));
        assert!(!convertible("mib", "MiB"), "units are matched exactly");
    }

    #[test]
    fn converting_near_max_float_does_not_overflow_intermediately() {
        let converted = convert(f64::MAX, "MiB", "GiB").unwrap();
        assert!(converted.is_finite());
        assert_eq!(converted, f64::MAX / 1024.0);
    }
}
