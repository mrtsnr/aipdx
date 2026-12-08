//! WebKitGTK rendering workarounds for NVIDIA GPUs on Linux.
//!
//! The decision is a pure function of the environment and of two filesystem
//! locations, both injected so tests can describe any machine. The caller applies
//! the result before any thread starts.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

/// User escape hatch: `1` turns the DMABUF renderer off, `2` also turns
/// accelerated compositing off.
pub const SAFE_RENDERING_VAR: &str = "AIPDX_SAFE_RENDERING";

const SAFE_RENDERING_DMABUF_OFF: &str = "1";
const SAFE_RENDERING_COMPOSITING_OFF: &str = "2";

const DISABLE_DMABUF_VAR: &str = "WEBKIT_DISABLE_DMABUF_RENDERER";
const DISABLE_COMPOSITING_VAR: &str = "WEBKIT_DISABLE_COMPOSITING_MODE";
const DISABLE_EXPLICIT_SYNC_VAR: &str = "__NV_DISABLE_EXPLICIT_SYNC";

/// Set by `prime-run` and by manual PRIME render offload.
const PRIME_OFFLOAD_VAR: &str = "__NV_PRIME_RENDER_OFFLOAD";
const PRIME_OFFLOAD_ON: &str = "1";
const GLX_VENDOR_VAR: &str = "__GLX_VENDOR_LIBRARY_NAME";
const NVIDIA: &str = "nvidia";

const WAYLAND_DISPLAY_VAR: &str = "WAYLAND_DISPLAY";
const GDK_BACKEND_VAR: &str = "GDK_BACKEND";
const GDK_BACKEND_X11: &str = "x11";

/// Value that turns each overriding variable on.
const ENABLED: &str = "1";

/// Kernel DRM devices; each `card*/device` holds `boot_vga` and a `driver` link.
const SYSTEM_DRM_ROOT: &str = "/sys/class/drm";
/// Written by Ubuntu's `prime-select`; `on` means the NVIDIA GPU renders everything.
const SYSTEM_PRIME_DISCRETE: &str = "/etc/prime-discrete";
const PRIME_DISCRETE_ON: &str = "on";
const BOOT_VGA_PRIMARY: &str = "1";

/// Filesystem locations the GPU detection reads.
#[derive(Debug, Clone)]
pub struct GpuPaths {
    /// Directory laid out like `/sys/class/drm`.
    pub drm_root: PathBuf,
    /// File laid out like `/etc/prime-discrete`.
    pub prime_discrete: PathBuf,
}

impl GpuPaths {
    /// Locations on the running system.
    #[must_use]
    pub fn system() -> Self {
        Self {
            drm_root: PathBuf::from(SYSTEM_DRM_ROOT),
            prime_discrete: PathBuf::from(SYSTEM_PRIME_DISCRETE),
        }
    }
}

/// One environment variable to set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvOverride {
    /// Variable name.
    pub name: &'static str,
    /// Value to set.
    pub value: &'static str,
    /// Value the user had set and safe rendering replaces at the user's request.
    pub replaced: Option<OsString>,
}

/// Environment variables to set on the running system.
#[must_use]
pub fn system_overrides() -> Vec<EnvOverride> {
    overrides(|name| std::env::var_os(name), &GpuPaths::system())
}

/// Environment variables to set.
///
/// Safe rendering is an explicit request, so it wins over a contrary value the
/// user set for the same variable. The automatic NVIDIA workarounds never
/// override a variable the user set; they apply only when the NVIDIA GPU renders
/// the window, while safe rendering applies on any GPU.
pub fn overrides(env: impl Fn(&str) -> Option<OsString>, paths: &GpuPaths) -> Vec<EnvOverride> {
    let mut result = Vec::new();
    for name in safe_rendering_vars(&env) {
        match env(name) {
            Some(value) if value == ENABLED => {}
            replaced => result.push(EnvOverride {
                name,
                value: ENABLED,
                replaced,
            }),
        }
    }
    for name in nvidia_vars(&env, paths) {
        let already_listed = result.iter().any(|listed| listed.name == name);
        if env(name).is_none() && !already_listed {
            result.push(EnvOverride {
                name,
                value: ENABLED,
                replaced: None,
            });
        }
    }
    result
}

/// One line telling the user which of their own values safe rendering replaced,
/// or `None` when it replaced none.
#[must_use]
pub fn replaced_values_notice(overrides: &[EnvOverride]) -> Option<String> {
    let replaced: Vec<String> = overrides
        .iter()
        .filter_map(|item| {
            let old = item.replaced.as_ref()?;
            Some(format!("{}={:?} -> {:?}", item.name, old, item.value))
        })
        .collect();
    if replaced.is_empty() {
        return None;
    }
    Some(format!(
        "{SAFE_RENDERING_VAR} replaces {}",
        replaced.join(", ")
    ))
}

