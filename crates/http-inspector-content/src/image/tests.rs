use std::error::Error;
use std::fmt::Write as _;
use std::io::ErrorKind;
use std::net::TcpListener;

use http_inspector_exchange::ImageFormat;

use super::{ImageError, PreviewImage, decode};

const RED: [u8; 4] = [240, 20, 10, 255];
const BLUE: [u8; 4] = [10, 20, 240, 255];
/// `RED` after the `FFmpeg` color source passed it through YUV.
const FIXTURE_RED: [u8; 4] = [238, 19, 9, 255];

fn png(width: u32, height: u32, color: png::ColorType, pixels: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(color);
    encoder.set_depth(png::BitDepth::Eight);
    let written = encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(pixels));
    assert!(written.is_ok(), "{written:?}");
    bytes
}

fn assert_solid(image: &PreviewImage, size: (u32, u32), color: [u8; 4], tolerance: u8) {
    assert_eq!((image.width, image.height), size);
    assert_eq!(image.rgba.len(), (size.0 * size.1 * 4) as usize);
    for pixel in image.rgba.as_chunks::<4>().0 {
        assert!(
            pixel
                .iter()
                .zip(color)
                .all(|(&actual, wanted)| actual.abs_diff(wanted) <= tolerance),
            "{pixel:?} is not {color:?}"
        );
    }
}

fn assert_invalid(format: ImageFormat, bytes: &[u8]) {
    assert!(
        matches!(decode(format, bytes), Err(ImageError::Invalid(failed, _)) if failed == format),
        "{format:?} accepted {} invalid bytes",
        bytes.len()
    );
}

#[test]
fn decodes_png_color_types_to_rgba() -> Result<(), Box<dyn Error>> {
    let rgb = png(2, 1, png::ColorType::Rgb, &[255, 0, 0, 0, 0, 255]);
    let image = decode(ImageFormat::Png, &rgb)?;
    assert_eq!((image.width, image.height), (2, 1));
    assert_eq!(image.rgba, [255, 0, 0, 255, 0, 0, 255, 255]);

    let gray = png(1, 2, png::ColorType::Grayscale, &[7, 9]);
    assert_eq!(
        decode(ImageFormat::Png, &gray)?.rgba,
        [7, 7, 7, 255, 9, 9, 9, 255]
    );
    Ok(())
}

#[test]
fn reports_truncated_and_corrupt_png() {
    let original = png(4, 4, png::ColorType::Rgb, &[200; 48]);
    let (truncated, _) = original.split_at(original.len() / 2);
    assert_invalid(ImageFormat::Png, truncated);
    assert_invalid(ImageFormat::Png, b"not an image");
    let mut corrupt = original;
    if let Some(byte) = corrupt.get_mut(40) {
        *byte ^= 0xff;
    }
    assert!(decode(ImageFormat::Png, &corrupt).is_err());
}

#[test]
fn rejects_huge_png_before_allocating_pixels() {
    // A header that claims 100,000 × 100,000 pixels with almost no data.
    let mut header = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec();
    let fields = [
        100_000_u32.to_be_bytes().as_slice(),
        100_000_u32.to_be_bytes().as_slice(),
        &[8, 6, 0, 0, 0],
    ]
    .concat();
    let mut chunk = b"IHDR".to_vec();
    chunk.extend_from_slice(&fields);
    header.extend_from_slice(&fields);
    header.extend_from_slice(&crc32(&chunk).to_be_bytes());
    assert!(matches!(
        decode(ImageFormat::Png, &header),
        Err(ImageError::TooLarge {
            width: 100_000,
            height: 100_000
        })
    ));
}

