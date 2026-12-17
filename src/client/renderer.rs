//! wgpu renderer: one instanced pipeline drawing solid rects and atlas glyphs.

use super::font::{Atlas, Fonts, ATLAS};
use crate::config::Config;
use crate::protocol::{Cell, CursorShape, F_BOLD, F_ITALIC, F_SPACER, F_STRIKE, F_UNDERLINE, F_WIDE};
use crate::theme::Rgb;
use bytemuck::{Pod, Zeroable};
use std::sync::Arc;
use winit::window::Window;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Inst {
    pos: [f32; 2],
    size: [f32; 2],
    uv: [f32; 4],
    color: [f32; 4],
    kind: f32,
    _pad: [f32; 3],
}

const SHADER: &str = r#"
struct U { screen: vec2<f32>, pad: vec2<f32> };
@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var atlas: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;

struct VIn {
    @builtin(vertex_index) vi: u32,
    @location(0) pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) uv: vec4<f32>,
    @location(3) color: vec4<f32>,
    @location(4) kind: f32,
};
struct VOut {
    @builtin(position) p: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) kind: f32,
};

@vertex
fn vs(i: VIn) -> VOut {
    let c = vec2<f32>(f32(i.vi & 1u), f32((i.vi >> 1u) & 1u));
    let px = i.pos + c * i.size;
    var o: VOut;
    o.p = vec4<f32>(px.x / u.screen.x * 2.0 - 1.0, 1.0 - px.y / u.screen.y * 2.0, 0.0, 1.0);
    o.uv = i.uv.xy + c * i.uv.zw;
    o.color = i.color;
    o.kind = i.kind;
    return o;
}

@fragment
fn fs(i: VOut) -> @location(0) vec4<f32> {
    if (i.kind < 0.5) {
        return i.color;
    }
    let t = textureSample(atlas, samp, i.uv);
    if (i.kind > 1.5) {
        return t;
    }
    return vec4<f32>(i.color.rgb, i.color.a * t.a);
}
"#;

fn rgba(c: Rgb) -> [f32; 4] {
    [c.0 as f32 / 255.0, c.1 as f32 / 255.0, c.2 as f32 / 255.0, 1.0]
}

/// Translucent: CAMetalLayer composites premultiplied output, which is what our
/// "over" blending produces on a transparent clear.
fn alpha_mode_for(opacity: f32, modes: &[wgpu::CompositeAlphaMode]) -> wgpu::CompositeAlphaMode {
    if opacity < 1.0 {
        [wgpu::CompositeAlphaMode::PostMultiplied, wgpu::CompositeAlphaMode::PreMultiplied]
            .into_iter()
            .find(|m| modes.contains(m))
            .unwrap_or(modes[0])
    } else {
        wgpu::CompositeAlphaMode::Opaque
    }
}

fn titlebar_inset(cfg: &Config) -> f32 {
    if cfg!(target_os = "macos") && cfg.window.titlebar_style() == "transparent" {
        cfg.window.titlebar_inset.unwrap_or(28.0)
    } else {
        0.0
    }
}

pub struct Renderer {
    pub window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    uniform: wgpu::Buffer,
    inst_buf: wgpu::Buffer,
    inst_cap: usize,
    atlas_tex: wgpu::Texture,
    pub atlas: Atlas,
    pub fonts: Fonts,
    pub padding: f32,
    /// Extra top inset (transparent title bar), physical pixels. Zero in fullscreen.
    pub pad_top: f32,
    /// The title bar inset when windowed, physical pixels.
    titlebar_inset: f32,
    fullscreen: bool,
    opacity: f32,
    alpha_modes: Vec<wgpu::CompositeAlphaMode>,
    insts: Vec<Inst>,
}

impl Renderer {
    pub fn new(window: Arc<Window>, cfg: &Config, font_size: f32) -> anyhow::Result<Renderer> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let surface = instance.create_surface(window.clone())?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?;
        let size = window.inner_size();
        let caps = surface.get_capabilities(&adapter);
        // Non-sRGB target: colors are blended in gamma space like classic terminals.
        let format = caps.formats.iter().copied().find(|f| !f.is_srgb()).unwrap_or(caps.formats[0]);
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or_else(|| anyhow::anyhow!("surface unsupported"))?;
        config.format = format;
        config.present_mode = wgpu::PresentMode::Fifo;
        let opacity = cfg.window.opacity();
        // Translucent: CAMetalLayer composites premultiplied output, which is what
        // our "over" blending produces from a premultiplied clear color.
        let alpha_modes = caps.alpha_modes.clone();
        config.alpha_mode = alpha_mode_for(opacity, &alpha_modes);
        config.desired_maximum_frame_latency = 1;
        surface.configure(&device, &config);

