use std::collections::VecDeque;
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use color_quant::NeuQuant;

use crate::{
    ObamifyApp,
    app::{
        SeedColor, SeedPos,
        morph_sim::{MORPH_SETTLE_STEPS, MORPH_STEPS},
    },
};

/// 50 fps is the fastest rate every browser/viewer plays correctly (delay of 2 cs; anything
/// lower is clamped to ~10 fps by browsers). The live preview is interpolated between physics
/// steps, and so are the gif frames, so the motion matches the app.
pub const GIF_FRAMERATE: u32 = 50;
/// Video export runs at the app's own refresh rate.
pub const VIDEO_FRAMERATE: u32 = 60;

/// Video size/quality trade-off (x264 CRF: lower = bigger file, closer to the original).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoQuality {
    Small,
    Balanced,
    High,
    Maximum,
}
impl VideoQuality {
    pub const ALL: [VideoQuality; 4] = [Self::Small, Self::Balanced, Self::High, Self::Maximum];
    pub fn crf(self) -> u32 {
        match self {
            Self::Small => 33,
            Self::Balanced => 24,
            Self::High => 18,
            Self::Maximum => 10,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Small => "smaller file",
            Self::Balanced => "balanced",
            Self::High => "high quality",
            Self::Maximum => "maximum quality",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Gif,
    /// Lossless-quality H.264 mp4 made by piping the app's exact RGBA frames into `ffmpeg`
    /// (native builds only).
    Video,
}
pub const GIF_PALETTE_SAMPLEFAC: i32 = 1;
/// Default morph length (also the default gif length): about the old 140 frames
pub const MORPH_DEFAULT_SECONDS: f32 = 11.0;
const MAX_INFLIGHT: usize = 4;

fn frame_delay_cs() -> u16 {
    (100 / GIF_FRAMERATE) as u16 // 1/100 s
}

#[derive(Clone, Debug)]
pub enum GifStatus {
    None,
    Recording,
    #[cfg(not(target_arch = "wasm32"))]
    Complete(PathBuf),
    #[cfg(target_arch = "wasm32")]
    Complete,
    Error(String),
}
impl GifStatus {
    fn is_recording(&self) -> bool {
        matches!(self, GifStatus::Recording)
    }
    fn not_recording(&self) -> bool {
        matches!(self, GifStatus::None)
    }
}

struct InFlight {
    buffer: wgpu::Buffer,
    ready: Arc<AtomicBool>,
    /// true: buffer holds palette indices made on the GPU
    /// false: buffer holds padded RGBA (web build)
    indexed: bool,
}

// ---------------------------------------------------------------- encoder thread (native)

#[cfg(not(target_arch = "wasm32"))]
struct EncoderWorker {
    tx: std::sync::mpsc::SyncSender<Vec<u8>>,
    handle: std::thread::JoinHandle<Result<Vec<u8>, String>>,
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_worker(mut encoder: gif::Encoder<Vec<u8>>, size: (u32, u32)) -> EncoderWorker {
    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(8);
    let handle = std::thread::spawn(move || {
        for indices in rx {
            let mut frame =
                gif::Frame::from_indexed_pixels(size.0 as u16, size.1 as u16, indices, None);
            frame.delay = frame_delay_cs();
            if let Err(e) = encoder.write_frame(&frame) {
                return Err(e.to_string());
            }
        }
        encoder.into_inner().map_err(|e| e.to_string())
    });
    EncoderWorker { tx, handle }
}

/// Finds ffmpeg: a `FFmpeg` folder in the root folder (working directory, or next to / above the
/// executable, e.g. when running from `target/release`), then the system PATH.
#[cfg(not(target_arch = "wasm32"))]
fn find_ffmpeg() -> std::ffi::OsString {
    let exe = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd);
    }
    if let Ok(path) = std::env::current_exe() {
        roots.extend(path.ancestors().skip(1).take(4).map(|p| p.to_path_buf()));
    }
    roots.push(PathBuf::from(env!("CARGO_MANIFEST_DIR"))); // project root
    for root in roots {
        for dir in ["FFmpeg", "ffmpeg"] {
            for sub in ["", "bin"] {
                let candidate = root.join(dir).join(sub).join(exe);
                if candidate.is_file() {
                    return candidate.into_os_string();
                }
            }
        }
    }
    "ffmpeg".into() // system PATH
}

/// Streams raw RGBA frames into an `ffmpeg` process that writes the mp4.
#[cfg(not(target_arch = "wasm32"))]
fn spawn_video_worker(
    size: (u32, u32),
    fps: u32,
    crf: u32,
    path: &std::path::Path,
) -> Result<EncoderWorker, String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new(find_ffmpeg())
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "rawvideo", "-pix_fmt", "rgba"])
        .arg("-s")
        .arg(format!("{}x{}", size.0, size.1))
        .arg("-r")
        .arg(fps.to_string())
        .args(["-i", "-"])
        // keep every pixel: only crop a stray odd row/column (yuv420 needs even sizes);
        // bt709 so colours look the same in players as in the app
        .args([
            "-vf",
            "crop=trunc(iw/2)*2:trunc(ih/2)*2:0:0,scale=out_color_matrix=bt709:out_range=tv,format=yuv420p",
        ])
        .args(["-c:v", "libx264", "-preset", "veryfast"])
        .arg("-crf")
        .arg(crf.to_string())
        .args(["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"])
        .args(["-pix_fmt", "yuv420p", "-movflags", "+faststart"])
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            format!("could not start ffmpeg ({e}). Put ffmpeg in a 'FFmpeg' folder in the root folder, or install it on your PATH")
        })?;
    let mut stdin = child.stdin.take().ok_or("no ffmpeg stdin")?;
    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(6);
    let handle = std::thread::spawn(move || {
        for frame in rx {
            if stdin.write_all(&frame).is_err() {
                return Err("ffmpeg stopped unexpectedly".to_string());
            }
        }
        drop(stdin); // end of input: ffmpeg finalises the file
        match child.wait() {
            Ok(st) if st.success() => Ok(Vec::new()),
            Ok(st) => Err(format!("ffmpeg failed ({st})")),
            Err(e) => Err(e.to_string()),
        }
    });
    Ok(EncoderWorker { tx, handle })
}