/// Variables requested through [`SAFE_RENDERING_VAR`]; other values are ignored.
fn safe_rendering_vars(env: &impl Fn(&str) -> Option<OsString>) -> Vec<&'static str> {
    match env(SAFE_RENDERING_VAR)
        .as_deref()
        .and_then(|value| value.to_str())
    {
        Some(SAFE_RENDERING_DMABUF_OFF) => vec![DISABLE_DMABUF_VAR],
        Some(SAFE_RENDERING_COMPOSITING_OFF) => vec![DISABLE_DMABUF_VAR, DISABLE_COMPOSITING_VAR],
        _ => Vec::new(),
    }
}

/// Workarounds needed when the NVIDIA GPU renders the window.
fn nvidia_vars(env: &impl Fn(&str) -> Option<OsString>, paths: &GpuPaths) -> Vec<&'static str> {
    if !renders_on_nvidia(env, paths) {
        return Vec::new();
    }
    if is_wayland(env) {
        vec![DISABLE_EXPLICIT_SYNC_VAR, DISABLE_DMABUF_VAR]
    } else {
        vec![DISABLE_DMABUF_VAR]
    }
}

/// The NVIDIA GPU renders when it drives the display, when PRIME offload is
/// requested, or when `prime-select` made it the only renderer. A hybrid machine
/// in on-demand mode without offload variables renders on the integrated GPU.
fn renders_on_nvidia(env: &impl Fn(&str) -> Option<OsString>, paths: &GpuPaths) -> bool {
    env_is(env, PRIME_OFFLOAD_VAR, PRIME_OFFLOAD_ON)
        || env_is(env, GLX_VENDOR_VAR, NVIDIA)
        || prime_discrete_on(&paths.prime_discrete)
        || primary_gpu_is_nvidia(&paths.drm_root)
}

/// GTK picks Wayland when a Wayland display exists, unless `GDK_BACKEND` asks for X11 first.
fn is_wayland(env: &impl Fn(&str) -> Option<OsString>) -> bool {
    let prefers_x11 = env(GDK_BACKEND_VAR)
        .is_some_and(|backend| backend.to_string_lossy().starts_with(GDK_BACKEND_X11));
    let has_display = env(WAYLAND_DISPLAY_VAR).is_some_and(|display| !display.is_empty());
    has_display && !prefers_x11
}

fn env_is(env: &impl Fn(&str) -> Option<OsString>, name: &str, expected: &str) -> bool {
    env(name).is_some_and(|value| value == expected)
}

fn prime_discrete_on(path: &Path) -> bool {
    fs::read_to_string(path).is_ok_and(|content| content.trim() == PRIME_DISCRETE_ON)
}

/// `boot_vga` marks the GPU that drives the boot display; its `driver` link names the driver.
fn primary_gpu_is_nvidia(drm_root: &Path) -> bool {
    let Ok(entries) = fs::read_dir(drm_root) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let device = entry.path().join("device");
        let primary = fs::read_to_string(device.join("boot_vga"))
            .is_ok_and(|value| value.trim() == BOOT_VGA_PRIMARY);
        primary && driver_name(&device).is_some_and(|driver| driver == NVIDIA)
    })
}

