use crate::app::calculate::ProgressMsg;

use image::imageops;
use serde::Deserialize;
use serde::Serialize;
use uuid::Uuid;

use std::error::Error;

// pub(crate) fn save_result(
//     target: image::SourceImg,
//     base_name: String,
//     source: image::SourceImg,
//     assignments: Vec<usize>,
//     img: image::SourceImg,
// ) -> Result<String, Box<dyn Error>> {
//     let mut dir_name = base_name.clone();
//     let mut counter = 1;
//     while std::path::Path::new(&format!("./presets/{}", dir_name)).exists() {
//         dir_name = format!("{}_{}", base_name, counter);
//         counter += 1;
//     }
//     std::fs::create_dir_all(format!("./presets/{}", dir_name))?;
//     img.save(format!("./presets/{}/output.png", dir_name))?;
//     source.save(format!("./presets/{}/source.png", dir_name))?;
//     target.save(format!("./presets/{}/target.png", dir_name))?;
//     std::fs::write(
//         format!("./presets/{}/assignments.json", dir_name),
//         serialize_assignments(assignments),
//     )?;
//     Ok(dir_name)
// }

pub trait ProgressSink {
    fn send(&mut self, msg: ProgressMsg);
}
// Native-friendly adapter
impl ProgressSink for std::sync::mpsc::SyncSender<ProgressMsg> {
    fn send(&mut self, msg: ProgressMsg) {
        let _ = std::sync::mpsc::SyncSender::send(self, msg);
    }
}

// Allow using closures as progress sinks in WASM
impl<T> ProgressSink for T
where
    T: FnMut(crate::app::calculate::ProgressMsg),
{
    fn send(&mut self, msg: crate::app::calculate::ProgressMsg) {
        self(msg);
    }
}

#[allow(clippy::type_complexity)]
pub(crate) fn get_images(
    source: SourceImg,
    settings: &GenerationSettings,
) -> Result<
    (
        Vec<(u8, u8, u8)>,
        Vec<(u8, u8, u8)>,
        Vec<i64>,
        (u32, u32),
    ),
    Box<dyn Error>,
> {
    // size of the result (decided by the chosen aspect ratio); both images are cropped to it
    let (width, height) = settings.output_dims(source.dimensions());

    let source = settings.source_crop_scale.apply(&source, width, height);
    let source_pixels = source
        .pixels()
        .map(|p| (p[0], p[1], p[2]))
        .collect::<Vec<_>>();

    let (target, weights) = settings.get_target(width, height)?;
    let target_pixels = target
        .pixels()
        .map(|p| (p[0], p[1], p[2]))
        .collect::<Vec<_>>();
    assert_eq!(source_pixels.len(), target_pixels.len());
    Ok((source_pixels, target_pixels, weights, (width, height)))
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct CropScale {
    pub x: f32,     // -1: all left, 0: center, 1: all right
    pub y: f32,     // -1: all top, 0: center, 1: all bottom
    pub scale: f32, // 1: fit within frame, >1: zoom in, <1: not allowed
}

impl CropScale {
    pub fn identity() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            scale: 1.0,
        }
    }

    /// Crops `img` to the `out_w` x `out_h` aspect ratio and resizes it to exactly that size.
    ///
    /// At `scale == 1` the crop window is the largest window with the output's aspect ratio
    /// that fits inside the image; zooming shrinks that window and `x`/`y` move it around
    /// in whatever free space is left.
    pub fn apply(&self, img: &SourceImg, out_w: u32, out_h: u32) -> SourceImg {
        let (w, h) = img.dimensions();
        let (w_f, h_f) = (w as f32, h as f32);
        let out_aspect = out_w as f32 / out_h.max(1) as f32;

        let (base_w, base_h) = if w_f / h_f >= out_aspect {
            (h_f * out_aspect, h_f) // image is wider than the output: use the full height
        } else {
            (w_f, w_f / out_aspect) // image is taller than the output: use the full width
        };

        let s = self.scale.max(1.0);
        let crop_w = (base_w / s).floor().clamp(1.0, w_f);
        let crop_h = (base_h / s).floor().clamp(1.0, h_f);

        let max_x_off = (w_f - crop_w).max(0.0);
        let max_y_off = (h_f - crop_h).max(0.0);

        let xn = (self.x.clamp(-1.0, 1.0) + 1.0) * 0.5;
        let yn = (self.y.clamp(-1.0, 1.0) + 1.0) * 0.5;

        let x0 = (xn * max_x_off).floor() as u32;
        let y0 = (yn * max_y_off).floor() as u32;
        let (cw, ch) = (crop_w as u32, crop_h as u32);
        let cropped = imageops::crop_imm(img, x0, y0, cw, ch).to_image();

        if cw == out_w && ch == out_h {
            cropped
        } else {
            imageops::resize(&cropped, out_w, out_h, imageops::FilterType::Lanczos3)
        }
    }
}

/// Which image decides the shape (width : height) of the result.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum AspectMode {
    /// 1:1
    #[default]
    Square,
    /// same ratio as the source image
    Source,
    /// same ratio as the target image
    Target,
}

impl AspectMode {
    pub const ALL: [AspectMode; 3] = [AspectMode::Square, AspectMode::Source, AspectMode::Target];

    pub fn label(&self) -> &'static str {
        match self {
            AspectMode::Square => "1:1",
            AspectMode::Source => "source image",
            AspectMode::Target => "target image",
        }
    }
}

