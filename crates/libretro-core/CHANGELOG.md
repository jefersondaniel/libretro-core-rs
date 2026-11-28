# Changelog

## [2.0.0](https://github.com/jefersondaniel/libretro-core-rs/compare/libretro-core-v1.1.0...libretro-core-v2.0.0) (2026-11-28)


### ⚠ BREAKING CHANGES

* **netplay:** NetpacketSession::poll_receive takes the core that receives the packets: call session.poll_receive(self).

### Bug Fixes

* **netplay:** deliver what the frontend reads during poll_receive and reports during send ([#9](https://github.com/jefersondaniel/libretro-core-rs/issues/9)) ([f98a6b5](https://github.com/jefersondaniel/libretro-core-rs/commit/f98a6b522734e888b171d0df77ff1f329e55ef06))

## [1.1.0](https://github.com/jefersondaniel/libretro-core-rs/compare/libretro-core-v1.0.0...libretro-core-v1.1.0) (2026-11-28)


### Features

* **av:** request system AV info changes from run without deadlocking ([#7](https://github.com/jefersondaniel/libretro-core-rs/issues/7)) ([bc0c57d](https://github.com/jefersondaniel/libretro-core-rs/commit/bc0c57d671e451803dac2a290d1a79d358348642))

## [1.0.0](https://github.com/jefersondaniel/libretro-core-rs/compare/libretro-core-v0.3.1...libretro-core-v1.0.0) (2026-09-06)


### ⚠ BREAKING CHANGES

* **glow:** remove Gl, glsym, CompatGl, typed GL handles and enums, staged dispatch, and fake GL APIs. Hardware consumers use glow 0.17 and explicit context/resource safety contracts. Diagnostics GPU methods use one glow context and consuming destruction.

### Features

* **glow:** expose frontend-loaded glow contexts for 1.0 ([#5](https://github.com/jefersondaniel/libretro-core-rs/issues/5)) ([72d5467](https://github.com/jefersondaniel/libretro-core-rs/commit/72d54674f553a0b5130295a93880e71141f85899))

## 1.0.0 (unreleased)

### Breaking changes

- Replace the custom typed GL API and generated dispatch tables with standard
  glow 0.17, re-exported by libretro-core's default `glow` feature.
- Load contexts with `Runtime::create_glow_context()` inside context reset.
  Glow commands retain their standard unsafe contracts; frontend context ownership
  and resource cleanup remain explicit.
- Remove partial-symbol staged GL initialization and public fake GL helpers.
- Migrate text diagnostics to glow, with a single context argument and consuming
  explicit destruction. CPU font and software diagnostic helpers remain.
- Rewrite the OpenGL tutorial, API reference and examples; add a 1.0 migration guide.


## [0.3.1](https://github.com/jefersondaniel/libretro-core-rs/compare/libretro-core-v0.3.0...libretro-core-v0.3.1) (2026-09-06)


### Bug Fixes

* **wrapper:** preserve the default hardware framebuffer ([#3](https://github.com/jefersondaniel/libretro-core-rs/issues/3)) ([118f296](https://github.com/jefersondaniel/libretro-core-rs/commit/118f2961ccaeae7430142d0f5f865de968e0670c))

## [0.3.0](https://github.com/jefersondaniel/libretro-core-rs/compare/libretro-core-v0.2.0...libretro-core-v0.3.0) (2026-05-23)


### Features

* add DOM-style event listeners ([d0055a1](https://github.com/jefersondaniel/libretro-core-rs/commit/d0055a179fdd577d850ae4510681c091d06083e3))
* add unified gl facade ([9c0daf6](https://github.com/jefersondaniel/libretro-core-rs/commit/9c0daf614f0738a35e4f9769da0add8b5a78497a))

## [0.2.0](https://github.com/jefersondaniel/libretro-core-rs/compare/libretro-core-v0.1.0...libretro-core-v0.2.0) (2026-05-15)


### Features

* **glsym:** expand typed OpenGL wrappers ([b3af2df](https://github.com/jefersondaniel/libretro-core-rs/commit/b3af2df5bfe6b18c3801a2e2775586652cdc5076))
* **libretro-core:** support armv7 32-bit ABI layout assertions ([0ed9064](https://github.com/jefersondaniel/libretro-core-rs/commit/0ed906475478335c8aece899f21a6f4344739360))
* **libretro:** add typed libretro coverage ([354354a](https://github.com/jefersondaniel/libretro-core-rs/commit/354354aa30521d18da9de85e85db915462b139a0))

## Changelog

All notable changes to `libretro-core` will be documented in this file.
