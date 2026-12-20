# Glass rendering

The application uses a common fullscreen triangle pipeline over the small island buffer. A fourth-power corner field drives antialiasing and the separate CPU input region. Its gradient points toward the rim. Inside the body, a bevel profile controls directional chrome and tint. The pointer contributes an intensity field in logical coordinates, with damped fades on hover and press. Geometry axes share a natural period of 0.38 seconds and damping ratio of 0.86. Springs preserve velocity during reversals. Large frame gaps settle to the current target.

## Backdrop paths

| Path | Input | Output |
|---|---|---|
| Desktop compositor or `--scene alpha` | Geometry, appearance and content | Local lighting, tinted translucent glass and soft shadow. The path allocates no backdrop texture and clips draw work to the padded body. |
| `--scene light` or `dark` | Procedural gradients and high-contrast checks/rules | A synthetic scene, refracted through the body with edge-dependent phase displacement, optional localized chromatic split and a multiscale blur chain. |

The compositor owns actual pixels behind the layer surface. When configured, Hyprland can blur them in its own composition pass. The WGSL shader receives no desktop or window pixels, and the executable binds no capture protocol. The texture path alone allocates a sampled scene. Successive four-tap downsample passes build a reusable sRGB mip chain. The material uses linear samples for tint, refraction and content composition, converts straight RGB to its display transfer function, and premultiplies that encoded result for Wayland. The offscreen diagnostic reads those same premultiplied bytes before converting to straight PNG alpha. The two Pango content planes are sampled after optical displacement and clipped by body coverage.

The control center draws its tiles and single-line clock pill into the cached content plane. Directional highlights on the outer rim and inset bevel give each surface a polished glass edge. The default theme uses blue, teal, and indigo tiles. The dark and black themes use charcoal tiles and muted silver controls. As the overview opens, its shared glass backing and shadow fade out, leaving the space between tiles transparent. At narrower widths the media tile moves below connectivity so that all three playback buttons have separate hit areas.

## Captures

Run `scripts/demo` after a release build for a matrix across four states, light and dark scenes, scales 1 and 2, and the transparent alpha path. The same script produces motion samples for opening, closing and reversal. The frames at 420 and 535 milliseconds capture the two retarget points. Add `--no-refraction`, `--no-blur` or `--no-dispersion` to isolate the changes. `--viewport WIDTHxHEIGHT` sets the available monitor size, `--time` sets the fixture date, and `--png PATH` saves the application's frame. `scripts/demo` assembles an optics comparison if ImageMagick or Python Pillow is available.

The representative captures use the same render path as the executable. The screenshots use generated backdrops and sample names.

![Refraction off on the left and on on the right, with blur held off](../assets/optics-comparison.png)
