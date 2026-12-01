#[cfg(not(target_arch = "wasm32"))]
use super::DRAWING_ALPHA;

use super::GuiMode;
use super::ObamifyApp;
use super::theme;
use crate::app::DEFAULT_RESOLUTION;
use crate::app::calculate;
use crate::app::calculate::ProgressMsg;
use crate::app::calculate::util::AspectMode;
use crate::app::calculate::util::CropScale;
use crate::app::calculate::util::GenerationSettings;
use crate::app::calculate::util::SourceImg;
use crate::app::calculate::util::fit_dims;
use crate::app::gif_recorder::CAPTURES_PER_TICK;
use crate::app::gif_recorder::GifStatus;
use crate::app::morph_sim::Draw;
#[cfg(not(target_arch = "wasm32"))]
use crate::app::gif_recorder::{FileType, GIF_RESOLUTIONS, MAX_COMPRESSION, SizePreset};
use crate::app::preset::Preset;
use crate::app::preset::UnprocessedPreset;
use eframe::App;
use eframe::Frame;
use egui::Color32;
use egui::Modal;
use egui::TextureHandle;
use egui::Window;
use image::buffer::ConvertBuffer;
use image::imageops;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use uuid::Uuid;

// #[cfg(not(target_arch = "wasm32"))]
// use std::thread as wasm_thread;

#[derive(Default)]
struct GuiImageCache {
    source_preview: Option<egui::TextureHandle>,
    target_preview: Option<egui::TextureHandle>,
    overlap_preview: Option<egui::TextureHandle>,
}

pub(crate) struct GuiState {
    #[cfg(not(target_arch = "wasm32"))]
    pub last_mouse_pos: Option<(f32, f32)>,
    #[cfg(not(target_arch = "wasm32"))]
    pub drawing_color: [f32; 4],
    mode: GuiMode,
    pub animate: bool,
    //pub fps_text: String,
    show_progress_modal: Option<Uuid>,
    last_progress: f32,
    process_cancelled: Arc<AtomicBool>,
    //pub currently_processing: Option<Preset>,
    pub presets: Vec<Preset>,
    //pub current_settings: GenerationSettings,
    configuring_generation: Option<(SourceImg, GenerationSettings, GuiImageCache)>,
    saved_config: Option<(SourceImg, GenerationSettings)>,
    pub current_preset: usize,
    error_message: Option<String>,

    has_obamified_once: bool,

    /// text typed in the library search box
    filter: String,
    /// is the timing pop-over open?
    timing_open: bool,
    /// web: is the gif export pop-over open?
    export_open: bool,
    /// phone layout: is the library drawer open?
    library_open: bool,
    /// "clear saved presets" is waiting for a yes / no
    confirm_clear: Option<ClearInfo>,
    /// open tab of the drawer under the action bar (0 timing, 1 web gif export)
    detail_tab: Option<u8>,
    /// small textures for the library list, one per preset (rebuilt when the list changes)
    thumbs: Vec<Option<TextureHandle>>,
}

/// What "clear saved presets" is about to do.
#[derive(Clone, Copy)]
struct ClearInfo {
    remove: usize,
    restore: usize,
}

impl GuiState {
    pub fn default(
        presets: Vec<Preset>,
        current_preset: usize,
        has_obamified_once: bool,
    ) -> GuiState {
        GuiState {
            animate: true,
            //fps_text: String::new(),
            presets,
            mode: GuiMode::Transform,
            show_progress_modal: None,
            last_progress: 0.0,
            process_cancelled: Arc::new(AtomicBool::new(false)),
            #[cfg(not(target_arch = "wasm32"))]
            last_mouse_pos: None,
            #[cfg(not(target_arch = "wasm32"))]
            drawing_color: [0.0, 0.0, 0.0, DRAWING_ALPHA],
            //currently_processing: None,
            //current_settings: GenerationSettings::default(),
            configuring_generation: None,
            saved_config: None,
            current_preset,
            error_message: None,
            has_obamified_once,
            filter: String::new(),
            timing_open: false,
            export_open: false,
            library_open: false,
            confirm_clear: None,
            thumbs: Vec::new(),
            detail_tab: Some(0),
        }
    }

    fn show_progress_modal(&mut self, id: Uuid) {
        self.show_progress_modal = Some(id);
        #[cfg(target_arch = "wasm32")]
        hide_icons();
    }

    fn hide_progress_modal(&mut self) {
        self.show_progress_modal = None;
        #[cfg(target_arch = "wasm32")]
        show_icons();
    }

    /// Texture for the library thumbnail of preset `i` (made on first use).
    fn thumb(&mut self, ctx: &egui::Context, i: usize) -> Option<egui::TextureId> {
        if self.thumbs.len() != self.presets.len() {
            self.thumbs.clear();
            self.thumbs.resize_with(self.presets.len(), || None);
        }
        if self.thumbs[i].is_none() {
            let p = &self.presets[i].inner;
            if let Some(img) = image::RgbImage::from_raw(p.width, p.height, p.source_img.clone()) {
                let (tw, th) = fit_dims(p.width, p.height, 160);
                let small = imageops::thumbnail(&img, tw, th);
                let color =
                    egui::ColorImage::from_rgb([tw as usize, th as usize], small.as_raw());
                self.thumbs[i] = Some(ctx.load_texture(
                    format!("preset_thumb_{i}"),
                    color,
                    egui::TextureOptions::LINEAR,
                ));
            }
        }
        self.thumbs[i].as_ref().map(|t| t.id())
    }

    fn show_error(&mut self, msg: String) {
        self.error_message = Some(msg);
    }

    fn hide_error(&mut self) {
        self.error_message = None;
    }
}

