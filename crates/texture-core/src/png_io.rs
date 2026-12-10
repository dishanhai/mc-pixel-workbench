use std::io::Cursor;

use png::{BitDepth, ColorType, Decoder, Encoder, Transformations};

use crate::{Error, Rect, Result, Snapshot};

pub(crate) const MAX_PNG_BYTES: u64 = 16 * 1024 * 1024;
const MAX_EDGE: u32 = 8192;
const MAX_PIXELS: u64 = 1024 * 1024;
const MAGIC: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Format {
    color: ColorType,
    // Byte-for-byte safe, pre-IDAT chunks from editable sources.
    metadata: Vec<u8>,
}

impl Format {
    pub(crate) fn has_alpha(&self) -> bool {
        self.color == ColorType::Rgba
    }
}

pub(crate) struct Decoded {
    pub width: u32,
    pub height: u32,
    pub source_bit_depth: u8,
    pub exact_rgb8: bool,
    pub rgba: Vec<u8>,
    pub format: Option<Format>,
    pub read_only_reason: Option<String>,
}

fn png_error(error: impl std::fmt::Display) -> Error {
    Error::InvalidPng(format!("Invalid PNG: {error}"))
}

pub(crate) fn rgba_len(width: u32, height: u32) -> Result<usize> {
    let pixels = u64::from(width) * u64::from(height);
    if width == 0 || height == 0 || width > MAX_EDGE || height > MAX_EDGE || pixels > MAX_PIXELS {
        return Err(Error::Limit(format!(
            "Texture is {width}x{height}; this version supports up to {MAX_EDGE}px on either axis and {MAX_PIXELS} pixels."
        )));
    }
    Ok(pixels as usize * 4)
}

fn scan_chunks(bytes: &[u8]) -> Result<Option<Vec<u8>>> {
    if !bytes.starts_with(&MAGIC) {
        return Err(png_error("missing signature"));
    }
    let mut index = MAGIC.len();
    let mut metadata = Vec::new();
    let mut writable = true;
    let mut seen_data = false;
    while let Some(header) = bytes.get(index..index + 8) {
        let len = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        let end = index
            .checked_add(12)
            .and_then(|i| i.checked_add(len))
            .filter(|i| *i <= bytes.len())
            .ok_or_else(|| png_error("truncated chunk"))?;
        match &header[4..8] {
            b"IHDR" => {}
            b"IDAT" => seen_data = true,
            b"IEND" if end == bytes.len() && len == 0 && seen_data => {
                return Ok(writable.then_some(metadata));
            }
            b"IEND" => return Err(png_error("invalid IEND or trailing data")),
            b"acTL" | b"fcTL" | b"fdAT" => {
                return Err(png_error(
                    "APNG is not supported for editing; use Minecraft PNG sheets and .png.mcmeta.",
                ));
            }
            b"cHRM" | b"gAMA" | b"sRGB" | b"pHYs" if !seen_data => {
                metadata.extend_from_slice(&bytes[index..end]);
            }
            _ => writable = false,
        }
        index = end;
    }
    Err(png_error("missing IEND"))
}

