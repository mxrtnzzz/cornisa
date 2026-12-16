//! Drawing. Two layers on the Windows compositor:
//!  1. the system's live blur of whatever is behind the bar (shown only when needed), and
//!  2. our Direct2D surface: refracted wallpaper, light rims, icons and text.

use crate::lens;
use crate::calendar::ROWS;
use crate::popup::{Body, Hit, Page, Player, Popup, Quick};
use cornisa_shell::battery::Battery;
use cornisa_shell::net::{Attempt, Link, Net, Switch};
use std::collections::HashMap;
use cornisa_config::{Config, Glass, GlassStyle};
use cornisa_shell::Pixels;
use windows::core::{w, Interface, Result, PCWSTR};
use windows::Win32::Foundation::{HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::WinRT::Composition::{ICompositorDesktopInterop, ICompositorInterop};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionRoundedRectangleGeometry, CompositionStretch, Compositor, ContainerVisual, SpriteVisual,
};
use windows_numerics::{Matrix3x2, Vector2, Vector3};

/// Room around the bar for its shadow, logical pixels.
pub const SHADOW: f32 = 14.0;
/// Least space between an application's name and its volume.
const VOLUME_GAP: f32 = 16.0;
/// Icon size in logical pixels.
pub const ICON: f32 = 28.0;

/// A rectangle in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
    fn rounded(&self, r: f32) -> D2D1_ROUNDED_RECT {
        D2D1_ROUNDED_RECT { rect: self.d2d(), radiusX: r, radiusY: r }
    }
    pub fn inset(&self, d: f32) -> Rect {
        Rect { x: self.x + d, y: self.y + d, w: self.w - 2.0 * d, h: self.h - 2.0 * d }
    }
}

pub struct IconDraw<'a> {
    pub bitmap: Option<&'a ID2D1Bitmap1>,
    pub cell: Rect,
    pub scale: f32,
    pub hover: f32,
    pub opacity: f32,
    pub active: bool,
    /// Open windows, and whether any of them is on screen.
    pub windows: usize,
    pub on_screen: bool,
    /// 0 to 1: a window of it asks for the user.
    pub call: f32,
    /// Shown when there is no icon.
    pub letter: char,
}

pub struct Scene<'a> {
    pub bar: Rect,
    /// 1 = refracted wallpaper, 0 = the system's live blur.
    pub lens: f32,
    pub light: (f32, f32),
    pub light_strength: f32,
    pub blob: Rect,
    pub icons: Vec<IconDraw<'a>>,
    pub separators: Vec<f32>,
    pub widgets: Vec<WidgetDraw<'a>>,
    pub buttons: Vec<Button>,
    pub clock_hover: f32,
    /// Highlight behind the clock.
    pub clock_area: Rect,
    pub clock: Rect,
    pub time: &'a str,
    pub date: &'a str,
    pub popup: Option<PopupDraw<'a>>,
}

pub enum WidgetBody<'a> {
    Music {
        title: &'a str,
        artist: &'a str,
        art: Option<&'a ID2D1Bitmap1>,
        playing: bool,
        /// Which of previous, play and next the player allows.
        enabled: [bool; 3],
        /// The button under the pointer.
        hot: Option<usize>,
    },
    Meter { label: &'static str, value: Option<f32> },
}

pub struct WidgetDraw<'a> {
    pub at: Rect,
    pub hover: f32,
    /// Fades while it opens or closes.
    pub opacity: f32,
    pub body: WidgetBody<'a>,
}

/// Buttons of the music widget, which take the place of the title while the pointer is on it.
pub fn music_buttons(at: Rect) -> [Rect; 3] {
    let left = at.x + 46.0;
    let w = (at.w - 46.0 - 6.0) / 3.0;
    [0.0, 1.0, 2.0].map(|i| Rect { x: left + w * i + (w - 34.0) / 2.0, y: at.y + (at.h - 34.0) / 2.0, w: 34.0, h: 34.0 })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CellLook {
    Title,
    /// Big icon with its name below.
    Tile,
    /// Small icon with its name beside it.
    Row,
}

pub struct StartCell<'a> {
    pub at: Rect,
    pub look: CellLook,
    pub title: &'a str,
    pub sub: &'a str,
    pub icon: Option<&'a ID2D1Bitmap1>,
    pub glyph: Option<&'static str>,
    pub lit: bool,
    /// What Enter opens.
    pub chosen: bool,
}

/// Place, text, and whether the pointer is on it.
pub type MenuRow<'a> = (Rect, &'a str, bool);

pub struct StartScene<'a> {
    pub panel: Rect,
    pub field: Rect,
    pub query: &'a str,
    pub selected: bool,
    pub cells: Vec<StartCell<'a>>,
    /// The part that scrolls, and its scroll bar.
    pub view: Rect,
    pub bar: Option<Rect>,
    pub user: &'a str,
    pub user_at: Rect,
    pub user_lit: bool,
    pub power_at: Rect,
    pub power_lit: bool,
    pub menu: Option<(Rect, Vec<MenuRow<'a>>)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Font {
    Title,
    Strong,
    Row,
    /// Several lines.
    Body,
    Small,
    /// Centred.
    Day,
    Glyph,
    /// A bigger one.
    Symbol,
    /// The desktop clock.
    Clock,
    /// Big figures of the desktop widgets.
    Large,
    /// Small and centred: a name under an icon.
    Caption,
    /// A widget's heading: small and semibold.
    Header,
    /// A colour emoji, big.
    Emoji,
    /// Big figures at the right: a percentage.
    Figure,
    /// A figure in the middle of a gauge.
    Gauge,
    /// A song's name, centred and strong.
    Headline,
    /// The symbols of the music's buttons, solid, and the bigger one in the middle.
    Control,
    BigControl,
    /// A plain symbol of the sky.
    Sky,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ink {
    White(f32),
    /// Text on white.
    Dark,
    Red,
    Colour(f32, f32, f32),
    /// Black, this strong.
    Shade(f32),
    /// White, this strong, whatever the glass: for what lies on a picture.
    Bright(f32),
}

/// What the simpler windows are made of, in drawing order.
pub enum Piece {
    /// A filled shape and its corner radius.
    Fill(Rect, f32, Ink),
    Edge(Rect, f32, Ink),
    /// Part of a circle's line, from the top and clockwise, in its square: how much of it (0 to 1), how thick.
    Ring(Rect, f32, f32, Ink),
    /// A darkening that grows downwards, from this strong at the top to this strong at the bottom, with rounded corners.
    Fade(Rect, f32, f32, f32),
    /// Liquid Glass over a picture: the picture blurred (laid as over `whole`) shows through `shape`, lightened, with a
    /// bright rim at the top and a soft shadow under it.
    Lens(ID2D1Bitmap1, Rect, Rect, f32),
    Text(String, Font, Rect, Ink),
    /// Fills its place, with rounded corners.
    Picture(ID2D1Bitmap1, Rect, f32),
    Icon(ID2D1Bitmap1, Rect),
    Clip(Rect),
    Unclip,
}

/// Stands for the Start button, which is drawn and not a letter of the icon font.
pub const START: &str = "start";

/// A round button of the system area.
pub struct Button {
    pub at: Rect,
    pub glyph: &'static str,
    pub hover: f32,
    /// Its panel is open.
    pub lit: bool,
}

pub fn net_glyph(n: &Net) -> &'static str {
    match n.link {
        Link::None => "\u{f384}",
        Link::Wired => "\u{e839}",
        Link::Wifi(bars) => wifi_glyph(bars),
    }
}

fn wifi_glyph(bars: u8) -> &'static str {
    match bars {
        0 | 1 => "\u{e872}",
        2 => "\u{e873}",
        3 => "\u{e874}",
        _ => "\u{e701}",
    }
}

/// Eleven pictures, from empty to full, with and without the lightning.
pub fn battery_glyph(b: &Battery) -> &'static str {
    const ALONE: [&str; 11] = [
        "\u{e850}", "\u{e851}", "\u{e852}", "\u{e853}", "\u{e854}", "\u{e855}", "\u{e856}", "\u{e857}", "\u{e858}", "\u{e859}",
        "\u{e83f}",
    ];
    const PLUGGED: [&str; 11] = [
        "\u{e85a}", "\u{e85b}", "\u{e85c}", "\u{e85d}", "\u{e85e}", "\u{e85f}", "\u{e860}", "\u{e861}", "\u{e862}", "\u{e83e}",
        "\u{ea93}",
    ];
    let level = (b.percent.min(100) as usize + 5) / 10;
    if b.plugged { PLUGGED[level] } else { ALONE[level] }
}

pub fn sound_glyph(level: Option<(f32, bool)>) -> &'static str {
    match level {
        None | Some((_, true)) => "\u{e74f}",
        Some((v, _)) if v < 0.005 => "\u{e992}",
        Some((v, _)) if v < 0.34 => "\u{e993}",
        Some((v, _)) if v < 0.67 => "\u{e994}",
        Some(_) => "\u{e995}",
    }
}

pub struct PopupDraw<'a> {
    pub popup: &'a Popup,
    pub rect: Rect,
    /// Icon for the cards of windows without a picture.
    pub icon: Option<&'a ID2D1Bitmap1>,
    pub tray: &'a HashMap<u64, (u32, Option<ID2D1Bitmap1>)>,
    /// Album cover.
    pub art: Option<&'a ID2D1Bitmap1>,
}

pub struct Renderer {
    d3d: ID3D11Device,
    ctx: ID2D1DeviceContext,
    swap: IDXGISwapChain1,
    dwrite: IDWriteFactory,
    time_font: IDWriteTextFormat,
    date_font: IDWriteTextFormat,
    letter_font: IDWriteTextFormat,
    name_font: IDWriteTextFormat,
    row_font: IDWriteTextFormat,
    glyph_font: IDWriteTextFormat,
    symbol_font: IDWriteTextFormat,
    day_font: IDWriteTextFormat,
    title_font: IDWriteTextFormat,
    small_font: IDWriteTextFormat,
    caption_font: IDWriteTextFormat,
    header_font: IDWriteTextFormat,
    emoji_font: IDWriteTextFormat,
    figure_font: IDWriteTextFormat,
    gauge_font: IDWriteTextFormat,
    headline_font: IDWriteTextFormat,
    control_font: IDWriteTextFormat,
    big_control_font: IDWriteTextFormat,
    sky_font: IDWriteTextFormat,
    search_font: IDWriteTextFormat,
    tile_font: IDWriteTextFormat,
    song_font: IDWriteTextFormat,
    body_font: IDWriteTextFormat,
    label_font: IDWriteTextFormat,
    clock_font: IDWriteTextFormat,
    large_font: IDWriteTextFormat,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    acrylic: SpriteVisual,
    acrylic_shape: CompositionRoundedRectangleGeometry,
    panel: SpriteVisual,
    panel_shape: CompositionRoundedRectangleGeometry,
    scale: f32,
    glass: Glass,
    /// Wallpaper behind the bottom of the window, and where it starts, px.
    strip: Option<ID2D1Bitmap1>,
    strip_top: f32,
    /// Another program draws the wallpaper: show it through as it is.
    live: bool,
    /// How light the wallpaper behind is on average, 0 to 1, when it is known.
    behind: Option<f32>,
    baked: Option<Baked>,
}

/// Costly images, rebuilt only when the bar's size or the wallpaper changes.
struct Baked {
    bar: Rect, radius: f32,
    lens: Option<ID2D1Bitmap1>,
    /// The wallpaper or the blur changed: only the lens has to be made again.
    stale: bool,
    map: ID2D1Bitmap1,
    shadow: ID2D1Bitmap1,
}