// ---------------------------------------------------------------- GPU quantizer (native)

#[cfg(not(target_arch = "wasm32"))]
const QUANT_SHADER: &str = r#"
struct P { width: u32, height: u32, row_words: u32, total: u32 }
@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var<storage, read> src: array<u32>;
@group(0) @binding(2) var<storage, read> pal: array<u32>;
@group(0) @binding(3) var<storage, read_write> out: array<u32>;

fn nearest(px: u32) -> u32 {
    let r = i32(px & 255u);
    let g = i32((px >> 8u) & 255u);
    let b = i32((px >> 16u) & 255u);
    var best = 0u;
    var bd = 2147483647;
    for (var i = 0u; i < 256u; i++) {
        let c = pal[i];
        let dr = r - i32(c & 255u);
        let dg = g - i32((c >> 8u) & 255u);
        let db = b - i32((c >> 16u) & 255u);
        let d = dr * dr + dg * dg + db * db;
        if (d < bd) { bd = d; best = i; }
    }
    return best;
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let base = gid.x * 4u;
    if (base >= p.total) { return; }
    var packed = 0u;
    for (var k = 0u; k < 4u; k++) {
        let i = base + k;
        if (i < p.total) {
            let y = i / p.width;
            let x = i % p.width;
            let idx = nearest(src[y * p.row_words + x]);
            packed |= idx << (8u * k);
        }
    }
    out[gid.x] = packed;
}
"#;

#[cfg(not(target_arch = "wasm32"))]
struct GpuQuant {
    pipeline: wgpu::ComputePipeline,
    bind_group: wgpu::BindGroup,
    src: wgpu::Buffer, // padded RGBA copy of the colour texture
    width: u32,
    height: u32,
    padded_bpr: u32,
    out: wgpu::Buffer, // packed palette indices
    out_bytes: u64,
    groups: u32,
}

