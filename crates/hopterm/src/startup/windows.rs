//! Windows Remote Desktop and basic display adapters can expose only OpenGL 1.1.
//! Select a native backend before opening the workspace UI or launching shells.
use super::Startup;
use crate::{App, smoke::Smoke};
use eframe::{NativeOptions, Renderer, egui_wgpu::WgpuSetupCreateNew};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backend {
    OpenGL,
    Direct3D,
    Software,
}

fn order(software: bool, session: &str) -> &'static [Backend] {
    use Backend::*;
    if software {
        &[Software]
    } else if session.to_ascii_uppercase().starts_with("RDP-") {
        &[Direct3D, Software, OpenGL]
    } else {
        &[OpenGL, Direct3D, Software]
    }
}

fn configure(options: &mut NativeOptions, backend: Backend) {
    if backend == Backend::OpenGL {
        options.renderer = Renderer::Glow;
        return;
    }
    options.renderer = Renderer::Wgpu;
    // Bound the presentation queue on remote displays. Dithering adds
    // per-pixel work on WARP even when the terminal is a single flat color.
    options.dithering = false;
    options.wgpu_options.desired_maximum_frame_latency = Some(1);
    let mut setup = WgpuSetupCreateNew::default();
    setup.instance_descriptor.backends = wgpu::Backends::DX12;
    // Windows supplies FXC. No separate shader compiler or Vulkan SDK is needed.
    setup
        .instance_descriptor
        .backend_options
        .dx12
        .shader_compiler = wgpu::Dx12Compiler::Fxc;
    if backend == Backend::Software {
        setup.native_adapter_selector = Some(std::sync::Arc::new(|adapters, surface| {
            adapters
                .iter()
                .find(|a| {
                    a.get_info().device_type == wgpu::DeviceType::Cpu
                        && surface.is_none_or(|s| a.is_surface_supported(s))
                })
                .cloned()
                .ok_or_else(|| "No compatible Windows software rendering adapter".to_owned())
        }));
    }
    options.wgpu_options.wgpu_setup = setup.into();
}

pub fn run(options: NativeOptions, smoke: Option<Smoke>, startup: Startup) -> eframe::Result {
    let software = std::env::var_os("HOPTERM_SOFTWARE_RENDERING").is_some_and(|v| v == "1");
    let session = std::env::var("SESSIONNAME").unwrap_or_default();
    let testing = smoke.is_some();
    let mut pending = Some((smoke, startup));
    let mut attempts = order(software, &session).iter().peekable();
    while let Some(&backend) = attempts.next() {
        let mut attempt = options.clone();
        configure(&mut attempt, backend);
        let result = eframe::run_native(
            "HopTerm",
            attempt,
            Box::new(|cc| {
                // Both renderers create their device before invoking this closure.
                let (smoke, startup) = pending.take().ok_or("HopTerm already started")?;
                crate::software::install(cc);
                let cpu = cc
                    .wgpu_render_state
                    .as_ref()
                    .is_some_and(|s| s.adapter.get_info().device_type == wgpu::DeviceType::Cpu);
                let choice = std::env::var_os("HOPTERM_LEAN_UI");
                crate::lean::enable(crate::lean::decide(choice.as_deref(), &session, cpu));
                if testing {
                    eprintln!("HopTerm renderer: {backend:?}");
                    eprintln!("HopTerm lean UI: {}", crate::lean::active());
                }
                Ok(Box::new(App::new(&cc.egui_ctx, smoke, startup)))
            }),
        );
        let Err(error) = result else { return Ok(()) };
        eprintln!("HopTerm {backend:?}: {error}");
        // Never reopen a running app, repeat a command, or restore sessions twice.
        if pending.is_some() && attempts.peek().is_some() {
            continue;
        }
        if !testing {
            let reason = if pending.is_none() {
                "HopTerm lost its display. Reconnect your desktop session and reopen HopTerm."
            } else if software {
                "Windows software rendering failed. Clear HOPTERM_SOFTWARE_RENDERING and try again with a working display driver."
            } else {
                "HopTerm could not open a window using OpenGL or Direct3D. Check your display driver and try again in an interactive Windows desktop session."
            };
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("HopTerm display error")
                .set_description(reason)
                .show();
        }
        return Err(error);
    }
    unreachable!("at least one renderer")
}

#[cfg(test)]
mod tests {
    use super::{Backend::*, order};

    #[test]
    fn rdp_tries_direct3d_without_requiring_modern_opengl() {
        for session in ["RDP-Tcp#0", "rdp-tcp#22"] {
            assert_eq!(order(false, session), &[Direct3D, Software, OpenGL]);
        }
    }

    #[test]
    fn basic_display_can_fall_back_even_without_a_session_name() {
        for session in ["Console", ""] {
            assert_eq!(order(false, session), &[OpenGL, Direct3D, Software]);
        }
    }

    #[test]
    fn software_only_tests_cannot_pass_using_a_hardware_adapter() {
        assert_eq!(order(true, "RDP-Tcp#0"), &[Software]);
        assert_eq!(order(true, ""), &[Software]);
    }
}