#[cfg(target_arch = "wasm32")]
fn show_icons() {
    use wasm_bindgen::JsCast;
    // show .bottom-left-icons class after processing
    if let Some(document) = web_sys::window().and_then(|w| w.document()) {
        if let Some(icons) = document.query_selector(".bottom-left-icons").ok().flatten() {
            let _ = icons
                .dyn_ref::<web_sys::HtmlElement>()
                .map(|e| e.style().set_property("display", "flex"));
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn hide_icons() {
    use wasm_bindgen::JsCast;
    // hide .bottom-left-icons class while processing
    if let Some(document) = web_sys::window().and_then(|w| w.document()) {
        if let Some(icons) = document.query_selector(".bottom-left-icons").ok().flatten() {
            let _ = icons
                .dyn_ref::<web_sys::HtmlElement>()
                .map(|e| e.style().set_property("display", "none"));
        }
    }
}

impl App for ObamifyApp {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, "presets", &self.gui.presets);
        eframe::set_value(storage, "has_obamified_once", &self.gui.has_obamified_once);
        eframe::set_value(storage, "morph_options", &self.gif_recorder.options);
    }
    fn update(&mut self, ctx: &egui::Context, frame: &mut Frame) {
        let Some(rs) = frame.wgpu_render_state() else {
            return;
        };

        let device = &rs.device;
        // Resize handling (match the egui "central panel" size)
        //let available = ctx.available_rect();
        // let target_size = (
        //     available.width().max(1.0) as u32,
        //     available.height().max(1.0) as u32,
        // );
        // if target_size != self.size {
        //     self.resize(rs, target_size);
        // }

        // Ensure texture is registered exactly once per allocation
        self.ensure_registered_texture(
            rs,
            if self.size.0.max(self.size.1) < 512 {
                wgpu::FilterMode::Nearest
            } else {
                wgpu::FilterMode::Linear
            },
        );

        #[cfg(target_arch = "wasm32")]
        self.ensure_worker(ctx);

        // Run GPU pipeline
        if let Some(img) = &self.preview_image {
            // show image
            let img = if img.width() != self.size.0 || img.height() != self.size.1 {
                &image::imageops::resize(
                    img,
                    self.size.0,
                    self.size.1,
                    image::imageops::FilterType::Nearest,
                )
            } else {
                img
            };
            let rgba: image::ImageBuffer<image::Rgba<u8>, Vec<u8>> = img.convert();
            let rgba = rgba.into_raw();
            rs.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.color_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * self.size.0),
                    rows_per_image: Some(self.size.1),
                },
                wgpu::Extent3d {
                    width: self.size.0,
                    height: self.size.1,
                    depth_or_array_layers: 1,
                },
            );
        } else {
            self.run_gpu(rs);

            if self.gui.animate {
                // Which positions get uploaded this frame. While an export is running and
                // no new frame was computed, the texture already holds the right ones.
                let mut draw = if self.gif_recorder.is_recording() && self.gif_recorder.frame_count > 0
                {
                    Draw::Idle
                } else {
                    Draw::Seeds
                };
                if self.gif_recorder.is_recording() {
                    // 1. hand finished GPU readbacks to the encoder
                    if let Err(e) = self.gif_recorder.pump() {
                        self.gif_recorder.status = GifStatus::Error(e.to_string());
                        self.gui.animate = false;
                    } else if self.gif_recorder.is_done() {
                        // 2. all frames written -> save
                        if !self
                            .gif_recorder
                            .finish(self.gif_recorder.get_name(self.sim.name(), self.reverse))
                        {
                            // save dialog cancelled
                            self.stop_recording_gif(device, &rs.queue);
                        }
                        self.gui.animate = false;
                    } else if self.gif_recorder.wants_capture() && self.ensure_bake(self.reverse) {
                        // 3. the morph is baked: capture the frame just rendered, then move to
                        // the position of the next one. Up to CAPTURES_PER_TICK frames per UI
                        // tick, so an export is not limited to one frame per monitor refresh.
                        // (While the bake is still running the first frame stays on screen.)
                        let mut captured = 0;
                        loop {
                            match self.get_color_image_data(device, &rs.queue) {
                                Ok(()) => {
                                    self.gif_recorder.frame_count += 1;
                                    captured += 1;
                                    // The export reads the very same bake the preview plays, so
                                    // it matches the preview exactly and costs no simulation.
                                    let pos = self
                                        .gif_recorder
                                        .step_position(self.gif_recorder.frame_count);
                                    if self.sample_bake(self.reverse, pos) {
                                        draw = Draw::Blend;
                                    }
                                }
                                Err(e) => {
                                    self.gif_recorder.status = GifStatus::Error(e.to_string());
                                    self.gui.animate = false;
                                    break;
                                }
                            }
                            if captured >= CAPTURES_PER_TICK || !self.gif_recorder.wants_capture() {
                                break;
                            }
                            // render the positions just computed, so the next capture sees them
                            self.update_seed_texture_data(&rs.queue, &self.render_seeds);
                            self.run_gpu(rs);
                        }
                    }
                } else if matches!(self.gui.mode, GuiMode::Transform) {
                    // live preview: plays the baked morph, paced by real time so "morph
                    // length" is exactly how long it takes
                    let dt = ctx.input(|i| i.unstable_dt);
                    draw = self.advance_morph(dt);
                } else {
                    self.sim.update(&mut self.seeds, self.size);
                }
                // Positions reach the shaders through the seed texture (also what WebGL needs)
                match draw {
                    Draw::Idle => {}
                    Draw::Seeds => self.update_seed_texture_data(&rs.queue, &self.seeds),
                    Draw::Blend => self.update_seed_texture_data(&rs.queue, &self.render_seeds),
                }
            }
        }

        // let dt = self.prev_frame_time.elapsed();
        // self.prev_frame_time = std::time::Instant::now();
        // self.gui.fps_text = format!(
        //     "{:5.2} ms/frame (~{:06.0} FPS)",
        //     dt.as_secs_f64() * 1000.0,
        //     1.0 / dt.as_secs_f64()
        // );

        let screen_rect = ctx.available_rect();
        let screen_width = screen_rect.width();
        let is_landscape = screen_width > screen_rect.height();
        let mobile_layout = screen_width < 750.0;

        // the web build keeps its bigger UI in landscape; on the desktop the OS scale is enough
        #[cfg(target_arch = "wasm32")]
        ctx.set_zoom_factor(if is_landscape { 1.4_f32 } else { 1.0_f32 });
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = is_landscape;
            ctx.set_zoom_factor(1.0);
        }

        #[cfg(not(target_arch = "wasm32"))]
        let in_draw = matches!(self.gui.mode, GuiMode::Draw);
        #[cfg(target_arch = "wasm32")]
        let in_draw = false;

        // ---- top bar: name + view switch ----
        egui::TopBottomPanel::top("top")
            .exact_height(52.0)
            .frame(
                egui::Frame::new()
                    .fill(theme::BG_PANEL)
                    .inner_margin(egui::Margin::symmetric(16, 0)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    if mobile_layout && !in_draw {
                        if theme::icon_button(ui, theme::Icon::Menu, 32.0)
                            .on_hover_text("presets")
                            .clicked()
                        {
                            self.gui.library_open = !self.gui.library_open;
                        }
                    }
                    let (dot, _) =
                        ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot.center(), 5.0, theme::ACCENT);
                    ui.label(
                        egui::RichText::new("obamify")
                            .size(18.0)
                            .strong()
                            .color(theme::TEXT_BRIGHT),
                    );
                    ui.add_space(14.0);

                    let active = if in_draw { 1 } else { 0 };
                    if let Some(i) = theme::segmented(ui, &["Transform", "Draw"], active) {
                        if i == 0 && in_draw {
                            self.gui.mode = GuiMode::Transform;
                            self.change_sim(device, &rs.queue, self.gui.presets[0].clone(), 0);
                        } else if i == 1 && !in_draw {
                            #[cfg(not(target_arch = "wasm32"))]
                            {
                                self.gui.mode = GuiMode::Draw;
                                self.init_canvas(device, &rs.queue);
                            }

                            #[cfg(target_arch = "wasm32")]
                            {
                                web_sys::window()
                                    .unwrap()
                                    .alert_with_message(
                                        "drawing mode not available on the web version :(",
                                    )
                                    .ok();
                            }
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        #[cfg(not(target_arch = "wasm32"))]
                        if in_draw {
                            if theme::button(
                                ui,
                                "Reset canvas",
                                theme::Kind::Ghost,
                                None,
                                false,
                                true,
                            )
                            .clicked()
                            {
                                self.init_canvas(device, &rs.queue);
                            }

                            while let Some(msg) = self.get_latest_msg() {
                                match msg {
                                    ProgressMsg::UpdatePreview {
                                        width,
                                        height,
                                        data,
                                    } => {
                                        let image =
                                            image::ImageBuffer::from_vec(width, height, data);
                                        self.preview_image = image;
                                    }
                                    ProgressMsg::Cancelled => {
                                        self.gui.process_cancelled.store(false, Ordering::Relaxed);
                                        self.preview_image = None;

                                        ui.close();
                                    }
                                    ProgressMsg::UpdateAssignments(assignments) => {
                                        self.sim.set_assignments(assignments, self.size)
                                    }
                                    ProgressMsg::Progress(_) => todo!(),
                                    ProgressMsg::Done(_) => todo!(),
                                    ProgressMsg::Error(_) => todo!(),
                                }
                            }
                        }
                        let _ = ui;
                    });
                });
            });

        if !in_draw {
            // space stops / resumes (not while typing or while a dialog is open)
            if self.gui.configuring_generation.is_none()
                && self.gui.confirm_clear.is_none()
                && self.gif_recorder.not_recording()
                && !ctx.wants_keyboard_input()
                && ctx.input(|i| i.key_pressed(egui::Key::Space))
            {
                self.toggle_playback();
            }

            // ---- playback dock: play, reverse, timeline, timing, export ----
            egui::TopBottomPanel::bottom("dock")
                .exact_height(if mobile_layout { 60.0 } else { 68.0 })
                .frame(
                    egui::Frame::new()
                        .fill(theme::BG_PANEL)
                        .inner_margin(egui::Margin::symmetric(16, 0)),
                )
                .show(ctx, |ui| {
                    self.dock_ui(ui, mobile_layout);
                });

            // ---- presets ----
            if mobile_layout {
                if self.gui.library_open {
                    egui::SidePanel::left("library")
                        .resizable(false)
                        .exact_width(screen_width.min(300.0))
                        .frame(
                            egui::Frame::new()
                                .fill(theme::BG_SIDEBAR)
                                .inner_margin(egui::Margin::same(14)),
                        )
                        .show(ctx, |ui| {
                            if self.library_ui(ui, device, &rs.queue) {
                                self.gui.library_open = false;
                            }
                        });
                }
            } else {
                egui::SidePanel::left("library")
                    .resizable(false)
                    .exact_width(280.0)
                    .frame(
                        egui::Frame::new()
                            .fill(theme::BG_SIDEBAR)
                            .inner_margin(egui::Margin::same(14)),
                    )
                    .show(ctx, |ui| {
                        self.library_ui(ui, device, &rs.queue);
                    });
            }

            // ---- timing pop-over (morph length, easing, delays) ----
            if self.gui.timing_open {
                let mut close = false;
                let mut replay = false;
                let playhead = Some(self.playhead_secs());
                let editable = self.gif_recorder.not_recording();
                Window::new("timing")
                    .title_bar(false)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::RIGHT_BOTTOM, [-16.0, -80.0])
                    .show(ctx, |ui| {
                        ui.set_width((screen_width - 80.0).clamp(220.0, 320.0));
                        ui.horizontal(|ui| {
                            theme::caption(ui, "timing");
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if theme::icon_button(ui, theme::Icon::Cross, 24.0).clicked()
                                    {
                                        close = true;
                                    }
                                },
                            );
                        });
                        // the timing is fixed while an export is running
                        ui.add_enabled_ui(editable, |ui| {
                            ui.spacing_mut().slider_width = (ui.available_width() - 130.0).max(60.0);
                            replay = crate::app::morph_options::ui(
                                ui,
                                &mut self.gif_recorder.options,
                                &mut self.gif_recorder.morph_secs,
                                playhead,
                            )
                            .replay;
                        });
                    });
                if close {
                    self.gui.timing_open = false;
                }
                // the new timing plays right away, so its effect is visible in the app
                if replay && editable {
                    self.gui.animate = true;
                    self.restart_morph();
                }
            }

            // ---- web: gif export pop-over ----
            #[cfg(target_arch = "wasm32")]
            if self.gui.export_open {
                let mut close = false;
                Window::new("export gif")
                    .title_bar(false)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::RIGHT_BOTTOM, [-16.0, -80.0])
                    .show(ctx, |ui| {
                        ui.set_width((screen_width - 80.0).clamp(220.0, 300.0));
                        ui.horizontal(|ui| {
                            theme::caption(ui, "export gif");
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if theme::icon_button(ui, theme::Icon::Cross, 24.0).clicked()
                                    {
                                        close = true;
                                    }
                                },
                            );
                        });
                        ui.spacing_mut().slider_width = (ui.available_width() - 130.0).max(60.0);
                        ui.add(
                            egui::Slider::new(&mut self.gif_recorder.gif_compression, 0.0..=1.0)
                                .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                                .text("compression"),
                        );
                        egui::ComboBox::from_label("gif size")
                            .selected_text(format!("{} px", self.gif_recorder.resolution))
                            .show_ui(ui, |ui| {
                                for r in [512u32, DEFAULT_RESOLUTION] {
                                    ui.selectable_value(
                                        &mut self.gif_recorder.resolution,
                                        r,
                                        format!("{r} px"),
                                    );
                                }
                            });
                        if theme::button(
                            ui,
                            if self.reverse { "Save reverse gif" } else { "Save gif" },
                            theme::Kind::Primary,
                            Some(theme::Icon::Export),
                            true,
                            true,
                        )
                        .clicked()
                        {
                            self.gif_recorder.status = GifStatus::Recording;
                            // the gif has the same shape as the image
                            let gif_size =
                                self.canvas_for_current_preset(self.gif_recorder.resolution);
                            if let Err(err) = self
                                .gif_recorder
                                .init_encoder(self.colors.read().unwrap().as_ref(), gif_size)
                            {
                                self.gif_recorder.status = GifStatus::Error(err.to_string());
                            } else {
                                self.resize_textures(device, gif_size, false);
                                self.reset_sim(device, &rs.queue);
                                self.gui.animate = true;
                                close = true;
                            }
                        }
                    });
                if close {
                    self.gui.export_open = false;
                }
            }
        }

        // ---- "clear saved presets" confirmation ----
        if let Some(info) = self.gui.confirm_clear {
            let mut confirm = false;
            let mut cancel = false;
            let nothing = info.remove == 0 && info.restore == 0;
            Modal::new("confirm_clear_presets".into()).show(ctx, |ui| {
                ui.set_width((screen_width * 0.9 - 40.0).clamp(200.0, 360.0));
                ui.label(
                    egui::RichText::new("Clear saved presets")
                        .size(15.0)
                        .strong()
                        .color(theme::TEXT_BRIGHT),
                );
                ui.add_space(4.0);
                let text = if nothing {
                    "Nothing to clear: the library already matches the built-in presets."
                        .to_owned()
                } else {
                    let mut parts = Vec::new();
                    if info.remove > 0 {
                        parts.push(format!(
                            "delete {} saved preset{}",
                            info.remove,
                            if info.remove == 1 { "" } else { "s" }
                        ));
                    }
                    if info.restore > 0 {
                        parts.push(format!(
                            "bring back {} built-in preset{}",
                            info.restore,
                            if info.restore == 1 { "" } else { "s" }
                        ));
                    }
                    format!(
                        "This will {}. It can't be undone.",
                        parts.join(" and ")
                    )
                };
                ui.label(egui::RichText::new(text).color(theme::TEXT));
                ui.add_space(10.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 36.0),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                    if nothing {
                        if theme::button(ui, "OK", theme::Kind::Ghost, None, false, true).clicked()
                        {
                            cancel = true;
                        }
                    } else {
                        if theme::button(
                            ui,
                            "Clear presets",
                            theme::Kind::Danger,
                            Some(theme::Icon::Trash),
                            false,
                            true,
                        )
                        .clicked()
                        {
                            confirm = true;
                        }
                        if theme::button(ui, "Cancel", theme::Kind::Ghost, None, false, true)
                            .clicked()
                        {
                            cancel = true;
                        }
                    }
                    },
                );
            });
            if confirm {
                self.clear_saved_presets(device, &rs.queue);
                self.gui.confirm_clear = None;
            } else if cancel {
                self.gui.confirm_clear = None;
            }
        }

        // ---- new transformation dialog ----
        if self.gui.configuring_generation.is_some() {
            let mut change_source = false;
            let mut change_target = false;
            let mut start = false;
            let mut cancel = false;
            let modal_w = (screen_width - 80.0).clamp(260.0, 560.0);
            let scroll_h = (screen_rect.height() * 0.88 - 160.0).max(160.0);

            Modal::new("new_preset_modal".into()).show(ctx, |ui| {
                ui.set_width(modal_w);
                ui.label(
                    egui::RichText::new("New transformation")
                        .size(18.0)
                        .strong()
                        .color(theme::TEXT_BRIGHT),
                );
                ui.label(
                    egui::RichText::new(
                        "Crop both images. Tip: if both are faces, make the eyes overlap.",
                    )
                    .small()
                    .color(theme::TEXT_DIM),
                );
                ui.add_space(4.0);

                egui::ScrollArea::vertical()
                    .max_height(scroll_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if let Some((source_img, settings, cache)) =
                            self.gui.configuring_generation.as_mut()
                        {
                            theme::caption(ui, "name");
                            ui.add(
                                egui::TextEdit::singleline(&mut settings.name)
                                    .desired_width(f32::INFINITY),
                            );
                            ui.add_space(6.0);

                            theme::caption(ui, "result shape");
                            ui.horizontal_wrapped(|ui| {
                                for mode in AspectMode::ALL {
                                    let selected = settings.aspect == mode;
                                    let resp = ui
                                        .add(egui::Button::selectable(selected, mode.label()))
                                        .on_hover_text(match mode {
                                            AspectMode::Square => "square result (1:1)",
                                            AspectMode::Source => {
                                                "result has the same width : height \
                                                 ratio as the source image"
                                            }
                                            AspectMode::Target => {
                                                "result has the same width : height \
                                                 ratio as the target image"
                                            }
                                        });
                                    if resp.clicked() && !selected {
                                        settings.aspect = mode;
                                        // every preview depends on the shape
                                        *cache = GuiImageCache::default();
                                    }
                                }
                            });
                            let (out_w, out_h) = settings.output_dims(source_img.dimensions());
                            ui.label(
                                egui::RichText::new(format!("result: {out_w} × {out_h} px"))
                                    .small()
                                    .color(theme::TEXT_DIM),
                            );
                            ui.add_space(8.0);

                            // previews have the shape of the result
                            let crop_dims = fit_dims(out_w, out_h, 128);
                            let overlap_dims = fit_dims(out_w, out_h, 64);

                            ui.columns(2, |cols| {
                                change_source = image_crop_gui(
                                    "source",
                                    &mut cols[0],
                                    source_img,
                                    &mut settings.source_crop_scale,
                                    &mut cache.source_preview,
                                    crop_dims,
                                );
                                change_target = image_crop_gui(
                                    "target",
                                    &mut cols[1],
                                    &settings.get_raw_target(),
                                    &mut settings.target_crop_scale,
                                    &mut cache.target_preview,
                                    crop_dims,
                                );
                            });

                            ui.add_space(8.0);
                            theme::caption(ui, "overlap");
                            ui.vertical_centered(|ui| {
                                image_overlap_preview(
                                    "overlap preview",
                                    ui,
                                    settings,
                                    cache,
                                    source_img,
                                    &settings.get_raw_target(),
                                    0.5,
                                    overlap_dims,
                                );
                            });

                            ui.add_space(6.0);
                            theme::section(ui, "advanced settings", false, |ui| {
                                ui.spacing_mut().slider_width =
                                    (ui.available_width() - 170.0).max(80.0);
                                ui.add(
                                    egui::Slider::new(&mut settings.sidelen, 64..=1024)
                                        .text("resolution"),
                                )
                                .on_hover_text(
                                    "the result has about resolution × resolution \
                                     pixels, whatever its shape",
                                );
                                ui.add(
                                    egui::Slider::new(&mut settings.proximity_importance, 0..=50)
                                        .text("proximity importance"),
                                );

                                let algorithm = match settings.algorithm {
                                    calculate::util::Algorithm::Optimal => "optimal algorithm",
                                    calculate::util::Algorithm::Genetic => "fast algorithm",
                                };
                                egui::ComboBox::from_id_salt("algorithm_select")
                                    .selected_text(algorithm)
                                    .show_ui(ui, |ui| {
                                        if ui
                                            .selectable_label(
                                                matches!(
                                                    settings.algorithm,
                                                    calculate::util::Algorithm::Optimal
                                                ),
                                                "optimal algorithm",
                                            )
                                            .clicked()
                                        {
                                            settings.algorithm =
                                                calculate::util::Algorithm::Optimal;
                                        }
                                        if ui
                                            .selectable_label(
                                                matches!(
                                                    settings.algorithm,
                                                    calculate::util::Algorithm::Genetic
                                                ),
                                                "fast algorithm",
                                            )
                                            .clicked()
                                        {
                                            settings.algorithm =
                                                calculate::util::Algorithm::Genetic;
                                        }
                                    });
                            });
                        }
                    });

                ui.add_space(8.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 40.0),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        if theme::button(
                            ui,
                            "Start",
                            theme::Kind::Primary,
                            Some(theme::Icon::Play),
                            false,
                            true,
                        )
                        .clicked()
                        {
                            start = true;
                        }
                        if theme::button(ui, "Cancel", theme::Kind::Ghost, None, false, true)
                            .clicked()
                        {
                            cancel = true;
                        }
                    },
                );
            });

            if change_source {
                prompt_image(
                    "choose image to obamify",
                    self,
                    |_, mut img: SourceImg, app: &mut ObamifyApp| {
                        img = ensure_reasonable_size(img);
                        if let Some((src, _, cache)) = &mut app.gui.configuring_generation {
                            *src = img;
                            *cache = GuiImageCache::default();
                        }
                    },
                );
            } else if change_target {
                prompt_image(
                    "choose custom target image",
                    self,
                    |_, mut img: SourceImg, app: &mut ObamifyApp| {
                        img = ensure_reasonable_size(img);
                        if let Some((_, settings, cache)) = &mut app.gui.configuring_generation {
                            settings.set_raw_target(img);
                            *cache = GuiImageCache::default();
                        }
                    },
                );
            }

            if cancel {
                self.gui.configuring_generation = None;
                #[cfg(target_arch = "wasm32")]
                show_icons();
            } else if start {
                self.start_generation(device);
            }
        }

        if let Some(progress_id) = self.gui.show_progress_modal {
            Window::new(progress_id.to_string())
                .title_bar(false)
                .collapsible(false)
                .movable(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_BOTTOM, (0.0, 0.0))
                .show(ctx, |ui| {
                    let processing_label_message = "processing...";
                    ui.vertical(|ui| {
                        ui.set_min_width(ui.available_width().min(400.0));
                        while let Some(msg) = self.get_latest_msg() {
                            match msg {
                                ProgressMsg::Done(new_preset) => {
                                    self.preview_image = None;
                                    self.resize_textures(
                                        device,
                                        fit_dims(
                                            new_preset.inner.width,
                                            new_preset.inner.height,
                                            DEFAULT_RESOLUTION,
                                        ),
                                        false,
                                    );
                                    //self.gui.presets = get_presets();
                                    self.gui.presets.push(new_preset.clone());
                                    self.change_sim(
                                        device,
                                        &rs.queue,
                                        new_preset,
                                        self.gui.presets.len() - 1,
                                    );
                                    self.gui.animate = true;
                                    self.gui.has_obamified_once = true;
                                    self.gui.hide_progress_modal();
                                    ui.close();
                                    break;
                                }
                                ProgressMsg::Progress(p) => {
                                    self.gui.last_progress = p;
                                }
                                ProgressMsg::Error(err) => {
                                    ui.label(format!("error: {}", err));
                                    if ui.button("close").clicked() {
                                        ui.close();
                                    }
                                }
                                ProgressMsg::UpdatePreview {
                                    width,
                                    height,
                                    data,
                                } => {
                                    let image = image::ImageBuffer::from_vec(width, height, data);
                                    self.preview_image = image;
                                }
                                ProgressMsg::Cancelled => {
                                    self.preview_image = None;
                                    self.resize_to_current_preset(device, DEFAULT_RESOLUTION);
                                    self.gui.hide_progress_modal();
                                    ui.close();
                                }
                                ProgressMsg::UpdateAssignments(assignments) => {
                                    self.sim.set_assignments(assignments, self.size)
                                }
                            }
                        }

                        if self.gui.process_cancelled.load(Ordering::Relaxed) {
                            ui.label("cancelling...");
                        } else if self.gui.last_progress == 0.0 {
                            ui.label("preparing...");
                        } else {
                            ui.label(processing_label_message);
                        }
                        let mode = crate::app::calculate::get_mode();
                        if !mode.is_empty() {
                            ui.label(mode);
                        }
                        ui.add(egui::ProgressBar::new(self.gui.last_progress).show_percentage());

                        ui.horizontal(|ui| {
                            if ui.button("cancel").clicked() {
                                #[cfg(target_arch = "wasm32")]
                                {
                                    if let Some(w) = &self.worker {
                                        w.terminate();
                                    }
                                    self.worker = None;
                                    self.preview_image = None;
                                    self.resize_to_current_preset(device, DEFAULT_RESOLUTION);
                                    self.gui.hide_progress_modal();
                                    ui.close();
                                }
                                self.gui.process_cancelled.store(true, Ordering::Relaxed);
                                self.gui.last_progress = 0.0;
                            }
                        })
                    });
                });
        } else if !self.gif_recorder.not_recording() {
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.gif_recorder.poll_finish();
                if matches!(self.gif_recorder.status, GifStatus::Finishing) {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                }
            }
            Modal::new(format!("recording_progress_{}", self.gif_recorder.id).into()).show(
                ctx,
                |ui| {
                    match self.gif_recorder.status.clone() {
                        GifStatus::Recording => {
                            let (done, total) = self.gif_recorder.progress();
                            if let Some(p) = self.bake_progress() {
                                ui.label(format!("baking animation... {:.0}%", p * 100.0));
                            }
                            ui.label(format!("recording... {done}/{total} frames"));
                            ui.add(
                                egui::ProgressBar::new(done as f32 / total.max(1) as f32)
                                    .show_percentage(),
                            );
                            if ui.button("cancel").clicked() {
                                self.stop_recording_gif(device, &rs.queue);
                                self.gui.animate = false;
                            }
                        }

                        #[cfg(not(target_arch = "wasm32"))]
                        GifStatus::Finishing => {
                            ui.label(self.gif_recorder.finishing_text());
                            ui.spinner();
                            if ui.button("cancel").clicked() {
                                self.stop_recording_gif(device, &rs.queue);
                            }
                        }

                        GifStatus::Error(err) => {
                            ui.label(format!("Error: {}", err));
                            ui.horizontal(|ui| {
                                if ui.button("close").clicked() {
                                    self.stop_recording_gif(device, &rs.queue);
                                }
                            });
                        }
                        #[cfg(not(target_arch = "wasm32"))]
                        GifStatus::Complete(path) => {
                            ui.label("saved!");
                            ui.horizontal(|ui| {
                                if ui.button("open file").clicked() {
                                    opener::reveal(path).ok();
                                }
                                if ui.button("close").clicked() {
                                    self.stop_recording_gif(device, &rs.queue);
                                }
                            });
                        }
                        #[cfg(target_arch = "wasm32")]
                        GifStatus::Complete => {
                            // save opens dialog automatically
                            self.stop_recording_gif(device, &rs.queue);
                        }
                        GifStatus::None => unreachable!(),
                    }
                },
            );
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.gif_recorder.export_dialog_open && self.gif_recorder.not_recording() {
            let ffmpeg_ok = self.gif_recorder.ffmpeg_ok();
            let mut start = false;
            let mut close = false;
            let (out_w, out_h) =
                self.canvas_for_current_preset(self.gif_recorder.export_resolution());
            let summary = format!(
                "{out_w}x{out_h} px, {} frames. {}",
                self.gif_recorder.target_frames(),
                self.gif_recorder.describe_export()
            );
            Modal::new("export_dialog".into()).show(ctx, |ui| {
                ui.set_width(400.0);
                ui.heading(if self.reverse { "export reverse" } else { "export" });
                ui.add_space(6.0);
                if !ffmpeg_ok {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        "ffmpeg not found. Put it in a folder named FFmpeg next to the app \
                         (or in the project folder), or install it on your PATH.",
                    );
                    ui.add_space(4.0);
                }

                egui::Grid::new("export_grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label("file type");
                        egui::ComboBox::from_id_salt("export_file_type")
                            .selected_text(self.gif_recorder.file_type.label())
                            .show_ui(ui, |ui| {
                                for t in FileType::ALL {
                                    ui.selectable_value(
                                        &mut self.gif_recorder.file_type,
                                        t,
                                        t.label(),
                                    );
                                }
                            });
                        ui.end_row();

                        ui.label("resolution");
                        let is_gif = self.gif_recorder.file_type == FileType::Gif;
                        let mut sizes: Vec<u32> = if is_gif {
                            GIF_RESOLUTIONS.to_vec()
                        } else {
                            vec![512u32, 1024, DEFAULT_RESOLUTION]
                        };
                        sizes.sort_unstable();
                        sizes.dedup();
                        let size_label = |r: u32| {
                            if r == DEFAULT_RESOLUTION && !is_gif {
                                format!("{r} px (same as app)")
                            } else {
                                format!("{r} px")
                            }
                        };
                        let res = if is_gif {
                            &mut self.gif_recorder.gif_resolution
                        } else {
                            &mut self.gif_recorder.resolution
                        };
                        egui::ComboBox::from_id_salt("export_size")
                            .selected_text(size_label(*res))
                            .show_ui(ui, |ui| {
                                for r in sizes {
                                    ui.selectable_value(&mut *res, r, size_label(r));
                                }
                            });
                        ui.end_row();

                        ui.label("file size");
                        egui::ComboBox::from_id_salt("export_preset")
                            .selected_text(
                                SizePreset::from_compression(self.gif_recorder.compression)
                                    .map_or("custom", |p| p.label()),
                            )
                            .show_ui(ui, |ui| {
                                for p in SizePreset::ALL {
                                    if ui
                                        .selectable_label(
                                            self.gif_recorder.compression == p.compression(),
                                            p.label(),
                                        )
                                        .clicked()
                                    {
                                        self.gif_recorder.compression = p.compression();
                                    }
                                }
                                // moving the slider below switches to this
                                ui.selectable_label(
                                    SizePreset::from_compression(self.gif_recorder.compression)
                                        .is_none(),
                                    "custom",
                                );
                            });
                        ui.end_row();
                    });

                ui.add_space(4.0);
                ui.collapsing("fine tune", |ui| {
                    ui.add(
                        egui::Slider::new(&mut self.gif_recorder.compression, 0..=MAX_COMPRESSION)
                            .text("compression"),
                    );
                    ui.label(
                        egui::RichText::new("left: better quality, bigger file    right: smaller file")
                            .small(),
                    );
                });
                ui.label(egui::RichText::new(&summary).small());
                if self.gif_recorder.file_type == FileType::Gif {
                    if self.gif_recorder.gif_resolution > 768 {
                        ui.colored_label(
                            egui::Color32::LIGHT_YELLOW,
                            "gifs this big get huge (tens of MB). 512 px is a good start.",
                        );
                    } else {
                        ui.label(
                            egui::RichText::new(
                                "a gif is much bigger than a video of the same size; \
                                 lower resolution makes the biggest difference.",
                            )
                            .small(),
                        );
                    }
                    ui.checkbox(&mut self.gif_recorder.keep_mp4, "also keep the mp4");
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(ffmpeg_ok, egui::Button::new("export"))
                        .clicked()
                    {
                        start = true;
                    }
                    if ui.button("cancel").clicked() {
                        close = true;
                    }
                });
            });
            if close {
                self.gif_recorder.export_dialog_open = false;
            }
            if start {
                self.gif_recorder.export_dialog_open = false;
                let size = self.canvas_for_current_preset(self.gif_recorder.export_resolution());
                let name = self.gif_recorder.get_name(self.sim.name(), self.reverse);
                match self.gif_recorder.start_export(size, &name) {
                    Ok(()) => {
                        self.resize_textures(device, size, false);
                        self.reset_sim(device, &rs.queue);
                        self.gui.animate = true;
                    }
                    Err(e) if e.to_string() == "cancelled" => self.gif_recorder.stop(),
                    Err(e) => self.gif_recorder.status = GifStatus::Error(e.to_string()),
                }
            }
        }
        if let Some(err) = &self.gui.error_message {
            let mut close = false;
            Window::new("error")
                .collapsible(false)
                .movable(true)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(err);
                    if ui.button("close").clicked() {
                        close = true;
                    }
                });
            if close {
                self.gui.hide_error();
            }
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BG_DEEP))
            .show(ctx, |ui| {
                ui.with_layout(
                    egui::Layout::centered_and_justified(egui::Direction::TopDown),
                    |ui| {
                        if let Some(id) = self.egui_tex_id {
                            let full = (ui.available_size() - egui::vec2(40.0, 30.0))
                                .max(egui::vec2(32.0, 32.0));
                            let (tex_w, tex_h) = (self.size.0 as f32, self.size.1 as f32);
                            let aspect = tex_w / tex_h;
                            // biggest size with the picture's shape that fits the panel
                            let fit = (full.x / tex_w).min(full.y / tex_h);
                            let desired = egui::vec2(tex_w * fit, tex_h * fit);
                            let image =
                                ui.add(egui::Image::new((id, desired)).maintain_aspect_ratio(true));
                            ui.painter().rect_stroke(
                                image.rect.expand(1.0),
                                0.0,
                                egui::Stroke::new(1.0_f32, theme::BORDER_LIGHT),
                                egui::StrokeKind::Outside,
                            );

                            #[cfg(not(target_arch = "wasm32"))]
                            if matches!(self.gui.mode, GuiMode::Draw) {
                                self.handle_drawing(ctx, device, &rs.queue, ui, aspect);
                            }
                            #[cfg(target_arch = "wasm32")]
                            let _ = aspect;
                        } else {
                            ui.colored_label(Color32::LIGHT_RED, "Texture not ready");
                        }
                    },
                );
            });
        #[cfg(not(target_arch = "wasm32"))]
        if matches!(self.gui.mode, GuiMode::Draw) {
            let number_keys = [
                egui::Key::Num1,
                egui::Key::Num2,
                egui::Key::Num3,
                egui::Key::Num4,
                egui::Key::Num5,
            ];

            // DBECEE,383232, 6B5E57,D49976

            let colors = [
                ("black", 0x000000),
                ("a", 0x86d9e3),
                ("b", 0x383232),
                ("c", 0xD49976),
                ("d", 0x793025),
            ];

            for (idx, (_name, color)) in colors.iter().enumerate() {
                if ctx.input(|i| i.key_pressed(number_keys[idx])) {
                    let hex = *color;
                    let r = ((hex >> 16) & 0xFF) as f32 / 255.0;
                    let g = ((hex >> 8) & 0xFF) as f32 / 255.0;
                    let b = (hex & 0xFF) as f32 / 255.0;
                    let a = 0.5;

                    self.gui.drawing_color = [r, g, b, a];
                }
            }
            // show selected drawing color
            egui::Area::new("drawing_color".into())
                .anchor(egui::Align2::LEFT_TOP, egui::vec2(10.0, 30.0))
                .show(ctx, |ui| {
                    let rect_size = 30.0;
                    let (rect, _resp) = ui.allocate_exact_size(
                        egui::vec2(rect_size, rect_size),
                        egui::Sense::hover(),
                    );
                    let color = egui::Color32::from_rgba_unmultiplied(
                        (self.gui.drawing_color[0] * 255.0) as u8,
                        (self.gui.drawing_color[1] * 255.0) as u8,
                        (self.gui.drawing_color[2] * 255.0) as u8,
                        255,
                    );
                    ui.painter().rect_filled(rect, 15.0, color);
                    if ui.is_rect_visible(rect) {
                        ui.painter().rect_stroke(
                            rect,
                            15.0,
                            (2.0, egui::Color32::WHITE),
                            egui::StrokeKind::Inside,
                        );
                    }

                    // Keep the picker visible while hovering either the main swatch or the picker area.
                    let spacing = 10.0;
                    let btn_size = rect_size / 2.0;
                    let gap = 4.0;

                    // Layout picker row next to the swatch, vertically centered.
                    let n_buttons = colors.len() as f32;
                    let picker_width = n_buttons * btn_size + (n_buttons - 1.0).max(0.0) * gap;
                    let picker_min =
                        rect.min + egui::vec2(rect_size + spacing, (rect_size - btn_size) * 0.5);
                    let picker_rect = egui::Rect::from_min_size(
                        rect.min,
                        egui::vec2(picker_width + rect_size + spacing, rect_size),
                    );

                    // Decide visibility purely from pointer position to avoid z-order flicker.
                    let pointer_pos = ctx.input(|i| i.pointer.hover_pos());
                    let show_picker = ui.is_rect_visible(rect)
                        && pointer_pos.is_some_and(|p| rect.contains(p) || picker_rect.contains(p));

                    // Global visibility animation driver
                    let base_t = ui
                        .ctx()
                        .animate_bool(egui::Id::new("color_picker_visible"), show_picker);

                    // Helpers
                    let saturate = |x: f32| x.clamp(0.0, 1.0);
                    let smoothstep = |x: f32| {
                        let x = saturate(x);
                        x * x * (3.0 - 2.0 * x)
                    };

                    // Start position = centered under the main swatch so buttons "emerge" from it
                    let start_pos = egui::pos2(
                        rect.min.x + (rect_size - btn_size) * 0.5,
                        rect.min.y + (rect_size - btn_size) * 0.5,
                    );

                    // Per-button stagger
                    let per_btn_delay = 0.08_f32;
                    // Ensure the last button still reaches t=1 when base_t=1
                    let total_stagger = (n_buttons - 1.0).max(0.0) * per_btn_delay;
                    let denom = (1.0 - total_stagger).max(1e-6);

                    for (idx, (_name, hex)) in colors.iter().enumerate() {
                        let rgba = {
                            let r = ((hex >> 16) & 0xFF) as f32 / 255.0;
                            let g = ((hex >> 8) & 0xFF) as f32 / 255.0;
                            let b = (hex & 0xFF) as f32 / 255.0;
                            let a = DRAWING_ALPHA;
                            [r, g, b, a]
                        };
                        let i = idx as f32;

                        // Staggered progress for each button; normalized so the last also reaches 1.0
                        let raw = (base_t - per_btn_delay * i) / denom;
                        let t_i = smoothstep(raw);

                        // Only draw while animating or visible to avoid early reveal
                        if t_i <= 0.001 {
                            continue;
                        }

                        // Target position to the right of the swatch
                        let end_pos = egui::pos2(picker_min.x + i * (btn_size + gap), picker_min.y);

                        // Interpolate from under the swatch to the target
                        let pos = egui::pos2(
                            egui::lerp(start_pos.x..=end_pos.x, t_i),
                            egui::lerp(start_pos.y..=end_pos.y, t_i),
                        );

                        egui::Area::new(egui::Id::new(format!("color_picker_btn_{idx}")))
                            .fixed_pos(pos)
                            .show(ctx, |ui| {
                                let (btn_rect, btn_resp) = ui.allocate_exact_size(
                                    egui::vec2(btn_size, btn_size),
                                    egui::Sense::click(),
                                );

                                // Fade with the slide
                                let a = (255.0 * t_i) as u8;
                                let color32 = egui::Color32::from_rgba_unmultiplied(
                                    (rgba[0] * 255.0) as u8,
                                    (rgba[1] * 255.0) as u8,
                                    (rgba[2] * 255.0) as u8,
                                    a,
                                );

                                ui.painter().rect_filled(btn_rect, 15.0 / 2.0, color32);
                                if ui.is_rect_visible(btn_rect) {
                                    ui.painter().rect_stroke(
                                        btn_rect,
                                        15.0 / 2.0,
                                        (
                                            2.0,
                                            egui::Color32::from_rgba_unmultiplied(255, 255, 255, a),
                                        ),
                                        egui::StrokeKind::Inside,
                                    );
                                }

                                if btn_resp.clicked() {
                                    self.gui.drawing_color = rgba;
                                }
                            });
                    }
                });
        }

        // continuous repaint for animation
        ctx.request_repaint();
        self.frame_count += 1;
    }
}

