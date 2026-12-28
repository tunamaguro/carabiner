use carabiner_domain::{
    CleanMedia,
    MediaFormat::{self, Gif, Jpeg, Png, WebP},
    port::MediaCleaner as _,
};
use image::{AnimationDecoder as _, ImageDecoder as _, ImageEncoder as _, Rgb, RgbImage};
use rstest::rstest;

const LATITUDE: [u8; 8] = [0, 0, 0x8B, 0x5A, 0, 0, 0x27, 0x10];

const RED: Rgb<u8> = Rgb([255, 0, 0]);
const GREEN: Rgb<u8> = Rgb([0, 255, 0]);
const BLUE: Rgb<u8> = Rgb([0, 0, 255]);
const WHITE: Rgb<u8> = Rgb([255, 255, 255]);

async fn clean(bytes: Vec<u8>) -> Option<CleanMedia> {
    carabiner_media::MetadataCleaner::default()
        .clean(bytes)
        .await
        .expect("cleaning must not fail")
}

/// 向きと緯度だけを持つ EXIF
fn exif(orientation: u8) -> Vec<u8> {
    let mut exif = b"MM\0\x2A\0\0\0\x08".to_vec();
    exif.extend([0, 2]);
    exif.extend([0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, orientation, 0, 0]);
    exif.extend([0x88, 0x25, 0, 4, 0, 0, 0, 1, 0, 0, 0, 38]);
    exif.extend([0; 4]);
    exif.extend([0, 1]);
    exif.extend([0, 2, 0, 5, 0, 0, 0, 1, 0, 0, 0, 56]);
    exif.extend([0; 4]);
    exif.extend(LATITUDE);
    exif
}

/// 左上から順に赤、緑、青、白に塗り分けた、横 32、縦 16 の画像
fn quadrants(format: MediaFormat, orientation: u8) -> Vec<u8> {
    let image = RgbImage::from_fn(32, 16, |x, y| match (x < 16, y < 8) {
        (true, true) => RED,
        (false, true) => GREEN,
        (true, false) => BLUE,
        (false, false) => WHITE,
    });
    let mut bytes = Vec::new();
    match format {
        Jpeg => {
            let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 100);
            encoder
                .set_exif_metadata(exif(orientation))
                .expect("JPEG has EXIF");
            image.write_with_encoder(encoder)
        }
        Png => {
            let mut encoder = image::codecs::png::PngEncoder::new(&mut bytes);
            encoder
                .set_exif_metadata(exif(orientation))
                .expect("PNG has EXIF");
            image.write_with_encoder(encoder)
        }
        WebP => {
            let mut encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut bytes);
            encoder
                .set_exif_metadata(exif(orientation))
                .expect("WebP has EXIF");
            image.write_with_encoder(encoder)
        }
        Gif => image.write_with_encoder(image::codecs::gif::GifEncoder::new(&mut bytes)),
        _ => unreachable!("not an image"),
    }
    .expect("the image must be encoded");
    bytes
}

#[rstest]
#[tokio::test]
async fn exif_is_removed(
    #[values(Jpeg, Png, WebP)] format: MediaFormat,
    #[values(1, 6)] orientation: u8,
) {
    let original = quadrants(format, orientation);
    assert!(original.windows(8).any(|bytes| bytes == LATITUDE));

    let media = clean(original).await.expect("the image must be accepted");

    let mut decoder = image::ImageReader::new(std::io::Cursor::new(&media.bytes))
        .with_guessed_format()
        .and_then(|reader| reader.into_decoder().map_err(std::io::Error::other))
        .expect("the image must stay readable");
    assert_eq!(decoder.exif_metadata().expect("readable metadata"), None);
    assert!(!media.bytes.windows(8).any(|bytes| bytes == LATITUDE));
}

