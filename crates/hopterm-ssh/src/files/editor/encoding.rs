//! Strict, reversible codecs for the remote editor. A BOM is metadata, never
//! part of the editable buffer. Keep the exact inspected bytes for conflicts.
use super::{MAX_TEXT_BYTES, Outcome, UNSUPPORTED};
use zeroize::Zeroizing;

const TOO_LARGE: &str = "The encoded file exceeds 256 KiB.";
const UNREPRESENTABLE: &str =
    "Some characters cannot be saved in ISO-8859-1. Save a copy in UTF-8.";
const BAD_UTF16: &str = "Invalid UTF-16. Check the byte order and file contents.";
const UTF8_BOM: &[u8] = b"\xef\xbb\xbf";
const UTF16_LE: &[u8] = b"\xff\xfe";
const UTF16_BE: &[u8] = b"\xfe\xff";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TextEncoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Latin1,
}

fn forbidden(c: char) -> bool {
    c.is_control() && !matches!(c, '\t' | '\n' | '\r')
}

impl TextEncoding {
    fn bom(self) -> &'static [u8] {
        match self {
            Self::Utf8 | Self::Latin1 => b"",
            Self::Utf8Bom => UTF8_BOM,
            Self::Utf16Le => UTF16_LE,
            Self::Utf16Be => UTF16_BE,
        }
    }

    /// Validate before issuing a write. For normalized LF buffers include the
    /// cost of each extra CR that will be added when restoring Windows endings.
    pub fn encoded_len(self, text: &str, expand_crlf: bool) -> Outcome<usize> {
        let mut len = self.bom().len();
        for c in text.chars() {
            if forbidden(c) {
                return Err(UNSUPPORTED);
            }
            let bytes = match self {
                Self::Utf8 | Self::Utf8Bom => c.len_utf8(),
                Self::Utf16Le | Self::Utf16Be => c.len_utf16() * 2,
                Self::Latin1 if c as u32 > 255 => return Err(UNREPRESENTABLE),
                Self::Latin1 => 1,
            };
            len += if expand_crlf && c == '\n' {
                bytes * 2
            } else {
                bytes
            };
            if len > MAX_TEXT_BYTES {
                return Err(TOO_LARGE);
            }
        }
        Ok(len)
    }

    pub(super) fn encode(self, text: &str) -> Outcome<Zeroizing<Vec<u8>>> {
        let mut bytes = Zeroizing::new(Vec::with_capacity(self.encoded_len(text, false)?));
        bytes.extend_from_slice(self.bom());
        match self {
            Self::Utf8 | Self::Utf8Bom => bytes.extend_from_slice(text.as_bytes()),
            Self::Utf16Le => bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes)),
            Self::Utf16Be => bytes.extend(text.encode_utf16().flat_map(u16::to_be_bytes)),
            Self::Latin1 => bytes.extend(text.chars().map(|c| c as u8)),
        }
        Ok(bytes)
    }
}

#[derive(Clone)]
pub(super) struct Document {
    pub bytes: Zeroizing<Vec<u8>>,
    pub encoding: TextEncoding,
    pub text: Option<Zeroizing<String>>,
}

impl Document {
    pub fn inspect(bytes: Zeroizing<Vec<u8>>) -> Outcome<Self> {
        use TextEncoding::*;
        if bytes.len() > MAX_TEXT_BYTES {
            return Err(TOO_LARGE);
        }
        let encoding = if bytes.starts_with(UTF8_BOM) {
            Utf8Bom
        } else if bytes.starts_with(UTF16_LE) {
            Utf16Le
        } else if bytes.starts_with(UTF16_BE) {
            Utf16Be
        } else if std::str::from_utf8(&bytes).is_ok() {
            Utf8
        } else {
            Latin1
        };
        let body = &bytes[encoding.bom().len()..];
        let text = match encoding {
            Utf8 | Utf8Bom => {
                let text = std::str::from_utf8(body).map_err(|_| UNSUPPORTED)?;
                Some(Zeroizing::new(text.to_owned()))
            }
            Utf16Le | Utf16Be => {
                let (pairs, remainder) = body.as_chunks::<2>();
                if !remainder.is_empty() {
                    return Err(BAD_UTF16);
                }
                let order = if encoding == Utf16Le {
                    u16::from_le_bytes
                } else {
                    u16::from_be_bytes
                };
                let units = pairs.iter().copied().map(order);
                let mut text = Zeroizing::new(String::with_capacity(3 * pairs.len()));
                for scalar in char::decode_utf16(units) {
                    text.push(scalar.map_err(|_| BAD_UTF16)?);
                }
                Some(text)
            }
            // Never guess a single-byte encoding. Reject binary data even
            // before offering the user an explicit ISO-8859-1 interpretation.
            Latin1 => {
                if body.iter().any(|&b| forbidden(char::from(b))) {
                    return Err(UNSUPPORTED);
                }
                None
            }
        };
        if text.as_ref().is_some_and(|s| s.chars().any(forbidden)) {
            return Err(UNSUPPORTED);
        }
        Ok(Self {
            bytes,
            encoding,
            text,
        })
    }

