use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

use iced::widget::{column, container, row, stack, text, text_input};
use iced::{Color, Element, Length, Point, Subscription, Task, event, keyboard, time, window};
use image::GenericImageView;
use lychee_cli::{Args, Parse};
use lychee_img::collect_paths;
use lychee_widgets::{Background, ImageCanvas};

use crate::keybindings::{Bindings, handle_key_event};

type ImageCacheKey = (usize, u16, bool, bool);
type ImageCacheValue = (iced::widget::image::Handle, u32, u32);

#[derive(Debug, Clone)]
struct AnimationFrame {
    handle: iced::widget::image::Handle,
    delay: std::time::Duration,
}

const STATUS_BAR_HEIGHT: f32 = 36.0;
const MAX_SLIDESHOW_INTERVAL_SECS: u64 = u32::MAX as u64;
const COMMAND_INPUT_ID: &str = "lychee-command";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
}

fn file_stamp(path: &str) -> Option<FileStamp> {
    let metadata = fs::metadata(path).ok()?;
    Some(FileStamp {
        modified: metadata.modified().ok(),
        len: metadata.len(),
    })
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub(crate) enum Command {
    Goto(usize),
    Next,
    Prev,
    Reload,
    Quit,
    Background(String),
    Overlay,
    Fullscreen,
    ZoomActual,
    ZoomFit,
}

pub(crate) fn parse_command(input: &str) -> Result<Command, String> {
    let mut parts = input.split_whitespace();
    let name = parts.next().ok_or("Enter a command".to_owned())?;
    let argument = parts.next();
    let extra = parts.next();
    let no_arguments = argument.is_none() && extra.is_none();
    match name.to_ascii_lowercase().as_str() {
        "goto" if extra.is_none() => {
            let index = argument
                .ok_or("Usage: goto N (1-based index)".to_owned())?
                .parse::<usize>()
                .map_err(|_| "goto requires a positive image number".to_owned())?;
            if index == 0 {
                Err("goto requires a positive image number".to_owned())
            } else {
                Ok(Command::Goto(index))
            }
        }
        "background" if extra.is_none() => {
            let value = argument.ok_or("Usage: background checks|#RRGGBB".to_owned())?;
            parse_background(value)?;
            Ok(Command::Background(value.to_owned()))
        }
        "zoom" if extra.is_none() => match argument {
            Some("actual") => Ok(Command::ZoomActual),
            Some("fit") => Ok(Command::ZoomFit),
            _ => Err("Usage: zoom actual|fit".to_owned()),
        },
        "next" if no_arguments => Ok(Command::Next),
        "prev" if no_arguments => Ok(Command::Prev),
        "reload" if no_arguments => Ok(Command::Reload),
        "quit" if no_arguments => Ok(Command::Quit),
        "overlay" if no_arguments => Ok(Command::Overlay),
        "fullscreen" if no_arguments => Ok(Command::Fullscreen),
        _ => Err(format!("Unknown or malformed command: {input}")),
    }
}

fn parse_background(value: &str) -> Result<Background, String> {
    if value.eq_ignore_ascii_case("checks") || value.eq_ignore_ascii_case("checker") {
        return Ok(Background::Checker);
    }
    let hex = value
        .strip_prefix('#')
        .ok_or("Background must be checks or #RRGGBB".to_owned())?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Background must be checks or #RRGGBB".to_owned());
    }
    let channel = |range| u8::from_str_radix(&hex[range], 16).expect("validated hex color");
    Ok(Background::Solid(Color::from_rgb8(
        channel(0..2),
        channel(2..4),
        channel(4..6),
    )))
}

#[derive(Debug, Clone)]
pub enum Message {
    Next,
    Prev,
    GoToFirst,
    GoTo(usize),
    ToggleLoop,
    ToggleInfo,
    CycleBackground,
    ToggleAntialias,
    OpenCommand,
    CommandInput(String),
    ExecuteCommand,
    CancelCommand,
    RunCommand(String),
    PollFiles,
    AnimationTick,
    ToggleAnimation,
    NextFrame,
    Reload,
    Ipc(lychee_ipc::Command),
    GoToLast,
    ZoomIn,
    ZoomOut,
    ActualSize,
    FitWindow,
    ResetView,
    Pan(i32, i32),
    CanvasPan(Point),
    CanvasZoom { scale: f32, pan_offset: Point },
    RotateCW,
    RotateCCW,
    FlipHorizontal,
    FlipVertical,
    ResetTransform,
    ToggleFullscreen,
    ToggleSlideshow,
    SlideshowTick,
    AdjustSlideshowDelay(i64),
    WindowResized(u32, u32),
    Close,
}