#[test]
fn decodes_jpeg_color_models_and_progressive() -> Result<(), Box<dyn Error>> {
    for (bytes, expected) in [
        (
            include_bytes!("../../../../tests/fixtures/jpeg/rgb.jpg").as_slice(),
            RED,
        ),
        (
            include_bytes!("../../../../tests/fixtures/jpeg/progressive.jpg").as_slice(),
            RED,
        ),
        (
            include_bytes!("../../../../tests/fixtures/jpeg/gray.jpg").as_slice(),
            [120, 120, 120, 255],
        ),
        (
            include_bytes!("../../../../tests/fixtures/jpeg/cmyk.jpg").as_slice(),
            [255, 0, 0, 255],
        ),
    ] {
        assert_solid(&decode(ImageFormat::Jpeg, bytes)?, (16, 12), expected, 3);
    }
    Ok(())
}

#[test]
fn rejects_invalid_and_oversized_jpeg() {
    let original = include_bytes!("../../../../tests/fixtures/jpeg/rgb.jpg");
    assert_invalid(ImageFormat::Jpeg, b"broken JPEG");
    let (truncated, _) = original.split_at(original.len() / 2);
    assert!(decode(ImageFormat::Jpeg, truncated).is_err());
    for (width, height) in [(8193_u16, 12_u16), (8192, 8192)] {
        let mut bytes = original.to_vec();
        let offset = bytes.windows(2).position(|pair| pair == [0xff, 0xc0]);
        assert!(offset.is_some());
        if let Some(offset) = offset
            && let Some(fields) = bytes.get_mut(offset + 5..offset + 9)
        {
            fields.copy_from_slice(&[height.to_be_bytes(), width.to_be_bytes()].concat());
        }
        assert!(matches!(
            decode(ImageFormat::Jpeg, &bytes),
            Err(ImageError::TooLarge { .. })
        ));
    }
}

#[test]
fn decodes_first_gif_frame_and_counts_frames() -> Result<(), Box<dyn Error>> {
    let bytes = include_bytes!("../../../../tests/fixtures/images/animated.gif");
    let image = decode(ImageFormat::Gif, bytes)?;
    assert_solid(&image, (16, 12), FIXTURE_RED, 0);
    assert_eq!(image.notes, ["2 frames, first frame shown"]);
    Ok(())
}

#[test]
fn rejects_invalid_and_oversized_gif() {
    let original = include_bytes!("../../../../tests/fixtures/images/animated.gif");
    assert_invalid(ImageFormat::Gif, b"GIF89a broken");
    let (truncated, _) = original.split_at(40);
    assert_invalid(ImageFormat::Gif, truncated);
    // The logical screen size follows the signature, little-endian.
    let mut huge = original.to_vec();
    if let Some(fields) = huge.get_mut(6..10) {
        fields.copy_from_slice(&[0xff, 0xff, 0x10, 0x00]);
    }
    assert!(matches!(
        decode(ImageFormat::Gif, &huge),
        Err(ImageError::TooLarge {
            width: 65_535,
            height: 16
        })
    ));
}

#[test]
fn decodes_lossy_lossless_and_animated_webp() -> Result<(), Box<dyn Error>> {
    let lossy = decode(
        ImageFormat::WebP,
        include_bytes!("../../../../tests/fixtures/images/lossy.webp"),
    )?;
    assert_solid(&lossy, (16, 12), FIXTURE_RED, 8);
    let lossless = decode(
        ImageFormat::WebP,
        include_bytes!("../../../../tests/fixtures/images/lossless.webp"),
    )?;
    assert_solid(&lossless, (16, 12), FIXTURE_RED, 0);
    assert_eq!(lossless.notes, Vec::<String>::new());
    let animated = decode(
        ImageFormat::WebP,
        include_bytes!("../../../../tests/fixtures/images/animated.webp"),
    )?;
    assert_solid(&animated, (16, 12), FIXTURE_RED, 0);
    assert_eq!(animated.notes, ["2 frames, first frame shown"]);
    Ok(())
}