thread_local! {
    /// What is drawn now sits on light glass: "white" ink is dark, so it can be read.
    static DARK_INK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Draws with dark ink while it lives, when `dark`.
struct InkGuard;

impl InkGuard {
    fn new(dark: bool) -> Self {
        DARK_INK.set(dark);
        InkGuard
    }
}

impl Drop for InkGuard {
    fn drop(&mut self) {
        DARK_INK.set(false);
    }
}

/// The ink of words and symbols: white, or nearly black on light glass.
fn white(a: f32) -> D2D1_COLOR_F {
    if DARK_INK.get() {
        D2D1_COLOR_F { r: 0.06, g: 0.06, b: 0.08, a: (a * 1.1).min(1.0) }
    } else {
        D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a }
    }
}

/// Text on what is drawn "white": dark, or white when the ink is dark and that white is dark too.
fn on_white(a: f32) -> D2D1_COLOR_F {
    if DARK_INK.get() {
        D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a }
    } else {
        D2D1_COLOR_F { r: 0.035, g: 0.035, b: 0.043, a }
    }
}

/// The bar's glass came out light: the menus are made light too, so they all match.
static LIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn light() -> bool {
    LIGHT.load(std::sync::atomic::Ordering::Relaxed)
}

/// Average lightness of a picture, 0 to 1, from a sample of its pixels.
fn lightness(p: &Pixels) -> f32 {
    let (mut sum, mut n) = (0.0, 0.0);
    for c in p.data.as_chunks::<4>().0.iter().step_by(7) {
        sum += 0.0722 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.2126 * c[2] as f32;
        n += 1.0;
    }
    if n > 0.0 { sum / n / 255.0 } else { 0.0 }
}

/// Something asks for the user.
fn amber(a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: 1.0, g: 0.62, b: 0.16, a }
}

fn black(a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a }
}

impl Renderer {
    pub fn new(hwnd: HWND, compositor: &Compositor, size: (u32, u32), scale: f32, cfg: &Config) -> Result<Self> {
        unsafe {
            let (d3d, d2d) = shared_device()?;
            let dxgi: IDXGIDevice = d3d.cast()?;
            let ctx = d2d.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            ctx.SetDpi(96.0 * scale, 96.0 * scale);
            // ClearType needs an opaque background; ours is not.
            ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);

            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: size.0,
                Height: size.1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };
            let dxgi_factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            let swap = dxgi_factory.CreateSwapChainForComposition(&dxgi, &desc, None)?;

