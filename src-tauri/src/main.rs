#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod crypto;
mod data;
mod desktop;
mod engine;
mod error;
mod services;
mod tray;
mod windows;
use error::{Fail, Result};
fn main() {
    desktop::launch()
}
#[cfg(test)]
mod tests;
