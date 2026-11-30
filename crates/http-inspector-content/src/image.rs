//! Decodes image files to RGBA pixels within fixed size limits.
//!
//! Every decoder receives the image file with `Content-Encoding` already
//! removed, reads the image size from the header, and rejects oversized
//! images before allocating pixel memory. Animated formats draw only their
//! first frame.

use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::num::NonZeroU64;

use http_inspector_exchange::ImageFormat;
use resvg::{tiny_skia, usvg};
use usvg::roxmltree;

/// Widest or tallest image the decoder accepts.
const MAX_IMAGE_SIDE: u32 = 8_192;
/// Most pixels the decoder accepts, which bounds the RGBA buffer to 64 MiB.
const MAX_IMAGE_PIXELS: u64 = 4_096 * 4_096;
/// Allocation ceiling handed to decoders: the RGBA frame plus working buffers.
const DECODER_MEMORY_BYTES: usize = 80 * 1024 * 1024;
/// Frames counted in a GIF before the count is reported as a lower bound.
const MAX_COUNTED_FRAMES: u32 = 1_000;
/// Longest side an SVG is rasterized at; larger drawings are scaled down.
const MAX_SVG_RASTER_SIDE: f32 = 2_048.0;
/// Most SVG elements, counting each `<use>` copy of its target again.
const MAX_SVG_ELEMENTS: usize = 50_000;
/// Most XML nodes, including text and comments, an SVG source may have.
const MAX_SVG_XML_NODES: u32 = 200_000;
/// Deepest nesting of SVG elements and `<use>` references.
const MAX_SVG_DEPTH: usize = 256;
const XLINK_NS: &str = "http://www.w3.org/1999/xlink";

/// A decoded image frame as unmultiplied 8-bit RGBA pixels.
#[derive(Debug)]
pub struct PreviewImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Facts about the file the pixels alone do not show, such as the number
    /// of animation frames.
    pub notes: Vec<String>,
}

/// Why an image file could not be drawn.
#[derive(Debug, thiserror::Error)]
pub enum ImageError {
    #[error(
        "The image is {width}×{height} px, larger than the {MAX_IMAGE_SIDE} px per side or 16 megapixel preview limit."
    )]
    TooLarge { width: u32, height: u32 },
    #[error(
        "The SVG has more than {MAX_SVG_ELEMENTS} elements or {MAX_SVG_DEPTH} nesting levels after expanding <use> references, or a <use> reference cycle."
    )]
    TooComplex,
    #[error("The body is not a valid {format} image: {message}", format = .0.name(), message = .1)]
    Invalid(ImageFormat, String),
}

/// Decodes an image file of `format` to its first frame.
pub fn decode(format: ImageFormat, bytes: &[u8]) -> Result<PreviewImage, ImageError> {
    match format {
        ImageFormat::Png => decode_png(bytes),
        ImageFormat::Jpeg => decode_jpeg(bytes),
        ImageFormat::Gif => decode_gif(bytes),
        ImageFormat::WebP => decode_webp(bytes),
        ImageFormat::Svg => decode_svg(bytes),
        ImageFormat::Bmp => decode_bmp(bytes),
        ImageFormat::Ico => decode_ico(bytes),
    }
}

fn check_size(width: u32, height: u32) -> Result<(), ImageError> {
    if width > MAX_IMAGE_SIDE
        || height > MAX_IMAGE_SIDE
        || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS
    {
        return Err(ImageError::TooLarge { width, height });
    }
    Ok(())
}

fn to_usize(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

fn rgb_to_rgba(rgb: &[u8]) -> Vec<u8> {
    rgb.as_chunks::<3>()
        .0
        .iter()
        .flat_map(|&[r, g, b]| [r, g, b, 255])
        .collect()
}

fn decode_png(bytes: &[u8]) -> Result<PreviewImage, ImageError> {
    let invalid =
        |error: png::DecodingError| ImageError::Invalid(ImageFormat::Png, error.to_string());
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(bytes),
        png::Limits {
            bytes: DECODER_MEMORY_BYTES,
        },
    );
    let (width, height) = decoder.read_header_info().map_err(invalid)?.size();
    check_size(width, height)?;
    // ALPHA expands palettes and low bit depths and always adds an alpha
    // channel, so the output is 8-bit gray+alpha or RGBA.
    decoder.set_transformations(png::Transformations::ALPHA | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(invalid)?;
    let size = reader
        .output_buffer_size()
        .ok_or(ImageError::TooLarge { width, height })?;
    let mut buffer = vec![0; size];
    let frame = reader.next_frame(&mut buffer).map_err(invalid)?;
    buffer.truncate(frame.buffer_size());
    let rgba = match frame.color_type {
        png::ColorType::Rgba => buffer,
        png::ColorType::GrayscaleAlpha => buffer
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|&[gray, alpha]| [gray, gray, gray, alpha])
            .collect(),
        other => {
            return Err(ImageError::Invalid(
                ImageFormat::Png,
                format!("unexpected decoded color type {other:?}"),
            ));
        }
    };
    Ok(PreviewImage {
        width,
        height,
        rgba,
        notes: Vec::new(),
    })
}

