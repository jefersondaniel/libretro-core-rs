# Audio

Libretro audio is pushed by the core while the frontend is running it. During
each `run` call, most cores produce one video frame and the matching amount of
audio for the timing reported by `av_info`.

Samples are signed 16-bit stereo frames. In this crate, a batch is a slice of
`[i16; 2]`, where each element is `[left, right]`. A value of `0` is silence.
Positive and negative values move the waveform around that center point.

The beginner path is:

1. Pick video and audio timing in `av_info`.
2. Keep an audio buffer in the core struct.
3. Fill that buffer during `run`.
4. Submit the video frame and audio batch together.

## Silence First

The simplest fixed-rate path is 48,000 Hz at 60 FPS:

```rust,ignore
const FPS_HZ: u32 = 60;
const SAMPLE_RATE_HZ: u32 = 48_000;

struct MyCore {
    silence: Vec<[i16; 2]>,
}

impl Default for MyCore {
    fn default() -> Self {
        Self {
            silence: silent_stereo_frames_for_video_frame(SAMPLE_RATE_HZ, FPS_HZ),
        }
    }
}
```

That creates 800 stereo frames per video frame. Report the same timing to the
frontend:

```rust,ignore
fn av_info(&self) -> SystemAvInfo {
    fixed_system_av_info(WIDTH, HEIGHT, FPS_HZ as f64, SAMPLE_RATE_HZ as f64)
}
```

This is useful for early cores because it keeps the frontend audio device fed
while you are still building rendering and input.

## Submit Audio

Submit audio with video when possible:

```rust,ignore
let accepted = runtime.video_refresh_frame_with_audio(
    &self.framebuffer,
    WIDTH,
    HEIGHT,
    pitch,
    &self.silence,
);
```

`accepted` is the number of stereo frames the frontend accepted. Simple silent
examples can ignore it. Streaming cores should watch for short acceptance and
adjust buffering or diagnostics.

If the core needs separate accounting, submit video first and then use
`runtime.audio_sample_batch(&audio_frames)`. The combined helpers are easier to
read for the common case because they make it obvious that every rendered frame
also submits audio.

## Generate Samples

Generated audio usually belongs in core state. Store phase, oscillators,
resamplers, or decoded audio queues in your core struct, then write the next
batch during `run`:

```rust,ignore
fn fill_square_wave(&mut self) {
    self.audio.clear();

    for _ in 0..self.samples_per_frame {
        let sample = if self.phase < 0.5 { 8_000 } else { -8_000 };
        self.audio.push([sample, sample]);

        self.phase += 440.0 / SAMPLE_RATE_HZ as f32;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
    }
}
```

Real emulators normally produce audio from the emulated audio hardware rather
than a simple waveform, but the shape is the same: keep audio state in the core,
fill a `[i16; 2]` batch, and submit it during `run`.

## Pacing

For exact fixed timing such as 48,000 Hz at 60 FPS, every video frame gets the
same number of audio frames. For timing where `sample_rate / fps` is not an
integer, such as 48,000 Hz at 59.94 FPS, do not use
`silent_stereo_frames_for_video_frame`; it intentionally requires exact integer
division.

Use an accumulator that alternates batch sizes over time so the long-term sample
count matches the reported `SystemTiming`. Both the accumulator and the
reported `SystemTiming::fps` must use the same fractional FPS value:

```rust,ignore
const SAMPLE_RATE_HZ: u32 = 48_000;
const VIDEO_FPS: f64 = 59.94;

fn audio_frames_for_next_video_frame(&mut self) -> usize {
    self.audio_remainder += SAMPLE_RATE_HZ as f64;
    let frames = (self.audio_remainder / VIDEO_FPS).floor() as usize;
    self.audio_remainder -= frames as f64 * VIDEO_FPS;
    frames
}
```

The exact helper shape depends on how the core represents timing, but the rule
is always the same: do not slowly drift away from the `SystemAvInfo` values you
reported to the frontend.

## Float and Multichannel Audio

A core whose mixer works in float, or whose source has more than two channels,
can ask the frontend for those formats. Ask once, in `load_game`:

```rust,ignore
fn load_game(&mut self, _game: Option<GameInfo<'_>>, runtime: &mut Runtime<'_>) -> bool {
    let mut env = runtime.environment();
    self.float_audio = env.negotiate_float_audio();
    self.surround = env.negotiate_multichannel_audio(); // Option<AudioSampleFormats>
    true
}
```

Then send audio in one format only, until the game unloads:

| Negotiated | Send with |
| --- | --- |
| Nothing | `audio_sample_batch(&[[i16; 2]])` |
| Float | `audio_sample_batch_float(&[[f32; 2]])` |
| Multichannel | `audio_sample_batch_multi(layout, &[i16])` |
| Multichannel with `AudioSampleFormat::Float` | `audio_sample_batch_multi_float(layout, &[f32])` |

Float samples span -1.0 to 1.0. A multichannel batch holds interleaved frames
of `layout.channels()` samples, in `AudioSpeaker` order: front left, front
right, front center, low frequency, back left, back right, and so on. The
layout may change between batches:

```rust,ignore
let layout = AudioChannelLayout::SURROUND_5_1;
let accepted = runtime.audio_sample_batch_multi(layout, &self.surround_samples);
```

A batch that ends in a partial frame is refused, and so is a layout with
speakers the frontend does not know. Both return 0. Frontends refuse both
negotiations unless they support them, so keep the stereo `i16` path as the
fallback.

## Frame Time Callback

Frame time is a frontend notification that reports elapsed microseconds between
frames. It is useful when a core can use frontend pacing data instead of
assuming every `run` call is exactly one nominal video frame.

Register it with a single callback:

```rust,ignore
fn configure_events(&mut self, events: &mut CoreEventConfig<Self>) {
    events.set_frame_time_callback(FrameTime::from_micros(16_667), Self::frame_time);
}

fn frame_time(&mut self, elapsed: FrameTime) {
    self.last_frame_time = elapsed;
}
```

The `reference` value passed to `set_frame_time_callback` is the core's expected
frame interval. For a 60 FPS core, `16_667` microseconds is the usual reference.
The frontend stores one frame-time callback table, so this API uses set/clear
wording instead of add/remove listener wording. Calling
`set_frame_time_callback` again replaces the callback and reference.

## Audio Callbacks

Audio callback events are separate from normal pushed audio. The normal path is
to submit samples during `run`. Frontend-driven audio callback mode should be
registered through `configure_events` only when the core is designed for that
scheduling model. The request callback receives no extra event argument; the
state callback receives `AudioCallbackState`:

```rust,ignore
fn configure_events(&mut self, events: &mut CoreEventConfig<Self>) {
    events
        .add_audio_callback_listener(Self::audio_callback)
        .add_audio_callback_state_changed_listener(Self::audio_callback_state_changed);
}

fn audio_callback(&mut self) {
    // Produce audio for callback-driven scheduling.
}

fn audio_callback_state_changed(&mut self, state: AudioCallbackState) {
    self.audio_callback_active = state.is_active();
}
```

Audio buffer status is a separate frontend notification about output buffering.
It receives `AudioBufferStatus`, including whether callback audio is active, the
reported occupancy, and whether an underrun is likely:

```rust,ignore
fn configure_events(&mut self, events: &mut CoreEventConfig<Self>) {
    events.add_audio_buffer_status_listener(Self::audio_buffer_status);
}

fn audio_buffer_status(&mut self, status: AudioBufferStatus) {
    if status.underrun_likely {
        // Adjust buffering or record a diagnostic.
    }
}
```

Reference: [Runtime Video and Audio](api/runtime-video-audio.md).
