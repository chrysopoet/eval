//! poet-eval core: what a measurement, run and observation are, the store port, and the rules for
//! recording and summarising. No storage, file or transport types live here.

// Every public item is documented: a product that depends on poet-eval reads this API in rustdoc.
#![warn(missing_docs)]

pub mod development;
pub mod domain;
pub mod error;
pub mod overview;
pub mod pairing;
pub mod phases;
pub mod prompt;
pub mod serving;
pub mod serving_gates;
pub mod store;
pub mod summary;
pub mod timing;
pub mod unit;
pub mod workflow;
