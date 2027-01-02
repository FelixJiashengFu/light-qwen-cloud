//! Shared engine for the native desktop and Harness sidebar.
pub mod access;
pub mod actions;
pub mod agent;
pub mod cloud;
pub mod code_color;
mod command;
pub mod context;
pub mod controller;
mod encoding;
pub mod git;
pub mod import;
pub mod instructions;
pub mod mcp;
pub mod model;
pub mod panel;
mod plan_key;
#[cfg(test)]
mod roundtrip_tests;
pub mod storage;
mod thinking;
