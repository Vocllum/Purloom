use purloom_gfx::{Image, RasterError};

const CLAIMS_65535_BY_2_31_PIXELS: [u8; 68] = [
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0xFF, 0xFF, 0x7F, 0xFF, 0xFF, 0xFF, 0x08, 0x06, 0x00, 0x00, 0x00, 0xBF, 0x54, 0xD3,
    0xB2, 0x00, 0x00, 0x00, 0x0B, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x60, 0x00, 0x02, 0x00,
    0x00, 0x05, 0x00, 0x01, 0x7A, 0x5E, 0xAB, 0x3F, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44,
    0xAE, 0x42, 0x60, 0x82,
];

#[test]
fn a_png_header_that_claims_terabytes_is_refused_before_anything_is_allocated() {
    assert!(matches!(
        Image::decode_png(&CLAIMS_65535_BY_2_31_PIXELS),
        Err(RasterError::Decode(_))
    ));
}

fn header(width: u32, height: u32) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend(width.to_be_bytes());
    png.extend(height.to_be_bytes());
    png
}

fn refused(width: u32, height: u32) -> bool {
    matches!(
        Image::decode_png(&header(width, height)),
        Err(RasterError::Decode(reason)) if reason.contains("claims more than")
    )
}

#[test]
fn the_limit_is_two_to_the_24_pixels_counted_as_width_times_height() {
    for (width, height) in [(4096, 4096), (1, 1 << 24), (1 << 24, 1)] {
        assert!(!refused(width, height), "{width}x{height}");
    }
    for (width, height) in [(4097, 4096), (4096, 4097), (1, 1 << 31), (1 << 31, 1)] {
        assert!(refused(width, height), "{width}x{height}");
    }
}

#[test]
fn decode_png_or_webp_supports_lossless_webp_and_png() {
    let mut rgba = Vec::with_capacity(4 * 4 * 4);
    for y in 0..4u8 {
        for x in 0..4u8 {
            rgba.extend_from_slice(&[x * 60, y * 60, 180, 255]);
        }
    }
    let mut webp_bytes = Vec::new();
    let encoder = image_webp::WebPEncoder::new(&mut webp_bytes);
    encoder
        .encode(&rgba, 4, 4, image_webp::ColorType::Rgba8)
        .expect("encode webp");

    let decoded = Image::decode_png_or_webp(&webp_bytes).expect("decode webp");
    assert_eq!((decoded.width(), decoded.height()), (4, 4));
    assert_eq!(decoded.pixel(2, 1), Some([120, 60, 180, 255]));

    let png_bytes = decoded.encode_png().expect("encode png");
    let decoded_png = Image::decode_png_or_webp(&png_bytes).expect("decode png");
    assert_eq!(decoded_png.pixel(2, 1), Some([120, 60, 180, 255]));

    assert!(matches!(
        Image::decode_png_or_webp(b"not an image"),
        Err(RasterError::Decode(_))
    ));
}
