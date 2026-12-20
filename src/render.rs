use std::sync::mpsc;

use anyhow::{Context, Result, bail, ensure};
use bytemuck::{Pod, Zeroable};
use wgpu as gpu;

use crate::{
    config::{Appearance, Theme},
    geometry::Shape,
};

const SHADER: &str = include_str!("glass.wgsl");
pub const OFFSCREEN_FORMAT: gpu::TextureFormat = gpu::TextureFormat::Rgba8Unorm;
const SCENE_FORMAT: gpu::TextureFormat = gpu::TextureFormat::Rgba8UnormSrgb;

#[repr(C, align(16))]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    extent: [f32; 4],
    body: [f32; 4],
    material: [f32; 4],
    pointer: [f32; 4],
    optics: [f32; 4],
    style: [f32; 4],
}

const _: () = assert!(size_of::<Uniforms>() == 96 && align_of::<Uniforms>() == 16);

#[derive(Clone)]
pub struct Gpu {
    pub adapter: gpu::Adapter,
    pub device: gpu::Device,
    pub queue: gpu::Queue,
}

impl Gpu {
    pub fn instance() -> gpu::Instance {
        gpu::Instance::new(gpu::InstanceDescriptor::new_without_display_handle_from_env())
    }

    pub fn new(instance: &gpu::Instance, surface: Option<&gpu::Surface<'_>>) -> Result<Self> {
        let adapter = pollster::block_on(instance.request_adapter(&gpu::RequestAdapterOptions {
            compatible_surface: surface,
            ..Default::default()
        }))
        .context("requesting a wgpu Vulkan/OpenGL adapter")?;
        let (device, queue) = pollster::block_on(adapter.request_device(&gpu::DeviceDescriptor {
            label: Some("island-shell"),
            required_features: if surface.is_none() {
                adapter.features() & gpu::Features::TIMESTAMP_QUERY
            } else {
                gpu::Features::empty()
            },
            required_limits: gpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }))
        .context("opening graphics device")?;
        Ok(Self {
            adapter,
            device,
            queue,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Backdrop {
    #[default]
    Transparent,
    Dark,
    Light,
}

pub struct Frame<'a> {
    pub logical: [f32; 2],
    pub shape: Shape,
    pub reveal: f32,
    pub appearance: &'a Appearance,
    pub unbacked_overview: bool,
    pub pointer: [f32; 4],
    pub displacement: f32,
    pub dispersion: f32,
    pub blur: f32,
}

pub struct Renderer {
    pub gpu: Gpu,
    size: [u32; 2],
    backdrop: Backdrop,
    pipeline: gpu::RenderPipeline,
    uniforms: gpu::Buffer,
    content: [gpu::Texture; 2],
    main: gpu::BindGroup,
    scene: Option<gpu::BindGroup>,
    timer: Option<PassTimer>,
}

struct PassTimer {
    timestamps: gpu::QuerySet,
    resolve: gpu::Buffer,
}

impl Renderer {
    pub fn new(
        gpu: Gpu,
        size: [u32; 2],
        format: gpu::TextureFormat,
        backdrop: Backdrop,
    ) -> Result<Self> {
        let device = &gpu.device;
        ensure!(
            size.into_iter()
                .all(|side| side > 0 && side <= device.limits().max_texture_dimension_2d),
            "buffer {size:?} exceeds graphics device limits"
        );
        let shader = device.create_shader_module(gpu::ShaderModuleDescriptor {
            label: Some("glass and backdrop mip shaders"),
            source: gpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let fragment = if backdrop == Backdrop::Transparent {
            "compositor"
        } else {
            "texture_scene"
        };
        let pipeline = pipeline(device, &shader, fragment, format);
        let uniforms = device.create_buffer(&gpu::BufferDescriptor {
            label: Some("glass parameters"),
            size: size_of::<Uniforms>() as u64,
            usage: gpu::BufferUsages::UNIFORM | gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&gpu::SamplerDescriptor {
            mag_filter: gpu::FilterMode::Linear,
            min_filter: gpu::FilterMode::Linear,
            mipmap_filter: gpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let content = ["compact content", "panel content"].map(|label| {
            texture(
                device,
                label,
                size,
                OFFSCREEN_FORMAT,
                1,
                gpu::TextureUsages::TEXTURE_BINDING | gpu::TextureUsages::COPY_DST,
            )
        });
        let content_views = content
            .each_ref()
            .map(|t| t.create_view(&Default::default()));
        let main = device.create_bind_group(&gpu::BindGroupDescriptor {
            label: Some("glass parameters and shaped text"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                gpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                gpu::BindGroupEntry {
                    binding: 1,
                    resource: gpu::BindingResource::Sampler(&sampler),
                },
                gpu::BindGroupEntry {
                    binding: 2,
                    resource: gpu::BindingResource::TextureView(&content_views[0]),
                },
                gpu::BindGroupEntry {
                    binding: 3,
                    resource: gpu::BindingResource::TextureView(&content_views[1]),
                },
            ],
        });
        let scene = (backdrop != Backdrop::Transparent).then(|| {
            let view = make_scene(&gpu, &shader, &sampler, size, backdrop);
            device.create_bind_group(&gpu::BindGroupDescriptor {
                label: Some("synthetic optical scene"),
                layout: &pipeline.get_bind_group_layout(1),
                entries: &[gpu::BindGroupEntry {
                    binding: 0,
                    resource: gpu::BindingResource::TextureView(&view),
                }],
            })
        });
        Ok(Self {
            gpu,
            size,
            backdrop,
            pipeline,
            uniforms,
            content,
            main,
            scene,
            timer: None,
        })
    }

    pub fn enable_timing(&mut self) -> bool {
        let device = &self.gpu.device;
        if !device.features().contains(gpu::Features::TIMESTAMP_QUERY) {
            return false;
        }
        self.timer = Some(PassTimer {
            timestamps: device.create_query_set(&gpu::QuerySetDescriptor {
                label: Some("glass pass timestamps"),
                ty: gpu::QueryType::Timestamp,
                count: 2,
            }),
            resolve: device.create_buffer(&gpu::BufferDescriptor {
                label: Some("resolved glass timestamps"),
                size: 16,
                usage: gpu::BufferUsages::QUERY_RESOLVE | gpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
        });
        true
    }

    pub fn set_content(&self, index: usize, bytes: &[u8]) {
        upload(&self.gpu.queue, &self.content[index], self.size, bytes);
    }

    pub fn draw(&self, view: &gpu::TextureView, frame: &Frame<'_>) {
        let Frame {
            logical: [width, height],
            shape,
            reveal,
            appearance,
            unbacked_overview,
            pointer,
            displacement,
            dispersion,
            blur,
        } = *frame;
        let r = shape.rect;
        let uniforms = Uniforms {
            extent: [width, height, shape.radius, reveal],
            body: [r.x, r.y, r.w, r.h],
            material: [
                appearance.tint_opacity(),
                appearance.bevel,
                appearance.rim,
                f32::from(appearance.high_contrast),
            ],
            pointer,
            optics: [
                displacement,
                dispersion,
                blur,
                f32::from(self.backdrop != Backdrop::Transparent),
            ],
            style: [
                f32::from(appearance.theme != Theme::Default),
                f32::from(shape.notch),
                f32::from(appearance.theme == Theme::Black),
                f32::from(unbacked_overview),
            ],
        };
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        self.gpu
            .queue
            .write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&uniforms));
        let timing = self
            .timer
            .as_ref()
            .map(|timer| gpu::RenderPassTimestampWrites {
                query_set: &timer.timestamps,
                beginning_of_pass_write_index: Some(0),
                end_of_pass_write_index: Some(1),
            });
        let mut pass = screen_pass(&mut encoder, view, "island", timing);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.main, &[]);
        if let Some(scene) = &self.scene {
            pass.set_bind_group(1, scene, &[]);
        } else {
            // The clear covers the full target. Only shade pixels within the body and shadow.
            let sx = self.size[0] as f32 / width;
            let sy = self.size[1] as f32 / height;
            let x = ((r.x - 12.0) * sx).floor().max(0.0) as u32;
            let y = ((r.y - 12.0) * sy).floor().max(0.0) as u32;
            let right = ((r.x + r.w + 12.0) * sx).ceil().min(self.size[0] as f32) as u32;
            let bottom = ((r.y + r.h + 12.0) * sy).ceil().min(self.size[1] as f32) as u32;
            pass.set_scissor_rect(x, y, right - x, bottom - y);
        }
        pass.draw(0..3, 0..1);
        drop(pass);
        if let Some(timer) = &self.timer {
            encoder.resolve_query_set(&timer.timestamps, 0..2, &timer.resolve, 0);
        }
        self.gpu.queue.submit([encoder.finish()]);
    }

    pub fn offscreen(&self) -> Offscreen {
        let output = texture(
            &self.gpu.device,
            "demo output",
            self.size,
            OFFSCREEN_FORMAT,
            1,
            gpu::TextureUsages::RENDER_ATTACHMENT | gpu::TextureUsages::COPY_SRC,
        );
        let pitch = (self.size[0] * 4).next_multiple_of(gpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = self.gpu.device.create_buffer(&gpu::BufferDescriptor {
            label: Some("demo readback"),
            size: u64::from(pitch) * u64::from(self.size[1]) + 16,
            usage: gpu::BufferUsages::COPY_DST | gpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Offscreen {
            view: output.create_view(&Default::default()),
            output,
            staging,
            pitch,
        }
    }
}

pub struct Offscreen {
    pub view: gpu::TextureView,
    output: gpu::Texture,
    staging: gpu::Buffer,
    pitch: u32,
}

impl Offscreen {
    pub fn read(&self, renderer: &Renderer) -> Result<Vec<u8>> {
        self.read_timed(renderer).map(|(bytes, _)| bytes)
    }

    pub fn read_timed(&self, renderer: &Renderer) -> Result<(Vec<u8>, Option<f64>)> {
        let [width, height] = renderer.size;
        let mut encoder = renderer
            .gpu
            .device
            .create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            self.output.as_image_copy(),
            gpu::TexelCopyBufferInfo {
                buffer: &self.staging,
                layout: gpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.pitch),
                    rows_per_image: Some(height),
                },
            },
            extent([width, height]),
        );
        let byte_count = self.pitch as usize * height as usize;
        if let Some(timer) = &renderer.timer {
            encoder.copy_buffer_to_buffer(
                &timer.resolve,
                0,
                &self.staging,
                byte_count as u64,
                Some(16),
            );
        }
        renderer.gpu.queue.submit([encoder.finish()]);
        let slice = self.staging.slice(..);
        let (send, receive) = mpsc::sync_channel(1);
        slice.map_async(gpu::MapMode::Read, move |result| {
            let _ = send.send(result);
        });
        renderer
            .gpu
            .device
            .poll(gpu::PollType::wait_indefinitely())
            .context("waiting for own rendered frame")?;
        receive.recv()??;
        let buffer = slice.get_mapped_range()?;
        let pixels = buffer[..byte_count]
            .chunks_exact(self.pitch as usize)
            .flat_map(|row| row[..width as usize * 4].iter().copied())
            .collect();
        let elapsed_ms = renderer.timer.as_ref().map(|_| {
            let start = u64::from_ne_bytes(buffer[byte_count..byte_count + 8].try_into().unwrap());
            let end =
                u64::from_ne_bytes(buffer[byte_count + 8..byte_count + 16].try_into().unwrap());
            end.saturating_sub(start) as f64 * f64::from(renderer.gpu.queue.get_timestamp_period())
                / 1e6
        });
        drop(buffer);
        self.staging.unmap();
        Ok((pixels, elapsed_ms))
    }
}

pub fn surface_format(caps: &gpu::SurfaceCapabilities) -> Result<gpu::TextureFormat> {
    if !caps
        .alpha_modes
        .contains(&gpu::CompositeAlphaMode::PreMultiplied)
    {
        bail!(
            "Wayland graphics backend does not advertise premultiplied surface alpha ({:?})",
            caps.alpha_modes
        );
    }
    caps.formats.iter().copied().find(|f| matches!(f, gpu::TextureFormat::Bgra8Unorm | gpu::TextureFormat::Rgba8Unorm))
        .context("Wayland surface does not offer an unorm RGBA/BGRA format for encoded premultiplied output")
}

fn pipeline(
    device: &gpu::Device,
    shader: &gpu::ShaderModule,
    fragment: &str,
    format: gpu::TextureFormat,
) -> gpu::RenderPipeline {
    device.create_render_pipeline(&gpu::RenderPipelineDescriptor {
        label: Some(fragment),
        layout: None,
        vertex: gpu::VertexState {
            module: shader,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(gpu::FragmentState {
            module: shader,
            entry_point: Some(fragment),
            compilation_options: Default::default(),
            targets: &[Some(gpu::ColorTargetState {
                format,
                blend: None,
                write_mask: gpu::ColorWrites::ALL,
            })],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn screen_pass<'a>(
    encoder: &'a mut gpu::CommandEncoder,
    view: &gpu::TextureView,
    label: &str,
    timestamp_writes: Option<gpu::RenderPassTimestampWrites<'_>>,
) -> gpu::RenderPass<'a> {
    encoder.begin_render_pass(&gpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(gpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: gpu::Operations {
                load: gpu::LoadOp::Clear(gpu::Color::TRANSPARENT),
                store: gpu::StoreOp::Store,
            },
        })],
        timestamp_writes,
        ..Default::default()
    })
}

fn extent([width, height]: [u32; 2]) -> gpu::Extent3d {
    gpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    }
}

fn texture(
    device: &gpu::Device,
    label: &str,
    size: [u32; 2],
    format: gpu::TextureFormat,
    mip_level_count: u32,
    usage: gpu::TextureUsages,
) -> gpu::Texture {
    device.create_texture(&gpu::TextureDescriptor {
        label: Some(label),
        size: extent(size),
        mip_level_count,
        sample_count: 1,
        dimension: gpu::TextureDimension::D2,
        texture_binding_view_dimension: None,
        format,
        usage,
        view_formats: &[],
    })
}

fn upload(queue: &gpu::Queue, texture: &gpu::Texture, size: [u32; 2], bytes: &[u8]) {
    queue.write_texture(
        texture.as_image_copy(),
        bytes,
        gpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size[0] * 4),
            rows_per_image: Some(size[1]),
        },
        extent(size),
    );
}

fn make_scene(
    gpu: &Gpu,
    shader: &gpu::ShaderModule,
    sampler: &gpu::Sampler,
    size: [u32; 2],
    variant: Backdrop,
) -> gpu::TextureView {
    let count = size[0].min(size[1]).ilog2().clamp(0, 5) + 1;
    let scene = texture(
        &gpu.device,
        "fixture and optical mip chain",
        size,
        SCENE_FORMAT,
        count,
        gpu::TextureUsages::TEXTURE_BINDING
            | gpu::TextureUsages::COPY_DST
            | gpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let [width, height] = size;
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    let steps = (width / 24).max(4);
    for y in 0..height {
        for x in 0..width {
            let u = x as f32 / width as f32;
            let v = y as f32 / height as f32;
            let wave = ((u * 5.2 + v * 3.8).sin() + 1.0) * 0.5;
            let plate = if (x / steps + y / steps).is_multiple_of(2) {
                0.08
            } else {
                0.0
            };
            let grid = if x % steps < (steps / 14).max(1) || y % steps < (steps / 14).max(1) {
                0.19
            } else {
                0.0
            };
            let rgb = match variant {
                Backdrop::Light => [0.71 + wave * 0.22, 0.73 + v * 0.16, 0.91 - u * 0.22],
                _ => [0.06 + v * 0.16, 0.14 + wave * 0.19, 0.19 + u * 0.26],
            };
            pixels.extend(rgb.map(|c| ((c + plate - grid).clamp(0.0, 1.0) * 255.0) as u8));
            pixels.push(255);
        }
    }
    upload(&gpu.queue, &scene, size, &pixels);
    let downsample = pipeline(&gpu.device, shader, "downsample", SCENE_FORMAT);
    let layout = downsample.get_bind_group_layout(0);
    let mip = |base_mip_level| {
        scene.create_view(&gpu::TextureViewDescriptor {
            base_mip_level,
            mip_level_count: Some(1),
            ..Default::default()
        })
    };
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    for level in 1..count {
        let previous = mip(level - 1);
        let next = mip(level);
        let group = gpu.device.create_bind_group(&gpu::BindGroupDescriptor {
            label: Some("mip source"),
            layout: &layout,
            entries: &[
                gpu::BindGroupEntry {
                    binding: 1,
                    resource: gpu::BindingResource::Sampler(sampler),
                },
                gpu::BindGroupEntry {
                    binding: 4,
                    resource: gpu::BindingResource::TextureView(&previous),
                },
            ],
        });
        let mut pass = screen_pass(&mut encoder, &next, "downsample fixture", None);
        pass.set_pipeline(&downsample);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }
    gpu.queue.submit([encoder.finish()]);
    scene.create_view(&Default::default())
}

pub fn straighten_png(bytes: &mut [u8]) {
    for p in bytes.as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        for c in &mut p[..3] {
            *c = (u32::from(*c) * 255 + a / 2)
                .checked_div(a)
                .unwrap_or(0)
                .min(255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Rect;

    #[test]
    fn wgsl_validation() {
        let module = naga::front::wgsl::parse_str(SHADER)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(SHADER)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap();
    }

    #[test]
    #[ignore = "requires a hardware or software graphics adapter; run scripts/validate"]
    fn a06_a07_gpu_alpha_and_optics() {
        let instance = Gpu::instance();
        let size = [144, 96];
        let appearance = Appearance::default();
        let mut frame = Frame {
            logical: [144.0, 96.0],
            shape: Shape {
                rect: Rect::new(12.0, 12.0, 120.0, 65.0),
                radius: 25.0,
                notch: false,
            },
            reveal: 0.0,
            appearance: &appearance,
            unbacked_overview: false,
            pointer: [0.0; 4],
            displacement: 0.0,
            dispersion: 0.0,
            blur: 0.0,
        };
        let renderer = Renderer::new(
            Gpu::new(&instance, None).unwrap(),
            size,
            OFFSCREEN_FORMAT,
            Backdrop::Transparent,
        )
        .unwrap();
        let output = renderer.offscreen();
        renderer.draw(&output.view, &frame);
        let rgba = output.read(&renderer).unwrap();
        assert_eq!(&rgba[0..4], &[0; 4]);
        let center = (42 * 144 + 72) * 4;
        assert!((70..100).contains(&rgba[center + 3]));
        assert!(
            rgba.as_chunks::<4>()
                .0
                .iter()
                .all(|p| p[0].max(p[1]).max(p[2]) <= p[3])
        );
        let dark = Appearance {
            theme: Theme::Dark,
            ..Appearance::default()
        };
        renderer.draw(
            &output.view,
            &Frame {
                appearance: &dark,
                ..frame
            },
        );
        let dark_rgba = output.read(&renderer).unwrap();
        assert_eq!(&dark_rgba[..4], &[0; 4]);
        assert!((190..230).contains(&dark_rgba[center + 3]));
        for channel in center..center + 3 {
            let over_white =
                |pixels: &[u8]| u16::from(pixels[channel]) + 255 - u16::from(pixels[center + 3]);
            assert!(over_white(&dark_rgba) < over_white(&rgba));
        }
        let mut overview = Frame {
            unbacked_overview: true,
            ..frame
        };
        renderer.draw(&output.view, &overview);
        assert_eq!(output.read(&renderer).unwrap(), rgba);
        overview.reveal = 1.0;
        renderer.draw(&output.view, &overview);
        assert!(
            output
                .read(&renderer)
                .unwrap()
                .iter()
                .all(|&value| value == 0)
        );
        drop((output, renderer));
        let renderer = Renderer::new(
            Gpu::new(&instance, None).unwrap(),
            size,
            OFFSCREEN_FORMAT,
            Backdrop::Light,
        )
        .unwrap();
        let output = renderer.offscreen();
        let capture = |frame: &Frame<'_>| {
            renderer.draw(&output.view, frame);
            output.read(&renderer).unwrap()
        };
        let baseline = capture(&frame);
        frame.dispersion = 1.25;
        assert_eq!(capture(&frame), baseline);
        frame.displacement = 1.0;
        let displaced = capture(&frame);
        assert!(
            baseline
                .iter()
                .zip(&displaced)
                .filter(|(a, b)| a.abs_diff(**b) > 8)
                .count()
                > 200
        );
        frame.dispersion = 0.0;
        let no_fringe = capture(&frame);
        assert_eq!(
            &displaced[center..center + 4],
            &no_fringe[center..center + 4]
        );
        assert_ne!(displaced, no_fringe);
        frame.blur = 2.0;
        let blurred = capture(&frame);
        assert_ne!(no_fringe, blurred);
        assert_eq!(&blurred[..4], &baseline[..4]);
        let unbacked = capture(&Frame {
            displacement: 0.0,
            blur: 0.0,
            ..overview
        });
        assert_eq!(
            unbacked,
            capture(&Frame {
                blur: 2.0,
                ..overview
            })
        );
    }
}
