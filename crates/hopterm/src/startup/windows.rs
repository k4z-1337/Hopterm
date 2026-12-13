//! Windows Remote Desktop and basic display adapters can expose only OpenGL 1.1.
//! Select a native backend before opening the workspace UI or launching shells.
use super::Startup;
use crate::{App, smoke::Smoke};
use eframe::{NativeOptions, Renderer, UserEvent, egui_wgpu::WgpuSetupCreateNew};
use egui_winit::winit::{
    event_loop::EventLoop, platform::run_on_demand::EventLoopExtRunOnDemand as _,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backend {
    /// CPU rendering presented through GDI. See `crate::gdi`.
    Gdi,
    OpenGL,
    Direct3D,
    /// Direct3D on Microsoft WARP.
    Software,
}

/// `HOPTERM_RENDERER` picks exactly one renderer, with no fallback.
fn forced(value: &str) -> Option<Backend> {
    match value.trim().to_ascii_lowercase().as_str() {
        "gdi" => Some(Backend::Gdi),
        "d3d" | "direct3d" => Some(Backend::Direct3D),
        "warp" | "software" => Some(Backend::Software),
        "opengl" | "gl" => Some(Backend::OpenGL),
        _ => None,
    }
}

fn order(forced: Option<Backend>, software: bool, session: &str) -> &'static [Backend] {
    use Backend::*;
    match forced {
        Some(Gdi) => &[Gdi],
        Some(OpenGL) => &[OpenGL],
        Some(Direct3D) => &[Direct3D],
        Some(Software) => &[Software],
        None if software => &[Gdi, Software],
        // Remote Desktop sends every presented pixel over the network. GDI
        // sends only the parts of the window that changed.
        None if session.to_ascii_uppercase().starts_with("RDP-") => {
            &[Gdi, Direct3D, Software, OpenGL]
        }
        None => &[OpenGL, Direct3D, Software],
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

fn announce(testing: bool, backend: Backend) {
    if testing {
        eprintln!("HopTerm renderer: {backend:?}");
        eprintln!("HopTerm lean UI: {}", crate::lean::active());
    }
}

pub fn run(options: NativeOptions, smoke: Option<Smoke>, startup: Startup) -> eframe::Result {
    let forced = std::env::var("HOPTERM_RENDERER")
        .ok()
        .and_then(|v| forced(&v));
    let software = std::env::var_os("HOPTERM_SOFTWARE_RENDERING").is_some_and(|v| v == "1");
    let session = std::env::var("SESSIONNAME").unwrap_or_default();
    let choice = std::env::var_os("HOPTERM_LEAN_UI");
    let testing = smoke.is_some();
    let mut pending = Some((smoke, startup));
    // winit allows one event loop per process. Once GDI has created it, the
    // remaining renderers must run on the same loop.
    let mut shared: Option<EventLoop<UserEvent>> = None;
    let mut attempts = order(forced, software, &session).iter().peekable();
    while let Some(&backend) = attempts.next() {
        let result = if backend == Backend::Gdi {
            let event_loop = match &mut shared {
                Some(event_loop) => event_loop,
                None => match EventLoop::<UserEvent>::with_user_event().build() {
                    Ok(event_loop) => shared.insert(event_loop),
                    Err(e) => {
                        eprintln!("HopTerm Gdi: {e}");
                        if attempts.peek().is_some() {
                            continue;
                        }
                        return Err(e.into());
                    }
                },
            };
            let viewport = options.viewport.clone().with_title("HopTerm");
            let pending = &mut pending;
            let choice = choice.as_deref();
            let session = &session;
            crate::gdi::run(
                event_loop,
                viewport,
                Box::new(move |ctx| {
                    let (smoke, startup) = pending.take().expect("HopTerm starts once");
                    crate::lean::enable(crate::lean::decide(choice, session, true));
                    announce(testing, backend);
                    App::new(ctx, smoke, startup)
                }),
            )
            .map_err(|reason| eframe::Error::AppCreation(reason.into()))
        } else {
            let mut attempt = options.clone();
            configure(&mut attempt, backend);
            let creator: eframe::AppCreator<'_> = Box::new(|cc| {
                // Both renderers create their device before invoking this closure.
                let (smoke, startup) = pending.take().ok_or("HopTerm already started")?;
                crate::software::install(cc);
                let cpu = cc
                    .wgpu_render_state
                    .as_ref()
                    .is_some_and(|s| s.adapter.get_info().device_type == wgpu::DeviceType::Cpu);
                crate::lean::enable(crate::lean::decide(choice.as_deref(), &session, cpu));
                announce(testing, backend);
                Ok(Box::new(App::new(&cc.egui_ctx, smoke, startup)))
            });
            match &mut shared {
                None => eframe::run_native("HopTerm", attempt, creator),
                Some(event_loop) => {
                    // eframe keeps its own errors on this path. Whether the
                    // app started is still known from `pending`.
                    let mut app = eframe::create_native("HopTerm", attempt, creator, event_loop);
                    let result = event_loop.run_app_on_demand(&mut app);
                    drop(app);
                    match result {
                        Err(e) => Err(e.into()),
                        Ok(()) if pending.is_some() => Err(eframe::Error::AppCreation(
                            format!("{backend:?} did not start").into(),
                        )),
                        Ok(()) => Ok(()),
                    }
                }
            }
        };
        let Err(error) = result else { return Ok(()) };
        eprintln!("HopTerm {backend:?}: {error}");
        // Never reopen a running app, repeat a command, or restore sessions twice.
        if pending.is_some() && attempts.peek().is_some() {
            continue;
        }
        if !testing {
            let reason = if pending.is_none() {
                "HopTerm lost its display. Reconnect your desktop session and reopen HopTerm."
            } else if forced.is_some() {
                "The renderer chosen with HOPTERM_RENDERER failed. Clear HOPTERM_RENDERER and try again."
            } else if software {
                "Windows software rendering failed. Clear HOPTERM_SOFTWARE_RENDERING and try again with a working display driver."
            } else {
                "HopTerm could not open a window using GDI, OpenGL or Direct3D. Check your display driver and try again in an interactive Windows desktop session."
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
    use super::{Backend::*, forced, order};

    #[test]
    fn rdp_draws_through_gdi_and_keeps_gpu_fallbacks() {
        for session in ["RDP-Tcp#0", "rdp-tcp#22"] {
            assert_eq!(
                order(None, false, session),
                &[Gdi, Direct3D, Software, OpenGL]
            );
        }
    }

    #[test]
    fn local_desktops_keep_gpu_first() {
        for session in ["Console", ""] {
            assert_eq!(order(None, false, session), &[OpenGL, Direct3D, Software]);
        }
    }

    #[test]
    fn software_only_tests_cannot_pass_using_a_hardware_adapter() {
        assert_eq!(order(None, true, "RDP-Tcp#0"), &[Gdi, Software]);
        assert_eq!(order(None, true, ""), &[Gdi, Software]);
    }

    #[test]
    fn an_explicit_renderer_is_the_only_attempt() {
        assert_eq!(forced("gdi"), Some(Gdi));
        assert_eq!(forced(" D3D "), Some(Direct3D));
        assert_eq!(forced("opengl"), Some(OpenGL));
        assert_eq!(forced("warp"), Some(Software));
        assert_eq!(forced("vulkan"), None);
        assert_eq!(forced(""), None);
        for (choice, only) in [(Gdi, Gdi), (Direct3D, Direct3D), (OpenGL, OpenGL)] {
            for (software, session) in [(true, "RDP-Tcp#0"), (false, "Console")] {
                assert_eq!(order(Some(choice), software, session), &[only]);
            }
        }
    }
}
