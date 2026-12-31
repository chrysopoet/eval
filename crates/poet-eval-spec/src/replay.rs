//! Compare local failure traces. Only digests enter the manifest.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Caller-owned bytes. Keep these out of records and logs.
pub struct Inputs<'a> {
    /// Task including its revision.
    pub task: &'a [u8],
    /// Snapshot of the starting world.
    pub world: &'a [u8],
    /// Model identity.
    pub model: &'a [u8],
    /// Exact rendered template.
    pub template: &'a [u8],
    /// Independently resolved grants.
    pub grants: &'a [u8],
}

type Hash = [u8; 32];

fn digest(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Identities {
    task: Hash,
    world: Hash,
    model: Hash,
    template: Hash,
    grants: Hash,
}

impl From<&Inputs<'_>> for Identities {
    fn from(inputs: &Inputs<'_>) -> Self {
        Self {
            task: digest(inputs.task),
            world: digest(inputs.world),
            model: digest(inputs.model),
            template: digest(inputs.template),
            grants: digest(inputs.grants),
        }
    }
}

/// A local reference for the caller's replay. Retain the trusted original.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    inputs: Identities,
    events: Vec<Hash>,
}

/// Comparison in trace order, with zero-based event indexes.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// All input identities and all events match.
    Match,
    /// At least one starting identity changed.
    InputsChanged,
    /// The caller could not supply a required input or event.
    Incomplete,
    /// First changed, added or removed event.
    Diverged(usize),
}

impl Manifest {
    /// Capture the input identities and complete reference trace.
    pub fn capture(inputs: &Inputs<'_>, events: &[&[u8]]) -> Self {
        Self {
            inputs: inputs.into(),
            events: events.iter().map(|bytes| digest(bytes)).collect(),
        }
    }

    /// Check the supplied trace. An unavailable payload prevents a full
    /// comparison even if the remaining events are present.
    pub fn compare(&self, inputs: Option<&Inputs<'_>>, events: &[Option<&[u8]>]) -> Outcome {
        let Some(inputs) = inputs else {
            return Outcome::Incomplete;
        };
        if events.contains(&None) {
            return Outcome::Incomplete;
        }
        if self.inputs != Identities::from(inputs) {
            return Outcome::InputsChanged;
        }
        for (index, (expected, bytes)) in
            self.events.iter().zip(events.iter().flatten()).enumerate()
        {
            if *expected != digest(bytes) {
                return Outcome::Diverged(index);
            }
        }
        if self.events.len() != events.len() {
            return Outcome::Diverged(self.events.len().min(events.len()));
        }
        Outcome::Match
    }
}
