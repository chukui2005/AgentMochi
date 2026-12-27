//! Seekable 200% sprite caches. Both formats use premultiplied BGRA at 12 fps.
//! v2 has fixed-size records. v3 stores a 16-byte header, 180 little-endian
//! u32 record lengths, CRC32(header + lengths), then records. Each v3 record
//! is CRC32(original pixels) followed by one independent zlib stream.
use flate2::{Compression, Decompress, FlushDecompress, Status, write::ZlibEncoder};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
};

pub const SIDE: u32 = 336;
pub const COUNT: usize = 60;
pub const TOTAL: usize = 3 * COUNT;
pub const V2_HEADER: &[u8; 16] = b"AMHD\x02\0P\x01P\x01<\0\x88\x13\x03\0";
pub const HEADER: &[u8; 16] = b"AMHD\x03\0P\x01P\x01<\0\x88\x13\x03\0";
pub const BYTES: usize = SIDE as usize * SIDE as usize * 4;
const PLANE: usize = BYTES / 4;
const V2_RECORD: usize = 4 + BYTES;
pub const V2_LENGTH: usize = V2_HEADER.len() + TOTAL * V2_RECORD;
const INDEX: usize = HEADER.len() + TOTAL * 4;
const START: usize = INDEX + 4;
// Allow deflate block and zlib overhead even for incompressible noise.
const MAX_RECORD: usize = BYTES + 4096;

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid HD sprite cache")
}

fn valid(pixels: &[u8]) -> bool {
    pixels.len() == BYTES
        && pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|[b, g, r, a]| b.max(g).max(r) <= a)
}

// Store the horizontal differences of B-G, G, R-G and A in four planes.
// All arithmetic is modulo 256, including at translucent edges. The left
// predictor resets at every scanline. No frame depends on its predecessor.
fn filter(pixels: &[u8]) -> Vec<u8> {
    let mut planes = vec![0; BYTES];
    for (y, row) in pixels
        .as_chunks::<{ SIDE as usize * 4 }>()
        .0
        .iter()
        .enumerate()
    {
        let mut left = [0u8; 4];
        for (x, &[b, g, r, a]) in row.as_chunks::<4>().0.iter().enumerate() {
            let current = [b.wrapping_sub(g), g, r.wrapping_sub(g), a];
            let i = y * SIDE as usize + x;
            for c in 0..4 {
                planes[c * PLANE + i] = current[c].wrapping_sub(left[c]);
            }
            left = current;
        }
    }
    planes
}

fn unfilter(planes: &[u8]) -> Vec<u8> {
    let mut pixels = vec![0; BYTES];
    for (y, row) in pixels
        .as_chunks_mut::<{ SIDE as usize * 4 }>()
        .0
        .iter_mut()
        .enumerate()
    {
        let mut left = [0u8; 4];
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let i = y * SIDE as usize + x;
            for c in 0..4 {
                left[c] = left[c].wrapping_add(planes[c * PLANE + i]);
            }
            let [b, g, r, a] = left;
            *pixel = [b.wrapping_add(g), g, r.wrapping_add(g), a];
        }
    }
    pixels
}

fn inflate(compressed: &[u8]) -> io::Result<Vec<u8>> {
    // One spare byte detects oversized streams without ever growing the buffer.
    let mut planes = vec![0; BYTES + 1];
    let mut decoder = Decompress::new(true);
    let status = decoder
        .decompress(compressed, &mut planes, FlushDecompress::Finish)
        .map_err(|_| invalid())?;
    if status != Status::StreamEnd
        || decoder.total_in() != compressed.len() as u64
        || decoder.total_out() != BYTES as u64
    {
        return Err(invalid());
    }
    Ok(unfilter(&planes[..BYTES]))
}

pub struct Reader {
    file: File,
    version: u8,
    offsets: [u64; TOTAL + 1],
}

