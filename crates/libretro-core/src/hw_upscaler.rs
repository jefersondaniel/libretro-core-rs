//! The frontend's temporal upscaler for hardware-rendered cores.
//!
//! An upscaler such as DLSS, FSR or XeSS takes the core's frames at a lower
//! render size and produces the output size, using the depth, motion vectors
//! and jitter the core hands over beside the color image.

use std::ffi::c_void;
use std::ptr;

use enumflags2::{BitFlags, bitflags};

use crate::{Environment, raw};

/// An image of the hardware context's API, named as the color image is in
/// the context's render interface.
///
/// Vulkan: a `VkImage`, a `VkImageView` over one mip and one layer, a
/// `VkFormat`, and the `VkImageLayout` the image is in when the frontend
/// reads it. Direct3D 12: an `ID3D12Resource *`, no view, a `DXGI_FORMAT`,
/// and the `D3D12_RESOURCE_STATES` it is in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct HwUpscalerImage {
    pub image: u64,
    pub view: u64,
    pub format: u32,
    pub state: u32,
    pub width: u32,
    pub height: u32,
}

impl HwUpscalerImage {
    const fn as_raw(self) -> raw::retro_hw_upscaler_image {
        raw::retro_hw_upscaler_image {
            image: self.image,
            view: self.view,
            format: self.format,
            state: self.state,
            width: self.width,
            height: self.height,
        }
    }
}

/// Something true of a frame's upscaler inputs.
#[bitflags]
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HwUpscalerFlag {
    /// The motion vectors include this frame's jitter, which the upscaler
    /// takes back out.
    MvJittered = raw::RETRO_HW_UPSCALER_MV_JITTERED,
    /// Depth runs from 1 at the near plane to 0 at the far plane.
    DepthInverted = raw::RETRO_HW_UPSCALER_DEPTH_INVERTED,
    /// The color image is unbounded linear light (scRGB in a float format),
    /// not display-encoded SDR.
    Hdr = raw::RETRO_HW_UPSCALER_HDR,
    /// Nothing of the previous frames applies, as after a cut, a reset or a
    /// state load: the upscaler starts its history over.
    Reset = raw::RETRO_HW_UPSCALER_RESET,
    /// The motion vectors are at the output size, not the render size.
    MvOutputRes = raw::RETRO_HW_UPSCALER_MV_OUTPUT_RES,
}

pub type HwUpscalerFlags = BitFlags<HwUpscalerFlag>;

/// What a frame brings beside its color image. Coordinates are render-size
/// texels, with (0, 0) at the top left and +y down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HwUpscalerInputs {
    pub flags: HwUpscalerFlags,
    /// Two-channel float (RG16F or RG32F): how far the surface seen at each
    /// pixel moved since the previous frame, in pixels after `mv_scale`.
    pub motion_vectors: HwUpscalerImage,
    /// Any one-channel or depth(-stencil) format.
    pub depth: HwUpscalerImage,
    /// A 1x1 float of the frame's exposure. `None` has the upscaler measure
    /// it.
    pub exposure: Option<HwUpscalerImage>,
    /// One channel, 1 where the color is translucent or has no depth or
    /// motion of its own, as for particles and overlays.
    pub transparency_mask: Option<HwUpscalerImage>,
    /// The projection's sub-pixel offset this frame, each in [-0.5, 0.5].
    /// A Halton (2, 3) sequence works well.
    pub jitter: [f32; 2],
    /// Multiplied into the motion vectors as stored. Negative flips an axis.
    pub mv_scale: [f32; 2],
    /// The exposure applied to the color before it was stored.
    pub pre_exposure: f32,
    /// A scale on the exposure used.
    pub exposure_scale: f32,
    /// This frame's duration in milliseconds.
    pub frame_time_ms: Option<f32>,
}

impl HwUpscalerInputs {
    /// Inputs with unit scales and no jitter.
    pub const fn new(motion_vectors: HwUpscalerImage, depth: HwUpscalerImage) -> Self {
        Self {
            flags: BitFlags::EMPTY,
            motion_vectors,
            depth,
            exposure: None,
            transparency_mask: None,
            jitter: [0.0; 2],
            mv_scale: [1.0; 2],
            pre_exposure: 1.0,
            exposure_scale: 1.0,
            frame_time_ms: None,
        }
    }

    fn as_raw(&self) -> raw::retro_hw_upscaler_inputs {
        let optional = |image: Option<HwUpscalerImage>| image.unwrap_or_default().as_raw();
        raw::retro_hw_upscaler_inputs {
            flags: self.flags.bits(),
            motion_vectors: self.motion_vectors.as_raw(),
            depth: self.depth.as_raw(),
            exposure: optional(self.exposure),
            transparency_mask: optional(self.transparency_mask),
            jitter_x: self.jitter[0],
            jitter_y: self.jitter[1],
            mv_scale_x: self.mv_scale[0],
            mv_scale_y: self.mv_scale[1],
            pre_exposure: self.pre_exposure,
            exposure_scale: self.exposure_scale,
            frame_time_ms: self.frame_time_ms.unwrap_or(0.0),
        }
    }
}

