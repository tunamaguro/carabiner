use carabiner_domain::{CleanMedia, Failure, MediaFormat};
use image::{ImageDecoder as _, ImageEncoder as _, metadata::Orientation};

use crate::BoxFuture;

/// 幅と高さの積の上限
const MAX_PIXELS: u64 = 100_000_000;

/// 画素を回すために使うメモリの上限。メモリが 512MB のサーバーで、ほかの処理に半分を残す。
const MAX_WORKING_BYTES: u64 = 192 * 1024 * 1024;

/// JPEG のスキャンの数の上限。スキャンを大量に並べた小さなファイルで、デコードを長引かせないために設ける。
const MAX_SCANS: u32 = 100;

/// 目で見て元と区別できない画質
const JPEG_QUALITY: u8 = 92;

/// ファイルの形式を中身だけから決め、撮影した場所などのメタデータを取り除く
///
/// JPEG、PNG、GIF、WebP からは、EXIF などのメタデータを取り除く。
/// 画素は変えないが、EXIF が画像の向きを指定しているときだけは、その向きに画素を回して保存し直す。
/// 次の画像は受け付けない。
///
/// - 途中で切れているか、構造が壊れている
/// - 1 億画素を超える
/// - EXIF が向きを指定していて、アニメーションか、回すのに 192MiB を超えるメモリが要る
///
/// 動画の MP4（QuickTime を含む）と WebM、音声の MP3、M4A、Ogg は、変換も再生できるかの確認もしない。
/// MP4、QuickTime、M4A からは、スマートフォンが撮影した場所などを書く領域を取り除く。
/// それ以外の動画と音声のメタデータは残る。
///
/// ファイルは一つずつ処理し、処理している間に受け取ったものは待たせる。
pub struct MetadataCleaner {
    permit: std::sync::Arc<tokio::sync::Semaphore>,
}

impl Default for MetadataCleaner {
    fn default() -> Self {
        Self {
            permit: std::sync::Arc::new(tokio::sync::Semaphore::new(1)),
        }
    }
}

impl carabiner_domain::port::MediaCleaner for MetadataCleaner {
    fn clean(&self, mut bytes: Vec<u8>) -> BoxFuture<'_, Result<Option<CleanMedia>, Failure>> {
        Box::pin(async move {
            let permit = std::sync::Arc::clone(&self.permit)
                .acquire_owned()
                .await
                .map_err(Failure::new)?;
            tokio::task::spawn_blocking(move || {
                // 呼び出し元が待つのをやめても、処理が終わるまで次を始めない
                let _permit = permit;
                let (format, stripped) = match *bytes {
                    [0xFF, 0xD8, ..] => (MediaFormat::Jpeg, strip_jpeg(&bytes)?),
                    [0x89, b'P', b'N', b'G', ..] => (MediaFormat::Png, strip_png(&bytes)?),
                    [b'G', b'I', b'F', b'8', ..] => (MediaFormat::Gif, strip_gif(&bytes)?),
                    [b'R', b'I', b'F', b'F', ..] => (MediaFormat::WebP, strip_webp(&bytes)?),
                    _ => {
                        let format = clean_recording(&mut bytes)?;
                        return Some(CleanMedia { format, bytes });
                    }
                };
                drop(bytes);
                let bytes = if stripped.orientation == Orientation::NoTransforms {
                    stripped.bytes
                } else {
                    turn(format, stripped)?
                };
                Some(CleanMedia { format, bytes })
            })
            .await
            .map_err(Failure::new)
        })
    }
}

/// メタデータを取り除いたファイルと、取り除いた EXIF が指定していた向き
struct Stripped {
    bytes: Vec<u8>,
    orientation: Orientation,
    /// デコーダーが、画素のほかに画像全体の分を持つ係数の大きさ
    coefficient_bytes: u64,
}