fn prompt_image(
    title: &'static str,
    app: &mut ObamifyApp,
    callback: impl FnOnce(String, image::RgbImage, &mut ObamifyApp) + 'static,
) {
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen_futures::spawn_local;
        let app_ptr: *mut ObamifyApp = app;

        spawn_local(async move {
            if let Some(handle) = rfd::AsyncFileDialog::new()
                .set_title(title)
                .add_filter("image files", &["png", "jpg", "jpeg", "webp"])
                .pick_file()
                .await
            {
                let name = get_default_preset_name(handle.file_name());
                let data = handle.read().await;
                match image::load_from_memory(&data) {
                    Ok(img) => unsafe {
                        if let Some(app) = app_ptr.as_mut() {
                            callback(name, img.to_rgb8(), app);
                        }
                    },
                    Err(e) => unsafe {
                        if let Some(app) = app_ptr.as_mut() {
                            app.gui.show_error(format!("failed to load image: {}", e));
                        }
                    },
                }
            }
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Some(file) = rfd::FileDialog::new()
            .set_title(title)
            .add_filter("image files", &["png", "jpg", "jpeg", "webp"])
            .pick_file()
        {
            let name =
                get_default_preset_name(file.file_name().unwrap().to_string_lossy().to_string());

            match image::open(file) {
                Ok(img) => callback(name, img.to_rgb8(), app),
                Err(e) => app.gui.show_error(format!("failed to load image: {}", e)),
            }
        }
    }
}

fn ensure_reasonable_size(img: SourceImg) -> SourceImg {
    let max_side = 512;
    let (w, h) = img.dimensions();
    if w <= max_side && h <= max_side {
        return img;
    }
    let scale = (max_side as f32 / w as f32).min(max_side as f32 / h as f32);
    let new_w = (w as f32 * scale).round() as u32;
    let new_h = (h as f32 * scale).round() as u32;

    image::imageops::resize(&img, new_w, new_h, image::imageops::FilterType::Lanczos3)
}

fn image_overlap_preview(
    arg: &str,
    ui: &mut egui::Ui,
    settings: &GenerationSettings,
    cache: &mut GuiImageCache,
    source_img: &SourceImg,
    get_raw_target: &SourceImg,
    blend: f32,
    (width, height): (u32, u32),
) {
    let tex = if cache.overlap_preview.is_none()
        || cache.source_preview.is_none()
        || cache.target_preview.is_none()
    {
        let src_img = settings.source_crop_scale.apply(source_img, width, height);
        let tgt_img = settings.target_crop_scale.apply(get_raw_target, width, height);
        let blended = blend_rgb_images(&src_img, &tgt_img, blend);
        let p = ui.ctx().load_texture(
            arg,
            egui::ColorImage::from_rgb([width as usize, height as usize], blended.as_raw()),
            egui::TextureOptions::LINEAR,
        );
        cache.overlap_preview = Some(p.clone());
        p
    } else {
        cache.overlap_preview.as_ref().unwrap().clone()
    };
    ui.add(egui::Image::from_texture(&tex));
}

fn image_crop_gui(
    name: &'static str,
    ui: &mut egui::Ui,
    img: &SourceImg,
    crop_scale: &mut CropScale,
    cache: &mut Option<TextureHandle>,
    (width, height): (u32, u32),
) -> bool {
    let mut open_file_dialog = false;
    theme::caption(ui, name);
    let tex = match &cache {
        None => {
            let p = ui.ctx().load_texture(
                name,
                egui::ColorImage::from_rgb(
                    [width as usize, height as usize],
                    crop_scale.apply(img, width, height).as_raw(),
                ),
                egui::TextureOptions::LINEAR,
            );
            *cache = Some(p.clone());
            p
        }
        Some(t) => t.clone(),
    };
    ui.vertical_centered(|ui| {
        ui.add(egui::Image::from_texture(&tex));
    });
    if theme::button(
        ui,
        &format!("Change {name} image"),
        theme::Kind::Ghost,
        None,
        true,
        true,
    )
    .clicked()
    {
        open_file_dialog = true;
    }

    // crop sliders
    let values = *crop_scale;
    ui.spacing_mut().slider_width = (ui.available_width() - 80.0).max(40.0);
    ui.add(
        egui::Slider::new(&mut crop_scale.scale, 1.0..=5.0)
            .show_value(false)
            .text("zoom"),
    );
    ui.add(
        egui::Slider::new(&mut crop_scale.x, -1.0..=1.0)
            .show_value(false)
            .text("x-off."),
    );
    ui.add(
        egui::Slider::new(&mut crop_scale.y, -1.0..=1.0)
            .show_value(false)
            .text("y-off."),
    );
    if values != *crop_scale {
        *cache = None; // force reload
    }

    open_file_dialog
}

fn get_default_preset_name(mut n: String) -> String {
    let mut name = {
        if let Some(dot) = n.rfind('.') {
            if dot > 0 {
                n.truncate(dot);
            }
        }
        if n.is_empty() {
            "untitled".to_owned()
        } else {
            n
        }
    };
    if name.chars().count() > 20 {
        name = name.chars().take(20).collect();
    }
    name
}

// fn blend_rgb_images(a: &image::RgbImage, b: &image::RgbImage, alpha: f32) -> image::RgbImage {
//     assert_eq!(
//         a.dimensions(),
//         b.dimensions(),
//         "Images must have same dimensions"
//     );
//     let (w, h) = a.dimensions();
//     let alpha = alpha.clamp(0.0, 1.0);
//     let inv = 1.0 - alpha;
//     let mut out = image::RgbImage::new(w, h);
//     for y in 0..h {
//         for x in 0..w {
//             let pa = a.get_pixel(x, y);
//             let pb = b.get_pixel(x, y);
//             let r = (pa[0] as f32 * inv + pb[0] as f32 * alpha).round() as u8;
//             let g = (pa[1] as f32 * inv + pb[1] as f32 * alpha).round() as u8;
//             let bch = (pa[2] as f32 * inv + pb[2] as f32 * alpha).round() as u8;
//             out.put_pixel(x, y, image::Rgb([r, g, bch]));
//         }
//     }
//     out
// }

pub fn blend_rgb_images(a: &SourceImg, b: &SourceImg, alpha: f32) -> SourceImg {
    assert_eq!(
        a.dimensions(),
        b.dimensions(),
        "Images must have same dimensions"
    );

    let (w, h) = a.dimensions();
    let k = alpha.clamp(0.0, 1.0);
    let sigma = 1.5;
    let a_blur = imageops::blur(a, sigma);
    let b_blur = imageops::blur(b, sigma);

    let mut out = SourceImg::new(w, h);

    for y in 0..h {
        for x in 0..w {
            let pa = a.get_pixel(x, y);
            let pb = b.get_pixel(x, y);
            let ga = a_blur.get_pixel(x, y);
            let gb = b_blur.get_pixel(x, y);

            let l0 = 0.5 * (ga[0] as f32 + gb[0] as f32);
            let l1 = 0.5 * (ga[1] as f32 + gb[1] as f32);
            let l2 = 0.5 * (ga[2] as f32 + gb[2] as f32);

            let ha0 = pa[0] as f32 - ga[0] as f32;
            let ha1 = pa[1] as f32 - ga[1] as f32;
            let ha2 = pa[2] as f32 - ga[2] as f32;

            let hb0 = pb[0] as f32 - gb[0] as f32;
            let hb1 = pb[1] as f32 - gb[1] as f32;
            let hb2 = pb[2] as f32 - gb[2] as f32;

            let r0 = (l0 + k * (ha0 + hb0)).clamp(0.0, 255.0).round() as u8;
            let r1 = (l1 + k * (ha1 + hb1)).clamp(0.0, 255.0).round() as u8;
            let r2 = (l2 + k * (ha2 + hb2)).clamp(0.0, 255.0).round() as u8;

            out.put_pixel(x, y, image::Rgb([r0, r1, r2]));
        }
    }

    out
}

// ---------------------------------------------------------------------------------------------
// Presets grid (left), playback dock (bottom) and the flows behind their buttons
// ---------------------------------------------------------------------------------------------

fn shorten_name(name: &str) -> String {
    if name.chars().count() > 20 {
        let cut: String = name.chars().take(19).collect();
        format!("{cut}…")
    } else {
        name.to_owned()
    }
}

impl ObamifyApp {
    /// Presets as a grid of thumbnails. Returns true when something was picked or started.
    fn library_ui(
        &mut self,
        ui: &mut egui::Ui,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> bool {
        let mut to_select: Option<usize> = None;
        let mut to_remove: Option<usize> = None;
        let mut want_new = false;
        let mut want_clear = false;

        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            // footer, added from the bottom up; on the web the corner icons sit down here
            #[cfg(target_arch = "wasm32")]
            ui.add_space(150.0);

            if theme::button(
                ui,
                "Clear saved presets",
                theme::Kind::Danger,
                Some(theme::Icon::Trash),
                true,
                true,
            )
            .on_hover_text("delete the presets you made and restore the built-in ones")
            .clicked()
            {
                want_clear = true;
            }
            if theme::button(
                ui,
                "New image",
                theme::Kind::Primary,
                Some(theme::Icon::Plus),
                true,
                true,
            )
            .clicked()
            {
                want_new = true;
            }
            ui.add_space(4.0);

            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.horizontal(|ui| {
                    theme::caption(ui, "presets");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(self.gui.presets.len().to_string())
                                .small()
                                .color(theme::TEXT_FAINT),
                        );
                    });
                });
                ui.add(
                    egui::TextEdit::singleline(&mut self.gui.filter)
                        .hint_text("Search")
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(2.0);

                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let gap = 10.0;
                        let avail = ui.available_width();
                        let tile = ((avail - gap) / 2.0).floor().max(60.0);
                        ui.spacing_mut().item_spacing.y = gap;

                        let count = self.gui.presets.len();
                        let removable = count > 5;
                        let filter = self.gui.filter.to_lowercase();
                        let visible: Vec<usize> = (0..count)
                            .filter(|&i| {
                                filter.is_empty()
                                    || self.gui.presets[i]
                                        .inner
                                        .name
                                        .to_lowercase()
                                        .contains(&filter)
                            })
                            .collect();

                        for row in visible.chunks(2) {
                            let (row_rect, _) = ui.allocate_exact_size(
                                egui::vec2(avail, tile),
                                egui::Sense::hover(),
                            );
                            for (c, &i) in row.iter().enumerate() {
                                let rect = egui::Rect::from_min_size(
                                    row_rect.min + egui::vec2(c as f32 * (tile + gap), 0.0),
                                    egui::vec2(tile, tile),
                                );
                                let name = self.gui.presets[i].inner.name.clone();
                                let (pw, ph) = (
                                    self.gui.presets[i].inner.width,
                                    self.gui.presets[i].inner.height,
                                );
                                let selected = i == self.gui.current_preset;
                                let thumb = self.gui.thumb(ui.ctx(), i);
                                let hot = ui.rect_contains_pointer(rect);

                                let resp = ui.interact(
                                    rect,
                                    egui::Id::new(("preset_tile", i)),
                                    egui::Sense::click(),
                                );
                                let mut delete_clicked = false;
                                let mut x_hot = false;
                                let x_rect = egui::Rect::from_center_size(
                                    egui::pos2(rect.max.x - 18.0, rect.min.y + 18.0),
                                    egui::vec2(24.0, 24.0),
                                );
                                if removable && hot {
                                    let x_resp = ui.interact(
                                        x_rect,
                                        egui::Id::new(("preset_delete", i)),
                                        egui::Sense::click(),
                                    );
                                    x_hot = x_resp.hovered();
                                    delete_clicked = x_resp.clicked();
                                    x_resp.on_hover_text("delete preset");
                                }

                                let painter = ui.painter();
                                painter.rect_filled(rect, 0.0, theme::BG_CONTROL);
                                if let Some(tex) = thumb {
                                    let (w, h) = (pw.max(1) as f32, ph.max(1) as f32);
                                    // square crop from the middle
                                    let uv = if w > h {
                                        let m = (1.0 - h / w) / 2.0;
                                        egui::Rect::from_min_max(
                                            egui::pos2(m, 0.0),
                                            egui::pos2(1.0 - m, 1.0),
                                        )
                                    } else {
                                        let m = (1.0 - w / h) / 2.0;
                                        egui::Rect::from_min_max(
                                            egui::pos2(0.0, m),
                                            egui::pos2(1.0, 1.0 - m),
                                        )
                                    };
                                    painter.image(tex, rect, uv, Color32::WHITE);
                                }
                                // name strip along the bottom
                                painter.rect_filled(
                                    egui::Rect::from_min_max(
                                        egui::pos2(rect.min.x, rect.max.y - 28.0),
                                        rect.max,
                                    ),
                                    0.0,
                                    Color32::from_black_alpha(185),
                                );
                                painter.text(
                                    egui::pos2(rect.min.x + 8.0, rect.max.y - 14.0),
                                    egui::Align2::LEFT_CENTER,
                                    shorten_name(&name),
                                    egui::FontId::proportional(12.5),
                                    theme::TEXT_BRIGHT,
                                );
                                if removable && hot {
                                    painter.circle_filled(
                                        x_rect.center(),
                                        11.0,
                                        Color32::from_black_alpha(200),
                                    );
                                    theme::paint_icon(
                                        painter,
                                        theme::Icon::Cross,
                                        x_rect.center(),
                                        12.0,
                                        if x_hot { theme::DANGER } else { theme::TEXT_BRIGHT },
                                    );
                                }
                                if selected {
                                    theme::outline(ui, rect, theme::ACCENT, 3.0);
                                } else if hot {
                                    theme::outline(ui, rect, theme::TEXT_DIM, 1.5);
                                }

                                let clicked = resp.clicked();
                                resp.on_hover_text(format!("{name} · {pw} × {ph} px"));
                                if delete_clicked {
                                    to_remove = Some(i);
                                } else if clicked {
                                    to_select = Some(i);
                                }
                            }
                        }
                    });
            });
        });

        let mut picked = false;
        if let Some(i) = to_select {
            let preset = self.gui.presets[i].clone();
            self.change_sim(device, queue, preset, i);
            self.gui.animate = true;
            self.gui.current_preset = i;
            picked = true;
        }

        if let Some(idx) = to_remove {
            let removed_current = idx == self.gui.current_preset;
            self.gui.presets.remove(idx);
            self.gui.thumbs.clear();
            if removed_current {
                let new_index = idx.min(self.gui.presets.len() - 1);
                self.change_sim(device, queue, self.gui.presets[new_index].clone(), new_index);
                self.gui.current_preset = new_index;
            } else if idx < self.gui.current_preset {
                self.gui.current_preset -= 1;
            }
        }

        if want_new {
            self.open_new_image_flow();
            picked = true;
        }
        if want_clear {
            self.begin_clear_presets();
        }
        picked
    }

    /// Stop / resume the preview; once it has finished, play it again from the start.
    fn toggle_playback(&mut self) {
        self.gui.animate = true;
        if self.is_finished() {
            self.restart_morph();
        } else {
            let paused = self.is_paused();
            self.set_paused(!paused);
        }
    }

    /// Bottom dock: play / stop, reverse, timeline, timing and export.
    fn dock_ui(&mut self, ui: &mut egui::Ui, compact: bool) {
        let total = self
            .gif_recorder
            .options
            .total_secs(self.gif_recorder.morph_secs as f64)
            .max(1e-6);
        let played = self.playhead_secs();
        let frac = (played / total).clamp(0.0, 1.0) as f32;
        let (label, label_color) = match self.bake_progress() {
            Some(p) => (
                format!("{played:.1} s / {total:.1} s  ·  baking {:.0}%", p * 100.0),
                theme::ACCENT,
            ),
            None => (format!("{played:.1} s / {total:.1} s"), theme::TEXT_DIM),
        };
        let idle = self.gif_recorder.not_recording();
        let playing = !self.is_paused() && !self.is_finished();

        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;

            // stop / resume; after the end it plays again from the start
            if theme::round_button(
                ui,
                if playing { theme::Icon::Pause } else { theme::Icon::Play },
                40.0,
            )
            .on_hover_text(if playing { "stop (space)" } else { "play (space)" })
            .clicked()
            {
                self.toggle_playback();
            }
            // each direction is baked once and kept, so toggling back and forth does not
            // simulate again
            if theme::switch(ui, &mut self.reverse, "Reverse").changed() {
                self.gui.animate = true;
                self.restart_morph();
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // native: everything goes through ffmpeg, configured in a pop-up
                #[cfg(not(target_arch = "wasm32"))]
                if theme::button(
                    ui,
                    "Export",
                    theme::Kind::Primary,
                    Some(theme::Icon::Export),
                    false,
                    idle,
                )
                .clicked()
                {
                    self.gif_recorder.open_export_dialog();
                }
                // web: gif made in the browser
                #[cfg(target_arch = "wasm32")]
                if theme::button(
                    ui,
                    "Export",
                    theme::Kind::Primary,
                    Some(theme::Icon::Export),
                    false,
                    idle,
                )
                .clicked()
                {
                    self.gui.export_open = !self.gui.export_open;
                }

                if theme::button(ui, "Timing", theme::Kind::Ghost, None, false, true)
                    .on_hover_text("morph length, easing, delay before and delay after")
                    .clicked()
                {
                    self.gui.timing_open = !self.gui.timing_open;
                }

                if !compact {
                    ui.label(egui::RichText::new(label).small().color(label_color));
                    // the timeline fills whatever is left; click or drag it to jump
                    let (rect, resp) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width().max(40.0), 28.0),
                        if idle { egui::Sense::click_and_drag() } else { egui::Sense::hover() },
                    );
                    let hot = idle && (resp.hovered() || resp.dragged());
                    let mut frac = frac;
                    if idle && resp.is_pointer_button_down_on() {
                        if let Some(pos) = resp.interact_pointer_pos() {
                            let f = ((pos.x - rect.min.x) / rect.width().max(1.0)).clamp(0.0, 1.0);
                            self.gui.animate = true;
                            self.seek_secs(f as f64 * total);
                            frac = f;
                        }
                    }
                    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    let _ = resp;
                    let bar_h = if hot { 8.0 } else { 6.0 };
                    let track = egui::Rect::from_center_size(
                        rect.center(),
                        egui::vec2(rect.width(), bar_h),
                    );
                    let painter = ui.painter();
                    painter.rect_filled(track, egui::CornerRadius::same(3), theme::BG_CONTROL);
                    let fill_w = track.width() * frac;
                    if fill_w > 0.5 {
                        painter.rect_filled(
                            egui::Rect::from_min_size(track.min, egui::vec2(fill_w, bar_h)),
                            egui::CornerRadius::same(3),
                            theme::ACCENT,
                        );
                    }
                    painter.circle_filled(
                        egui::pos2(track.min.x + fill_w, track.center().y),
                        if hot { 8.0 } else { 6.0 },
                        theme::TEXT_BRIGHT,
                    );
                }
            });
        });
    }

    /// Opens the "new transformation" dialog (re-using the last image and settings if any).
    fn open_new_image_flow(&mut self) {
        if let Some((ref img, ref settings)) = self.gui.saved_config {
            self.gui.configuring_generation = Some((
                img.clone(),
                settings.clone_with_new_id(),
                GuiImageCache::default(),
            ));
            #[cfg(target_arch = "wasm32")]
            hide_icons();
        } else {
            prompt_image(
                "choose image to obamify",
                self,
                |name: String, mut img: SourceImg, app: &mut ObamifyApp| {
                    img = ensure_reasonable_size(img);
                    app.gui.configuring_generation = Some((
                        img,
                        GenerationSettings::default(Uuid::new_v4(), name),
                        GuiImageCache::default(),
                    ));
                    #[cfg(target_arch = "wasm32")]
                    hide_icons();
                },
            );
        }
    }

    /// Takes the dialog's image and settings and starts the job.
    fn start_generation(&mut self, device: &wgpu::Device) {
        if let Some((img, mut settings, _)) = self.gui.configuring_generation.take() {
            self.gui.show_progress_modal(settings.id);
            self.gui.saved_config = Some((img.clone(), settings.clone()));

            // adjust for consistency across resolutions
            settings.proximity_importance = (settings.proximity_importance as f32
                / (settings.sidelen as f32 / 128.0))
                as i64;

            self.gui
                .process_cancelled
                .store(false, std::sync::atomic::Ordering::Relaxed);

            // size of the result, so the progress preview fits it
            let out_dims = settings.output_dims(img.dimensions());

            let unprocessed = UnprocessedPreset {
                name: settings.name.clone(),
                width: img.width(),
                height: img.height(),
                source_img: img.into_raw(),
            };

            self.resize_textures(device, out_dims, false);

            #[cfg(target_arch = "wasm32")]
            {
                self.start_job(unprocessed, settings);
            }

            #[cfg(not(target_arch = "wasm32"))]
            {
                std::thread::spawn({
                    let tx = self.progress_tx.clone();
                    let cancelled = self.gui.process_cancelled.clone();
                    move || {
                        let result =
                            calculate::process(unprocessed, settings, &mut tx.clone(), cancelled);
                        if let Err(err) = result {
                            tx.send(ProgressMsg::Error(err.to_string())).ok();
                        }
                    }
                });
            }
        }
    }

    /// Counts what "clear saved presets" would do and asks for confirmation.
    fn begin_clear_presets(&mut self) {
        let builtin = super::get_presets();
        let same = |a: &Preset, b: &Preset| {
            a.inner.name == b.inner.name
                && a.inner.width == b.inner.width
                && a.inner.height == b.inner.height
                && a.inner.source_img == b.inner.source_img
        };
        let remove = self
            .gui
            .presets
            .iter()
            .filter(|p| !builtin.iter().any(|b| same(*p, b)))
            .count();
        let restore = builtin
            .iter()
            .filter(|b| !self.gui.presets.iter().any(|p| same(p, *b)))
            .count();
        self.gui.confirm_clear = Some(ClearInfo { remove, restore });
    }

    /// Back to the built-in presets only. The stored list is overwritten on the next save.
    fn clear_saved_presets(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        self.gui.presets = super::get_presets();
        self.gui.thumbs.clear();
        self.gui.filter.clear();
        let first = self.gui.presets[0].clone();
        self.change_sim(device, queue, first, 0);
        self.gui.current_preset = 0;
        self.gui.animate = true;
    }
}