#[rstest]
#[case::upright(Jpeg, 1, [[RED, GREEN], [BLUE, WHITE]])]
#[case::mirrored(Jpeg, 2, [[GREEN, RED], [WHITE, BLUE]])]
#[case::upside_down(Jpeg, 3, [[WHITE, BLUE], [GREEN, RED]])]
#[case::upside_down_mirrored(Jpeg, 4, [[BLUE, WHITE], [RED, GREEN]])]
#[case::left_side_up_mirrored(Jpeg, 5, [[RED, BLUE], [GREEN, WHITE]])]
#[case::left_side_up(Jpeg, 6, [[BLUE, RED], [WHITE, GREEN]])]
#[case::right_side_up_mirrored(Jpeg, 7, [[WHITE, GREEN], [BLUE, RED]])]
#[case::right_side_up(Jpeg, 8, [[GREEN, WHITE], [RED, BLUE]])]
#[case::png(Png, 6, [[BLUE, RED], [WHITE, GREEN]])]
#[case::webp(WebP, 6, [[BLUE, RED], [WHITE, GREEN]])]
#[tokio::test]
async fn image_looks_the_same_after_its_orientation_is_removed(
    #[case] format: MediaFormat,
    #[case] orientation: u8,
    #[case] expected: [[Rgb<u8>; 2]; 2],
) {
    let media = clean(quadrants(format, orientation))
        .await
        .expect("the image must be accepted");

    assert_eq!(media.format, format);
    let image = image::load_from_memory(&media.bytes)
        .expect("the image must stay readable")
        .into_rgb8();
    let (width, height) = if orientation < 5 { (32, 16) } else { (16, 32) };
    assert_eq!(image.dimensions(), (width, height));
    for (row, y) in expected.iter().zip([height / 4, height * 3 / 4]) {
        for (color, x) in row.iter().zip([width / 4, width * 3 / 4]) {
            let pixel = image.get_pixel(x, y);
            let distance = pixel
                .0
                .iter()
                .zip(color.0)
                .map(|(a, b)| a.abs_diff(b))
                .max();
            assert!(distance < Some(8), "{pixel:?} must look like {color:?}");
        }
    }
}

#[tokio::test]
async fn gif_animation_is_kept() {
    let mut original = Vec::new();
    let mut encoder = image::codecs::gif::GifEncoder::new(&mut original);
    for color in [RED, BLUE] {
        let image = image::DynamicImage::from(RgbImage::from_pixel(8, 8, color));
        encoder
            .encode_frame(image::Frame::new(image.into_rgba8()))
            .expect("the frame must be encoded");
    }
    drop(encoder);

    let media = clean(original).await.expect("the image must be accepted");

    let decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(media.bytes))
        .expect("the image must stay readable");
    assert_eq!(decoder.into_frames().filter_map(Result::ok).count(), 2);
}

#[tokio::test]
async fn webp_animation_is_kept() {
    let chunk = |name: &[u8; 4], payload: &[u8]| {
        let mut chunk = name.to_vec();
        chunk.extend(
            u32::try_from(payload.len())
                .expect("a small chunk")
                .to_le_bytes(),
        );
        chunk.extend(payload);
        chunk.resize(chunk.len().next_multiple_of(2), 0);
        chunk
    };
    let mut body = b"WEBP".to_vec();
    body.extend(chunk(b"VP8X", &[0x02, 0, 0, 0, 7, 0, 0, 7, 0, 0]));
    body.extend(chunk(b"ANIM", &[0; 6]));
    for color in [RED, BLUE] {
        let mut still = Vec::new();
        RgbImage::from_pixel(8, 8, color)
            .write_with_encoder(image::codecs::webp::WebPEncoder::new_lossless(&mut still))
            .expect("the frame must be encoded");
        let mut frame = vec![0, 0, 0, 0, 0, 0, 7, 0, 0, 7, 0, 0, 100, 0, 0, 0];
        frame.extend(&still[12..]);
        body.extend(chunk(b"ANMF", &frame));
    }

    let media = clean(chunk(b"RIFF", &body))
        .await
        .expect("the image must be accepted");

    let decoder = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(media.bytes))
        .expect("the image must stay readable");
    assert_eq!(decoder.into_frames().filter_map(Result::ok).count(), 2);
}

#[rstest]
#[tokio::test]
async fn data_after_the_image_is_removed(#[values(Jpeg, Png, Gif, WebP)] format: MediaFormat) {
    let mut original = quadrants(format, 1);
    original.extend(b"<script>");

    let media = clean(original).await.expect("the image must be accepted");

    assert!(!media.bytes.windows(8).any(|bytes| bytes == b"<script>"));
}

#[rstest]
#[tokio::test]
async fn truncated_image_is_refused(#[values(Jpeg, Png, Gif, WebP)] format: MediaFormat) {
    let mut original = quadrants(format, 1);
    original.truncate(original.len() - 4);

    assert_eq!(clean(original).await, None);
}

#[rstest]
#[case::empty(b"")]
#[case::svg(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>")]
#[case::bmp(b"BM\x1A\0\0\0\0\0\0\0\x1A\0\0\0\x0C\0\0\0\x01\0\x01\0\x01\0\x18\0")]
#[tokio::test]
async fn unsupported_format_is_refused(#[case] bytes: &[u8]) {
    assert_eq!(clean(bytes.to_vec()).await, None);
}

