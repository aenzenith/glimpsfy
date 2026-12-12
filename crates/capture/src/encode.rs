//! Image files from frames: PNG, JPEG and WebP, each written with pure-Rust encoders, and the
//! second pass that makes a saved PNG smaller ([`optimise_png`]: oxipng, whose libdeflate is C).
//!
//! **Colour.** A frame is never converted: each format carries the frame's ICC profile, so a
//! Display P3 capture shows the same colours in every viewer that reads profiles.
//!
//! - PNG embeds the profile as `iCCP`, or the `sRGB` chunk for an sRGB frame without a profile.
//! - JPEG embeds the profile as `APP2 ICC_PROFILE` segments.
//! - WebP uses the extended container (`VP8X`) with an `ICCP` chunk.
//!
//! An sRGB frame without a profile is written untagged in JPEG and WebP, which every decoder reads
//! as sRGB.
//!
//! **Alpha.** PNG and WebP keep it. JPEG has none, so a frame with transparent pixels (a window
//! with its shadow) is composited over the background colour first.
//!
//! **Smaller PNGs.** A file written once and kept (`PngEffort::Optimised`) goes through oxipng
//! after the balanced encoder, which chooses its reductions and filters again, and its data is
//! then deflated again by zlib on every core ([`deflate_in_pieces`]). Nothing that shows is
//! touched: the pixels, `iCCP` (recompressed, the same profile), `sRGB`, `pHYs` and `cICP` stay.

use std::io::Read;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use rayon::prelude::*;

use crate::error::{CaptureError, Result};
use crate::frame::{Frame, PixelFormat, PngEffort};

/// What a smaller PNG may take in all, from the balanced encoder to the end of the second pass.
/// A deflate pass cannot be stopped once it runs, so [`optimise_png`] stops waiting when the time
/// is up and writes the balanced PNG.
pub const PNG_OPTIMISE_BUDGET: Duration = Duration::from_millis(2500);

/// How many bytes of filtered rows one core deflates on its own ([`deflate_in_pieces`]). Each piece
/// starts with an empty window, which costs well under one percent at this size, and a 5K screen
/// splits into about forty of them.
const PNG_PIECE: usize = 1 << 20;

/// JPEG stores its dimensions in 16 bits.
const JPEG_MAX_SIDE: u32 = u16::MAX as u32;
/// WebP stores its dimensions in 14 bits.
const WEBP_MAX_SIDE: u32 = 16_384;

/// How to write a frame to a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageEncoding {
    Png(PngEffort),
    /// Lossy JPEG at `quality` (1 to 100; the app clamps Settings › Output › Quality to 50–100).
    /// Below 90 the colour is subsampled 4:2:0, at 90 and above it keeps every colour sample
    /// (4:4:4), which keeps coloured text sharp.
    Jpeg {
        quality: u8,
        /// What transparent pixels are composited over, as `[r, g, b]`.
        background: [u8; 3],
    },
    /// Lossless WebP (VP8L). The quality setting does not apply.
    WebpLossless,
}

impl ImageEncoding {
    /// The file extension, without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            ImageEncoding::Png(_) => "png",
            ImageEncoding::Jpeg { .. } => "jpg",
            ImageEncoding::WebpLossless => "webp",
        }
    }
}

impl Frame {
    /// The frame as an image file in `encoding`, tagged with its colour space.
    pub fn encode(&self, encoding: ImageEncoding) -> Result<Vec<u8>> {
        if self.size.width == 0 || self.size.height == 0 {
            return Err(CaptureError::InvalidArgument("an empty image cannot be written".into()));
        }
        match encoding {
            ImageEncoding::Png(effort) => self.encode_png(effort),
            ImageEncoding::Jpeg { quality, background } => self.encode_jpeg(quality, background),
            ImageEncoding::WebpLossless => self.encode_webp(),
        }
    }

