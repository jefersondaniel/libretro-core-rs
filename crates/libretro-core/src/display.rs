//! HDR presentation and display metadata.
//!
//! Query these through `Environment` on the emulation thread, and again after
//! the frontend's presentation or settings change.

use enumflags2::{BitFlags, bitflags};

use crate::raw;

/// The `version` the library sends with both metadata queries.
pub(crate) const METADATA_VERSION: u32 = 1;

/// How the frontend presents frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HdrOutputMode {
    /// SDR, or no active output.
    #[default]
    Sdr,
    /// PQ with Rec. 2020 primaries.
    PqRec2020,
    /// Linear with Rec. 709 primaries.
    LinearRec709,
    Unknown(u32),
}

impl HdrOutputMode {
    pub const fn from_raw(mode: u32) -> Self {
        match mode {
            0 => Self::Sdr,
            1 => Self::PqRec2020,
            2 => Self::LinearRec709,
            other => Self::Unknown(other),
        }
    }

    pub const fn as_raw(self) -> u32 {
        match self {
            Self::Sdr => 0,
            Self::PqRec2020 => 1,
            Self::LinearRec709 => 2,
            Self::Unknown(mode) => mode,
        }
    }
}

/// A pixel format the frontend takes from the core as HDR input.
#[bitflags]
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HdrSourceFormat {
    /// `PixelFormat::Hdr10_2101010`.
    Hdr10_2101010 = raw::RETRO_HDR_SOURCE_FORMAT_HDR10_2101010,
    /// `PixelFormat::ScrgbRgba16f`.
    ScrgbRgba16f = raw::RETRO_HDR_SOURCE_FORMAT_SCRGB_RGBA16F,
}

pub type HdrSourceFormats = BitFlags<HdrSourceFormat>;

/// How the frontend expands SDR content's gamut in HDR output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SdrGamutExpansion {
    #[default]
    Accurate,
    Expanded,
    P3,
    Unrotated,
    Unknown(u32),
}

impl SdrGamutExpansion {
    pub const fn from_raw(expansion: u32) -> Self {
        match expansion {
            0 => Self::Accurate,
            1 => Self::Expanded,
            2 => Self::P3,
            3 => Self::Unrotated,
            other => Self::Unknown(other),
        }
    }

    pub const fn as_raw(self) -> u32 {
        match self {
            Self::Accurate => 0,
            Self::Expanded => 1,
            Self::P3 => 2,
            Self::Unrotated => 3,
            Self::Unknown(expansion) => expansion,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ToneMapOperator {
    #[default]
    FullSpectrumRational,
    Unknown(u32),
}

impl ToneMapOperator {
    pub const fn from_raw(operator: u32) -> Self {
        match operator {
            0 => Self::FullSpectrumRational,
            other => Self::Unknown(other),
        }
    }

    pub const fn as_raw(self) -> u32 {
        match self {
            Self::FullSpectrumRational => 0,
            Self::Unknown(operator) => operator,
        }
    }
}

/// The frontend's HDR presentation contract.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HdrMetadata {
    pub output_mode: HdrOutputMode,
    /// HDR pixel formats the frontend takes. Before video init, what it is
    /// configured to take: `set_pixel_format` can still refuse one.
    pub source_formats: HdrSourceFormats,
    /// The luminance the user takes as SDR white. Map normal output to it;
    /// content above it is what looks HDR.
    pub paper_white_nits: f32,
    /// The frontend's effective peak, a display-peak override included.
    pub max_nits: f32,
    pub min_nits: f32,
    pub expand_gamut: SdrGamutExpansion,
    /// Maximum content light level.
    pub max_cll: Option<f32>,
    /// Maximum frame-average light level.
    pub max_fall: Option<f32>,
    /// H.273 colour primaries code.
    pub color_primaries: Option<u32>,
    /// H.273 transfer characteristics code: 8 is linear, 16 is PQ.
    pub transfer_function: Option<u32>,
    /// Accepted `Hdr10_2101010` input gets no creative curve, paper-white
    /// scale, or SDR gamut expansion.
    pub passthrough: bool,
    pub tonemap_operator: ToneMapOperator,
}

impl HdrMetadata {
    pub(crate) fn from_raw(metadata: &raw::retro_hdr_metadata) -> Self {
        Self {
            output_mode: HdrOutputMode::from_raw(metadata.output_mode),
            source_formats: HdrSourceFormats::from_bits_truncate(metadata.source_formats),
            paper_white_nits: metadata.paper_white_nits,
            max_nits: metadata.max_nits,
            min_nits: metadata.min_nits,
            expand_gamut: SdrGamutExpansion::from_raw(metadata.expand_gamut),
            max_cll: known_nits(metadata.max_cll),
            max_fall: known_nits(metadata.max_fall),
            color_primaries: known_code(metadata.color_primaries),
            transfer_function: known_code(metadata.transfer_function),
            passthrough: metadata.passthrough,
            tonemap_operator: ToneMapOperator::from_raw(metadata.tonemap_operator),
        }
    }
}

/// The display's size and refresh range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DisplayGeometry {
    pub native_width: Option<u32>,
    pub native_height: Option<u32>,
    pub width_mm: Option<u32>,
    pub height_mm: Option<u32>,
    pub refresh_min_millihertz: Option<u32>,
    pub refresh_max_millihertz: Option<u32>,
}

impl DisplayGeometry {
    pub(crate) fn from_raw(geometry: &raw::retro_display_geometry) -> Self {
        Self {
            native_width: known_code(geometry.native_width),
            native_height: known_code(geometry.native_height),
            width_mm: known_code(geometry.width_mm),
            height_mm: known_code(geometry.height_mm),
            refresh_min_millihertz: known_code(geometry.refresh_min_mHz),
            refresh_max_millihertz: known_code(geometry.refresh_max_mHz),
        }
    }
}

/// A display's chromaticities, as CIE 1931 `[x, y]` pairs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisplayPrimaries {
    pub red: [f32; 2],
    pub green: [f32; 2],
    pub blue: [f32; 2],
    pub white: [f32; 2],
}