            let target = compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, true)?;
            let root = compositor.CreateContainerVisual()?;
            root.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
            target.SetRoot(&root)?;

            let blur = || -> Result<_> {
                let visual = compositor.CreateSpriteVisual()?;
                visual.SetBrush(&compositor.CreateHostBackdropBrush()?)?;
                let shape = compositor.CreateRoundedRectangleGeometry()?;
                visual.SetClip(&compositor.CreateGeometricClipWithGeometry(&shape)?)?;
                visual.SetIsVisible(false)?;
                Ok((visual, shape))
            };
            let (acrylic, acrylic_shape) = blur()?;
            let (panel, panel_shape) = blur()?;

            let surface = compositor.cast::<ICompositorInterop>()?.CreateCompositionSurfaceForSwapChain(&swap)?;
            let brush = compositor.CreateSurfaceBrushWithSurface(&surface)?;
            brush.SetStretch(CompositionStretch::None)?;
            brush.SetHorizontalAlignmentRatio(0.0)?;
            brush.SetVerticalAlignmentRatio(0.0)?;
            let content = compositor.CreateSpriteVisual()?;
            content.SetBrush(&brush)?;
            content.SetSize(Vector2 { X: size.0 as f32, Y: size.1 as f32 })?;
            root.Children()?.InsertAtBottom(&acrylic)?;
            root.Children()?.InsertAtBottom(&panel)?;
            root.Children()?.InsertAtTop(&content)?;

            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = |family: PCWSTR, size: f32, weight, align| -> Result<IDWriteTextFormat> {
                let f = dwrite.CreateTextFormat(
                    family,
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("es-ES"),
                )?;
                f.SetTextAlignment(align)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
                f.SetTrimming(&trim, &dwrite.CreateEllipsisTrimmingSign(&f)?)?;
                Ok(f)
            };
            let font = |size, weight, align| format(w!("Segoe UI Variable Text"), size, weight, align);
            let (normal, centred) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_CENTER);
            let tile_font = font(11.5, normal, centred)?;
            tile_font.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            tile_font.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
            let body_font = font(12.5, normal, DWRITE_TEXT_ALIGNMENT_LEADING)?;
            body_font.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            body_font.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
            Ok(Self {
                d3d,
                body_font,
                tile_font,
                search_font: font(15.0, normal, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                time_font: font(14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
                date_font: font(11.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
                letter_font: font(16.0, DWRITE_FONT_WEIGHT_BOLD, centred)?,
                name_font: font(12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, centred)?,
                row_font: font(13.0, normal, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                glyph_font: format(w!("Segoe Fluent Icons"), 10.0, normal, centred)?,
                symbol_font: format(w!("Segoe Fluent Icons"), 16.0, normal, centred)?,
                day_font: font(13.0, normal, centred)?,
                title_font: font(14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                small_font: font(11.5, normal, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                caption_font: font(11.5, normal, centred)?,
                header_font: font(13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                emoji_font: format(w!("Segoe UI Emoji"), 44.0, normal, centred)?,
                figure_font: font(12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
                gauge_font: format(w!("Segoe UI Variable Display"), 18.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, centred)?,
                headline_font: format(w!("Segoe UI Variable Display"), 17.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, centred)?,
                control_font: format(w!("Segoe UI Symbol"), 19.0, normal, centred)?,
                big_control_font: format(w!("Segoe UI Symbol"), 27.0, normal, centred)?,
                sky_font: format(w!("Segoe UI Symbol"), 26.0, normal, centred)?,
                song_font: font(12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                label_font: font(10.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, centred)?,
                clock_font: format(w!("Segoe UI Variable Display"), 60.0, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                large_font: format(w!("Segoe UI Variable Display"), 44.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                ctx,
                swap,
                dwrite,
                _target: target,
                root,
                acrylic,
                acrylic_shape,
                panel,
                panel_shape,
                scale,
                glass: cfg.glass.clone(),
                strip: None,
                strip_top: 0.0,
                live: false,
                behind: None,
                baked: None,
            })
        }
    }

    /// Slide the whole bar down (logical px) and fade it. The compositor does it: nothing is redrawn.
    pub fn set_slide(&self, down: f32, opacity: f32) -> Result<()> {
        self.root.SetOffset(Vector3 { X: 0.0, Y: down * self.scale, Z: 0.0 })?;
        self.root.SetOpacity(opacity)
    }

    pub fn bitmap(&self, p: &Pixels) -> Result<ID2D1Bitmap1> {
        let size = D2D_SIZE_U { width: p.width, height: p.height };
        unsafe { self.ctx.CreateBitmap(size, Some(p.data.as_ptr() as *const _), p.width * 4, &props(96.0, false)) }
    }

    /// `top`: where the strip starts in the window, px.
    pub fn set_wallpaper(&mut self, strip: Option<&Pixels>, top: i32, live: bool) {
        self.live = live;
        self.strip_top = top as f32;
        self.behind = strip.map(lightness);
        self.strip = strip.and_then(|p| self.bitmap(p).ok());
        self.baked = None;
    }

    pub fn set_softness(&mut self, v: f32) {
        self.glass.set_softness(v);
        self.backdrop_changed();
    }

    pub fn set_glass(&mut self, glass: &Glass) {
        self.glass = glass.clone();
        self.baked = None;
    }

    pub fn backdrop_changed(&mut self) {
        if let Some(b) = &mut self.baked {
            b.stale = true;
        }
    }

    pub fn device(&self) -> &ID3D11Device {
        &self.d3d
    }

    /// Use a live picture of the wallpaper, which starts at `top` px of the window.
    pub fn set_live_strip(&mut self, picture: &ID3D11Texture2D, top: i32) -> Result<()> {
        let mut p = props(96.0, false);
        // The desktop is opaque, whatever its alpha channel says.
        p.pixelFormat.alphaMode = D2D1_ALPHA_MODE_IGNORE;
        self.strip = Some(unsafe { self.ctx.CreateBitmapFromDxgiSurface(&picture.cast::<IDXGISurface>()?, Some(&p))? });
        self.strip_top = top as f32;
        self.backdrop_changed();
        Ok(())
    }

    fn refracts(&self) -> bool {
        self.strip.is_some() && self.glass.style == GlassStyle::Liquid
    }

    fn width(&self, t: &str, f: &IDWriteTextFormat) -> f32 {
        let t: Vec<u16> = t.encode_utf16().collect();
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            let measured = self.dwrite.CreateTextLayout(&t, f, 1000.0, 50.0).and_then(|l| l.GetMetrics(&mut m));
            measured.map_or(60.0, |_| m.width)
        }
    }

    /// Width of the widest of the clock's two lines, in logical pixels.
    pub fn clock_width(&self, time: &str, date: &str) -> f32 {
        self.width(time, &self.time_font).max(self.width(date, &self.date_font)).ceil()
    }

    /// Width of the widest text of a name or a menu.
    pub fn popup_width(&self, body: &Body) -> f32 {
        match body {
            Body::Name(t) => self.width(t, &self.name_font).min(400.0).ceil(),
            Body::Menu(r) => r.iter().map(|r| self.width(&r.label, &self.row_font)).fold(0.0, f32::max).ceil(),
            Body::Volume { name, level } => {
                // Room for the widest state, so the panel keeps its size while the level changes.
                let state = if level.is_some() { "Silencio" } else { "Sin sonido" };
                (self.width(name, &self.title_font) + VOLUME_GAP + self.width(state, &self.time_font)).ceil()
            }
            // These have a fixed shape.
            _ => 0.0,
        }
    }

    /// Draw into a new bitmap, in physical pixels.
    fn offscreen(&self, w: u32, h: u32, draw: impl FnOnce(&ID2D1DeviceContext) -> Result<()>) -> Result<ID2D1Bitmap1> {
        unsafe {
            let c = &self.ctx;
            let bmp = c.CreateBitmap(D2D_SIZE_U { width: w, height: h }, None, 0, &props(96.0, true))?;
            c.SetTarget(&bmp);
            c.SetDpi(96.0, 96.0);
            c.BeginDraw();
            c.Clear(None);
            let drawn = draw(c);
            let ended = c.EndDraw(None, None);
            c.SetDpi(96.0 * self.scale, 96.0 * self.scale);
            c.SetTarget(None);
            drawn.and(ended).map(|_| bmp)
        }
    }

    fn bake(&mut self, bar: Rect, radius: f32) -> Result<()> {
        let same_bar = self.baked.as_ref().is_some_and(|b| b.bar == bar && b.radius == radius);
        if same_bar && self.baked.as_ref().is_some_and(|b| !b.stale) {
            return Ok(());
        }
        let (map, shadow) = match self.baked.take().filter(|_| same_bar) {
            Some(b) => (b.map, b.shadow),
            None => (self.bake_map(bar, radius)?, self.bake_shadow(bar, radius)?),
        };
        let lens = match &self.strip {
            Some(strip) if self.refracts() => Some(self.bake_lens(bar, radius, strip, &map)?),
            _ => None,
        };
        self.baked = Some(Baked { bar, radius, lens, stale: false, map, shadow });
        if same_bar {
            return Ok(());
        }

        let k = self.scale;
        let size = Vector2 { X: bar.w * k, Y: bar.h * k };
        let r = radius * k;
        self.acrylic.SetOffset(Vector3 { X: bar.x * k, Y: bar.y * k, Z: 0.0 })?;
        self.acrylic.SetSize(size)?;
        self.acrylic_shape.SetSize(size)?;
        self.acrylic_shape.SetCornerRadius(Vector2 { X: r, Y: r })
    }

    fn bake_map(&self, bar: Rect, radius: f32) -> Result<ID2D1Bitmap1> {
        let k = self.scale;
        let (w, h) = ((bar.w * k).round() as u32, (bar.h * k).round() as u32);
        let data = lens::displacement_map(w as usize, h as usize, radius * k, k);
        self.bitmap(&Pixels { width: w, height: h, data })
    }

    /// Same recipe as Luces: blur, saturate(1.8) brightness(1.06), then the rim's displacement.
    fn bake_lens(&self, bar: Rect, radius: f32, strip: &ID2D1Bitmap1, map: &ID2D1Bitmap1) -> Result<ID2D1Bitmap1> {
        let k = self.scale;
        let (w, h) = ((bar.w * k).round() as u32, (bar.h * k).round() as u32);
        let radius = radius * k;
        unsafe {
            let blur = self.ctx.CreateEffect(&CLSID_D2D1GaussianBlur)?;
            blur.SetInput(0, strip, true);
            set_f32(&blur, D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32, self.glass.blur * k)?;
            set_enum(&blur, D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32, D2D1_BORDER_MODE_HARD.0 as u32)?;

            let colour = self.ctx.CreateEffect(&CLSID_D2D1ColorMatrix)?;
            colour.SetInput(0, &blur.GetOutput()?, true);
            let bytes: Vec<u8> = saturate_matrix(1.8, 1.06).iter().flat_map(|v| v.to_ne_bytes()).collect();
            colour.SetValue(D2D1_COLORMATRIX_PROP_COLOR_MATRIX.0 as u32, D2D1_PROPERTY_TYPE_MATRIX_5X4, &bytes)?;

            // Crop to the bar first, so the displacement works in the bar's own coordinates.
            let at = Vector2 { X: -(bar.x * k).round(), Y: self.strip_top - (bar.y * k).round() };
            let image = colour.GetOutput()?;
            let cropped = self.offscreen(w, h, |c| {
                paste(c, &image, Some(at), D2D1_COMPOSITE_MODE_SOURCE_OVER);
                Ok(())
            })?;

            let disp = self.ctx.CreateEffect(&CLSID_D2D1DisplacementMap)?;
            disp.SetInput(0, &cropped, true);
            disp.SetInput(1, map, true);
            let rim = lens::bezel(w as f32, h as f32, radius, k);
            let amount = lens::amplitude(rim, self.glass.refraction / 100.0);
            set_f32(&disp, D2D1_DISPLACEMENTMAP_PROP_SCALE.0 as u32, amount)?;
            let (r, g) = (D2D1_CHANNEL_SELECTOR_R.0 as u32, D2D1_CHANNEL_SELECTOR_G.0 as u32);
            set_enum(&disp, D2D1_DISPLACEMENTMAP_PROP_X_CHANNEL_SELECT.0 as u32, r)?;
            set_enum(&disp, D2D1_DISPLACEMENTMAP_PROP_Y_CHANNEL_SELECT.0 as u32, g)?;
            let out = disp.GetOutput()?;
            self.offscreen(w, h, |c| {
                paste(c, &out, None, D2D1_COMPOSITE_MODE_SOURCE_OVER);
                Ok(())
            })
        }
    }

    /// Soft drop shadow around the bar, with the bar's own shape cut out.
    fn bake_shadow(&self, bar: Rect, radius: f32) -> Result<ID2D1Bitmap1> {
        let k = self.scale;
        let m = SHADOW * k;
        let px = Rect { x: m, y: m, w: bar.w * k, h: bar.h * k };
        let (w, h) = ((px.w + 2.0 * m).ceil() as u32, (px.h + 2.0 * m).ceil() as u32);
        unsafe {
            let shape = self.offscreen(w, h, |c| {
                c.FillRoundedRectangle(&px.rounded(radius * k), &c.CreateSolidColorBrush(&black(1.0), None)?);
                Ok(())
            })?;
            let fx = self.ctx.CreateEffect(&CLSID_D2D1Shadow)?;
            fx.SetInput(0, &shape, true);
            set_f32(&fx, D2D1_SHADOW_PROP_BLUR_STANDARD_DEVIATION.0 as u32, 4.0 * k)?;
            let soft = fx.GetOutput()?;
            let shape: ID2D1Image = shape.cast()?;
            self.offscreen(w, h, |c| {
                paste(c, &soft, Some(Vector2 { X: 0.0, Y: 2.0 * k }), D2D1_COMPOSITE_MODE_SOURCE_OVER);
                paste(c, &shape, None, D2D1_COMPOSITE_MODE_DESTINATION_OUT);
                Ok(())
            })
        }
    }

    /// Put the blur behind a panel.
    fn shape_panel(&self, at: Rect, radius: f32) -> Result<()> {
        let k = self.scale;
        let size = Vector2 { X: at.w * k, Y: at.h * k };
        self.panel.SetOffset(Vector3 { X: at.x * k, Y: at.y * k, Z: 0.0 })?;
        self.panel.SetSize(size)?;
        self.panel_shape.SetSize(size)?;
        self.panel_shape.SetCornerRadius(Vector2 { X: radius * k, Y: radius * k })
    }

    /// Height of a text of several lines, up to `max`.
    pub fn body_height(&self, t: &str, width: f32, max: f32) -> f32 {
        let t: Vec<u16> = t.encode_utf16().collect();
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            let measured = self.dwrite.CreateTextLayout(&t, &self.body_font, width, 4000.0).and_then(|l| l.GetMetrics(&mut m));
            measured.map_or(17.0, |_| m.height.ceil().min(max))
        }
    }

    /// A widget of the desktop: the bar's own glass (the blur of what is behind, the refracted wallpaper, the tint and the
    /// rims) on a card with rounded corners, and what is on it.
    pub fn draw_card(&mut self, card: Rect, radius: f32, pieces: &[Piece]) -> Result<()> {
        self.bake(card, radius)?;
        let flat = self.glass.style == GlassStyle::Flat;
        let clear = self.live && self.strip.is_none() && self.glass.style == GlassStyle::Liquid;
        let lens = if self.refracts() || clear { 1.0 } else { 0.0 };
        self.acrylic.SetIsVisible(!flat && lens < 1.0)?;
        self.acrylic.SetOpacity(1.0)?;
        self.panel.SetIsVisible(false)?;
        unsafe {
            let buffer: IDXGISurface = self.swap.GetBuffer(0)?;
            let target = self.ctx.CreateBitmapFromDxgiSurface(&buffer, Some(&props(96.0 * self.scale, true)))?;
            self.ctx.SetTarget(&target);
            self.ctx.BeginDraw();
            self.ctx.Clear(None);
            let drawn = self.draw_glass(card, radius, lens, flat, None).and_then(|_| {
                let _ink = InkGuard::new(self.light_glass());
                pieces.iter().try_for_each(|p| self.piece(p))
            });
            let ended = self.ctx.EndDraw(None, None);
            self.ctx.SetTarget(None);
            drawn.and(ended)?;
            self.swap.Present(1, DXGI_PRESENT(0)).ok()
        }
    }

    /// Is the glass light enough that white would not be read on it? The wallpaper shows through as much as the tint
    /// lets it; with a moving wallpaper behind, nothing is known of it and it is taken as dark.
    fn light_glass(&self) -> bool {
        let flat = self.glass.style == GlassStyle::Flat;
        let a = if flat { 0.94 } else { (self.glass.fill + 0.2 * self.glass.softness()).min(1.0) };
        let (r, g, b) = self.glass.rgb();
        let tint = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let behind = self.behind.unwrap_or(0.15);
        behind * (1.0 - a) + tint * a > 0.62
    }

    /// Only what is given, on nothing: the grid the desktop widgets are placed on.
    pub fn draw_plain(&self, pieces: &[Piece]) -> Result<()> {
        self.acrylic.SetIsVisible(false)?;
        self.panel.SetIsVisible(false)?;
        unsafe {
            let buffer: IDXGISurface = self.swap.GetBuffer(0)?;
            let target = self.ctx.CreateBitmapFromDxgiSurface(&buffer, Some(&props(96.0 * self.scale, true)))?;
            self.ctx.SetTarget(&target);
            self.ctx.BeginDraw();
            self.ctx.Clear(None);
            let drawn = pieces.iter().try_for_each(|p| self.piece(p));
            let ended = self.ctx.EndDraw(None, None);
            self.ctx.SetTarget(None);
            drawn.and(ended)?;
            self.swap.Present(1, DXGI_PRESENT(0)).ok()
        }
    }

    /// A glass panel and what is on it, on a window of its own.
    pub fn draw_panel(&self, panel: Rect, pieces: &[Piece]) -> Result<()> {
        const RADIUS: f32 = 22.0;
        self.shape_panel(panel, RADIUS)?;
        self.panel.SetIsVisible(self.glass.style != GlassStyle::Flat)?;
        unsafe {
            let buffer: IDXGISurface = self.swap.GetBuffer(0)?;
            let target = self.ctx.CreateBitmapFromDxgiSurface(&buffer, Some(&props(96.0 * self.scale, true)))?;
            self.ctx.SetTarget(&target);
            self.ctx.BeginDraw();
            self.ctx.Clear(None);
            let drawn = self.panel_glass(panel, RADIUS, 0.74, 1.0).and_then(|_| {
                let _ink = InkGuard::new(light());
                pieces.iter().try_for_each(|p| self.piece(p))
            });
            let ended = self.ctx.EndDraw(None, None);
            self.ctx.SetTarget(None);
            drawn.and(ended)?;
            self.swap.Present(1, DXGI_PRESENT(0)).ok()
        }
    }

    unsafe fn piece(&self, p: &Piece) -> Result<()> {
        let colour = |i: &Ink| match i {
            Ink::White(a) => white(*a),
            Ink::Dark => on_white(1.0),
            Ink::Red => D2D1_COLOR_F { r: 0.91, g: 0.27, b: 0.27, a: 1.0 },
            Ink::Colour(r, g, b) => D2D1_COLOR_F { r: *r, g: *g, b: *b, a: 1.0 },
            Ink::Shade(a) => black(*a),
            Ink::Bright(a) => D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: *a },
        };
        unsafe {
            let c = &self.ctx;
            let brush = |i: &Ink| c.CreateSolidColorBrush(&colour(i), None);
            match p {
                Piece::Fill(at, r, ink) => c.FillRoundedRectangle(&at.rounded(*r), &brush(ink)?),
                Piece::Edge(at, r, ink) => c.DrawRoundedRectangle(&at.inset(0.75).rounded(*r), &brush(ink)?, 1.5, None),
                Piece::Ring(at, part, width, ink) => {
                    let (cx, cy) = (at.x + at.w / 2.0, at.y + at.h / 2.0);
                    let r = (at.w.min(at.h) - width) / 2.0;
                    let b = brush(ink)?;
                    if *part >= 0.999 {
                        let e = D2D1_ELLIPSE { point: Vector2 { X: cx, Y: cy }, radiusX: r, radiusY: r };
                        c.DrawEllipse(&e, &b, *width, None);
                    } else if *part > 0.0 {
                        let Ok(f) = c.GetFactory() else { return Ok(()) };
                        let path = f.CreatePathGeometry()?;
                        let sink = path.Open()?;
                        let turn = std::f32::consts::TAU * part;
                        sink.BeginFigure(Vector2 { X: cx, Y: cy - r }, D2D1_FIGURE_BEGIN_HOLLOW);
                        sink.AddArc(&D2D1_ARC_SEGMENT {
                            point: Vector2 { X: cx + r * turn.sin(), Y: cy - r * turn.cos() },
                            size: D2D_SIZE_F { width: r, height: r },
                            rotationAngle: 0.0,
                            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                            arcSize: if *part > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
                        });
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        sink.Close()?;
                        let round = D2D1_STROKE_STYLE_PROPERTIES { startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, ..Default::default() };
                        let style = f.CreateStrokeStyle(&round, None)?;
                        c.DrawGeometry(&path, &b, *width, &style);
                    }
                }
                Piece::Text(t, font, at, ink) => {
                    let f = match font {
                        Font::Title => &self.title_font,
                        Font::Strong => &self.song_font,
                        Font::Row => &self.row_font,
                        Font::Body => &self.body_font,
                        Font::Small => &self.small_font,
                        Font::Day => &self.day_font,
                        Font::Glyph => &self.glyph_font,
                        Font::Symbol => &self.symbol_font,
                        Font::Clock => &self.clock_font,
                        Font::Large => &self.large_font,
                        Font::Caption => &self.caption_font,
                        Font::Header => &self.header_font,
                        Font::Emoji => &self.emoji_font,
                        Font::Figure => &self.figure_font,
                        Font::Gauge => &self.gauge_font,
                        Font::Headline => &self.headline_font,
                        Font::Control => &self.control_font,
                        Font::BigControl => &self.big_control_font,
                        Font::Sky => &self.sky_font,
                    };
                    if matches!(font, Font::Clock) {
                        // The big time is drawn wider than the face makes it, as on Apple's clocks.
                        let mut was = Matrix3x2::default();
                        c.GetTransform(&mut was);
                        let k = 1.14;
                        let wide = Matrix3x2 { M11: was.M11 * k, M31: was.M31 + at.x * (1.0 - k) * was.M11, ..was };
                        c.SetTransform(&wide);
                        let drawn = self.text(t, f, *at, &colour(ink));
                        c.SetTransform(&was);
                        drawn?;
                    } else {
                        self.text(t, f, *at, &colour(ink))?;
                    }
                }
                Piece::Fade(at, r, top, bottom) => {
                    let stops = [
                        D2D1_GRADIENT_STOP { position: 0.0, color: black(*top) },
                        D2D1_GRADIENT_STOP { position: 1.0, color: black(*bottom) },
                    ];
                    let target: &ID2D1RenderTarget = c;
                    let g = target.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
                    let p = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: Vector2 { X: at.x, Y: at.y },
                        endPoint: Vector2 { X: at.x, Y: at.y + at.h },
                    };
                    c.FillRoundedRectangle(&at.rounded(*r), &c.CreateLinearGradientBrush(&p, None, &g)?);
                }
                Piece::Lens(b, whole, shape, r) => {
                    let solid = |v: D2D1_COLOR_F| c.CreateSolidColorBrush(&v, None);
                    // A soft shadow, in a few faint outlines.
                    for i in 0..4 {
                        let d = i as f32 * 2.0 + 1.0;
                        let ring = Rect { y: shape.y + 2.0, ..*shape }.inset(-d);
                        c.DrawRoundedRectangle(&ring.rounded(r + d), &solid(black(0.07 * (1.0 - i as f32 / 4.0)))?, 2.0, None);
                    }
                    // What is behind, blurred, in its place.
                    let size = b.GetPixelSize();
                    let (kx, ky) = (whole.w / size.width.max(1) as f32, whole.h / size.height.max(1) as f32);
                    let p = D2D1_BITMAP_BRUSH_PROPERTIES1 { interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, ..Default::default() };
                    let brush = c.CreateBitmapBrush(b, Some(&p), None)?;
                    brush.SetTransform(&Matrix3x2 { M11: kx, M12: 0.0, M21: 0.0, M22: ky, M31: whole.x, M32: whole.y });
                    let round = shape.rounded(*r);
                    c.FillRoundedRectangle(&round, &brush);
                    // Lighter than it, and brighter still at the top, as light gathers in the glass.
                    c.FillRoundedRectangle(&round, &solid(D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.16 })?);
                    c.FillRoundedRectangle(&round, &self.vertical(*shape, &[(0.0, 0.14), (0.5, 0.0), (1.0, 0.04)])?);
                    let rim = [(0.0, 0.7), (0.35, 0.18), (0.75, 0.1), (1.0, 0.35)];
                    c.DrawRoundedRectangle(&shape.inset(0.5).rounded(r - 0.5), &self.vertical(*shape, &rim)?, 1.0, None);
                }
                Piece::Picture(b, at, r) => self.picture(b, *at, *r, 1.0)?,
                Piece::Icon(b, at) => {
                    let snap = |v: f32| (v * self.scale).round() / self.scale;
                    let at = Rect { x: snap(at.x), y: snap(at.y), w: snap(at.w), h: snap(at.h) };
                    c.DrawBitmap(b, Some(&at.d2d()), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
                }
                Piece::Clip(at) => c.PushAxisAlignedClip(&at.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE),
                Piece::Unclip => c.PopAxisAlignedClip(),
            }
            Ok(())
        }
    }

    /// The Start menu, on a window of its own.
    pub fn draw_start(&self, s: &StartScene) -> Result<()> {
        const RADIUS: f32 = 22.0;
        self.shape_panel(s.panel, RADIUS)?;
        self.panel.SetIsVisible(self.glass.style != GlassStyle::Flat)?;
        unsafe {
            let buffer: IDXGISurface = self.swap.GetBuffer(0)?;
            let target = self.ctx.CreateBitmapFromDxgiSurface(&buffer, Some(&props(96.0 * self.scale, true)))?;
            self.ctx.SetTarget(&target);
            self.ctx.BeginDraw();
            self.ctx.Clear(None);
            let drawn = self.panel_glass(s.panel, RADIUS, 0.74, 1.0).and_then(|_| {
                let _ink = InkGuard::new(light());
                self.draw_start_contents(s)
            });
            let ended = self.ctx.EndDraw(None, None);
            self.ctx.SetTarget(None);
            drawn.and(ended)?;
            self.swap.Present(1, DXGI_PRESENT(0)).ok()
        }
    }

    unsafe fn draw_start_contents(&self, s: &StartScene) -> Result<()> {
        unsafe {
            let c = &self.ctx;
            let solid = |v: f32| c.CreateSolidColorBrush(&white(v), None);

            // Search box. The text starts after the magnifier.
            let f = s.field;
            c.FillRoundedRectangle(&f.rounded(f.h / 2.0), &c.CreateSolidColorBrush(&black(0.22), None)?);
            c.DrawRoundedRectangle(&f.inset(0.5).rounded(f.h / 2.0), &solid(0.16)?, 1.0, None);
            self.text("\u{e721}", &self.symbol_font, Rect { w: 48.0, ..f }, &white(0.85))?;
            let at = Rect { x: f.x + 48.0, w: f.w - 68.0, ..f };
            if s.query.is_empty() {
                self.text("Busca aplicaciones, ajustes y archivos", &self.search_font, Rect { x: at.x + 5.0, ..at }, &white(0.45))?;
            }
            // Long texts show their end, where the user is typing. A closing dot measures final spaces.
            let w = self.width(&format!("{}.", s.query), &self.search_font) - self.width(".", &self.search_font);
            let shift = (w - at.w + 4.0).max(0.0);
            c.PushAxisAlignedClip(&at.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            if s.selected {
                let sel = Rect { x: at.x - 2.0 - shift, y: at.y + 10.0, w: w + 4.0, h: at.h - 20.0 };
                c.FillRoundedRectangle(&sel.rounded(4.0), &solid(0.25)?);
            }
            let typed = self.text(s.query, &self.search_font, Rect { x: at.x - shift, w: w + 40.0, ..at }, &white(1.0));
            let caret = Rect { x: at.x - shift + w + 1.0, y: at.y + 13.0, w: 1.5, h: at.h - 26.0 };
            c.FillRectangle(&caret.d2d(), &solid(0.9)?);
            c.PopAxisAlignedClip();
            typed?;

            c.PushAxisAlignedClip(&s.view.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let drawn = s.cells.iter().try_for_each(|cell| self.draw_start_cell(cell));
            c.PopAxisAlignedClip();
            drawn?;
            if let Some(b) = s.bar {
                c.FillRoundedRectangle(&b.rounded(2.0), &solid(0.3)?);
            }

            // Footer: who is using the computer, and the power button.
            let y = s.view.y + s.view.h;
            c.FillRectangle(&Rect { x: s.panel.x + 1.0, y, w: s.panel.w - 2.0, h: 1.0 }.d2d(), &solid(0.1)?);
            let u = s.user_at;
            if s.user_lit {
                c.FillRoundedRectangle(&u.rounded(u.h / 2.0), &solid(0.12)?);
            }
            let disc = Rect { x: u.x + 5.0, y: u.y + 5.0, w: 34.0, h: 34.0 };
            c.FillRoundedRectangle(&disc.rounded(17.0), &solid(0.9)?);
            let initials: String = s.user.split(' ').filter_map(|w| w.chars().next()).take(2).collect();
            let dark = on_white(1.0);
            self.text(&initials.to_uppercase(), &self.name_font, disc, &dark)?;
            self.text(s.user, &self.row_font, Rect { x: u.x + 50.0, w: u.w - 60.0, ..u }, &white(0.95))?;
            if s.power_lit {
                c.FillRoundedRectangle(&s.power_at.rounded(20.0), &solid(0.15)?);
            }
            self.text("\u{e7e8}", &self.symbol_font, s.power_at, &white(0.95))?;

            if let Some((at, rows)) = &s.menu {
                // Opaque: it lies over other text, not over the blur.
                self.panel_glass(*at, 14.0, 0.0, 1.0)?;
                let grey = D2D1_COLOR_F { r: 0.16, g: 0.16, b: 0.165, a: 1.0 };
                c.FillRoundedRectangle(&at.inset(1.0).rounded(13.0), &c.CreateSolidColorBrush(&grey, None)?);
                for (r, text, lit) in rows {
                    if *lit {
                        c.FillRoundedRectangle(&r.rounded(9.0), &solid(0.14)?);
                    }
                    self.text(text, &self.row_font, Rect { x: r.x + 14.0, w: r.w - 20.0, ..*r }, &white(0.97))?;
                }
            }
            Ok(())
        }
    }

    unsafe fn draw_start_cell(&self, cell: &StartCell) -> Result<()> {
        unsafe {
            let c = &self.ctx;
            let at = cell.at;
            if cell.look == CellLook::Title {
                return self.text(cell.title, &self.title_font, at, &white(0.95));
            }
            let light = if cell.lit { 0.13 } else if cell.chosen { 0.09 } else { 0.0 };
            if light > 0.0 {
                let r = at.inset(2.0).rounded(12.0);
                c.FillRoundedRectangle(&r, &c.CreateSolidColorBrush(&white(light), None)?);
                if cell.chosen {
                    let b = c.CreateSolidColorBrush(&white(0.28), None)?;
                    c.DrawRoundedRectangle(&at.inset(2.5).rounded(12.0), &b, 1.0, None);
                }
            }
            let tile = cell.look == CellLook::Tile;
            let side = if tile { 36.0 } else { 26.0 };
            let snap = |v: f32| (v * self.scale).round() / self.scale;
            let x = if tile { at.x + (at.w - side) / 2.0 } else { at.x + 12.0 };
            let y = if tile { at.y + 11.0 } else { at.y + (at.h - side) / 2.0 };
            let pic = Rect { x: snap(x), y: snap(y), w: snap(side), h: snap(side) };
            if let Some(g) = cell.glyph {
                self.text(g, &self.symbol_font, pic, &white(0.95))?;
            } else if let Some(b) = cell.icon {
                c.DrawBitmap(b, Some(&pic.d2d()), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
            } else {
                // Its icon is on the way.
                c.FillRoundedRectangle(&pic.rounded(8.0), &c.CreateSolidColorBrush(&white(0.07), None)?);
            }
            if tile {
                let name = Rect { x: at.x + 4.0, y: at.y + 51.0, w: at.w - 8.0, h: 32.0 };
                return self.text(cell.title, &self.tile_font, name, &white(0.95));
            }
            let name = Rect { x: at.x + 50.0, w: at.w - 60.0, ..at };
            if cell.sub.is_empty() {
                return self.text(cell.title, &self.row_font, name, &white(0.95));
            }
            self.text(cell.title, &self.row_font, Rect { y: at.y + 8.0, h: 19.0, ..name }, &white(0.97))?;
            self.text(cell.sub, &self.small_font, Rect { y: at.y + 26.0, h: 17.0, ..name }, &white(0.55))
        }
    }

    /// An error here means the graphics device was lost: the caller rebuilds the renderer.
    pub fn draw(&mut self, s: &Scene) -> Result<()> {
        self.bake(s.bar, s.bar.h / 2.0)?;
        let flat = self.glass.style == GlassStyle::Flat;
        let clear = self.live && self.strip.is_none() && self.glass.style == GlassStyle::Liquid;
        let lens = if self.refracts() || clear { s.lens } else { 0.0 };
        self.acrylic.SetIsVisible(!flat && lens < 1.0)?;
        // With nothing of ours underneath, the blur itself fades.
        self.acrylic.SetOpacity(if clear { 1.0 - lens } else { 1.0 })?;
        self.panel.SetIsVisible(!flat && s.popup.is_some())?;
        if let Some(p) = &s.popup {
            self.shape_panel(p.rect, panel_radius(p.rect))?;
            self.panel.SetOpacity(p.popup.open.value.clamp(0.0, 1.0))?;
        }
        unsafe {
            let buffer: IDXGISurface = self.swap.GetBuffer(0)?;
            let target = self.ctx.CreateBitmapFromDxgiSurface(&buffer, Some(&props(96.0 * self.scale, true)))?;
            self.ctx.SetTarget(&target);
            self.ctx.BeginDraw();
            self.ctx.Clear(None);
            let drawn = self.draw_glass(s.bar, s.bar.h / 2.0, lens, flat, Some((s.light, s.light_strength))).and_then(|_| {
                let light = self.light_glass();
                LIGHT.store(light, std::sync::atomic::Ordering::Relaxed);
                let _ink = InkGuard::new(light);
                self.draw_content(s)
            });
            let drawn = drawn.and_then(|_| {
                let _ink = InkGuard::new(light());
                s.popup.as_ref().map_or(Ok(()), |p| self.draw_popup(p))
            });
            let ended = self.ctx.EndDraw(None, None);
            self.ctx.SetTarget(None);
            drawn.and(ended)?;
            self.swap.Present(1, DXGI_PRESENT(0)).ok()
        }
    }

    /// Top-to-bottom gradient of white, as (position, alpha) stops.
    unsafe fn vertical(&self, r: Rect, stops: &[(f32, f32)]) -> Result<ID2D1LinearGradientBrush> {
        unsafe {
            let p = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: Vector2 { X: r.x, Y: r.y },
                endPoint: Vector2 { X: r.x, Y: r.y + r.h },
            };
            self.ctx.CreateLinearGradientBrush(&p, None, &self.stops(stops)?)
        }
    }

    unsafe fn stops(&self, stops: &[(f32, f32)]) -> Result<ID2D1GradientStopCollection> {
        // Light on the glass, whatever the ink.
        let g: Vec<_> = stops.iter().map(|&(p, a)| D2D1_GRADIENT_STOP { position: p, color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a } }).collect();
        let target: &ID2D1RenderTarget = &self.ctx;
        unsafe { target.CreateGradientStopCollection(&g, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) }
    }

    unsafe fn draw_glass(&self, bar: Rect, r: f32, lens: f32, flat: bool, light: Option<((f32, f32), f32)>) -> Result<()> {
        unsafe {
            let c = &self.ctx;
            let (k, shine) = (self.scale, self.glass.shine);
            let shape = bar.rounded(r);
            let baked = self.baked.as_ref().expect("draw() bakes first");

            let size = baked.shadow.GetPixelSize();
            let at = Rect { x: bar.x - SHADOW, y: bar.y - SHADOW, w: size.width as f32 / k, h: size.height as f32 / k };
            c.DrawBitmap(&baked.shadow, Some(&at.d2d()), 0.5, D2D1_INTERPOLATION_MODE_LINEAR, None, None);

            if let Some(img) = baked.lens.as_ref().filter(|_| lens > 0.0) {
                let b = c.CreateBitmapBrush(img, None, None)?;
                let (one, zero) = (1.0 / k, 0.0);
                b.SetTransform(&Matrix3x2 { M11: one, M12: zero, M21: zero, M22: one, M31: bar.x, M32: bar.y });
                b.SetOpacity(lens);
                c.FillRoundedRectangle(&shape, &b);
            }

            // One colour and strength whatever lies behind: it used to turn darker and stronger over a window, and the bar changed
            // its whole tone as soon as a window touched it.
            let a = if flat { 0.94 } else { (self.glass.fill + 0.2 * self.glass.softness()).min(1.0) };
            let (tr, tg, tb) = self.glass.rgb();
            let tint = D2D1_COLOR_F { r: tr, g: tg, b: tb, a };
            c.FillRoundedRectangle(&shape, &c.CreateSolidColorBrush(&tint, None)?);
            c.FillRoundedRectangle(&shape, &self.vertical(bar, &[(0.0, shine * 0.16), (0.42, 0.0), (1.0, shine * 0.05)])?);

            // The light that follows the pointer.
            if let Some(((lx, ly), strength)) = light.filter(|(_, s)| *s > 0.0) {
                let g = self.stops(&[(0.0, shine * 0.16 * strength), (1.0, 0.0)])?;
                let p = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                    center: Vector2 { X: lx, Y: ly },
                    gradientOriginOffset: Vector2 { X: 0.0, Y: 0.0 },
                    radiusX: 98.0,
                    radiusY: 98.0,
                };
                c.FillRoundedRectangle(&shape, &c.CreateRadialGradientBrush(&p, None, &g)?);
            }

            // Light rims: bright at the top, fainter at the bottom.
            let rim = [(0.0, shine * 0.62), (0.35, shine * 0.16), (0.75, shine * 0.12), (1.0, shine * 0.26)];
            c.DrawRoundedRectangle(&bar.inset(0.5).rounded(r - 0.5), &self.vertical(bar, &rim)?, 1.0, None);
            let inner = [(0.0, shine * 0.10), (0.5, 0.0), (1.0, shine * 0.04)];
            c.DrawRoundedRectangle(&bar.inset(2.0).rounded(r - 2.0), &self.vertical(bar, &inner)?, 2.0, None);
            Ok(())
        }
    }

    unsafe fn text(&self, t: &str, font: &IDWriteTextFormat, at: Rect, colour: &D2D1_COLOR_F) -> Result<()> {
        let t: Vec<u16> = t.encode_utf16().collect();
        unsafe {
            let b = self.ctx.CreateSolidColorBrush(colour, None)?;
            // Emoji in their own colours; other text is unchanged by it.
            let opt = D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT;
            self.ctx.DrawText(&t, font, &at.d2d(), &b, opt, DWRITE_MEASURING_MODE_NATURAL);
            Ok(())
        }
    }

    /// White text with a faint outline, readable when something bright passes behind.
    unsafe fn outlined(&self, t: &str, font: &IDWriteTextFormat, at: Rect, a: f32) -> Result<()> {
        unsafe {
            for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -0.8), (0.0, 1.2)] {
                self.text(t, font, Rect { x: at.x + dx, y: at.y + dy, ..at }, &black(0.28 * a))?;
            }
            self.text(t, font, at, &white(a))
        }
    }

    /// A picture with rounded corners.
    unsafe fn picture(&self, b: &ID2D1Bitmap1, at: Rect, radius: f32, a: f32) -> Result<()> {
        unsafe {
            let k = at.w / b.GetPixelSize().width.max(1) as f32;
            let p = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                ..Default::default()
            };
            let brush = self.ctx.CreateBitmapBrush(b, Some(&p), None)?;
            brush.SetTransform(&Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: at.x, M32: at.y });
            brush.SetOpacity(a);
            self.ctx.FillRoundedRectangle(&at.rounded(radius), &brush);
            Ok(())
        }
    }

    /// The cover, or a note when the player gives none.
    unsafe fn cover(&self, art: Option<&ID2D1Bitmap1>, at: Rect, radius: f32, a: f32) -> Result<()> {
        unsafe {
            match art {
                Some(b) => self.picture(b, at, radius, a),
                None => {
                    let b = self.ctx.CreateSolidColorBrush(&white(0.12 * a), None)?;
                    self.ctx.FillRoundedRectangle(&at.rounded(radius), &b);
                    self.text("\u{e8d6}", &self.symbol_font, at, &white(0.9 * a))
                }
            }
        }
    }

    unsafe fn draw_widget(&self, w: &WidgetDraw) -> Result<()> {
        unsafe {
            let c = &self.ctx;
            let (at, a) = (w.at, w.opacity);
            if w.hover > 0.01 {
                let b = c.CreateSolidColorBrush(&white(0.1 * w.hover * a), None)?;
                c.FillRoundedRectangle(&at.rounded(14.0), &b);
            }
            match &w.body {
                WidgetBody::Meter { label, value } => {
                    self.outlined(label, &self.label_font, Rect { y: at.y + 5.0, h: 13.0, ..at }, 0.75 * a)?;
                    let text = value.map_or("–".to_owned(), |v| format!("{v:.0}%"));
                    self.outlined(&text, &self.name_font, Rect { y: at.y + 17.0, h: 17.0, ..at }, a)?;
                    let track = Rect { x: at.x + 9.0, y: at.y + at.h - 7.0, w: at.w - 18.0, h: 3.0 };
                    self.bar_of(track, value.unwrap_or(0.0) / 100.0, true, a)
                }
                WidgetBody::Music { title, artist, art, playing, enabled, hot } => {
                    // Nothing may stick out while it opens.
                    c.PushAxisAlignedClip(&at.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                    let draw = || -> Result<()> {
                        let side = 34.0;
                        let pic = Rect { x: at.x + 5.0, y: at.y + (at.h - side) / 2.0, w: side, h: side };
                        self.cover(*art, pic, 8.0, a)?;
                        let text = Rect { x: at.x + 47.0, y: at.y, w: (at.w - 54.0).max(0.0), h: 17.0 };
                        let (t, b) = ((1.0 - w.hover) * a, w.hover * a);
                        if t > 0.01 {
                            let y = if artist.is_empty() { at.y + 13.0 } else { at.y + 5.0 };
                            self.outlined(title, &self.song_font, Rect { y, ..text }, t)?;
                            self.outlined(artist, &self.small_font, Rect { y: at.y + 21.0, ..text }, 0.75 * t)?;
                        }
                        if b > 0.01 {
                            let play = if *playing { "\u{e769}" } else { "\u{e768}" };
                            for (i, (r, g)) in music_buttons(at).into_iter().zip(["\u{e892}", play, "\u{e893}"]).enumerate() {
                                if *hot == Some(i) {
                                    let f = c.CreateSolidColorBrush(&white(0.18 * b), None)?;
                                    c.FillRoundedRectangle(&r.rounded(17.0), &f);
                                }
                                let ink = if enabled[i] { b } else { 0.35 * b };
                                self.text(g, &self.symbol_font, r, &white(ink))?;
                            }
                        }
                        Ok(())
                    };
                    let drawn = draw();
                    c.PopAxisAlignedClip();
                    drawn
                }
            }
        }
    }

    unsafe fn draw_player(&self, p: &PopupDraw, m: &Player, a: f32) -> Result<()> {
        unsafe {
            let c = &self.ctx;
            let (panel, hot) = (p.rect, p.popup.hot);
            let pic = Popup::cover(panel);
            self.cover(p.art, pic, 12.0, a)?;
            let x = pic.x + pic.w + 14.0;
            let line = Rect { x, y: pic.y + 8.0, w: panel.x + panel.w - 16.0 - x, h: 22.0 };
            self.text(&m.media.title, &self.title_font, line, &white(a))?;
            self.text(&m.media.artist, &self.row_font, Rect { y: line.y + 24.0, ..line }, &white(0.75 * a))?;
            let source = m.media.source.rsplit(['!', '\\']).next().unwrap_or("").trim_end_matches(".exe");
            self.text(source, &self.small_font, Rect { y: line.y + 46.0, ..line }, &white(0.5 * a))?;

            let clock = |t: f32| format!("{}:{:02}", t as u32 / 60, t as u32 % 60);
            let length = m.media.length.as_secs_f32();
            for (which, at) in p.popup.parts(panel) {
                let lit = hot == Some(which);
                let glyph = match which {
                    Hit::Seek => {
                        let v = m.progress();
                        let track = Rect { y: at.y + at.h / 2.0 - 2.5, h: 5.0, ..at };
                        self.bar_of(track, v, true, a)?;
                        if lit || m.seek.is_some() {
                            let knob = Rect { x: at.x + at.w * v - 7.0, y: at.y + at.h / 2.0 - 7.0, w: 14.0, h: 14.0 };
                            c.FillRoundedRectangle(&knob.rounded(7.0), &c.CreateSolidColorBrush(&white(a), None)?);
                        }
                        let side = Rect { x: at.x - 50.0, w: 46.0, ..at };
                        self.text(&clock(v * length), &self.day_font, side, &white(0.75 * a))?;
                        self.text(&clock(length), &self.day_font, Rect { x: at.x + at.w + 4.0, ..side }, &white(0.75 * a))?;
                        continue;
                    }
                    Hit::Previous => "\u{e892}",
                    Hit::Toggle if m.media.playing => "\u{e769}",
                    Hit::Toggle => "\u{e768}",
                    Hit::Next => "\u{e893}",
                    _ => continue,
                };
                // Play is the one that matters: always on a disc.
                let disc = if which == Hit::Toggle { 0.16 } else { 0.0 } + if lit { 0.12 } else { 0.0 };
                c.FillRoundedRectangle(&at.rounded(20.0), &c.CreateSolidColorBrush(&white(disc * a), None)?);
                self.text(glyph, &self.symbol_font, at, &white(a))?;
            }
            Ok(())
        }
    }

    unsafe fn draw_content(&self, s: &Scene) -> Result<()> {
        unsafe {
            let c = &self.ctx;
            let shine = self.glass.shine;

            // The drop that flows to the active window.
            let b = s.blob;
            if b.w > 1.0 && b.h > 1.0 {
                let r = b.w.min(b.h) / 2.0;
                let fill = self.vertical(b, &[(0.0, 0.34), (0.55, 0.17), (1.0, 0.20)])?;
                c.FillRoundedRectangle(&b.rounded(r), &fill);
                let rim = self.vertical(b, &[(0.0, shine * 0.65), (0.5, shine * 0.10), (1.0, shine * 0.22)])?;
                c.DrawRoundedRectangle(&b.inset(0.5).rounded(r - 0.5), &rim, 1.0, None);
            }

            for i in &s.icons {
                if i.hover > 0.01 && !i.active {
                    let d = i.cell.inset(1.0);
                    let b = c.CreateSolidColorBrush(&white(0.14 * i.hover * i.opacity), None)?;
                    c.FillRoundedRectangle(&d.rounded(d.h / 2.0), &b);
                }
                if i.call > 0.01 {
                    let d = i.cell.inset(1.0);
                    let a = i.call * i.opacity;
                    c.FillRoundedRectangle(&d.rounded(d.h / 2.0), &c.CreateSolidColorBrush(&amber(0.42 * a), None)?);
                    let rim = c.CreateSolidColorBrush(&amber(0.9 * a), None)?;
                    c.DrawRoundedRectangle(&d.inset(0.5).rounded(d.h / 2.0 - 0.5), &rim, 1.0, None);
                }
                let side = ICON * i.scale;
                let (cx, cy) = (i.cell.x + i.cell.w / 2.0, i.cell.y + i.cell.h / 2.0);
                let mut at = Rect { x: cx - side / 2.0, y: cy - side / 2.0, w: side, h: side };
                if i.scale == 1.0 {
                    // At rest, sit on whole screen pixels: half-pixel positions blur the edges.
                    let px = |v: f32| (v * self.scale).round() / self.scale;
                    at = Rect { x: px(at.x), y: px(at.y), w: px(side), h: px(side) };
                }
                if let Some(b) = i.bitmap {
                    let mode = D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC;
                    c.DrawBitmap(b, Some(&at.d2d()), i.opacity, mode, None, None);
                } else {
                    let t: String = i.letter.to_uppercase().collect();
                    self.text(&t, &self.letter_font, i.cell, &white(i.opacity))?;
                }
                if i.windows > 0 {
                    // One dot for a window, two for several; dim when all are minimized.
                    let a = if i.on_screen { 0.9 } else { 0.4 } * i.opacity;
                    let b = c.CreateSolidColorBrush(&white(a), None)?;
                    let xs: &[f32] = if i.windows > 1 { &[-3.0, 3.0] } else { &[0.0] };
                    for dx in xs {
                        let d = Rect { x: cx + dx - 1.5, y: i.cell.y + i.cell.h - 5.0, w: 3.0, h: 3.0 };
                        c.FillRoundedRectangle(&d.rounded(1.5), &b);
                    }
                }
            }

            for x in &s.separators {
                let from = Vector2 { X: *x, Y: s.bar.y + s.bar.h * 0.28 };
                let to = Vector2 { X: *x, Y: s.bar.y + s.bar.h * 0.72 };
                c.DrawLine(from, to, &c.CreateSolidColorBrush(&white(0.16), None)?, 1.0, None);
            }
            for w in s.widgets.iter().filter(|w| w.opacity > 0.01) {
                self.draw_widget(w)?;
            }

            for b in &s.buttons {
                let a = if b.lit { 0.2 } else { 0.14 * b.hover };
                if a > 0.002 {
                    c.FillRoundedRectangle(&b.at.rounded(b.at.h / 2.0), &c.CreateSolidColorBrush(&white(a), None)?);
                }
                if b.glyph != START {
                    self.text(b.glyph, &self.symbol_font, b.at, &white(0.95))?;
                    continue;
                }
                // Four panes of glass, lit from the top left.
                let (pane, gap) = (8.5, 2.0);
                let (x, y) = (b.at.x + b.at.w / 2.0 - pane - gap / 2.0, b.at.y + b.at.h / 2.0 - pane - gap / 2.0);
                for (i, a) in [1.0, 0.86, 0.86, 0.7].into_iter().enumerate() {
                    let (col, row) = ((i % 2) as f32, (i / 2) as f32);
                    let r = Rect { x: x + col * (pane + gap), y: y + row * (pane + gap), w: pane, h: pane };
                    c.FillRoundedRectangle(&r.rounded(2.2), &c.CreateSolidColorBrush(&white(a), None)?);
                }
            }
            if s.clock_hover > 0.01 {
                let b = c.CreateSolidColorBrush(&white(0.12 * s.clock_hover), None)?;
                c.FillRoundedRectangle(&s.clock_area.rounded(s.clock_area.h / 2.0), &b);
            }

            let mid = s.clock.y + s.clock.h / 2.0;
            let lines = [(s.time, &self.time_font, mid - 17.0, 1.0), (s.date, &self.date_font, mid, 0.78)];
            for (t, font, y, a) in lines {
                let at = Rect { y, h: 17.0, ..s.clock };
                self.outlined(t, font, at, a)?;
            }
            Ok(())
        }
    }
}

fn panel_radius(r: Rect) -> f32 {
    (r.h / 2.0).min(18.0)
}

impl PopupDraw<'_> {
    /// Put the live previews over their cards. The compositor draws them above our own surface.
    pub fn place_thumbs(&self, scale: f32) {
        let Body::Cards(cards) = &self.popup.body else { return };
        for (i, card) in cards.iter().enumerate() {
            if let Some(t) = &card.thumb {
                let r = Popup::card_picture(self.popup.card(self.rect, i, cards.len()));
                let px = |v: f32| (v * scale).round() as i32;
                let area = RECT { left: px(r.x), top: px(r.y), right: px(r.x + r.w), bottom: px(r.y + r.h) };
                t.show(t.fit(area), self.popup.open.value);
            }
        }
    }
}