    fn encode_jpeg(&self, quality: u8, background: [u8; 3]) -> Result<Vec<u8>> {
        let (width, height) = (self.size.width, self.size.height);
        if width > JPEG_MAX_SIDE || height > JPEG_MAX_SIDE {
            return Err(too_large("JPEG", JPEG_MAX_SIDE, width, height));
        }
        let flat;
        let source = if self.is_opaque() {
            self
        } else {
            flat = self.over(background);
            &flat
        };
        let pixels = source.tight_bytes();
        let color = match source.format {
            PixelFormat::Bgra8 => jpeg_encoder::ColorType::Bgra,
            PixelFormat::Rgba8 => jpeg_encoder::ColorType::Rgba,
        };
        let mut out = Vec::with_capacity(pixels.len() / 8);
        let mut encoder = jpeg_encoder::Encoder::new(&mut out, quality.clamp(1, 100));
        encoder.set_optimized_huffman_tables(true);
        // 144 dpi at 2×, as in the PNG (`encode_png`).
        let dpi = (source.scale.0.max(0.25) * 72.0).round() as u16;
        encoder.set_density(jpeg_encoder::Density::Inch { x: dpi, y: dpi });
        if let Some(profile) = &self.color.icc_profile {
            encoder.add_icc_profile(profile).map_err(|e| CaptureError::Encode(e.to_string()))?;
        }
        encoder.encode(&pixels, width as u16, height as u16, color).map_err(|e| CaptureError::Encode(e.to_string()))?;
        Ok(out)
    }

    fn encode_webp(&self) -> Result<Vec<u8>> {
        let (width, height) = (self.size.width, self.size.height);
        if width > WEBP_MAX_SIDE || height > WEBP_MAX_SIDE {
            return Err(too_large("WebP", WEBP_MAX_SIDE, width, height));
        }
        let rgba = self.to_rgba();
        let opaque = self.is_opaque();
        let (pixels, color) = if opaque {
            // Without alpha the encoder writes three channels and the file is smaller.
            let rgb: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
            (rgb, image_webp::ColorType::Rgb8)
        } else {
            (rgba, image_webp::ColorType::Rgba8)
        };
        let mut out = Vec::with_capacity(pixels.len() / 3);
        let mut encoder = image_webp::WebPEncoder::new(&mut out);
        if let Some(profile) = &self.color.icc_profile {
            encoder.set_icc_profile(profile.to_vec());
        }
        encoder.encode(&pixels, width, height, color).map_err(|e| CaptureError::Encode(e.to_string()))?;
        Ok(out)
    }
}

/// `png` compressed again, with the same pixels and colour chunks in fewer bytes, within
/// [`PNG_OPTIMISE_BUDGET`]. `encoded_in` is how long the balanced encoder took to make `png`, which
/// the budget already spent. It answers `png` itself when oxipng fails, nothing comes out smaller
/// or the pass is still at work when the time is up, so the caller always has a file to write.
///
/// oxipng chooses the reductions (a palette for a flat image) and the filters, at libdeflate's
/// first level because the choice does not depend on the level, and [`deflate_in_pieces`] then
/// deflates the data again on every core. On screenshots from 6 to 15 megapixels on an M4 Pro this
/// took between a quarter and a half of the time of oxipng's own last pass at level 10, for files
/// 0 to 6 % larger than that pass made: a 5K screen of windows in 0.27 s instead of 0.93 s.
pub fn optimise_png(png: Vec<u8>, encoded_in: Option<Duration>) -> Vec<u8> {
    let left = PNG_OPTIMISE_BUDGET.saturating_sub(encoded_in.unwrap_or_default());
    if left.is_zero() {
        return png;
    }
    // Preset 1 weighs the None and Bigrams filters, the two that win on screenshots; preset 2's
    // four filters took a 5K screen of windows much longer for one percent more.
    let mut options = oxipng::Options::from_preset(1);
    options.deflater = oxipng::Deflater::Libdeflater { compression: 1 };
    // No new trial starts in the second half, which the last deflate needs.
    options.timeout = Some(left / 2);
    // The colour chunks say how the pixels look and pHYs how large they are, so none is stripped.
    options.strip = oxipng::StripChunks::None;
    // A grey PNG cannot carry an RGB profile, so the reduction would drop iCCP and sRGB. oxipng 10
    // already refrains when either is present; this keeps it so under a later default.
    options.grayscale_reduction = false;
    // Transparent pixels keep their colour values, which a later edit with alpha may show again.
    options.optimize_alpha = false;

    // The pass runs on a thread of its own, so the save stops waiting when the time is up; a pass
    // that is late finishes there and its result is dropped.
    let png = Arc::new(png);
    let (done, result) = mpsc::channel();
    let input = Arc::clone(&png);
    let started = std::thread::Builder::new().name("glimpsfy-png".into()).spawn(move || {
        let chosen = oxipng::optimize_from_memory(&input, &options).ok();
        let deflated = chosen.as_deref().and_then(|chosen| deflate_in_pieces(chosen, PNG_PIECE));
        let smallest = [chosen, deflated].into_iter().flatten().min_by_key(Vec::len);
        drop(done.send(smallest));
    });
    let smaller = match started {
        Ok(_) => result.recv_timeout(left).ok().flatten(),
        Err(_) => None,
    };
    match smaller {
        Some(smaller) if smaller.len() < png.len() => smaller,
        _ => Arc::unwrap_or_clone(png),
    }
}

