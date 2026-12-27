//! Offline M0 policies. Adapters own all system calls and supply monotonic times.
//! A policy decision alone is never evidence of a successful external action.

#[cfg(test)]
mod contracts;

pub mod agent;
pub mod audio;
pub mod battery;
pub mod draft;
pub mod handoff;
pub mod input;
pub mod live;
pub mod peer;
pub mod practice;
pub mod residency;
pub mod soundcheck;
pub mod standby;
pub mod tap;
pub mod timing;
