use std::mem;
use std::sync::atomic::{AtomicU64, Ordering};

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
    let assign_hash = hash_assignments(&assignments);

    let (seeds, colors, seeds_n) = init_colors(canvas, imgpath);
    let mut sim = Sim::new(source.inner.name);
    sim.assign_hash = assign_hash;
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

/// Physics steps in the main part of a morph.
pub const MORPH_STEPS: u32 = 960;
/// A few extra steps after `MORPH_STEPS` so stragglers can settle. Main part + settle are
/// baked together and the "morph length" slider is the duration of that whole recording.
pub const MORPH_SETTLE_STEPS: u32 = 240;

/// All physics steps of one baked morph (main part + settle).
pub const TOTAL_STEPS: u32 = MORPH_STEPS + MORPH_SETTLE_STEPS;

/// Below this many cells, spawning threads costs more than it saves.
const PARALLEL_MIN_CELLS: usize = 50_000;

/// Baking is time-sliced over UI frames (wasm has no clock, so it is limited by step count).
#[cfg(target_arch = "wasm32")]
const MAX_STEPS_PER_FRAME: u32 = 6;
/// Native: seconds of simulation per UI frame while the preview is waiting for the bake to
/// get ahead of it.
#[cfg(not(target_arch = "wasm32"))]
const BAKE_BUDGET: f32 = 0.030;
/// Native: seconds of simulation per UI frame while the preview is playing frames that are
/// already baked (small, so playback keeps its frame rate).
#[cfg(not(target_arch = "wasm32"))]
const BAKE_BUDGET_PLAYING: f32 = 0.008;
/// Memory a finished bake may use (per direction). High resolutions store fewer keyframes
/// (a bigger `stride`) and are smoothed with a cubic curve between them.
#[cfg(not(target_arch = "wasm32"))]
const BAKE_MEM: usize = 128 << 20;
#[cfg(target_arch = "wasm32")]
const BAKE_MEM: usize = 48 << 20;
/// Allowed keyframe spacings; all divide `TOTAL_STEPS`, so the last keyframe is the last step.
const STRIDES: [u32; 15] = [1, 2, 3, 4, 5, 6, 8, 10, 12, 15, 16, 20, 24, 25, 30];

