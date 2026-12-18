//! Views and screens of the frame, for frontends that lay them out.
//!
//! The core keeps drawing every view into its one frame, packed however it
//! likes; a map says where each view is. Ask
//! `Environment::video_views_status` every `run` before drawing, then send the
//! map with `Environment::set_video_views` before the frame it describes.

use std::ffi::{CStr, c_void};
use std::ops::{Deref, DerefMut};
use std::ptr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use enumflags2::{BitFlags, bitflags};

use crate::{Environment, VrReferenceSpace, raw};

/// What the frontend does with views now. Ask again every `run`.
#[bitflags]
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VideoViewsStatus {
    /// The frontend would lay out a valid map sent now.
    Presents = raw::RETRO_VIDEO_VIEWS_STATUS_PRESENTS,
    /// Both eyes are shown: send left/right pairs for stereo content.
    Stereo = raw::RETRO_VIDEO_VIEWS_STATUS_STEREO,
    /// A headset session runs with head tracking.
    Hmd = raw::RETRO_VIDEO_VIEWS_STATUS_HMD,
    /// The frontend honours each screen's name, show, state, and the
    /// `NoInput` and `Upright` flags. The other screen fields are hints.
    Screens = raw::RETRO_VIDEO_VIEWS_STATUS_SCREENS,
    /// The frontend draws image screens and lends buffers for them.
    Images = raw::RETRO_VIDEO_VIEWS_STATUS_IMAGES,
    BlendAlpha = raw::RETRO_VIDEO_VIEWS_STATUS_BLEND_ALPHA,
    BlendAdd = raw::RETRO_VIDEO_VIEWS_STATUS_BLEND_ADD,
    BlendMultiply = raw::RETRO_VIDEO_VIEWS_STATUS_BLEND_MULTIPLY,
    BlendNone = raw::RETRO_VIDEO_VIEWS_STATUS_BLEND_NONE,
}

pub type VideoViewsStatusFlags = BitFlags<VideoViewsStatus>;

/// The eye a view shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VideoViewEye {
    /// Not one eye: the view looks the same in both.
    #[default]
    None,
    Left,
    Right,
}

impl VideoViewEye {
    const fn as_raw(self) -> u32 {
        match self {
            Self::None => raw::RETRO_VIDEO_VIEW_EYE_NONE,
            Self::Left => raw::RETRO_VIDEO_VIEW_EYE_LEFT,
            Self::Right => raw::RETRO_VIDEO_VIEW_EYE_RIGHT,
        }
    }
}

/// One view's rectangle in the frame, in pixels from the top-left as
/// displayed (also for a GL core rendering bottom-up).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoView {
    pub screen: u32,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub eye: VideoViewEye,
    /// Display aspect ratio in the frame's orientation, before rotation. At
    /// or below zero: `width / height`.
    pub aspect_ratio: f32,
}

impl VideoView {
    pub fn new(screen: u32, x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            screen,
            x,
            y,
            width,
            height,
            eye: VideoViewEye::None,
            aspect_ratio: 0.0,
        }
    }

    pub fn with_eye(mut self, eye: VideoViewEye) -> Self {
        self.eye = eye;
        self
    }

    pub fn with_aspect_ratio(mut self, aspect_ratio: f32) -> Self {
        self.aspect_ratio = aspect_ratio;
        self
    }

    fn as_raw(&self) -> raw::retro_video_view {
        raw::retro_video_view {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
            screen: self.screen,
            eye: self.eye.as_raw(),
            aspect_ratio: self.aspect_ratio,
        }
    }
}

/// Where a screen is drawn by default. The user can choose otherwise.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VideoScreenShow {
    #[default]
    Shown,
    /// Drawn nowhere.
    Hidden,
    /// Drawn over screen `base`, at `anchor`, where and while `base` is.
    Over,
    /// Drawn in screen `base`'s stack, at `x`, `y`, `width` and `height` in
    /// `base`'s extent, with `blend`, in `z` order.
    Layer,
}

