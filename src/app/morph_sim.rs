use std::{collections::VecDeque, mem};

use image::ImageBuffer;

use crate::ObamifyApp;
use crate::app::{SeedColor, SeedPos, preset::Preset};

#[cfg(not(target_arch = "wasm32"))]
use crate::app::preset::UnprocessedPreset;

// const DST_FORCE: f32 = 0.2;
/// `canvas` is the size (in screen pixels) of the area the cells move around in; it should
/// have the same aspect ratio as the preset's image.
pub fn init_image(canvas: (u32, u32), source: Preset) -> (u32, Vec<SeedPos>, Vec<SeedColor>, Sim) {
    let (grid_w, grid_h) = (source.inner.width as usize, source.inner.height as usize);
    let imgpath = image::ImageBuffer::from_vec(
        source.inner.width,
        source.inner.height,
        source.inner.source_img,
    )
    .unwrap();
    let assignments = source.assignments;

    let (seeds, colors, seeds_n) = init_colors(canvas, imgpath);
    let mut sim = Sim::new(source.inner.name);
    sim.set_grid(grid_w, grid_h);
    sim.cells = vec![CellBody::new(0.0, 0.0, 0.0, 0.0, 0.0); seeds_n];

    sim.set_assignments(assignments, canvas);
    for cell in &mut sim.cells {
        cell.dst_force = 0.13;
    }
    (seeds_n as u32, seeds, colors, sim)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn init_canvas(
    canvas: (u32, u32),
    source: UnprocessedPreset,
) -> (u32, Vec<SeedPos>, Vec<SeedColor>, Sim) {
    use crate::app::calculate::drawing_process::DRAWING_CANVAS_SIZE;
    let (grid_w, grid_h) = (source.width as usize, source.height as usize);
    let imgpath =
        image::ImageBuffer::from_vec(source.width, source.height, source.source_img).unwrap();
    let assignments = (0..(DRAWING_CANVAS_SIZE * DRAWING_CANVAS_SIZE)).collect::<Vec<usize>>();

    let (seeds, colors, seeds_n) = init_colors(canvas, imgpath);
    let mut sim = Sim::new(source.name);
    sim.set_grid(grid_w, grid_h);
    sim.cells = vec![CellBody::new(0.0, 0.0, 0.0, 0.0, 0.0); seeds_n];

    sim.set_assignments(assignments, canvas);
    (seeds_n as u32, seeds, colors, sim)
}

fn init_colors(
    canvas: (u32, u32),
    source: ImageBuffer<image::Rgb<u8>, Vec<u8>>,
) -> (Vec<SeedPos>, Vec<SeedColor>, usize) {
    let mut seeds = Vec::new();
    let mut colors = Vec::new();

    let width = source.width() as usize;
    let height = source.height() as usize;

    let seeds_n = width * height;
    // cells are square: the canvas has the image's aspect ratio, so this is the same
    // whether it is worked out from the width or from the height
    let pixelsize = canvas.0 as f32 / width as f32;

    for y in 0..height {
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

/// Live preview (wasm has no clock, so it is limited by step count instead).
#[cfg(target_arch = "wasm32")]
const MAX_STEPS_PER_FRAME: u32 = 6;
/// Native sim time per UI frame: spends more when the lookahead buffer is low, less when full.
#[cfg(not(target_arch = "wasm32"))]
const BUDGET_MAX: f32 = 0.030;
#[cfg(not(target_arch = "wasm32"))]
const BUDGET_MIN: f32 = 0.006;
/// Bake: simulate this many steps ahead (at most) before the preview starts playing...
const BAKE_MAX_LEAD: usize = 45;
/// ...for at most this many UI frames.
const BAKE_MAX_FRAMES: u32 = 12;
/// Memory for the lookahead snapshots; high resolutions get a shallower buffer.
const SNAPSHOT_MEM: usize = 48 << 20;

#[cfg(not(target_arch = "wasm32"))]
type Clock = std::time::Instant;
#[cfg(target_arch = "wasm32")]
type Clock = ();
fn clock() -> Clock {
    #[cfg(not(target_arch = "wasm32"))]
    return std::time::Instant::now();
}
#[allow(unused_variables)]
fn over_budget(c: &Clock, budget: f32, done: u32) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    return c.elapsed().as_secs_f32() > budget;
    #[cfg(target_arch = "wasm32")]
    return done >= MAX_STEPS_PER_FRAME;
}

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

    /// `scale`: size of the canvas (its longest side) that distances are measured against
    fn apply_dst_force(&mut self, pos: &SeedPos, scale: f32) {
        let elapsed = self.age as f32 / 60.0;
        let factor = if self.dst_force == 0.0 {
            0.1
        } else {
            factor_curve(elapsed * self.dst_force)
        };

        let dx = self.dstx - pos.xy[0];
        let dy = self.dsty - pos.xy[1];
        let dist = (dx * dx + dy * dy).sqrt();

        self.accx += (dx * dist * factor) / scale;
        self.accy += (dy * dist * factor) / scale;
    }

    fn apply_wall_force(&mut self, pos: &SeedPos, canvas: (f32, f32), pixel_size: f32) {
        let personal_space = pixel_size * PERSONAL_SPACE * 0.5;
        let (canvas_w, canvas_h) = canvas;

        if pos.xy[0] < personal_space {
            self.accx += (personal_space - pos.xy[0]) / personal_space;
        } else if pos.xy[0] > canvas_w - personal_space {
            self.accx -= (pos.xy[0] - (canvas_w - personal_space)) / personal_space;
        }

        if pos.xy[1] < personal_space {
            self.accy += (personal_space - pos.xy[1]) / personal_space;
        } else if pos.xy[1] > canvas_h - personal_space {
            self.accy -= (pos.xy[1] - (canvas_h - personal_space)) / personal_space;
        }
    }
}

pub struct Sim {
    //elapsed_frames: u32,
    pub cells: Vec<CellBody>,
    /// How many cells there are per row / column of the image (`grid_w * grid_h == cells.len()`)
    grid_w: usize,
    grid_h: usize,
    name: String,
    reversed: bool,

    /// Physics steps since the morph was (re)started.
    pub steps: u32,
    threads: usize,

    // Scratch buffers that live as long as the sim, so a step never allocates.
    bucket: Vec<u32>,
    grid_start: Vec<u32>,
    grid_cursor: Vec<u32>,
    items: Vec<Item>,
    acc_out: Vec<[f32; 2]>,

    // Live-preview lookahead: snapshots of upcoming steps; frames[0] is what is on screen.
    frames: VecDeque<Vec<SeedPos>>,
    pool: Vec<Vec<SeedPos>>,
    /// `steps` value the newest snapshot belongs to (detects the sim moving elsewhere)
    head_steps: u32,
    baking: bool,
    bake_frames: u32,
}

/// Cell data packed in grid order so neighbour scans read contiguous memory.
#[derive(Clone, Copy, Default)]
struct Item {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    id: u32,
    stroke: u32,
}

/// Everything the force pass reads. All shared, read-only -> safe to hand to many threads.
#[derive(Clone, Copy)]
struct StepCtx<'a> {
    cells: &'a [CellBody],
    positions: &'a [SeedPos],
    /// `grid_start[b]..grid_start[b + 1]` is the slice of `grid_items` that lives in bucket `b`
    grid_start: &'a [u32],
    items: &'a [Item],
    grid_w: usize,
    grid_h: usize,
    pixel_size: f32,
    /// size of the canvas the cells live in
    canvas: (f32, f32),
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

            me.apply_wall_force(&pos_i, self.canvas, self.pixel_size);
            me.apply_dst_force(&pos_i, self.canvas.0.max(self.canvas.1));

            let col = (pos_i.xy[0] / self.pixel_size) as usize;
            let row = (pos_i.xy[1] / self.pixel_size) as usize;
            let ps = self.pixel_size * PERSONAL_SPACE;
            let ps2 = ps * ps;
            let inv_ps = 1.0 / ps;
            let (px, py) = (pos_i.xy[0], pos_i.xy[1]);
            let mut avg_xvel = 0.0;
            let mut avg_yvel = 0.0;
            let mut count = 0.0;
            let c0 = col.saturating_sub(1);
            let c1 = (col + 1).min(self.grid_w - 1);
            let r0 = row.saturating_sub(1);
            let r1 = (row + 1).min(self.grid_h - 1);
            if c0 <= c1 {
                for r in r0..=r1 {
                    // buckets c0..=c1 of one row are adjacent, so they form one slice
                    let from = self.grid_start[r * self.grid_w + c0] as usize;
                    let to = self.grid_start[r * self.grid_w + c1 + 1] as usize;
                    for it in &self.items[from..to] {
                        if it.id as usize == i {
                            continue;
                        }
                        let dx = it.x - px;
                        let dy = it.y - py;
                        let d2 = dx * dx + dy * dy;
                        if d2 >= ps2 {
                            continue; // zero weight: no force, no alignment
                        }
                        if d2 > 0.0 {
                            let dist = d2.sqrt();
                            let weight = (ps - dist) * inv_ps / dist;
                            me.accx -= dx * weight;
                            me.accy -= dy * weight;
                            if me.stroke_id == it.stroke {
                                me.accx += dx * weight * 0.8;
                                me.accy += dy * weight * 0.8;
                            }
                            avg_xvel += it.vx * weight;
                            avg_yvel += it.vy * weight;
                            count += weight;
                        } else {
                            // exactly on top of each other: push in a pseudo-random direction
                            let seed = (px.to_bits() as u64) ^ ((py.to_bits() as u64) << 32);
                            let mut rng = frand::Rand::with_seed(seed);
                            me.accx += (rng.gen_range(0.0..1.0) - 0.5) * 0.1;
                            me.accy += (rng.gen_range(0.0..1.0) - 0.5) * 0.1;
                        }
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
            grid_w: 0,
            grid_h: 0,
            //elapsed_frames: 0,
            name,
            reversed: false,
            steps: 0,
            threads,
            bucket: Vec::new(),
            grid_start: Vec::new(),
            grid_cursor: Vec::new(),
            items: Vec::new(),
            acc_out: Vec::new(),
            frames: VecDeque::new(),
            pool: Vec::new(),
            head_steps: u32::MAX,
            baking: false,
            bake_frames: 0,
        }
    }

    fn push_snapshot(&mut self, seeds: &[SeedPos]) {
        let mut v = self.pool.pop().unwrap_or_default();
        v.clear();
        v.extend_from_slice(seeds);
        self.frames.push_back(v);
    }

    pub fn name(&self) -> String {
        self.name.clone()
    }

    /// Tells the sim how the cells are laid out in the image (cells per row, cells per column).
    pub fn set_grid(&mut self, width: usize, height: usize) {
        self.grid_w = width;
        self.grid_h = height;
    }

    /// Cells per row and per column (falls back to a square if no layout was set).
    fn grid(&self) -> (usize, usize) {
        let n = self.cells.len();
        if self.grid_w > 0 && self.grid_w * self.grid_h == n {
            (self.grid_w, self.grid_h)
        } else {
            let side = ((n as f32).sqrt() as usize).max(1);
            (side, side)
        }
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

    /// `canvas`: size of the area the cells move in (same aspect ratio as the image)
    pub fn update(&mut self, positions: &mut [SeedPos], canvas: (u32, u32)) {
        let n = self.cells.len();
        if n == 0 {
            return;
        }
        let (grid_w, grid_h) = self.grid();
        let pixel_size = canvas.0 as f32 / grid_w as f32;

        // 1. Sort the cells into a uniform grid (counting sort into reusable flat buffers;
        //    the old version allocated one Vec per cell on every single step).
        self.bucket.resize(n, 0);
        self.grid_start.clear();
        self.grid_start.resize(n + 1, 0);
        for (i, p) in positions.iter().enumerate() {
            let x = p.xy[0] / pixel_size;
            let y = p.xy[1] / pixel_size;

            let row = y.floor().clamp(0.0, (grid_h - 1) as f32) as usize;
            let col = x.floor().clamp(0.0, (grid_w - 1) as f32) as usize;
            let index = row * grid_w + col;
            self.bucket[i] = index as u32;
            self.grid_start[index + 1] += 1;
        }
        for k in 0..n {
            self.grid_start[k + 1] += self.grid_start[k];
        }
        self.grid_cursor.clear();
        self.grid_cursor.extend_from_slice(&self.grid_start[..n]);
        self.items.resize(n, Item::default());
        for i in 0..n {
            let b = self.bucket[i] as usize;
            let slot = self.grid_cursor[b] as usize;
            let c = &self.cells[i];
            self.items[slot] = Item {
                x: positions[i].xy[0],
                y: positions[i].xy[1],
                vx: c.velx,
                vy: c.vely,
                id: i as u32,
                stroke: c.stroke_id,
            };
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
                items: &self.items,
                grid_w,
                grid_h,
                pixel_size,
                canvas: (canvas.0 as f32, canvas.1 as f32),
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

    pub fn set_assignments(&mut self, assignments: Vec<usize>, canvas: (u32, u32)) {
        let width = self.grid().0;
        let pixelsize = canvas.0 as f32 / width as f32;

        for (dst_idx, src_idx) in assignments.iter().enumerate() {
            let src_x = (src_idx % width) as f32;
            let src_y = (src_idx / width) as f32;
            let dst_x = (dst_idx % width) as f32;
            let dst_y = (dst_idx / width) as f32;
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
    /// The sim runs *ahead* of what is shown and stores snapshots in a small buffer; playback
    /// consumes them at `MORPH_STEPS / morph_secs` steps per second, interpolating between
    /// two snapshots. A new morph is first "baked" for a few steps so playback starts with a
    /// cushion. The sim's time budget adapts to how full the buffer is, so the morph keeps its
    /// chosen length as long as the machine can sustain it. Nothing runs once the buffer is
    /// full or the morph has finished.
    ///
    /// Returns true when `render_seeds` holds the positions to draw instead of `seeds`.
    pub(crate) fn advance_morph(&mut self, dt: f32) -> bool {
        let n = self.seeds.len();
        if self.render_seeds.len() != n {
            self.render_seeds = self.seeds.clone();
        }
        let end = MORPH_STEPS + MORPH_SETTLE_STEPS;
        let cap = (SNAPSHOT_MEM / (n.max(1) * 8)).clamp(2, 90);
        let sim = &mut self.sim;

        // (Re)start the lookahead whenever the sim was stepped somewhere else or restarted.
        if sim.head_steps != sim.steps || sim.frames.front().map_or(true, |f| f.len() != n) {
            while let Some(f) = sim.frames.pop_front() {
                sim.pool.push(f);
            }
            sim.push_snapshot(&self.seeds);
            sim.head_steps = sim.steps;
            sim.baking = sim.steps == 0;
            sim.bake_frames = 0;
            self.morph_accum = 0.0;
        }

        // 1. playback
        if !sim.baking {
            let secs = self.gif_recorder.morph_secs.max(0.05) as f64;
            self.morph_accum += (dt as f64).clamp(0.0, 0.1) * (MORPH_STEPS as f64 / secs);
            while self.morph_accum >= 1.0 && sim.frames.len() >= 2 {
                let f = sim.frames.pop_front().unwrap();
                sim.pool.push(f);
                self.morph_accum -= 1.0;
            }
            if sim.frames.len() < 2 {
                self.morph_accum = 0.0; // buffer ran dry: wait for the sim
            }
        }

        // 2. simulate ahead
        #[cfg(not(target_arch = "wasm32"))]
        let budget = if sim.baking {
            0.040
        } else {
            let health = sim.frames.len() as f32 / cap as f32;
            BUDGET_MAX - (BUDGET_MAX - BUDGET_MIN) * health
        };
        #[cfg(target_arch = "wasm32")]
        let budget = 0.0;
        let c = clock();
        let mut done = 0u32;
        while sim.frames.len() < cap && sim.steps < end {
            if done > 0 && over_budget(&c, budget, done) {
                break;
            }
            sim.update(&mut self.seeds, self.size);
            sim.push_snapshot(&self.seeds);
            done += 1;
        }
        sim.head_steps = sim.steps;

        if sim.baking {
            sim.bake_frames += 1;
            let lead = (cap / 2).clamp(1, BAKE_MAX_LEAD);
            if sim.frames.len() > lead || sim.steps >= end || sim.bake_frames >= BAKE_MAX_FRAMES {
                sim.baking = false;
            }
        }

        // 3. picture
        if sim.steps >= end && sim.frames.len() < 2 {
            self.morph_accum = 0.0;
            return false; // finished: `seeds` is the final state
        }
        let a = self.morph_accum as f32;
        let f0 = &sim.frames[0];
        match sim.frames.get(1) {
            Some(f1) if a > 0.0 => {
                for ((out, p), q) in self.render_seeds.iter_mut().zip(f0).zip(f1) {
                    out.xy[0] = p.xy[0] + (q.xy[0] - p.xy[0]) * a;
                    out.xy[1] = p.xy[1] + (q.xy[1] - p.xy[1]) * a;
                }
            }
            _ => self.render_seeds.copy_from_slice(f0),
        }
        true
    }
}
