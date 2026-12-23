# gpui-pre-apple 0.3.12, patched (mac-hdr fork feature)

Copy of [gpui-pre-apple 0.3.12](https://crates.io/crates/gpui-pre-apple) (Zed's
Metal renderer for macOS, Apache-2.0) with HDR (EDR) video output. Every change
is marked "Stream Tube patch (mac-hdr)"; all are in `src/metal_renderer.rs` and
`src/shaders.metal`.

- While the scene holds an HDR frame (and 5 s after), the window's CAMetalLayer uses
  `RGBA16Float`, the extended Display P3 colour space and
  `wantsExtendedDynamicRangeContent`; otherwise 8-bit Display P3, which halves the
  memory of the window's drawables. The UI shaders write the same
  values as before, so the interface looks the same; values above 1.0 are
  brighter than SDR white on screens with EDR headroom (XDR displays).
- `WindowPipelines` holds the pipelines that draw into the window, one set per
  format, picked by the texture drawn into. Path
  rasterisation still draws into its 8-bit intermediate texture.
- `surface()` also accepts `kCVPixelFormatType_64RGBAHalf` ('RGhA') pixel
  buffers: HDR frames with BT.2020 primaries and PQ values (Stream Tube's mpv
  output while HDR plays). `hdr_surface_fragment` decodes PQ, maps 203 nits to
  1.0, converts to Display P3 and encodes with the extended sRGB curve.

To drop the patch, remove this folder and its `[patch.crates-io]` line in
Cargo.toml, and make `hdr_macos::supported()` in `src/player/hdr_macos.rs`
return false: stock GPUI cannot draw the 'RGhA' frames.
