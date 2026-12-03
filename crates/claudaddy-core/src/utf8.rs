/// Incremental streaming UTF-8 decoder for PTY and VM serial console byte chunks.
///
/// Prevents multi-byte UTF-8 characters (Chinese CJK 3-byte, Emoji 4-byte) split
/// across arbitrary OS `read()` boundaries from corrupting into `\u{FFFD}` replacement glyphs.
#[derive(Debug, Default, Clone)]
pub struct Utf8StreamDecoder {
    pending: Vec<u8>,
}

impl Utf8StreamDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Push a chunk of raw bytes and return all complete valid UTF-8 text (replacing truly
    /// invalid byte sequences with U+FFFD while retaining an incomplete trailing sequence
    /// of up to 3 bytes for the next chunk).
    pub fn push(&mut self, bytes: &[u8]) -> String {
        if bytes.is_empty() {
            return String::new();
        }
        self.pending.extend_from_slice(bytes);

        let mut out = String::new();
        let mut offset = 0usize;

        while offset < self.pending.len() {
            match std::str::from_utf8(&self.pending[offset..]) {
                Ok(valid) => {
                    out.push_str(valid);
                    offset = self.pending.len();
                }
                Err(err) => {
                    let valid_len = err.valid_up_to();
                    if valid_len > 0 {
                        // SAFETY: `from_utf8` guarantees bytes[..valid_len] are valid UTF-8.
                        let valid =
                            std::str::from_utf8(&self.pending[offset..offset + valid_len])
                                .unwrap_or("");
                        out.push_str(valid);
                        offset += valid_len;
                    }
                    if let Some(invalid_len) = err.error_len() {
                        // Definitely invalid UTF-8 sequence, not an incomplete tail.
                        out.push('\u{FFFD}');
                        offset += invalid_len;
                    } else {
                        // Incomplete multi-byte sequence at the end of buffer: wait for next chunk.
                        break;
                    }
                }
            }
        }

        if offset > 0 {
            self.pending.drain(..offset);
        }
        out
    }

    /// Flush any remaining incomplete bytes on stream EOF.
    pub fn finish(&mut self) -> String {
        if self.pending.is_empty() {
            return String::new();
        }
        let s = String::from_utf8_lossy(&self.pending).into_owned();
        self.pending.clear();
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_chinese_and_emoji_split_byte_by_byte() {
        let sample = "你好 ClauDaddy 🚀 中文终端测试 🎉 完毕！";
        let mut dec = Utf8StreamDecoder::new();
        let mut assembled = String::new();

        for b in sample.as_bytes() {
            assembled.push_str(&dec.push(&[*b]));
        }
        assembled.push_str(&dec.finish());

        assert_eq!(assembled, sample);
        assert!(!assembled.contains('\u{FFFD}'));
    }

    #[test]
    fn recovers_from_invalid_bytes_without_dropping_following_chinese() {
        let mut raw = Vec::new();
        raw.extend_from_slice("前".as_bytes());
        raw.push(0xFF);
        raw.extend_from_slice("后".as_bytes());

        let mut dec = Utf8StreamDecoder::new();
        let mut out = String::new();
        for chunk in raw.chunks(2) {
            out.push_str(&dec.push(chunk));
        }
        out.push_str(&dec.finish());

        assert_eq!(out, "前\u{FFFD}后");
    }
}
