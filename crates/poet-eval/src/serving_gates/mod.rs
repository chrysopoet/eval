//! Reusable offline-verified grading and methodology gates for LLM-serving evaluations
//! (ADR `chrysopoet/eval/llm-serving-methodology-guards`, claim `c2`).
//!
//! Pure core module with zero external dependencies:
//! - **Multi-depth needle retrieval:** generates unique random-code haystacks at configurable depths
//!   (default 3 depths: 10%, 50%, 90%) across the full target context and grades exact code recall.
//! - **Repeated-shingle output loop detection:** detects both repeated word n-gram loops and
//!   whitespace-free character loops so degenerate generations cannot pass throughput benchmarks.
//! - **Failed / truncated response rejection:** rejects transport failures, non-2xx statuses, empty
//!   outputs, short completions, and truncated `finish_reason` values (e.g. `"length"`).
//! - **Power-source confounder rejection:** refuses battery/UPS/unknown power states and mid-run
//!   AC-to-battery transitions (with pure offline parsers for macOS `pmset` and Linux `sysfs`).
//! - **Serialized neighboring-control acceptance:** validates `control -> candidate -> control`
//!   triads against control drift caps, primary-metric gain requirements, and per-metric secondary
//!   regression caps (for example `<= 3%`).

mod error;
mod needle;
mod power;
mod sanity;
mod shingle;
#[cfg(test)]
mod tests;
mod triad;

pub use error::ServingGateError;
pub use needle::{
    grade_needle_response, grade_needle_suite, NeedleDepthResult, NeedlePrompt, NeedleSuiteConfig,
    NeedleSuiteGenerator, NeedleSuiteVerdict, DEFAULT_NEEDLE_DEPTHS,
};
pub use power::{
    check_power_snapshots, parse_linux_power_supply_online, parse_pmset_batt_output,
    PowerCheckVerdict, PowerPolicy, PowerSnapshot, PowerSource,
};
pub use sanity::{check_response_sanity, ResponseSample, ResponseSanityPolicy};
pub use shingle::{
    analyze_shingle_loop, detect_shingle_loop, ShingleLoopPolicy, ShingleLoopReport,
};
pub use triad::{
    evaluate_neighbor_triad, MetricTriadOutcome, NeighborTriad, NeighborTriadPolicy,
    NeighborTriadVerdict, SecondaryMetricCap, TriadSnapshot,
};