impl DisplayPrimaries {
    fn from_raw(xy: [u16; 8]) -> Option<Self> {
        if xy == [0; 8] {
            return None;
        }
        let pair = |i: usize| [f32::from(xy[i]) / 10_000.0, f32::from(xy[i + 1]) / 10_000.0];
        Some(Self {
            red: pair(0),
            green: pair(2),
            blue: pair(4),
            white: pair(6),
        })
    }
}

/// A transfer function a display supports.
#[bitflags]
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DisplayEotf {
    Sdr = 1 << 0,
    Pq = 1 << 1,
    Hlg = 1 << 2,
}

pub type DisplayEotfs = BitFlags<DisplayEotf>;

/// Where the frontend got a display's color capabilities.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DisplayCapabilitySource {
    User,
    /// EDID or CTA data.
    Edid,
    PlatformApi,
    Unknown(u32),
}

impl DisplayCapabilitySource {
    pub const fn from_raw(source: u32) -> Option<Self> {
        match source {
            0 => None,
            1 => Some(Self::User),
            2 => Some(Self::Edid),
            3 => Some(Self::PlatformApi),
            other => Some(Self::Unknown(other)),
        }
    }

    pub const fn as_raw(self) -> u32 {
        match self {
            Self::User => 1,
            Self::Edid => 2,
            Self::PlatformApi => 3,
            Self::Unknown(source) => source,
        }
    }
}

/// What the display can show. `None` or empty where unknown.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisplayColorCaps {
    pub peak_nits: Option<f32>,
    pub min_nits: Option<f32>,
    pub max_frame_avg_nits: Option<f32>,
    pub primaries: Option<DisplayPrimaries>,
    pub supported_eotfs: DisplayEotfs,
    pub edid_gamma: Option<f32>,
    pub capability_source: Option<DisplayCapabilitySource>,
}

impl DisplayColorCaps {
    pub(crate) fn from_raw(caps: &raw::retro_display_color_caps) -> Self {
        Self {
            peak_nits: known_nits(caps.peak_nits),
            min_nits: known_nits(caps.min_nits),
            max_frame_avg_nits: known_nits(caps.max_frame_avg_nits),
            primaries: DisplayPrimaries::from_raw(caps.primaries_xy),
            supported_eotfs: DisplayEotfs::from_bits_truncate(caps.supported_eotf_mask),
            edid_gamma: known_code(caps.edid_gamma_x100).map(|gamma| gamma as f32 / 100.0),
            capability_source: DisplayCapabilitySource::from_raw(caps.capability_source),
        }
    }
}

/// Presentation state and display capabilities together. `hdr` describes
/// presentation, not what the panel can do; `caps` describes the panel.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisplayMetadata {
    pub geometry: DisplayGeometry,
    pub hdr: HdrMetadata,
    pub caps: DisplayColorCaps,
}

