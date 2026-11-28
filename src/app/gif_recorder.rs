use std::collections::VecDeque;
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[cfg(target_arch = "wasm32")]
use color_quant::NeuQuant;

#[cfg(target_arch = "wasm32")]
use crate::app::SeedColor;
use crate::{
    ObamifyApp,
    app::{
        SeedPos,
        morph_sim::{MORPH_SETTLE_STEPS, MORPH_STEPS},
    },
};

#[cfg(not(target_arch = "wasm32"))]
pub use native::{FileType, GIF_RESOLUTIONS, MAX_COMPRESSION, SizePreset};

#[cfg(target_arch = "wasm32")]
const GIF_PALETTE_SAMPLEFAC: i32 = 1;
/// Default morph length (also the default export length)
pub const MORPH_DEFAULT_SECONDS: f32 = 11.0;
/// GPU readbacks that may be in flight at once. (The web build keeps the old one-per-tick pacing:
/// WebGL readbacks only finish between browser frames.)
const MAX_INFLIGHT: usize = if cfg!(target_arch = "wasm32") { 4 } else { 8 };
/// How many frames an export captures per UI tick (native: not tied to the monitor's refresh rate)
pub const CAPTURES_PER_TICK: usize = if cfg!(target_arch = "wasm32") { 1 } else { 4 };

// ---------------------------------------------------------------- native export (ffmpeg)

