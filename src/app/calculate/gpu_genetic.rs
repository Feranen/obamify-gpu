use std::sync::atomic::{AtomicBool, Ordering};
use wgpu::util::DeviceExt;

use super::util::{GenerationSettings, ProgressSink};
use super::{ProgressMsg, make_new_img};

const PASSES_PER_GENERATION: usize = 256; // more = better quality, slower
const DECAY: f32 = 0.98;
const STRIDE: usize = 256; // dynamic uniform offset alignment
const MAX_GENERATIONS: usize = 2000;

pub enum GpuResult {
    Done(Vec<usize>),
    Cancelled,
}

const SHADER: &str = r#"
struct Params { dx: i32, dy: i32, ox: i32, oy: i32, w: i32, prox: f32, h: i32, p0: u32 }
@group(0) @binding(0) var<uniform> P: Params;
@group(0) @binding(1) var<storage, read_write> asg: array<u32>;
@group(0) @binding(2) var<storage, read> target_px: array<u32>;
@group(0) @binding(3) var<storage, read> source_px: array<u32>;
@group(0) @binding(4) var<storage, read> wt: array<f32>;
@group(0) @binding(5) var<storage, read_write> swap_count: atomic<u32>;

fn unpack(c: u32) -> vec3<f32> {
    return vec3<f32>(f32(c & 255u), f32((c >> 8u) & 255u), f32((c >> 16u) & 255u));
}

// cost of putting source pixel s at target position t
fn cost(s: u32, t: u32) -> f32 {
    let w = u32(P.w);
    let sx = f32(s % w); let sy = f32(s / w);
    let tx = f32(t % w); let ty = f32(t / w);
    let d = unpack(source_px[s]) - unpack(target_px[t]);
    let color = dot(d, d);
    let sp = ((sx - tx) * (sx - tx) + (sy - ty) * (sy - ty)) * P.prox;
    return color * wt[t] + sp * sp;
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let n = u32(P.w * P.h);
    let a = gid.x;
    if (a >= n) { return; }
    let x = i32(a) % P.w;
    let y = i32(a) / P.w;
    if (P.dx != 0) {
        let m = abs(P.dx);
        if ((((x + P.ox) / m) & 1) != 0) { return; }
    }
    if (P.dy != 0) {
        let m = abs(P.dy);
        if ((((y + P.oy) / m) & 1) != 0) { return; }
    }
    let bx = x + P.dx;
    let by = y + P.dy;
    if (bx < 0 || by < 0 || bx >= P.w || by >= P.h) { return; }
    let b = u32(by * P.w + bx);
    let sa = asg[a];
    let sb = asg[b];
    let cur = cost(sa, a) + cost(sb, b);
    let swp = cost(sa, b) + cost(sb, a);
    if (swp < cur) {
        asg[a] = sb;
        asg[b] = sa;
        atomicAdd(&swap_count, 1u);
    }
}
"#;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }
    fn range(&mut self, lo: i32, hi: i32) -> i32 {
        lo + (self.next() % ((hi - lo + 1) as u64)) as i32
    }
}

