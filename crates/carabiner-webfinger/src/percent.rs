//! パーセントエンコーディング（[RFC 3986](https://www.rfc-editor.org/rfc/rfc3986)の2.1節）

use std::fmt::{self, Write};

use crate::Error;

pub(crate) fn is_unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"-._~".contains(&byte)
}

pub(crate) fn is_sub_delim(byte: u8) -> bool {
    b"!$&'()*+,;=".contains(&byte)
}

/// `is_literal`を満たさないバイトをエンコードして書く
pub(crate) fn encode(
    f: &mut fmt::Formatter<'_>,
    text: &str,
    is_literal: fn(u8) -> bool,
) -> fmt::Result {
    for byte in text.bytes() {
        if is_literal(byte) {
            f.write_char(char::from(byte))?;
        } else {
            write!(f, "%{byte:02X}")?;
        }
    }
    Ok(())
}

pub(crate) fn decode(text: &str) -> Result<String, Error> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [byte, tail @ ..] = rest {
        if *byte != b'%' {
            bytes.push(*byte);
            rest = tail;
            continue;
        }
        let [high, low, tail @ ..] = tail else {
            return Err(Error("a percent-encoded byte is cut off"));
        };
        let (Some(high), Some(low)) = (hex_digit(*high), hex_digit(*low)) else {
            return Err(Error("a percent sign is not followed by two hex digits"));
        };
        bytes.push(high << 4 | low);
        rest = tail;
    }
    String::from_utf8(bytes).map_err(|_| Error("the percent-encoded text is not UTF-8"))
}

fn hex_digit(byte: u8) -> Option<u8> {
    char::from(byte).to_digit(16).map(|digit| digit as u8)
}
