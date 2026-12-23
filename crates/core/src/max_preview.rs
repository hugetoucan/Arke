//! Read only the saved raster in the 3ds Max summary. Never play a metafile.
use std::io::{self, Read, Seek, SeekFrom};

const LIMIT: usize = 8 * 1024 * 1024;

// Bound total IO including allocation tables and directory walks in a damaged CFB.
struct Budget<R>(R, usize);

impl<R: Seek> Seek for Budget<R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.0.seek(pos)
    }
}

impl<R: Read> Read for Budget<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let len = buf.len().min(self.1);
        let n = self.0.read(&mut buf[..len])?;
        self.1 -= n;
        Ok(n)
    }
}

pub(super) fn bitmap(reader: impl Read + Seek) -> Option<Vec<u8>> {
    let mut doc = cfb::CompoundFile::open(Budget(reader, 2 * LIMIT)).ok()?;
    let mut stream = doc.open_stream("/\u{5}SummaryInformation").ok()?;
    if stream.len() > LIMIT as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).ok()?;
    summary(&bytes)
}

fn word(data: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(data.get(at..)?.get(..4)?.try_into().ok()?) as usize)
}

fn summary(data: &[u8]) -> Option<Vec<u8>> {
    if !data.starts_with(&[0xfe, 0xff]) || word(data, 24)? != 1 {
        return None;
    }
    let section = data.get(word(data, 44)?..)?;
    let section = section.get(..word(section, 0)?)?;
    let count = word(section, 4)?;
    if count > 4096 {
        return None;
    }
    let props = section.get(8..8 + count * 8)?;
    // PIDSI_THUMBNAIL, VT_CF, Windows clipboard, CF_METAFILEPICT.
    let prop = props.chunks_exact(8).find(|p| word(p, 0) == Some(17))?;
    let value = section.get(word(prop, 4)?..)?;
    if word(value, 0)? != 71 {
        return None;
    }
    let clip = value.get(8..)?.get(..word(value, 4)?)?;
    if !clip.starts_with(&[255, 255, 255, 255, 3, 0, 0, 0]) {
        return None;
    }
    let wmf = clip.get(16..)?;
    if !wmf.starts_with(&[1, 0, 9, 0]) {
        return None;
    }
    let record = wmf.get(18..)?;
    let record = record.get(..word(record, 0)?.checked_mul(2)?)?;
    // META_STRETCHDIB with SRCCOPY. The first 28 bytes are record parameters.
    if record.get(4..10)? != [0x43, 0x0f, 0x20, 0, 0xcc, 0] {
        return None;
    }
    bmp(record.get(28..)?)
}

fn bmp(dib: &[u8]) -> Option<Vec<u8>> {
    let width = word(dib, 4)?;
    let height = word(dib, 8)?;
    if word(dib, 0)? != 40
        || !(1..=4096).contains(&width)
        || !(1..=4096).contains(&height)
        || dib.get(12..20)? != [1, 0, 24, 0, 0, 0, 0, 0]
        || word(dib, 32)? != 0
    {
        return None;
    }
    let dib = dib.get(..40 + (width * 3).next_multiple_of(4) * height)?;
    let mut out = b"BM".to_vec();
    out.extend_from_slice(&u32::try_from(14 + dib.len()).ok()?.to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0, 54, 0, 0, 0]);
    out.extend_from_slice(dib);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_dib_and_truncated_data() {
        let mut dib = [0u8; 44];
        dib[0] = 40;
        dib[4] = 1;
        dib[8] = 1;
        dib[12] = 1;
        dib[14] = 24;
        dib[40] = 255;
        assert_eq!(
            crate::thumbs::decode_thumbnail(&bmp(&dib).unwrap(), 64)
                .unwrap()
                .rgba,
            [0, 0, 255, 255]
        );
        for i in 0..dib.len() {
            assert!(bmp(&dib[..i]).is_none());
        }
        dib[7] = 255;
        assert!(bmp(&dib).is_none());
        assert!(bitmap(io::Cursor::new([0u8; 512])).is_none());
    }

    #[test]
    fn summary_in_compound_file() {
        use std::io::Write;
        let mut bytes = vec![0u8; 178];
        bytes[..2].copy_from_slice(&[0xfe, 0xff]);
        for (offset, number) in [
            (24, 1u32),
            (44, 48),
            (48, 130),
            (52, 1),
            (56, 17),
            (60, 16),
            (64, 71),
            (68, 106),
            (72, u32::MAX),
            (76, 3),
            (88, 0x90001),
            (106, 36),
            (134, 40),
            (138, 1),
            (142, 1),
            (146, 0x00180001),
        ] {
            bytes[offset..offset + 4].copy_from_slice(&number.to_le_bytes());
        }
        bytes[110..116].copy_from_slice(&[0x43, 0x0f, 0x20, 0, 0xcc, 0]);
        bytes[174..178].copy_from_slice(&[1, 2, 3, 0]);
        let mut file = io::Cursor::new(Vec::new());
        {
            let mut doc = cfb::CompoundFile::create(&mut file).unwrap();
            doc.create_stream("/\u{5}SummaryInformation")
                .unwrap()
                .write_all(&bytes)
                .unwrap();
        }
        file.set_position(0);
        assert_eq!(&bitmap(file).unwrap()[54..], &[1, 2, 3, 0]);
        for i in 0..bytes.len() {
            assert!(summary(&bytes[..i]).is_none());
        }
        bytes[110] = 0;
        assert!(summary(&bytes).is_none());
    }

    #[test]
    #[ignore = "requires a local list of sample paths"]
    fn local_design_samples() {
        let paths =
            std::fs::read_to_string(std::env::var_os("ARKE_DESIGN_SAMPLES").unwrap()).unwrap();
        let mut total = 0;
        let mut shown = 0;
        for path in paths.lines().filter(|p| {
            p.to_ascii_lowercase().ends_with(".max") || p.to_ascii_lowercase().ends_with(".psd")
        }) {
            total += 1;
            if let Some(pic) = crate::thumbs::design_thumbnail(
                &crate::RealFs,
                path.as_ref(),
                if path.to_ascii_lowercase().ends_with(".psd") {
                    crate::filetype::DesignFile::Photoshop
                } else {
                    crate::filetype::DesignFile::Max
                },
                256,
            ) {
                assert!(!pic.rgba.is_empty());
                shown += 1;
            }
        }
        println!("Design thumbnails decoded: {shown}/{total}");
        assert!(shown > 0);
    }
}
