//! Image preprocessing for BioCLIP inference
//!
//! Follows the CLIP preprocessing BioCLIP was trained with, so the model sees
//! undistorted shapes:
//! - Apply the EXIF orientation, so pixels match what the user saw
//! - Take a square region: the requested crop widened to a square, or the
//!   centered square of the whole image (CLIP's resize + center crop)
//! - Resize that square to 224x224 (bicubic)
//! - Convert to RGB float32 in [0, 1] and normalize with CLIP mean/std
//! - NCHW tensor layout

use crate::error::{Result, SpeciesIdError};
use crate::types::CropBox;
use image::{DynamicImage, ImageDecoder, ImageReader};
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
    let img = decode_oriented(bytes)?;
    let (x, y, side) = square_region(img.width(), img.height(), crop);
    let img = img.crop_imm(x, y, side, side).resize_exact(
        INPUT_SIZE,
        INPUT_SIZE,
        image::imageops::FilterType::CatmullRom,
    );
    let rgb = img.to_rgb8();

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

/// Decode and rotate/flip per the EXIF orientation tag, so crop coordinates
/// (which the client measured on the displayed image) line up with pixels.
fn decode_oriented(bytes: &[u8]) -> Result<DynamicImage> {
    let image_err =
        |e: image::ImageError| SpeciesIdError::Image(format!("Failed to decode image: {}", e));
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| SpeciesIdError::Image(format!("Failed to read image: {}", e)))?
        .into_decoder()
        .map_err(image_err)?;
    let orientation = decoder.orientation().map_err(image_err)?;
    let mut img = DynamicImage::from_decoder(decoder).map_err(image_err)?;
    img.apply_orientation(orientation);
    Ok(img)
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
    fn tiny_crop_still_yields_a_pixel() {
        let c = crop(0.5, 0.5, 1e-9, 1e-9);
        let (_, _, side) = square_region(400, 300, Some(&c));
        assert_eq!(side, 1);
    }
}
