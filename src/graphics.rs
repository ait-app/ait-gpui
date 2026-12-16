//! Optional, terminal-only diagnostics for the platform graphics driver.
//! In particular, do not enable general transport, text or RPC logging.
use log::{Level, LevelFilter, Log, Metadata, Record};

struct GraphicsLog;

fn graphics_target(target: &str) -> bool {
    let name = target.split("::").next().unwrap_or_default();
    matches!(name, "wgpu_hal" | "wgpu_core" | "gpui_d3d11")
        || target.starts_with("gpui_wgpu::wgpu_")
        || target.starts_with("gpui_macos::metal_renderer")
}

impl Log for GraphicsLog {
    fn enabled(&self, meta: &Metadata<'_>) -> bool {
        meta.level() <= Level::Info && graphics_target(meta.target())
    }
    fn log(&self, record: &Record<'_>) {
        if self.enabled(record.metadata()) {
            eprintln!("[{} {}] {}", record.level(), record.target(), record.args())
        }
    }
    fn flush(&self) {}
}

pub fn init() {
    if std::env::var_os("AIT_GPUI_LOG_GRAPHICS").as_deref() == Some(std::ffi::OsStr::new("1"))
        && log::set_logger(&GraphicsLog).is_ok()
    {
        log::set_max_level(LevelFilter::Info)
    }
}

#[cfg(target_os = "linux")]
const FILTER: &str = "VK_LOADER_DRIVERS_DISABLE";

#[cfg(target_os = "linux")]
const SAVED: &str = "AIT_GPUI_ORIGINAL_VK_FILTER";

/// GPUI probes Vulkan before OpenGL. Set a process-local Vulkan loader
/// filter before graphics initialization, without mutating the environment
/// of a running process. exec keeps the original PID, arguments and stdio.
#[cfg(target_os = "linux")]
pub fn prefer_opengl() -> anyhow::Result<()> {
    use std::{env, ffi::OsStr, os::unix::process::CommandExt, process::Command};
    let original = env::var_os(FILTER).unwrap_or_default();
    if original == OsStr::new("*") {
        return Ok(());
    }
    let err = Command::new(env::current_exe()?)
        .args(env::args_os().skip(1))
        .env(SAVED, original)
        .env(FILTER, "*")
        .exec();
    Err(anyhow::Error::new(err).context("Cannot restart Ait GPUI with OpenGL"))
}

/// Keep the GPUI graphics choice out of terminals, agents and local editors.
#[cfg(target_os = "linux")]
pub fn restore_for_child(command: &mut tokio::process::Command) {
    if let Some(previous) = std::env::var_os(SAVED) {
        command.env_remove(SAVED);
        if previous.is_empty() {
            command.env_remove(FILTER);
        } else {
            command.env(FILTER, previous);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diagnostics_only_collect_rendering_messages() {
        for name in [
            "gpui_wgpu::wgpu_context",
            "wgpu_hal::vulkan",
            "gpui_d3d11::renderer",
            "gpui_macos::metal_renderer",
        ] {
            assert!(graphics_target(name))
        }
        for name in [
            "gpui_wgpu::text_system",
            "gpui_macos::clipboard",
            "wgpu_hal_example",
            "ait_gpui::transport",
            "tungstenite",
            "hyper::client",
            "rustls",
        ] {
            assert!(!graphics_target(name))
        }
    }
}
