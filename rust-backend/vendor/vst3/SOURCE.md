# Vendored VST3 ABI bindings

This source is from [coupler-rs/vst3-rs](https://github.com/coupler-rs/vst3-rs).
The vendored package versions are `vst3 0.3.0` and `com-scrape-types 0.1.1`.
The upstream runtime bindings are used unchanged. Their licenses are included.

| File | Verified Git blob |
| --- | --- |
| Cargo.toml | `764dacc9feef1df74b92329aee83b91592d0b094` |
| src/lib.rs | `a6622faec53fda8c8fa1b53768db74adfd74cb26` |
| src/bindings.rs | `f32d5cc950d156eb861eb035d4a2555c94f3ee72` |
| src/support.rs | `bd23ddd1cb780964ece75db055955cf33980fe17` |
| com-scrape-types/Cargo.toml | `007aba1f107ee7fa1115460e27841be89f64a86e` |
| com-scrape-types/src/lib.rs | `f0358de3348eaa38d78229600ddfd32e703a5aab` |
| com-scrape-types/src/class.rs | `372af6034ad0e59aea26e1e40c9cf889b43aa11f` |
| com-scrape-types/src/ptr.rs | `b86c217ba0262077696cd777576a3383a9dc40a5` |
| com-scrape-types/src/tests.rs | `3787f63ffa77210b08235b28e1b6f168b1a3cb27` |

The vendor Cargo manifest is limited to files needed by the two library packages.
