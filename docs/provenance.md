# Reference provenance

GitHub's commit API resolved both main branches, and source review used codeload archives at the revisions below.

| Reference and revision | License at revision | Reviewed source paths |
|---|---|---|
| [Rust Glass at 92ca11a5902f4804cac4dda4d287b0f44c18914d](https://github.com/masterkpg/rust-glass/tree/92ca11a5902f4804cac4dda4d287b0f44c18914d) | `MIT OR Apache-2.0` in Cargo.toml, with LICENSE-MIT and LICENSE-APACHE | `crates/rust-glass/src/{gpu/glass.wgsl,gpu/blur.wgsl,gpu/mod.rs,animation.rs,app.rs}` |
| [Liquid Glass at e1dffd379e99055cc56e6213b2377b1de70932b6](https://github.com/sudarshanmg/liquid-glass/tree/e1dffd379e99055cc56e6213b2377b1de70932b6) | MIT, copyright 2026 sudarshanmg, in LICENSE | `quickshell/{dock/Dock.qml,components/Refraction.qml,components/ChromeEdge.qml,components/LiquidSpan.qml}` |

Rust Glass informed the superellipse distance field, separate lens and coating terms, mip blur, and analytic motion. Island Shell uses a single fourth-power corner field and an independently derived damped-oscillator solution. The rendering pipeline writes transparent, premultiplied output with a separate Pango content plane. Liquid Glass informed the input mask aligned to the body, continuous panel growth, and pointer-following chrome. Here the pointer contributes an intensity field in the same shader that clips the glass.

Island Shell copies no upstream files, implementations, assets, fonts, capture code or installer. The icon strokes and scene generator were written for this project. The installed fonts are supplied by the operating system. Cargo.lock records immutable registry versions and crate digests. The Arch packaging example is for local installation because this checkout has no project redistribution license declaration.

The launcher uses the pinned gtk-rs `gio` 0.22.11, `gdk-pixbuf` 0.22.11, and `gdk-pixbuf-sys` 0.22.9 crates. Their Cargo manifests declare MIT licenses and the source archive checksums are recorded in `Cargo.lock`.
