// SPDX-License-Identifier: MIT
// Local album artwork only. No path, URL, credentials or original EXIF bytes
// are sent to the panel; it receives a bounded, re-encoded JPEG data URI.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{DynamicImage, ImageFormat, ImageReader, Limits, codecs::jpeg::JpegEncoder};
use serde::{Deserialize, Serialize};
use std::io::Cursor;

pub const MAX_SOURCE: u64 = 8 * 1024 * 1024;
pub const MAX_READ_TOTAL: u64 = 256 * 1024 * 1024;
pub const MAX_CACHE: usize = 8 * 1024 * 1024;
const MAX_ART: usize = 8192;
const MAX_THUMB: usize = 1536;
const PREFIX: &str = "data:image/jpeg;base64,";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Cover {
    pub path: String,
    pub len: u64,
    pub written: u64,
    pub art: String,
    pub thumb: String,
}
impl Cover {
    pub fn bytes(&self) -> usize {
        self.path.len() + self.art.len() + self.thumb.len() + 128
    }
    pub fn matches(&self, path: &str, len: u64, written: u64) -> bool {
        self.path == path && self.len == len && self.written == written && self.valid()
    }
    pub fn valid(&self) -> bool {
        self.len > 0
            && self.len <= MAX_SOURCE
            && crate::library::valid_relative(&self.path)
            && valid_uri(&self.art, MAX_ART, 192)
            && valid_uri(&self.thumb, MAX_THUMB, 64)
    }
}
fn valid_uri(uri: &str, max: usize, dim: u32) -> bool {
    let Some(payload) = uri.strip_prefix(PREFIX) else {
        return false;
    };
    if payload.len() > max.div_ceil(3) * 4 {
        return false;
    }
    STANDARD.decode(payload).is_ok_and(|bytes| {
        bytes.len() <= max
            && bytes.starts_with(&[0xff, 0xd8, 0xff])
            && bytes.ends_with(&[0xff, 0xd9])
            && ImageReader::with_format(Cursor::new(&bytes), ImageFormat::Jpeg)
                .into_dimensions()
                .is_ok_and(|(w, h)| w > 0 && h > 0 && w <= dim && h <= dim)
    })
}
pub fn rank(name: &str) -> Option<u8> {
    let (stem, ext) = name.rsplit_once('.')?;
    if !ext.eq_ignore_ascii_case("jpg") && !ext.eq_ignore_ascii_case("jpeg") {
        return None;
    }
    let stem = stem.to_lowercase();
    Some(match stem.as_str() {
        "cover" => 0,
        "folder" => 1,
        "front" => 2,
        "album" | "albumart" => 3,
        "back" | "rear" | "booklet" | "inlay" | "disc" | "cd" => return None,
        _ => 4,
    })
}
fn thumbnail(image: &DynamicImage, size: u32, max: usize) -> Option<String> {
    for dim in [size, size * 3 / 4, size / 2] {
        let small = image.thumbnail(dim, dim).to_rgb8();
        for quality in [75, 55, 35, 20] {
            let mut out = Vec::new();
            if JpegEncoder::new_with_quality(&mut out, quality)
                .encode_image(&small)
                .is_ok()
                && out.len() <= max
            {
                return Some(format!("{PREFIX}{}", STANDARD.encode(out)));
            }
        }
    }
    None
}
pub fn encode(path: String, len: u64, written: u64, bytes: &[u8]) -> Option<Cover> {
    if bytes.len() as u64 != len
        || len == 0
        || len > MAX_SOURCE
        || !bytes.starts_with(&[0xff, 0xd8, 0xff])
    {
        return None;
    }
    // Header check before allocating decoded pixels; one image at a time.
    let (w, h) = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Jpeg)
        .into_dimensions()
        .ok()?;
    if w == 0 || h == 0 || w > 4096 || h > 4096 || u64::from(w) * u64::from(h) > 10_000_000 {
        return None;
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Jpeg);
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(48 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let art = thumbnail(&image, 192, MAX_ART)?;
    let thumb = thumbnail(&image, 64, MAX_THUMB)?;
    Some(Cover {
        path,
        len,
        written,
        art,
        thumb,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranking_and_bounded_reencoding() {
        assert_eq!(rank("COVER.JPEG"), Some(0));
        assert_eq!(rank("Folder.jpg"), Some(1));
        assert_eq!(rank("front.JpG"), Some(2));
        assert_eq!(rank("picture.jpeg"), Some(4));
        assert_eq!(rank("back.jpg"), None);
        assert_eq!(rank("cover.png"), None);
        let mut bytes = Vec::new();
        JpegEncoder::new(&mut bytes)
            .encode_image(&image::RgbImage::from_pixel(
                350,
                200,
                image::Rgb([17, 90, 210]),
            ))
            .unwrap();
        let cover = encode("album/COVER.JPEG".into(), bytes.len() as u64, 42, &bytes).unwrap();
        assert!(cover.valid());
        assert!(cover.matches("album/COVER.JPEG", bytes.len() as u64, 42));
        assert!(!cover.matches("album/COVER.JPEG", bytes.len() as u64, 43));
        assert!(encode("album/bad.jpg".into(), 5, 0, b"not!!").is_none());
        for (src, limit) in [(&cover.art, 192), (&cover.thumb, 64)] {
            let data = STANDARD.decode(src.strip_prefix(PREFIX).unwrap()).unwrap();
            let decoded = image::load_from_memory_with_format(&data, ImageFormat::Jpeg).unwrap();
            assert!(decoded.width() <= limit && decoded.height() <= limit);
        }
    }
}