#[cfg(not(target_arch = "wasm32"))]
impl GpuQuant {
    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        palette_rgb: &[u8],
    ) -> Self {
        use wgpu::BufferUsages as U;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bpr = (width * 4).div_ceil(align) * align;
        let total = width * height;
        let words = total.div_ceil(4);
        let out_bytes = words as u64 * 4;

        let mk = |label: &str, size: u64, usage: U| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let src = mk(
            "gif src",
            padded_bpr as u64 * height as u64,
            U::STORAGE | U::COPY_DST,
        );
        let out = mk("gif out", out_bytes, U::STORAGE | U::COPY_SRC);
        let pal_buf = mk("gif palette", 256 * 4, U::STORAGE | U::COPY_DST);
        let params = mk("gif params", 16, U::UNIFORM | U::COPY_DST);

        let n = (palette_rgb.len() / 3).max(1);
        let pal_words: Vec<u32> = (0..256usize)
            .map(|i| {
                let k = if i < n { i } else { 0 };
                let r = *palette_rgb.get(k * 3).unwrap_or(&0) as u32;
                let g = *palette_rgb.get(k * 3 + 1).unwrap_or(&0) as u32;
                let b = *palette_rgb.get(k * 3 + 2).unwrap_or(&0) as u32;
                r | (g << 8) | (b << 16)
            })
            .collect();
        queue.write_buffer(&pal_buf, 0, bytemuck::cast_slice(&pal_words));
        let p: [u32; 4] = [width, height, padded_bpr / 4, total];
        queue.write_buffer(&params, 0, bytemuck::cast_slice(&p));

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gif quantize"),
            source: wgpu::ShaderSource::Wgsl(QUANT_SHADER.into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("gif quantize"),
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gif quantize"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: src.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: pal_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: out.as_entire_binding(),
                },
            ],
        });

        println!("[obamify] gif: GPU colour quantization + background encoder");
        Self {
            pipeline,
            bind_group,
            src,
            width,
            height,
            padded_bpr,
            out,
            out_bytes,
            groups: words.div_ceil(64),
        }
    }

    fn encode(
        &self,
        enc: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        readback: &wgpu::Buffer,
    ) {
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &self.src,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.padded_bpr),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.dispatch_workgroups(self.groups, 1, 1);
        }
        enc.copy_buffer_to_buffer(&self.out, 0, readback, 0, self.out_bytes);
    }
}

// ---------------------------------------------------------------- recorder

pub struct GifRecorder {
    pub id: u32,
    pub status: GifStatus,
    pub encoder: Option<gif::Encoder<Vec<u8>>>, // web build only; native uses the worker
    pub palette: Option<NeuQuant>,
    /// Width and height of the gif being recorded (set by `init_encoder`)
    size: (u32, u32),
    pub frame_count: u32, // frames captured so far
    /// Longest side of a saved gif. Defaults to the app's own canvas resolution, so the gif is
    /// pixel-for-pixel what the preview renders.
    pub resolution: u32,
    pub format: ExportFormat,
    pub video_quality: VideoQuality,
    #[cfg(not(target_arch = "wasm32"))]
    video_path: Option<PathBuf>,
    /// A frame the encoder queue had no room for yet (the UI thread must never block on it)
    #[cfg(not(target_arch = "wasm32"))]
    pending: Option<Vec<u8>>,
    /// Positions one physics step before `seeds`, for blending between steps like the preview
    pub prev_seeds: Vec<SeedPos>,
    written: u32,         // frames handed to the encoder
    inflight: VecDeque<InFlight>,

    /// How long a whole morph lasts, in seconds. One slider drives both the live preview speed
    /// and the length of a saved gif.
    pub morph_secs: f32,

    #[cfg(not(target_arch = "wasm32"))]
    worker: Option<EncoderWorker>,
    #[cfg(not(target_arch = "wasm32"))]
    gpu: Option<GpuQuant>,
}

impl GifRecorder {
    pub fn new() -> Self {
        Self {
            id: 0,
            status: GifStatus::None,
            encoder: None,
            palette: None,
            size: (crate::app::DEFAULT_RESOLUTION, crate::app::DEFAULT_RESOLUTION),
            frame_count: 0,
            resolution: crate::app::DEFAULT_RESOLUTION,
            format: ExportFormat::Gif,
            video_quality: VideoQuality::Small,
            #[cfg(not(target_arch = "wasm32"))]
            video_path: None,
            #[cfg(not(target_arch = "wasm32"))]
            pending: None,
            prev_seeds: Vec::new(),
            written: 0,
            inflight: VecDeque::new(),
            morph_secs: MORPH_DEFAULT_SECONDS,
            #[cfg(not(target_arch = "wasm32"))]
            worker: None,
            #[cfg(not(target_arch = "wasm32"))]
            gpu: None,
        }
    }

    pub fn is_recording(&self) -> bool {
        self.status.is_recording()
    }

    pub fn not_recording(&self) -> bool {
        self.status.not_recording()
    }

