use std::sync::atomic::{AtomicBool, Ordering};

use super::util::{GenerationSettings, ProgressSink};
use super::{ProgressMsg, make_new_img};

const ROUNDS_PER_BATCH: usize = 24;
const START_EPS: f32 = 1.0;
const EPS_DIV: f32 = 5.0;
const FINAL_EPS: f32 = 2e-4; // smaller = closer to optimal, slower
const MAX_BATCHES_PER_PHASE: usize = 20000;

pub enum GpuResult {
    Done(Vec<usize>),
    Cancelled,
}

const SHADER: &str = r#"
struct Params { n: u32, w: u32, eps: f32, scale: f32, prox: f32, p0: u32, p1: u32, p2: u32 }
@group(0) @binding(0) var<uniform> P: Params;
@group(0) @binding(1) var<storage, read_write> price: array<f32>;
@group(0) @binding(2) var<storage, read_write> owner: array<u32>;
@group(0) @binding(3) var<storage, read_write> assigned: array<u32>;
@group(0) @binding(4) var<storage, read_write> obj_max: array<atomic<u32>>;
@group(0) @binding(5) var<storage, read_write> obj_win: array<atomic<u32>>;
@group(0) @binding(6) var<storage, read_write> bid_obj: array<u32>;
@group(0) @binding(7) var<storage, read_write> bid_val: array<f32>;
@group(0) @binding(8) var<storage, read> target_px: array<u32>;
@group(0) @binding(9) var<storage, read> source_px: array<u32>;
@group(0) @binding(10) var<storage, read> wt: array<f32>;
@group(0) @binding(11) var<storage, read_write> counter: atomic<u32>;

fn unpack(c: u32) -> vec3<f32> {
    return vec3<f32>(f32(c & 255u), f32((c >> 8u) & 255u), f32((c >> 16u) & 255u));
}

// normalized cost of putting source pixel j at target position p
fn cost(j: u32, tc: vec3<f32>, tx: f32, ty: f32, w: f32) -> f32 {
    let sx = f32(j % P.w);
    let sy = f32(j / P.w);
    let d = unpack(source_px[j]) - tc;
    let color = dot(d, d);
    let dxy = (sx - tx) * (sx - tx) + (sy - ty) * (sy - ty);
    let sp = dxy * P.prox;
    return (color * w + sp * sp) * P.scale;
}

var<workgroup> s_b1: array<f32, 256>;
var<workgroup> s_b2: array<f32, 256>;
var<workgroup> s_idx: array<u32, 256>;

// one workgroup per person (target pixel); finds best + second best object
@compute @workgroup_size(256)
fn bid(@builtin(workgroup_id) wid: vec3<u32>,
       @builtin(local_invocation_index) li: u32) {
    let p = wid.y * 256u + wid.x;
    let is_live = p < P.n && assigned[p] == 0u;
    var b1 = -1e30;
    var b2 = -1e30;
    var bi = 0u;
    if (is_live) {
        let tc = unpack(target_px[p]);
        let tx = f32(p % P.w);
        let ty = f32(p / P.w);
        let w = wt[p];
        var j = li;
        loop {
            if (j >= P.n) { break; }
            let v = -cost(j, tc, tx, ty, w) - price[j];
            if (v > b1) { b2 = b1; b1 = v; bi = j; }
            else if (v > b2) { b2 = v; }
            j += 256u;
        }
    }
    s_b1[li] = b1;
    s_b2[li] = b2;
    s_idx[li] = bi;
    workgroupBarrier();
    var stride = 128u;
    loop {
        if (stride == 0u) { break; }
        if (li < stride) {
            let a1 = s_b1[li];
            let a2 = s_b2[li];
            let o1 = s_b1[li + stride];
            let o2 = s_b2[li + stride];
            if (a1 >= o1) {
                s_b2[li] = max(a2, o1);
            } else {
                s_b1[li] = o1;
                s_idx[li] = s_idx[li + stride];
                s_b2[li] = max(a1, o2);
            }
        }
        workgroupBarrier();
        stride = stride >> 1u;
    }
    if (li == 0u && p < P.n) {
        if (is_live) {
            let j = s_idx[0];
            // raise by at least a few ulps of the price so f32 rounding can never stall the auction
            let inc = max(s_b1[0] - s_b2[0] + P.eps, price[j] * 5e-7);
            let np = price[j] + inc;
            bid_obj[p] = j + 1u;
            bid_val[p] = np;
            atomicMax(&obj_max[j], bitcast<u32>(np));
        } else {
            bid_obj[p] = 0u;
        }
    }
}

// highest bidder per object wins (ties: highest person id)
@compute @workgroup_size(64)
fn winner(@builtin(global_invocation_id) g: vec3<u32>) {
    let p = g.x;
    if (p >= P.n) { return; }
    let jo = bid_obj[p];
    if (jo == 0u) { return; }
    let j = jo - 1u;
    if (bitcast<u32>(bid_val[p]) == atomicLoad(&obj_max[j])) {
        atomicMax(&obj_win[j], p + 1u);
    }
}