impl VideoScreenShow {
    const fn as_raw(self) -> u32 {
        match self {
            Self::Shown => raw::RETRO_VIDEO_SCREEN_SHOW_SHOWN,
            Self::Hidden => raw::RETRO_VIDEO_SCREEN_SHOW_HIDDEN,
            Self::Over => raw::RETRO_VIDEO_SCREEN_SHOW_OVER,
            Self::Layer => raw::RETRO_VIDEO_SCREEN_SHOW_LAYER,
        }
    }
}

/// A screen's live state. The user cannot override it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VideoScreenState {
    #[default]
    Active,
    /// Keeps its place and is drawn black.
    Blank,
    /// Taken out of the layout.
    Absent,
}

impl VideoScreenState {
    const fn as_raw(self) -> u32 {
        match self {
            Self::Active => raw::RETRO_VIDEO_SCREEN_STATE_ACTIVE,
            Self::Blank => raw::RETRO_VIDEO_SCREEN_STATE_BLANK,
            Self::Absent => raw::RETRO_VIDEO_SCREEN_STATE_ABSENT,
        }
    }
}

/// Where an `Over` screen sits on screen `base`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VideoScreenAnchor {
    #[default]
    Default,
    TopLeft,
    Top,
    TopRight,
    Left,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl VideoScreenAnchor {
    const fn as_raw(self) -> u32 {
        match self {
            Self::Default => raw::RETRO_VIDEO_SCREEN_ANCHOR_DEFAULT,
            Self::TopLeft => raw::RETRO_VIDEO_SCREEN_ANCHOR_TOP_LEFT,
            Self::Top => raw::RETRO_VIDEO_SCREEN_ANCHOR_TOP,
            Self::TopRight => raw::RETRO_VIDEO_SCREEN_ANCHOR_TOP_RIGHT,
            Self::Left => raw::RETRO_VIDEO_SCREEN_ANCHOR_LEFT,
            Self::Right => raw::RETRO_VIDEO_SCREEN_ANCHOR_RIGHT,
            Self::BottomLeft => raw::RETRO_VIDEO_SCREEN_ANCHOR_BOTTOM_LEFT,
            Self::Bottom => raw::RETRO_VIDEO_SCREEN_ANCHOR_BOTTOM,
            Self::BottomRight => raw::RETRO_VIDEO_SCREEN_ANCHOR_BOTTOM_RIGHT,
        }
    }
}

#[bitflags]
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VideoScreenFlag {
    /// Pointer, touch and light gun input pass through the screen.
    NoInput = raw::RETRO_VIDEO_SCREEN_FLAG_NO_INPUT,
    /// The lowest-numbered emphasised screen gets the large slot under Auto.
    Emphasis = raw::RETRO_VIDEO_SCREEN_FLAG_EMPHASIS,
    /// In netplay, shown only where an owner plays locally.
    Private = raw::RETRO_VIDEO_SCREEN_FLAG_PRIVATE,
    /// Nearest filtering by default.
    Sharp = raw::RETRO_VIDEO_SCREEN_FLAG_SHARP,
    /// Integer scale by default.
    Integer = raw::RETRO_VIDEO_SCREEN_FLAG_INTEGER,
    /// On a group's lowest-numbered screen: the group stacks top to bottom.
    GroupVertical = raw::RETRO_VIDEO_SCREEN_FLAG_GROUP_VERTICAL,
    /// `Environment::set_rotation` does not turn the screen.
    Upright = raw::RETRO_VIDEO_SCREEN_FLAG_UPRIGHT,
    /// On a `Layer`: off until the user turns it on.
    LayerOff = raw::RETRO_VIDEO_SCREEN_FLAG_LAYER_OFF,
    /// Drawn without the frontend's shader until the user picks one for it.
    NoShader = raw::RETRO_VIDEO_SCREEN_FLAG_NO_SHADER,
}

pub type VideoScreenFlags = BitFlags<VideoScreenFlag>;

