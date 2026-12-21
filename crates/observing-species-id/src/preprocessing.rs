//! Image preprocessing for BioCLIP inference
//!
//! Follows the CLIP preprocessing BioCLIP was trained with, so the model sees
//! undistorted shapes:
//! - Take a square region of the image as displayed (after EXIF orientation):
//!   the requested crop widened to a square, or the centered square of the
//!   whole image (CLIP's resize + center crop)
//! - Resize that square to 224x224 (bicubic)
//! - Convert to RGB float32 in [0, 1] and normalize with CLIP mean/std
//! - NCHW tensor layout
//!
//! Photos arrive at full resolution (a 48MP JPEG decodes to ~146 MB), so the
//! full-size image is never copied: the square is mapped back into the
//! stored, unrotated pixels, resized from a borrowed view, and only the
//! 224x224 result is rotated into display orientation.

use crate::error::{Result, SpeciesIdError};
use crate::types::CropBox;
use image::imageops::{self, FilterType};
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageReader, RgbImage};
use ndarray::Array4;
use std::io::Cursor;

/// CLIP normalization constants
const MEAN: [f32; 3] = [0.48145466, 0.4578275, 0.40821073];
const STD: [f32; 3] = [0.26862954, 0.261_302_6, 0.275_777_1];

const INPUT_SIZE: u32 = 224;

/// Decode an image from bytes and preprocess it for BioCLIP inference,
/// optionally restricted to `crop` (which the caller has validated with
/// [`CropBox::validate`]).
///
/// Returns an NCHW tensor of shape `[1, 3, 224, 224]`.
pub fn preprocess_image(bytes: &[u8], crop: Option<&CropBox>) -> Result<Array4<f32>> {
    let rgb = square_input(bytes, crop)?;

    let mut tensor = Array4::<f32>::zeros((1, 3, INPUT_SIZE as usize, INPUT_SIZE as usize));

    for y in 0..INPUT_SIZE as usize {
        for x in 0..INPUT_SIZE as usize {
            let pixel = rgb.get_pixel(x as u32, y as u32);
            for c in 0..3 {
                let val = pixel[c] as f32 / 255.0;
                tensor[[0, c, y, x]] = (val - MEAN[c]) / STD[c];
            }
        }
    }

    Ok(tensor)
}

/// The 224x224 RGB square the model sees, in display orientation.
fn square_input(bytes: &[u8], crop: Option<&CropBox>) -> Result<RgbImage> {
    let (img, orientation) = decode(bytes)?;
    // `into_rgb8` moves the buffer for 8-bit RGB (every JPEG) and converts
    // other layouts once, dropping the original.
    let raw = img.into_rgb8();
    let (raw_w, raw_h) = raw.dimensions();

    // Crop coordinates are measured on the displayed image, whose axes are
    // swapped when the orientation rotates by 90 or 270 degrees.
    let (disp_w, disp_h) = if swaps_axes(orientation) {
        (raw_h, raw_w)
    } else {
        (raw_w, raw_h)
    };
    let (x, y, side) = square_region(disp_w, disp_h, crop);
    let (rx, ry) = display_square_to_raw(orientation, raw_w, raw_h, x, y, side);

    let view = imageops::crop_imm(&raw, rx, ry, side, side);
    let resized = imageops::resize(&*view, INPUT_SIZE, INPUT_SIZE, FilterType::CatmullRom);
    drop(raw);

    let mut square = DynamicImage::ImageRgb8(resized);
    square.apply_orientation(orientation);
    Ok(square.into_rgb8())
}

/// Decode the image as stored, along with its EXIF orientation.
fn decode(bytes: &[u8]) -> Result<(DynamicImage, Orientation)> {
    let image_err =
        |e: image::ImageError| SpeciesIdError::Image(format!("Failed to decode image: {}", e));
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| SpeciesIdError::Image(format!("Failed to read image: {}", e)))?
        .into_decoder()
        .map_err(image_err)?;
    let orientation = decoder.orientation().map_err(image_err)?;
    let img = DynamicImage::from_decoder(decoder).map_err(image_err)?;
    Ok((img, orientation))
}

/// Whether displaying an image with `orientation` swaps its width and height.
fn swaps_axes(orientation: Orientation) -> bool {
    matches!(
        orientation,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    )
}

/// Map the top-left corner of a `side`-pixel square at `(x, y)` in the
/// displayed image to the top-left corner of the same square in the stored
/// `raw_w` x `raw_h` pixels.
///
/// The inverse of [`DynamicImage::apply_orientation`], applied to the
/// square's far corner where an axis is reversed. Rotations and flips map
/// squares to squares, so the side is unchanged.
fn display_square_to_raw(
    orientation: Orientation,
    raw_w: u32,
    raw_h: u32,
    x: u32,
    y: u32,
    side: u32,
) -> (u32, u32) {
    // Start of the square along an axis that the orientation reverses.
    let flip = |pos: u32, extent: u32| extent - pos - side;
    match orientation {
        Orientation::NoTransforms => (x, y),
        Orientation::Rotate180 => (flip(x, raw_w), flip(y, raw_h)),
        Orientation::FlipHorizontal => (flip(x, raw_w), y),
        Orientation::FlipVertical => (x, flip(y, raw_h)),
        // Displayed (u, v) came from stored (v, raw_h - u).
        Orientation::Rotate90 => (y, flip(x, raw_h)),
        // Displayed (u, v) came from stored (raw_w - v, u).
        Orientation::Rotate270 => (flip(y, raw_w), x),
        // A transpose: displayed (u, v) came from stored (v, u).
        Orientation::Rotate90FlipH => (y, x),
        // Displayed (u, v) came from stored (raw_w - v, raw_h - u).
        Orientation::Rotate270FlipH => (flip(y, raw_w), flip(x, raw_h)),
    }
}