// apply the winning bid: reassign object, evict previous owner, raise price
@compute @workgroup_size(64)
fn apply_bids(@builtin(global_invocation_id) g: vec3<u32>) {
    let j = g.x;
    if (j >= P.n) { return; }
    let w = atomicLoad(&obj_win[j]);
    if (w == 0u) { return; }
    let old = owner[j];
    if (old != 0u) { assigned[old - 1u] = 0u; }
    owner[j] = w;
    assigned[w - 1u] = j + 1u;
    price[j] = bitcast<f32>(atomicLoad(&obj_max[j]));
    atomicStore(&obj_win[j], 0u);
    atomicStore(&obj_max[j], 0u);
}

@compute @workgroup_size(64)
fn count_unassigned(@builtin(global_invocation_id) g: vec3<u32>) {
    let p = g.x;
    if (p >= P.n) { return; }
    if (assigned[p] == 0u) { atomicAdd(&counter, 1u); }
}
"#;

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
    let n = (width * height) as usize;
    let prox = settings.proximity_importance as f64;

    // normalization: scale so the mean cost of a random pairing is ~1
    let scale = {
        let mut s: u64 = 88172645463325252;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        let samples = 8192;
        let mut sum = 0.0f64;
        for _ in 0..samples {
            let p = (next() % n as u64) as usize;
            let j = (next() % n as u64) as usize;
            let (px, py) = ((p % width as usize) as f64, (p / width as usize) as f64);
            let (jx, jy) = ((j % width as usize) as f64, (j / width as usize) as f64);
            let (a, b) = (source[j], target[p]);
            let color = (a.0 as f64 - b.0 as f64).powi(2)
                + (a.1 as f64 - b.1 as f64).powi(2)
                + (a.2 as f64 - b.2 as f64).powi(2);
            let sp = ((px - jx).powi(2) + (py - jy).powi(2)) * prox;
            sum += color * weights[p] as f64 + sp * sp;
        }
        (1.0 / (sum / samples as f64).max(1.0)) as f32
    };

    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(), // we use >8 storage buffers
        ..Default::default()
    }))?;
    let info = adapter.get_info();
    let kind = if info.device_type == wgpu::DeviceType::Cpu {
        " (software renderer, will be slow!)"
    } else {
        ""
    };
    super::set_mode(format!(
        "GPU: {} ({:?}){} · optimal",
        info.name, info.backend, kind
    ));

    let pack = |c: &(u8, u8, u8)| c.0 as u32 | (c.1 as u32) << 8 | (c.2 as u32) << 16;
    let src_p: Vec<u32> = source.iter().map(pack).collect();
    let tgt_p: Vec<u32> = target.iter().map(pack).collect();
    let wts: Vec<f32> = weights.iter().map(|&w| w as f32).collect();

    use wgpu::BufferUsages as U;
    let sto = U::STORAGE | U::COPY_DST | U::COPY_SRC;
    let mk = |label: &str, size: u64, usage: U| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage,
            mapped_at_creation: false,
        })
    };
    let nb = (n * 4) as u64;
    let params = mk("params", 32, U::UNIFORM | U::COPY_DST);
    let price = mk("price", nb, sto);
    let owner = mk("owner", nb, sto);
    let assigned = mk("assigned", nb, sto);
    let obj_max = mk("obj_max", nb, sto);
    let obj_win = mk("obj_win", nb, sto);
    let bid_obj = mk("bid_obj", nb, sto);
    let bid_val = mk("bid_val", nb, sto);
    let tgt = mk("tgt", nb, sto);
    let src = mk("src", nb, sto);
    let wt = mk("wt", nb, sto);
    let counter = mk("counter", 4, sto);
    let read_asg = mk("read_asg", nb, U::MAP_READ | U::COPY_DST);
    let read_cnt = mk("read_cnt", 4, U::MAP_READ | U::COPY_DST);

    queue.write_buffer(&tgt, 0, bytemuck::cast_slice(&tgt_p));
    queue.write_buffer(&src, 0, bytemuck::cast_slice(&src_p));
    queue.write_buffer(&wt, 0, bytemuck::cast_slice(&wts));

    let bufs: [&wgpu::Buffer; 11] = [
        &price, &owner, &assigned, &obj_max, &obj_win, &bid_obj, &bid_val, &tgt, &src, &wt,
        &counter,
    ];
    let mut layout_entries = vec![wgpu::BindGroupLayoutEntry {
        binding: 0,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }];
    for i in 0..11u32 {
        let read_only = (7..=9).contains(&i); // tgt, src, wt
        layout_entries.push(wgpu::BindGroupLayoutEntry {
            binding: i + 1,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        });
    }
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &layout_entries,
    });
    let mut bg_entries = vec![wgpu::BindGroupEntry {
        binding: 0,
        resource: params.as_entire_binding(),
    }];
    for (i, b) in bufs.iter().enumerate() {
        bg_entries.push(wgpu::BindGroupEntry {
            binding: i as u32 + 1,
            resource: b.as_entire_binding(),
        });
    }
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &bgl,
        entries: &bg_entries,
    });

    device.push_error_scope(wgpu::ErrorFilter::Validation);
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[&bgl],
        push_constant_ranges: &[],
    });
    let mkp = |entry: &str| {
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(entry),
            layout: Some(&pl),
            module: &shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache: None,
        })
    };
    let p_bid = mkp("bid");
    let p_win = mkp("winner");
    let p_apply = mkp("apply_bids");
    let p_count = mkp("count_unassigned");
    if let Some(e) = pollster::block_on(device.pop_error_scope()) {
        return Err(format!("shader/pipeline error: {e}").into()); // -> CPU fallback
    }

    let groups64 = (n as u32 + 63) / 64;
    let bid_y = (n as u32 + 255) / 256;

    // number of eps phases, for the progress bar
    let total_phases = {
        let (mut t, mut e) = (1, START_EPS);
        while e > FINAL_EPS {
            e /= EPS_DIV;
            t += 1;
        }
        t as f32
    };

    let mut eps = START_EPS;
    let mut phase = 0.0f32;
    loop {
        let last = eps <= FINAL_EPS;
        let eps_now = eps.max(FINAL_EPS);

        let words: [u32; 8] = [
            n as u32,
            width,
            eps_now.to_bits(),
            scale.to_bits(),
            (settings.proximity_importance as f32).to_bits(),
            0,
            0,
            0,
        ];
        queue.write_buffer(&params, 0, bytemuck::cast_slice(&words));

        // new phase: keep prices, reset the assignment
        let mut enc = device.create_command_encoder(&Default::default());
        for b in [&owner, &assigned, &obj_max, &obj_win, &bid_obj] {
            enc.clear_buffer(b, 0, None);
        }
        queue.submit(Some(enc.finish()));

        let mut batches = 0usize;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Ok(GpuResult::Cancelled);
            }
            let mut enc = device.create_command_encoder(&Default::default());
            for _ in 0..ROUNDS_PER_BATCH {
                {
                    let mut pass = enc.begin_compute_pass(&Default::default());
                    pass.set_pipeline(&p_bid);
                    pass.set_bind_group(0, &bind_group, &[]);
                    pass.dispatch_workgroups(256, bid_y, 1);
                }
                {
                    let mut pass = enc.begin_compute_pass(&Default::default());
                    pass.set_pipeline(&p_win);
                    pass.set_bind_group(0, &bind_group, &[]);
                    pass.dispatch_workgroups(groups64, 1, 1);
                }
                {
                    let mut pass = enc.begin_compute_pass(&Default::default());
                    pass.set_pipeline(&p_apply);
                    pass.set_bind_group(0, &bind_group, &[]);
                    pass.dispatch_workgroups(groups64, 1, 1);
                }
            }
            enc.clear_buffer(&counter, 0, None);
            {
                let mut pass = enc.begin_compute_pass(&Default::default());
                pass.set_pipeline(&p_count);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.dispatch_workgroups(groups64, 1, 1);
            }
            enc.copy_buffer_to_buffer(&counter, 0, &read_cnt, 0, 4);
            enc.copy_buffer_to_buffer(&assigned, 0, &read_asg, 0, nb);
            queue.submit(Some(enc.finish()));

            read_cnt.slice(..).map_async(wgpu::MapMode::Read, |_| {});
            read_asg.slice(..).map_async(wgpu::MapMode::Read, |_| {});
            device.poll(wgpu::PollType::Wait)?;

            let unassigned = {
                let v = read_cnt.slice(..).get_mapped_range();
                u32::from_le_bytes(v[..4].try_into().unwrap()) as usize
            };
            let assignments: Vec<usize> = {
                let v = read_asg.slice(..).get_mapped_range();
                bytemuck::cast_slice::<u8, u32>(&v)
                    .iter()
                    .map(|&a| (a as usize).saturating_sub(1))
                    .collect()
            };
            read_cnt.unmap();
            read_asg.unmap();

            if unassigned == 0 {
                if last {
                    return Ok(GpuResult::Done(assignments));
                }
                break;
            }

            tx.send(ProgressMsg::UpdatePreview {
                width,
                height,
                data: make_new_img(source, &assignments),
            });
            let frac = 1.0 - unassigned as f32 / n as f32;
            tx.send(ProgressMsg::Progress((phase + frac) / total_phases));

            batches += 1;
            if batches > MAX_BATCHES_PER_PHASE {
                return Err("auction did not converge".into());
            }
        }

        phase += 1.0;
        eps /= EPS_DIV;
    }
}