/// How a `Layer` screen is drawn onto its stack. An open list: a frontend
/// leaves out a layer whose blend it does not draw.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VideoScreenBlend {
    #[default]
    Alpha,
    Add,
    Multiply,
    /// Replaces what is under it; alpha and opacity are not read.
    None,
    Unknown(u32),
}

impl VideoScreenBlend {
    const fn as_raw(self) -> u32 {
        match self {
            Self::Alpha => raw::RETRO_VIDEO_SCREEN_BLEND_ALPHA,
            Self::Add => raw::RETRO_VIDEO_SCREEN_BLEND_ADD,
            Self::Multiply => raw::RETRO_VIDEO_SCREEN_BLEND_MULTIPLY,
            Self::None => raw::RETRO_VIDEO_SCREEN_BLEND_NONE,
            Self::Unknown(blend) => blend,
        }
    }
}

/// An image screen's pixel format, in native byte order. An open list: a
/// frontend leaves out a screen whose format it does not take.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VideoScreenFormat {
    #[default]
    Xrgb8888,
    Rgb565,
    /// Straight alpha in the top byte. Only on a `Layer`'s image, while the
    /// status flag of its blend is set.
    Argb8888,
    Unknown(u32),
}

impl VideoScreenFormat {
    pub const fn as_raw(self) -> u32 {
        match self {
            Self::Xrgb8888 => raw::retro_pixel_format::Xrgb8888 as u32,
            Self::Rgb565 => raw::retro_pixel_format::Rgb565 as u32,
            Self::Argb8888 => raw::RETRO_VIDEO_SCREEN_FORMAT_ARGB8888,
            Self::Unknown(format) => format,
        }
    }