pub struct App {
    paths: Vec<String>,
    current: usize,
    // Cache key: (index, rotation_degrees, flip_h, flip_v)
    // Cache value: (image_handle, width, height)
    // NOTE: zoom is visual only (canvas transform), not in cache key
    image_cache: HashMap<ImageCacheKey, ImageCacheValue>,
    cache_stamps: HashMap<usize, Option<FileStamp>>,
    fullscreen: bool,
    slideshow_active: bool,
    slideshow_interval: u64,
    // Zoom state
    scale: f32,
    min_scale: f32,
    max_scale: f32,
    scale_step: f32,
    zoom_percent: u32,
    pan_offset: (f32, f32),
    animations: HashMap<ImageCacheKey, Vec<AnimationFrame>>,
    frame_index: usize,
    animation_paused: bool,
    view_locked: bool,
    // Transform state
    rotation: u16,
    flip_h: bool,
    flip_v: bool,
    // Window dimensions for fit-to-window calculation
    window_size: (u32, u32),
    // Original image dimensions for fit-to-window calculation
    current_image_size: (u32, u32),
    loop_enabled: bool,
    show_info: bool,
    background: Background,
    solid_background: Color,
    antialias: bool,
    command_input: Option<String>,
    error: Option<String>,
    failed_images: HashMap<usize, String>,
    current_stamp: Option<FileStamp>,
    socket: Option<PathBuf>,
    bindings: Bindings,
}

impl App {
    pub fn new() -> (Self, Task<Message>) {
        Self::with_args(Args::parse())
    }

    pub fn with_args(args: Args) -> (Self, Task<Message>) {
        let paths = collect_paths(args.paths, args.recursive);
        let background =
            parse_background(&args.background).unwrap_or(Background::Solid(Color::BLACK));
        let solid_background = match background {
            Background::Solid(color) => color,
            Background::Checker => Color::BLACK,
        };
        let (bindings, config_error) = Bindings::from_default_config();

        let mut app = Self {
            paths,
            current: 0,
            animations: HashMap::new(),
            frame_index: 0,
            animation_paused: false,
            image_cache: HashMap::new(),
            cache_stamps: HashMap::new(),
            fullscreen: args.fullscreen,
            slideshow_active: false,
            slideshow_interval: args.slideshow.clamp(1, MAX_SLIDESHOW_INTERVAL_SECS),
            scale: 1.0,
            min_scale: 0.1,
            max_scale: 100.0,
            scale_step: 0.04,
            zoom_percent: 100,
            pan_offset: (0.0, 0.0),
            view_locked: false,
            rotation: 0,
            flip_h: false,
            flip_v: false,
            window_size: (args.width, args.height),
            current_image_size: (0, 0),
            loop_enabled: !args.no_loop,
            show_info: false,
            background,
            solid_background,
            antialias: true,
            command_input: None,
            error: config_error.or_else(|| parse_background(&args.background).err()),
            failed_images: HashMap::new(),
            current_stamp: None,
            socket: args.socket.map(PathBuf::from),
            bindings,
        };

        app.preload_adjacent();
        app.fit_view();

        let task = if args.fullscreen {
            Self::set_fullscreen(true)
        } else {
            Task::none()
        };
        (app, task)
    }
    fn set_fullscreen(enabled: bool) -> Task<Message> {
        // The window opens after boot; resolve its real Id before changing mode.
        window::latest().then(move |id| match id {
            Some(id) => window::set_mode(
                id,
                if enabled {
                    window::Mode::Fullscreen
                } else {
                    window::Mode::Windowed
                },
            ),
            None => Task::none(),
        })
    }