pub fn run<S: ProgressSink>(
    source: &[(u8, u8, u8)],
    target: &[(u8, u8, u8)],
    weights: &[i64],
    (width, height): (u32, u32),
    settings: &GenerationSettings,
    tx: &mut S,
    cancel: &AtomicBool,
) -> Result<GpuResult, Box<dyn std::error::Error>> {
    // `source` / `target` / `weights` are row-major, `width` x `height` pixels
    let (width, height) = (width as i32, height as i32);
    let n = (width * height) as usize;
    let max_side = width.max(height);

    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))?;
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?;
    let info = adapter.get_info();
    let kind = if info.device_type == wgpu::DeviceType::Cpu {
        " (software renderer, will be slow!)"
    } else {
        ""
    };
    super::set_mode(format!(
        "GPU: {} ({:?}){} · genetic",
        info.name, info.backend, kind
    ));

    let pack = |c: &(u8, u8, u8)| c.0 as u32 | (c.1 as u32) << 8 | (c.2 as u32) << 16;
    let src_p: Vec<u32> = source.iter().map(pack).collect();
    let tgt_p: Vec<u32> = target.iter().map(pack).collect();
    let wts: Vec<f32> = weights.iter().map(|&w| w as f32).collect();
    let asg0: Vec<u32> = (0..n as u32).collect();

    let storage = |label, data: &[u8], extra: wgpu::BufferUsages| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: data,
            usage: wgpu::BufferUsages::STORAGE | extra,
        })
    };
    let asg_buf = storage(
        "asg",
        bytemuck::cast_slice(&asg0),
        wgpu::BufferUsages::COPY_SRC,
    );
    let tgt_buf = storage(
        "tgt",
        bytemuck::cast_slice(&tgt_p),
        wgpu::BufferUsages::empty(),
    );
    let src_buf = storage(
        "src",
        bytemuck::cast_slice(&src_p),
        wgpu::BufferUsages::empty(),
    );
    let wts_buf = storage(
        "wts",
        bytemuck::cast_slice(&wts),
        wgpu::BufferUsages::empty(),
    );
    let cnt_buf = storage(
        "cnt",
        &[0u8; 4],
        wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
    );
    let params_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("params"),
        size: (STRIDE * PASSES_PER_GENERATION) as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let read_asg = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("read_asg"),
        size: (n * 4) as u64,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let read_cnt = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("read_cnt"),
        size: 4,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    let entry =
        |binding: u32, ty: wgpu::BufferBindingType, dynamic: bool| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: dynamic,
                min_binding_size: None,
            },
            count: None,
        };
    let ro = wgpu::BufferBindingType::Storage { read_only: true };
    let rw = wgpu::BufferBindingType::Storage { read_only: false };
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[
            entry(0, wgpu::BufferBindingType::Uniform, true),
            entry(1, rw, false),
            entry(2, ro, false),
            entry(3, ro, false),
            entry(4, ro, false),
            entry(5, rw, false),
        ],
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &params_buf,
                    offset: 0,
                    size: wgpu::BufferSize::new(32),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: asg_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: tgt_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: src_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wts_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: cnt_buf.as_entire_binding(),
            },
        ],
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[&bgl],
        push_constant_ranges: &[],
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: Some(&layout),
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });

    let prox_bits = (settings.proximity_importance as f32).to_bits() as i32;
    let mut rng = Rng(12345);
    let mut max_dist = max_side;

    for _gen in 0..MAX_GENERATIONS {
        if cancel.load(Ordering::Relaxed) {
            return Ok(GpuResult::Cancelled);
        }

        let mut bytes = vec![0u8; STRIDE * PASSES_PER_GENERATION];
        for p in 0..PASSES_PER_GENERATION {
            let (mut dx, mut dy);
            loop {
                dx = rng.range(-max_dist, max_dist);
                dy = rng.range(-max_dist, max_dist);
                if dx != 0 || dy != 0 {
                    break;
                }
            }
            let ox = if dx != 0 {
                rng.range(0, 2 * dx.abs() - 1)
            } else {
                0
            };
            let oy = if dy != 0 {
                rng.range(0, 2 * dy.abs() - 1)
            } else {
                0
            };
            let words: [i32; 8] = [dx, dy, ox, oy, width, prox_bits, height, 0];
            bytes[p * STRIDE..p * STRIDE + 32].copy_from_slice(bytemuck::cast_slice(&words));
        }
        queue.write_buffer(&params_buf, 0, &bytes);
        queue.write_buffer(&cnt_buf, 0, &[0u8; 4]);

        let mut enc = device.create_command_encoder(&Default::default());
        for p in 0..PASSES_PER_GENERATION {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[(p * STRIDE) as u32]);
            pass.dispatch_workgroups((n as u32 + 63) / 64, 1, 1);
        }
        enc.copy_buffer_to_buffer(&asg_buf, 0, &read_asg, 0, (n * 4) as u64);
        enc.copy_buffer_to_buffer(&cnt_buf, 0, &read_cnt, 0, 4);
        queue.submit(Some(enc.finish()));

        read_asg.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        read_cnt.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::PollType::Wait)?;

        let assignments: Vec<usize> = {
            let view = read_asg.slice(..).get_mapped_range();
            bytemuck::cast_slice::<u8, u32>(&view)
                .iter()
                .map(|&v| v as usize)
                .collect()
        };
        let swaps_made = {
            let view = read_cnt.slice(..).get_mapped_range();
            u32::from_le_bytes(view[..4].try_into().unwrap())
        };
        read_asg.unmap();
        read_cnt.unmap();

        if max_dist < 4 && swaps_made < 10 {
            return Ok(GpuResult::Done(assignments));
        }

        tx.send(ProgressMsg::UpdatePreview {
            width: width as u32,
            height: height as u32,
            data: make_new_img(source, &assignments),
        });
        tx.send(ProgressMsg::Progress(
            1.0 - max_dist as f32 / max_side as f32,
        ));

        max_dist = ((max_dist as f32 * DECAY).max(2.0)) as i32;
    }

    // hit the generation cap: return what we have
    let view = read_asg.slice(..);
    let _ = view;
    Err("GPU run hit generation cap".into())
}