/// `png` with its image data deflated again by zlib at its best level, `piece` bytes of filtered
/// rows at a time on every core, and every other chunk as it was. Each piece is a deflate stream
/// of its own, and every piece but the last ends with a sync flush, which leaves it on a byte
/// boundary without a final block, so the pieces join into the one zlib stream a PNG holds. `None`
/// when `png` is not a PNG this can read.
fn deflate_in_pieces(png: &[u8], piece: usize) -> Option<Vec<u8>> {
    let chunks = png_chunks(png)?;
    let mut stream = Vec::new();
    for (kind, data) in &chunks {
        if kind == b"IDAT" {
            stream.extend_from_slice(data);
        }
    }
    let mut rows = Vec::with_capacity(stream.len().saturating_mul(4));
    flate2::read::ZlibDecoder::new(&stream[..]).read_to_end(&mut rows).ok()?;
    if rows.is_empty() {
        return None;
    }
    let piece = piece.max(1);
    let parts = rows
        .par_chunks(piece)
        .enumerate()
        .map(|(i, part)| deflate_piece(part, (i + 1) * piece >= rows.len()))
        .collect::<Option<Vec<_>>>()?;
    let mut checksum = simd_adler32::Adler32::new();
    checksum.write(&rows);

    // CMF 0x78 is deflate with a 32 KiB window, FLG 0xDA says the best level and makes the pair a
    // multiple of 31.
    let mut zlib = Vec::with_capacity(parts.iter().map(Vec::len).sum::<usize>() + 6);
    zlib.extend_from_slice(&[0x78, 0xDA]);
    for part in &parts {
        zlib.extend_from_slice(part);
    }
    zlib.extend_from_slice(&checksum.finish().to_be_bytes());

    let mut out = Vec::with_capacity(zlib.len() + png.len() - stream.len());
    out.extend_from_slice(&png[..8]);
    let mut written = false;
    for (kind, data) in &chunks {
        if kind != b"IDAT" {
            write_chunk(&mut out, kind, data);
        } else if !written {
            written = true;
            for data in zlib.chunks(i32::MAX as usize) {
                write_chunk(&mut out, b"IDAT", data);
            }
        }
    }
    Some(out)
}

/// One piece of [`deflate_in_pieces`]: raw deflate, ended by a sync flush, or finished when it is
/// the last.
fn deflate_piece(input: &[u8], last: bool) -> Option<Vec<u8>> {
    let mut deflate = flate2::Compress::new(flate2::Compression::best(), false);
    let flush = if last { flate2::FlushCompress::Finish } else { flate2::FlushCompress::Sync };
    let mut out = Vec::with_capacity(input.len() / 2 + 64);
    loop {
        if out.capacity() - out.len() < 64 {
            out.reserve(out.capacity().max(4096));
        }
        let read = deflate.total_in() as usize;
        let status = deflate.compress_vec(&input[read..], &mut out, flush).ok()?;
        // A flush is complete once a call leaves room in the output, as with zlib's own deflate.
        let flushed = deflate.total_in() as usize == input.len() && out.len() < out.capacity();
        match status {
            flate2::Status::StreamEnd => return Some(out),
            _ if !last && flushed => return Some(out),
            flate2::Status::BufError if out.len() < out.capacity() => return None,
            _ => {}
        }
    }
}