fn driver_name(device: &Path) -> Option<OsString> {
    fs::read_link(device.join("driver"))
        .ok()?
        .file_name()
        .map(ToOwned::to_owned)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::os::unix::fs::symlink;

    use tempfile::TempDir;

    use super::*;

    /// A fake machine: a sysfs-like DRM tree, an optional `prime-discrete` file
    /// and an environment.
    struct Machine {
        root: TempDir,
        env: HashMap<&'static str, &'static str>,
    }

    impl Machine {
        fn new() -> Self {
            let root = TempDir::new().expect("temporary directory");
            fs::create_dir(root.path().join("drm")).expect("drm directory");
            Self {
                root,
                env: HashMap::new(),
            }
        }

        /// Adds `card<index>` with the given driver and `boot_vga` value.
        fn gpu(self, index: u8, driver: &str, boot_vga: &str) -> Self {
            let drivers = self.root.path().join("drivers");
            fs::create_dir_all(drivers.join(driver)).expect("driver directory");
            let device = self.root.path().join(format!("drm/card{index}/device"));
            fs::create_dir_all(&device).expect("device directory");
            fs::write(device.join("boot_vga"), format!("{boot_vga}\n")).expect("boot_vga");
            symlink(drivers.join(driver), device.join("driver")).expect("driver link");
            self
        }

        fn prime_discrete(self, content: &str) -> Self {
            fs::write(self.root.path().join("prime-discrete"), content).expect("prime-discrete");
            self
        }

        fn var(mut self, name: &'static str, value: &'static str) -> Self {
            self.env.insert(name, value);
            self
        }

        /// Overrides as `(name, value)` pairs.
        fn overrides(&self) -> Vec<(&'static str, &'static str)> {
            self.full_overrides()
                .into_iter()
                .map(|item| (item.name, item.value))
                .collect()
        }

        fn full_overrides(&self) -> Vec<EnvOverride> {
            let paths = GpuPaths {
                drm_root: self.root.path().join("drm"),
                prime_discrete: self.root.path().join("prime-discrete"),
            };
            overrides(|name| self.env.get(name).map(OsString::from), &paths)
        }
    }

    /// The reference machine: integrated AMD GPU drives the display, NVIDIA is secondary.
    fn hybrid() -> Machine {
        Machine::new()
            .gpu(1, NVIDIA, "0")
            .gpu(2, "amdgpu", "1")
            .prime_discrete("on-demand\n")
    }

    #[test]
    fn primary_nvidia_on_x11_disables_dmabuf() {
        let machine = Machine::new().gpu(0, NVIDIA, "1");
        assert_eq!(machine.overrides(), [(DISABLE_DMABUF_VAR, ENABLED)]);
    }

    #[test]
    fn primary_nvidia_on_wayland_also_disables_explicit_sync() {
        let machine = Machine::new()
            .gpu(0, NVIDIA, "1")
            .var(WAYLAND_DISPLAY_VAR, "wayland-0");
        assert_eq!(
            machine.overrides(),
            [
                (DISABLE_EXPLICIT_SYNC_VAR, ENABLED),
                (DISABLE_DMABUF_VAR, ENABLED)
            ]
        );
    }

    #[test]
    fn wayland_display_with_x11_backend_counts_as_x11() {
        let machine = Machine::new()
            .gpu(0, NVIDIA, "1")
            .var(WAYLAND_DISPLAY_VAR, "wayland-0")
            .var(GDK_BACKEND_VAR, "x11");
        assert_eq!(machine.overrides(), [(DISABLE_DMABUF_VAR, ENABLED)]);
    }

    #[test]
    fn hybrid_on_demand_without_offload_needs_no_override() {
        assert!(hybrid().overrides().is_empty());
        assert!(
            hybrid()
                .var(WAYLAND_DISPLAY_VAR, "wayland-0")
                .overrides()
                .is_empty()
        );
    }

    #[test]
    fn prime_offload_variables_select_nvidia() {
        let offload = hybrid().var(PRIME_OFFLOAD_VAR, "1");
        assert_eq!(offload.overrides(), [(DISABLE_DMABUF_VAR, ENABLED)]);
        let vendor = hybrid().var(GLX_VENDOR_VAR, NVIDIA);
        assert_eq!(vendor.overrides(), [(DISABLE_DMABUF_VAR, ENABLED)]);
        let prime_run = hybrid()
            .var(PRIME_OFFLOAD_VAR, "1")
            .var(GLX_VENDOR_VAR, NVIDIA)
            .var(WAYLAND_DISPLAY_VAR, "wayland-0");
        assert_eq!(
            prime_run.overrides(),
            [
                (DISABLE_EXPLICIT_SYNC_VAR, ENABLED),
                (DISABLE_DMABUF_VAR, ENABLED)
            ]
        );
    }

    #[test]
    fn prime_select_nvidia_selects_nvidia() {
        let machine = Machine::new()
            .gpu(1, NVIDIA, "0")
            .gpu(2, "amdgpu", "1")
            .prime_discrete("on\n");
        assert_eq!(machine.overrides(), [(DISABLE_DMABUF_VAR, ENABLED)]);
    }

    #[test]
    fn non_nvidia_primary_and_other_drivers_need_no_override() {
        assert!(Machine::new().gpu(0, "amdgpu", "1").overrides().is_empty());
        assert!(Machine::new().gpu(0, "i915", "1").overrides().is_empty());
        assert!(Machine::new().gpu(0, "nouveau", "1").overrides().is_empty());
        assert!(hybrid().var(PRIME_OFFLOAD_VAR, "0").overrides().is_empty());
    }

    #[test]
    fn missing_sysfs_needs_no_override() {
        let paths = GpuPaths {
            drm_root: PathBuf::from("/nonexistent/drm"),
            prime_discrete: PathBuf::from("/nonexistent/prime-discrete"),
        };
        assert!(overrides(|_| None, &paths).is_empty());
    }

    #[test]
    fn variables_set_by_the_user_are_kept() {
        let machine = Machine::new()
            .gpu(0, NVIDIA, "1")
            .var(WAYLAND_DISPLAY_VAR, "wayland-0")
            .var(DISABLE_DMABUF_VAR, "0");
        assert_eq!(machine.overrides(), [(DISABLE_EXPLICIT_SYNC_VAR, ENABLED)]);
        let both = machine.var(DISABLE_EXPLICIT_SYNC_VAR, "0");
        assert!(both.overrides().is_empty());
    }

    #[test]
    fn safe_rendering_one_disables_dmabuf_on_any_gpu() {
        let machine = hybrid().var(SAFE_RENDERING_VAR, "1");
        assert_eq!(machine.overrides(), [(DISABLE_DMABUF_VAR, ENABLED)]);
    }

    #[test]
    fn safe_rendering_two_also_disables_compositing() {
        let machine = hybrid().var(SAFE_RENDERING_VAR, "2");
        assert_eq!(
            machine.overrides(),
            [
                (DISABLE_DMABUF_VAR, ENABLED),
                (DISABLE_COMPOSITING_VAR, ENABLED)
            ]
        );
    }

    #[test]
    fn safe_rendering_on_nvidia_lists_each_variable_once() {
        let machine = Machine::new()
            .gpu(0, NVIDIA, "1")
            .var(SAFE_RENDERING_VAR, "1");
        assert_eq!(machine.overrides(), [(DISABLE_DMABUF_VAR, ENABLED)]);
    }

    #[test]
    fn unknown_safe_rendering_values_are_ignored() {
        for value in ["0", "3", "yes", ""] {
            assert!(
                hybrid()
                    .var(SAFE_RENDERING_VAR, value)
                    .overrides()
                    .is_empty()
            );
        }
    }

    #[test]
    fn safe_rendering_replaces_contrary_user_values() {
        let machine = hybrid()
            .var(SAFE_RENDERING_VAR, "2")
            .var(DISABLE_DMABUF_VAR, "0")
            .var(DISABLE_COMPOSITING_VAR, "0");
        let overrides = machine.full_overrides();
        assert_eq!(
            overrides,
            [
                EnvOverride {
                    name: DISABLE_DMABUF_VAR,
                    value: ENABLED,
                    replaced: Some(OsString::from("0")),
                },
                EnvOverride {
                    name: DISABLE_COMPOSITING_VAR,
                    value: ENABLED,
                    replaced: Some(OsString::from("0")),
                },
            ]
        );
        assert_eq!(
            replaced_values_notice(&overrides).as_deref(),
            Some(
                "AIPDX_SAFE_RENDERING replaces WEBKIT_DISABLE_DMABUF_RENDERER=\"0\" -> \"1\", \
                 WEBKIT_DISABLE_COMPOSITING_MODE=\"0\" -> \"1\""
            )
        );
    }

    #[test]
    fn safe_rendering_replaces_only_the_variables_it_controls() {
        let machine = Machine::new()
            .gpu(0, NVIDIA, "1")
            .var(WAYLAND_DISPLAY_VAR, "wayland-0")
            .var(SAFE_RENDERING_VAR, "1")
            .var(DISABLE_DMABUF_VAR, "0")
            .var(DISABLE_EXPLICIT_SYNC_VAR, "0");
        let overrides = machine.full_overrides();
        assert_eq!(machine.overrides(), [(DISABLE_DMABUF_VAR, ENABLED)]);
        assert_eq!(
            replaced_values_notice(&overrides).as_deref(),
            Some("AIPDX_SAFE_RENDERING replaces WEBKIT_DISABLE_DMABUF_RENDERER=\"0\" -> \"1\"")
        );
    }

    #[test]
    fn safe_rendering_leaves_matching_user_values_alone() {
        let machine = hybrid()
            .var(SAFE_RENDERING_VAR, "2")
            .var(DISABLE_COMPOSITING_VAR, ENABLED);
        let overrides = machine.full_overrides();
        assert_eq!(machine.overrides(), [(DISABLE_DMABUF_VAR, ENABLED)]);
        assert_eq!(replaced_values_notice(&overrides), None);
    }

    #[test]
    fn automatic_overrides_print_no_notice() {
        let machine = Machine::new().gpu(0, NVIDIA, "1");
        assert_eq!(replaced_values_notice(&machine.full_overrides()), None);
    }
}
