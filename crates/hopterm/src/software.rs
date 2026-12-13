//! Cheap opaque fills for Windows software rendering. Egui's usual fragment
//! shader samples the font atlas even for a flat background. On WARP that
//! dominates frame time in a mostly empty terminal.
use eframe::egui_wgpu::{Callback, CallbackResources, CallbackTrait, RenderState};
use egui::{Color32, Painter, Rect};
use std::collections::HashMap;
use wgpu::util::DeviceExt as _;

type Colors = [Color32; 4];

#[derive(Clone)]
struct Panel {
    pipeline: wgpu::RenderPipeline,
    colors: wgpu::Buffer,
}

impl CallbackTrait for Panel {
    fn paint(
        &self,
        _: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        _: &CallbackResources,
    ) {
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, self.colors.slice(..));
        pass.draw(0..4, 0..1);
    }
}

#[derive(Clone)]
struct Palette {
    device: wgpu::Device,
    pipeline: wgpu::RenderPipeline,
    colors: HashMap<Colors, wgpu::Buffer>,
}

pub fn install(cc: &eframe::CreationContext<'_>) {
    let Some(state) = &cc.wgpu_render_state else {
        return;
    };
    if state.adapter.get_info().device_type != wgpu::DeviceType::Cpu
        || state.target_format.is_srgb()
    {
        return;
    }
    let palette = Palette {
        device: state.device.clone(),
        pipeline: pipeline(state),
        colors: HashMap::new(),
    };
    cc.egui_ctx
        .data_mut(|d| d.insert_temp(egui::Id::NULL, Some(palette)));
}

// Small controls stay on egui's batched path. The callback has its own
// pipeline switch and is only worthwhile for a large opaque region.
pub fn paint(p: &Painter, rect: Rect, colors: Colors) -> bool {
    if !p.is_visible()
        || p.opacity() != 1.0
        || !rect.is_finite()
        || rect.area() < 6000.0
        || !rect.is_positive()
        || !colors.iter().all(|c| c.is_opaque())
    {
        return false;
    }
    let panel = p.ctx().data_mut(|d| {
        let palette = d
            .get_temp_mut_or_default::<Option<Palette>>(egui::Id::NULL)
            .as_mut()?;
        if palette.colors.len() >= 64 {
            palette.colors.clear();
        }
        let colors = palette.colors.entry(colors).or_insert_with(|| {
            palette
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("HopTerm panel colors"),
                    contents: colors.map(|color| color.to_array()).as_flattened(),
                    usage: wgpu::BufferUsages::VERTEX,
                })
        });
        Some(Panel {
            pipeline: palette.pipeline.clone(),
            colors: colors.clone(),
        })
    });
    if let Some(panel) = panel {
        p.add(Callback::new_paint_callback(rect, panel));
        true
    } else {
        false
    }
}

fn pipeline(state: &RenderState) -> wgpu::RenderPipeline {
    let shader = state
        .device
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("HopTerm opaque panels"),
            source: wgpu::ShaderSource::Wgsl(
                r#"
            struct Vertex {
                @builtin(position) pos: vec4<f32>,
                @location(0) color: vec4<f32>,
            };
            @vertex fn vertex(@builtin(vertex_index) i: u32, @location(0) c: vec4<f32>) -> Vertex {
                let x = f32(i & 1u) * 2.0 - 1.0;
                let y = 1.0 - f32(i >> 1u) * 2.0;
                return Vertex(vec4<f32>(x, y, 0.0, 1.0), c);
            }
            @fragment fn fragment(in: Vertex) -> @location(0) vec4<f32> {
                return in.color;
            }
        "#
                .into(),
            ),
        });
    state
        .device
        .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("HopTerm opaque panels"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: 4,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Unorm8x4],
                }],
                compilation_options: Default::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fragment"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: state.target_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            multiview: None,
            cache: None,
        })
}