impl Renderer {
    /// The glass of panels: darker than the bar's, because there is more to read on it.
    unsafe fn panel_glass(&self, panel: Rect, r: f32, fill: f32, a: f32) -> Result<()> {
        unsafe {
            let c = &self.ctx;
            let shine = self.glass.shine;
            let shape = panel.rounded(r);
            let solid = |v: D2D1_COLOR_F| c.CreateSolidColorBrush(&v, None);

            // A few faint outlines make a soft shadow that can follow any size for free.
            for i in 0..6 {
                let d = i as f32 * 2.0 + 1.0;
                let ring = Rect { y: panel.y + 1.5, ..panel }.inset(-d);
                c.DrawRoundedRectangle(&ring.rounded(r + d), &solid(black(a * 0.09 * (1.0 - i as f32 / 6.0)))?, 2.0, None);
            }
            let fill = if self.glass.style == GlassStyle::Flat { 0.96 } else { fill };
            let (tr, tg, tb) = self.glass.rgb();
            // On light glass, the panels are as light as the bar, a little more solid.
            let (k, fill) = if light() { (1.0, (fill + 0.12).min(0.96)) } else { (0.3, fill) };
            let tint = D2D1_COLOR_F { r: tr * k, g: tg * k, b: tb * k, a: fill * a };
            c.FillRoundedRectangle(&shape, &solid(tint)?);
            let sheen = [(0.0, a * shine * 0.12), (0.3, 0.0), (1.0, a * shine * 0.03)];
            c.FillRoundedRectangle(&shape, &self.vertical(panel, &sheen)?);
            let rim = [(0.0, a * shine * 0.5), (0.2, a * shine * 0.16), (0.85, a * shine * 0.1), (1.0, a * shine * 0.2)];
            c.DrawRoundedRectangle(&panel.inset(0.5).rounded(r - 0.5), &self.vertical(panel, &rim)?, 1.0, None);
            Ok(())
        }
    }

