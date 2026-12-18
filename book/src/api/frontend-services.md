# Frontend Services

Frontend services are optional capabilities a core discovers at runtime.
Each one is a typed handle acquired from `Environment` (or `Runtime`); if
the frontend does not expose the service, the accessor returns `None` and
the core should degrade gracefully rather than fail loudly.

```rust,ignore
let Some(rumble) = runtime.environment().rumble_interface() else {
    return; // frontend has no rumble; skip haptics this frame
};
rumble.set_state(InputPort::from(0), RumbleEffect::Strong, RumbleStrength::max());
```

This chapter groups services by what they do. Event-shaped callbacks
(keyboard, audio callback, camera frames, location lifecycle, frame time)
are registered through `CoreEventConfig` instead — see
[Input and Events](input-events.md#event-callback-reference).

## Logging and Messages

`Logger` is the universal output for debug/info/warn/error lines. Acquire
it from `Environment` or `Runtime`; it has no `is_available` because the
frontend always exposes a log target (defaulting to stderr if needed).

```rust,ignore
runtime.logger().info("starting frame");
runtime.logger().warn(format!("fallback path: {reason}"));
```

For user-visible overlays, two helpers exist on `Runtime` and
`Environment`:

```rust,ignore
let _ = runtime.set_message("Save complete", 120); // text, frames

let mut env = runtime.environment();
let _ = env.set_message_ext(
    ExtendedMessage::new("Compiling shaders…")
        .with_duration_millis(2_000)
        .with_target(MessageTarget::Osd)
        .with_kind(MessageKind::Progress)
        .with_progress(MessageProgress::Percent(50)),
);
```

See [Environment and Core Options](environment-options.md#messages-and-logging)
for the full `ExtendedMessage` shape.

## Rumble

```rust,ignore
if let Some(rumble) = env.rumble_interface() {
    rumble.set_state(InputPort::from(0), RumbleEffect::Strong, RumbleStrength::max());
    rumble.set_state(InputPort::from(0), RumbleEffect::Weak, RumbleStrength::new(0x4000));
}
```

`RumbleEffect` is `Strong` or `Weak`. `RumbleStrength` is a `u16` newtype
with `new`, `off`, and `max` constructors. The port is the same player slot
used by joypad polling — see [Input](../input.md).

## LED

```rust,ignore
if let Some(led) = env.led_interface() {
    let _ = led.set_state(LedIndex::new(0), LedState::On);
}
```

`LedIndex::new(i32)` selects which LED to toggle and `LedState` is `On` or
`Off`. The mapping is frontend-specific.

## Sensors

Per-port accelerometer, gyroscope, and illuminance sampling. Enable each
sensor explicitly at the rate you want, poll the typed inputs each frame,
disable when done.

```rust,ignore
if let Some(sensors) = env.sensor_interface() {
    let port = InputPort::from(0);
    let _ = sensors.enable(port, Sensor::Accelerometer, SensorRateHz::new(60));

    let ax = sensors.input(port, SensorInput::AccelerometerX); // Option<f32>
    let ay = sensors.input(port, SensorInput::AccelerometerY);
    let az = sensors.input(port, SensorInput::AccelerometerZ);

    let _ = sensors.disable(port, Sensor::Accelerometer);
}
```

`Sensor` selects which physical sensor to drive. `SensorInput` selects
which axis to read. Reads return `Option<f32>`; `None` means the sensor is
not enabled or not available.

A controller made of parts, such as a Wii Remote and its Nunchuk, has sensors
in each. `sensors.subdevice(SensorSubdevice::LEFT_HAND)` returns a copy that
addresses the part held in the left hand. Only `enable` tells whether the
frontend has that part's sensor; a frontend without it reads 0.

```rust,ignore
let nunchuk = sensors.subdevice(SensorSubdevice::LEFT_HAND);
if nunchuk.enable(port, Sensor::Accelerometer, SensorRateHz::new(100)) {
    let nx = nunchuk.input(port, SensorInput::AccelerometerX);
}
```

## Microphone

Microphone access is RAII-wrapped. Open the interface, open a stream, read
samples while enabled, drop the handle when done.

```rust,ignore
let Some(interface) = env.microphone_interface() else { return; };
let Some(mut mic) = interface.open_default() else { return; };

mic.set_enabled(true);
let mut buffer = [0i16; 512];
match mic.read_samples(&mut buffer) {
    Ok(count) => self.consume_audio(&buffer[..count]),
    Err(MicrophoneReadError::Unavailable) => self.disable_microphone(),
    Err(_) => {}
}
```

Use `interface.open(MicrophoneParams::new(rate))` for a specific sample
rate. The `Microphone` handle is `!Send`; keep it on the core struct only
while you actually use it.

## MIDI

Byte-level MIDI in/out with microsecond delta tracking:

```rust,ignore
if let Some(midi) = env.midi_interface() {
    if midi.input_enabled() {
        while let Some(byte) = midi.read_byte() {
            self.midi_buffer.push(byte);
        }
    }
    if midi.output_enabled() {
        let _ = midi.write_byte(0x90, MidiDeltaMicros::from(0)); // note on, no delay
        let _ = midi.flush();
    }
}
```

`midi.is_available()` is a const check and useful for early-out before
calling other methods.

## Location

GPS-style position polling.

```rust,ignore
if let Some(location) = env.location_interface() {
    let _ = location.set_interval(
        LocationIntervalMillis::from(1_000),
        LocationIntervalMeters::from(5),
    );
    let _ = location.start();

    if let Some(pos) = location.position() {
        // pos.latitude, pos.longitude, pos.horizontal_accuracy, ...
    }

    let _ = location.stop();
}
```

Lifecycle callbacks (`location_initialized`, `location_deinitialized`) are
event-shaped — see [Input and Events](input-events.md#event-callback-reference).

## Camera

Camera control acquires the interface with the desired delivery mode (raw
framebuffer or OpenGL texture):

```rust,ignore
let Some(camera) = env.camera_interface(CameraRequest::raw_framebuffer()) else {
    return;
};

if camera.capabilities().contains(CameraCapability::RawFramebuffer) {
    let _ = camera.start();
    // Frame delivery arrives through the camera_raw_frame event listener.
}
```

`CameraRequest::open_gl_texture()` selects texture delivery and pairs with
the `camera_texture_frame` event. `CameraRequest::planar()` asks for the
capture device's own YCbCr planes, which skips the frontend's conversion
pass, and pairs with the `camera_planar_frame` event. See
[Input and Events](input-events.md#event-callback-reference) for the
matching frame-callback shapes.

## Video Decoding

A frontend can lend its H.264 decoder. Each call takes one Annex-B access
unit and hands out 8-bit 4:2:0 pictures in display order, so a picture can
come a few calls after its access unit. The library asks for the newest
interface version first and settles on the newest the frontend knows.

```rust,ignore
let Some(interface) = env.video_decode_interface() else { return; };
let Some(mut decoder) = interface.open() else { return; };

match decoder.decode(&access_unit) {
    Ok(Some(frame)) => self.upload(frame.y, frame.cb, frame.cr),
    Ok(None) => {} // held back for reordering
    Err(VideoDecodeError::Busy) => self.retry_later(), // with the same slice
    Err(_) => self.stop_video(),
}
// At the end of the stream:
while let Ok(Some(frame)) = decoder.drain() {
    self.upload(frame.y, frame.cb, frame.cr);
}
```

A frame borrows the decoder: copy its planes before the next call. From
version 2, `decode_deferred` leaves the picture where the decoder made it:
read it back with `frame`, or, from version 3, lease it on the GPU with
`gpu_frame`. A `VideoDecodeGpuFrame` holds Vulkan or D3D11 handles. Wait on
`wait` before reading it, signal `done` after the last read, or give it back
with `abandon`. Finish every lease and drop the decoder before the hardware
context is destroyed. From version 4, `set_tag` and `tag` match pictures to
the access units they came from.

## Performance Counters

`PerfInterface` exposes wall clock, tick counter, CPU feature flags, and
pinned counter management. See
[Diagnostics and Performance](diagnostics-performance.md) for the full
walkthrough; here is the shape:

```rust,ignore
let perf = runtime.environment().perf_interface();
if let Some(perf) = perf {
    let now_us = perf.time_micros();           // Option<PerfTimeMicros>
    let features = perf.cpu_features();        // Option<CpuFeatures>
    if features.map(|f| f.contains(CpuFeature::Avx2)).unwrap_or(false) {
        self.use_simd_path();
    }
}
```

## Netplay Packets

A core that exchanges its own packets during a netplay session sets the
netpacket interface in `init` or `load_game` (libretro allows one or the
other, not both). The optional protocol version replaces the core version
when the frontend checks that two players can talk to each other:

```rust,ignore
fn init(&mut self, env: &mut Environment<'_>) {
    env.set_netpacket_interface(Some("my-link-cable 1"));
}
```

The frontend then calls the `Core::netpacket_*` methods. `netpacket_start`
hands the core a `NetpacketSession`; keep it, it is `Copy`:

```rust,ignore
fn netpacket_start(&mut self, session: NetpacketSession) {
    // 0 is the host; a client has a number greater than 0.
    self.local_player = session.client_id();
    self.session = Some(session);
}

fn netpacket_receive(&mut self, packet: Netpacket<'_>) {
    // `packet.data` is only valid during this call: copy what you keep.
    self.remote_input.insert(packet.client_id, packet.data.to_vec());
}

fn netpacket_stop(&mut self) {
    self.session = None;
}

fn netpacket_connected(&mut self, _client_id: NetplayClientId) -> bool {
    // Host only: return false to drop the player, for example when full.
    self.remote_input.len() < MAX_REMOTE_PLAYERS
}

fn netpacket_disconnected(&mut self, client_id: NetplayClientId) {
    self.remote_input.remove(&client_id);
}
```

Packets normally arrive between frames. A core that needs the peer's
packet for the frame it is running can read without waiting for the end of
the frame: flush what it sent, then call `poll_receive` with itself, so the
packets read reach `netpacket_receive` before `poll_receive` returns. Poll
in a loop to block, but give up after a short while so a connection problem
does not freeze the frontend, and stop when the session ends:

```rust,ignore
fn run(&mut self, runtime: &mut Runtime<'_>) {
    if let Some(session) = self.session {
        session.send(
            NetpacketTarget::Broadcast,
            NetpacketFlags::reliable(),
            &self.local_input_packet(),
        );
        session.flush(NetpacketTarget::Broadcast);

        if session.can_poll_receive() {
            let give_up_at = Instant::now() + Duration::from_millis(100);
            while !self.has_remote_input_for(self.frame)
                && Instant::now() < give_up_at
                && session.poll_receive(self)
            {}
        }
    }
    self.frame += 1;
    // ... emulate the frame and submit video and audio ...
}
```

`poll_receive` returns `false`, without calling the frontend, once the
session has stopped (a stop can arrive during the poll), so the loop ends.
It also refuses, with a message on stderr, when it is called from
`netpacket_receive`, where a poll would overwrite the packet being read, or
from a thread that is not running a core callback. `send` and `flush` also
do nothing on such a thread: libretro allows all three only on the
frontend's thread, from `run` or a netpacket callback.

The frontend may also call the core back from inside `send` or `flush`, for
example with `netpacket_disconnected` when a connection fails. That
notification does not interrupt the code that sent: it is delivered right
after the callback that sent returns (here, after `run`), or at the start of
the next `poll_receive`. Once the frontend stops the session,
`NetpacketSession::is_active` is `false`, even before `netpacket_stop` is
delivered: `send` and `flush` do nothing, and `poll_receive` only delivers
what is waiting (the stop included) and returns `false` without polling.

`NetpacketTarget` is `Client(NetplayClientId)` or `Broadcast`.
`NetpacketFlags` is built with `reliable()`, `unreliable()` or
`unsequenced()`, and `with_flush_hint(true)` sends it and everything queued
before it at once.

## Link Cables

A frontend can run several consoles in one process and join their link
ports: cables, infrared, radios and shared networks. It arbitrates emulated
time and moves payloads; the wire protocol stays in the core. Ask for the
bus in `load_game` with the core's ports, and attach the ones in use:

```rust,ignore
const SERIAL: LinkProtocol = LinkProtocol::new(c"example-sio");
const CLOCK: NonZeroU64 = NonZeroU64::new(4_194_304).unwrap();

fn load_game(&mut self, game: Option<GameInfo<'_>>, runtime: &mut Runtime<'_>) -> bool {
    let cable = LinkPortInfo {
        max_ports: NonZeroU8::new(2),
        ..LinkPortInfo::new(0, SERIAL, CLOCK)
    };
    self.link = runtime.environment().link_interface(Some(&[cable]));
    self.port = self.link.and_then(|link| link.attach(0, SERIAL, CLOCK));
    // ...
}
```

`None` means nothing is plugged in, as in the hidden instance a frontend
runs for run-ahead.

Each port counts ticks of its own clock, and every `run` covers the same
whole number of them. In each advance the core publishes where the port
stands and its promise, the tick before which it will send nothing, and asks
how far it may run. It never emulates past the grant, never asks past its
promise or the frame's end, and promises ahead so peers can run:

```rust,ignore
fn run(&mut self, runtime: &mut Runtime<'_>) {
    let frame_end = self.tick + TICKS_PER_FRAME;
    let (Some(link), Some(port)) = (self.link, self.port) else {
        return self.emulate_until(frame_end);
    };
    let mut buffer = [0; LinkInterface::MAX_PAYLOAD];
    // The first advance comes before anything is emulated.
    while self.tick < frame_end {
        let promise = self.tick + SEND_LATENCY;
        let grant = link.advance(port, LinkTicks {
            local_tick: self.tick,
            safe_tick: promise,
            request_tick: promise.min(frame_end),
        });
        while let Ok(Some(message)) = link.recv(port, &mut buffer) {
            // Applied at its landing tick, not now.
            self.queue(message.landing_tick, message.payload);
        }
        if grant.wakes.contains(LinkWake::Topology) {
            self.peers = link.peers(port);
        }
        self.emulate_until(grant.until.unwrap_or(frame_end).min(frame_end));
    }
    // The frame-end publish asks for nothing and returns at once.
    link.advance(port, LinkTicks {
        local_tick: frame_end,
        safe_tick: frame_end + SEND_LATENCY,
        request_tick: frame_end,
    });
}
```

An instruction finished past the grant counts as stopped at it: pass the
grant as the next `local_tick`, and carry the rest into the next run. A core
with more attached ports makes each advance with one `advance_multi` over
all of them; waiting on one bus, it could not answer consoles waiting on
another.

`send` stamps a message at or after the promise, for `LinkTarget::Peer` or
`Broadcast`, with at most `LinkInterface::MAX_PAYLOAD` bytes. Nothing a core
does on a link may depend on host time. Its savestates hold its link
driver, and `unserialize` neither resets that driver nor attaches the ports
again.

`attach`, `detach` and `peers` work in `load_game`, `run`, `reset`,
`unserialize` and `unload_game`; the other calls in `run` alone. Elsewhere,
and after `deinit`, each answers as for a port that is not attached and
reports it on stderr. The wrapper cannot answer `serialize` from inside an
advance, so the frontend saves a session only at frame edges.

## Frontend State Queries

These are not "services" in the discovery sense, but they are how cores
adapt to frontend mode. All return `Option<...>`:

```rust,ignore
let mut env = runtime.environment();

let lang = env.language();           // localized strings
let user = env.username();           // player profile
let fast = env.fastforwarding();     // skip non-essential work
let throttle = env.throttle_state(); // explicit target rate
let power = env.device_power();      // battery-aware policies
let av = env.audio_video_enable();   // selective frame skip
```

Use them to choose conservative paths when the frontend is fast-forwarding
or running on low battery, and to load locale-aware UI strings.

## Calendar Clock

A core that emulates a real-time clock seeds it from the frontend's
calendar, which need not match the host's: a frontend may offset it or hold
it fixed.

```rust,ignore
let clock = env.calendar_time_interface();
let start = clock.and_then(|clock| clock.start_time());
self.rtc = start.map_or(UnixTime::EPOCH, |start| start.local());
```

Read the start time once at load, advance it by emulated time, and keep it in
savestates, so netplay peers and replays see the same clock. After loading a
savestate, use the clock stored there. `current_time` is `None` while the
frontend holds the clock fixed. Read it at load, reset, save-data writes, or
between frames to correct drift, never on every clock register read.
`zone` gives the standard offset and, when known, the IANA zone name. The
interface works on any thread while content is loaded.

## HDR and Display Metadata

`Environment::hdr_metadata` reports how the frontend presents frames. A core
with HDR output checks `source_formats` before it asks for an HDR pixel
format, keeps an SDR path for when `set_pixel_format` refuses, and maps its
normal white to `paper_white_nits`:

```rust,ignore
let hdr = env.hdr_metadata().unwrap_or_default();
let use_hdr = hdr.source_formats.contains(HdrSourceFormat::ScrgbRgba16f)
    && env.set_pixel_format(PixelFormat::ScrgbRgba16f);
// scRGB 1.0 is 80 nits.
self.sdr_white = if use_hdr { hdr.paper_white_nits / 80.0 } else { 1.0 };
```

`Environment::display_metadata` adds what the frontend knows of the display:
`geometry` (resolution, physical size, refresh range) and `caps` (peak
luminance, primaries, transfer functions). Unknown values are `None`.
`hdr` there still describes presentation, not the panel. Query both again
after the frontend's presentation or settings change.

## Tutorial Cross-Links

- [Input](../input.md), [Audio](../audio.md), [OpenGL](../opengl.md) for
  the corresponding subsystem tutorials.
- [Input and Events](input-events.md#event-callback-reference) for
  event-shaped notifications.
- [Compatibility OpenGL example](../examples/retrocompat-core.md) is the
  reference for performance counters + diagnostics in a real core.