    /// Total physics steps the gif covers: exactly what the live preview plays.
    const TOTAL_STEPS: u32 = MORPH_STEPS + MORPH_SETTLE_STEPS;

    /// The gif lasts as long as the preview does: `morph_secs` per `MORPH_STEPS` steps, plus the
    /// settle steps at the same speed.
    pub fn fps(&self) -> u32 {
        match self.format {
            ExportFormat::Gif => GIF_FRAMERATE,
            ExportFormat::Video => VIDEO_FRAMERATE,
        }
    }

    pub fn target_frames(&self) -> u32 {
        let secs = self.morph_secs.max(0.05) as f64 * Self::TOTAL_STEPS as f64 / MORPH_STEPS as f64;
        ((secs * self.fps() as f64).round() as u32).max(2)
    }

    /// Fractional physics step shown by gif frame `frame` (same pacing as the live preview).
    pub fn step_position(&self, frame: u32) -> f64 {
        let steps_per_frame =
            MORPH_STEPS as f64 / (self.morph_secs.max(0.05) as f64 * self.fps() as f64);
        (frame as f64 * steps_per_frame).min(Self::TOTAL_STEPS as f64)
    }

    /// (frames written, frames wanted) for the progress text
    pub fn progress(&self) -> (u32, u32) {
        (self.written, self.target_frames())
    }

    pub fn wants_capture(&self) -> bool {
        self.is_recording()
            && self.frame_count < self.target_frames()
            && self.inflight.len() < MAX_INFLIGHT
            && self.has_no_pending()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn has_no_pending(&self) -> bool {
        self.pending.is_none()
    }
    #[cfg(target_arch = "wasm32")]
    fn has_no_pending(&self) -> bool {
        true
    }

    pub fn is_done(&self) -> bool {
        self.inflight.is_empty()
            && self.has_no_pending()
            && self.frame_count >= self.target_frames()
    }

    /// Hand finished GPU readbacks to the encoder. Call once per UI frame.
    pub fn pump(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(frame) = self.pending.take() {
            self.submit_frame(frame)?;
            if self.pending.is_some() {
                return Ok(()); // encoder still busy
            }
        }
        while let Some(front) = self.inflight.front() {
            if !front.ready.load(Ordering::Acquire) {
                break;
            }
            let inflight = self.inflight.pop_front().unwrap();
            let data = if self.format == ExportFormat::Video {
                self.read_rgba(&inflight)
            } else {
                self.read_indices(&inflight)
            };
            self.submit_frame(data)?;
            #[cfg(not(target_arch = "wasm32"))]
            if self.pending.is_some() {
                break; // encoder queue is full; resume next UI frame
            }
        }
        Ok(())
    }

    /// Tightly packed RGBA, exactly the pixels of the colour texture (video export)
    fn read_rgba(&self, inflight: &InFlight) -> Vec<u8> {
        let w = self.size.0 as usize;
        let h = self.size.1 as usize;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize;
        let padded = (w * 4).div_ceil(align) * align;
        let mapped = inflight.buffer.slice(..).get_mapped_range();
        let mut v = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            v.extend_from_slice(&mapped[y * padded..y * padded + w * 4]);
        }
        drop(mapped);
        inflight.buffer.unmap();
        v
    }