    unsafe fn draw_popup(&self, p: &PopupDraw) -> Result<()> {
        unsafe {
            let c = &self.ctx;
            let panel = p.rect;
            let a = p.popup.open.value.clamp(0.0, 1.0);
            self.panel_glass(panel, panel_radius(panel), 0.68, a)?;

            // While the panel changes shape its contents may stick out.
            c.PushAxisAlignedClip(&panel.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let drawn = self.draw_body(p, a);
            c.PopAxisAlignedClip();
            drawn
        }
    }

    unsafe fn draw_body(&self, p: &PopupDraw, a: f32) -> Result<()> {
        unsafe {
            let c = &self.ctx;
            let panel = p.rect;
            let hot = p.popup.hot;
            let solid = |v: f32| c.CreateSolidColorBrush(&white(v * a), None);
            match &p.popup.body {
                Body::Name(t) => self.text(t, &self.name_font, panel.inset(6.0), &white(a))?,
                Body::Volume { name, level } => {
                    let row = Rect { x: panel.x + 16.0, y: panel.y + 8.0, w: panel.w - 32.0, h: 22.0 };
                    let (text, v) = match level {
                        Some((_, true)) => ("Silencio".to_owned(), 0.0),
                        Some((v, _)) => (format!("{:.0} %", v * 100.0), *v),
                        None => ("Sin sonido".to_owned(), 0.0),
                    };
                    let room = row.w - self.width(&text, &self.time_font) - VOLUME_GAP;
                    self.text(name, &self.title_font, Rect { w: room, ..row }, &white(a))?;
                    self.text(&text, &self.time_font, row, &white(0.9 * a))?;
                    self.bar_of(Rect { y: panel.y + 38.0, h: 5.0, ..row }, v, level.is_some(), a)?;
                }
                Body::Tray(icons) => {
                    for (at, i) in p.popup.parts(panel).into_iter().map(|(h, r)| (r, h)) {
                        let Hit::Tray(i) = i else { continue };
                        if hot == Some(Hit::Tray(i)) {
                            c.FillRoundedRectangle(&at.inset(2.0).rounded(10.0), &solid(0.15)?);
                        }
                        if let Some((_, Some(b))) = p.tray.get(&icons[i].0) {
                            // Small pictures keep their own pixels: enlarging them would blur them.
                            let px = b.GetPixelSize();
                            let side = (px.width as f32 / self.scale).min(20.0);
                            let snap = |v: f32| (v * self.scale).round() / self.scale;
                            let (x, y) = (snap(at.x + (at.w - side) / 2.0), snap(at.y + (at.h - side) / 2.0));
                            let mode = D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC;
                            c.DrawBitmap(b, Some(&Rect { x, y, w: side, h: side }.d2d()), a, mode, None, None);
                        }
                    }
                    let tip = match hot {
                        Some(Hit::Tray(i)) => icons[i].1.lines().next().unwrap_or(""),
                        _ if icons.is_empty() => "No hay iconos",
                        _ => "",
                    };
                    self.text(tip, &self.small_font, Popup::tray_tip(panel), &white(0.8 * a))?;
                }
                Body::Quick(q) => self.draw_quick(p, q, a)?,
                Body::Music(m) => self.draw_player(p, m, a)?,
                Body::Calendar(m) => {
                    for (which, glyph) in [(Hit::PreviousMonth, "\u{e70e}"), (Hit::NextMonth, "\u{e70d}")] {
                        let Some(at) = p.popup.part(panel, which) else { continue };
                        if hot == Some(which) {
                            c.FillRoundedRectangle(&at.rounded(16.0), &solid(0.15)?);
                        }
                        self.text(glyph, &self.glyph_font, at, &white(0.9 * a))?;
                    }
                    if let Some(at) = p.popup.part(panel, Hit::ThisMonth) {
                        let ink = white(if hot == Some(Hit::ThisMonth) { 1.0 } else { 0.92 } * a);
                        self.text(&m.title, &self.title_font, Rect { x: at.x + 10.0, ..at }, &ink)?;
                    }
                    for (col, name) in m.names.iter().enumerate() {
                        self.text(name, &self.day_font, Popup::day(panel, col, 0), &white(0.5 * a))?;
                    }
                    for i in 0..7 * ROWS {
                        let (day, at) = (m.day(i), Popup::day(panel, i % 7, i / 7 + 1));
                        let mut ink = white(if day.inside { 0.95 } else { 0.32 } * a);
                        if day.today {
                            // Luces' accent: white, with dark text on it.
                            let d = Rect { x: at.x + (at.w - 30.0) / 2.0, y: at.y + (at.h - 30.0) / 2.0, w: 30.0, h: 30.0 };
                            c.FillRoundedRectangle(&d.rounded(15.0), &solid(0.95)?);
                            ink = on_white(a);
                        }
                        self.text(&day.number.to_string(), &self.day_font, at, &ink)?;
                    }
                }
                Body::Cards(cards) => {
                    for (i, card) in cards.iter().enumerate() {
                        let at = p.popup.card(panel, i, cards.len());
                        let on = matches!(hot, Some(Hit::Card(h) | Hit::Close(h)) if h == i);
                        if on {
                            c.FillRoundedRectangle(&at.rounded(12.0), &solid(0.12)?);
                            let x = Popup::card_close(at);
                            if hot == Some(Hit::Close(i)) {
                                let red = D2D1_COLOR_F { r: 0.91, g: 0.27, b: 0.27, a };
                                c.FillRoundedRectangle(&x.rounded(x.h / 2.0), &c.CreateSolidColorBrush(&red, None)?);
                            }
                            // "Cancel" in Windows' icon font.
                            self.text("\u{e711}", &self.glyph_font, x, &white(a))?;
                        }
                        self.text(&card.title, &self.row_font, Popup::card_title(at), &white(0.95 * a))?;
                        if card.thumb.is_none() {
                            let pic = Popup::card_picture(at);
                            c.FillRoundedRectangle(&pic.rounded(8.0), &solid(0.05)?);
                            if let Some(icon) = p.icon {
                                let s = 40.0;
                                let at = Rect { x: pic.x + (pic.w - s) / 2.0, y: pic.y + (pic.h - s) / 2.0, w: s, h: s };
                                let mode = D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC;
                                c.DrawBitmap(icon, Some(&at.d2d()), 0.85 * a, mode, None, None);
                            }
                        }
                    }
                }
                Body::Menu(rows) => {
                    for (i, row) in rows.iter().enumerate() {
                        let at = p.popup.row(panel, i);
                        if row.divided {
                            let y = at.y - 4.5;
                            let (from, to) = (Vector2 { X: at.x + 8.0, Y: y }, Vector2 { X: at.x + at.w - 8.0, Y: y });
                            c.DrawLine(from, to, &solid(0.14)?, 1.0, None);
                        }
                        if hot == Some(Hit::Row(i)) {
                            c.FillRoundedRectangle(&at.rounded(10.0), &solid(0.15)?);
                        }
                        let ink = white(if row.enabled { 0.97 } else { 0.4 } * a);
                        if row.checked {
                            // "CheckMark".
                            self.text("\u{e73e}", &self.glyph_font, Rect { x: at.x + 6.0, w: 20.0, ..at }, &ink)?;
                        }
                        self.text(&row.label, &self.row_font, Rect { x: at.x + 32.0, w: at.w - 40.0, ..at }, &ink)?;
                        let slider = p.popup.part(panel, Hit::RowSlider(i));
                        if let (Some(v), Some(track)) = (row.value, slider) {
                            self.slider(track, v, true, hot == Some(Hit::RowSlider(i)), a)?;
                        }
                    }
                }
            }
            Ok(())
        }
    }
}

impl Renderer {
    /// A filled track.
    unsafe fn bar_of(&self, at: Rect, value: f32, enabled: bool, a: f32) -> Result<()> {
        unsafe {
            let c = &self.ctx;
            let r = at.h / 2.0;
            let track = c.CreateSolidColorBrush(&white(if enabled { 0.2 } else { 0.1 } * a), None)?;
            c.FillRoundedRectangle(&at.rounded(r), &track);
            if value > 0.0 {
                let w = (at.w * value.min(1.0)).max(at.h);
                let fill = c.CreateSolidColorBrush(&white(0.95 * a), None)?;
                c.FillRoundedRectangle(&Rect { w, ..at }.rounded(r), &fill);
            }
            Ok(())
        }
    }