    /// Bytes per pixel, if the library knows the format.
    pub const fn pixel_size(self) -> Option<usize> {
        match self {
            Self::Xrgb8888 | Self::Argb8888 => Some(4),
            Self::Rgb565 => Some(2),
            Self::Unknown(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum VideoScreenPixels<'a> {
    Copied(&'a [u8]),
    Lent(&'a VideoScreenBuffer),
    Held,
}

/// The pixels of a screen that is not in the frame, first row on top.
///
/// `serial` is the core's own counter, not emulated state: change it exactly
/// when the pixels change, and when a size or format changes.
#[derive(Clone, Copy, Debug)]
pub struct VideoScreenImage<'a> {
    pixels: VideoScreenPixels<'a>,
    width: u32,
    height: u32,
    pitch: usize,
    format: VideoScreenFormat,
    aspect_ratio: f32,
    serial: u32,
}

impl<'a> VideoScreenImage<'a> {
    /// Pixels the frontend copies during the call, rows `pitch` bytes apart.
    pub fn new(
        pixels: &'a [u8],
        width: u32,
        height: u32,
        pitch: usize,
        format: VideoScreenFormat,
        serial: u32,
    ) -> Self {
        Self {
            pixels: VideoScreenPixels::Copied(pixels),
            width,
            height,
            pitch,
            format,
            aspect_ratio: 0.0,
            serial,
        }
    }

    /// A lent buffer, handed back filled, with a new `serial`. Once a map
    /// carrying it is accepted without leaving its screen out, the frontend
    /// has taken it and `VideoScreenBuffer::pixels` returns `None`.
    pub fn lent(buffer: &'a VideoScreenBuffer, serial: u32) -> Self {
        Self {
            pixels: VideoScreenPixels::Lent(buffer),
            width: buffer.width,
            height: buffer.height,
            pitch: buffer.pitch,
            format: buffer.format,
            aspect_ratio: 0.0,
            serial,
        }
    }

    /// The image the frontend holds, with the size, format and `serial` it
    /// was last sent with. The frontend reads no pixels.
    pub fn held(
        width: u32,
        height: u32,
        pitch: usize,
        format: VideoScreenFormat,
        serial: u32,
    ) -> Self {
        Self {
            pixels: VideoScreenPixels::Held,
            width,
            height,
            pitch,
            format,
            aspect_ratio: 0.0,
            serial,
        }
    }

    /// As `VideoView::aspect_ratio`.
    pub fn with_aspect_ratio(mut self, aspect_ratio: f32) -> Self {
        self.aspect_ratio = aspect_ratio;
        self
    }

    /// The raw image, or `None` if its pixels cannot be sent: too few bytes
    /// for `height` rows of `pitch`, or a buffer lent for another screen or
    /// already taken.
    fn as_raw(&self, screen: usize) -> Option<raw::retro_video_screen_image> {
        let data = match self.pixels {
            VideoScreenPixels::Copied(pixels) => {
                let needed = self.pitch.checked_mul(self.height as usize)?;
                if pixels.len() < needed {
                    return None;
                }
                pixels.as_ptr().cast::<c_void>()
            }
            VideoScreenPixels::Lent(buffer) => {
                if buffer.screen as usize != screen || !buffer.is_lent() {
                    return None;
                }
                buffer.lend.pixels.cast_const().cast::<c_void>()
            }
            VideoScreenPixels::Held => ptr::null(),
        };
        Some(raw::retro_video_screen_image {
            data,
            width: self.width,
            height: self.height,
            pitch: self.pitch,
            format: self.format.as_raw(),
            aspect_ratio: self.aspect_ratio,
            serial: self.serial,
        })
    }
}

/// One screen of a map. A field left at its default keeps the frontend's
/// usual behaviour.
#[derive(Clone, Copy, Debug, Default)]
pub struct VideoScreen<'a> {
    /// UTF-8. `None`: the frontend names it.
    pub name: Option<&'a CStr>,
    pub flags: VideoScreenFlags,
    pub state: VideoScreenState,
    pub show: VideoScreenShow,
    /// The screen it is sized against; for `Over`, the one it is drawn
    /// over; for `Layer`, its stack's root.
    pub base: u32,
    /// Share of `base`'s shown height; 0 is the default.
    pub size: f32,
    pub anchor: VideoScreenAnchor,
    /// `Over`: 0 is the frontend's default. `Layer`: 0 is opaque.
    pub opacity: f32,
    /// Layout position from 1. 0 on every screen orders by screen number.
    pub order: u32,
    /// Bit n: owned by the player on input port n.
    pub owners: u32,
    /// The screen it swaps places with.
    pub swap_with: Option<u32>,
    /// Panorama group from 1; 0 is none.
    pub group: u32,
    /// `None`: drawn from views.
    pub image: Option<VideoScreenImage<'a>>,
    pub blend: VideoScreenBlend,
    /// `Layer`: place in `base`'s stack, lowest first.
    pub z: u32,
    /// `Layer`: rectangle in `base`'s extent, which spans 0 to 1 both ways.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl VideoScreen<'_> {
    fn as_raw(&self) -> raw::retro_video_screen {
        raw::retro_video_screen {
            name: self.name.map_or(ptr::null(), CStr::as_ptr),
            flags: self.flags.bits(),
            state: self.state.as_raw(),
            show: self.show.as_raw(),
            base: self.base,
            size: self.size,
            anchor: self.anchor.as_raw(),
            opacity: self.opacity,
            order: self.order,
            owners: self.owners,
            swap_with: self.swap_with.map_or(0, |screen| screen.saturating_add(1)),
            group: self.group,
            image: ptr::null(),
            blend: self.blend.as_raw(),
            z: self.z,
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        }
    }
}

/// The argument of `Environment::set_video_views`. `VideoViews::default()`
/// has no views, which clears the frontend's map.
#[derive(Clone, Copy, Debug, Default)]
pub struct VideoViews<'a> {
    pub views: &'a [VideoView],
    /// The `Left` and `Right` views were drawn from this frame's headset eye
    /// poses. Changes nothing without `VideoViewsStatus::Hmd`.
    pub tracked: bool,
    /// The space a tracked map's poses are in.
    pub reference_space: VrReferenceSpace,
    /// `None` sends no screen information.
    pub screens: Option<&'a [VideoScreen<'a>]>,
}

impl VideoViews<'_> {
    pub const MAX_VIEWS: usize = raw::RETRO_VIDEO_VIEWS_MAX;
    pub const MAX_SCREENS: usize = raw::RETRO_VIDEO_SCREENS_MAX;
}

