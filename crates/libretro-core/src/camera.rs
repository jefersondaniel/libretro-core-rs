//! Camera capability, request, frame, and service-interface wrappers.
//!
//! Camera callbacks are event-shaped: cores register handlers through
//! `CoreEventConfig`, while camera start/stop capability is exposed through the
//! typed `CameraInterface` service.

use enumflags2::{BitFlags, bitflags};

use crate::raw;

#[bitflags]
#[repr(u64)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CameraCapability {
    OpenGlTexture = 1u64 << (raw::retro_camera_buffer::OpenGlTexture as u64),
    RawFramebuffer = 1u64 << (raw::retro_camera_buffer::RawFramebuffer as u64),
    /// The capture device's own 4:2:0 YCbCr planes, with no conversion pass.
    Planar = 1u64 << (raw::retro_camera_buffer::Planar as u64),
}

pub type CameraCapabilities = BitFlags<CameraCapability>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CameraFrameSize {
    pub width: u32,
    pub height: u32,
}

impl CameraFrameSize {
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    pub const fn frontend_default() -> Self {
        Self {
            width: 0,
            height: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CameraRequest {
    pub capabilities: CameraCapabilities,
    pub size: CameraFrameSize,
}

impl CameraRequest {
    pub fn raw_framebuffer() -> Self {
        Self {
            capabilities: CameraCapabilities::from(CameraCapability::RawFramebuffer),
            size: CameraFrameSize::frontend_default(),
        }
    }

    pub fn open_gl_texture() -> Self {
        Self {
            capabilities: CameraCapabilities::from(CameraCapability::OpenGlTexture),
            size: CameraFrameSize::frontend_default(),
        }
    }

    pub fn planar() -> Self {
        Self {
            capabilities: CameraCapabilities::from(CameraCapability::Planar),
            size: CameraFrameSize::frontend_default(),
        }
    }

    pub fn with_size(mut self, size: CameraFrameSize) -> Self {
        self.size = size;
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CameraRawFrame<'a> {
    pub pixels: &'a [u32],
    pub width: u32,
    pub height: u32,
    pub pitch_bytes: usize,
}

impl<'a> CameraRawFrame<'a> {
    pub(crate) unsafe fn from_raw(
        buffer: *const u32,
        width: u32,
        height: u32,
        pitch_bytes: usize,
    ) -> Option<Self> {
        if buffer.is_null() {
            return None;
        }
        let words_per_row = pitch_bytes.checked_div(std::mem::size_of::<u32>())?;
        let len = words_per_row.checked_mul(height as usize)?;
        Some(Self {
            pixels: unsafe { std::slice::from_raw_parts(buffer, len) },
            width,
            height,
            pitch_bytes,
        })
    }
}

#[bitflags]
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CameraPlanarFlag {
    /// Luma spans 0..=255 rather than 16..=235.
    FullRange = raw::RETRO_CAMERA_PLANAR_FULL_RANGE,
    /// The BT.709 matrix rather than BT.601.
    Bt709 = raw::RETRO_CAMERA_PLANAR_BT709,
}

pub type CameraPlanarFlags = BitFlags<CameraPlanarFlag>;

/// One plane of a `CameraPlanarFrame`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CameraPlane<'a> {
    /// From the plane's first sample through its last.
    pub data: &'a [u8],
    /// Bytes from one row's start to the next.
    pub stride: usize,
}

/// One 8-bit 4:2:0 YCbCr frame, as the capture device produced it.
///
/// Covers NV12, NV21, and I420: each chroma row covers two luma rows, and
/// horizontally adjacent chroma samples are `chroma_step` bytes apart. NV12
/// and NV21 interleave Cb and Cr, so their `cb` and `cr` planes overlap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CameraPlanarFrame<'a> {
    pub y: CameraPlane<'a>,
    pub cb: CameraPlane<'a>,
    pub cr: CameraPlane<'a>,
    /// 1 for I420; 2 for NV12 and NV21.
    pub chroma_step: usize,
    /// In luma pixels.
    pub width: u32,
    pub height: u32,
    /// Clockwise degrees that turn the frame upright: 0, 90, 180, or 270.
    pub rotation: u32,
    pub flags: CameraPlanarFlags,
}

impl<'a> CameraPlanarFrame<'a> {
    /// `None` for an empty frame, a null plane, or a chroma step other than
    /// 1 or 2.
    ///
    /// # Safety
    ///
    /// `frame` must be null or point to a frame whose planes hold `width` by
    /// `height` luma samples and the matching chroma samples at its strides,
    /// valid for `'a`.
    pub(crate) unsafe fn from_raw(frame: *const raw::retro_camera_planar_frame) -> Option<Self> {
        // SAFETY: Guaranteed by the caller.
        let frame = unsafe { frame.as_ref() }?;
        if frame.width == 0 || frame.height == 0 || !matches!(frame.chroma_step, 1 | 2) {
            return None;
        }
        let width = frame.width as usize;
        let height = frame.height as usize;
        let chroma_width = width.div_ceil(2);
        let chroma_height = height.div_ceil(2);
        // Each plane ends at its last sample, not at a full final row, so
        // NV12's `cr` never reaches past the interleaved plane.
        let plane = |index: usize, rows: usize, last_row: usize| -> Option<CameraPlane<'a>> {
            let start = frame.planes[index];
            if start.is_null() {
                return None;
            }
            let stride = frame.strides[index];
            let len = stride.checked_mul(rows - 1)?.checked_add(last_row)?;
            Some(CameraPlane {
                // SAFETY: The caller guarantees the plane holds these samples.
                data: unsafe { std::slice::from_raw_parts(start, len) },
                stride,
            })
        };
        let chroma_row = (chroma_width - 1) * frame.chroma_step + 1;
        Some(Self {
            y: plane(0, height, width)?,
            cb: plane(1, chroma_height, chroma_row)?,
            cr: plane(2, chroma_height, chroma_row)?,
            chroma_step: frame.chroma_step,
            width: frame.width,
            height: frame.height,
            rotation: frame.rotation,
            flags: CameraPlanarFlags::from_bits_truncate(frame.flags),
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CameraTextureId(u32);

impl CameraTextureId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }

    pub const fn get(self) -> u32 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CameraTextureTarget(u32);

impl CameraTextureTarget {
    pub const fn new(target: u32) -> Self {
        Self(target)
    }

    pub const fn get(self) -> u32 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraTextureFrame {
    pub texture_id: CameraTextureId,
    pub texture_target: CameraTextureTarget,
    pub affine: [f32; 9],
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CameraInterface {
    raw: raw::retro_camera_callback,
}

impl CameraInterface {
    pub(crate) const fn from_raw(raw: raw::retro_camera_callback) -> Self {
        Self { raw }
    }

    pub const fn is_available(self) -> bool {
        self.raw.start.is_some() && self.raw.stop.is_some()
    }

    pub fn start(self) -> bool {
        self.raw.start.is_some_and(|start| unsafe { start() })
    }

    pub fn stop(self) -> bool {
        let Some(stop) = self.raw.stop else {
            return false;
        };
        unsafe { stop() };
        true
    }

    pub fn capabilities(self) -> CameraCapabilities {
        CameraCapabilities::from_bits_truncate(self.raw.caps)
    }

    pub const fn size(self) -> CameraFrameSize {
        CameraFrameSize {
            width: self.raw.width,
            height: self.raw.height,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CameraCapabilities, CameraCapability, CameraFrameSize, CameraInterface, CameraPlanarFlag,
        CameraPlanarFrame, CameraRequest, CameraTextureId, CameraTextureTarget,
    };
    use crate::raw;

    #[test]
    fn camera_capabilities_encode_libretro_bits() {
        let capabilities = CameraCapabilities::from(CameraCapability::RawFramebuffer)
            | CameraCapability::OpenGlTexture;

        assert!(capabilities.contains(CameraCapability::RawFramebuffer));
        assert!(capabilities.contains(CameraCapability::OpenGlTexture));
        assert_eq!(capabilities.bits(), 0b11);
    }

    #[test]
    fn camera_request_preserves_size_hints() {
        let request = CameraRequest::raw_framebuffer().with_size(CameraFrameSize::new(320, 240));

        assert_eq!(request.size, CameraFrameSize::new(320, 240));
        assert!(
            request
                .capabilities
                .contains(CameraCapability::RawFramebuffer)
        );
        assert!(
            CameraRequest::open_gl_texture()
                .capabilities
                .contains(CameraCapability::OpenGlTexture)
        );
    }

    #[test]
    fn empty_camera_interface_reports_unavailable() {
        let camera = CameraInterface::default();

        assert!(!camera.is_available());
        assert!(!camera.start());
        assert!(!camera.stop());
        assert!(camera.capabilities().is_empty());
        assert_eq!(camera.size(), CameraFrameSize::frontend_default());
    }

    #[test]
    fn camera_texture_newtypes_preserve_raw_values() {
        assert_eq!(CameraTextureId::new(7).get(), 7);
        assert_eq!(CameraTextureTarget::new(0x0de1).get(), 0x0de1);
    }

    #[test]
    fn planar_frames_end_each_plane_at_its_last_sample() {
        // 3x3 NV12: luma rows of stride 4, then one interleaved CbCr plane
        // with two chroma rows of two samples each.
        let luma = [10u8, 11, 12, 0, 13, 14, 15, 0, 16, 17, 18];
        let chroma = [1u8, 2, 3, 4, 0, 0, 5, 6, 7, 8];
        let nv12 = raw::retro_camera_planar_frame {
            planes: [luma.as_ptr(), chroma.as_ptr(), chroma[1..].as_ptr()],
            strides: [4, 6, 6],
            chroma_step: 2,
            width: 3,
            height: 3,
            rotation: 90,
            flags: raw::RETRO_CAMERA_PLANAR_FULL_RANGE,
        };

        let frame = unsafe { CameraPlanarFrame::from_raw(&nv12) }.expect("frame should be valid");
        assert_eq!(frame.y.data, &luma[..]);
        assert_eq!(frame.cb.data, &chroma[..9]);
        assert_eq!(frame.cr.data, &chroma[1..]);
        assert_eq!(frame.cb.stride, 6);
        assert_eq!(frame.rotation, 90);
        assert_eq!(frame.flags, CameraPlanarFlag::FullRange);

        let bad_step = raw::retro_camera_planar_frame {
            chroma_step: 0,
            ..nv12
        };
        assert!(unsafe { CameraPlanarFrame::from_raw(&bad_step) }.is_none());
        assert!(unsafe { CameraPlanarFrame::from_raw(std::ptr::null()) }.is_none());
        assert_eq!(
            CameraCapabilities::from(CameraCapability::Planar).bits(),
            1 << raw::retro_camera_buffer::Planar as u64
        );
    }
}