fn decode_jpeg(bytes: &[u8]) -> Result<PreviewImage, ImageError> {
    let invalid =
        |error: jpeg_decoder::Error| ImageError::Invalid(ImageFormat::Jpeg, error.to_string());
    let mut decoder = jpeg_decoder::Decoder::new(Cursor::new(bytes));
    decoder.set_max_decoding_buffer_size(DECODER_MEMORY_BYTES);
    decoder.read_info().map_err(invalid)?;
    let info = decoder
        .info()
        .ok_or_else(|| ImageError::Invalid(ImageFormat::Jpeg, "missing JPEG header".into()))?;
    let (width, height) = (u32::from(info.width), u32::from(info.height));
    check_size(width, height)?;
    let pixels = decoder.decode().map_err(invalid)?;
    let rgba = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => rgb_to_rgba(&pixels),
        jpeg_decoder::PixelFormat::L8 => pixels
            .iter()
            .flat_map(|&gray| [gray, gray, gray, 255])
            .collect(),
        jpeg_decoder::PixelFormat::CMYK32 => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&[c, m, y, k]| {
                let channel = |ink: u8| {
                    u8::try_from((255 - u16::from(ink)) * (255 - u16::from(k)) / 255).unwrap_or(0)
                };
                [channel(c), channel(m), channel(y), 255]
            })
            .collect(),
        other @ jpeg_decoder::PixelFormat::L16 => {
            return Err(ImageError::Invalid(
                ImageFormat::Jpeg,
                format!("unsupported JPEG pixel format {other:?}"),
            ));
        }
    };
    Ok(PreviewImage {
        width,
        height,
        rgba,
        notes: Vec::new(),
    })
}

fn gif_options() -> gif::DecodeOptions {
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    if let Some(limit) = NonZeroU64::new(DECODER_MEMORY_BYTES as u64) {
        options.set_memory_limit(gif::MemoryLimit::Bytes(limit));
    }
    options
}

/// Draws the first GIF frame onto a transparent canvas of the logical screen
/// size and counts the frames without decoding the rest.
fn decode_gif(bytes: &[u8]) -> Result<PreviewImage, ImageError> {
    let invalid =
        |error: gif::DecodingError| ImageError::Invalid(ImageFormat::Gif, error.to_string());
    let mut decoder = gif_options()
        .read_info(Cursor::new(bytes))
        .map_err(invalid)?;
    let (width, height) = (u32::from(decoder.width()), u32::from(decoder.height()));
    check_size(width, height)?;
    let mut rgba = vec![0; to_usize(width) * to_usize(height) * 4];
    let frame = decoder
        .read_next_frame()
        .map_err(invalid)?
        .ok_or_else(|| ImageError::Invalid(ImageFormat::Gif, "the file has no frames".into()))?;
    place_gif_frame(&mut rgba, to_usize(width), frame);
    let mut notes = Vec::new();
    if let Some(frames) = count_gif_frames(bytes) {
        notes.push(frames);
    }
    Ok(PreviewImage {
        width,
        height,
        rgba,
        notes,
    })
}

/// Copies an RGBA frame into the canvas at its offset, clipping what lies
/// outside the logical screen.
fn place_gif_frame(canvas: &mut [u8], canvas_width: usize, frame: &gif::Frame<'_>) {
    let (left, top) = (usize::from(frame.left), usize::from(frame.top));
    let frame_width = usize::from(frame.width);
    if frame_width == 0 || left >= canvas_width {
        return;
    }
    let copied = frame_width.min(canvas_width - left) * 4;
    for (row, line) in frame.buffer.chunks_exact(frame_width * 4).enumerate() {
        let start = ((top + row) * canvas_width + left) * 4;
        let (Some(target), Some(source)) =
            (canvas.get_mut(start..start + copied), line.get(..copied))
        else {
            break;
        };
        target.copy_from_slice(source);
    }
}