/// What the upscaler wants for the next frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HwUpscalerRequest {
    /// The content's size on screen.
    pub output_width: u32,
    pub output_height: u32,
    /// Render and hand over frames of this size.
    pub render_width: u32,
    pub render_height: u32,
    /// A frame between the minimum and maximum sizes is scaled from what it
    /// is. One outside them is shown without upscaling.
    pub min_render_width: u32,
    pub min_render_height: u32,
    pub max_render_width: u32,
    pub max_render_height: u32,
    /// The texture LOD bias that keeps textures' detail at the output size.
    pub mip_bias: f32,
}

impl HwUpscalerRequest {
    const fn from_raw(request: &raw::retro_hw_upscaler_request) -> Self {
        Self {
            output_width: request.output_width,
            output_height: request.output_height,
            render_width: request.render_width,
            render_height: request.render_height,
            min_render_width: request.min_render_width,
            min_render_height: request.min_render_height,
            max_render_width: request.max_render_width,
            max_render_height: request.max_render_height,
            mip_bias: request.mip_bias,
        }
    }
}

/// The frontend's temporal upscaler.
#[derive(Debug)]
pub struct HwRenderUpscaler<'a> {
    interface: &'a raw::retro_hw_render_upscaler_interface,
    /// Where the inputs live until the video refresh the frontend reads
    /// them in.
    inputs: &'a mut Option<Box<raw::retro_hw_upscaler_inputs>>,
}

impl HwRenderUpscaler<'_> {
    /// What the upscaler wants, or `None` while none takes the next frame:
    /// render as usual then. Ask every frame before rendering. While it
    /// answers, render at the render size with sub-pixel jitter, and without
    /// temporal or post-process anti-aliasing of the core's own.
    pub fn request(&self) -> Option<HwUpscalerRequest> {
        let get_request = self.interface.get_request?;
        let mut request = raw::retro_hw_upscaler_request::default();
        // SAFETY: The frontend's function with its own handle. Both stay
        // valid until `hw_context_destroy`, which cannot run while this
        // borrows the environment.
        unsafe { get_request(self.interface.handle, &mut request) }
            .then(|| HwUpscalerRequest::from_raw(&request))
    }

    /// This frame's depth, motion vectors and jitter, set before the color
    /// image is handed over and the video refresh. A frame without them, or
    /// with `None`, is shown without upscaling. Keep their images as long as
    /// the frame's color image.
    pub fn set_inputs(&mut self, inputs: Option<&HwUpscalerInputs>) {
        let Some(set_inputs) = self.interface.set_inputs else {
            return;
        };
        let inputs = match inputs {
            Some(inputs) => {
                let slot = self.inputs.get_or_insert_with(Default::default);
                **slot = inputs.as_raw();
                ptr::from_ref(&**slot)
            }
            None => ptr::null(),
        };
        // SAFETY: As in `request`. The frontend keeps the inputs pointer
        // until the video refresh; the inputs live in the core state, which
        // outlasts it, and change only in the next call here.
        unsafe { set_inputs(self.interface.handle, inputs) };
    }
}

impl Environment<'_> {
    /// The frontend's temporal upscaler
    /// (`RETRO_ENVIRONMENT_GET_HW_RENDER_UPSCALER_INTERFACE`).
    ///
    /// Ask in `load_game` beside `set_hw_render`: there it returns `None`
    /// and has the frontend make the context for the upscaler. Then ask from
    /// `hw_context_reset` on. `None` when the frontend has no upscaler for
    /// the context.
    pub fn hw_render_upscaler(&mut self) -> Option<HwRenderUpscaler<'_>> {
        let mut interface = ptr::null::<raw::retro_hw_render_upscaler_interface>();
        if !self.call_env(
            raw::RETRO_ENVIRONMENT_GET_HW_RENDER_UPSCALER_INTERFACE,
            (&mut interface as *mut *const raw::retro_hw_render_upscaler_interface)
                .cast::<c_void>(),
        ) || interface.is_null()
        {
            return None;
        }
        // SAFETY: On success the frontend stored its interface, valid until
        // `hw_context_destroy`, which cannot run while `self` is borrowed.
        let interface = unsafe { &*interface };
        if interface.interface_version < raw::RETRO_HW_RENDER_UPSCALER_INTERFACE_VERSION {
            return None;
        }
        Some(HwRenderUpscaler {
            interface,
            inputs: &mut self.state.upscaler_inputs,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{HwUpscalerFlag, HwUpscalerImage, HwUpscalerInputs};

    #[test]
    fn inputs_default_to_unit_scales_and_zero_for_unknowns() {
        let depth = HwUpscalerImage {
            image: 2,
            width: 640,
            height: 360,
            ..Default::default()
        };
        let inputs = HwUpscalerInputs {
            flags: HwUpscalerFlag::Reset | HwUpscalerFlag::DepthInverted,
            jitter: [0.25, -0.5],
            ..HwUpscalerInputs::new(HwUpscalerImage::default(), depth)
        }
        .as_raw();
        assert_eq!(inputs.flags, 0b1010);
        assert_eq!(inputs.depth.image, 2);
        assert_eq!(inputs.exposure.image, 0);
        assert_eq!((inputs.jitter_x, inputs.jitter_y), (0.25, -0.5));
        assert_eq!((inputs.mv_scale_x, inputs.mv_scale_y), (1.0, 1.0));
        assert_eq!((inputs.pre_exposure, inputs.exposure_scale), (1.0, 1.0));
        assert_eq!(inputs.frame_time_ms, 0.0);
    }
}