impl Reader {
    pub fn open(mut file: File) -> io::Result<Self> {
        file.rewind()?;
        let mut header = [0; 16];
        file.read_exact(&mut header)?;
        let mut offsets = [0; TOTAL + 1];
        if &header == V2_HEADER {
            for (i, offset) in offsets.iter_mut().enumerate() {
                *offset = (header.len() + i * V2_RECORD) as u64;
            }
        } else if &header == HEADER {
            let mut index = [0; INDEX];
            index[..header.len()].copy_from_slice(&header);
            file.read_exact(&mut index[header.len()..])?;
            let mut checksum = [0; 4];
            file.read_exact(&mut checksum)?;
            if crc32fast::hash(&index) != u32::from_le_bytes(checksum) {
                return Err(invalid());
            }
            offsets[0] = START as u64;
            for (i, &bytes) in index[header.len()..].as_chunks::<4>().0.iter().enumerate() {
                let len = u32::from_le_bytes(bytes) as usize;
                if !(5..=MAX_RECORD).contains(&len) {
                    return Err(invalid());
                }
                offsets[i + 1] = offsets[i] + len as u64;
            }
        } else {
            return Err(invalid());
        }
        if offsets[TOTAL] != file.metadata()?.len() {
            return Err(invalid());
        }
        Ok(Self {
            file,
            version: header[4],
            offsets,
        })
    }

    pub fn version(&self) -> u8 {
        self.version
    }

    pub fn frame(&mut self, index: usize) -> io::Result<Vec<u8>> {
        if index >= TOTAL {
            return Err(invalid());
        }
        let start = self.offsets[index];
        self.file.seek(SeekFrom::Start(start))?;
        let mut checksum = [0; 4];
        self.file.read_exact(&mut checksum)?;
        let mut raw = vec![0; (self.offsets[index + 1] - start) as usize - 4];
        self.file.read_exact(&mut raw)?;
        let pixels = if self.version == 2 {
            raw
        } else {
            inflate(&raw)?
        };
        if crc32fast::hash(&pixels) != u32::from_le_bytes(checksum) || !valid(&pixels) {
            return Err(invalid());
        }
        Ok(pixels)
    }
}

/// Install-time validation reads all records, one at a time. The normal player
/// keeps the existing seekable reader and its short prefetch queue.
pub fn verify_download(
    file: File,
    progress: &agentmochi_core::sprites::Transfer,
) -> agentmochi_core::sprites::Result<()> {
    use agentmochi_core::sprites::Problem;
    progress.check()?;
    let mut reader = Reader::open(file).map_err(|_| Problem::Invalid)?;
    if reader.version() != 3 {
        return Err(Problem::Invalid);
    }
    for i in 0..TOTAL {
        progress.check()?;
        reader.frame(i).map_err(|_| Problem::Invalid)?;
    }
    progress.check()
}

pub struct Writer<W> {
    out: W,
    index: [u8; INDEX],
    count: usize,
}

impl<W: Write + Seek> Writer<W> {
    /// Start with an empty file. Publish it only after finish succeeds.
    pub fn new(mut out: W) -> io::Result<Self> {
        if out.seek(SeekFrom::End(0))? != 0 {
            return Err(invalid());
        }
        out.write_all(&[0; START])?;
        let mut index = [0; INDEX];
        index[..HEADER.len()].copy_from_slice(HEADER);
        Ok(Self {
            out,
            index,
            count: 0,
        })
    }