/// Describes the frame count of an animated GIF, or `None` for one frame.
/// Frames are read without LZW decoding and counting stops at a limit.
fn count_gif_frames(bytes: &[u8]) -> Option<String> {
    let mut options = gif_options();
    options.skip_frame_decoding(true);
    let mut decoder = options.read_info(Cursor::new(bytes)).ok()?;
    let mut frames = 0;
    while frames < MAX_COUNTED_FRAMES + 1 {
        match decoder.read_next_frame() {
            Ok(Some(_)) => frames += 1,
            Ok(None) | Err(_) => break,
        }
    }
    animation_note(frames)
}

fn animation_note(frames: u32) -> Option<String> {
    match frames {
        0 | 1 => None,
        frames if frames > MAX_COUNTED_FRAMES => Some(format!(
            "more than {MAX_COUNTED_FRAMES} frames, first frame shown"
        )),
        frames => Some(format!("{frames} frames, first frame shown")),
    }
}

fn decode_webp(bytes: &[u8]) -> Result<PreviewImage, ImageError> {
    let invalid = |error: image_webp::DecodingError| {
        ImageError::Invalid(ImageFormat::WebP, error.to_string())
    };
    let mut decoder = image_webp::WebPDecoder::new(Cursor::new(bytes)).map_err(invalid)?;
    decoder.set_memory_limit(DECODER_MEMORY_BYTES);
    let (width, height) = decoder.dimensions();
    check_size(width, height)?;
    let size = decoder
        .output_buffer_size()
        .ok_or(ImageError::TooLarge { width, height })?;
    let mut buffer = vec![0; size];
    // For an animation this composes only the first frame.
    decoder.read_image(&mut buffer).map_err(invalid)?;
    let rgba = if decoder.has_alpha() {
        buffer
    } else {
        rgb_to_rgba(&buffer)
    };
    let notes = decoder
        .is_animated()
        .then(|| animation_note(decoder.num_frames()))
        .flatten()
        .into_iter()
        .collect();
    Ok(PreviewImage {
        width,
        height,
        rgba,
        notes,
    })
}

/// Decodes through the `image` crate after checking the size and limiting
/// allocations.
fn decode_with_image(
    format: ImageFormat,
    mut decoder: impl image::ImageDecoder,
    notes: Vec<String>,
) -> Result<PreviewImage, ImageError> {
    let invalid = |error: image::ImageError| ImageError::Invalid(format, error.to_string());
    let (width, height) = decoder.dimensions();
    check_size(width, height)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    limits.max_alloc = Some(DECODER_MEMORY_BYTES as u64);
    decoder.set_limits(limits).map_err(invalid)?;
    let rgba = image::DynamicImage::from_decoder(decoder)
        .map_err(invalid)?
        .into_rgba8()
        .into_raw();
    Ok(PreviewImage {
        width,
        height,
        rgba,
        notes,
    })
}

fn decode_bmp(bytes: &[u8]) -> Result<PreviewImage, ImageError> {
    let decoder = image::codecs::bmp::BmpDecoder::new(Cursor::new(bytes))
        .map_err(|error| ImageError::Invalid(ImageFormat::Bmp, error.to_string()))?;
    decode_with_image(ImageFormat::Bmp, decoder, Vec::new())
}

/// Draws the largest image of an icon file.
fn decode_ico(bytes: &[u8]) -> Result<PreviewImage, ImageError> {
    let decoder = image::codecs::ico::IcoDecoder::new(Cursor::new(bytes))
        .map_err(|error| ImageError::Invalid(ImageFormat::Ico, error.to_string()))?;
    let count = bytes
        .get(4..6)
        .and_then(|count| count.try_into().ok())
        .map_or(0, u16::from_le_bytes);
    let notes = (count > 1)
        .then(|| format!("{count} images in the file, largest shown"))
        .into_iter()
        .collect();
    decode_with_image(ImageFormat::Ico, decoder, notes)
}

/// Rasterizes an SVG without scripts, external resources, or fonts.
///
/// The source must be UTF-8. Element count and nesting are checked before the
/// drawing is converted, `<image>` references are never loaded, and the
/// raster is at most [`MAX_SVG_RASTER_SIDE`] px per side.
fn decode_svg(bytes: &[u8]) -> Result<PreviewImage, ImageError> {
    let invalid = |message: String| ImageError::Invalid(ImageFormat::Svg, message);
    let text =
        std::str::from_utf8(bytes).map_err(|error| invalid(format!("not UTF-8: {error}")))?;
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        nodes_limit: MAX_SVG_XML_NODES,
        ..roxmltree::ParsingOptions::default()
    };
    let document = roxmltree::Document::parse_with_options(text, options)
        .map_err(|error| invalid(error.to_string()))?;
    check_svg_complexity(&document)?;
    let tree = usvg::Tree::from_xmltree(&document, &svg_options())
        .map_err(|error| invalid(error.to_string()))?;
    let size = tree.size();
    let scale = (MAX_SVG_RASTER_SIDE / size.width().max(size.height())).min(1.0);
    let (width, height) = (
        raster_side(size.width() * scale),
        raster_side(size.height() * scale),
    );
    let mut pixmap = tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| invalid(format!("cannot draw at {width}×{height} px")))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let rgba = pixmap
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let color = pixel.demultiply();
            [color.red(), color.green(), color.blue(), color.alpha()]
        })
        .collect();
    Ok(PreviewImage {
        width,
        height,
        rgba,
        notes: svg_notes(&document, size, scale),
    })
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is clamped to 1..=MAX_SVG_RASTER_SIDE first"
)]
const fn raster_side(side: f32) -> u32 {
    side.ceil().clamp(1.0, MAX_SVG_RASTER_SIDE) as u32
}