pub(crate) fn decode(bytes: &[u8]) -> Result<Decoded> {
    let metadata = scan_chunks(bytes)?;
    let mut decoder = Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(Transformations::EXPAND | Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(png_error)?;
    let info = reader.info();
    let width = info.width;
    let height = info.height;
    let len = rgba_len(width, height)?;
    let color = info.color_type;
    let source_bit_depth = info.bit_depth as u8;
    let exact_rgb8 =
        info.bit_depth == BitDepth::Eight && matches!(color, ColorType::Rgb | ColorType::Rgba);
    let format = metadata
        .filter(|_| exact_rgb8 && !info.interlaced)
        .map(|metadata| Format { color, metadata });

    let mut decoded = vec![
        0;
        reader
            .output_buffer_size()
            .ok_or_else(|| png_error("buffer size"))?
    ];
    let output = reader.next_frame(&mut decoded).map_err(png_error)?;
    reader.finish().map_err(png_error)?;
    let data = &decoded[..output.buffer_size()];
    let rgba = match output.color_type {
        ColorType::Rgba => data.to_vec(),
        ColorType::Rgb => data
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        ColorType::Grayscale => data.iter().flat_map(|v| [*v, *v, *v, 255]).collect(),
        ColorType::GrayscaleAlpha => data
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        ColorType::Indexed => return Err(png_error("unexpanded palette")),
    };
    if rgba.len() != len {
        return Err(png_error("unexpected decoded length"));
    }
    let read_only_reason = format.is_none().then(|| {
        "Only non-interlaced RGB/RGBA PNGs with 8-bit channels and supported metadata can be saved without losing information."
            .to_owned()
    });
    Ok(Decoded {
        width,
        height,
        source_bit_depth,
        exact_rgb8,
        rgba,
        format,
        read_only_reason,
    })
}

pub(crate) fn encode_saved(snapshot: &Snapshot, format: &Format) -> Result<Vec<u8>> {
    encode(
        snapshot.width,
        snapshot.height,
        &snapshot.rgba,
        format.color,
        &format.metadata,
    )
}

pub(crate) fn encode_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    encode(width, height, rgba, ColorType::Rgba, &[])
}

pub(crate) fn encode_preserving(
    width: u32,
    height: u32,
    rgba: &[u8],
    format: &Format,
) -> Result<Vec<u8>> {
    encode(width, height, rgba, format.color, &format.metadata)
}

fn encode(
    width: u32,
    height: u32,
    rgba: &[u8],
    color: ColorType,
    metadata: &[u8],
) -> Result<Vec<u8>> {
    if rgba.len() != rgba_len(width, height)? {
        return Err(Error::InvalidEdit(
            "RGBA buffer length doesn't match texture size.".into(),
        ));
    }
    let mut bytes = Vec::new();
    {
        let mut encoder = Encoder::new(&mut bytes, width, height);
        encoder.set_color(color);
        encoder.set_depth(BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(png_error)?;
        if color == ColorType::Rgb {
            let rgb: Vec<u8> = rgba
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| p[..3].iter().copied())
                .collect();
            writer.write_image_data(&rgb).map_err(png_error)?;
        } else {
            writer.write_image_data(rgba).map_err(png_error)?;
        }
        writer.finish().map_err(png_error)?;
    }
    if !metadata.is_empty() {
        // Signature (8) plus IHDR (13 byte payload, 12 byte framing).
        bytes.splice(33..33, metadata.iter().copied());
    }
    Ok(bytes)
}

/// Encodes a preview of the sheet (including its invisible RGB), not a saved game asset.
pub fn snapshot_png(snapshot: &Snapshot) -> Result<Vec<u8>> {
    encode(
        snapshot.width,
        snapshot.height,
        &snapshot.rgba,
        ColorType::Rgba,
        &[],
    )
}

/// Encodes a crop at one original texel per output pixel.
pub fn png_region(snapshot: &Snapshot, roi: Rect) -> Result<Vec<u8>> {
    if snapshot.rgba.len() != rgba_len(snapshot.width, snapshot.height)?
        || roi.width == 0
        || roi.height == 0
        || roi
            .x
            .checked_add(roi.width)
            .is_none_or(|end| end > snapshot.width)
        || roi
            .y
            .checked_add(roi.height)
            .is_none_or(|end| end > snapshot.height)
    {
        return Err(Error::InvalidEdit(
            "PNG crop lies outside the texture.".into(),
        ));
    }
    let mut rgba = Vec::with_capacity(rgba_len(roi.width, roi.height)?);
    for y in roi.y..roi.y + roi.height {
        let start = ((y * snapshot.width + roi.x) * 4) as usize;
        rgba.extend_from_slice(&snapshot.rgba[start..start + roi.width as usize * 4]);
    }
    encode(roi.width, roi.height, &rgba, ColorType::Rgba, &[])
}