    pub fn open_latin1(&mut self) {
        if self.encoding == TextEncoding::Latin1 && self.text.is_none() {
            let mut text = Zeroizing::new(String::with_capacity(2 * self.bytes.len()));
            text.extend(self.bytes.iter().copied().map(char::from));
            self.text = Some(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{TextEncoding::*, *};

    #[test]
    fn exact_bytes_round_trip_boms_surrogates_and_line_endings() {
        let text = "A🙂\r\n";
        for (encoding, bytes) in [
            (Utf8, text.as_bytes()),
            (Utf8Bom, b"\xef\xbb\xbfA\xf0\x9f\x99\x82\r\n"),
            (Utf16Le, b"\xff\xfeA\0\x3d\xd8\x42\xde\r\0\n\0"),
            (Utf16Be, b"\xfe\xff\0A\xd8\x3d\xde\x42\0\r\0\n"),
        ] {
            let doc = Document::inspect(bytes.to_vec().into()).unwrap();
            assert_eq!(doc.encoding, encoding);
            assert_eq!(doc.text.unwrap().as_str(), text);
            assert_eq!(encoding.encode(text).unwrap().as_slice(), bytes);
            assert_eq!(encoding.encoded_len("A🙂\n", true), Ok(bytes.len()));
            let empty = Document::inspect(encoding.encode("").unwrap()).unwrap();
            assert_eq!(empty.encoding, encoding);
            assert!(empty.text.unwrap().is_empty());
        }
    }

    #[test]
    fn latin1_needs_explicit_selection_and_rejects_lossy_saves() {
        let bytes = b"caf\xe9\r\n";
        let mut doc = Document::inspect(bytes.to_vec().into()).unwrap();
        assert_eq!(doc.encoding, Latin1);
        assert!(doc.text.is_none());
        doc.open_latin1();
        assert_eq!(doc.text.unwrap().as_str(), "café\r\n");
        assert_eq!(Latin1.encode("café\r\n").unwrap().as_slice(), bytes);
        assert_eq!(Latin1.encoded_len("€", false), Err(UNREPRESENTABLE));
        assert!(Latin1.encode("café 🙂").is_err());
    }

    #[test]
    fn rejects_binary_and_malformed_unicode_without_legacy_fallback() {
        for bytes in [
            &b"bad\0text"[..],
            b"\x89PNG\r\n\x1a\n",
            b"\xff\0",
            b"\xef\xbb\xbf\xff",
            b"\xff\xfe\0",
            b"\xff\xfe\0\0",
            b"\xfe\xff\xdc\0",
            b"\xff\xfe\0\xd8",
            b"\xff\xfe\x1b\0",
        ] {
            assert!(Document::inspect(bytes.to_vec().into()).is_err());
        }
        for encoding in [Utf8, Utf8Bom, Utf16Le, Utf16Be, Latin1] {
            assert!(encoding.encode("text\0").is_err());
        }
    }

    #[test]
    fn server_limit_counts_encoded_bytes_including_marker_and_restored_cr() {
        let limit = MAX_TEXT_BYTES;
        let wide = "文".repeat(limit / 2 - 1);
        assert_eq!(Utf16Le.encode(&wide).unwrap().len(), limit);
        assert_eq!(Utf16Be.encoded_len(&(wide + "a"), false), Err(TOO_LARGE));
        assert_eq!(
            Utf8Bom.encoded_len(&"a".repeat(limit - 3), false),
            Ok(limit)
        );
        assert_eq!(
            Utf8Bom.encoded_len(&"a".repeat(limit - 2), false),
            Err(TOO_LARGE)
        );
        assert_eq!(Latin1.encode(&"é".repeat(limit)).unwrap().len(), limit);
        assert_eq!(
            Utf16Le.encoded_len(&"\n".repeat(limit / 4), true),
            Err(TOO_LARGE)
        );
        assert!(Document::inspect(vec![b'a'; limit + 1].into()).is_err());
    }
}
