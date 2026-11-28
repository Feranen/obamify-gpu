use std::mem;

use image::ImageBuffer;

use crate::ObamifyApp;
use crate::app::{SeedColor, SeedPos, preset::Preset};

#[cfg(not(target_arch = "wasm32"))]
use crate::app::preset::UnprocessedPreset;

// const DST_FORCE: f32 = 0.2;
pub fn init_image(sidelen: u32, source: Preset) -> (u32, Vec<SeedPos>, Vec<SeedColor>, Sim) {
    let imgpath = image::ImageBuffer::from_vec(
        source.inner.width,
        source.inner.height,
        source.inner.source_img,
    )
    .unwrap();
    let assignments = source.assignments;

    let (seeds, colors, seeds_n) = init_colors(sidelen, imgpath);
    let mut sim = Sim::new(source.inner.name);
    sim.cells = vec![CellBody::new(0.0, 0.0, 0.0, 0.0, 0.0); seeds_n];

    sim.set_assignments(assignments, sidelen);
    for cell in &mut sim.cells {
        cell.dst_force = 0.13;
    }
    (seeds_n as u32, seeds, colors, sim)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn init_canvas(
    sidelen: u32,
    source: UnprocessedPreset,
) -> (u32, Vec<SeedPos>, Vec<SeedColor>, Sim) {
    use crate::app::calculate::drawing_process::DRAWING_CANVAS_SIZE;
    let imgpath =
        image::ImageBuffer::from_vec(source.width, source.height, source.source_img).unwrap();
    let assignments = (0..(DRAWING_CANVAS_SIZE * DRAWING_CANVAS_SIZE)).collect::<Vec<usize>>();

    let (seeds, colors, seeds_n) = init_colors(sidelen, imgpath);
    let mut sim = Sim::new(source.name);
    sim.cells = vec![CellBody::new(0.0, 0.0, 0.0, 0.0, 0.0); seeds_n];

    sim.set_assignments(assignments, sidelen);
    (seeds_n as u32, seeds, colors, sim)
}

fn init_colors(
    sidelen: u32,
    source: ImageBuffer<image::Rgb<u8>, Vec<u8>>,
) -> (Vec<SeedPos>, Vec<SeedColor>, usize) {
    let mut seeds = Vec::new();
    let mut colors = Vec::new();

    let width = source.width() as usize;
    let height = source.height() as usize;

    assert_eq!(width, height);

    let seeds_n = width * height;
    let pixelsize = sidelen as f32 / width as f32;

    for y in 0..width {
        for x in 0..width {
            let p = source.get_pixel(x as u32, y as u32);
            seeds.push(SeedPos {
                xy: [(x as f32 + 0.5) * pixelsize, (y as f32 + 0.5) * pixelsize],
            });
            colors.push(SeedColor {
                rgba: [
                    p[0] as f32 / 255.0,
                    p[1] as f32 / 255.0,
                    p[2] as f32 / 255.0,
                    1.0,
                ],
            });
        }
    }
    (seeds, colors, seeds_n)
}

#[derive(Clone, Copy)]
pub struct CellBody {
    srcx: f32,
    srcy: f32,
    dstx: f32,
    dsty: f32,

    velx: f32,
    vely: f32,

    accx: f32,
    accy: f32,

    dst_force: f32,
    age: u32,
    stroke_id: u32,
}

const PERSONAL_SPACE: f32 = 0.95;
const MAX_VELOCITY: f32 = 6.0;
const ALIGNMENT_FACTOR: f32 = 0.8;

/// Physics steps in one complete morph. The "morph length" slider decides over how many
/// real seconds (or gif frames) these steps are spread, so it directly sets the morph speed.
pub const MORPH_STEPS: u32 = 960;
/// A few extra steps after `MORPH_STEPS` so stragglers can settle; then the live preview
/// stops simulating (no CPU use once the morph is done).
pub const MORPH_SETTLE_STEPS: u32 = 240;

/// Below this many cells, spawning threads costs more than it saves.
const PARALLEL_MIN_CELLS: usize = 50_000;

/// Live preview: the most physics steps we run in one UI frame...
#[cfg(not(target_arch = "wasm32"))]
const MAX_STEPS_PER_FRAME: u32 = 64;
#[cfg(target_arch = "wasm32")]
const MAX_STEPS_PER_FRAME: u32 = 6;
/// ...and (native only) the most time we spend on them. If the machine can't keep up the
/// morph slows down a little instead of freezing the UI.
#[cfg(not(target_arch = "wasm32"))]
const STEP_TIME_BUDGET: std::time::Duration = std::time::Duration::from_millis(10);

fn factor_curve(x: f32) -> f32 {
    (x * x * x).min(1000.0)
}

impl CellBody {
    fn new(srcx: f32, srcy: f32, dstx: f32, dsty: f32, dst_force: f32) -> Self {
        Self {
            srcx,
            srcy,
            dstx,
            dsty,
            dst_force,
            velx: 0.0,
            vely: 0.0,
            accx: 0.0,
            accy: 0.0,
            age: 0,
            stroke_id: 0,
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn set_age(&mut self, age: u32) {
        self.age = age;
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn set_dst_force(&mut self, force: f32) {
        self.dst_force = force;
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn set_stroke_id(&mut self, stroke_id: u32) {
        self.stroke_id = stroke_id;
    }

    fn update(&mut self, pos: &mut SeedPos) {
        self.velx += self.accx;
        self.vely += self.accy;

        self.accx = 0.0;
        self.accy = 0.0;

        self.velx *= 0.97;
        self.vely *= 0.97;

        // self.velx = self.velx.clamp(-MAX_VELOCITY, MAX_VELOCITY);
        // self.vely = self.vely.clamp(-MAX_VELOCITY, MAX_VELOCITY);

        // pos.xy[0] += self.velx;
        // pos.xy[1] += self.vely;

        pos.xy[0] += self.velx.clamp(-MAX_VELOCITY, MAX_VELOCITY);
        pos.xy[1] += self.vely.clamp(-MAX_VELOCITY, MAX_VELOCITY);

        self.age += 1;
    }

    fn apply_dst_force(&mut self, pos: &SeedPos, sidelen: f32) {
        let elapsed = self.age as f32 / 60.0;
        let factor = if self.dst_force == 0.0 {
            0.1
        } else {
            factor_curve(elapsed * self.dst_force)
        };

        let dx = self.dstx - pos.xy[0];
        let dy = self.dsty - pos.xy[1];
        let dist = (dx * dx + dy * dy).sqrt();

        self.accx += (dx * dist * factor) / sidelen;
        self.accy += (dy * dist * factor) / sidelen;
    }

    fn apply_neighbour_force(&mut self, pos: &SeedPos, other: &SeedPos, pixel_size: f32) -> f32 {
        let dx = other.xy[0] - pos.xy[0];
        let dy = other.xy[1] - pos.xy[1];
        let dist = (dx * dx + dy * dy).sqrt();
        let personal_space = pixel_size * PERSONAL_SPACE;

        let weight = (1.0 / dist) * (personal_space - dist) / personal_space;

        if dist > 0.0 && dist < personal_space {
            self.accx -= dx * weight;
            self.accy -= dy * weight;
        } else if dist.abs() < f32::EPSILON {
            // if they are exactly on top of each other, push in a random direction
            let seed = (pos.xy[0].to_bits() as u64) ^ ((pos.xy[1].to_bits() as u64) << 32);
            let mut rng = frand::Rand::with_seed(seed);

            let r1 = rng.gen_range(0.0..1.0);
            let r2 = rng.gen_range(0.0..1.0);

            self.accx += (r1 - 0.5) * 0.1;
            self.accy += (r2 - 0.5) * 0.1;
        }

        weight.max(0.0)
    }

    fn apply_wall_force(&mut self, pos: &SeedPos, sidelen: f32, pixel_size: f32) {
        let personal_space = pixel_size * PERSONAL_SPACE * 0.5;

        if pos.xy[0] < personal_space {
            self.accx += (personal_space - pos.xy[0]) / personal_space;
        } else if pos.xy[0] > sidelen - personal_space {
            self.accx -= (pos.xy[0] - (sidelen - personal_space)) / personal_space;
        }

        if pos.xy[1] < personal_space {
            self.accy += (personal_space - pos.xy[1]) / personal_space;
        } else if pos.xy[1] > sidelen - personal_space {
            self.accy -= (pos.xy[1] - (sidelen - personal_space)) / personal_space;
        }
    }

    fn apply_stroke_attraction(&mut self, i: SeedPos, other_cell: SeedPos, weight: f32) {
        self.accx += (other_cell.xy[0] - i.xy[0]) * weight * 0.8;
        self.accy += (other_cell.xy[1] - i.xy[1]) * weight * 0.8;
    }
}

pub struct Sim {
    //elapsed_frames: u32,
    pub cells: Vec<CellBody>,
    name: String,
    reversed: bool,

    /// Physics steps since the morph was (re)started.
    pub steps: u32,
    threads: usize,

    // Scratch buffers that live as long as the sim, so a step never allocates.
    bucket: Vec<u32>,
    grid_start: Vec<u32>,
    grid_cursor: Vec<u32>,
    grid_items: Vec<u32>,
    acc_out: Vec<[f32; 2]>,
}

/// Everything the force pass reads. All shared, read-only -> safe to hand to many threads.
#[derive(Clone, Copy)]
struct StepCtx<'a> {
    cells: &'a [CellBody],
    positions: &'a [SeedPos],
    /// `grid_start[b]..grid_start[b + 1]` is the slice of `grid_items` that lives in bucket `b`
    grid_start: &'a [u32],
    grid_items: &'a [u32],
    grid_n: usize,
    pixel_size: f32,
    sidelen: f32,
}

impl StepCtx<'_> {
    /// Computes the total acceleration of cells `first..first + out.len()` (wall + destination
    /// + neighbours + alignment). Same maths as the original single-threaded loop, but every
    /// cell only writes its own result, so ranges can run on different threads.
    fn run(&self, first: usize, out: &mut [[f32; 2]]) {
        for (k, slot) in out.iter_mut().enumerate() {
            let i = first + k;
            let pos_i = self.positions[i];
            let mut me = self.cells[i];

            me.apply_wall_force(&pos_i, self.sidelen, self.pixel_size);
            me.apply_dst_force(&pos_i, self.sidelen);

            let col = (pos_i.xy[0] / self.pixel_size) as usize;
            let row = (pos_i.xy[1] / self.pixel_size) as usize;
            let mut avg_xvel = 0.0;
            let mut avg_yvel = 0.0;
            let mut count = 0.0;
            for dy in 0..=2 {
                for dx in 0..=2 {
                    if col + dx == 0
                        || row + dy == 0
                        || col + dx >= self.grid_n
                        || row + dy >= self.grid_n
                    {
                        continue;
                    }
                    let ncol = col + dx - 1;
                    let nrow = row + dy - 1;
                    let nindex = nrow * self.grid_n + ncol;
                    let from = self.grid_start[nindex] as usize;
                    let to = self.grid_start[nindex + 1] as usize;
                    for &other in &self.grid_items[from..to] {
                        let other = other as usize;
                        if other == i {
                            continue;
                        }
                        let other_pos = self.positions[other];
                        let weight = me.apply_neighbour_force(&pos_i, &other_pos, self.pixel_size);

                        if me.stroke_id == self.cells[other].stroke_id {
                            // stronger attraction to same stroke
                            me.apply_stroke_attraction(pos_i, other_pos, weight);
                        }

                        avg_xvel += self.cells[other].velx * weight;
                        avg_yvel += self.cells[other].vely * weight;
                        count += weight;
                    }
                }
            }

            if count > 0.0 {
                avg_xvel /= count;
                avg_yvel /= count;

                me.accx += (avg_xvel - me.velx) * ALIGNMENT_FACTOR;
                me.accy += (avg_yvel - me.vely) * ALIGNMENT_FACTOR;
            }

            *slot = [me.accx, me.accy];
        }
    }
}

/// Applies the accelerations and moves the cells.
fn integrate(cells: &mut [CellBody], positions: &mut [SeedPos], acc: &[[f32; 2]]) {
    for ((cell, pos), a) in cells.iter_mut().zip(positions.iter_mut()).zip(acc) {
        cell.accx = a[0];
        cell.accy = a[1];
        cell.update(pos);
    }
}

impl Sim {
    pub fn new(name: String) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .clamp(1, 16);
        #[cfg(target_arch = "wasm32")]
        let threads = 1;

        Self {
            cells: Vec::new(),
            //elapsed_frames: 0,
            name,
            reversed: false,
            steps: 0,
            threads,
            bucket: Vec::new(),
            grid_start: Vec::new(),
            grid_cursor: Vec::new(),
            grid_items: Vec::new(),
            acc_out: Vec::new(),
        }
    }

    pub fn name(&self) -> String {
        self.name.clone()
    }

    // pub fn source_path(&self) -> PathBuf {
    //     self.source.clone()
    // }

    pub fn switch(&mut self) {
        for cell in &mut self.cells {
            mem::swap(&mut cell.srcx, &mut cell.dstx);
            mem::swap(&mut cell.srcy, &mut cell.dsty);
            cell.age = 0;
        }
        self.steps = 0;
        self.reversed = !self.reversed;
    }

    pub fn update(&mut self, positions: &mut [SeedPos], sidelen: u32) {
        let n = self.cells.len();
        if n == 0 {
            return;
        }
        let grid_size = (n as f32).sqrt();
        let grid_n = grid_size as usize;
        let pixel_size = sidelen as f32 / grid_size;

        // 1. Sort the cells into a uniform grid (counting sort into reusable flat buffers;
        //    the old version allocated one Vec per cell on every single step).
        self.bucket.resize(n, 0);
        self.grid_start.clear();
        self.grid_start.resize(n + 1, 0);
        for (i, p) in positions.iter().enumerate() {
            let x = p.xy[0] / pixel_size;
            let y = p.xy[1] / pixel_size;

            let index = (y.floor().clamp(0.0, grid_size - 1.0) * grid_size) as usize
                + (x.floor().clamp(0.0, grid_size - 1.0) as usize);
            self.bucket[i] = index as u32;
            self.grid_start[index + 1] += 1;
        }
        for k in 0..n {
            self.grid_start[k + 1] += self.grid_start[k];
        }
        self.grid_cursor.clear();
        self.grid_cursor.extend_from_slice(&self.grid_start[..n]);
        self.grid_items.resize(n, 0);
        for i in 0..n {
            let b = self.bucket[i] as usize;
            let slot = self.grid_cursor[b] as usize;
            self.grid_items[slot] = i as u32;
            self.grid_cursor[b] += 1;
        }

        let threads = if n >= PARALLEL_MIN_CELLS {
            self.threads
        } else {
            1
        };
        let _ = threads; // only read on native

        // 2. Forces for every cell (multi-threaded for big resolutions).
        let mut out = std::mem::take(&mut self.acc_out);
        out.resize(n, [0.0, 0.0]);
        {
            let ctx = StepCtx {
                cells: &self.cells,
                positions: &*positions,
                grid_start: &self.grid_start,
                grid_items: &self.grid_items,
                grid_n,
                pixel_size,
                sidelen: sidelen as f32,
            };

            #[allow(unused_mut)]
            let mut done = false;
            #[cfg(not(target_arch = "wasm32"))]
            {
                if threads > 1 {
                    let chunk = n.div_ceil(threads);
                    std::thread::scope(|s| {
                        for (ci, out_chunk) in out.chunks_mut(chunk).enumerate() {
                            s.spawn(move || ctx.run(ci * chunk, out_chunk));
                        }
                    });
                    done = true;
                }
            }
            if !done {
                ctx.run(0, &mut out);
            }
        }

        // 3. Apply the accelerations and move.
        #[allow(unused_mut)]
        let mut integrated = false;
        #[cfg(not(target_arch = "wasm32"))]
        {
            if threads > 1 {
                let chunk = n.div_ceil(threads);
                std::thread::scope(|s| {
                    for ((cells, pos), acc) in self
                        .cells
                        .chunks_mut(chunk)
                        .zip(positions.chunks_mut(chunk))
                        .zip(out.chunks(chunk))
                    {
                        s.spawn(move || integrate(cells, pos, acc));
                    }
                });
                integrated = true;
            }
        }
        if !integrated {
            integrate(&mut self.cells, positions, &out);
        }

        self.acc_out = out;
        self.steps += 1;
    }

    pub fn set_assignments(&mut self, assignments: Vec<usize>, sidelen: u32) {
        let width = (self.cells.len() as f32).sqrt();
        let pixelsize = sidelen as f32 / width;

        for (dst_idx, src_idx) in assignments.iter().enumerate() {
            let src_x = (src_idx % width as usize) as f32;
            let src_y = (src_idx / width as usize) as f32;
            let dst_x = (dst_idx % width as usize) as f32;
            let dst_y = (dst_idx / width as usize) as f32;
            let prev = self.cells[*src_idx];

            self.cells[*src_idx] = CellBody::new(
                (src_x + 0.5) * pixelsize,
                (src_y + 0.5) * pixelsize,
                (dst_x + 0.5) * pixelsize,
                (dst_y + 0.5) * pixelsize,
                prev.dst_force,
            );

            self.cells[*src_idx].age = prev.age;
            self.cells[*src_idx].stroke_id = prev.stroke_id;
        }
    }

    pub(crate) fn prepare_play(&mut self, positions: &mut [SeedPos], reverse: bool) {
        self.steps = 0;
        if self.reversed == reverse {
            for (i, cell) in self.cells.iter_mut().enumerate() {
                positions[i].xy[0] = cell.srcx;
                positions[i].xy[1] = cell.srcy;
                cell.age = 0;
            }
        } else {
            for (i, cell) in self.cells.iter().enumerate() {
                positions[i].xy[0] = cell.dstx;
                positions[i].xy[1] = cell.dsty;
            }
            self.switch();
        }
    }
}

// pub fn preset_path_to_name(source_dir: &Path) -> String {
//     source_dir
//         .file_stem()
//         .unwrap()
//         .to_string_lossy()
//         .into_owned()
// }

// ---------------------------------------------------------------- live playback pacing

impl ObamifyApp {
    /// Advances the live preview by `dt` seconds of real time.
    ///
    /// A whole morph is `MORPH_STEPS` physics steps and the "morph length" slider says how many
    /// seconds those steps last, so the slider sets the speed. Steps are run at a fixed
    /// rate and the picture is interpolated between the last two steps, so motion stays smooth
    /// at any refresh rate and at any morph length (even when there is less than one step per
    /// frame).
    ///
    /// Returns true when `render_seeds` holds the positions to draw instead of `seeds`.
    pub(crate) fn advance_morph(&mut self, dt: f32) -> bool {
        let n = self.seeds.len();
        if self.prev_seeds.len() != n || self.render_seeds.len() != n {
            self.prev_seeds = self.seeds.clone();
            self.render_seeds = self.seeds.clone();
            self.morph_accum = 0.0;
        }
        if self.sim.steps == 0 {
            // fresh start: nothing to blend with yet
            self.prev_seeds.copy_from_slice(&self.seeds);
        }

        let end = MORPH_STEPS + MORPH_SETTLE_STEPS;
        if self.sim.steps >= end {
            self.morph_accum = 0.0;
            return false;
        }

        let secs = self.gif_recorder.morph_secs.max(0.05) as f64;
        let steps_per_sec = MORPH_STEPS as f64 / secs;
        self.morph_accum += (dt as f64).clamp(0.0, 0.1) * steps_per_sec;

        let due = (self.morph_accum.floor() as u32)
            .min(MAX_STEPS_PER_FRAME)
            .min(end - self.sim.steps);

        #[cfg(not(target_arch = "wasm32"))]
        let started = std::time::Instant::now();
        let mut done = 0u32;
        while done < due {
            self.prev_seeds.copy_from_slice(&self.seeds);
            self.sim.update(&mut self.seeds, self.size.0);
            done += 1;
            #[cfg(not(target_arch = "wasm32"))]
            {
                if started.elapsed() > STEP_TIME_BUDGET {
                    break;
                }
            }
        }
        // Keep only the fractional part. If we ran out of time budget the backlog is dropped
        // (the morph runs a bit slower) instead of snowballing.
        self.morph_accum = (self.morph_accum - done as f64).clamp(0.0, 0.999);

        if self.sim.steps >= end {
            self.morph_accum = 0.0;
            return false;
        }
        let alpha = self.morph_accum as f32;
        if alpha <= 0.0 {
            return false;
        }
        for ((out, a), b) in self
            .render_seeds
            .iter_mut()
            .zip(self.prev_seeds.iter())
            .zip(self.seeds.iter())
        {
            out.xy[0] = a.xy[0] + (b.xy[0] - a.xy[0]) * alpha;
            out.xy[1] = a.xy[1] + (b.xy[1] - a.xy[1]) * alpha;
        }
        true
    }
}