/// The square region `(x, y, side)` in pixels to feed the model.
///
/// Without a crop this is the centered square of the image. With a crop, the
/// box is widened along its shorter side to a square around its center, so
/// the subject keeps its proportions and gains surrounding context instead
/// of being stretched or trimmed. The square is capped at the image's shorter
/// dimension and shifted to stay inside the image.
fn square_region(width: u32, height: u32, crop: Option<&CropBox>) -> (u32, u32, u32) {
    let (w, h) = (width as f64, height as f64);
    let (left, top, right, bottom) = match crop {
        Some(c) => (
            (c.x * w).clamp(0.0, w),
            (c.y * h).clamp(0.0, h),
            ((c.x + c.width) * w).clamp(0.0, w),
            ((c.y + c.height) * h).clamp(0.0, h),
        ),
        None => (0.0, 0.0, w, h),
    };
    let short_side = width.min(height).max(1);
    let box_side = (right - left).max(bottom - top).round() as u32;
    let side = box_side.clamp(1, short_side);

    let half = side as f64 / 2.0;
    let place = |center: f64, extent: u32| -> u32 {
        let max_start = extent.saturating_sub(side) as f64;
        (center - half).round().clamp(0.0, max_start) as u32
    };
    (
        place((left + right) / 2.0, width),
        place((top + bottom) / 2.0, height),
        side,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32, color: [u8; 3]) -> Vec<u8> {
        let mut buf = Vec::new();
        let img = image::RgbImage::from_pixel(width, height, image::Rgb(color));
        img.write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        buf
    }

    fn crop(x: f64, y: f64, width: f64, height: f64) -> CropBox {
        CropBox {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn test_preprocess_creates_correct_shape() {
        let tensor = preprocess_image(&png(2, 2, [255, 0, 0]), None).unwrap();
        assert_eq!(tensor.shape(), &[1, 3, 224, 224]);
    }

    #[test]
    fn test_preprocess_normalizes_values() {
        let tensor = preprocess_image(&png(4, 4, [255, 255, 255]), None).unwrap();

        // For pure white (1.0), normalized value = (1.0 - mean) / std
        let expected_r = (1.0 - MEAN[0]) / STD[0];
        let actual = tensor[[0, 0, 0, 0]];
        assert!((actual - expected_r).abs() < 0.01);
    }

    #[test]
    fn crop_selects_only_the_boxed_pixels() {
        // Left half black, right half white; cropping the right half should
        // give an all-white tensor.
        let mut img = image::RgbImage::from_pixel(200, 100, image::Rgb([0, 0, 0]));
        for x in 100..200 {
            for y in 0..100 {
                img.put_pixel(x, y, image::Rgb([255, 255, 255]));
            }
        }
        let mut buf = Vec::new();
        img.write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();

        let tensor = preprocess_image(&buf, Some(&crop(0.5, 0.0, 0.5, 1.0))).unwrap();
        let white_r = (1.0 - MEAN[0]) / STD[0];
        assert!(tensor
            .index_axis(ndarray::Axis(1), 0)
            .iter()
            .all(|v| (v - white_r).abs() < 0.01));
    }

    #[test]
    fn whole_image_uses_centered_square() {
        assert_eq!(square_region(400, 300, None), (50, 0, 300));
        assert_eq!(square_region(300, 400, None), (0, 50, 300));
        assert_eq!(square_region(256, 256, None), (0, 0, 256));
    }

    #[test]
    fn crop_widens_to_square_around_its_center() {
        // A 100x40 box centered at (250, 200) becomes 100x100 there.
        let c = crop(0.5, 0.45, 0.25, 0.1);
        assert_eq!(square_region(400, 400, Some(&c)), (200, 150, 100));
    }

    #[test]
    fn crop_square_shifts_to_stay_inside_image() {
        // A tall sliver at the right edge: the square slides left.
        let c = crop(0.95, 0.0, 0.05, 0.5);
        assert_eq!(square_region(400, 400, Some(&c)), (200, 0, 200));
    }

    #[test]
    fn crop_square_is_capped_at_short_side() {
        // The full width of a landscape image can't fit as a square.
        let c = crop(0.0, 0.0, 1.0, 1.0);
        assert_eq!(square_region(400, 300, Some(&c)), (50, 0, 300));
    }

    #[test]
    fn crop_in_corner_is_clamped_on_both_axes() {
        // A 40x30 box in the bottom-right corner widens to 40x40, which
        // has to slide up to stay inside the image.
        let c = crop(0.9, 0.9, 0.1, 0.1);
        assert_eq!(square_region(400, 300, Some(&c)), (360, 260, 40));
    }

    #[test]
    fn whole_image_is_trimmed_not_squashed() {
        // Three vertical bands; only the middle (green) square should reach
        // the model. Squashing would let red and blue in at the edges.
        let mut img = image::RgbImage::new(300, 100);
        for (x, _, p) in img.enumerate_pixels_mut() {
            *p = image::Rgb(match x {
                0..100 => [255, 0, 0],
                100..200 => [0, 255, 0],
                _ => [0, 0, 255],
            });
        }
        let mut buf = Vec::new();
        img.write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();

        let rgb = square_input(&buf, None).unwrap();
        assert!(rgb.pixels().all(|p| p.0 == [0, 255, 0]));
    }

    /// Splice an EXIF APP1 segment holding only an Orientation tag into a
    /// JPEG, right after its start-of-image marker.
    fn with_exif_orientation(jpeg: &[u8], orientation: u8) -> Vec<u8> {
        assert_eq!(&jpeg[..2], [0xFF, 0xD8]);
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"MM\x00\x2A"); // big-endian TIFF header
        tiff.extend_from_slice(&8u32.to_be_bytes()); // first IFD offset
        tiff.extend_from_slice(&1u16.to_be_bytes()); // one entry
        tiff.extend_from_slice(&0x0112u16.to_be_bytes()); // Orientation
        tiff.extend_from_slice(&3u16.to_be_bytes()); // SHORT
        tiff.extend_from_slice(&1u32.to_be_bytes()); // count
        tiff.extend_from_slice(&[0, orientation, 0, 0]); // value, padded
        tiff.extend_from_slice(&0u32.to_be_bytes()); // no next IFD

        let payload_len = 2 + 6 + tiff.len();
        let mut out = jpeg[..2].to_vec();
        out.extend_from_slice(&[0xFF, 0xE1]);
        out.extend_from_slice(&(payload_len as u16).to_be_bytes());
        out.extend_from_slice(b"Exif\x00\x00");
        out.extend_from_slice(&tiff);
        out.extend_from_slice(&jpeg[2..]);
        out
    }

    /// The straightforward pipeline the memory-saving one must match: rotate
    /// the whole image into display orientation, then crop and resize.
    fn reference_square_input(
        raw: &RgbImage,
        orientation: Orientation,
        c: Option<&CropBox>,
    ) -> RgbImage {
        let mut displayed = DynamicImage::ImageRgb8(raw.clone());
        displayed.apply_orientation(orientation);
        let displayed = displayed.into_rgb8();
        let (x, y, side) = square_region(displayed.width(), displayed.height(), c);
        let view = imageops::crop_imm(&displayed, x, y, side, side);
        imageops::resize(&*view, INPUT_SIZE, INPUT_SIZE, FilterType::CatmullRom)
    }

    #[test]
    fn every_exif_orientation_matches_rotating_first() {
        // A non-square image with a distinct color in each quadrant, so a
        // wrong rotation, flip or axis swap changes which colors the
        // square contains.
        let (w, h) = (96, 64);
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb(match (x < w / 2, y < h / 2) {
                (true, true) => [220, 30, 30],
                (false, true) => [30, 220, 30],
                (true, false) => [30, 30, 220],
                (false, false) => [220, 220, 30],
            })
        });
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 100)
            .encode_image(&img)
            .unwrap();
        // Compare against the decoded pixels, not `img`, so JPEG loss
        // affects both sides equally.
        let raw = image::load_from_memory(&jpeg).unwrap().into_rgb8();

        let crops = [
            None,
            Some(crop(0.0, 0.0, 0.3, 0.3)),
            Some(crop(0.6, 0.1, 0.35, 0.2)),
            Some(crop(0.05, 0.7, 0.1, 0.25)),
        ];
        for value in 1..=8u8 {
            let orientation = Orientation::from_exif(value).unwrap();
            let bytes = with_exif_orientation(&jpeg, value);
            for c in &crops {
                let actual = square_input(&bytes, c.as_ref()).unwrap();
                let expected = reference_square_input(&raw, orientation, c.as_ref());
                let max_diff = actual
                    .pixels()
                    .zip(expected.pixels())
                    .flat_map(|(a, e)| (0..3).map(move |i| a[i].abs_diff(e[i])))
                    .max()
                    .unwrap();
                // Resizing before rotating changes only float rounding.
                assert!(
                    max_diff <= 2,
                    "orientation {value}, crop {c:?}: max channel diff {max_diff}"
                );
            }
        }
    }

    #[test]
    fn tiny_crop_still_yields_a_pixel() {
        let c = crop(0.5, 0.5, 1e-9, 1e-9);
        let (_, _, side) = square_region(400, 300, Some(&c));
        assert_eq!(side, 1);
    }
}