impl DisplayMetadata {
    pub(crate) fn from_raw(metadata: &raw::retro_display_metadata) -> Self {
        Self {
            geometry: DisplayGeometry::from_raw(&metadata.geo),
            hdr: HdrMetadata::from_raw(&metadata.hdr),
            caps: DisplayColorCaps::from_raw(&metadata.caps),
        }
    }
}

/// Zero means unknown.
fn known_nits(nits: f32) -> Option<f32> {
    (nits != 0.0).then_some(nits)
}

/// Zero means unknown.
fn known_code(code: u32) -> Option<u32> {
    (code != 0).then_some(code)
}

#[cfg(test)]
mod tests {
    use super::{
        DisplayCapabilitySource, DisplayColorCaps, DisplayEotf, DisplayGeometry, DisplayMetadata,
        DisplayPrimaries, HdrMetadata, HdrOutputMode, HdrSourceFormat, SdrGamutExpansion,
        ToneMapOperator,
    };
    use crate::raw;

    #[test]
    fn hdr_enums_round_trip_to_libretro_values() {
        for value in 0..4 {
            assert_eq!(HdrOutputMode::from_raw(value).as_raw(), value);
            assert_eq!(SdrGamutExpansion::from_raw(value).as_raw(), value);
            assert_eq!(ToneMapOperator::from_raw(value).as_raw(), value);
        }
        assert_eq!(HdrOutputMode::from_raw(3), HdrOutputMode::Unknown(3));
        assert_eq!(SdrGamutExpansion::from_raw(2), SdrGamutExpansion::P3);
        assert_eq!(DisplayCapabilitySource::from_raw(0), None);
        assert_eq!(
            DisplayCapabilitySource::from_raw(2),
            Some(DisplayCapabilitySource::Edid)
        );
        assert_eq!(DisplayCapabilitySource::Unknown(9).as_raw(), 9);
    }

    #[test]
    fn hdr_metadata_reads_zero_as_unknown_and_drops_unknown_formats() {
        let metadata = HdrMetadata::from_raw(&raw::retro_hdr_metadata {
            output_mode: 1,
            source_formats: raw::RETRO_HDR_SOURCE_FORMAT_HDR10_2101010 | 1 << 7,
            paper_white_nits: 200.0,
            max_nits: 1000.0,
            max_fall: 400.0,
            color_primaries: 9,
            transfer_function: 16,
            passthrough: true,
            ..Default::default()
        });

        assert_eq!(metadata.output_mode, HdrOutputMode::PqRec2020);
        assert_eq!(metadata.source_formats, HdrSourceFormat::Hdr10_2101010);
        assert_eq!(metadata.paper_white_nits, 200.0);
        assert_eq!(metadata.max_cll, None);
        assert_eq!(metadata.max_fall, Some(400.0));
        assert_eq!(metadata.color_primaries, Some(9));
        assert_eq!(metadata.transfer_function, Some(16));
        assert!(metadata.passthrough);
        assert_eq!(
            metadata.tonemap_operator,
            ToneMapOperator::FullSpectrumRational
        );
    }

    #[test]
    fn display_metadata_scales_primaries_and_gamma() {
        let metadata = DisplayMetadata::from_raw(&raw::retro_display_metadata {
            geo: raw::retro_display_geometry {
                native_width: 3840,
                native_height: 2160,
                refresh_max_mHz: 144_000,
                ..Default::default()
            },
            caps: raw::retro_display_color_caps {
                peak_nits: 1000.0,
                primaries_xy: [6400, 3300, 3000, 6000, 1500, 600, 3127, 3290],
                supported_eotf_mask: 0b1011,
                edid_gamma_x100: 220,
                capability_source: 3,
                ..Default::default()
            },
            ..Default::default()
        });

        assert_eq!(
            metadata.geometry,
            DisplayGeometry {
                native_width: Some(3840),
                native_height: Some(2160),
                refresh_max_millihertz: Some(144_000),
                ..Default::default()
            }
        );
        assert_eq!(
            metadata.caps,
            DisplayColorCaps {
                peak_nits: Some(1000.0),
                primaries: Some(DisplayPrimaries {
                    red: [0.64, 0.33],
                    green: [0.3, 0.6],
                    blue: [0.15, 0.06],
                    white: [0.3127, 0.329],
                }),
                supported_eotfs: DisplayEotf::Sdr | DisplayEotf::Pq,
                edid_gamma: Some(2.2),
                capability_source: Some(DisplayCapabilitySource::PlatformApi),
                ..Default::default()
            }
        );
        assert_eq!(metadata.hdr, HdrMetadata::default());
    }
}