    pub fn push(&mut self, pixels: &[u8]) -> io::Result<()> {
        if self.count == TOTAL || !valid(pixels) {
            return Err(invalid());
        }
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&filter(pixels))?;
        let compressed = encoder.finish()?;
        let len = compressed.len() + 4;
        if len > MAX_RECORD {
            return Err(invalid());
        }
        let start = HEADER.len() + self.count * 4;
        self.index[start..start + 4].copy_from_slice(&(len as u32).to_le_bytes());
        self.out.write_all(&crc32fast::hash(pixels).to_le_bytes())?;
        self.out.write_all(&compressed)?;
        self.count += 1;
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<()> {
        if self.count != TOTAL {
            return Err(invalid());
        }
        self.out.rewind()?;
        self.out.write_all(&self.index)?;
        self.out
            .write_all(&crc32fast::hash(&self.index).to_le_bytes())?;
        self.out.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(i: usize) -> Vec<u8> {
        // Exercise transparent rows, wrapped colour differences and row boundaries.
        let mut pixels = vec![0; BYTES];
        let row = SIDE as usize * 4;
        pixels[..4].copy_from_slice(&[i as u8, 212, 0, 212]);
        pixels[row - 4..row].copy_from_slice(&[255, 0, 128, 255]);
        pixels[row..row + 4].copy_from_slice(&[1, 1, 1, 1]);
        pixels[BYTES - 4..].copy_from_slice(&[0, 0, i as u8, 255]);
        pixels
    }

    #[test]
    fn v3_reads_each_clip_out_of_order_and_checks_integrity() {
        let mut file = tempfile::tempfile().unwrap();
        let mut writer = Writer::new(&mut file).unwrap();
        for i in 0..TOTAL {
            writer.push(&sample(i)).unwrap();
        }
        assert!(writer.push(&sample(0)).is_err());
        writer.finish().unwrap();
        let len = file.metadata().unwrap().len();
        assert!(len < V2_LENGTH as u64 / 10);
        let open = || Reader::open(file.try_clone().unwrap());
        let mut reader = open().unwrap();
        assert_eq!(reader.version(), 3);
        for i in [179, 59, 60, 120, 119, 0] {
            assert_eq!(reader.frame(i).unwrap(), sample(i));
        }
        assert!(reader.frame(TOTAL).is_err());
        // A bad checksum prevents playback of the damaged frame alone.
        let mut corrupt = file.try_clone().unwrap();
        corrupt.seek(SeekFrom::Start(reader.offsets[1])).unwrap();
        let wrong = !crc32fast::hash(&sample(1));
        corrupt.write_all(&wrong.to_le_bytes()).unwrap();
        assert!(reader.frame(1).is_err());
        let transfer = agentmochi_core::sprites::Transfer::default();
        assert_eq!(
            verify_download(file.try_clone().unwrap(), &transfer),
            Err(agentmochi_core::sprites::Problem::Invalid)
        );
        assert_eq!(reader.frame(2).unwrap(), sample(2));
        corrupt.set_len(len + 1).unwrap();
        assert!(open().is_err());
        corrupt.set_len(len - 1).unwrap();
        assert!(open().is_err());
        corrupt.set_len(len).unwrap();
        // Swap two lengths by compensating increments: total length is intact.
        let mut index = [0u8; INDEX];
        corrupt.rewind().unwrap();
        corrupt.read_exact(&mut index).unwrap();
        let pos = HEADER.len();
        let n = (reader.offsets[1] - reader.offsets[0]) as u32;
        let m = (reader.offsets[2] - reader.offsets[1]) as u32;
        index[pos..pos + 4].copy_from_slice(&(n + 1).to_le_bytes());
        index[pos + 4..pos + 8].copy_from_slice(&(m - 1).to_le_bytes());
        corrupt.rewind().unwrap();
        corrupt.write_all(&index).unwrap();
        assert!(open().is_err());
        assert_eq!(
            verify_download(file.try_clone().unwrap(), &transfer),
            Err(agentmochi_core::sprites::Problem::Invalid)
        );
        // Invalid lengths must be rejected even with a matching index CRC.
        for bad in [0, 4, u32::MAX] {
            index[pos..pos + 4].copy_from_slice(&bad.to_le_bytes());
            corrupt.rewind().unwrap();
            corrupt.write_all(&index).unwrap();
            corrupt
                .write_all(&crc32fast::hash(&index).to_le_bytes())
                .unwrap();
            assert!(open().is_err());
        }
    }

    #[test]
    fn writer_rejects_incomplete_or_invalid_frames() {
        let mut file = tempfile::tempfile().unwrap();
        let mut writer = Writer::new(&mut file).unwrap();
        assert!(writer.push(&[0; 4]).is_err());
        let mut pixels = sample(1);
        pixels[3] = 0;
        assert!(writer.push(&pixels).is_err());
        assert!(writer.finish().is_err());
        assert!(Writer::new(&mut file).is_err());
        assert!(Reader::open(file).is_err());
    }

    #[test]
    fn zlib_requires_one_exact_frame() {
        let compress = |len| {
            let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
            enc.write_all(&vec![0; len]).unwrap();
            enc.finish().unwrap()
        };
        for len in [BYTES - 1, BYTES + 1, BYTES * 2] {
            assert!(inflate(&compress(len)).is_err());
        }
        let mut stream = compress(BYTES);
        assert!(inflate(&stream[..stream.len() - 1]).is_err());
        stream.push(0);
        assert!(inflate(&stream).is_err());
    }
}
