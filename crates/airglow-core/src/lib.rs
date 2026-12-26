//! Airglow core: hardware drivers, lighting engine, pure-Rust Studio layer compositor,
//! real-time screen/audio inputs, fan curve safety controller, LHM fan control, cooling recorder,
//! Python Airglow migration, Windows system integration, automation rules, and sensor telemetry.

pub mod automations;
pub mod autotune;
pub mod config;
pub mod cooling;
pub mod devices;
pub mod effects;
pub mod engine;
pub mod fans;
pub mod geometry;
pub mod inputs;
pub mod ipc;
pub mod journeys;
pub mod lhm_control;
#[cfg(target_os = "linux")]
pub mod linux_bridge;
pub mod migrate;
pub mod openrgb;
pub mod sensors;
pub mod setup;
pub mod system;
pub mod updates;