/// Native builds only export through ffmpeg: the app's exact RGBA frames are piped into it, and a
/// gif is made by encoding an mp4 first and then converting that mp4 to a gif.
#[cfg(not(target_arch = "wasm32"))]
pub mod native {
    use std::{
        ffi::OsString,
        io::{Read, Write},
        path::{Path, PathBuf},
        process::{Command, Stdio},
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU8, Ordering},
            mpsc,
        },
        thread,
    };

    /// The app plays back at 60 fps, so videos do too.
    pub const VIDEO_FRAMERATE: f64 = 60.0;
    /// x264 CRF scale: 0 = best quality / biggest file, 51 = smallest file.
    pub const MAX_COMPRESSION: u32 = 51;
    /// A gif has no inter-frame prediction, so it is many times bigger than a video of the same
    /// size. Resolution is the biggest lever on its file size, so gifs get their own (smaller) list.
    pub const GIF_RESOLUTIONS: [u32; 5] = [256, 384, 512, 768, 1024];
    pub const DEFAULT_GIF_RESOLUTION: u32 = 512;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum FileType {
        Mp4,
        Webm,
        Mkv,
        Gif,
    }
    impl FileType {
        pub const ALL: [FileType; 4] = [Self::Mp4, Self::Webm, Self::Mkv, Self::Gif];
        pub fn ext(self) -> &'static str {
            match self {
                Self::Mp4 => "mp4",
                Self::Webm => "webm",
                Self::Mkv => "mkv",
                Self::Gif => "gif",
            }
        }
        pub fn label(self) -> &'static str {
            match self {
                Self::Mp4 => ".mp4  (H.264, plays everywhere)",
                Self::Webm => ".webm  (VP9, good for the web)",
                Self::Mkv => ".mkv  (H.264 in Matroska)",
                Self::Gif => ".gif  (made from an mp4 by ffmpeg)",
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum SizePreset {
        Small,
        Balanced,
        High,
        Maximum,
    }
    impl SizePreset {
        pub const ALL: [SizePreset; 4] = [Self::Small, Self::Balanced, Self::High, Self::Maximum];
        pub fn label(self) -> &'static str {
            match self {
                Self::Small => "small file",
                Self::Balanced => "balanced",
                Self::High => "high quality",
                Self::Maximum => "maximum quality (huge file)",
            }
        }
        /// Value of the compression slider this preset stands for.
        pub fn compression(self) -> u32 {
            match self {
                Self::Small => 28,
                Self::Balanced => 20,
                Self::High => 12,
                Self::Maximum => 5,
            }
        }
        pub fn from_compression(c: u32) -> Option<Self> {
            Self::ALL.into_iter().find(|p| p.compression() == c)
        }
    }

    /// What the compression slider means for a gif.
    pub struct GifParams {
        pub fps: f64,
        pub colors: u32,
        pub dither: &'static str,
    }
    pub fn gif_params(c: u32) -> GifParams {
        GifParams {
            fps: match c {
                0..=10 => 50.0,
                11..=16 => 100.0 / 3.0,
                17..=24 => 25.0,
                25..=34 => 20.0,
                35..=44 => 15.0,
                _ => 12.5,
            },
            colors: match c {
                0..=24 => 256,
                25..=34 => 128,
                35..=44 => 64,
                _ => 32,
            },
            // The picture is flat-coloured cells, so dithering only adds noise that LZW can't
            // compress: sierra dithering made files ~3x bigger with no visible difference.
            dither: match c {
                0..=10 => "bayer:bayer_scale=5",
                _ => "none",
            },
        }
    }

    /// Frames per second the app has to capture for this export.
    pub fn capture_fps(file_type: FileType, compression: u32) -> f64 {
        match file_type {
            FileType::Gif => gif_params(compression).fps,
            _ => VIDEO_FRAMERATE,
        }
    }

    /// Short description of what the chosen settings produce.
    pub fn describe(file_type: FileType, compression: u32) -> String {
        match file_type {
            FileType::Gif => {
                let g = gif_params(compression);
                format!("{} colours, {:.1} fps. Recorded as mp4, then converted to gif.", g.colors, g.fps)
            }
            FileType::Webm => format!("60 fps, VP9 quality {}", vp9_crf(compression)),
            _ => format!("60 fps, H.264 quality {compression}"),
        }
    }

    fn vp9_crf(c: u32) -> u32 {
        ((c as f32 * 1.25).round() as u32).min(63)
    }

    /// Looks for ffmpeg: a `FFmpeg` folder in the root folder (working directory, or next to /
    /// above the executable, e.g. when running from `target/release`), then the system PATH.
    pub fn find_ffmpeg() -> OsString {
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

    pub fn ffmpeg_available() -> bool {
        Command::new(find_ffmpeg())
            .arg("-version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    pub struct Job {
        pub size: (u32, u32),
        pub fps: f64,
        pub file_type: FileType,
        pub compression: u32,
        pub out_path: PathBuf,
        /// gif only: keep the intermediate mp4 next to the gif
        pub keep_mp4: bool,
    }

    pub struct Worker {
        pub tx: mpsc::SyncSender<Vec<u8>>,
        pub handle: thread::JoinHandle<Result<(), String>>,
        /// 0 = encoding, 1 = converting to gif
        pub phase: Arc<AtomicU8>,
        pub cancel: Arc<AtomicBool>,
    }

    fn temp_file(ext: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("obamify_{}_{}.{ext}", std::process::id(), nanos))
    }

    const TO_YUV: &str = "crop=trunc(iw/2)*2:trunc(ih/2)*2:0:0,scale=out_color_matrix=bt709:out_range=tv";

    /// Starts ffmpeg and a thread that feeds it raw RGBA frames (`Worker::tx`).
    pub fn spawn(job: Job) -> Result<Worker, String> {
        let ffmpeg = find_ffmpeg();
        let is_gif = job.file_type == FileType::Gif;
        let encode_path = if is_gif { temp_file("mp4") } else { job.out_path.clone() };
        // gif only: the palette is built *while recording* (in the same ffmpeg run that writes the
        // intermediate mp4), so afterwards only the colour-mapping pass is left
        let palette_path = temp_file("png");

        let mut cmd = Command::new(&ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(["-f", "rawvideo", "-pix_fmt", "rgba"])
            .arg("-s")
            .arg(format!("{}x{}", job.size.0, job.size.1))
            .arg("-r")
            .arg(format!("{:.5}", job.fps))
            .args(["-i", "-"]);
        match job.file_type {
            // intermediate file: near-lossless and full colour resolution, so the gif is made
            // from (almost) exactly what the app drew
            FileType::Gif => {
                cmd.arg("-filter_complex")
                    .arg(format!(
                        "[0:v]split[a][b];[a]palettegen=max_colors={}:stats_mode=full[p];\
                         [b]{TO_YUV},format=yuv444p[v]",
                        gif_params(job.compression).colors
                    ))
                    .args(["-map", "[v]"])
                    .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "6"])
                    .args(["-pix_fmt", "yuv444p"]);
            }
            FileType::Webm => {
                cmd.arg("-vf")
                    .arg(format!("{TO_YUV},format=yuv420p"))
                    .args(["-c:v", "libvpx-vp9", "-b:v", "0", "-row-mt", "1"])
                    .args(["-deadline", "good", "-cpu-used", "6"])
                    .arg("-crf")
                    .arg(vp9_crf(job.compression).to_string())
                    .args(["-pix_fmt", "yuv420p"]);
            }
            FileType::Mp4 | FileType::Mkv => {
                cmd.arg("-vf")
                    .arg(format!("{TO_YUV},format=yuv420p"))
                    .args(["-c:v", "libx264", "-preset", "veryfast"])
                    .arg("-crf")
                    .arg(job.compression.to_string())
                    .args(["-pix_fmt", "yuv420p"]);
                if job.file_type == FileType::Mp4 {
                    cmd.args(["-movflags", "+faststart"]);
                }
            }
        }
        cmd.args(["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"])
            .arg("-an")
            .arg(&encode_path);
        if is_gif {
            // second output: the palette (one png, written when the input ends)
            cmd.args(["-map", "[p]", "-frames:v", "1", "-update", "1"])
                .arg(&palette_path);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().map_err(|e| {
            format!(
                "could not start ffmpeg ({e}). Put ffmpeg in a folder named FFmpeg next to the app \
                 (or in the project folder), or install it on your PATH"
            )
        })?;
        let mut stdin = child.stdin.take().ok_or("no ffmpeg stdin")?;
        let mut stderr = child.stderr.take().ok_or("no ffmpeg stderr")?;
        // drain stderr so ffmpeg can never block on a full pipe; also gives readable errors
        let log_thread = thread::spawn(move || {
            let mut s = String::new();
            let _ = stderr.read_to_string(&mut s);
            s
        });

        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(6);
        let phase = Arc::new(AtomicU8::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (phase_t, cancel_t) = (Arc::clone(&phase), Arc::clone(&cancel));

        let handle = thread::spawn(move || -> Result<(), String> {
            // removes the temp mp4 (gif) or the unfinished output file (video), and the palette
            let cleanup = |tmp: &Path| {
                let _ = std::fs::remove_file(tmp);
                let _ = std::fs::remove_file(&palette_path);
            };
            let mut write_failed = false;
            for frame in rx {
                if cancel_t.load(Ordering::Relaxed) {
                    break;
                }
                if stdin.write_all(&frame).is_err() {
                    write_failed = true;
                    break;
                }
            }
            drop(stdin); // end of input: ffmpeg finalises the file
            if cancel_t.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                cleanup(&encode_path);
                return Err("cancelled".into());
            }
            let status = child.wait().map_err(|e| e.to_string())?;
            let log = log_thread.join().unwrap_or_default();
            if cancel_t.load(Ordering::Relaxed) {
                cleanup(&encode_path); // cancelled while ffmpeg was finishing
                return Err("cancelled".into());
            }
            if write_failed || !status.success() {
                cleanup(&encode_path);
                return Err(format!("ffmpeg failed ({status}): {}", log.trim()));
            }
            if is_gif {
                phase_t.store(1, Ordering::Relaxed);
                let result = convert_to_gif(
                    &ffmpeg,
                    &encode_path,
                    &palette_path,
                    &job.out_path,
                    job.compression,
                );
                let _ = std::fs::remove_file(&palette_path);
                if result.is_ok() && job.keep_mp4 {
                    let keep = job.out_path.with_extension("mp4");
                    if std::fs::rename(&encode_path, &keep).is_err() {
                        // different drive: copy instead
                        let _ = std::fs::copy(&encode_path, &keep);
                        cleanup(&encode_path);
                    }
                } else {
                    cleanup(&encode_path);
                }
                result?;
            }
            Ok(())
        });
        Ok(Worker {
            tx,
            handle,
            phase,
            cancel,
        })
    }

    /// mp4 -> gif using the palette that was made from the whole clip while recording (much better
    /// than a fixed palette, and it saves a full extra pass over the video).
    fn convert_to_gif(
        ffmpeg: &OsString,
        input: &Path,
        palette: &Path,
        output: &Path,
        compression: u32,
    ) -> Result<(), String> {
        let g = gif_params(compression);
        let graph = format!(
            "[0:v][1:v]paletteuse=dither={}:diff_mode=rectangle",
            g.dither
        );
        let out = Command::new(ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(input)
            .arg("-i")
            .arg(palette)
            .args(["-lavfi", graph.as_str(), "-loop", "0"])
            .arg(output)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .output()
            .map_err(|e| format!("could not run ffmpeg: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!(
                "gif conversion failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }
}

// ---------------------------------------------------------------- web gif settings

/// Gif frame delay (1/100 s) for a compression level 0..=1: 2 cs (50 fps) up to 6 cs (~17 fps).
#[cfg(target_arch = "wasm32")]
fn delay_for(compression: f32) -> u16 {
    2 + (compression.clamp(0.0, 1.0) * 4.0).round() as u16
}

#[cfg(target_arch = "wasm32")]
fn palette_size_for(compression: f32) -> usize {
    if compression < 0.34 {
        256
    } else if compression < 0.67 {
        128
    } else {
        64
    }
}

#[derive(Clone, Debug)]
pub enum GifStatus {
    None,
    Recording,
    /// All frames captured; ffmpeg is finishing the file (and converting it, for a gif)
    #[cfg(not(target_arch = "wasm32"))]
    Finishing,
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
}

#[cfg(not(target_arch = "wasm32"))]
struct Finishing {
    handle: std::thread::JoinHandle<Result<(), String>>,
    phase: Arc<std::sync::atomic::AtomicU8>,
    cancel: Arc<AtomicBool>,
    path: PathBuf,
}

// ---------------------------------------------------------------- recorder

pub struct GifRecorder {
    pub id: u32,
    pub status: GifStatus,
    /// Width and height of the export (set when the export starts)
    size: (u32, u32),
    pub frame_count: u32, // frames captured so far
    /// Longest side of the export. Defaults to the app's own canvas resolution, so the export is
    /// pixel-for-pixel what the preview renders.
    pub resolution: u32,
    /// Positions one physics step before `seeds`, for blending between steps like the preview
    pub prev_seeds: Vec<SeedPos>,
    written: u32, // frames handed to the encoder
    inflight: VecDeque<InFlight>,
    /// Readback buffers that can be reused (allocating a fresh 16 MB buffer per frame is slow)
    pool: Vec<wgpu::Buffer>,

    /// How long a whole morph lasts, in seconds. One slider drives both the live preview speed
    /// and the length of an export.
    pub morph_secs: f32,

    // ---- native: ffmpeg export
    /// Is the export pop-up open?
    #[cfg(not(target_arch = "wasm32"))]
    pub export_dialog_open: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pub file_type: FileType,
    /// 0 (best quality) ..= 51 (smallest file); see `SizePreset`
    #[cfg(not(target_arch = "wasm32"))]
    pub compression: u32,
    /// gif only: also keep the intermediate mp4
    #[cfg(not(target_arch = "wasm32"))]
    pub keep_mp4: bool,
    /// Longest side of a gif export (gifs get a smaller list of sizes than videos, see `resolution`)
    #[cfg(not(target_arch = "wasm32"))]
    pub gif_resolution: u32,
    #[cfg(not(target_arch = "wasm32"))]
    ffmpeg_ok: Option<bool>,
    #[cfg(not(target_arch = "wasm32"))]
    worker: Option<native::Worker>,
    /// A frame the encoder queue had no room for yet (the UI thread must never block on it)
    #[cfg(not(target_arch = "wasm32"))]
    pending: Option<Vec<u8>>,
    #[cfg(not(target_arch = "wasm32"))]
    finishing: Option<Finishing>,
    #[cfg(not(target_arch = "wasm32"))]
    out_path: Option<PathBuf>,

    // ---- web: in-browser gif
    #[cfg(target_arch = "wasm32")]
    pub encoder: Option<gif::Encoder<Vec<u8>>>,
    #[cfg(target_arch = "wasm32")]
    pub palette: Option<NeuQuant>,
    /// 0.0 = best quality (256 colours, 50 fps) .. 1.0 = smallest file (64 colours, ~17 fps)
    #[cfg(target_arch = "wasm32")]
    pub gif_compression: f32,
}

impl GifRecorder {
    pub fn new() -> Self {
        Self {
            id: 0,
            status: GifStatus::None,
            size: (crate::app::DEFAULT_RESOLUTION, crate::app::DEFAULT_RESOLUTION),
            frame_count: 0,
            resolution: crate::app::DEFAULT_RESOLUTION,
            prev_seeds: Vec::new(),
            written: 0,
            inflight: VecDeque::new(),
            pool: Vec::new(),
            morph_secs: MORPH_DEFAULT_SECONDS,
            #[cfg(not(target_arch = "wasm32"))]
            export_dialog_open: false,
            #[cfg(not(target_arch = "wasm32"))]
            file_type: FileType::Mp4,
            #[cfg(not(target_arch = "wasm32"))]
            compression: SizePreset::Small.compression(),
            #[cfg(not(target_arch = "wasm32"))]
            keep_mp4: false,
            #[cfg(not(target_arch = "wasm32"))]
            gif_resolution: native::DEFAULT_GIF_RESOLUTION,
            #[cfg(not(target_arch = "wasm32"))]
            ffmpeg_ok: None,
            #[cfg(not(target_arch = "wasm32"))]
            worker: None,
            #[cfg(not(target_arch = "wasm32"))]
            pending: None,
            #[cfg(not(target_arch = "wasm32"))]
            finishing: None,
            #[cfg(not(target_arch = "wasm32"))]
            out_path: None,
            #[cfg(target_arch = "wasm32")]
            encoder: None,
            #[cfg(target_arch = "wasm32")]
            palette: None,
            #[cfg(target_arch = "wasm32")]
            gif_compression: 0.0,
        }
    }

    pub fn is_recording(&self) -> bool {
        self.status.is_recording()
    }

    pub fn not_recording(&self) -> bool {
        self.status.not_recording()
    }

    /// Total physics steps an export covers: exactly what the live preview plays.
    const TOTAL_STEPS: u32 = MORPH_STEPS + MORPH_SETTLE_STEPS;

    /// Frames per second of the export.
    pub fn fps(&self) -> f64 {
        #[cfg(not(target_arch = "wasm32"))]
        {
            native::capture_fps(self.file_type, self.compression)
        }
        #[cfg(target_arch = "wasm32")]
        {
            // exact rate (frame delays are whole 1/100 s), so the gif plays at the preview's speed
            100.0 / delay_for(self.gif_compression) as f64
        }
    }

    /// The export lasts as long as the preview does: `morph_secs` per `MORPH_STEPS` steps, plus
    /// the settle steps at the same speed.
    pub fn target_frames(&self) -> u32 {
        let secs = self.morph_secs.max(0.05) as f64 * Self::TOTAL_STEPS as f64 / MORPH_STEPS as f64;
        ((secs * self.fps()).round() as u32).max(2)
    }

    /// Fractional physics step shown by export frame `frame` (same pacing as the live preview).
    pub fn step_position(&self, frame: u32) -> f64 {
        let steps_per_frame = MORPH_STEPS as f64 / (self.morph_secs.max(0.05) as f64 * self.fps());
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
            #[cfg(not(target_arch = "wasm32"))]
            let data = self.read_rgba(&inflight);
            #[cfg(target_arch = "wasm32")]
            let data = self.read_indices(&inflight);
            self.recycle(inflight.buffer);
            self.submit_frame(data)?;
            #[cfg(not(target_arch = "wasm32"))]
            if self.pending.is_some() {
                break; // encoder queue is full; resume next UI frame
            }
        }
        Ok(())
    }

    /// Keeps an (unmapped) readback buffer for the next frame.
    fn recycle(&mut self, buffer: wgpu::Buffer) {
        if self.pool.len() < MAX_INFLIGHT + 2 {
            self.pool.push(buffer);
        }
    }

    /// Tightly packed RGBA, exactly the pixels of the colour texture
    #[cfg(not(target_arch = "wasm32"))]
    fn read_rgba(&self, inflight: &InFlight) -> Vec<u8> {
        let w = self.size.0 as usize;
        let h = self.size.1 as usize;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize;
        let padded = (w * 4).div_ceil(align) * align;
        let mapped = inflight.buffer.slice(..).get_mapped_range();
        let mut v = Vec::with_capacity(w * h * 4);
        if padded == w * 4 {
            // rows are not padded (e.g. 512 / 1024 / 2048 px wide): one copy instead of one per row
            v.extend_from_slice(&mapped[..w * h * 4]);
        } else {
            for y in 0..h {
                v.extend_from_slice(&mapped[y * padded..y * padded + w * 4]);
            }
        }
        drop(mapped);
        inflight.buffer.unmap();
        v
    }

    /// padded RGBA -> palette indices on the CPU (web build)
    #[cfg(target_arch = "wasm32")]
    fn read_indices(&self, inflight: &InFlight) -> Vec<u8> {
        let w = self.size.0 as usize;
        let h = self.size.1 as usize;
        let mapped = inflight.buffer.slice(..).get_mapped_range();
        let nq = self.palette.as_ref().unwrap();
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize;
        let padded = (w * 4).div_ceil(align) * align;
        let mut v = Vec::with_capacity(w * h);
        for y in 0..h {
            let row = &mapped[y * padded..y * padded + w * 4];
            v.extend(row.chunks_exact(4).map(|p| nq.index_of(p) as u8));
        }
        drop(mapped);
        inflight.buffer.unmap();
        v
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn submit_frame(&mut self, data: Vec<u8>) -> Result<(), Box<dyn std::error::Error>> {
        use std::sync::mpsc::TrySendError;
        let tx = self.worker.as_ref().ok_or("No encoder")?.tx.clone();
        match tx.try_send(data) {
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
        frame.delay = delay_for(self.gif_compression);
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
                    Ok(Ok(())) => "encoder stopped early".to_string(),
                    Err(_) => "encoder thread panicked".to_string(),
                }
            }
            None => "encoder missing".to_string(),
        }
    }

    // ------------------------------------------------ native: export dialog + ffmpeg

    /// Is ffmpeg available? (checked once each time the export dialog is opened)
    #[cfg(not(target_arch = "wasm32"))]
    pub fn ffmpeg_ok(&mut self) -> bool {
        *self.ffmpeg_ok.get_or_insert_with(native::ffmpeg_available)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn open_export_dialog(&mut self) {
        self.ffmpeg_ok = None;
        self.export_dialog_open = true;
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn describe_export(&self) -> String {
        native::describe(self.file_type, self.compression)
    }

    /// Longest side of the export: gifs have their own (smaller) setting.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn export_resolution(&self) -> u32 {
        if self.file_type == FileType::Gif {
            self.gif_resolution
        } else {
            self.resolution
        }
    }

    /// Asks where to save, then starts ffmpeg. `Err("cancelled")` when the save dialog was
    /// closed. `size`: width and height of the export (the same as the canvas that gets captured).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_export(
        &mut self,
        size: (u32, u32),
        name: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.size = size;
        let ext = self.file_type.ext();
        let path = rfd::FileDialog::new()
            .set_title("save export")
            .add_filter(ext, &[ext])
            .set_file_name(format!("{name}.{ext}"))
            .save_file()
            .ok_or("cancelled")?;
        let worker = native::spawn(native::Job {
            size,
            fps: self.fps(),
            file_type: self.file_type,
            compression: self.compression,
            out_path: path.clone(),
            keep_mp4: self.keep_mp4,
        })?;
        self.worker = Some(worker);
        self.out_path = Some(path);
        self.finishing = None;
        self.pending = None;
        self.frame_count = 0;
        self.written = 0;
        self.prev_seeds.clear();
        self.inflight.clear();
        self.pool.clear(); // the size may have changed
        self.status = GifStatus::Recording;
        Ok(())
    }

    /// All frames are captured: tell ffmpeg there is no more input and let it finish in the
    /// background (the UI keeps running; see `poll_finish`).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn finish(&mut self, _name: String) -> bool {
        match (self.worker.take(), self.out_path.take()) {
            (Some(w), Some(path)) => {
                drop(w.tx); // lets the thread drain its queue and finish
                self.finishing = Some(Finishing {
                    handle: w.handle,
                    phase: w.phase,
                    cancel: w.cancel,
                    path,
                });
                self.status = GifStatus::Finishing;
            }
            _ => self.status = GifStatus::Error("No encoder".to_string()),
        }
        true
    }

    /// Call every UI frame while `status` is `Finishing`.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn poll_finish(&mut self) {
        if !matches!(self.status, GifStatus::Finishing) {
            return;
        }
        let done = self.finishing.as_ref().is_some_and(|f| f.handle.is_finished());
        if done {
            let f = self.finishing.take().unwrap();
            self.status = match f.handle.join() {
                Ok(Ok(())) => GifStatus::Complete(f.path),
                Ok(Err(e)) => GifStatus::Error(e),
                Err(_) => GifStatus::Error("encoder thread panicked".to_string()),
            };
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn finishing_text(&self) -> &'static str {
        match &self.finishing {
            Some(f) if f.phase.load(Ordering::Relaxed) == 1 => {
                "converting to gif... (this can take a while)"
            }
            _ => "finishing file...",
        }
    }

    // ------------------------------------------------ web: gif in the browser

    /// `size`: width and height of the gif (the same as the canvas that gets captured)
    #[cfg(target_arch = "wasm32")]
    pub fn init_encoder(
        &mut self,
        active_colors: &[SeedColor],
        size: (u32, u32),
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.size = size;
        let colors = active_colors
            .iter()
            .flat_map(|s| {
                s.rgba
                    .map(|f| (if f == 1.0 { 255.0 } else { f * 256.0 }) as u8)
            })
            .collect::<Vec<u8>>();
        let gif_palette = NeuQuant::new(
            GIF_PALETTE_SAMPLEFAC,
            palette_size_for(self.gif_compression),
            &colors,
        );
        let mut encoder = gif::Encoder::new(
            vec![],
            size.0 as u16,
            size.1 as u16,
            &gif_palette.color_map_rgb(),
        )?;
        encoder.set_repeat(gif::Repeat::Infinite)?;
        self.palette = Some(gif_palette);
        self.encoder = Some(encoder);

        self.frame_count = 0;
        self.written = 0;
        self.prev_seeds.clear();
        self.inflight.clear();
        self.status = GifStatus::Recording;
        Ok(())
    }

    #[cfg(target_arch = "wasm32")]
    pub fn finish(&mut self, name: String) -> bool {
        let data = match self.encoder.take() {
            Some(e) => e.into_inner().map_err(|e| e.to_string()),
            None => Err("No encoder".to_string()),
        };
        match (self.status.clone(), data) {
            (GifStatus::Recording, Ok(data)) => {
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
            (a, b) => {
                self.status =
                    GifStatus::Error(format!("Something weird happened: {:?} / {:?}", a, b.err()));
            }
        }
        true
    }

    pub fn stop(&mut self) {
        self.status = GifStatus::None;
        self.frame_count = 0;
        self.written = 0;
        self.prev_seeds.clear();
        self.inflight.clear();
        self.pool.clear();
        #[cfg(not(target_arch = "wasm32"))]
        {
            // tell ffmpeg's thread to give up (and clean up its temp files)
            if let Some(w) = self.worker.take() {
                w.cancel.store(true, Ordering::Relaxed);
            }
            self.pending = None;
            self.out_path = None;
            if let Some(f) = self.finishing.take() {
                f.cancel.store(true, Ordering::Relaxed);
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.encoder = None;
            self.palette = None;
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
    /// Queue a readback of the colour texture's raw RGBA pixels (no quantization).
    pub fn get_color_image_data(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.queue_rgba_readback(device, queue, "export readback")
    }
}

#[cfg(target_arch = "wasm32")]
impl ObamifyApp {
    pub fn get_color_image_data(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.queue_rgba_readback(device, queue, "color readback")
    }
}

impl ObamifyApp {
    fn queue_rgba_readback(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        label: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let (width, height) = self.size;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded = (width * 4).div_ceil(align) * align;
        let size_bytes = padded as u64 * height as u64;
        let readback = match self.gif_recorder.pool.pop() {
            Some(buffer) if buffer.size() == size_bytes => buffer,
            _ => device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size_bytes,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
        };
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
        });
        Ok(())
    }
}
