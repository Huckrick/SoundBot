# Vendored VST3 ABI bindings

Micah Johnston's [vst3-rs at b2a45f2](https://github.com/coupler-rs/vst3-rs/tree/b2a45f2d40e602eff5a224b41613735388868590)
provides `vst3 0.3.0` and `com-scrape-types 0.1.1`. Both crates offer
[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE). The runtime Rust files
are unchanged. The table records upstream blobs. SoundBot omits the example
and generator workspace members from the root manifest and copies the
upstream license pair into the nested crate for binary packaging.

The generated interfaces in `src/bindings.rs` correspond to Steinberg
[VST 3.8.0 build 66](https://github.com/steinbergmedia/vst3_pluginterfaces/tree/31d6eeba6daaa3e2a8bfbe3e7a90ca0b7fbfbc1c),
the exact pluginterfaces submodule revision used by the upstream generator.
The [Steinberg MIT notice](LICENSE-Steinberg.txt) is copied from
[that revision](https://github.com/steinbergmedia/vst3_pluginterfaces/blob/31d6eeba6daaa3e2a8bfbe3e7a90ca0b7fbfbc1c/LICENSE.txt).
VST is a trademark of Steinberg Media Technologies GmbH.
SoundBot's own host is in `rust-backend/src/vst_worker.rs` and its submodules.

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