#[test]
fn rejects_invalid_and_oversized_webp() {
    let original = include_bytes!("../../../../tests/fixtures/images/animated.webp");
    assert_invalid(ImageFormat::WebP, b"RIFF\x04\x00\x00\x00WEBP");
    let lossless = include_bytes!("../../../../tests/fixtures/images/lossless.webp");
    let (truncated, _) = lossless.split_at(lossless.len() - 6);
    assert!(decode(ImageFormat::WebP, truncated).is_err());
    // The VP8X chunk stores canvas width − 1 and height − 1 in 24 bits each.
    let mut huge = original.to_vec();
    if let Some(fields) = huge.get_mut(24..30) {
        fields.copy_from_slice(&[0xff, 0x3f, 0x00, 0xff, 0x3f, 0x00]);
    }
    let r = decode(ImageFormat::WebP, &huge);
    assert!(
        matches!(
            r,
            Err(ImageError::TooLarge {
                width: 16_384,
                height: 16_384
            })
        ),
        "{r:?}"
    );
}

#[test]
fn decodes_bmp_and_rejects_invalid_or_oversized() -> Result<(), Box<dyn Error>> {
    let original = include_bytes!("../../../../tests/fixtures/images/rgb24.bmp");
    assert_solid(
        &decode(ImageFormat::Bmp, original)?,
        (16, 12),
        FIXTURE_RED,
        0,
    );
    assert_invalid(ImageFormat::Bmp, b"BM broken");
    let (truncated, _) = original.split_at(80);
    assert!(decode(ImageFormat::Bmp, truncated).is_err());
    // BITMAPINFOHEADER width and height, little-endian.
    let mut huge = original.to_vec();
    if let Some(fields) = huge.get_mut(18..26) {
        fields.copy_from_slice(&[0x00, 0x40, 0, 0, 0x00, 0x40, 0, 0]);
    }
    assert!(matches!(
        decode(ImageFormat::Bmp, &huge),
        Err(ImageError::TooLarge {
            width: 16_384,
            height: 16_384
        })
    ));
    Ok(())
}

