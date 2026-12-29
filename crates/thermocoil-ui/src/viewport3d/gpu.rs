use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use eframe::{
    egui::{self, Rect},
    egui_wgpu::{self, CallbackResources, RenderState, ScreenDescriptor},
    wgpu::{self, util::DeviceExt},
};

use super::MAX_TUBES;
use thermocoil_ui::sweep::{MAX_PIECES, Piece};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Instance {
    pub center: [f32; 3],
    pub size: [f32; 3],
    pub color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct CameraUniform {
    pub view_projection: [[f32; 4]; 4],
    /// Axial section, light direction along z, number of path pieces and
    /// developed length that the unit tube mesh covers.
    pub settings: [f32; 4],
    pub path: [Piece; MAX_PIECES],
}

#[derive(Default)]
pub(super) struct Instances {
    pub tubes: Vec<Instance>,
    pub plates: Vec<Instance>,
    pub round: bool,
    pub translucent_tubes: bool,
    /// Cuts along the unit tube mesh, from -0.5 to 0.5.
    pub stations: Vec<f32>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    position: [f32; 3],
    normal: [f32; 3],
}

struct Mesh {
    buffer: wgpu::Buffer,
    vertices: u32,
}

impl Mesh {
    fn new(device: &wgpu::Device, vertices: &[Vertex]) -> Self {
        Self {
            buffer: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("coil primitive"),
                contents: bytemuck::cast_slice(vertices),
                usage: wgpu::BufferUsages::VERTEX,
            }),
            vertices: vertices.len() as u32,
        }
    }
}

struct Resources {
    opaque: wgpu::RenderPipeline,
    transparent: wgpu::RenderPipeline,
    tube: Mesh,
    plate: Mesh,
    camera: wgpu::Buffer,
    binding: wgpu::BindGroup,
    tubes: wgpu::Buffer,
    plates: wgpu::Buffer,
    instances: Arc<Instances>,
}

pub(super) fn install(state: &RenderState) {
    let device = &state.device;
    let shader = device.create_shader_module(wgpu::include_wgsl!("coil.wgsl"));
    let camera = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("coil camera"),
        size: std::mem::size_of::<CameraUniform>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("coil camera layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("coil camera binding"),
        layout: &layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: camera.as_entire_binding(),
        }],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("coil pipeline layout"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let pipeline = |depth_write| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("coil instance pipeline"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[
                wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
                },
                wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Instance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![2 => Float32x3, 3 => Float32x3, 4 => Float32x4],
                },
            ],
        },
        primitive: wgpu::PrimitiveState { cull_mode: Some(wgpu::Face::Back), ..Default::default() },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth24Plus,
            depth_write_enabled: Some(depth_write),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some(if state.target_format.is_srgb() { "fragment_linear" } else { "fragment_gamma" }),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: state.target_format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
    };
    let storage = |label, n| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: u64::from(n) * std::mem::size_of::<Instance>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    };
    state.renderer.write().callback_resources.insert(Resources {
        opaque: pipeline(true),
        transparent: pipeline(false),
        tube: Mesh::new(device, &tube(true, &ENDS)),
        plate: Mesh::new(device, &tube(false, &ENDS)),
        camera,
        binding,
        tubes: storage("coil tubes", MAX_TUBES),
        plates: storage("coil plates", super::MAX_PLATES),
        instances: Arc::default(),
    });
}

struct Draw {
    camera: CameraUniform,
    instances: Arc<Instances>,
}

pub(super) fn callback(
    rect: Rect,
    camera: CameraUniform,
    instances: Arc<Instances>,
) -> egui::PaintCallback {
    egui_wgpu::Callback::new_paint_callback(rect, Draw { camera, instances })
}

impl egui_wgpu::CallbackTrait for Draw {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _: &ScreenDescriptor,
        _: &mut wgpu::CommandEncoder,
        resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(gpu) = resources.get_mut::<Resources>() {
            queue.write_buffer(&gpu.camera, 0, bytemuck::bytes_of(&self.camera));
            if !Arc::ptr_eq(&gpu.instances, &self.instances) {
                if !self.instances.tubes.is_empty() {
                    queue.write_buffer(&gpu.tubes, 0, bytemuck::cast_slice(&self.instances.tubes));
                }
                if !self.instances.plates.is_empty() {
                    queue.write_buffer(
                        &gpu.plates,
                        0,
                        bytemuck::cast_slice(&self.instances.plates),
                    );
                }
                if gpu.instances.round != self.instances.round
                    || gpu.instances.stations != self.instances.stations
                {
                    let mesh = tube(self.instances.round, &self.instances.stations);
                    gpu.tube = Mesh::new(device, &mesh);
                }
                gpu.instances = Arc::clone(&self.instances);
            }
        }
        Vec::new()
    }

    fn paint(
        &self,
        _: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &CallbackResources,
    ) {
        let Some(gpu) = resources.get::<Resources>() else {
            return;
        };
        pass.set_pipeline(if gpu.instances.translucent_tubes {
            &gpu.transparent
        } else {
            &gpu.opaque
        });
        pass.set_bind_group(0, &gpu.binding, &[]);
        pass.set_vertex_buffer(0, gpu.tube.buffer.slice(..));
        pass.set_vertex_buffer(1, gpu.tubes.slice(..));
        pass.draw(0..gpu.tube.vertices, 0..gpu.instances.tubes.len() as u32);
        if !gpu.instances.plates.is_empty() {
            pass.set_pipeline(&gpu.transparent);
            pass.set_vertex_buffer(0, gpu.plate.buffer.slice(..));
            pass.set_vertex_buffer(1, gpu.plates.slice(..));
            pass.draw(0..gpu.plate.vertices, 0..gpu.instances.plates.len() as u32);
        }
    }
}

const ENDS: [f32; 2] = [-0.5, 0.5];

/// A unit cylinder or block along x, cut at `stations`, with closed ends.
fn tube(round: bool, stations: &[f32]) -> Vec<Vertex> {
    let sides = if round { 20 } else { 4 };
    let turn = |sides_turned: f32| {
        let angle = sides_turned * std::f32::consts::TAU / sides as f32;
        [angle.cos(), angle.sin()]
    };
    let corner = |side: usize| {
        if round {
            turn((side % sides) as f32).map(|n| 0.5 * n)
        } else {
            turn((side % sides) as f32 - 0.5).map(|n| 0.5 * n.signum())
        }
    };
    let mut mesh = Vec::with_capacity(sides * 6 * stations.len());
    let mut push = |x: f32, [y, z]: [f32; 2], normal: [f32; 3]| {
        mesh.push(Vertex {
            position: [x, y, z],
            normal,
        });
    };
    let (first, last) = (stations[0], stations[stations.len() - 1]);
    for side in 0..sides {
        let (a, b) = (corner(side), corner(side + 1));
        let normal = |corner: usize| {
            let [y, z] = turn((if round { corner } else { side }) as f32);
            [0.0, y, z]
        };
        let (na, nb) = (normal(side), normal(side + 1));
        for ends in stations.windows(2) {
            let (from, to) = (ends[0], ends[1]);
            push(from, a, na);
            push(from, b, nb);
            push(to, b, nb);
            push(from, a, na);
            push(to, b, nb);
            push(to, a, na);
        }
        for (x, corners, normal) in [
            (first, [b, a], [-1.0, 0.0, 0.0]),
            (last, [a, b], [1.0, 0.0, 0.0]),
        ] {
            push(x, [0.0, 0.0], normal);
            push(x, corners[0], normal);
            push(x, corners[1], normal);
        }
    }
    mesh
}