/// `orientation` の向きに画素を回した画像を作る
fn turn(format: MediaFormat, stripped: Stripped) -> Option<Vec<u8>> {
    let input = std::io::Cursor::new(stripped.bytes);
    let mut turned = Vec::new();
    match format {
        MediaFormat::Jpeg => {
            let mut decoder = image::codecs::jpeg::JpegDecoder::new(input).ok()?;
            if decoder.total_bytes() + stripped.coefficient_bytes > MAX_WORKING_BYTES {
                return None;
            }
            let mut encoder =
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut turned, JPEG_QUALITY);
            if let Some(profile) = decoder.icc_profile().ok()? {
                encoder.set_icc_profile(profile).ok()?;
            }
            let orientation = stripped.orientation;
            match image::DynamicImage::from_decoder(decoder).ok()? {
                image::DynamicImage::ImageRgb8(image) => {
                    encoder.encode_image(&Turned { image, orientation })
                }
                image::DynamicImage::ImageLuma8(image) => {
                    encoder.encode_image(&Turned { image, orientation })
                }
                _ => return None,
            }
            .ok()?;
        }
        MediaFormat::Png => {
            let mut limits = image::Limits::no_limits();
            limits.max_alloc = Some(MAX_WORKING_BYTES / 3);
            let decoder = image::codecs::png::PngDecoder::with_limits(input, limits).ok()?;
            let encoder = image::codecs::png::PngEncoder::new(&mut turned);
            turn_lossless(decoder, encoder, stripped.orientation)?;
        }
        MediaFormat::WebP => {
            let decoder = image::codecs::webp::WebPDecoder::new(input).ok()?;
            let encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut turned);
            turn_lossless(decoder, encoder, stripped.orientation)?;
        }
        _ => return None,
    }
    Some(turned)
}

fn turn_lossless(
    mut decoder: impl image::ImageDecoder,
    mut encoder: impl image::ImageEncoder,
    orientation: Orientation,
) -> Option<()> {
    // 回した後の画素か圧縮した結果と、作業用の複製の分も見込む
    if decoder.total_bytes() * 3 > MAX_WORKING_BYTES {
        return None;
    }
    if let Some(profile) = decoder.icc_profile().ok()? {
        encoder.set_icc_profile(profile).ok()?;
    }
    let mut image = image::DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    image.write_with_encoder(encoder).ok()
}

/// 画素を複製せずに、回した向きで読む
struct Turned<P: image::Pixel> {
    image: image::ImageBuffer<P, Vec<P::Subpixel>>,
    orientation: Orientation,
}

impl<P: image::Pixel> image::GenericImageView for Turned<P> {
    type Pixel = P;

    fn dimensions(&self) -> (u32, u32) {
        let (width, height) = self.image.dimensions();
        match self.orientation {
            Orientation::NoTransforms
            | Orientation::FlipHorizontal
            | Orientation::FlipVertical
            | Orientation::Rotate180 => (width, height),
            Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH => (height, width),
        }
    }

    fn get_pixel(&self, x: u32, y: u32) -> P {
        let right = self.image.width() - 1;
        let bottom = self.image.height() - 1;
        let (x, y) = match self.orientation {
            Orientation::NoTransforms => (x, y),
            Orientation::FlipHorizontal => (right - x, y),
            Orientation::Rotate180 => (right - x, bottom - y),
            Orientation::FlipVertical => (x, bottom - y),
            Orientation::Rotate90FlipH => (y, x),
            Orientation::Rotate90 => (y, bottom - x),
            Orientation::Rotate270FlipH => (right - y, bottom - x),
            Orientation::Rotate270 => (right - y, x),
        };
        *self.image.get_pixel(x, y)
    }
}

fn is_size_allowed(width: u32, height: u32) -> bool {
    (1..=MAX_PIXELS).contains(&(u64::from(width) * u64::from(height)))
}

