//! Local desktop workspace. No device access or network listeners at startup.
pub mod activity;
pub mod config;
pub mod dsh;
pub mod storage;
pub mod text;
pub mod updates;
pub mod workflow;

pub mod claude;
pub mod codex;
mod local_cli;
pub mod opencode;
mod response;
pub mod services;
pub mod tasks;

pub mod link;

pub mod routines;
