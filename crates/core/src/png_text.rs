//! Text chunks in PNG files: the generation parameters travel inside the image, the way other
//! image tools write them (`tEXt` with keyword `parameters`), without touching the pixels.

/// The eight bytes every PNG starts with.
const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
/// The longest text chunk written.
const MAX_TEXT: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PngTextError {
    #[error("not a PNG file")]
    NotPng,
    #[error("the PNG file is damaged")]
    Damaged,
    #[error("the keyword must be 1-79 Latin-1 letters")]
    BadKeyword,
    #[error("the text is too long")]
    TooLong,
}

fn crc32(bytes: impl IntoIterator<Item = u8>) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// One chunk: its type, its data, and where it starts and ends in the file.
type Chunk<'a> = ([u8; 4], &'a [u8], usize, usize);

/// Splits a PNG into its chunks.
fn chunks(png: &[u8]) -> Result<Vec<Chunk<'_>>, PngTextError> {
    if png.len() < 8 || png[..8] != SIGNATURE {
        return Err(PngTextError::NotPng);
    }
    let mut at = 8;
    let mut found = Vec::new();
    while at < png.len() {
        let header = png.get(at..at + 8).ok_or(PngTextError::Damaged)?;
        let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let kind = [header[4], header[5], header[6], header[7]];
        let end = at.checked_add(12).and_then(|n| n.checked_add(length)).ok_or(PngTextError::Damaged)?;
        let data = png.get(at + 8..at + 8 + length).ok_or(PngTextError::Damaged)?;
        if end > png.len() {
            return Err(PngTextError::Damaged);
        }
        found.push((kind, data, at, end));
        at = end;
        if &kind == b"IEND" {
            break;
        }
    }
    Ok(found)
}

/// Returns the PNG with a `tEXt` chunk (`keyword`, `text`) after the header. An existing chunk
/// with the same keyword is replaced. Text outside Latin-1 is written as `iTXt` (UTF-8).
pub fn add_text(png: &[u8], keyword: &str, text: &str) -> Result<Vec<u8>, PngTextError> {
    if keyword.is_empty() || keyword.len() > 79 || !keyword.chars().all(|c| (' '..='~').contains(&c)) {
        return Err(PngTextError::BadKeyword);
    }
    if text.len() > MAX_TEXT {
        return Err(PngTextError::TooLong);
    }
    let found = chunks(png)?;
    let latin1 = text.chars().all(|c| (c as u32) < 256 && c != '\0');
    let (kind, data): ([u8; 4], Vec<u8>) = if latin1 {
        let mut data = keyword.as_bytes().to_vec();
        data.push(0);
        data.extend(text.chars().map(|c| c as u8));
        (*b"tEXt", data)
    } else {
        // iTXt: keyword, 0, compression flag 0, method 0, empty language, 0, empty translated keyword, 0, UTF-8 text.
        let mut data = keyword.as_bytes().to_vec();
        data.extend([0, 0, 0, 0, 0]);
        data.extend(text.as_bytes());
        (*b"iTXt", data)
    };
    let mut out = Vec::with_capacity(png.len() + data.len() + 12);
    out.extend_from_slice(&SIGNATURE);
    for (index, (chunk_kind, chunk_data, start, end)) in found.iter().enumerate() {
        let same_keyword = (chunk_kind == b"tEXt" || chunk_kind == b"iTXt") && chunk_data.split(|b| *b == 0).next() == Some(keyword.as_bytes());
        if !same_keyword {
            out.extend_from_slice(&png[*start..*end]);
        }
        if index == 0 {
            let length = u32::try_from(data.len()).map_err(|_| PngTextError::TooLong)?;
            out.extend_from_slice(&length.to_be_bytes());
            out.extend_from_slice(&kind);
            out.extend_from_slice(&data);
            out.extend_from_slice(&crc32(kind.iter().copied().chain(data.iter().copied())).to_be_bytes());
        }
    }
    Ok(out)
}

/// Every `tEXt` and uncompressed `iTXt` chunk as (keyword, text).
pub fn read_texts(png: &[u8]) -> Result<Vec<(String, String)>, PngTextError> {
    let mut texts = Vec::new();
    for (kind, data, _, _) in chunks(png)? {
        let Some(split) = data.iter().position(|b| *b == 0) else { continue };
        let keyword: String = data[..split].iter().map(|b| char::from(*b)).collect();
        match &kind {
            b"tEXt" => texts.push((keyword, data[split + 1..].iter().map(|b| char::from(*b)).collect())),
            b"iTXt" => {
                let rest = &data[split + 1..];
                // Compressed iTXt is skipped: we never write it.
                if rest.first() != Some(&0) || rest.len() < 2 {
                    continue;
                }
                let mut parts = rest[2..].splitn(3, |b| *b == 0);
                let (_language, _translated, text) = (parts.next(), parts.next(), parts.next());
                if let Some(text) = text {
                    texts.push((keyword, String::from_utf8_lossy(text).into_owned()));
                }
            }
            _ => {}
        }
    }
    Ok(texts)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A valid 1×1 PNG.
    const PIXEL: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00,
        0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0xCF,
        0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99, 0x3D, 0x1D, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60,
        0x82,
    ];

    #[test]
    fn the_crc_matches_the_png_specification() {
        // The IEND chunk's CRC in every PNG.
        assert_eq!(crc32(*b"IEND"), 0xAE42_6082);
    }

    #[test]
    fn text_written_reads_back_and_rewriting_replaces_instead_of_duplicating() {
        let once = add_text(PIXEL, "parameters", "a fox, Steps: 20").unwrap();
        let twice = add_text(&once, "parameters", "größer: ünïcode").unwrap();
        let texts = read_texts(&twice).unwrap();
        assert_eq!(texts, vec![("parameters".to_owned(), "größer: ünïcode".to_owned())]);
        let emoji = add_text(PIXEL, "superimage", "{\"p\":\"🦊\"}").unwrap();
        assert_eq!(read_texts(&emoji).unwrap()[0].1, "{\"p\":\"🦊\"}");
        // Every chunk still parses, and the file still ends with IEND.
        assert!(chunks(&emoji).unwrap().last().is_some_and(|(kind, ..)| kind == b"IEND"));
    }

    #[test]
    fn damaged_or_foreign_bytes_are_refused() {
        assert_eq!(add_text(b"GIF89a", "k", "t"), Err(PngTextError::NotPng));
        assert_eq!(add_text(&PIXEL[..20], "k", "t"), Err(PngTextError::Damaged));
        assert_eq!(add_text(PIXEL, "", "t"), Err(PngTextError::BadKeyword));
    }
}