    /// Track, knob and the value at its right.
    unsafe fn slider(&self, at: Rect, v: f32, enabled: bool, lit: bool, a: f32) -> Result<()> {
        unsafe {
            let track = Rect { y: at.y + at.h / 2.0 - 2.5, h: 5.0, ..at };
            self.bar_of(track, v, enabled, if enabled { a } else { a * 0.5 })?;
            let d = if lit { 18.0 } else { 16.0 };
            let knob = Rect { x: at.x + at.w * v - d / 2.0, y: at.y + (at.h - d) / 2.0, w: d, h: d };
            let b = self.ctx.CreateSolidColorBrush(&white(a), None)?;
            self.ctx.FillRoundedRectangle(&knob.rounded(d / 2.0), &b);
            let t = Rect { x: at.x + at.w + 4.0, w: 42.0, ..at };
            self.text(&format!("{:.0}", v * 100.0), &self.time_font, t, &white(0.95 * a))
        }
    }

    /// A network or a Bluetooth device. Under the pointer it says what a click does.
    unsafe fn draw_entry(&self, q: &Quick, i: usize, at: Rect, lit: bool, a: f32) -> Result<()> {
        let (glyph, name, connected, act) = if q.page == Page::Wifi {
            let n = &q.net.networks.all()[i];
            let act = if n.can_join() { "Conectar" } else { "Contraseña…" };
            (wifi_glyph(n.bars), &n.name, n.connected, act)
        } else {
            let d = &q.net.devices.all()[i];
            (if d.sound { "\u{e7f6}" } else { "\u{e702}" }, &d.name, d.connected, if d.sound { "Conectar" } else { "Ajustes" })
        };
        let sound = q.page == Page::Wifi || q.net.devices.all()[i].sound;
        let locked = q.page == Page::Wifi && !q.net.networks.all()[i].can_join();
        let attempt = q.net.attempt.as_ref().filter(|(n, _)| n == name).map(|(_, a)| *a);
        let state = match attempt {
            Some(Attempt::Going) if connected => "Desconectando…",
            Some(Attempt::Going) => "Conectando…",
            _ if lit && connected && sound => "Desconectar",
            _ if lit => act,
            Some(Attempt::Failed) => "No se pudo",
            _ if connected => "Conectado",
            _ => "",
        };
        unsafe {
            let ink = white(if connected { 1.0 } else { 0.8 } * a);
            self.text(glyph, &self.symbol_font, Rect { w: 44.0, ..at }, &ink)?;
            let side = if !state.is_empty() { self.width(state, &self.small_font).ceil() + 2.0 } else if locked { 20.0 } else { 0.0 };
            let right = Rect { x: at.x + at.w - 12.0 - side, w: side, ..at };
            self.text(name, &self.row_font, Rect { x: at.x + 46.0, w: right.x - at.x - 54.0, ..at }, &ink)?;
            if state.is_empty() && locked {
                // "Lock".
                return self.text("\u{e72e}", &self.glyph_font, right, &white(0.55 * a));
            }
            self.text(state, &self.small_font, right, &white(0.65 * a))
        }
    }

