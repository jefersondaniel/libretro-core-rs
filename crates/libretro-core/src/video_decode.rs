//! Frontend H.264 decoding.
//!
//! `VideoDecodeInterface` is the frontend's decoder table, and `VideoDecoder`
//! an RAII handle for one decoder. Each call takes one Annex-B access unit
//! and hands out 8-bit 4:2:0 pictures in display order.

use std::ffi::c_void;
use std::ptr::NonNull;

use crate::raw;

/// The frontend's H.264 decoder table.
#[derive(Clone, Copy, Debug, Default)]
pub struct VideoDecodeInterface {
    raw: raw::retro_video_decode_interface,
}

impl VideoDecodeInterface {
    pub(crate) const fn from_raw(raw: raw::retro_video_decode_interface) -> Self {
        Self { raw }
    }

    /// The version the frontend accepted. 2 adds deferred pictures and busy
    /// retries, 3 GPU leases, and 4 tags.
    pub const fn version(self) -> u32 {
        self.raw.interface_version
    }

    /// `None` when the frontend has no decoder to give.
    pub fn open(self) -> Option<VideoDecoder> {
        if self.raw.decode.is_none() || self.raw.drain.is_none() || self.raw.close.is_none() {
            return None;
        }
        let open = self.raw.open?;
        // SAFETY: The frontend's own entry point, which takes no arguments.
        let handle = NonNull::new(unsafe { open() })?;
        Some(VideoDecoder {
            handle,
            interface: self,
        })
    }
}

/// Why a decoder call gave no picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VideoDecodeError {
    /// The hardware is busy. Retry later; retry a busy decode with the same
    /// slice, not a copy of it.
    Busy,
    /// Malformed input, an unsupported stream, or a decoder failure.
    Failed,
    /// The frontend's interface version lacks the call.
    Unsupported,
}

/// One plane of a `VideoDecodeFrame`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoDecodePlane<'a> {
    /// From the plane's first sample through its last.
    pub data: &'a [u8],
    /// Bytes from one row's start to the next.
    pub stride: usize,
}

/// A decoded picture's 8-bit 4:2:0 planes. The chroma planes are half the
/// size, rounded up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoDecodeFrame<'a> {
    pub y: VideoDecodePlane<'a>,
    pub cb: VideoDecodePlane<'a>,
    pub cr: VideoDecodePlane<'a>,
    pub width: u32,
    pub height: u32,
    /// The hardware decoded the picture.
    pub hardware: bool,
}

impl<'a> VideoDecodeFrame<'a> {
    /// `None` for an empty frame, a null plane, or a stride shorter than its
    /// row.
    ///
    /// # Safety
    ///
    /// Non-null planes must hold `width` by `height` luma samples and the
    /// matching chroma samples at their strides, valid for `'a`.
    unsafe fn from_raw(frame: &raw::retro_video_decode_frame) -> Option<Self> {
        if frame.width == 0 || frame.height == 0 {
            return None;
        }
        let width = frame.width as usize;
        let height = frame.height as usize;
        let plane = |index: usize, row: usize, rows: usize| -> Option<VideoDecodePlane<'a>> {
            let start = frame.planes[index];
            let stride = frame.strides[index] as usize;
            if start.is_null() || stride < row {
                return None;
            }
            let len = stride.checked_mul(rows - 1)?.checked_add(row)?;
            Some(VideoDecodePlane {
                // SAFETY: The caller guarantees the plane holds these samples.
                data: unsafe { std::slice::from_raw_parts(start, len) },
                stride,
            })
        };
        Some(Self {
            y: plane(0, width, height)?,
            cb: plane(1, width.div_ceil(2), height.div_ceil(2))?,
            cr: plane(2, width.div_ceil(2), height.div_ceil(2))?,
            width: frame.width,
            height: frame.height,
            hardware: frame.hardware,
        })
    }
}

/// A deferred picture: its size, without its planes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct VideoDecodePicture {
    pub width: u32,
    pub height: u32,
    /// The hardware decoded the picture.
    pub hardware: bool,
}

/// Which GPU API a leased picture's handles belong to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VideoDecodeGpuApi {
    /// A `VkImage` and timeline semaphores on the hardware context's device.
    Vulkan,
    /// NT handles of a shared texture and of two shared `ID3D11Fence`s.
    D3d11,
    Unknown(u32),
}

