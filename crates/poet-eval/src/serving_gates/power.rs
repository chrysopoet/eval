use crate::domain::{Direction, Observation, COMPLETED};
use crate::serving::{flag, number};

use super::ServingGateError;

/// Host power supply state observed before, during, or after an evaluation batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerSource {
    /// Connected to mains AC power.
    Ac,
    /// Running on internal battery power (confounder for local-LLM latency/throughput).
    Battery,
    /// Running on uninterruptible power supply battery backup.
    Ups,
    /// Power state could not be determined.
    Unknown,
}

/// One host power and thermal observation recorded during a measurement window.
#[derive(Debug, Clone, PartialEq)]
pub struct PowerSnapshot {
    /// Observed power source.
    pub source: PowerSource,
    /// Optional battery charge percentage in `0.0..=100.0`.
    pub battery_percent: Option<f64>,
    /// Optional host thermal state label (e.g. `"nominal"`, `"fair"`, `"serious"`, `"critical"`).
    pub thermal_state: Option<String>,
    /// Wall-clock timestamp in epoch milliseconds.
    pub recorded_at_ms: i64,
}

impl PowerSnapshot {
    /// Creates a snapshot with only `source` and `recorded_at_ms`.
    pub fn new(source: PowerSource, recorded_at_ms: i64) -> Self {
        Self {
            source,
            battery_percent: None,
            thermal_state: None,
            recorded_at_ms,
        }
    }

    /// Attaches an optional thermal state label.
    pub fn with_thermal_state(mut self, state: impl Into<String>) -> Self {
        self.thermal_state = Some(state.into());
        self
    }
}

/// Policy enforcing AC power stability and thermal hygiene across a measurement batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerPolicy {
    /// Reject battery and UPS snapshots (default `true`).
    pub require_ac: bool,
    /// Allow `PowerSource::Unknown` snapshots (default `false` — fail-closed).
    pub allow_unknown: bool,
    /// Reject any power-source transition across the snapshot sequence (default `true`).
    pub reject_transitions: bool,
    /// Thermal states treated as confounders (defaults to `["serious", "critical"]`).
    pub reject_thermal_states: Vec<String>,
}

impl Default for PowerPolicy {
    fn default() -> Self {
        Self {
            require_ac: true,
            allow_unknown: false,
            reject_transitions: true,
            reject_thermal_states: vec!["serious".to_string(), "critical".to_string()],
        }
    }
}

/// Validated summary of a power-snapshot sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerCheckVerdict {
    /// Number of snapshots verified.
    pub snapshot_count: usize,
    /// Consistent power source observed across the sequence.
    pub source: PowerSource,
    /// Whether every snapshot reported AC power.
    pub on_ac: bool,
}

impl PowerCheckVerdict {
    /// Emits `poet-eval` observations for power-gate auditing.
    pub fn to_observations(&self) -> Vec<Observation> {
        vec![
            flag(COMPLETED, true),
            flag("power_on_ac", self.on_ac),
            number(
                "power_snapshots_verified",
                self.snapshot_count as f64,
                "count",
                Direction::NoPreference,
            ),
        ]
    }
}

/// Validates a sequence of [`PowerSnapshot`]s (for example before and after an evaluation batch).
pub fn check_power_snapshots(
    snapshots: &[PowerSnapshot],
    policy: &PowerPolicy,
) -> Result<PowerCheckVerdict, ServingGateError> {
    if snapshots.is_empty() {
        return Err(ServingGateError::MissingPowerTelemetry);
    }

    let first_source = snapshots[0].source;
    for (index, snap) in snapshots.iter().enumerate() {
        if policy.reject_transitions && index > 0 && snap.source != snapshots[index - 1].source {
            return Err(ServingGateError::PowerSourceTransition {
                from: snapshots[index - 1].source,
                to: snap.source,
                at_index: index,
            });
        }
        match snap.source {
            PowerSource::Ac => {}
            PowerSource::Battery | PowerSource::Ups => {
                if policy.require_ac {
                    return Err(ServingGateError::BatteryConfounder {
                        index,
                        source: snap.source,
                    });
                }
            }
            PowerSource::Unknown => {
                if !policy.allow_unknown {
                    return Err(ServingGateError::UnknownPowerSource { index });
                }
            }
        }
        if let Some(state) = &snap.thermal_state {
            let lowered = state.trim().to_ascii_lowercase();
            if policy
                .reject_thermal_states
                .iter()
                .any(|s| s.to_ascii_lowercase() == lowered)
            {
                return Err(ServingGateError::ThermalConfounder {
                    index,
                    state: state.clone(),
                });
            }
        }
    }

    Ok(PowerCheckVerdict {
        snapshot_count: snapshots.len(),
        source: first_source,
        on_ac: snapshots.iter().all(|s| s.source == PowerSource::Ac),
    })
}

/// Pure parser for macOS `pmset -g batt` stdout into [`PowerSource`].
pub fn parse_pmset_batt_output(stdout: &str) -> PowerSource {
    let lower = stdout.to_ascii_lowercase();
    if lower.contains("'ac power'") || lower.contains("drawing from 'ac power'") {
        PowerSource::Ac
    } else if lower.contains("'battery power'") || lower.contains("drawing from 'battery power'") {
        PowerSource::Battery
    } else if lower.contains("'ups power'") {
        PowerSource::Ups
    } else {
        PowerSource::Unknown
    }
}

/// Pure parser for Linux `/sys/class/power_supply/*/online` contents (`"1"` -> AC, `"0"` -> Battery).
pub fn parse_linux_power_supply_online(contents: &str) -> PowerSource {
    match contents.trim() {
        "1" => PowerSource::Ac,
        "0" => PowerSource::Battery,
        _ => PowerSource::Unknown,
    }
}