#[cfg(not(target_arch = "wasm32"))]
type Clock = std::time::Instant;
#[cfg(target_arch = "wasm32")]
type Clock = ();
fn clock() -> Clock {
    #[cfg(not(target_arch = "wasm32"))]
    return std::time::Instant::now();
}
/// `waiting`: the preview has caught up with the bake, so it may spend a bigger slice on it.
#[allow(unused_variables)]
fn over_budget(c: &Clock, waiting: bool, done: u32) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    return c.elapsed().as_secs_f32()
        > if waiting {
            BAKE_BUDGET
        } else {
            BAKE_BUDGET_PLAYING
        };
    #[cfg(target_arch = "wasm32")]
    return done
        >= if waiting {
            MAX_STEPS_PER_FRAME
        } else {
            MAX_STEPS_PER_FRAME / 2
        };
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

    /// Finished bakes, one per direction (`[forward, reverse]`). Dropped whenever the
    /// assignments change, so a bake always matches the sim it came from.
    pub(crate) bakes: [Option<Baked>; 2],
    /// Identifies this sim *and* its assignments; changes when either does.
    pub(crate) stamp: u64,
    /// Fingerprint of the assignments (0 = unknown). Unlike `stamp` it is the same for two
    /// sims of the same image at different canvas sizes, so a bake can be carried over.
    assign_hash: u64,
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
            bakes: [None, None],
            stamp: next_stamp(),
            assign_hash: 0,
        }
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
        // any bake was made from the old assignments
        self.bakes = [None, None];
        self.stamp = next_stamp();
        self.assign_hash = hash_assignments(&assignments);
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
        // start from rest, so a morph is exactly reproducible (this is what makes a bake valid)
        for cell in &mut self.cells {
            cell.velx = 0.0;
            cell.vely = 0.0;
            cell.accx = 0.0;
            cell.accy = 0.0;
        }
    }

    /// Takes over the finished bakes of `old` when this sim is the same morph (same image and
    /// assignments), only at another canvas size: a bake is scaled to whatever canvas it is
    /// played on, so it never has to be redone. Used when the canvas is resized (exports) or
    /// the sim is reset.
    pub(crate) fn adopt_bakes_from(&mut self, old: &mut Sim) {
        if self.assign_hash != 0
            && self.assign_hash == old.assign_hash
            && self.name == old.name
            && self.grid_w == old.grid_w
            && self.grid_h == old.grid_h
            && self.cells.len() == old.cells.len()
        {
            self.bakes = std::mem::take(&mut old.bakes);
        }
    }

    /// An independent copy of the sim (same cells, fresh scratch buffers, no bakes). A bake
    /// runs on its own copy, so it never disturbs this sim or another direction's bake.
    fn fork(&self) -> Sim {
        Sim {
            cells: self.cells.clone(),
            grid_w: self.grid_w,
            grid_h: self.grid_h,
            name: self.name.clone(),
            reversed: self.reversed,
            steps: 0,
            threads: self.threads,
            bucket: Vec::new(),
            grid_start: Vec::new(),
            grid_cursor: Vec::new(),
            items: Vec::new(),
            acc_out: Vec::new(),
            bakes: [None, None],
            stamp: self.stamp,
            assign_hash: self.assign_hash,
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

// ---------------------------------------------------------------- baked animation

fn hash_assignments(a: &[usize]) -> u64 {
    // FNV-1a; never 0 (0 means "unknown")
    let mut h: u64 = 0xcbf29ce484222325;
    for &x in a {
        h ^= x as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h | 1
}

static STAMP: AtomicU64 = AtomicU64::new(1);
fn next_stamp() -> u64 {
    STAMP.fetch_add(1, Ordering::Relaxed)
}

/// Smallest keyframe spacing whose bake fits in `BAKE_MEM`.
fn choose_stride(n: usize) -> u32 {
    for s in STRIDES {
        let keys = (TOTAL_STEPS / s + 1) as usize;
        if keys * n.max(1) * 4 <= BAKE_MEM {
            return s;
        }
    }
    *STRIDES.last().unwrap()
}

/// Positions are stored as u16 over this range (the canvas plus a generous margin).
fn quant_range(canvas: (u32, u32)) -> ((f32, f32), (f32, f32)) {
    let (w, h) = (canvas.0 as f32, canvas.1 as f32);
    ((-0.25 * w, -0.25 * h), (1.5 * w, 1.5 * h))
}

/// A finished, immutable recording of the whole morph. Playing it back (or exporting it) is
/// just reading and interpolating, so it costs no simulation and always looks the same.
pub struct Baked {
    canvas: (u32, u32),
    n: usize,
    stride: u32,
    nkeys: usize,
    lo: (f32, f32),
    span: (f32, f32),
    /// key-major: `keys[(k * n + i) * 2 ..][..2]` is cell `i` at physics step `k * stride`
    keys: Vec<u16>,
}

impl Baked {
    /// A bake can be played on any canvas with the same shape as the one it was made on:
    /// positions are just scaled (see `sample`).
    fn matches(&self, canvas: (u32, u32), n: usize) -> bool {
        if self.n != n || canvas.0 == 0 || canvas.1 == 0 {
            return false;
        }
        let a = self.canvas.0 as f64 / self.canvas.1 as f64;
        let b = canvas.0 as f64 / canvas.1 as f64;
        ((a - b) / a).abs() < 0.02
    }

    /// Keyframes recorded so far (all of them once the bake is finished).
    fn ready(&self) -> usize {
        self.keys.len() / (self.n * 2).max(1)
    }

    /// The furthest physics step that can be sampled from what is recorded so far. The cubic
    /// curve needs the key after the next one, so this stays one key short of the end until
    /// the bake is done; that way a frame looks the same whether it is played while baking or
    /// after.
    fn playable_step(&self) -> f64 {
        let ready = self.ready();
        if ready >= self.nkeys {
            TOTAL_STEPS as f64
        } else {
            (ready as f64 - 2.0).max(0.0) * self.stride as f64
        }
    }

    /// Writes the cell positions at fractional physics step `step` (0..=TOTAL_STEPS) into
    /// `out`. Between keyframes it follows a Catmull-Rom curve, so motion stays smooth even
    /// when the keyframes are several steps apart.
    /// Positions at physics step `step`, in pixels of a `canvas`-sized canvas.
    pub fn sample(&self, step: f64, canvas: (u32, u32), out: &mut [SeedPos]) {
        let n = self.n;
        if out.len() != n || self.nkeys == 0 {
            return;
        }
        let u = (step / self.stride as f64).clamp(0.0, (self.nkeys - 1) as f64);
        let k1 = (u.floor() as usize).min(self.nkeys - 1);
        let t = (u - k1 as f64) as f32;
        let row = |k: usize| &self.keys[k * n * 2..(k + 1) * n * 2];
        let (kx, ky) = (
            canvas.0 as f32 / self.canvas.0 as f32,
            canvas.1 as f32 / self.canvas.1 as f32,
        );
        let (sx, sy) = (self.span.0 / 65535.0 * kx, self.span.1 / 65535.0 * ky);
        let (lx, ly) = (self.lo.0 * kx, self.lo.1 * ky);

        if t <= 0.0 || k1 + 1 >= self.nkeys {
            let r = row(k1);
            for (i, o) in out.iter_mut().enumerate() {
                o.xy[0] = r[2 * i] as f32 * sx + lx;
                o.xy[1] = r[2 * i + 1] as f32 * sy + ly;
            }
            return;
        }

        let k0 = k1.saturating_sub(1);
        let k2 = k1 + 1;
        let k3 = (k1 + 2).min(self.nkeys - 1);
        let (r0, r1, r2, r3) = (row(k0), row(k1), row(k2), row(k3));
        let t2 = t * t;
        let t3 = t2 * t;
        let w0 = 0.5 * (-t3 + 2.0 * t2 - t);
        let w1 = 0.5 * (3.0 * t3 - 5.0 * t2 + 2.0);
        let w2 = 0.5 * (-3.0 * t3 + 4.0 * t2 + t);
        let w3 = 0.5 * (t3 - t2);
        for (i, o) in out.iter_mut().enumerate() {
            let j = 2 * i;
            let x = w0 * r0[j] as f32 + w1 * r1[j] as f32 + w2 * r2[j] as f32 + w3 * r3[j] as f32;
            let y = w0 * r0[j + 1] as f32
                + w1 * r1[j + 1] as f32
                + w2 * r2[j + 1] as f32
                + w3 * r3[j + 1] as f32;
            o.xy[0] = x * sx + lx;
            o.xy[1] = y * sy + ly;
        }
    }
}

/// A bake in progress. It owns a private copy of the sim, so it can be paused and resumed at
/// any time (the simulation runs a few steps per UI frame) and several can exist at once, one
/// per direction. What it has recorded so far can already be played.
pub struct BakeJob {
    stamp: u64,
    /// positions of the very first frame
    start: Vec<SeedPos>,
    /// the job's own sim and cell positions (what is stepped)
    sim: Sim,
    work: Vec<SeedPos>,
    /// the keyframes recorded so far: a prefix of the finished bake
    baked: Baked,
}

impl BakeJob {
    /// `template` only provides the cell count: every position is overwritten.
    fn new(sim: &Sim, reverse: bool, canvas: (u32, u32), template: &[SeedPos]) -> Self {
        let n = sim.cells.len();
        let mut sim_copy = sim.fork();
        let mut work = template.to_vec();
        work.truncate(n);
        sim_copy.prepare_play(&mut work, reverse);

        let stride = choose_stride(n);
        let nkeys = (TOTAL_STEPS / stride + 1) as usize;
        let (lo, span) = quant_range(canvas);
        let mut job = BakeJob {
            stamp: sim.stamp,
            start: work.clone(),
            sim: sim_copy,
            work,
            baked: Baked {
                canvas,
                n,
                stride,
                nkeys,
                lo,
                span,
                keys: Vec::with_capacity(nkeys * n * 2),
            },
        };
        job.push_key();
        job
    }

    fn push_key(&mut self) {
        let (lx, ly) = self.baked.lo;
        let (ix, iy) = (1.0 / self.baked.span.0, 1.0 / self.baked.span.1);
        for p in &self.work {
            let qx = (((p.xy[0] - lx) * ix).clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
            let qy = (((p.xy[1] - ly) * iy).clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
            self.baked.keys.push(qx);
            self.baked.keys.push(qy);
        }
    }

    /// Simulates for up to a slice of time (native) or a handful of steps (wasm).
    /// Returns true once every step is done.
    fn advance(&mut self, waiting: bool) -> bool {
        let c = clock();
        let mut done = 0u32;
        while self.sim.steps < TOTAL_STEPS {
            if done > 0 && over_budget(&c, waiting, done) {
                break;
            }
            self.sim.update(&mut self.work, self.baked.canvas);
            done += 1;
            if self.sim.steps % self.baked.stride == 0 {
                self.push_key();
            }
        }
        self.sim.steps >= TOTAL_STEPS
    }

    /// 0..1
    pub fn progress(&self) -> f32 {
        let done = self.baked.ready().saturating_sub(1) as f32;
        (done / (self.baked.nkeys.max(2) - 1) as f32).clamp(0.0, 1.0)
    }
}

/// What `advance_morph` wants drawn this frame.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Draw {
    /// nothing changed since the last upload
    Idle,
    /// `seeds`
    Seeds,
    /// `render_seeds`
    Blend,
}

/// Where the live preview is in the baked animation.
pub struct Playback {
    stamp: u64,
    reverse: bool,
    restart: bool,
    /// false on the first frame of a run, which does not advance the clock
    started: bool,
    idle: bool,
    /// playback is stopped; the picture stays where it is until resumed or seeked
    paused: bool,
    /// jump to this many seconds into the timeline on the next frame
    seek: Option<f64>,
    /// seconds of the timeline shown so far (wait before + morph + wait after)
    elapsed: f64,
    /// physics step last drawn, so holds (and stalls) do not re-upload the same frame
    last_step: Option<f64>,
    /// Bakes in progress, one per direction. Switching direction pauses one and resumes the
    /// other: nothing is thrown away until it is finished or the morph itself changes.
    jobs: [Option<BakeJob>; 2],
}

impl Playback {
    pub fn new() -> Self {
        Self {
            stamp: u64::MAX,
            reverse: false,
            restart: true,
            started: false,
            idle: false,
            paused: false,
            seek: None,
            elapsed: 0.0,
            last_step: None,
            jobs: [None, None],
        }
    }
}

impl ObamifyApp {
    /// "play transformation": replays from the start. If the morph is already baked this is
    /// instant and always takes exactly `morph_secs`.
    pub(crate) fn restart_morph(&mut self) {
        self.play.restart = true;
        self.play.paused = false;
        self.play.seek = None;
    }

    /// Stopped by the user (the picture stays where it is).
    pub(crate) fn is_paused(&self) -> bool {
        self.play.paused
    }

    /// The timeline played to its end and is holding the last frame.
    pub(crate) fn is_finished(&self) -> bool {
        self.play.idle
    }

    pub(crate) fn set_paused(&mut self, paused: bool) {
        self.play.paused = paused;
    }

    /// Jumps to `secs` seconds into the timeline (wait before + morph + wait after). While the
    /// morph is still being baked the jump stops at the last recorded moment.
    pub(crate) fn seek_secs(&mut self, secs: f64) {
        self.play.seek = Some(secs);
        self.play.idle = false;
    }

    /// Seconds into the timeline (wait before + morph + wait after) the preview is at.
    pub(crate) fn playhead_secs(&self) -> f64 {
        self.play.elapsed
    }

    /// Progress (0..1) of the bake in progress in the current direction, if any.
    pub(crate) fn bake_progress(&self) -> Option<f32> {
        self.play.jobs[self.reverse as usize]
            .as_ref()
            .map(|j| j.progress())
    }

    /// Runs a slice of the bake in direction `reverse` (starting or resuming it) unless it is
    /// already finished. Returns true once the whole bake is ready.
    fn pump_bake(&mut self, reverse: bool, waiting: bool) -> bool {
        let canvas = self.size;
        let n = self.sim.cells.len();
        if n == 0 || self.seeds.len() != n {
            return false;
        }
        let di = reverse as usize;
        if let Some(b) = &self.sim.bakes[di] {
            if b.matches(canvas, n) {
                return true;
            }
            self.sim.bakes[di] = None;
        }

        // drop paused jobs that belong to another morph or canvas size
        let stamp = self.sim.stamp;
        for slot in self.play.jobs.iter_mut() {
            if slot
                .as_ref()
                .is_some_and(|j| j.stamp != stamp || j.baked.canvas != canvas || j.baked.n != n)
            {
                *slot = None;
            }
        }

        if self.play.jobs[di].is_none() {
            self.play.jobs[di] = Some(BakeJob::new(&self.sim, reverse, canvas, &self.seeds));
        }
        let finished = self.play.jobs[di].as_mut().unwrap().advance(waiting);
        if finished {
            let job = self.play.jobs[di].take().unwrap();
            self.sim.bakes[di] = Some(job.baked);
        }
        finished
    }

    /// Makes sure the morph in direction `reverse` is fully baked (used by exports, which need
    /// every frame). Runs a slice of the bake when it is not; returns true once it is ready.
    pub(crate) fn ensure_bake(&mut self, reverse: bool) -> bool {
        if self.pump_bake(reverse, true) {
            return true;
        }
        // while baking, the first frame stays on screen
        if let Some(j) = &self.play.jobs[reverse as usize] {
            if j.start.len() == self.seeds.len() {
                self.seeds.copy_from_slice(&j.start);
            }
        }
        false
    }

    /// How far the morph in direction `reverse` can be played right now: the furthest
    /// physics step, and whether that is the whole morph.
    fn playable(&self, reverse: bool) -> (f64, bool) {
        let di = reverse as usize;
        if let Some(b) = &self.sim.bakes[di] {
            if b.matches(self.size, self.sim.cells.len()) {
                return (TOTAL_STEPS as f64, true);
            }
        }
        match &self.play.jobs[di] {
            Some(j) => (j.baked.playable_step(), false),
            None => (0.0, false),
        }
    }

    /// Positions at physics step `step` of the finished bake (for exports).
    /// Returns false if there is no bake for this direction.
    pub(crate) fn sample_bake(&mut self, reverse: bool, step: f64) -> bool {
        let n = self.seeds.len();
        if self.render_seeds.len() != n {
            self.render_seeds = self.seeds.clone();
        }
        match &self.sim.bakes[reverse as usize] {
            Some(b) if b.n == n => {
                b.sample(step, self.size, &mut self.render_seeds);
                true
            }
            _ => false,
        }
    }

    /// Like `sample_bake`, but also reads a bake that is still running (up to `playable`).
    fn sample_playing(&mut self, reverse: bool, step: f64) -> bool {
        let n = self.seeds.len();
        if self.render_seeds.len() != n {
            self.render_seeds = self.seeds.clone();
        }
        let di = reverse as usize;
        if let Some(b) = &self.sim.bakes[di] {
            if b.n == n {
                b.sample(step, self.size, &mut self.render_seeds);
                return true;
            }
        }
        if let Some(j) = &self.play.jobs[di] {
            if j.baked.n == n {
                j.baked.sample(step, j.baked.canvas, &mut self.render_seeds);
                return true;
            }
        }
        false
    }

    /// Advances the live preview by `dt` seconds of real time.
    ///
    /// The whole morph is simulated once, a slice per frame, and then only played back. The
    /// timeline is: hold the first frame for `delay_before`, play the recording over exactly
    /// `morph_secs` (shaped by the chosen easing), then hold the last frame for `delay_after`.
    /// Replaying costs nothing, whatever the frame rate.
    ///
    /// Playback does not wait for the bake to finish: it starts as soon as the first frames
    /// exist and simply never runs ahead of what is recorded (it slows to the bake's pace if
    /// the bake is the slower of the two; the wait before the morph gives it a head start).
    /// Switching direction mid-bake keeps the progress of both directions.
    pub(crate) fn advance_morph(&mut self, dt: f32) -> Draw {
        let reverse = self.reverse;
        if self.play.restart || self.play.stamp != self.sim.stamp || self.play.reverse != reverse {
            self.play.restart = false;
            self.play.stamp = self.sim.stamp;
            self.play.reverse = reverse;
            self.play.started = false;
            self.play.idle = false;
            self.play.paused = false;
            self.play.seek = None;
            self.play.elapsed = 0.0;
            self.play.last_step = None;
        }
        if self.play.idle {
            return Draw::Idle;
        }

        let total = TOTAL_STEPS as f64;
        let secs = self.gif_recorder.morph_secs.max(0.05) as f64;
        let opts = self.gif_recorder.options;
        let end = opts.total_secs(secs);
        // while stopped the clock does not move
        let dt = if self.play.paused { 0.0 } else { dt.max(0.0) as f64 };
        // physics step shown `time` seconds into the timeline
        let step_at = |time: f64| opts.progress_at(time, secs) * total;

        // Bake some more. When playback is about to run out of recorded frames the bake gets
        // the bigger time slice; while it is comfortably ahead (or the first frame is being
        // held) the slice stays small.
        let (reach, complete) = self.playable(reverse);
        if !complete {
            let waiting = step_at(self.play.elapsed + 2.0 * dt) >= reach;
            self.pump_bake(reverse, waiting);
        }
        let (reach, complete) = self.playable(reverse);

        // a jump requested from the timeline: never past what is recorded
        if let Some(target) = self.play.seek.take() {
            let target = target.clamp(0.0, end);
            let allowed = if complete || step_at(target) <= reach {
                target
            } else {
                let (mut lo, mut hi) = (0.0, target);
                for _ in 0..24 {
                    let mid = 0.5 * (lo + hi);
                    if step_at(mid) <= reach {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                lo
            };
            self.play.started = true;
            self.play.elapsed = allowed;
            self.play.last_step = None; // draw it even if the step happens to match
        }

        if self.play.started {
            let next = (self.play.elapsed + dt).min(end);
            self.play.elapsed = if complete || step_at(next) <= reach {
                next
            } else {
                // never run ahead of the recording: advance to the last recorded moment
                let (mut lo, mut hi) = (self.play.elapsed, next);
                for _ in 0..24 {
                    let mid = 0.5 * (lo + hi);
                    if step_at(mid) <= reach {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                lo
            };
        } else {
            // first frame of this run is exactly the start
            self.play.started = true;
            self.play.elapsed = 0.0;
        }

        let step = step_at(self.play.elapsed).min(reach);
        let draw = if self.play.last_step == Some(step) {
            // holding (or waiting for the bake): the texture already shows this frame
            Draw::Idle
        } else {
            if !self.sample_playing(reverse, step) {
                return Draw::Seeds;
            }
            self.play.last_step = Some(step);
            Draw::Blend
        };
        if complete && self.play.elapsed >= end {
            // finished: keep the end state, then stop uploading
            if self.sample_playing(reverse, step) {
                self.seeds.copy_from_slice(&self.render_seeds);
            }
            self.play.idle = true;
        }
        draw
    }
}
