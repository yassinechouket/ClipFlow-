//! Rebuilds the crate when a migration is added: `sqlx::migrate!` embeds the folder at
//! compile time, and Cargo does not watch it otherwise.

fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