    fn read_indices(&self, inflight: &InFlight) -> Vec<u8> {
        let w = self.size.0 as usize;
        let h = self.size.1 as usize;
        let mapped = inflight.buffer.slice(..).get_mapped_range();
        let out = if inflight.indexed {
            mapped[..w * h].to_vec()
        } else {
            // padded RGBA -> palette indices on the CPU (web build)
            let nq = self.palette.as_ref().unwrap();
            let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize;
            let padded = (w * 4).div_ceil(align) * align;
            let mut v = Vec::with_capacity(w * h);
            for y in 0..h {
                let row = &mapped[y * padded..y * padded + w * 4];
                v.extend(row.chunks_exact(4).map(|p| nq.index_of(p) as u8));
            }
            v
        };
        drop(mapped);
        inflight.buffer.unmap();
        out
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn submit_frame(&mut self, indices: Vec<u8>) -> Result<(), Box<dyn std::error::Error>> {
        use std::sync::mpsc::TrySendError;
        let tx = self.worker.as_ref().ok_or("No encoder")?.tx.clone();
        match tx.try_send(indices) {
            Ok(()) => self.written += 1,
            // encoder is behind: keep the frame and retry next UI frame instead of blocking
            Err(TrySendError::Full(frame)) => self.pending = Some(frame),
            Err(TrySendError::Disconnected(_)) => return Err(self.take_worker_error().into()),
        }
        Ok(())
    }

    #[cfg(target_arch = "wasm32")]
    fn submit_frame(&mut self, indices: Vec<u8>) -> Result<(), Box<dyn std::error::Error>> {
        let encoder = self.encoder.as_mut().ok_or("No encoder")?;
        let mut frame =
            gif::Frame::from_indexed_pixels(self.size.0 as u16, self.size.1 as u16, indices, None);
        frame.delay = frame_delay_cs();
        encoder.write_frame(&frame)?;
        self.written += 1;
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn take_worker_error(&mut self) -> String {
        match self.worker.take() {
            Some(w) => {
                drop(w.tx);
                match w.handle.join() {
                    Ok(Err(e)) => e,
                    Ok(Ok(_)) => "encoder stopped early".to_string(),
                    Err(_) => "encoder thread panicked".to_string(),
                }
            }
            None => "encoder missing".to_string(),
        }
    }

    /// `size`: width and height of the gif (the same as the canvas that gets captured)
    pub fn init_encoder(
        &mut self,
        active_colors: &[SeedColor],
        size: (u32, u32),
        name: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.size = size;
        #[cfg(not(target_arch = "wasm32"))]
        if self.format == ExportFormat::Video {
            let path = rfd::FileDialog::new()
                .set_title("save video")
                .add_filter("mp4 video", &["mp4"])
                .set_file_name(format!("{}.mp4", name))
                .save_file()
                .ok_or("cancelled")?;
            self.worker = Some(spawn_video_worker(size, VIDEO_FRAMERATE, self.video_quality.crf(), &path)?);
            self.video_path = Some(path);
            self.pending = None;
            self.encoder = None;
            self.palette = None;
            self.gpu = None;
            self.frame_count = 0;
            self.written = 0;
            self.prev_seeds.clear();
            self.inflight.clear();
            self.status = GifStatus::Recording;
            return Ok(());
        }
        let _ = name;
        let colors = active_colors
            .iter()
            .flat_map(|s| {
                s.rgba
                    .map(|f| (if f == 1.0 { 255.0 } else { f * 256.0 }) as u8)
            })
            .collect::<Vec<u8>>();
        let gif_palette = NeuQuant::new(GIF_PALETTE_SAMPLEFAC, 256, &colors);
        let mut encoder = gif::Encoder::new(
            vec![],
            size.0 as u16,
            size.1 as u16,
            &gif_palette.color_map_rgb(),
        )?;
        encoder.set_repeat(gif::Repeat::Infinite)?;
        self.palette = Some(gif_palette);

        #[cfg(not(target_arch = "wasm32"))]
        {
            self.worker = Some(spawn_worker(encoder, size));
            self.encoder = None;
            self.gpu = None; // rebuilt with the new palette on first frame
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.encoder = Some(encoder);
        }

        self.frame_count = 0;
        self.written = 0;
        self.prev_seeds.clear();
        self.inflight.clear();
        self.status = GifStatus::Recording;
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn finish_encoder(&mut self) -> Result<Vec<u8>, String> {
        match self.worker.take() {
            Some(w) => {
                drop(w.tx); // lets the thread drain its queue and finish
                match w.handle.join() {
                    Ok(r) => r,
                    Err(_) => Err("encoder thread panicked".to_string()),
                }
            }
            None => Err("No encoder".to_string()),
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn finish_encoder(&mut self) -> Result<Vec<u8>, String> {
        match self.encoder.take() {
            Some(e) => e.into_inner().map_err(|e| e.to_string()),
            None => Err("No encoder".to_string()),
        }
    }

    pub fn finish(&mut self, name: String) -> bool {
        let data = self.finish_encoder();
        #[cfg(not(target_arch = "wasm32"))]
        if self.format == ExportFormat::Video {
            match (data, self.video_path.take()) {
                (Ok(_), Some(path)) => self.status = GifStatus::Complete(path),
                (Err(e), _) => self.status = GifStatus::Error(e),
                _ => self.status = GifStatus::Error("video path missing".into()),
            }
            return true;
        }
        match (self.status.clone(), data) {
            (GifStatus::Recording, Ok(data)) => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let file = rfd::FileDialog::new()
                        .set_title("save gif")
                        .add_filter("gif", &["gif"])
                        .set_file_name(format!("{}.gif", name))
                        .save_file();
                    if let Some(path) = file {
                        std::fs::write(&path, data).unwrap();
                        self.status = GifStatus::Complete(path);
                    } else {
                        return false;
                    }
                }
                #[cfg(target_arch = "wasm32")]
                {
                    self.status = GifStatus::None;
                    use wasm_bindgen_futures::spawn_local;
                    let status_ptr: *mut GifStatus = &mut self.status;

                    spawn_local(async move {
                        if let Some(handle) = rfd::AsyncFileDialog::new()
                            .set_title("Recording complete!")
                            .set_file_name(format!("{}.gif", name))
                            .save_file()
                            .await
                        {
                            handle.write(&data).await.ok();
                            // SAFETY: the eframe app is long-lived.
                            unsafe {
                                *status_ptr = GifStatus::Complete;
                            }
                        }
                    });
                }
            }
            (a, b) => {
                self.status =
                    GifStatus::Error(format!("Something weird happened: {:?} / {:?}", a, b.err()));
            }
        }
        true
    }

    pub fn stop(&mut self) {
        self.status = GifStatus::None;
        self.encoder = None;
        self.palette = None;
        self.frame_count = 0;
        self.written = 0;
        self.inflight.clear();
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.worker = None;
            self.gpu = None;
            self.pending = None;
        }
        self.id += 1;
    }

    pub(crate) fn get_name(&self, name: String, reverse: bool) -> String {
        if reverse {
            format!("unobamify_{}", name)
        } else {
            format!("obamify_{}", name)
        }
    }
}

// ---------------------------------------------------------------- capture

#[cfg(not(target_arch = "wasm32"))]
impl ObamifyApp {
    /// Queue a capture of the current colour texture (GPU-quantized).
    pub fn get_color_image_data(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let (width, height) = self.size;
        if self.gif_recorder.format == ExportFormat::Video {
            return self.queue_rgba_readback(device, queue);
        }
        if self.gif_recorder.gpu.is_none() {
            let pal = self
                .gif_recorder
                .palette
                .as_ref()
                .ok_or("No palette")?
                .color_map_rgb();
            self.gif_recorder.gpu = Some(GpuQuant::new(device, queue, width, height, &pal));
        }
        let gpu = self.gif_recorder.gpu.as_ref().unwrap();

        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gif readback"),
            size: gpu.out_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("gif capture"),
        });
        gpu.encode(&mut encoder, &self.color_tex, &readback);
        queue.submit(Some(encoder.finish()));

        let ready = Arc::new(AtomicBool::new(false));
        let ready_in_cb = Arc::clone(&ready);
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |res| {
                if res.is_ok() {
                    ready_in_cb.store(true, Ordering::Release);
                }
            });
        self.gif_recorder.inflight.push_back(InFlight {
            buffer: readback,
            ready,
            indexed: true,
        });
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl ObamifyApp {
    /// Queue a readback of the colour texture's raw RGBA pixels (no quantization).
    fn queue_rgba_readback(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let (width, height) = self.size;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded = (width * 4).div_ceil(align) * align;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("video readback"),
            size: padded as u64 * height as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("video capture"),
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.color_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));
        let ready = Arc::new(AtomicBool::new(false));
        let ready_in_cb = Arc::clone(&ready);
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |res| {
                if res.is_ok() {
                    ready_in_cb.store(true, Ordering::Release);
                }
            });
        self.gif_recorder.inflight.push_back(InFlight {
            buffer: readback,
            ready,
            indexed: false,
        });
        Ok(())
    }
}

#[cfg(target_arch = "wasm32")]
impl ObamifyApp {
    pub fn get_color_image_data(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let (width, height) = self.size;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded = (width * 4).div_ceil(align) * align;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("color readback"),
            size: padded as u64 * height as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("copy color_tex -> buffer"),
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.color_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));

        let ready = Arc::new(AtomicBool::new(false));
        let ready_in_cb = Arc::clone(&ready);
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |res| {
                if res.is_ok() {
                    ready_in_cb.store(true, Ordering::Release);
                }
            });
        self.gif_recorder.inflight.push_back(InFlight {
            buffer: readback,
            ready,
            indexed: false,
        });
        Ok(())
    }
}