/// 大きさを書き換える位置は、`quadrants` が作るファイルに合わせている
#[rstest]
#[case::jpeg(
    Jpeg,
    b"\xFF\xC0\0\x11\x08\0\x10\0\x20",
    b"\xFF\xC0\0\x11\x08\xFF\xFF\xFF\xFF"
)]
#[case::png(Png, b"IHDR\0\0\0\x20\0\0\0\x10", b"IHDR\0\0\xFF\xFF\0\0\xFF\xFF")]
#[case::gif(Gif, b"GIF89a\x20\0\x10\0", b"GIF89a\xFF\xFF\xFF\xFF")]
#[case::webp(
    WebP,
    b"VP8X\x0A\0\0\0\x08\0\0\0\x1F\0\0\x0F\0\0",
    b"VP8X\x0A\0\0\0\x08\0\0\0\xFF\xFF\0\xFF\xFF\0"
)]
#[tokio::test]
async fn image_of_huge_dimensions_is_refused(
    #[case] format: MediaFormat,
    #[case] dimensions: &[u8],
    #[case] huge: &[u8],
) {
    let mut original = quadrants(format, 1);
    let at = original
        .windows(dimensions.len())
        .position(|bytes| bytes == dimensions)
        .expect("the image must have dimensions");
    original[at..at + huge.len()].copy_from_slice(huge);

    assert_eq!(clean(original).await, None);
}

/// MP4 の一つの領域
fn mp4_box(kind: &str, payload: &[u8]) -> Vec<u8> {
    let size = u32::try_from(8 + payload.len()).expect("a small box");
    [&size.to_be_bytes(), kind.as_bytes(), payload].concat()
}

#[rstest]
#[case::video("vide", MediaFormat::Mp4)]
#[case::audio("soun", MediaFormat::M4a)]
#[tokio::test]
async fn location_is_removed_from_mp4_without_moving_the_content(
    #[case] handler: &str,
    #[case] expected: MediaFormat,
) {
    let location = b"+35.6812+139.7671/";
    let handler = mp4_box("hdlr", &[&[0; 8], handler.as_bytes()].concat());
    let track = mp4_box("trak", &mp4_box("mdia", &handler));
    let header = [
        mp4_box("udta", &mp4_box("loci", location)),
        track,
        mp4_box("meta", location),
    ];
    let original = [
        mp4_box("ftyp", b"mp42\0\0\0\0"),
        mp4_box("moov", &header.concat()),
        mp4_box("mdat", b"content"),
    ]
    .concat();

    let media = clean(original.clone())
        .await
        .expect("the file must be accepted");

    assert_eq!(media.format, expected);
    let position = |bytes: &[u8], part: &[u8]| bytes.windows(part.len()).position(|w| w == part);
    assert_eq!(position(&media.bytes, location), None);
    let content = position(&original, b"content");
    assert_eq!(position(&media.bytes, b"content"), content);
}

#[rstest]
#[case::webm(b"\x1A\x45\xDF\xA3\x87\x42\x82\x84webm".to_vec(), Some(MediaFormat::WebM))]
#[case::matroska(b"\x1A\x45\xDF\xA3\x8B\x42\x82\x88matroska".to_vec(), None)]
#[case::opus([b"OggS".as_slice(), &[0; 22], b"\x01\x13OpusHead"].concat(), Some(MediaFormat::Ogg))]
#[case::theora([b"OggS".as_slice(), &[0; 22], b"\x01\x2A\x80theora"].concat(), None)]
#[case::tagged_mp3(b"ID3\x04\0\0\0\0\0\0".to_vec(), Some(MediaFormat::Mp3))]
#[case::mp3(b"\xFF\xFB\x90\x00".to_vec(), Some(MediaFormat::Mp3))]
#[case::aac(b"\xFF\xF1\x50\x80".to_vec(), None)]
#[case::heif([mp4_box("ftyp", b"heic\0\0\0\0"), mp4_box("meta", b"")].concat(), None)]
#[tokio::test]
async fn format_is_decided_by_the_content(
    #[case] bytes: Vec<u8>,
    #[case] expected: Option<MediaFormat>,
) {
    let media = clean(bytes.clone()).await;

    assert_eq!(media, expected.map(|format| CleanMedia { format, bytes }));
}