    unsafe fn draw_quick(&self, p: &PopupDraw, q: &Quick, a: f32) -> Result<()> {
        unsafe {
            let c = &self.ctx;
            let hot = p.popup.hot;
            let solid = |v: f32| c.CreateSolidColorBrush(&white(v * a), None);
            for (which, at) in p.popup.parts(p.rect) {
                let lit = hot == Some(which);
                let still = matches!(which, Hit::Slider | Hit::Light | Hit::Switch(_) | Hit::More(_)) || which == Hit::Note && !q.denied();
                if lit && !still {
                    c.FillRoundedRectangle(&at.rounded(if matches!(which, Hit::Mute | Hit::Back) { 18.0 } else { 10.0 }), &solid(0.13)?);
                }
                match which {
                    Hit::Network => {
                        self.text(net_glyph(&q.net), &self.symbol_font, Rect { w: 44.0, ..at }, &white(a))?;
                        let (x, w) = (at.x + 48.0, at.w - 56.0);
                        let offline = q.net.link == Link::None;
                        let name = if offline { "Sin conexión" } else { &q.net.name };
                        let state = match (offline, q.net.internet) {
                            (true, _) => "No hay ninguna red",
                            (_, true) => "Conectado",
                            _ => "Conectado, sin Internet",
                        };
                        self.text(name, &self.title_font, Rect { x, y: at.y + 7.0, w, h: 20.0 }, &white(a))?;
                        self.text(state, &self.small_font, Rect { x, y: at.y + 26.0, w, h: 18.0 }, &white(0.65 * a))?;
                    }
                    Hit::Switch(i) if q.page != Page::Main => {
                        let on = q.net.switches[i].1;
                        c.FillRoundedRectangle(&at.rounded(at.h / 2.0), &solid(if on { 0.92 } else { 0.2 } + if lit { 0.06 } else { 0.0 })?);
                        let d = at.h - 8.0;
                        let knob = Rect { x: if on { at.x + at.w - d - 4.0 } else { at.x + 4.0 }, y: at.y + 4.0, w: d, h: d };
                        let ink = if on { on_white(a) } else { white(0.9 * a) };
                        c.FillRoundedRectangle(&knob.rounded(d / 2.0), &c.CreateSolidColorBrush(&ink, None)?);
                    }
                    Hit::Back => {
                        self.text("\u{e72b}", &self.symbol_font, at, &white(0.95 * a))?;
                        let title = if q.page == Page::Wifi { "Wi-Fi" } else { "Bluetooth" };
                        self.text(title, &self.title_font, Rect { x: at.x + 46.0, w: 180.0, ..at }, &white(a))?;
                    }
                    Hit::Entry(i) => self.draw_entry(q, i, at, lit, a)?,
                    Hit::Note => self.text(q.note(), &self.day_font, at, &white(0.65 * a))?,
                    Hit::ListSettings => {
                        let name = match q.page {
                            _ if q.denied() => "Abrir los permisos de ubicación",
                            Page::Wifi => "Más ajustes de Wi-Fi",
                            _ => "Añadir o quitar dispositivos",
                        };
                        self.text(name, &self.day_font, at, &white(0.85 * a))?;
                    }
                    Hit::Battery => {
                        let Some(b) = &q.battery else { continue };
                        self.text(battery_glyph(b), &self.symbol_font, Rect { w: 44.0, ..at }, &white(a))?;
                        let (x, w) = (at.x + 48.0, at.w - 56.0);
                        let level = format!("{} %", b.percent);
                        self.text(&level, &self.title_font, Rect { x, y: at.y + 4.0, w, h: 20.0 }, &white(a))?;
                        self.text(&b.text(), &self.small_font, Rect { x, y: at.y + 23.0, w, h: 18.0 }, &white(0.65 * a))?;
                    }
                    // Drawn with its switch, of which it is the end.
                    Hit::More(_) => {}
                    Hit::Switch(i) => {
                        let more = p.popup.part(p.rect, Hit::More(i)).unwrap_or_default();
                        let more_lit = hot == Some(Hit::More(i));
                        let at = Rect { w: at.w + more.w, ..at };
                        let (kind, on) = q.net.switches[i];
                        let (glyph, name) = match kind {
                            Switch::Wifi => ("\u{e701}", "Wi-Fi"),
                            Switch::Bluetooth => ("\u{e702}", "Bluetooth"),
                        };
                        let fill = if on { 0.92 } else { 0.1 } + if lit { 0.05 } else { 0.0 };
                        c.FillRoundedRectangle(&at.rounded(at.h / 2.0), &solid(fill)?);
                        let dark = on_white(a);
                        let ink = if on { dark } else { white(0.95 * a) };
                        self.text(glyph, &self.symbol_font, Rect { w: 44.0, ..at }, &ink)?;
                        self.text(name, &self.row_font, Rect { x: at.x + 42.0, w: at.w - 42.0 - more.w, ..at }, &ink)?;
                        if more_lit {
                            let spot = Rect { x: more.x + 2.0, y: more.y + 5.0, w: 30.0, h: 30.0 };
                            let shade = D2D1_COLOR_F { a: 0.16 * a, ..ink };
                            c.FillRoundedRectangle(&spot.rounded(15.0), &c.CreateSolidColorBrush(&shade, None)?);
                        }
                        self.text("\u{e76c}", &self.glyph_font, Rect { w: 34.0, ..more }, &ink)?;
                    }
                    Hit::Mute => self.text(sound_glyph(q.sound), &self.symbol_font, at, &white(a))?,
                    Hit::Light => {
                        let sun = Rect { x: at.x - 46.0, y: at.y + 4.0, w: 36.0, h: 36.0 };
                        self.text("\u{e706}", &self.symbol_font, sun, &white(a))?;
                        self.slider(at, q.light.unwrap_or_default(), true, lit, a)?;
                    }
                    Hit::Slider => {
                        let (v, muted) = q.sound.unwrap_or_default();
                        self.slider(at, v, !muted, lit, a)?;
                    }
                    Hit::Device(i) => {
                        let d = &q.devices[i];
                        if d.current {
                            self.text("\u{e73e}", &self.glyph_font, Rect { w: 40.0, ..at }, &white(a))?;
                        }
                        let ink = white(if d.current { 1.0 } else { 0.75 } * a);
                        self.text(&d.name, &self.row_font, Rect { x: at.x + 40.0, w: at.w - 48.0, ..at }, &ink)?;
                    }
                    Hit::SoundSettings => self.text("Ajustes de sonido", &self.day_font, at, &white(0.85 * a))?,
                    Hit::NetworkSettings => self.text("Ajustes de red", &self.day_font, at, &white(0.85 * a))?,
                    _ => {}
                }
            }
            // Lines between network, sound and links.
            let first = p.popup.part(p.rect, Hit::Light).or_else(|| p.popup.part(p.rect, Hit::Mute));
            let top = first.map(|r| r.y - 8.5);
            let last = if q.page == Page::Main { Hit::SoundSettings } else { Hit::ListSettings };
            let bottom = p.popup.part(p.rect, last).map(|r| r.y - 4.5);
            for y in [top, bottom].into_iter().flatten() {
                let (from, to) = (p.rect.x + 16.0, p.rect.x + p.rect.w - 16.0);
                c.DrawLine(Vector2 { X: from, Y: y }, Vector2 { X: to, Y: y }, &solid(0.14)?, 1.0, None);
            }
            Ok(())
        }
    }
}

fn paste(c: &ID2D1DeviceContext, image: &ID2D1Image, at: Option<Vector2>, mode: D2D1_COMPOSITE_MODE) {
    let at = at.as_ref().map(|v| v as *const _);
    unsafe { c.DrawImage(image, at, None, D2D1_INTERPOLATION_MODE_LINEAR, mode) }
}

thread_local! {
    static DEVICE: std::cell::RefCell<Option<(ID3D11Device, ID2D1Device)>> = const { std::cell::RefCell::new(None) };
}

/// Every bar draws with the same device, which is most of the memory they need. A lost one (driver
/// update, card removed) is replaced.
fn shared_device() -> Result<(ID3D11Device, ID2D1Device)> {
    DEVICE.with_borrow_mut(|slot| unsafe {
        if let Some((d3d, d2d)) = slot.as_ref().filter(|(d, _)| d.GetDeviceRemovedReason().is_ok()) {
            return Ok((d3d.clone(), d2d.clone()));
        }
        let d3d = create_device()?;
        // Windows hands over the pictures of a live wallpaper on its own threads.
        let _ = d3d.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
        let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let d2d = factory.CreateDevice(&d3d.cast::<IDXGIDevice>()?)?;
        *slot = Some((d3d.clone(), d2d.clone()));
        Ok((d3d, d2d))
    })
}

fn create_device() -> Result<ID3D11Device> {
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS;
    let make = |kind| unsafe {
        let mut d = None;
        D3D11CreateDevice(None, kind, HMODULE::default(), flags, None, D3D11_SDK_VERSION, Some(&mut d), None, None)?;
        Ok(d.expect("D3D11CreateDevice succeeded"))
    };
    // No usable GPU: the Windows software renderer still draws the bar.
    make(D3D_DRIVER_TYPE_HARDWARE).or_else(|_: windows::core::Error| make(D3D_DRIVER_TYPE_WARP))
}

fn props(dpi: f32, target: bool) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
        dpiX: dpi,
        dpiY: dpi,
        // A swap chain's buffer may not be used as an image, our own targets are.
        bitmapOptions: match (target, dpi == 96.0) {
            (false, _) => D2D1_BITMAP_OPTIONS_NONE,
            (true, true) => D2D1_BITMAP_OPTIONS_TARGET,
            (true, false) => D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
        },
        ..Default::default()
    }
}

unsafe fn set_f32(e: &ID2D1Effect, index: u32, v: f32) -> Result<()> {
    unsafe { e.SetValue(index, D2D1_PROPERTY_TYPE_FLOAT, &v.to_ne_bytes()) }
}

unsafe fn set_enum(e: &ID2D1Effect, index: u32, v: u32) -> Result<()> {
    unsafe { e.SetValue(index, D2D1_PROPERTY_TYPE_ENUM, &v.to_ne_bytes()) }
}

/// CSS `saturate(s) brightness(b)` as a Direct2D 5x4 matrix (one row per input channel).
#[rustfmt::skip]
fn saturate_matrix(s: f32, b: f32) -> [f32; 20] {
    let (lr, lg, lb) = (0.213, 0.715, 0.072);
    let on = |l: f32| (l + (1.0 - l) * s) * b;
    let off = |l: f32| (l - l * s) * b;
    [
        on(lr),  off(lr), off(lr), 0.0,
        off(lg), on(lg),  off(lg), 0.0,
        off(lb), off(lb), on(lb),  0.0,
        0.0,     0.0,     0.0,     1.0,
        0.0,     0.0,     0.0,     0.0,
    ]
}