fn ico(sizes: &[(u32, [u8; 4])]) -> Result<Vec<u8>, Box<dyn Error>> {
    let pngs = sizes
        .iter()
        .map(|&(side, color)| {
            let pixels = color.repeat((side * side) as usize);
            (side, png(side, side, png::ColorType::Rgba, &pixels))
        })
        .collect::<Vec<_>>();
    let frames = pngs
        .iter()
        .map(|(side, bytes)| {
            image::codecs::ico::IcoFrame::with_encoded(
                bytes.as_slice(),
                *side,
                *side,
                image::ExtendedColorType::Rgba8,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut bytes = Vec::new();
    image::codecs::ico::IcoEncoder::new(&mut bytes).encode_images(&frames)?;
    Ok(bytes)
}

#[test]
fn decodes_the_largest_icon() -> Result<(), Box<dyn Error>> {
    let bytes = ico(&[(16, RED), (48, BLUE), (32, RED)])?;
    assert_eq!(ImageFormat::from_signature(&bytes), Some(ImageFormat::Ico));
    let image = decode(ImageFormat::Ico, &bytes)?;
    assert_solid(&image, (48, 48), BLUE, 0);
    assert_eq!(image.notes, ["3 images in the file, largest shown"]);
    assert_invalid(ImageFormat::Ico, b"\x00\x00\x01\x00\x01\x00broken");
    Ok(())
}

#[test]
fn rasterizes_svg_and_scales_down_large_drawings() -> Result<(), Box<dyn Error>> {
    let svg = br##"<?xml version="1.0"?>
<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10">
  <rect width="20" height="10" fill="#f0140a"/>
</svg>"##;
    let image = decode(ImageFormat::Svg, svg)?;
    assert_solid(&image, (20, 10), RED, 0);
    assert_eq!(image.notes, Vec::<String>::new());

    let large = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10000" height="5000">
  <rect width="10000" height="5000" fill="#0a14f0"/><text>label</text>
</svg>"##;
    let image = decode(ImageFormat::Svg, large)?;
    assert_solid(&image, (2048, 1024), BLUE, 0);
    assert_eq!(
        image.notes,
        [
            "drawn scaled down from 10000×5000 px",
            "text is not drawn; use Source to read it"
        ]
    );
    Ok(())
}

#[test]
fn rejects_invalid_svg() {
    assert_invalid(ImageFormat::Svg, b"<svg");
    assert_invalid(ImageFormat::Svg, b"<html><body/></html>");
    assert_invalid(
        ImageFormat::Svg,
        b"<svg xmlns=\"http://www.w3.org/2000/svg\">\xff</svg>",
    );
}

#[test]
fn rejects_svg_with_too_many_expanded_elements() {
    // Each group uses the previous one twice, doubling the drawn elements
    // per level: a "billion laughs" built from <use>.
    let mut svg = String::from(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><defs><rect id="g0" width="1" height="1"/>"#,
    );
    for level in 1..=30 {
        let previous = level - 1;
        let _ = write!(
            svg,
            r##"<g id="g{level}"><use xlink:href="#g{previous}"/><use href="#g{previous}"/></g>"##
        );
    }
    svg.push_str(r##"</defs><use href="#g30"/></svg>"##);
    assert!(matches!(
        decode(ImageFormat::Svg, svg.as_bytes()),
        Err(ImageError::TooComplex)
    ));

    let deep = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg">{}{}</svg>"#,
        "<g>".repeat(300),
        "</g>".repeat(300)
    );
    assert!(matches!(
        decode(ImageFormat::Svg, deep.as_bytes()),
        Err(ImageError::TooComplex)
    ));

    // The converter would expand a reference cycle to a million nodes.
    let cycle = br##"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1">
  <g id="a"><use href="#b"/></g><g id="b"><use href="#a"/></g></svg>"##;
    assert!(matches!(
        decode(ImageFormat::Svg, cycle),
        Err(ImageError::TooComplex)
    ));
}

#[test]
fn svg_loads_no_external_resources() -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let origin = format!("http://{}", listener.local_addr()?);
    let png = png(1, 1, png::ColorType::Rgba, &[0, 255, 0, 255]);
    let data_url = format!("data:image/png;base64,{}", base64(&png));
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="4" height="4">
  <style>@import url("{origin}/style.css"); @font-face {{ font-family: x; src: url("{origin}/font.woff"); }}</style>
  <script>fetch("{origin}/script")</script>
  <image href="{origin}/image.png" width="4" height="4"/>
  <image xlink:href="/etc/hosts" width="4" height="4"/>
  <image href="{data_url}" width="4" height="4"/>
  <use href="{origin}/sprite.svg#icon"/>
  <rect width="4" height="4" fill="url({origin}/paint.svg#p)"/>
</svg>"#
    );
    let image = decode(ImageFormat::Svg, svg.as_bytes())?;
    assert_eq!((image.width, image.height), (4, 4));
    assert!(
        image
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel[1] != 255),
        "an <image> was drawn"
    );
    assert_eq!(
        image.notes,
        ["embedded images and foreign content are not loaded"]
    );
    match listener.accept() {
        Err(error) if error.kind() == ErrorKind::WouldBlock => Ok(()),
        other => Err(format!("the SVG made a connection: {other:?}").into()),
    }
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for chunk in bytes.chunks(3) {
        let block = chunk
            .iter()
            .enumerate()
            .fold(0_u32, |block, (index, &byte)| {
                block | u32::from(byte) << (16 - 8 * index)
            });
        for index in 0..4 {
            if index <= chunk.len() {
                let sextet = (block >> (18 - 6 * index)) & 0x3f;
                text.push(char::from(*ALPHABET.get(sextet as usize).unwrap_or(&b'A')));
            } else {
                text.push('=');
            }
        }
    }
    text
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0_u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}