/// The frontend's answer to an accepted map.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct VideoViewsAccepted {
    /// Bit n: the frontend left out screen n.
    pub screens_left_out: u32,
    /// One eye's recommended render size, while `VideoViewsStatus::Hmd` is
    /// set.
    pub recommended_view_size: Option<(u32, u32)>,
}

impl VideoViewsAccepted {
    pub const fn left_out(&self, screen: u32) -> bool {
        screen < u32::BITS && self.screens_left_out & (1 << screen) != 0
    }
}

/// The library's side of a lend. The frontend's memory stays valid while
/// `open` is true; closing takes the lock, so it waits for any writer.
#[derive(Debug)]
pub(crate) struct VideoScreenLend {
    pixels: *mut u8,
    len: usize,
    open: Mutex<bool>,
}

// SAFETY: The pointer is only dereferenced while `open` is locked and true.
unsafe impl Send for VideoScreenLend {}
unsafe impl Sync for VideoScreenLend {}

impl VideoScreenLend {
    pub(crate) fn close(&self) {
        *self.open.lock().unwrap_or_else(PoisonError::into_inner) = false;
    }

    fn is_open(&self) -> bool {
        *self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A buffer the frontend lent for an image screen's pixels, which the core
/// fills and hands back with `VideoScreenImage::lent`.
///
/// The lend ends when the frontend takes the buffer, when the core asks for
/// another buffer for the same screen, or when content unloads. The core may
/// fill it from a thread of its own.
#[derive(Debug)]
pub struct VideoScreenBuffer {
    lend: Arc<VideoScreenLend>,
    screen: u32,
    width: u32,
    height: u32,
    format: VideoScreenFormat,
    pitch: usize,
}

impl VideoScreenBuffer {
    pub fn screen(&self) -> u32 {
        self.screen
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn format(&self) -> VideoScreenFormat {
        self.format
    }

    /// Bytes from one row to the next.
    pub fn pitch(&self) -> usize {
        self.pitch
    }

    pub fn is_lent(&self) -> bool {
        self.lend.is_open()
    }

    /// The pixels, first row on top, rows `pitch` bytes apart; `None` once the
    /// lend has ended. They start zeroed: write every pixel.
    pub fn pixels(&mut self) -> Option<VideoScreenBufferPixels<'_>> {
        let open = self
            .lend
            .open
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !*open {
            return None;
        }
        // SAFETY: The frontend keeps the buffer valid while the lend is open,
        // and the lock keeps it open until the returned guard drops.
        // `&mut self` makes this the only view of the pixels.
        let pixels = unsafe { std::slice::from_raw_parts_mut(self.lend.pixels, self.lend.len) };
        Some(VideoScreenBufferPixels {
            _open: open,
            pixels,
        })
    }
}

/// A lent buffer's pixels, kept valid while this lives.
pub struct VideoScreenBufferPixels<'a> {
    _open: MutexGuard<'a, bool>,
    pixels: &'a mut [u8],
}

impl Deref for VideoScreenBufferPixels<'_> {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.pixels
    }
}

impl DerefMut for VideoScreenBufferPixels<'_> {
    fn deref_mut(&mut self) -> &mut [u8] {
        self.pixels
    }
}

