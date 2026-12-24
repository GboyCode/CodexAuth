#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod antigravity;
mod auth;
mod crypto;
mod data;
mod desktop;
mod engine;
mod error;
mod login;
mod online;
mod portable;
mod preferences;
mod processes;
mod projects;
mod purge;
mod quota;
mod recovery;
mod schedule;
mod services;
mod state;
mod store;
mod switching;
mod tray;
mod updates;
mod windows;
use error::{Fail, Result};
fn main() {
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new("--capyswitch-plan-status"))
    {
        antigravity::tier::status_line();
        return;
    }
    desktop::launch()
}
#[cfg(any(windows, test))]
mod cache;
#[cfg(target_os = "macos")]
mod history;
mod jobs;
mod reset;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod win_client;
#[cfg(any(test, windows))]
mod win_process;
#[cfg(windows)]
mod windows_bridge;