fn strip_jpeg(bytes: &[u8]) -> Option<Stripped> {
    let mut kept = Vec::with_capacity(bytes.len());
    kept.extend(bytes.get(..2)?);
    let mut orientation = None;
    let mut frame = None;
    let mut is_buffered = false;
    let mut scans = 0;
    let mut at = 2;
    loop {
        if *bytes.get(at)? != 0xFF {
            return None;
        }
        let marker = *bytes.get(at + 1)?;
        if marker == 0xFF {
            at += 1;
            continue;
        }
        if marker == 0xD9 {
            break;
        }
        let length = usize::from(u16::from_be_bytes(*bytes.get(at + 2..)?.first_chunk()?));
        let mut end = at + 2 + length;
        let payload = bytes.get(at + 4..end)?;
        let is_kept = match marker {
            // ベースライン、拡張シーケンシャル、プログレッシブのフレーム
            0xC0..=0xC2 => {
                let &[_, h1, h0, w1, w0, components, ..] = payload else {
                    return None;
                };
                let width = u32::from(u16::from_be_bytes([w1, w0]));
                let height = u32::from(u16::from_be_bytes([h1, h0]));
                if frame.is_some() || !is_size_allowed(width, height) {
                    return None;
                }
                is_buffered = marker == 0xC2;
                frame = Some((u64::from(width) * u64::from(height), components));
                true
            }
            0xDA => {
                let (_, components) = frame?;
                is_buffered |= *payload.first()? != components;
                scans += 1;
                if scans > MAX_SCANS {
                    return None;
                }
                // 画素のデータの中の 0xFF には、0x00 か、区切りの 0xD0 から 0xD7 が続く
                end += bytes
                    .get(end..)?
                    .windows(2)
                    .position(|pair| pair[0] == 0xFF && !matches!(pair[1], 0 | 0xD0..=0xD7))?;
                true
            }
            0xC4 | 0xDB | 0xDD => true,
            0xE2 => payload.starts_with(b"ICC_PROFILE\0"),
            0xEE => payload.starts_with(b"Adobe"),
            0xE1 => {
                if let Some(exif) = payload.strip_prefix(b"Exif\0\0") {
                    orientation = orientation.or(Orientation::from_exif_chunk(exif));
                }
                false
            }
            0xE0..=0xEF | 0xFE => false,
            _ => return None,
        };
        if is_kept {
            kept.extend(&bytes[at..end]);
        }
        at = end;
    }
    let (pixels, components) = frame.filter(|_| scans > 0)?;
    kept.extend([0xFF, 0xD9]);
    Some(Stripped {
        bytes: kept,
        orientation: orientation.unwrap_or(Orientation::NoTransforms),
        coefficient_bytes: if is_buffered {
            pixels * u64::from(components) * 2
        } else {
            0
        },
    })
}

fn strip_png(bytes: &[u8]) -> Option<Stripped> {
    let mut rest = bytes.strip_prefix(b"\x89PNG\r\n\x1A\n")?;
    let mut kept = Vec::with_capacity(bytes.len());
    kept.extend(b"\x89PNG\r\n\x1A\n");
    let mut orientation = Orientation::NoTransforms;
    let mut has_header = false;
    let mut has_pixels = false;
    let mut is_animated = false;
    loop {
        let length = usize::try_from(u32::from_be_bytes(*rest.first_chunk()?)).ok()?;
        let (chunk, after) = rest.split_at_checked(length.checked_add(12)?)?;
        rest = after;
        let payload = &chunk[8..8 + length];
        let is_kept = match &chunk[4..8] {
            b"IHDR" => {
                let width = u32::from_be_bytes(*payload.first_chunk()?);
                let height = u32::from_be_bytes(*payload.get(4..)?.first_chunk()?);
                if !is_size_allowed(width, height) {
                    return None;
                }
                has_header = true;
                true
            }
            b"IDAT" => {
                has_pixels = true;
                true
            }
            b"acTL" => {
                is_animated = true;
                true
            }
            b"PLTE" | b"IEND" | b"fcTL" | b"fdAT" | b"tRNS" | b"cHRM" | b"gAMA" | b"iCCP"
            | b"sBIT" | b"sRGB" | b"cICP" | b"mDCV" | b"cLLI" | b"bKGD" | b"pHYs" => true,
            b"eXIf" => {
                orientation = Orientation::from_exif_chunk(payload).unwrap_or(orientation);
                false
            }
            // 先頭が大文字のチャンクは、知らなければ表示できない
            [b'A'..=b'Z', ..] => return None,
            _ => false,
        };
        if is_kept {
            kept.extend(chunk);
        }
        if &chunk[4..8] == b"IEND" {
            break;
        }
    }
    let is_turned = orientation != Orientation::NoTransforms;
    (has_header && has_pixels && !(is_animated && is_turned)).then_some(Stripped {
        bytes: kept,
        orientation,
        coefficient_bytes: 0,
    })
}