/// The longest side may be at most this many times the shortest one. Wider images are
/// cropped to this ratio (the crop sliders still pick which part is kept).
pub const MAX_ASPECT: f32 = 4.0;

/// Size of the (equal-area) result for a given ratio: it has about `sidelen * sidelen`
/// pixels whatever the ratio, so the "resolution" slider keeps costing the same.
pub fn dims_for_aspect(sidelen: u32, aspect: f32) -> (u32, u32) {
    let a = if aspect.is_finite() && aspect > 0.0 {
        aspect.clamp(1.0 / MAX_ASPECT, MAX_ASPECT)
    } else {
        1.0
    };
    let side = sidelen as f32;
    let w = (side * a.sqrt()).round().max(1.0) as u32;
    let h = (side / a.sqrt()).round().max(1.0) as u32;
    (w, h)
}

/// Fits `width` x `height` inside a `max_side` x `max_side` box, keeping the ratio.
pub fn fit_dims(width: u32, height: u32, max_side: u32) -> (u32, u32) {
    let longest = width.max(height).max(1) as f32;
    let scale = max_side as f32 / longest;
    (
        ((width as f32 * scale).round() as u32).max(1),
        ((height as f32 * scale).round() as u32).max(1),
    )
}

/// Size of the image that is used when no custom target is chosen (`target256.png`).
pub const DEFAULT_TARGET_DIMS: (u32, u32) = (256, 256);

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum Algorithm {
    Optimal,
    Genetic,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct GenerationSettings {
    pub id: Uuid,
    pub name: String,

    pub proximity_importance: i64,
    pub algorithm: Algorithm,

    /// Resolution: the result has about `sidelen * sidelen` pixels (see `aspect` for its shape)
    pub sidelen: u32,
    /// Which image decides the aspect ratio of the result
    #[serde(default)]
    pub aspect: AspectMode,
    custom_target: Option<(u32, u32, Vec<u8>)>,
    pub target_crop_scale: CropScale,
    pub source_crop_scale: CropScale,
}

pub type SourceImg = image::RgbImage;

impl GenerationSettings {
    pub fn default(id: Uuid, name: String) -> Self {
        Self {
            name,
            proximity_importance: 13, // 20
            algorithm: Algorithm::Genetic,
            id,
            sidelen: 128,
            aspect: AspectMode::Square,
            custom_target: None,
            target_crop_scale: CropScale::identity(),
            source_crop_scale: CropScale::identity(),
        }
    }

    /// Target image and its weights, cropped to `width` x `height`.
    pub fn get_target(
        &self,
        width: u32,
        height: u32,
    ) -> Result<(SourceImg, Vec<i64>), Box<dyn std::error::Error>> {
        let target = self.get_raw_target();
        let target = self.target_crop_scale.apply(&target, width, height);
        let weights = if self.custom_target.is_some() {
            vec![255; (width * height) as usize] // uniform weights
        } else {
            let target_weights =
                image::load_from_memory(include_bytes!("weights256.png"))?.to_rgb8();
            let target_weights = self
                .target_crop_scale
                .apply(&target_weights, width, height);
            load_weights(target_weights)
        };

        Ok((target, weights))
    }

    /// Size of the uncropped target image (cheap: nothing is decoded or copied).
    pub fn raw_target_dims(&self) -> (u32, u32) {
        match &self.custom_target {
            Some((w, h, _)) => (*w, *h),
            None => DEFAULT_TARGET_DIMS,
        }
    }

    /// Width : height of the result for the chosen `aspect` mode.
    pub fn aspect_ratio(&self, source_dims: (u32, u32)) -> f32 {
        let ratio = |(w, h): (u32, u32)| w as f32 / h.max(1) as f32;
        match self.aspect {
            AspectMode::Square => 1.0,
            AspectMode::Source => ratio(source_dims),
            AspectMode::Target => ratio(self.raw_target_dims()),
        }
    }

    /// Width and height (in pixels) of the result, given the size of the source image.
    pub fn output_dims(&self, source_dims: (u32, u32)) -> (u32, u32) {
        dims_for_aspect(self.sidelen, self.aspect_ratio(source_dims))
    }

    pub(crate) fn get_raw_target(&self) -> SourceImg {
        if let Some((w, h, data)) = &self.custom_target {
            image::ImageBuffer::from_vec(*w, *h, data.clone()).unwrap()
        } else {
            image::load_from_memory(include_bytes!("target256.png"))
                .unwrap()
                .to_rgb8()
        }
    }

    pub(crate) fn set_raw_target(&mut self, img: SourceImg) {
        let (w, h) = img.dimensions();
        let data = img.into_raw();
        self.custom_target = Some((w, h, data));
    }

    pub fn clone_with_new_id(&self) -> Self {
        let mut new = self.clone();
        new.id = Uuid::new_v4();

        new.name = if let Some(v_pos) = self.name.rfind(" v") {
            let potential_version = &self.name[v_pos + 2..];
            if let Ok(version) = potential_version.parse::<u32>() {
                let base_name = &self.name[..v_pos];
                format!("{} v{}", base_name, version + 1)
            } else {
                format!("{} v2", self.name)
            }
        } else {
            format!("{} v2", self.name)
        };

        new
    }
}

pub fn load_weights(source: SourceImg) -> Vec<i64> {
    let (width, height) = source.dimensions();
    let mut weights = vec![0; (width * height) as usize];
    for (x, y, pixel) in source.enumerate_pixels() {
        let weight = pixel[0] as i64;
        weights[(y * width + x) as usize] = weight;
    }
    weights
}