/// The chunks of a PNG after its signature, as their type and data, or `None` when one runs past
/// the end.
fn png_chunks(png: &[u8]) -> Option<Vec<([u8; 4], &[u8])>> {
    if png.get(..8)? != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let mut chunks = Vec::new();
    let mut at = 8;
    while at < png.len() {
        let length = u32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?) as usize;
        let kind: [u8; 4] = png.get(at + 4..at + 8)?.try_into().ok()?;
        let data = png.get(at + 8..at.checked_add(8 + length)?)?;
        chunks.push((kind, data));
        at += 12 + length;
    }
    Some(chunks)
}

fn write_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = crc32fast::Hasher::new();
    crc.update(kind);
    crc.update(data);
    out.extend_from_slice(&crc.finalize().to_be_bytes());
}

fn too_large(format: &str, max: u32, width: u32, height: u32) -> CaptureError {
    CaptureError::InvalidArgument(format!(
        "a {width}×{height} image is too large for {format}, which allows at most {max} pixels per side"
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::frame::{ColorInfo, ColorSpace};
    use crate::geometry::{PhysicalSize, ScaleFactor};

    /// Stands in for a Display P3 profile: the check is that these bytes come back, not what
    /// they describe.
    const PROFILE: &[u8] = b"glimpsfy test profile, Display P3, kept byte for byte by every PNG pass";

    /// A BGRA frame at 2× whose pixel at (x, y) is `rgba(x, y)`.
    fn frame(color: ColorInfo, rgba: impl Fn(u32, u32) -> [u8; 4]) -> Frame {
        let (width, height) = (96, 64);
        let mut data = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height {
            for x in 0..width {
                let [r, g, b, a] = rgba(x, y);
                data.extend_from_slice(&[b, g, r, a]);
            }
        }
        Frame::new(
            PhysicalSize::new(width, height),
            width as usize * 4,
            PixelFormat::Bgra8,
            color,
            ScaleFactor(2.0),
            data,
        )
        .unwrap()
    }

    /// A window's look: a title bar, text-like marks, a coloured button and a gradient.
    fn window(x: u32, y: u32) -> [u8; 4] {
        match (x, y) {
            (_, 0..=9) => [236, 236, 236, 255],
            (70..=85, 40..=50) => [20, 120, 230, 255],
            _ if (x / 3 + y / 5).is_multiple_of(7) => [30, 30, 30, 255],
            _ => [255, (200 + x / 2) as u8, 250, 255],
        }
    }

    /// What a PNG shows: its pixels as RGBA, its profile, its sRGB chunk and its resolution
    /// (pixels per unit across and down, and whether the unit is the metre).
    struct Decoded {
        rgba: Vec<u8>,
        profile: Option<Vec<u8>>,
        srgb: Option<png::SrgbRenderingIntent>,
        dims: Option<(u32, u32, bool)>,
    }

    fn decode(png: &[u8]) -> Decoded {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().unwrap();
        let mut buffer = vec![0; reader.output_buffer_size().unwrap()];
        let frame = reader.next_frame(&mut buffer).unwrap();
        let rgba = buffer[..frame.buffer_size()]
            .chunks_exact(frame.color_type.samples())
            .flat_map(|p| match *p {
                [g] => [g, g, g, 255],
                [g, a] => [g, g, g, a],
                [r, g, b] => [r, g, b, 255],
                [r, g, b, a] => [r, g, b, a],
                _ => unreachable!(),
            })
            .collect();
        let info = reader.info();
        let dims = info.pixel_dims.map(|d| (d.xppu, d.yppu, d.unit == png::Unit::Meter));
        Decoded { rgba, profile: info.icc_profile.as_ref().map(|p| p.to_vec()), srgb: info.srgb, dims }
    }

    /// A saved PNG is written once and never again, so a pixel, a colour profile or a resolution
    /// that the second pass dropped could not be got back: a Display P3 capture would show
    /// washed out and a Retina one at twice its size, without a word. Each image must also come
    /// out smaller, or the check would only have seen oxipng hand its input back.
    #[test]
    fn optimised_png_keeps_pixels_and_colour() {
        let p3 = ColorInfo { space: ColorSpace::DisplayP3, icc_profile: Some(Arc::from(PROFILE)) };
        #[allow(unused_mut)]
        let mut cases = vec![
            ("a Display P3 screen", frame(p3.clone(), window)),
            ("an sRGB screen without a profile", frame(ColorInfo::srgb(), window)),
            // oxipng would make an all-grey image a grey PNG, which can carry no RGB profile.
            (
                "an all-grey Display P3 screen",
                frame(p3.clone(), |x, y| {
                    let [v, ..] = window(x, y);
                    let v = v.saturating_sub(((x * y) % 23) as u8);
                    [v, v, v, 255]
                }),
            ),
            // A window's shadow fades out, and the colour of its clear pixels stays as captured.
            (
                "a window with its shadow",
                frame(p3, |x, y| {
                    let edge = x.min(y).min(95 - x).min(63 - y);
                    match edge {
                        0 => [10, 20, 30, 0],
                        1..=7 => [0, 0, 0, (edge * 30) as u8],
                        _ => window(x, y),
                    }
                }),
            ),
        ];
        #[cfg(target_os = "macos")]
        cases.push(("the system's Display P3 profile", frame(ColorInfo::for_space(ColorSpace::DisplayP3), window)));

        // A flat image becomes a palette PNG, whose iCCP some tools (`sips`) do not report.
        let mut palettes = 0;
        for (name, frame) in cases {
            let balanced = frame.encode(ImageEncoding::Png(PngEffort::Balanced)).unwrap();
            let optimised = frame.encode(ImageEncoding::Png(PngEffort::Optimised)).unwrap();
            // The colour type, in the IHDR right after the signature.
            palettes += usize::from(optimised[25] == 3);
            assert!(
                optimised.len() < balanced.len(),
                "{name}: {} bytes, not fewer than {}",
                optimised.len(),
                balanced.len()
            );
            // These images fit one piece of a 5K screen's forty; pieces of a few hundred bytes
            // check the joins between them as well.
            let pieces = deflate_in_pieces(&optimised, 333).unwrap();
            check_file(name, &frame, &optimised);
            check_file(&format!("{name}, in pieces"), &frame, &pieces);
        }
        assert!(palettes > 0, "no image became a palette PNG, so none checked that one keeps its profile");
    }

    /// The file shows `frame`'s pixels with its profile, its sRGB chunk and its resolution, and
    /// its zlib stream ends with the right checksum, which the png crate does not check but
    /// stricter readers do.
    fn check_file(name: &str, frame: &Frame, bytes: &[u8]) {
        let stream: Vec<u8> = png_chunks(bytes)
            .unwrap()
            .into_iter()
            .filter(|(kind, _)| kind == b"IDAT")
            .flat_map(|(_, data)| data.to_vec())
            .collect();
        let mut rows = Vec::new();
        let read = flate2::read::ZlibDecoder::new(&stream[..]).read_to_end(&mut rows);
        assert!(read.is_ok(), "{name}: the zlib stream does not read: {read:?}");
        let file = decode(bytes);
        assert!(file.rgba == frame.to_rgba(), "{name}: the pixels changed");
        assert_eq!(file.profile, frame.color.icc_profile.as_deref().map(<[u8]>::to_vec), "{name}: the profile changed");
        let srgb = frame.color.icc_profile.is_none().then_some(png::SrgbRenderingIntent::Perceptual);
        assert_eq!(file.srgb, srgb, "{name}: the sRGB chunk changed");
        let per_metre = (144.0 / 0.0254_f64).round() as u32;
        assert_eq!(file.dims, Some((per_metre, per_metre, true)), "{name}: the resolution changed");
    }
}
