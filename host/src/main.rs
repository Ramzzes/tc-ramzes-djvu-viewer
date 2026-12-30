//! Loads the plugin DLL the way Total Commander does and checks its behaviour.
//!
//! Usage: `wlx-host <plugin DLL> <directory with .djvu files> [directory for pictures]`
//!
//! The DLL has to be built with the `selftest` feature. With a third argument
//! the first page of every file is also saved there as a picture.

#[cfg(windows)]
mod checks;

#[cfg(windows)]
fn main() {
    checks::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("wlx-host runs on Windows or under Wine");
    std::process::exit(2);
}
