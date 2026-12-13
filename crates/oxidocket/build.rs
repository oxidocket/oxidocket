// SPDX-License-Identifier: MPL-2.0

// `sqlx::migrate!` embeds the migrations at compile time; without this hint
// Cargo does not notice a new migration file and keeps a stale binary.
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