impl VideoDecodeGpuApi {
    pub const fn from_raw(api: u32) -> Option<Self> {
        match api {
            0 => None,
            raw::RETRO_VIDEO_DECODE_GPU_VULKAN => Some(Self::Vulkan),
            raw::RETRO_VIDEO_DECODE_GPU_D3D11 => Some(Self::D3d11),
            other => Some(Self::Unknown(other)),
        }
    }

    pub const fn as_raw(self) -> u32 {
        match self {
            Self::Vulkan => raw::RETRO_VIDEO_DECODE_GPU_VULKAN,
            Self::D3d11 => raw::RETRO_VIDEO_DECODE_GPU_D3D11,
            Self::Unknown(api) => api,
        }
    }
}

/// A decoded picture leased on the GPU.
///
/// Wait for `wait` to reach `wait_value` before reading the image, keep its
/// layout, and signal `done` with `done_value` after the last read. Until
/// then the decoder does not write the image again. Give back a lease that
/// will not be read with [`abandon`](Self::abandon). Finish or abandon every
/// lease before the decoder drops or the hardware context is destroyed, and
/// keep no handle past its lease.
#[must_use = "signal `done` after the last read, or abandon the lease"]
#[derive(Debug)]
pub struct VideoDecodeGpuFrame {
    /// `None` from a frontend that does not say.
    pub api: Option<VideoDecodeGpuApi>,
    /// The `VkImage`, or the shared texture's NT handle.
    pub image: u64,
    /// Optional Y and CbCr `VkImageView`s, R8 and R8G8. Both are zero or
    /// neither is.
    pub plane_views: [u64; 2],
    pub wait: u64,
    pub wait_value: u64,
    pub done: u64,
    pub done_value: u64,
    pub width: u32,
    pub height: u32,
    /// Vulkan: the `VkImageLayout` the image is in. D3D11: which set of
    /// handles the decoder uses; open them again when it changes.
    pub layout: u32,
    /// The frontend's colour flags for the picture.
    pub yuv: u32,
    /// The frontend's pixel format for the picture.
    pub pixfmt: u32,
    /// The element of a decoder array that holds the picture. 0 for a
    /// standalone texture.
    pub array_slice: u32,
    /// The visible picture's origin within that element.
    pub crop_x: u32,
    pub crop_y: u32,
    abandon: Option<unsafe extern "C" fn(owner: *mut c_void, done: u64, done_value: u64)>,
    owner: *mut c_void,
}

impl VideoDecodeGpuFrame {
    fn from_raw(frame: &raw::retro_video_decode_gpu_frame) -> Self {
        Self {
            api: VideoDecodeGpuApi::from_raw(frame.api),
            image: frame.image,
            plane_views: frame.plane_views,
            wait: frame.wait,
            wait_value: frame.wait_value,
            done: frame.done,
            done_value: frame.done_value,
            width: frame.width,
            height: frame.height,
            layout: frame.layout,
            yuv: frame.yuv,
            pixfmt: frame.pixfmt,
            array_slice: frame.array_slice,
            crop_x: frame.crop_x,
            crop_y: frame.crop_y,
            abandon: frame.abandon,
            owner: frame.owner,
        }
    }

    /// Gives the lease back unread: the frontend signals `done` in the
    /// core's place.
    pub fn abandon(self) {
        if let Some(abandon) = self.abandon {
            // SAFETY: The frontend's callback with its own owner and the
            // lease's values, called once because `self` is consumed.
            unsafe { abandon(self.owner, self.done, self.done_value) };
        }
    }
}

/// One frontend decoder, closed on drop.
///
/// Calls on one decoder never overlap, but the decoder may move to another
/// thread. Drop it before the hardware context is destroyed.
#[derive(Debug)]
pub struct VideoDecoder {
    handle: NonNull<c_void>,
    interface: VideoDecodeInterface,
}

// SAFETY: The header asks the core to serialize the calls on each decoder,
// not to make them on one thread. `&mut self` serializes them, and the
// decoder is not `Sync`.
unsafe impl Send for VideoDecoder {}