fn strip_gif(bytes: &[u8]) -> Option<Stripped> {
    let &[
        b'G',
        b'I',
        b'F',
        b'8',
        b'7' | b'9',
        b'a',
        w0,
        w1,
        h0,
        h1,
        flags,
        ..,
    ] = bytes
    else {
        return None;
    };
    let is_canvas_allowed = is_size_allowed(
        u16::from_le_bytes([w0, w1]).into(),
        u16::from_le_bytes([h0, h1]).into(),
    );
    if !is_canvas_allowed {
        return None;
    }
    let palette_length = |flags: u8| match flags & 0x80 {
        0 => 0,
        _ => 6 << (flags & 7),
    };
    let mut kept = Vec::with_capacity(bytes.len());
    let mut at = 13 + palette_length(flags);
    kept.extend(bytes.get(..at)?);
    let mut has_pixels = false;
    loop {
        let (is_kept, mut end) = match *bytes.get(at)? {
            0x3B => break,
            0x21 => {
                let is_kept = match bytes.get(at + 1)? {
                    0xF9 => true,
                    0xFF => matches!(bytes.get(at + 3..at + 14)?, b"NETSCAPE2.0" | b"ANIMEXTS1.0"),
                    _ => false,
                };
                (is_kept, at + 2)
            }
            0x2C => {
                let &[_, _, _, _, _, w0, w1, h0, h1, flags] = bytes.get(at..)?.first_chunk()?;
                let is_frame_allowed = is_size_allowed(
                    u16::from_le_bytes([w0, w1]).into(),
                    u16::from_le_bytes([h0, h1]).into(),
                );
                if !is_frame_allowed {
                    return None;
                }
                has_pixels = true;
                (true, at + 11 + palette_length(flags))
            }
            _ => return None,
        };
        loop {
            let length = usize::from(*bytes.get(end)?);
            end += 1 + length;
            if length == 0 {
                break;
            }
        }
        if is_kept {
            kept.extend(bytes.get(at..end)?);
        }
        at = end;
    }
    kept.push(0x3B);
    has_pixels.then_some(Stripped {
        bytes: kept,
        orientation: Orientation::NoTransforms,
        coefficient_bytes: 0,
    })
}

fn strip_webp(bytes: &[u8]) -> Option<Stripped> {
    let length = usize::try_from(u32::from_le_bytes(*bytes.get(4..)?.first_chunk()?)).ok()?;
    let mut rest = bytes
        .get(8..length.checked_add(8)?)?
        .strip_prefix(b"WEBP")?;
    let mut kept = Vec::with_capacity(bytes.len());
    kept.extend(b"RIFF\0\0\0\0WEBP");
    let mut orientation = Orientation::NoTransforms;
    let mut has_pixels = false;
    let mut is_animated = false;
    while !rest.is_empty() {
        let length = usize::try_from(u32::from_le_bytes(*rest.get(4..)?.first_chunk()?)).ok()?;
        let (chunk, after) =
            rest.split_at_checked(length.checked_next_multiple_of(2)?.checked_add(8)?)?;
        rest = after;
        let payload = &chunk[8..8 + length];
        let name = chunk.first_chunk::<4>()?;
        let size = match name {
            b"VP8X" => {
                let &[_, _, _, _, w0, w1, w2, h0, h1, h2] = payload.first_chunk()?;
                Some((
                    u32::from_le_bytes([w0, w1, w2, 0]) + 1,
                    u32::from_le_bytes([h0, h1, h2, 0]) + 1,
                ))
            }
            b"VP8 " => {
                let &[_, _, _, 0x9D, 0x01, 0x2A, w0, w1, h0, h1] = payload.first_chunk()? else {
                    return None;
                };
                Some((
                    u32::from(u16::from_le_bytes([w0, w1]) & 0x3FFF),
                    u32::from(u16::from_le_bytes([h0, h1]) & 0x3FFF),
                ))
            }
            b"VP8L" => {
                let bits = u32::from_le_bytes(*payload.strip_prefix(&[0x2F])?.first_chunk()?);
                Some(((bits & 0x3FFF) + 1, (bits >> 14 & 0x3FFF) + 1))
            }
            _ => None,
        };
        if size.is_some_and(|(width, height)| !is_size_allowed(width, height)) {
            return None;
        }
        match name {
            b"VP8X" => {
                kept.extend(chunk);
                // EXIF と XMP があることを示すビットを下ろす
                let flags = kept.len() - chunk.len() + 8;
                kept[flags] &= !0x0C;
            }
            b"VP8 " | b"VP8L" | b"ANMF" => {
                has_pixels = true;
                is_animated |= name == b"ANMF";
                kept.extend(chunk);
            }
            b"ICCP" | b"ANIM" | b"ALPH" => kept.extend(chunk),
            b"EXIF" => {
                let exif = payload.strip_prefix(b"Exif\0\0").unwrap_or(payload);
                orientation = Orientation::from_exif_chunk(exif).unwrap_or(orientation);
            }
            _ => {}
        }
    }
    let length = u32::try_from(kept.len() - 8).ok()?;
    kept[4..8].copy_from_slice(&length.to_le_bytes());
    let is_turned = orientation != Orientation::NoTransforms;
    (has_pixels && !(is_animated && is_turned)).then_some(Stripped {
        bytes: kept,
        orientation,
        coefficient_bytes: 0,
    })
}

