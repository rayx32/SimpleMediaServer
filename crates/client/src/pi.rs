//! The client device determines rendering and decoding, even for a paired library.
use slint::{GraphicsAPI, RenderingState};
use std::{env, ffi::CStr, fs, path::Path, sync::LazyLock};

#[cfg(target_os = "linux")]
pub mod refresh;

fn is_pi4(compatible: &str) -> bool {
    // The device tree contains a NUL-separated list of board and SoC IDs.
    compatible
        .split('\0')
        .any(|id| id == "raspberrypi,4-model-b")
}

pub static PI4: LazyLock<bool> = LazyLock::new(|| {
    cfg!(target_os = "linux")
        && fs::read_to_string("/proc/device-tree/compatible")
            .or_else(|_| fs::read_to_string("/sys/firmware/devicetree/base/compatible"))
            .is_ok_and(|ids| is_pi4(&ids))
});

pub fn wayland() -> bool {
    env::var_os("WAYLAND_DISPLAY").is_some_and(|s| !s.is_empty())
}

// A display preference belongs to the player, including when paired over SSH.
const COMPAT_FILE: &str = "4k-compatibility";
// Keep the setting selected by Pi clients on v0.2.4.
const LIMIT_FILE: &str = "4k-60hz";

pub fn automatic_4k(home: &Path) -> bool {
    !home.join(COMPAT_FILE).exists()
}

pub fn limit_refresh(home: &Path) -> bool {
    home.join(LIMIT_FILE).exists()
}

fn toggle(file: std::path::PathBuf) -> std::io::Result<()> {
    if file.exists() {
        fs::remove_file(file)?;
    } else {
        fs::File::create_new(file)?;
    }
    Ok(())
}

pub fn toggle_4k(home: &Path) -> std::io::Result<()> {
    toggle(home.join(COMPAT_FILE))
}

pub fn toggle_refresh(home: &Path) -> std::io::Result<()> {
    toggle(home.join(LIMIT_FILE))
}

pub fn select_renderer() -> anyhow::Result<()> {
    if *PI4 && env::var_os("SLINT_BACKEND").is_none() {
        slint::BackendSelector::new()
            .backend_name("winit-femtovg".into())
            .require_opengl_es_with_version(3, 0)
            .select()
            .map_err(|e| anyhow::anyhow!("Could not select OpenGL ES for the Pi interface: {e}"))?;
    }
    Ok(())
}

pub fn report_renderer(window: &slint::Window) {
    if !*PI4 {
        return;
    }
    // A GL context alone doesn't distinguish V3D from Mesa software rendering.
    let result = window.set_rendering_notifier(|state, api| {
        let (RenderingState::RenderingSetup, GraphicsAPI::NativeOpenGL { get_proc_address }) =
            (state, api)
        else {
            return;
        };
        const GL_RENDERER: u32 = 0x1F01;
        let address = get_proc_address(c"glGetString");
        if address.is_null() {
            return;
        }
        // SAFETY: Slint makes the context current during RenderingSetup.
        // glGetString(GL_RENDERER) returns a driver-owned C string or null.
        unsafe {
            let get_string: unsafe extern "system" fn(u32) -> *const std::ffi::c_char =
                std::mem::transmute(address);
            let renderer = get_string(GL_RENDERER);
            if !renderer.is_null() {
                eprintln!(
                    "Slint OpenGL renderer: {}",
                    CStr::from_ptr(renderer).to_string_lossy()
                );
            }
        }
    });
    if result.is_err() {
        eprintln!("Slint OpenGL renderer unavailable. Check SLINT_BACKEND and Mesa.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compatibility_is_local_to_the_player() -> anyhow::Result<()> {
        let local = tempfile::tempdir()?;
        let paired = tempfile::tempdir()?;
        assert!(automatic_4k(local.path()));
        assert!(!limit_refresh(local.path()));
        toggle_refresh(local.path())?;
        assert!(limit_refresh(local.path()));
        assert!(!limit_refresh(paired.path()));
        toggle_4k(local.path())?;
        assert!(!automatic_4k(local.path()));
        assert!(automatic_4k(paired.path()));
        assert!(limit_refresh(local.path()));
        toggle_refresh(local.path())?;
        assert!(!limit_refresh(local.path()));
        toggle_4k(local.path())?;
        assert!(automatic_4k(local.path()));
        Ok(())
    }

    #[test]
    fn identifies_the_board_not_the_architecture() {
        assert!(is_pi4("raspberrypi,4-model-b\0brcm,bcm2711\0"));
        assert!(!is_pi4("raspberrypi,5-model-b\0brcm,bcm2712\0"));
        assert!(!is_pi4("brcm,bcm2711\0"));
        assert!(!is_pi4(""));
    }
}