        let atlas_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("atlas"),
            size: wgpu::Extent3d { width: ATLAS, height: ATLAS, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = atlas_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uniform"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&sampler) },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let attrs = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32x4, 4 => Float32];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Inst>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &attrs,
                })],
            },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let inst_cap = 16 * 1024;
        let inst_buf = Self::make_inst_buf(&device, inst_cap);
        let scale = window.scale_factor() as f32;
        let fonts = Fonts::new(&cfg.font, font_size, scale)?;
        Ok(Renderer {
            window,
            surface,
            device,
            queue,
            config,
            pipeline,
            bind_group,
            uniform,
            inst_buf,
            inst_cap,
            atlas_tex,
            atlas: Atlas::new(),
            fonts,
            padding: cfg.window.padding * scale,
            pad_top: titlebar_inset(cfg) * scale,
            titlebar_inset: titlebar_inset(cfg) * scale,
            fullscreen: false,
            opacity,
            alpha_modes,
            insts: Vec::with_capacity(inst_cap),
        })
    }

    fn make_inst_buf(device: &wgpu::Device, cap: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("instances"),
            size: (cap * std::mem::size_of::<Inst>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    pub fn set_font(&mut self, cfg: &Config, size: f32) {
        let scale = self.window.scale_factor() as f32;
        if let Ok(f) = Fonts::new(&cfg.font, size, scale) {
            self.fonts = f;
            self.atlas.clear();
            self.padding = cfg.window.padding * scale;
            self.titlebar_inset = titlebar_inset(cfg) * scale;
            self.update_pad_top();
        }
    }

    /// Apply window settings after a config reload. Rebuilds fonts only if they changed.
    pub fn apply_config(&mut self, old: &Config, cfg: &Config, size: f32, size_changed: bool) {
        if old.font != cfg.font || size_changed {
            self.set_font(cfg, size);
        } else {
            let scale = self.window.scale_factor() as f32;
            self.padding = cfg.window.padding * scale;
            self.titlebar_inset = titlebar_inset(cfg) * scale;
            self.update_pad_top();
        }
        let opacity = cfg.window.opacity();
        if opacity != self.opacity {
            self.opacity = opacity;
            let mode = alpha_mode_for(opacity, &self.alpha_modes);
            if mode != self.config.alpha_mode {
                self.config.alpha_mode = mode;
                self.surface.configure(&self.device, &self.config);
            }
        }
    }

    /// Fullscreen hides the title bar, so drop its inset. Returns whether the
    /// inset changed (the grid size may need resending).
    pub fn set_fullscreen(&mut self, fullscreen: bool) -> bool {
        if fullscreen == self.fullscreen {
            return false;
        }
        self.fullscreen = fullscreen;
        let old = self.pad_top;
        self.update_pad_top();
        old != self.pad_top
    }

    fn update_pad_top(&mut self) {
        self.pad_top = if self.fullscreen { 0.0 } else { self.titlebar_inset };
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        if w == 0 || h == 0 {
            return;
        }
        self.config.width = w;
        self.config.height = h;
        self.surface.configure(&self.device, &self.config);
    }

    /// Grid size that fits the current surface.
    /// Grid cell under a physical pixel position.
    pub fn cell_at(&self, x: f64, y: f64) -> (u16, u16) {
        let (cols, rows) = self.grid_size();
        let (cw, ch) = self.fit_cell(cols, rows);
        let cx = ((x as f32 - self.padding) / cw).max(0.0);
        let cy = ((y as f32 - self.padding - self.pad_top) / ch).max(0.0);
        (cx as u16, cy as u16)
    }

    /// Cell size stretched by under one cell in total so the grid fills the
    /// surface exactly (no leftover strip below or right of it). Falls back to
    /// the font's own size while the grid being drawn isn't the one that fits.
    fn fit_cell(&self, cols: u16, rows: u16) -> (f32, f32) {
        let (cw, ch) = (self.fonts.cell_w, self.fonts.cell_h);
        if (cols, rows) != self.grid_size() {
            return (cw, ch);
        }
        let w = self.config.width as f32 - 2.0 * self.padding;
        let h = self.config.height as f32 - 2.0 * self.padding - self.pad_top;
        (w / cols as f32, h / rows as f32)
    }

    pub fn cell_height(&self) -> f32 {
        self.fonts.cell_h
    }

    pub fn grid_size(&self) -> (u16, u16) {
        let w = self.config.width as f32 - 2.0 * self.padding;
        let h = self.config.height as f32 - 2.0 * self.padding - self.pad_top;
        (((w / self.fonts.cell_w).floor() as u16).max(10), ((h / self.fonts.cell_h).floor() as u16).max(3))
    }

    fn glyph(&mut self, ch: char, style: u8, x: f32, y: f32, color: Rgb) {
        if let Some(g) = self.atlas.get(&mut self.fonts, ch, style) {
            let a = ATLAS as f32;
            self.insts.push(Inst {
                pos: [(x + g.ox).round(), (y + g.oy).round()],
                size: [g.w as f32, g.h as f32],
                uv: [g.ax as f32 / a, g.ay as f32 / a, g.w as f32 / a, g.h as f32 / a],
                color: rgba(color),
                kind: if g.color { 2.0 } else { 1.0 },
                _pad: [0.0; 3],
            });
        }
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: Rgb) {
        self.insts.push(Inst { pos: [x, y], size: [w, h], uv: [0.0; 4], color: rgba(color), kind: 0.0, _pad: [0.0; 3] });
    }

    pub fn render(
        &mut self,
        cols: u16,
        rows: u16,
        cells: &[Cell],
        cursor: (u16, u16),
        shape: CursorShape,
        cursor_color: Rgb,
        background: Rgb,
    ) {
        let (cw, ch) = self.fit_cell(cols, rows);
        let pad = self.padding;
        let top = self.padding + self.pad_top;
        let (win_w, win_h) = (self.config.width as f32, self.config.height as f32);
        self.insts.clear();
        // Backgrounds (merge horizontal runs of equal color).
        for y in 0..rows as usize {
            let row = &cells[y * cols as usize..(y + 1) * cols as usize];
            let mut x = 0;
            while x < row.len() {
                let bg = row[x].bg;
                let start = x;
                while x < row.len() && row[x].bg == bg {
                    x += 1;
                }
                if bg != background {
                    // The window is rarely a whole number of cells, so edge cells
                    // stretch their background into the leftover pixels and padding
                    // (e.g. a status line reaches the window edge).
                    let x0 = if start == 0 { 0.0 } else { pad + start as f32 * cw };
                    let x1 = if x == row.len() { win_w } else { pad + x as f32 * cw };
                    let y0 = if y == 0 { self.pad_top } else { top + y as f32 * ch };
                    let y1 = if y + 1 == rows as usize { win_h } else { top + (y + 1) as f32 * ch };
                    self.rect(x0, y0, x1 - x0, y1 - y0, bg);
                }
            }
        }
        let (cx, cy) = cursor;
        let cursor_visible = shape != CursorShape::Hidden && cx < cols && cy < rows;
        if cursor_visible {
            let (x, y) = (pad + cx as f32 * cw, top + cy as f32 * ch);
            let wide = cells.get(cy as usize * cols as usize + cx as usize).is_some_and(|c| c.flags & F_WIDE != 0);
            let t = (self.fonts.px / 8.0).round().max(2.0);
            match shape {
                CursorShape::Block => self.rect(x, y, if wide { cw * 2.0 } else { cw }, ch, cursor_color),
                CursorShape::Beam => self.rect(x, y, t, ch, cursor_color),
                CursorShape::Underline => self.rect(x, y + ch - t, cw, t, cursor_color),
                CursorShape::Hidden => {}
            }
        }
        // Glyphs + decorations.
        let line_t = (self.fonts.px / 14.0).round().max(1.0);
        for y in 0..rows {
            for x in 0..cols {
                let c = cells[y as usize * cols as usize + x as usize];
                if c.flags & F_SPACER != 0 {
                    continue;
                }
                let (px, py) = (pad + x as f32 * cw, top + y as f32 * ch);
                let fg = if cursor_visible && shape == CursorShape::Block && (x, y) == cursor { c.bg } else { c.fg };
                if c.ch != ' ' && c.ch != '\0' {
                    let style = (c.flags & F_BOLD != 0) as u8
                        | (((c.flags & F_ITALIC != 0) as u8) << 1)
                        | (((c.flags & F_WIDE != 0) as u8) << 2);
                    self.glyph(c.ch, style, px, py, fg);
                }
                let w = if c.flags & F_WIDE != 0 { cw * 2.0 } else { cw };
                if c.flags & F_UNDERLINE != 0 {
                    self.rect(px, py + self.fonts.baseline + line_t, w, line_t, fg);
                }
                if c.flags & F_STRIKE != 0 {
                    self.rect(px, py + ch / 2.0, w, line_t, fg);
                }
            }
        }
        self.flush_atlas();
        self.draw(background);
    }

    fn flush_atlas(&mut self) {
        if self.atlas.reset {
            self.atlas.reset = false;
        }
        for (g, bm) in self.atlas.uploads.drain(..) {
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.atlas_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: g.ax, y: g.ay, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                &bm,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(g.w * 4), rows_per_image: Some(g.h) },
                wgpu::Extent3d { width: g.w, height: g.h, depth_or_array_layers: 1 },
            );
        }
    }

    fn draw(&mut self, background: Rgb) {
        if self.insts.len() > self.inst_cap {
            self.inst_cap = self.insts.len().next_power_of_two();
            self.inst_buf = Self::make_inst_buf(&self.device, self.inst_cap);
        }
        let u = [self.config.width as f32, self.config.height as f32, 0.0, 0.0];
        self.queue.write_buffer(&self.uniform, 0, bytemuck::cast_slice(&u));
        self.queue.write_buffer(&self.inst_buf, 0, bytemuck::cast_slice(&self.insts));
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return;
            }
            _ => return,
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let bg = rgba(background);
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(if self.opacity < 1.0 {
                            // Translucent: the window itself paints the background (so it
                            // follows the system's rounded corners); we only draw content.
                            wgpu::Color::TRANSPARENT
                        } else {
                            wgpu::Color { r: bg[0] as f64, g: bg[1] as f64, b: bg[2] as f64, a: 1.0 }
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_vertex_buffer(0, self.inst_buf.slice(..));
            pass.draw(0..4, 0..self.insts.len() as u32);
        }
        self.queue.submit([enc.finish()]);
        self.window.pre_present_notify();
        self.queue.present(frame);
    }
}