    pub fn view(&self) -> Element<'_, Message> {
        let image_content: Element<'_, Message> = match self.paths.get(self.current) {
            None => container(text("No images found."))
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .into(),
            Some(path) => {
                match self
                    .image_cache
                    .get(&(self.current, self.rotation, self.flip_h, self.flip_v))
                {
                    Some((handle, width, height)) => {
                        let handle = self
                            .animations
                            .get(&(self.current, self.rotation, self.flip_h, self.flip_v))
                            .and_then(|frames| frames.get(self.frame_index))
                            .map(|frame| &frame.handle)
                            .unwrap_or(handle);
                        let canvas = ImageCanvas::new(
                            handle.clone(),
                            *width,
                            *height,
                            self.scale,
                            Point::new(self.pan_offset.0, self.pan_offset.1),
                            self.minimum_scale(),
                            1.0 + self.scale_step,
                        )
                        .background(self.background)
                        .antialias(self.antialias);
                        canvas.into_element().map(|msg| match msg {
                            lychee_widgets::Message::PanTo(pan_offset) => {
                                Message::CanvasPan(pan_offset)
                            }
                            lychee_widgets::Message::ZoomTo { scale, pan_offset } => {
                                Message::CanvasZoom { scale, pan_offset }
                            }
                        })
                    }
                    None => container(text(
                        self.failed_images
                            .get(&self.current)
                            .map(String::as_str)
                            .unwrap_or(path),
                    ))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .center_x(Length::Fill)
                    .center_y(Length::Fill)
                    .into(),
                }
            }
        };

        let image_content = if self.show_info && !self.paths.is_empty() {
            let info = format!(
                "{}  {} × {}  {}/{}  {}%",
                self.paths[self.current],
                self.current_image_size.0,
                self.current_image_size.1,
                self.current + 1,
                self.paths.len(),
                self.zoom_percent
            );
            stack![
                image_content,
                container(text(info))
                    .padding(8)
                    .style(container::rounded_box)
            ]
            .into()
        } else {
            image_content
        };

        column![image_content, self.render_statusbar()].into()
    }

    fn render_statusbar(&self) -> Element<'_, Message> {
        let status: Element<'_, Message> = if let Some(input) = &self.command_input {
            row![
                text(":").size(14),
                text_input("", input)
                    .id(COMMAND_INPUT_ID)
                    .size(14)
                    .padding(2)
                    .on_input(Message::CommandInput)
                    .on_submit(Message::ExecuteCommand)
            ]
            .spacing(4)
            .into()
        } else {
            let label = self.error.as_deref().unwrap_or("");
            text(format!(
                "{}%  {}/{}  {}",
                self.zoom_percent,
                if self.paths.is_empty() {
                    0
                } else {
                    self.current + 1
                },
                self.paths.len(),
                label
            ))
            .size(14)
            .into()
        };
        row![status]
            .padding(6)
            .width(Length::Fill)
            .height(Length::Fixed(STATUS_BAR_HEIGHT))
            .into()
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let command_active = self.command_input.is_some();
        let bindings = self.bindings.clone();
        let hotkey = keyboard::listen()
            .with((command_active, bindings))
            .filter_map(|((command_active, bindings), event)| {
                if let keyboard::Event::KeyPressed { key, modifiers, .. } = event {
                    if command_active || key == keyboard::Key::Named(keyboard::key::Named::Escape) {
                        None
                    } else {
                        bindings.resolve(&key, modifiers).or_else(|| {
                            handle_key_event(
                                &key,
                                modifiers.control(),
                                modifiers.shift(),
                                !modifiers.control() && !modifiers.alt() && !modifiers.logo(),
                            )
                        })
                    }
                } else {
                    None
                }
            });
        // TextInput captures Escape itself when focused, so ignored-only keyboard
        // subscriptions cannot observe it. Listen to both captured and ignored events.
        let escape_bindings = self.bindings.clone();
        let escape = event::listen_with(|event, _, _| match event {
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                modifiers,
                ..
            }) => Some(modifiers),
            _ => None,
        })
        .with((command_active, escape_bindings))
        .filter_map(|((command_active, escape_bindings), modifiers)| {
            if command_active {
                return Some(Message::CancelCommand);
            }
            let key = keyboard::Key::Named(keyboard::key::Named::Escape);
            escape_bindings.resolve(&key, modifiers).or_else(|| {
                handle_key_event(
                    &key,
                    modifiers.control(),
                    modifiers.shift(),
                    !modifiers.control() && !modifiers.alt() && !modifiers.logo(),
                )
            })
        });

        let close = window::close_events().map(|_| Message::Close);
        let resize = event::listen().filter_map(|event| {
            if let iced::Event::Window(window::Event::Resized(size)) = event {
                Some(Message::WindowResized(
                    size.width as u32,
                    size.height as u32,
                ))
            } else {
                None
            }
        });
        let mut subscriptions = vec![
            hotkey,
            escape,
            close,
            resize,
            time::every(std::time::Duration::from_secs(1)).map(|_| Message::PollFiles),
        ];
        if self.slideshow_active {
            subscriptions.push(
                time::every(std::time::Duration::from_secs(self.slideshow_interval))
                    .map(|_| Message::SlideshowTick),
            );
        }
        if let Some(socket) = &self.socket {
            subscriptions.push(lychee_ipc::subscription(socket.clone()).map(Message::Ipc));
        }
        if !self.animation_paused
            && let Some(frames) =
                self.animations
                    .get(&(self.current, self.rotation, self.flip_h, self.flip_v))
            && frames.len() > 1
        {
            let delay = frames[self.frame_index]
                .delay
                .max(std::time::Duration::from_millis(20));
            subscriptions.push(time::every(delay).map(|_| Message::AnimationTick));
        }
        Subscription::batch(subscriptions)
    }

    fn preload_adjacent(&mut self) {
        let current = self.current;
        let count = self.paths.len();
        let transform = (self.rotation, self.flip_h, self.flip_v);
        let adjacent = |index: usize| index < count && index.abs_diff(current) <= 1;
        let keep = |key: &ImageCacheKey| adjacent(key.0) && (key.1, key.2, key.3) == transform;
        self.image_cache.retain(|key, _| keep(key));
        self.animations.retain(|key, _| keep(key));
        self.cache_stamps.retain(|index, _| adjacent(*index));
        self.failed_images.retain(|index, _| adjacent(*index));

        for offset in [0isize, -1, 1] {
            let Some(idx) = self
                .current
                .checked_add_signed(offset)
                .filter(|idx| *idx < self.paths.len())
            else {
                continue;
            };
            let key = (idx, self.rotation, self.flip_h, self.flip_v);
            let stamp = file_stamp(&self.paths[idx]);
            if self.cache_stamps.get(&idx) != Some(&stamp) {
                self.image_cache.retain(|cached, _| cached.0 != idx);
                self.animations.retain(|cached, _| cached.0 != idx);
                self.failed_images.remove(&idx);
                if idx == self.current {
                    self.frame_index = 0;
                    self.error = None;
                }
                self.cache_stamps.insert(idx, stamp);
            }
            if !self.image_cache.contains_key(&key) && !self.failed_images.contains_key(&idx) {
                let path = &self.paths[idx];
                match self.load_image(path) {
                    Ok((image, frames)) => {
                        self.image_cache.insert(key, image);
                        if frames.len() > 1 {
                            self.animations.insert(key, frames);
                        }
                    }
                    Err(error) => {
                        self.failed_images.insert(idx, error);
                    }
                }
            }
            if idx == self.current {
                self.current_stamp = stamp;
                self.current_image_size = self
                    .image_cache
                    .get(&key)
                    .map(|(_, width, height)| (*width, *height))
                    .unwrap_or((0, 0));
                if let Some(error) = self.failed_images.get(&idx) {
                    self.error = Some(error.clone());
                }
            }
        }
    }

    fn load_image(&self, path: &str) -> Result<(ImageCacheValue, Vec<AnimationFrame>), String> {
        let decoded = lychee_img::load_frames(std::path::Path::new(path))
            .map_err(|error| format!("{path}: {error}. Lychee will retry when the file changes"))?;
        let still = decoded.len() == 1;
        let mut frames = Vec::with_capacity(if still { 0 } else { decoded.len() });
        let mut dimensions = (0, 0);
        for decoded_frame in decoded {
            let mut img = ::image::DynamicImage::ImageRgba8(decoded_frame.image);
            img = match self.rotation {
                90 => img.rotate90(),
                180 => img.rotate180(),
                270 => img.rotate270(),
                _ => img,
            };
            if self.flip_h {
                img = img.fliph();
            }
            if self.flip_v {
                img = img.flipv();
            }
            dimensions = img.dimensions();
            let handle = iced::widget::image::Handle::from_rgba(
                dimensions.0,
                dimensions.1,
                img.into_rgba8().into_raw(),
            );
            if still {
                return Ok(((handle, dimensions.0, dimensions.1), frames));
            }
            frames.push(AnimationFrame {
                handle,
                delay: decoded_frame.delay,
            });
        }
        let first = frames
            .first()
            .ok_or_else(|| format!("{path}: no image frames found"))?;
        Ok(((first.handle.clone(), dimensions.0, dimensions.1), frames))
    }

    fn invalidate_cache(&mut self) {
        self.frame_index = 0;
        self.preload_adjacent();
    }

    fn select_image(&mut self, index: usize) {
        if index == self.current || index >= self.paths.len() {
            return;
        }
        self.current = index;
        self.frame_index = 0;
        self.current_image_size = (0, 0);
        self.error = None;
        self.preload_adjacent();
        if !self.view_locked {
            self.fit_view();
        } else {
            self.clamp_current_pan();
        }
    }

    fn reload_current(&mut self) {
        if self.current >= self.paths.len() {
            return;
        }
        self.cache_stamps.remove(&self.current);
        self.image_cache.retain(|key, _| key.0 != self.current);
        self.animations.retain(|key, _| key.0 != self.current);
        self.failed_images.remove(&self.current);
        self.frame_index = 0;
        self.current_image_size = (0, 0);
        self.error = None;
        self.preload_adjacent();
        if !self.view_locked {
            self.fit_view();
        } else {
            self.clamp_current_pan();
        }
    }

    fn viewport_size(&self) -> iced::Size {
        iced::Size::new(
            self.window_size.0 as f32,
            (self.window_size.1 as f32 - STATUS_BAR_HEIGHT).max(0.0),
        )
    }

    fn fit_scale(&self) -> Option<f32> {
        let (image_width, image_height) = self.current_image_size;
        let viewport = self.viewport_size();
        if image_width == 0 || image_height == 0 || viewport.width == 0.0 || viewport.height == 0.0
        {
            return None;
        }

        Some(
            (viewport.width / image_width as f32)
                .min(viewport.height / image_height as f32)
                .min(self.max_scale),
        )
    }

    fn minimum_scale(&self) -> f32 {
        self.fit_scale()
            .unwrap_or(self.min_scale)
            .min(self.min_scale)
    }

    fn clamp_current_pan(&mut self) {
        let pan = ImageCanvas::clamp_pan(
            Point::new(self.pan_offset.0, self.pan_offset.1),
            self.scale,
            iced::Size::new(
                self.current_image_size.0 as f32,
                self.current_image_size.1 as f32,
            ),
            self.viewport_size(),
        );
        self.pan_offset = (pan.x, pan.y);
    }

    fn set_scale(&mut self, scale: f32) {
        self.scale = scale.clamp(self.minimum_scale(), self.max_scale);
        self.zoom_percent = (self.scale * 100.0).round() as u32;
        self.clamp_current_pan();
    }

    fn fit_view(&mut self) {
        let scale = self.fit_scale().unwrap_or(1.0);
        self.scale = scale;
        self.zoom_percent = (scale * 100.0).round() as u32;
        self.pan_offset = (0.0, 0.0);
    }

    fn run_command(&mut self, command: &str) -> Task<Message> {
        match parse_command(command) {
            Ok(Command::Goto(index)) => self.update(Message::GoTo(index)),
            Ok(Command::Next) => self.update(Message::Next),
            Ok(Command::Prev) => self.update(Message::Prev),
            Ok(Command::Reload) => self.update(Message::Reload),
            Ok(Command::Quit) => self.update(Message::Close),
            Ok(Command::Overlay) => self.update(Message::ToggleInfo),
            Ok(Command::Fullscreen) => self.update(Message::ToggleFullscreen),
            Ok(Command::ZoomActual) => self.update(Message::ActualSize),
            Ok(Command::ZoomFit) => self.update(Message::FitWindow),
            Ok(Command::Background(value)) => {
                match parse_background(&value) {
                    Ok(background) => {
                        if let Background::Solid(color) = background {
                            self.solid_background = color;
                        }
                        self.background = background;
                        self.error = None;
                    }
                    Err(error) => self.error = Some(error),
                }
                Task::none()
            }
            Err(error) => {
                self.error = Some(error);
                Task::none()
            }
        }
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Next | Message::SlideshowTick => {
                if matches!(message, Message::SlideshowTick) && !self.slideshow_active {
                    return Task::none();
                }
                let count = self.paths.len();
                if count > 0 {
                    if self.current + 1 < count {
                        self.select_image(self.current + 1);
                    } else if self.loop_enabled {
                        self.select_image(0);
                    } else if matches!(message, Message::SlideshowTick) {
                        self.slideshow_active = false;
                    }
                }
                Task::none()
            }
            Message::Prev => {
                if self.current > 0 {
                    self.select_image(self.current - 1);
                } else if self.loop_enabled && !self.paths.is_empty() {
                    self.select_image(self.paths.len() - 1);
                }
                Task::none()
            }
            Message::GoToFirst => {
                self.select_image(0);
                Task::none()
            }
            Message::GoToLast => {
                if let Some(last) = self.paths.len().checked_sub(1) {
                    self.select_image(last);
                }
                Task::none()
            }
            Message::GoTo(index) => {
                if index == 0 || index > self.paths.len() {
                    self.error = Some(format!(
                        "Image {index} is out of range (1..={})",
                        self.paths.len()
                    ));
                } else {
                    self.error = None;
                    self.select_image(index - 1);
                    if let Some(error) = self.failed_images.get(&self.current) {
                        self.error = Some(error.clone());
                    }
                }
                Task::none()
            }
            Message::ToggleLoop => {
                self.loop_enabled = !self.loop_enabled;
                Task::none()
            }
            Message::ToggleInfo => {
                self.show_info = !self.show_info;
                Task::none()
            }
            Message::CycleBackground => {
                self.background = match self.background {
                    Background::Checker => Background::Solid(self.solid_background),
                    Background::Solid(_) => Background::Checker,
                };
                Task::none()
            }
            Message::ToggleAntialias => {
                self.antialias = !self.antialias;
                Task::none()
            }
            Message::OpenCommand => {
                self.command_input = Some(String::new());
                self.error = None;
                iced::widget::operation::focus(COMMAND_INPUT_ID)
            }
            Message::CommandInput(input) => {
                if self.command_input.is_some() {
                    self.command_input = Some(input);
                }
                Task::none()
            }
            Message::ExecuteCommand => {
                let Some(command) = self.command_input.take() else {
                    return Task::none();
                };
                self.run_command(&command)
            }
            Message::CancelCommand => {
                self.command_input = None;
                Task::none()
            }
            Message::RunCommand(command) => self.run_command(&command),
            Message::Ipc(command) => self.update(match command {
                lychee_ipc::Command::Next => Message::Next,
                lychee_ipc::Command::Prev => Message::Prev,
                lychee_ipc::Command::Goto(index) => Message::GoTo(index),
                lychee_ipc::Command::Reload => Message::Reload,
                lychee_ipc::Command::Close => Message::Close,
            }),
            Message::PollFiles => {
                if let Some(path) = self.paths.get(self.current)
                    && file_stamp(path) != self.current_stamp
                {
                    self.reload_current();
                }
                match self.bindings.reload() {
                    Ok(true) => self.error = self.failed_images.get(&self.current).cloned(),
                    Err(error) => self.error = Some(error),
                    Ok(false) => {}
                }
                Task::none()
            }
            Message::Reload => {
                self.reload_current();
                Task::none()
            }
            Message::ToggleAnimation => {
                self.animation_paused = !self.animation_paused;
                Task::none()
            }
            Message::NextFrame => {
                if let Some(frames) =
                    self.animations
                        .get(&(self.current, self.rotation, self.flip_h, self.flip_v))
                {
                    self.frame_index = (self.frame_index + 1) % frames.len();
                }
                Task::none()
            }
            Message::AnimationTick => {
                if !self.animation_paused {
                    let key = (self.current, self.rotation, self.flip_h, self.flip_v);
                    if let Some(frames) = self.animations.get(&key) {
                        self.frame_index = (self.frame_index + 1) % frames.len();
                    }
                }
                Task::none()
            }
            Message::ZoomIn => {
                self.set_scale(self.scale * (1.0 + self.scale_step));
                self.view_locked = true;
                Task::none()
            }
            Message::ZoomOut => {
                self.set_scale(self.scale / (1.0 + self.scale_step));
                self.view_locked = true;
                Task::none()
            }
            Message::ActualSize => {
                self.scale = 1.0;
                self.zoom_percent = 100;
                self.pan_offset = (0.0, 0.0);
                self.view_locked = true;
                Task::none()
            }
            Message::FitWindow | Message::ResetView => {
                self.view_locked = false;
                self.fit_view();
                Task::none()
            }
            Message::WindowResized(width, height) => {
                self.window_size = (width, height);
                if !self.view_locked {
                    self.fit_view();
                } else {
                    self.clamp_current_pan();
                }
                Task::none()
            }
            Message::Pan(dx, dy) => {
                self.pan_offset.0 += dx as f32;
                self.pan_offset.1 += dy as f32;
                self.clamp_current_pan();
                self.view_locked = true;
                Task::none()
            }
            Message::CanvasPan(pan_offset) => {
                self.pan_offset = (pan_offset.x, pan_offset.y);
                self.clamp_current_pan();
                self.view_locked = true;
                Task::none()
            }
            Message::CanvasZoom { scale, pan_offset } => {
                self.pan_offset = (pan_offset.x, pan_offset.y);
                self.set_scale(scale);
                self.view_locked = true;
                Task::none()
            }
            Message::RotateCW | Message::RotateCCW => {
                self.rotation = (self.rotation
                    + if matches!(message, Message::RotateCW) {
                        90
                    } else {
                        270
                    })
                    % 360;
                self.invalidate_cache();
                if !self.view_locked {
                    self.fit_view();
                } else {
                    self.clamp_current_pan();
                }
                Task::none()
            }
            Message::FlipHorizontal | Message::FlipVertical => {
                if matches!(message, Message::FlipHorizontal) {
                    self.flip_h = !self.flip_h;
                } else {
                    self.flip_v = !self.flip_v;
                }
                self.invalidate_cache();
                self.clamp_current_pan();
                Task::none()
            }
            Message::ResetTransform => {
                self.rotation = 0;
                self.flip_h = false;
                self.flip_v = false;
                self.invalidate_cache();
                self.view_locked = false;
                self.fit_view();
                Task::none()
            }
            Message::ToggleFullscreen => {
                self.fullscreen = !self.fullscreen;
                Self::set_fullscreen(self.fullscreen)
            }
            Message::ToggleSlideshow => {
                self.slideshow_active = !self.slideshow_active;
                Task::none()
            }
            Message::AdjustSlideshowDelay(delta) => {
                self.slideshow_interval = self
                    .slideshow_interval
                    .saturating_add_signed(delta)
                    .clamp(1, MAX_SLIDESHOW_INTERVAL_SECS);
                Task::none()
            }
            Message::Close => iced::exit(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use iced::Color;
    use lychee_widgets::Background;

    use super::{App, Message, parse_command};
    use crate::keybindings::Bindings;

    fn app_with_image(image_size: (u32, u32)) -> App {
        App {
            paths: vec!["missing-image".to_owned()],
            current: 0,
            image_cache: HashMap::new(),
            cache_stamps: HashMap::new(),
            animations: HashMap::new(),
            frame_index: 0,
            animation_paused: false,
            fullscreen: false,
            slideshow_active: false,
            slideshow_interval: 5,
            scale: 1.0,
            min_scale: 0.1,
            max_scale: 100.0,
            scale_step: 0.04,
            zoom_percent: 100,
            pan_offset: (0.0, 0.0),
            view_locked: false,
            rotation: 0,
            flip_h: false,
            flip_v: false,
            window_size: (800, 600),
            current_image_size: image_size,
            loop_enabled: true,
            show_info: false,
            background: Background::Checker,
            solid_background: Color::BLACK,
            antialias: true,
            command_input: None,
            error: None,
            failed_images: HashMap::new(),
            current_stamp: None,
            socket: None,
            bindings: Bindings::from_default_config().0,
        }
    }

    struct Pictures(PathBuf);

    impl Pictures {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "lychee-core-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn image(&self, name: &str, dimensions: (u32, u32)) -> String {
            let path = self.0.join(name);
            image::RgbaImage::from_pixel(
                dimensions.0,
                dimensions.1,
                image::Rgba([20, 100, 150, 255]),
            )
            .save(&path)
            .unwrap();
            path.into_os_string().into_string().unwrap()
        }
    }

    impl Drop for Pictures {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn empty_set_reports_goto_failure_and_stays_navigable() {
        let mut app = app_with_image((0, 0));
        app.paths.clear();
        let _ = app.update(Message::Next);
        let _ = app.update(Message::GoTo(1));
        assert_eq!(app.current, 0);
        assert!(app.error.as_deref().unwrap().contains("out of range"));
    }

    #[test]
    fn fit_view_allows_scales_below_the_interactive_floor() {
        let mut app = app_with_image((20_000, 15_000));
        app.fit_view();
        assert!((app.scale - 0.0376).abs() < f32::EPSILON);
        assert!(app.scale < app.min_scale);
    }

    #[test]
    fn keyboard_pan_keeps_part_of_the_image_visible() {
        let mut app = app_with_image((400, 300));
        let _ = app.update(Message::Pan(10_000, -10_000));
        assert_eq!(app.pan_offset, (600.0, -432.0));
    }

    #[test]
    fn slideshow_delay_never_wraps_or_reaches_zero() {
        let mut app = app_with_image((400, 300));
        app.slideshow_interval = super::MAX_SLIDESHOW_INTERVAL_SECS;
        let _ = app.update(Message::AdjustSlideshowDelay(i64::MAX));
        assert_eq!(app.slideshow_interval, super::MAX_SLIDESHOW_INTERVAL_SECS);
        let _ = app.update(Message::AdjustSlideshowDelay(i64::MIN));
        assert_eq!(app.slideshow_interval, 1);
    }

    #[test]
    fn loop_and_slideshow_respect_boundaries_and_reset_fit() {
        let pictures = Pictures::new();
        let mut app = app_with_image((0, 0));
        app.paths = vec![
            pictures.image("first.png", (400, 300)),
            pictures.image("second.png", (1600, 1200)),
        ];
        app.reload_current();
        assert_eq!(app.current_image_size, (400, 300));
        let _ = app.update(Message::ToggleLoop);
        let _ = app.update(Message::Prev);
        assert_eq!(app.current, 0);
        // The next image was preloaded; navigation must not show stale pixels.
        pictures.image("second.png", (1800, 1200));
        let _ = app.update(Message::Next);
        assert_eq!(app.current_image_size, (1800, 1200));
        assert!(app.scale < 1.0);
        let _ = app.update(Message::ToggleSlideshow);
        let _ = app.update(Message::SlideshowTick);
        assert_eq!(app.current, 1);
        assert!(!app.slideshow_active);
        let _ = app.update(Message::ToggleLoop);
        let _ = app.update(Message::Prev);
        let _ = app.update(Message::Prev);
        assert_eq!(app.current, 1);
    }

    #[test]
    fn commands_validate_indices_and_background_without_corrupting_state() {
        let pictures = Pictures::new();
        let mut app = app_with_image((0, 0));
        app.paths = vec![
            pictures.image("first.png", (640, 480)),
            pictures.image("second.png", (1280, 720)),
        ];
        app.reload_current();
        let _ = app.run_command("goto 2");
        assert_eq!(app.current, 1);
        let _ = app.run_command("goto 0");
        assert_eq!(app.current, 1);
        assert!(app.error.is_some());
        let _ = app.run_command("background #aabbcc");
        assert_eq!(
            app.background,
            Background::Solid(Color::from_rgb8(0xaa, 0xbb, 0xcc))
        );
        let _ = app.update(Message::CycleBackground);
        assert_eq!(app.background, Background::Checker);
        let _ = app.update(Message::CycleBackground);
        assert_eq!(
            app.background,
            Background::Solid(Color::from_rgb8(0xaa, 0xbb, 0xcc))
        );
        let _ = app.run_command("background violet");
        assert_eq!(
            app.background,
            Background::Solid(Color::from_rgb8(0xaa, 0xbb, 0xcc))
        );
        assert!(parse_command("zoom actual extra").is_err());
    }

    #[test]
    fn modified_file_reloads_and_decode_errors_recover() {
        let pictures = Pictures::new();
        let mut app = app_with_image((0, 0));
        app.paths = vec![pictures.image("changing.png", (10, 10))];
        app.reload_current();
        assert_eq!(app.current_image_size, (10, 10));
        pictures.image("changing.png", (30, 20));
        let _ = app.update(Message::PollFiles);
        assert_eq!(app.current_image_size, (30, 20));
        fs::write(&app.paths[0], b"not an image").unwrap();
        let _ = app.update(Message::PollFiles);
        assert!(app.failed_images.contains_key(&0));
        pictures.image("changing.png", (25, 15));
        let _ = app.update(Message::PollFiles);
        assert_eq!(app.current_image_size, (25, 15));
        assert!(!app.failed_images.contains_key(&0));
    }

    #[test]
    fn still_image_rotation_and_frame_step_preserve_display() {
        let pictures = Pictures::new();
        let mut app = app_with_image((0, 0));
        app.paths = vec![pictures.image("still.png", (3, 5))];
        app.reload_current();
        assert_eq!(app.current_image_size, (3, 5));
        let _ = app.update(Message::RotateCW);
        assert_eq!(app.current_image_size, (5, 3));
        let _ = app.update(Message::NextFrame);
        assert_eq!(app.current, 0);
        assert_eq!(app.current_image_size, (5, 3));
    }

    #[test]
    fn gif_frames_advance_pause_and_step_without_changing_image_index() {
        let pictures = Pictures::new();
        let path = pictures.0.join("animated.gif");
        let frames = [([255, 0, 0, 255], 100), ([0, 255, 0, 255], 120)]
            .into_iter()
            .map(|(rgba, delay)| {
                image::Frame::from_parts(
                    image::RgbaImage::from_pixel(2, 2, image::Rgba(rgba)),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(delay, 1),
                )
            });
        image::codecs::gif::GifEncoder::new(fs::File::create(&path).unwrap())
            .encode_frames(frames)
            .unwrap();

        let mut app = app_with_image((0, 0));
        app.paths = vec![path.into_os_string().into_string().unwrap()];
        app.reload_current();
        let key = (app.current, app.rotation, app.flip_h, app.flip_v);
        assert_eq!(app.animations.get(&key).unwrap().len(), 2);
        assert_eq!(app.animations.get(&key).unwrap()[0].delay.as_millis(), 100);
        let _ = app.update(Message::AnimationTick);
        assert_eq!(app.frame_index, 1);
        let _ = app.update(Message::ToggleAnimation);
        let _ = app.update(Message::AnimationTick);
        assert_eq!(app.frame_index, 1);
        let _ = app.update(Message::NextFrame);
        assert_eq!(app.frame_index, 0);
        assert_eq!(app.current, 0);
    }

    #[test]
    fn navigation_keeps_only_current_and_adjacent_images_cached() {
        let pictures = Pictures::new();
        let mut app = app_with_image((0, 0));
        app.paths = (0..6)
            .map(|index| pictures.image(&format!("{index}.png"), (4, 4)))
            .collect();
        app.reload_current();

        for index in 1..app.paths.len() {
            let _ = app.update(Message::Next);
            assert_eq!(app.current, index);
            assert!(
                app.image_cache
                    .keys()
                    .all(|(cached, ..)| cached.abs_diff(index) <= 1)
            );
        }
    }
}