impl VideoDecoder {
    /// Decodes one Annex-B access unit. `Ok(None)` when the decoder took it
    /// but holds its picture back for reordering.
    pub fn decode(
        &mut self,
        access_unit: &[u8],
    ) -> Result<Option<VideoDecodeFrame<'_>>, VideoDecodeError> {
        let decode = self
            .interface
            .raw
            .decode
            .ok_or(VideoDecodeError::Unsupported)?;
        let mut frame = raw::retro_video_decode_frame::default();
        // SAFETY: A live decoder, a slice valid for the call, and a frame to
        // write.
        let result = unsafe {
            decode(
                self.handle.as_ptr(),
                access_unit.as_ptr(),
                access_unit.len(),
                &mut frame,
            )
        };
        // SAFETY: The planes stay valid until the next call, which needs
        // `&mut self` again.
        unsafe { planes_for(result, &frame) }
    }

    /// Hands out a picture held back for reordering, for the end of a
    /// stream. `Ok(None)` once none is left.
    pub fn drain(&mut self) -> Result<Option<VideoDecodeFrame<'_>>, VideoDecodeError> {
        let drain = self
            .interface
            .raw
            .drain
            .ok_or(VideoDecodeError::Unsupported)?;
        let mut frame = raw::retro_video_decode_frame::default();
        // SAFETY: A live decoder and a frame to write.
        let result = unsafe { drain(self.handle.as_ptr(), &mut frame) };
        // SAFETY: As in `decode`.
        unsafe { planes_for(result, &frame) }
    }

    /// Like [`decode`](Self::decode), but leaves the picture where the
    /// decoder made it: get its planes with [`frame`](Self::frame), or lease
    /// it with [`gpu_frame`](Self::gpu_frame), before the next call.
    /// Version 2.
    pub fn decode_deferred(
        &mut self,
        access_unit: &[u8],
    ) -> Result<Option<VideoDecodePicture>, VideoDecodeError> {
        let decode_ex = self
            .interface
            .raw
            .decode_ex
            .ok_or(VideoDecodeError::Unsupported)?;
        let mut frame = raw::retro_video_decode_frame::default();
        // SAFETY: As in `decode`.
        let result = unsafe {
            decode_ex(
                self.handle.as_ptr(),
                access_unit.as_ptr(),
                access_unit.len(),
                &mut frame,
                raw::RETRO_VIDEO_DECODE_DEFER_PLANES,
            )
        };
        picture_for(result, &frame)
    }

    /// Like [`drain`](Self::drain), but deferred as
    /// [`decode_deferred`](Self::decode_deferred) is. Version 2.
    pub fn drain_deferred(&mut self) -> Result<Option<VideoDecodePicture>, VideoDecodeError> {
        let drain_ex = self
            .interface
            .raw
            .drain_ex
            .ok_or(VideoDecodeError::Unsupported)?;
        let mut frame = raw::retro_video_decode_frame::default();
        // SAFETY: A live decoder and a frame to write.
        let result = unsafe {
            drain_ex(
                self.handle.as_ptr(),
                &mut frame,
                raw::RETRO_VIDEO_DECODE_DEFER_PLANES,
            )
        };
        picture_for(result, &frame)
    }

    /// The planes of the picture the last call handed out, read back once.
    /// Version 2.
    pub fn frame(&mut self) -> Result<VideoDecodeFrame<'_>, VideoDecodeError> {
        let get_frame = self
            .interface
            .raw
            .get_frame
            .ok_or(VideoDecodeError::Unsupported)?;
        let mut frame = raw::retro_video_decode_frame::default();
        // SAFETY: A live decoder and a frame to write.
        let result = unsafe { get_frame(self.handle.as_ptr(), &mut frame) };
        // SAFETY: As in `decode`.
        match unsafe { planes_for(result, &frame) } {
            Ok(Some(frame)) => Ok(frame),
            Ok(None) => Err(VideoDecodeError::Failed),
            Err(error) => Err(error),
        }
    }

    /// Leases the last deferred picture on the GPU, once. Version 3.
    pub fn gpu_frame(&mut self) -> Result<VideoDecodeGpuFrame, VideoDecodeError> {
        let get_gpu_frame = self
            .interface
            .raw
            .get_gpu_frame
            .ok_or(VideoDecodeError::Unsupported)?;
        let mut frame = raw::retro_video_decode_gpu_frame::default();
        // SAFETY: A live decoder and a frame to write.
        match unsafe { get_gpu_frame(self.handle.as_ptr(), &mut frame) } {
            1 => Ok(VideoDecodeGpuFrame::from_raw(&frame)),
            2 => Err(VideoDecodeError::Busy),
            _ => Err(VideoDecodeError::Failed),
        }
    }

    /// Tags the picture the next decode opens. The tag comes back with that
    /// picture from [`tag`](Self::tag), since output is in display order.
    /// Version 4; `false` without.
    pub fn set_tag(&mut self, tag: u64) -> bool {
        let Some(set_tag) = self.interface.raw.set_tag else {
            return false;
        };
        // SAFETY: A live decoder.
        unsafe { set_tag(self.handle.as_ptr(), tag) };
        true
    }

    /// The tag of the picture the last decode or drain handed out. Version 4.
    pub fn tag(&self) -> Option<u64> {
        let get_tag = self.interface.raw.get_tag?;
        // SAFETY: A live decoder. `VideoDecoder` is not `Sync`, so this call
        // cannot overlap another.
        Some(unsafe { get_tag(self.handle.as_ptr()) })
    }
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        if let Some(close) = self.interface.raw.close {
            // SAFETY: A live decoder, closed once.
            unsafe { close(self.handle.as_ptr()) };
        }
    }
}

