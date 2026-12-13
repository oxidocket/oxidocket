// SPDX-License-Identifier: MPL-2.0

//! Instance administration: live settings (with a per-pod cache),
//! maintenance mode and the health-check "doctor". The HTTP endpoints live
//! in `crate::api::admin`.

pub mod doctor;
pub mod maintenance;
pub mod settings;