/// Parsing options that load nothing outside the SVG source.
///
/// Both image resolvers return `None`, so `<image>` with a file path, URL, or
/// data URL draws nothing; the default resolver would read local files.
/// Without the `text` feature no fonts are loaded and text is not drawn.
fn svg_options() -> usvg::Options<'static> {
    usvg::Options {
        resources_dir: None,
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        style_sheet: None,
        ..usvg::Options::default()
    }
}

fn svg_notes(document: &roxmltree::Document<'_>, size: usvg::Size, scale: f32) -> Vec<String> {
    let mut notes = Vec::new();
    if scale < 1.0 {
        notes.push(format!(
            "drawn scaled down from {:.0}×{:.0} px",
            size.width(),
            size.height()
        ));
    }
    let has = |name: &str| {
        document
            .descendants()
            .any(|node| node.is_element() && node.tag_name().name() == name)
    };
    if has("text") {
        notes.push("text is not drawn; use Source to read it".to_owned());
    }
    if has("image") || has("foreignObject") {
        notes.push("embedded images and foreign content are not loaded".to_owned());
    }
    notes
}

/// Rejects an SVG whose elements, with every `<use>` counted as a copy of
/// its target, exceed [`MAX_SVG_ELEMENTS`] or nest deeper than
/// [`MAX_SVG_DEPTH`]. This bounds the work of the converter, which expands
/// `<use>` references, before it runs.
fn check_svg_complexity(document: &roxmltree::Document<'_>) -> Result<(), ImageError> {
    let ids = document
        .descendants()
        .filter_map(|node| Some((node.attribute("id")?, node)))
        .collect::<HashMap<_, _>>();
    let mut counter = SvgCounter {
        ids,
        counted: HashMap::new(),
        visiting: HashSet::new(),
    };
    let elements = counter.count(document.root_element(), 0)?;
    if elements > MAX_SVG_ELEMENTS {
        return Err(ImageError::TooComplex);
    }
    Ok(())
}

struct SvgCounter<'a, 'input> {
    ids: HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    counted: HashMap<roxmltree::NodeId, usize>,
    visiting: HashSet<roxmltree::NodeId>,
}

impl<'a, 'input> SvgCounter<'a, 'input> {
    /// Counts the elements `node` draws, including the targets of `<use>`.
    /// A reference cycle is rejected: the converter would expand it until its
    /// own limit of a million nodes.
    fn count(
        &mut self,
        node: roxmltree::Node<'a, 'input>,
        depth: usize,
    ) -> Result<usize, ImageError> {
        if depth > MAX_SVG_DEPTH {
            return Err(ImageError::TooComplex);
        }
        if let Some(&count) = self.counted.get(&node.id()) {
            return Ok(count);
        }
        if !self.visiting.insert(node.id()) {
            return Err(ImageError::TooComplex);
        }
        let mut total: usize = 1;
        for child in node.children().filter(roxmltree::Node::is_element) {
            total = total.saturating_add(self.count(child, depth + 1)?);
            if total > MAX_SVG_ELEMENTS {
                return Err(ImageError::TooComplex);
            }
        }
        if node.tag_name().name() == "use"
            && let Some(target) = node
                .attribute((XLINK_NS, "href"))
                .or_else(|| node.attribute("href"))
                .and_then(|href| href.strip_prefix('#'))
                .and_then(|id| self.ids.get(id).copied())
        {
            total = total.saturating_add(self.count(target, depth + 1)?);
        }
        self.visiting.remove(&node.id());
        if total > MAX_SVG_ELEMENTS {
            return Err(ImageError::TooComplex);
        }
        self.counted.insert(node.id(), total);
        Ok(total)
    }
}

#[cfg(test)]
mod tests;