impl Environment<'_> {
    /// `RETRO_ENVIRONMENT_GET_VIDEO_VIEWS_STATUS`. Empty when the frontend
    /// does not know views. Reliable from the first `run`.
    pub fn video_views_status(&mut self) -> VideoViewsStatusFlags {
        let mut status = 0u32;
        if self.call_env(
            raw::RETRO_ENVIRONMENT_GET_VIDEO_VIEWS_STATUS,
            (&mut status as *mut u32).cast::<c_void>(),
        ) {
            VideoViewsStatusFlags::from_bits_truncate(status)
        } else {
            VideoViewsStatusFlags::empty()
        }
    }

    /// Sends a map with `RETRO_ENVIRONMENT_SET_VIDEO_VIEWS`, from `load_game`
    /// or `run`, before the frame it describes. Send it every `run`: an
    /// unchanged map is cheap for the frontend.
    ///
    /// `None` when the frontend refuses the map or does not know the call, or
    /// before the call when the map has more than `VideoViews::MAX_VIEWS`
    /// views or `MAX_SCREENS` screens, or an image it cannot send. Either way
    /// the packed frame is still shown.
    pub fn set_video_views(&mut self, map: &VideoViews<'_>) -> Option<VideoViewsAccepted> {
        let screens = map.screens.unwrap_or_default();
        if map.views.len() > VideoViews::MAX_VIEWS || screens.len() > VideoViews::MAX_SCREENS {
            return None;
        }

        let mut views = [raw::retro_video_view::default(); VideoViews::MAX_VIEWS];
        for (raw_view, view) in views.iter_mut().zip(map.views) {
            *raw_view = view.as_raw();
        }
        let mut images = [raw::retro_video_screen_image::default(); VideoViews::MAX_SCREENS];
        let mut lends: [Option<&Arc<VideoScreenLend>>; VideoViews::MAX_SCREENS] =
            [None; VideoViews::MAX_SCREENS];
        for (index, screen) in screens.iter().enumerate() {
            if let Some(image) = &screen.image {
                images[index] = image.as_raw(index)?;
                if let VideoScreenPixels::Lent(buffer) = image.pixels {
                    lends[index] = Some(&buffer.lend);
                }
            }
        }
        let mut raw_screens = [raw::retro_video_screen::default(); VideoViews::MAX_SCREENS];
        for (index, screen) in screens.iter().enumerate() {
            raw_screens[index] = screen.as_raw();
            if screen.image.is_some() {
                raw_screens[index].image = &images[index];
            }
        }

        let mut screens_left_out = 0u32;
        let mut flags = 0;
        if map.tracked {
            flags |= raw::RETRO_VIDEO_VIEWS_FLAG_TRACKED;
        }
        if map.screens.is_some() {
            flags |= raw::RETRO_VIDEO_VIEWS_FLAG_SCREENS;
        }
        let mut raw_map = raw::retro_video_views {
            views: if map.views.is_empty() {
                ptr::null()
            } else {
                views.as_ptr()
            },
            num_views: map.views.len() as u32,
            flags,
            reference_space: map.reference_space.as_raw(),
            recommended_view_width: 0,
            recommended_view_height: 0,
            num_screens: screens.len() as u32,
            screens: if screens.is_empty() {
                ptr::null()
            } else {
                raw_screens.as_ptr()
            },
            screens_left_out: &mut screens_left_out,
        };
        if !self.call_env(
            raw::RETRO_ENVIRONMENT_SET_VIDEO_VIEWS,
            (&mut raw_map as *mut raw::retro_video_views).cast::<c_void>(),
        ) {
            return None;
        }

        // A buffer handed in on a screen that was not left out is the
        // frontend's now.
        for (index, lend) in lends.iter().enumerate() {
            if let Some(lend) = lend
                && screens_left_out & (1 << index) == 0
            {
                lend.close();
                let slot = &mut self.state.video_screen_lends[index];
                if slot.as_ref().is_some_and(|held| Arc::ptr_eq(held, lend)) {
                    *slot = None;
                }
            }
        }
        let recommended_view_size = (raw_map.recommended_view_width != 0
            && raw_map.recommended_view_height != 0)
            .then_some((
                raw_map.recommended_view_width,
                raw_map.recommended_view_height,
            ));
        Some(VideoViewsAccepted {
            screens_left_out,
            recommended_view_size,
        })
    }

    /// Borrows a frontend buffer for an image screen's pixels
    /// (`RETRO_ENVIRONMENT_GET_VIDEO_SCREEN_BUFFER`), to hand back with
    /// `VideoScreenImage::lent` instead of pixels the frontend copies.
    ///
    /// Asking again for the same screen ends that screen's earlier lend, even
    /// when this call fails. Ask from `run`: during `load_game` the frontend
    /// may not lend. `None` when it cannot lend now, for a screen at or above
    /// `VideoViews::MAX_SCREENS`, and for a format the library does not know.
    pub fn video_screen_buffer(
        &mut self,
        screen: u32,
        width: u32,
        height: u32,
        format: VideoScreenFormat,
    ) -> Option<VideoScreenBuffer> {
        let slot = usize::try_from(screen)
            .ok()
            .filter(|&slot| slot < VideoViews::MAX_SCREENS)?;
        let row_bytes = (width as usize).checked_mul(format.pixel_size()?)?;
        if row_bytes == 0 || height == 0 {
            return None;
        }
        if let Some(earlier) = self.state.video_screen_lends[slot].take() {
            earlier.close();
        }

        let mut request = raw::retro_video_screen_buffer {
            screen,
            width,
            height,
            format: format.as_raw(),
            ..Default::default()
        };
        if !self.call_env(
            raw::RETRO_ENVIRONMENT_GET_VIDEO_SCREEN_BUFFER,
            (&mut request as *mut raw::retro_video_screen_buffer).cast::<c_void>(),
        ) || request.data.is_null()
            || request.pitch < row_bytes
        {
            return None;
        }
        // The last row need not run to the full pitch.
        let len = request
            .pitch
            .checked_mul(height as usize - 1)?
            .checked_add(row_bytes)?;
        let pixels = request.data.cast::<u8>();
        // SAFETY: The frontend lent `len` writable bytes. Zeroing them means
        // the core never reads memory nothing has written.
        unsafe { ptr::write_bytes(pixels, 0, len) };

        let lend = Arc::new(VideoScreenLend {
            pixels,
            len,
            open: Mutex::new(true),
        });
        self.state.video_screen_lends[slot] = Some(Arc::clone(&lend));
        Some(VideoScreenBuffer {
            lend,
            screen,
            width,
            height,
            format,
            pitch: request.pitch,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        VideoScreenBlend, VideoScreenFormat, VideoScreenImage, VideoViewEye, VideoViewsAccepted,
    };

    #[test]
    fn image_refuses_pixels_shorter_than_its_rows() {
        let pixels = [0u8; 15];
        let image = VideoScreenImage::new(&pixels, 2, 2, 8, VideoScreenFormat::Xrgb8888, 1);
        assert!(image.as_raw(0).is_none());

        let pixels = [0u8; 16];
        let image = VideoScreenImage::new(&pixels, 2, 2, 8, VideoScreenFormat::Xrgb8888, 1);
        let raw = image.as_raw(0).expect("16 bytes hold two rows of 8");
        assert_eq!(raw.data, pixels.as_ptr().cast());
        assert_eq!(raw.format, 1);
    }

    #[test]
    fn held_image_sends_no_pixels() {
        let image = VideoScreenImage::held(48, 32, 192, VideoScreenFormat::Xrgb8888, 3)
            .with_aspect_ratio(1.5);
        let raw = image.as_raw(1).expect("a held image needs no pixels");
        assert!(raw.data.is_null());
        assert_eq!(raw.serial, 3);
        assert_eq!(raw.aspect_ratio, 1.5);
    }

    #[test]
    fn open_list_values_pass_through() {
        assert_eq!(VideoScreenFormat::Argb8888.as_raw(), 0x100);
        assert_eq!(VideoScreenFormat::Unknown(0x200).as_raw(), 0x200);
        assert_eq!(VideoScreenFormat::Unknown(0x200).pixel_size(), None);
        assert_eq!(VideoScreenBlend::Unknown(9).as_raw(), 9);
        assert_eq!(VideoViewEye::Right.as_raw(), 2);
    }

    #[test]
    fn accepted_map_reports_left_out_screens() {
        let accepted = VideoViewsAccepted {
            screens_left_out: 0b100,
            recommended_view_size: None,
        };
        assert!(accepted.left_out(2));
        assert!(!accepted.left_out(1));
        assert!(!accepted.left_out(40));
    }
}