/// 動画か音声の形式を返す。ファイルの大きさは変えない。
fn clean_recording(bytes: &mut [u8]) -> Option<MediaFormat> {
    match *bytes {
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => clean_mp4(bytes),
        // EBML のヘッダーに、`webm` という文書の種類がある
        [0x1A, 0x45, 0xDF, 0xA3, ..] => bytes[..bytes.len().min(64)]
            .windows(7)
            .any(|element| element == b"\x42\x82\x84webm")
            .then_some(MediaFormat::WebM),
        [b'O', b'g', b'g', b'S', ..] => {
            let segments = usize::from(*bytes.get(26)?);
            let packet = bytes.get(27 + segments..)?;
            [&b"OpusHead"[..], b"\x01vorbis", b"\x7FFLAC"]
                .iter()
                .any(|codec| packet.starts_with(codec))
                .then_some(MediaFormat::Ogg)
        }
        [b'I', b'D', b'3', ..] => Some(MediaFormat::Mp3),
        // フレームの先頭の 11 ビットの 1 と、レイヤー III を表すビット
        [0xFF, second, ..] if second & 0xE6 == 0xE2 => Some(MediaFormat::Mp3),
        _ => None,
    }
}

/// メタデータの領域を、同じ大きさの空き領域に変える。画素や音のデータは、ファイルの先頭からの位置で指されているので、動かせない。
fn clean_mp4(bytes: &mut [u8]) -> Option<MediaFormat> {
    let mut has_video = false;
    let mut has_audio = false;
    let whole = 0..bytes.len();
    let mut unread = vec![whole];
    while let Some(mut range) = unread.pop() {
        while !range.is_empty() {
            let start = range.start;
            let size = u32::from_be_bytes(*bytes.get(start..)?.first_chunk()?);
            let kind = *bytes.get(start + 4..)?.first_chunk()?;
            let (header, length) = match size {
                0 => (8, range.len()),
                1 => {
                    let size = u64::from_be_bytes(*bytes.get(start + 8..)?.first_chunk()?);
                    (16, usize::try_from(size).ok()?)
                }
                _ => (8, usize::try_from(size).ok()?),
            };
            let end = start.checked_add(length).filter(|end| *end <= range.end)?;
            let payload = start + header..end;
            if payload.start > end {
                return None;
            }
            match &kind {
                b"moov" | b"trak" | b"mdia" => unread.push(payload),
                b"udta" | b"meta" | b"uuid" => {
                    bytes[start + 4..start + 8].copy_from_slice(b"free");
                    bytes[payload].fill(0);
                }
                b"hdlr" => match bytes[payload].get(8..12)? {
                    b"vide" => has_video = true,
                    b"soun" => has_audio = true,
                    _ => {}
                },
                _ => {}
            }
            range.start = end;
        }
    }
    match (has_video, has_audio) {
        (true, _) => Some(MediaFormat::Mp4),
        (false, true) => Some(MediaFormat::M4a),
        (false, false) => None,
    }
}
