//! Dependency-free core logic. Everything here is pure or touches only the
//! local filesystem, so it can be tested without network access or a UI.

pub mod cleanup;
pub mod fsutil;
pub mod http;
pub mod links;
pub mod quickxor;
pub mod rate;
pub mod scheduler;
pub mod status;
pub mod volume;
