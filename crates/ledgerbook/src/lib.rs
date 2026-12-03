//! ledgerbook core: what a measurement, run and observation are, the store port, and the rules for
//! recording and summarising. No storage, file or transport types live here.

pub mod domain;
pub mod error;
pub mod store;
pub mod summary;
