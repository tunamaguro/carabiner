//! base64（RFC 4648の4節）

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub(crate) fn encode(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut group = [0; 4];
        group[1..=chunk.len()].copy_from_slice(chunk);
        let group = u32::from_be_bytes(group);
        for i in 0..4 {
            output.push(if i <= chunk.len() {
                char::from(ALPHABET[(group >> (18 - 6 * i)) as usize & 0x3f])
            } else {
                '='
            });
        }
    }
    output
}

/// 末尾の`=`が足りない入力と、余りのビットが0ではない入力も受け付ける
pub(crate) fn decode(text: &str) -> Option<Vec<u8>> {
    let data = text.trim_end_matches('=');
    let padding = text.len() - data.len();
    if data.len() % 4 == 1 || padding > data.len().next_multiple_of(4) - data.len() {
        return None;
    }
    let mut output = Vec::with_capacity(data.len().div_ceil(4) * 3);
    for chunk in data.as_bytes().chunks(4) {
        let mut group = 0;
        for &c in chunk {
            group = group << 6 | sextet(c)?;
        }
        group <<= 6 * (4 - chunk.len());
        output.extend_from_slice(&group.to_be_bytes()[1..chunk.len()]);
    }
    Some(output)
}

fn sextet(c: u8) -> Option<u32> {
    let value = match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    };
    Some(u32::from(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_decodes_the_rfc4648_test_vectors() {
        for (decoded, encoded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(encode(decoded.as_bytes()), encoded);
            assert_eq!(decode(encoded).as_deref(), Some(decoded.as_bytes()));
        }
    }

    #[test]
    fn round_trips_every_byte() {
        let bytes: Vec<u8> = (0..=255).collect();

        assert_eq!(decode(&encode(&bytes)), Some(bytes));
    }

    #[test]
    fn accepts_missing_padding_and_nonzero_pad_bits() {
        for (encoded, decoded) in [("Zg", "f"), ("Zg=", "f"), ("Zm8", "fo"), ("Zh==", "f")] {
            assert_eq!(decode(encoded).as_deref(), Some(decoded.as_bytes()));
        }
    }

    #[test]
    fn rejects_malformed_input() {
        for encoded in [
            "Z", "Z===", "Zm9vY", "Zm9v=", "Zm8==", "=", "=Zg=", "Z=g=", "Zg==Zg==", "_-Ah", "Zg\n",
        ] {
            assert_eq!(decode(encoded), None, "{encoded:?}");
        }
    }
}
