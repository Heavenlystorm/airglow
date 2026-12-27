//! Airglow core: hardware drivers, lighting engine, pure-Rust Studio layer compositor,
//! real-time screen/audio inputs, fan curve safety controller, LHM fan control, cooling recorder,
//! Python Airglow migration, Windows system integration, automation rules, and sensor telemetry.

pub mod automations;
pub mod autotune;
pub mod catalog;
pub mod config;
pub mod cooling;
pub mod devices;
pub mod effects;
pub mod engine;
pub mod fans;
pub mod geometry;
pub mod hardware_report;
pub mod inputs;
pub mod ipc;
pub mod journeys;
pub mod lhm_control;
pub mod lighting_setup;
pub mod lighting_usb;
#[cfg(target_os = "linux")]
pub mod linux_bridge;
pub mod migrate;
pub mod openrgb;
mod owned_bridge;
pub mod sensors;
pub mod setup;
pub mod system;
pub mod updates;
