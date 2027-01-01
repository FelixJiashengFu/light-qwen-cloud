//! Text files that are not UTF-8. Older Chinese projects often use GBK, and
//! some Windows tools write UTF-16. A file is opened only if it can be
//! written back byte for byte, so an edit never changes the rest of it.
use anyhow::{Context, Result, bail, ensure};
use encoding_rs::GB18030;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Encoding {
    Utf8,
    Gbk,
    Utf16Le,
    Utf16Be,
}

const UNREADABLE: &str = "文件为二进制，或不是 UTF-8、GBK、UTF-16 文本。";

impl Encoding {
    /// Shown after the content, so the model writes matching commands.
    pub(crate) fn note(self) -> Option<&'static str> {
        match self {
            Self::Utf8 => None,
            Self::Gbk => Some("GBK"),
            Self::Utf16Le | Self::Utf16Be => Some("UTF-16"),
        }
    }

    /// A byte order mark stays in the text as U+FEFF and is written back.
    pub(crate) fn decode(bytes: &[u8]) -> Result<(String, Self)> {
        let (text, kind) = match bytes {
            [0xff, 0xfe, ..] => (utf16(bytes, u16::from_le_bytes)?, Self::Utf16Le),
            [0xfe, 0xff, ..] => (utf16(bytes, u16::from_be_bytes)?, Self::Utf16Be),
            _ => match std::str::from_utf8(bytes) {
                Ok(text) => (text.to_owned(), Self::Utf8),
                Err(_) => {
                    let text = GB18030
                        .decode_without_bom_handling_and_without_replacement(bytes)
                        .context(UNREADABLE)?
                        .into_owned();
                    (text, Self::Gbk)
                }
            },
        };
        ensure!(!text.contains('\0'), UNREADABLE);
        if kind != Self::Utf8 {
            ensure!(kind.encode(&text)? == bytes, UNREADABLE);
        }
        Ok((text, kind))
    }

    pub(crate) fn encode(self, text: &str) -> Result<Vec<u8>> {
        Ok(match self {
            Self::Utf8 => text.as_bytes().to_vec(),
            Self::Gbk => {
                let (bytes, _, lost) = GB18030.encode(text);
                if lost {
                    bail!("新内容含有无法用原文件编码保存的字符。");
                }
                bytes.into_owned()
            }
            Self::Utf16Le => text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
            Self::Utf16Be => text.encode_utf16().flat_map(u16::to_be_bytes).collect(),
        })
    }
}

fn utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> Result<String> {
    let (pairs, rest) = bytes.as_chunks::<2>();
    ensure!(rest.is_empty(), UNREADABLE);
    char::decode_utf16(pairs.iter().map(|&pair| unit(pair)))
        .collect::<Result<_, _>>()
        .context(UNREADABLE)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_supported_encoding_survives_unchanged() -> Result<()> {
        let text = "能量 = 27.2 eV\r\n第二行";
        for kind in [Encoding::Utf8, Encoding::Gbk] {
            let bytes = kind.encode(text)?;
            assert_eq!(Encoding::decode(&bytes)?, (text.to_owned(), kind));
        }
        let marked = format!("\u{feff}{text}😀");
        for kind in [Encoding::Utf8, Encoding::Utf16Le, Encoding::Utf16Be] {
            let bytes = kind.encode(&marked)?;
            assert_eq!(Encoding::decode(&bytes)?, (marked.clone(), kind));
        }
        for bytes in [
            &b"a\0b"[..],
            b"\x89PNG\r\n\x1a\n\0",
            b"\xff\xfea",
            b"\xff\xfe\x00\xd8",
            b"ok \x81",
        ] {
            assert!(Encoding::decode(bytes).is_err(), "{bytes:?}");
        }
        Ok(())
    }
}
