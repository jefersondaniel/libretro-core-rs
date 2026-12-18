//! Float and multichannel audio output.
//!
//! Negotiate a format once in `Core::load_game` through `Environment`, then
//! send audio through the matching `Runtime` batch call until the game unloads.

use enumflags2::{BitFlags, bitflags};

use crate::raw;

/// A speaker position, as a bit of an `AudioChannelLayout`.
#[bitflags]
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AudioSpeaker {
    FrontLeft = raw::RETRO_AUDIO_SPEAKER_FRONT_LEFT,
    FrontRight = raw::RETRO_AUDIO_SPEAKER_FRONT_RIGHT,
    FrontCenter = raw::RETRO_AUDIO_SPEAKER_FRONT_CENTER,
    LowFrequency = raw::RETRO_AUDIO_SPEAKER_LOW_FREQUENCY,
    BackLeft = raw::RETRO_AUDIO_SPEAKER_BACK_LEFT,
    BackRight = raw::RETRO_AUDIO_SPEAKER_BACK_RIGHT,
    FrontLeftOfCenter = raw::RETRO_AUDIO_SPEAKER_FRONT_LEFT_OF_CENTER,
    FrontRightOfCenter = raw::RETRO_AUDIO_SPEAKER_FRONT_RIGHT_OF_CENTER,
    BackCenter = raw::RETRO_AUDIO_SPEAKER_BACK_CENTER,
    SideLeft = raw::RETRO_AUDIO_SPEAKER_SIDE_LEFT,
    SideRight = raw::RETRO_AUDIO_SPEAKER_SIDE_RIGHT,
}

pub type AudioSpeakers = BitFlags<AudioSpeaker>;

/// The speakers in a multichannel frame. A frame holds one sample per speaker,
/// in `AudioSpeaker` bit order: front left, front right, front center, ...
///
/// Prefer the constants: a frontend refuses a layout with a speaker it does
/// not know, or with more than eight.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AudioChannelLayout(u32);

impl AudioChannelLayout {
    pub const MONO: Self = Self(raw::RETRO_AUDIO_LAYOUT_MONO);
    pub const STEREO: Self = Self(raw::RETRO_AUDIO_LAYOUT_STEREO);
    pub const SURROUND_2_1: Self = Self(raw::RETRO_AUDIO_LAYOUT_2_1);
    pub const QUAD: Self = Self(raw::RETRO_AUDIO_LAYOUT_QUAD);
    pub const SURROUND_5_1: Self = Self(raw::RETRO_AUDIO_LAYOUT_5_1);
    pub const SURROUND_5_1_SIDE: Self = Self(raw::RETRO_AUDIO_LAYOUT_5_1_SIDE);
    pub const SURROUND_7_1: Self = Self(raw::RETRO_AUDIO_LAYOUT_7_1);

    pub fn new(speakers: AudioSpeakers) -> Self {
        Self(speakers.bits())
    }

    pub fn speakers(self) -> AudioSpeakers {
        AudioSpeakers::from_bits_truncate(self.0)
    }

    /// Samples per frame.
    pub const fn channels(self) -> u32 {
        self.0.count_ones()
    }

    pub const fn as_raw(self) -> u32 {
        self.0
    }

    /// Whole frames in `samples` interleaved samples; `None` for a partial
    /// frame or an empty layout.
    pub(crate) const fn frames_in(self, samples: usize) -> Option<usize> {
        let channels = self.channels() as usize;
        if channels == 0 || !samples.is_multiple_of(channels) {
            return None;
        }
        Some(samples / channels)
    }
}

impl From<AudioSpeakers> for AudioChannelLayout {
    fn from(speakers: AudioSpeakers) -> Self {
        Self::new(speakers)
    }
}

impl From<AudioSpeaker> for AudioChannelLayout {
    fn from(speaker: AudioSpeaker) -> Self {
        Self::new(speaker.into())
    }
}

/// A sample format that the frontend's multichannel calls take.
#[bitflags]
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AudioSampleFormat {
    Int16 = 1 << 0,
    /// Native-endian `f32` in -1.0..=1.0.
    Float = 1 << 1,
}

pub type AudioSampleFormats = BitFlags<AudioSampleFormat>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_count_one_channel_per_speaker() {
        let layouts = [
            (AudioChannelLayout::MONO, 1),
            (AudioChannelLayout::STEREO, 2),
            (AudioChannelLayout::SURROUND_2_1, 3),
            (AudioChannelLayout::QUAD, 4),
            (AudioChannelLayout::SURROUND_5_1, 6),
            (AudioChannelLayout::SURROUND_5_1_SIDE, 6),
            (AudioChannelLayout::SURROUND_7_1, 8),
        ];

        for (layout, channels) in layouts {
            assert_eq!(layout.channels(), channels);
            assert_eq!(AudioChannelLayout::new(layout.speakers()), layout);
        }
        assert_eq!(
            AudioChannelLayout::new(AudioSpeaker::FrontLeft | AudioSpeaker::FrontRight),
            AudioChannelLayout::STEREO
        );
        assert_eq!(
            AudioChannelLayout::from(AudioSpeaker::FrontCenter),
            AudioChannelLayout::MONO
        );
    }

    #[test]
    fn layouts_take_only_whole_frames() {
        assert_eq!(AudioChannelLayout::SURROUND_5_1.frames_in(12), Some(2));
        assert_eq!(AudioChannelLayout::SURROUND_5_1.frames_in(0), Some(0));
        assert_eq!(AudioChannelLayout::SURROUND_5_1.frames_in(13), None);
        assert_eq!(
            AudioChannelLayout::new(AudioSpeakers::empty()).frames_in(0),
            None
        );
    }
}