/// # Safety
///
/// `frame`'s planes must stay valid for `'a`.
unsafe fn planes_for<'a>(
    result: i32,
    frame: &raw::retro_video_decode_frame,
) -> Result<Option<VideoDecodeFrame<'a>>, VideoDecodeError> {
    match result {
        // SAFETY: Guaranteed by the caller.
        1 => unsafe { VideoDecodeFrame::from_raw(frame) }
            .map(Some)
            .ok_or(VideoDecodeError::Failed),
        0 => Ok(None),
        2 => Err(VideoDecodeError::Busy),
        _ => Err(VideoDecodeError::Failed),
    }
}

fn picture_for(
    result: i32,
    frame: &raw::retro_video_decode_frame,
) -> Result<Option<VideoDecodePicture>, VideoDecodeError> {
    match result {
        1 => Ok(Some(VideoDecodePicture {
            width: frame.width,
            height: frame.height,
            hardware: frame.hardware,
        })),
        0 => Ok(None),
        2 => Err(VideoDecodeError::Busy),
        _ => Err(VideoDecodeError::Failed),
    }
}

#[cfg(test)]
mod tests {
    use super::{VideoDecodeFrame, VideoDecodeGpuApi, VideoDecodeInterface};
    use crate::raw;

    #[test]
    fn gpu_api_maps_zero_to_unknown_producer() {
        assert_eq!(VideoDecodeGpuApi::from_raw(0), None);
        for api in 1..4 {
            assert_eq!(
                VideoDecodeGpuApi::from_raw(api).map(|api| api.as_raw()),
                Some(api)
            );
        }
        assert_eq!(
            VideoDecodeGpuApi::from_raw(3),
            Some(VideoDecodeGpuApi::Unknown(3))
        );
    }

    #[test]
    fn frame_planes_end_at_their_last_sample() {
        let y = [0u8; 4 * 3];
        let chroma = [0u8; 3 * 2];
        let frame = raw::retro_video_decode_frame {
            planes: [y.as_ptr(), chroma.as_ptr(), chroma.as_ptr()],
            strides: [4, 3, 3],
            width: 3,
            height: 3,
            hardware: false,
        };
        // SAFETY: The arrays hold every plane's samples.
        let frame = unsafe { VideoDecodeFrame::from_raw(&frame) }.expect("valid planes");
        assert_eq!(frame.y.data.len(), 4 * 2 + 3);
        assert_eq!(frame.cb.data.len(), 3 + 2);
        assert_eq!(frame.cr.stride, 3);

        let short = raw::retro_video_decode_frame {
            planes: [y.as_ptr(), chroma.as_ptr(), chroma.as_ptr()],
            strides: [4, 1, 3],
            width: 3,
            height: 3,
            hardware: false,
        };
        // SAFETY: As above.
        assert_eq!(unsafe { VideoDecodeFrame::from_raw(&short) }, None);
    }

    #[test]
    fn a_table_without_its_calls_opens_nothing() {
        assert!(VideoDecodeInterface::default().open().is_none());
    }
}
