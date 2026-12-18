# Hardware Rendering and OpenGL

The frontend owns the context and render target. `Environment` negotiates that
contract; `Runtime` supplies a glow command interface and frame submission.
Rendering code can accept `&glow::Context` and remain independent of libretro.

Start with the [complete glow tutorial](../opengl.md). The methods below are the
library's integration surface; GL commands themselves belong to glow.

| Method / helper | Description |
| --- | --- |
| `Environment::set_hw_render` | Request one typed hardware context configuration. |
| `Environment::set_hw_render_from_candidates` | Negotiate an ordered candidate list, respecting frontend preferences. |
| `opengl_compatibility_hw_render_candidates` | Desktop compatibility GL, explicit GLES 2.0, and legacy GLES2 candidates. |
| `opengl_modern_preferred_hw_render_candidates` | The compatibility candidates plus desktop core 3.3 and GLES3. |
| `Runtime::create_glow_context` | Return `Result<glow::Context, String>` during context reset; available with the default `glow` feature on native targets. |
| `Runtime::hw_context_type` | Inspect the negotiated libretro context family. |
| `Runtime::hw_proc_address` | Low-level frontend/process procedure lookup for advanced integrations. |
| `Runtime::current_framebuffer` | Query the target every frame; `Some(0)` is valid. |
| `Runtime::video_refresh_hw` | Submit a completed hardware frame. |
| `Runtime::video_refresh_hw_with_audio` | Submit a hardware frame and interleaved stereo samples. |
| `Runtime::video_refresh_dupe_with_audio` | Duplicate the previous frame and continue audio on a failure path. |
| `Environment::hw_shared_context_interface` | Make OpenGL contexts in the core context's share group, for the core's own threads. |
| `Environment::hw_render_upscaler` | Ask the frontend's temporal upscaler for its render size and hand it depth, motion vectors and jitter. |

## Configuration and enums

`HwRenderConfig` describes the requested family, version, depth/stencil needs,
origin, caching, and debug preference. `HwContextType` distinguishes desktop GL,
core GL, GLES2, GLES3, and explicitly versioned GLES. Context negotiation does not
promise every extension; check the live glow version and extension set.

## Standard glow commands

Import the trait to bring GL methods into scope:

```rust
use libretro::glow::{self, HasContext};
```

| Surface | Common methods | Contract |
| --- | --- | --- |
| Context facts | `version`, `supported_extensions` | Inspect cached capabilities. |
| Programs | `create_shader`, `compile_shader`, `link_program`, `use_program` | Check compile/link status and logs; delete resources explicitly. |
| Buffers | `create_buffer`, `bind_buffer`, `buffer_data_u8_slice` | Supply initialized bytes and valid binding/lifetime. |
| Textures | `create_texture`, `bind_texture`, `tex_image_2d` | Validate byte size and pixel-unpack state. |
| Drawing | `vertex_attrib_pointer_f32`, `draw_arrays`, `draw_elements` | Configure valid attributes, index ranges, and rasterization state. |
| Framebuffer | `bind_framebuffer`, `viewport`, `clear` | Bind this frame's target; represent framebuffer zero with `None`. |
| Cleanup | `delete_buffer`, `delete_texture`, `delete_program` | Call only with the owning context current. |

For the complete method tables, associated handle types, constants and safety
contracts, use the [glow 0.17 Context reference](https://docs.rs/glow/0.17.0/glow/struct.Context.html)
and [HasContext reference](https://docs.rs/glow/0.17.0/glow/trait.HasContext.html).
These are standard glow objects, not a libretro-specific wrapper or fork.

## Shared contexts for core threads

An OpenGL core can render or compile shaders on threads of its own. Each
thread gets a context in the share group of the core's, so textures,
buffers, shaders, programs and syncs are seen on every context. Framebuffers
and vertex arrays are not shared.

```rust,ignore
fn hw_context_reset(&mut self, runtime: &mut Runtime<'_>) {
    let Some(contexts) = runtime.environment().hw_shared_context_interface() else {
        return; // keep all GL work on this thread
    };
    let Some(mut context) = contexts.create() else { return };
    self.worker = Some(std::thread::spawn(move || {
        let Some(_current) = context.make_current() else { return context };
        // Render into a texture of the worker's own, then fence it.
        context
    }));
}
```

Make contexts on the thread that calls `run`, one per thread, up front. A
context stays current while its guard lives, so it cannot move or drop while
current. Join the threads and drop their contexts on the `run` thread before
`hw_context_destroy` returns. Once the hardware context is reset, destroyed or
unloaded, `make_current` and `create` return `None` and a dropped context is
left to the frontend.

## Temporal upscaling

A frontend with a temporal upscaler (DLSS, FSR or XeSS) takes a Vulkan or
Direct3D 12 core's frames at a lower render size. Ask for it in `load_game`
beside `set_hw_render`, where it returns `None` and has the frontend prepare
the context, then every frame:

```rust,ignore
let request = runtime
    .environment()
    .hw_render_upscaler()
    .and_then(|upscaler| upscaler.request());
let size = request.map_or(self.native_size, |r| (r.render_width, r.render_height));
self.render_jittered(size, request.map(|r| r.mip_bias));

if let Some(mut upscaler) = runtime.environment().hw_render_upscaler() {
    upscaler.set_inputs(Some(&HwUpscalerInputs {
        jitter: self.jitter,
        ..HwUpscalerInputs::new(self.motion_vectors, self.depth)
    }));
}
// Hand over the color image and call the video refresh.
```

While the upscaler answers, render without temporal or post-process
anti-aliasing of the core's own. The library keeps the inputs until the
frontend reads them at the video refresh; keep their images as long as the
frame's color image.
