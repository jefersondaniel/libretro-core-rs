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
the `camera_texture_frame` event. See
[Input and Events](input-events.md#event-callback-reference) for the
matching frame-callback shapes.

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

## Tutorial Cross-Links

- [Input](../input.md), [Audio](../audio.md), [OpenGL](../opengl.md) for
  the corresponding subsystem tutorials.
- [Input and Events](input-events.md#event-callback-reference) for
  event-shaped notifications.
- [Compatibility OpenGL example](../examples/retrocompat-core.md) is the
  reference for performance counters + diagnostics in a real core.
