use std::io::Write;

use flate2::{Compression, Decompress, FlushDecompress, Status, write::DeflateEncoder};
use mijia_service::{Error, Result};

pub const DATA: u8 = 5;
pub const MAX_FRAME: usize = 16 * 1024 * 1024;
const MAX_PLAIN: usize = 32 * 1024 * 1024;

pub fn compress(data: &[u8]) -> Result<Vec<u8>> {
    if data.len() > MAX_PLAIN {
        return Err(Error::Invalid("oversized RPC"));
    }
    let mut encoder = DeflateEncoder::new(
        (data.len() as u32).to_le_bytes().to_vec(),
        Compression::default(),
    );
    encoder
        .write_all(data)
        .map_err(|_| Error::Protocol("deflate"))?;
    encoder.finish().map_err(|_| Error::Protocol("deflate"))
}

pub fn decompress(data: &[u8]) -> Result<Vec<u8>> {
    let (length, compressed) = data
        .split_first_chunk::<4>()
        .ok_or(Error::Protocol("deflate header"))?;
    let length = u32::from_le_bytes(*length) as usize;
    if length > MAX_PLAIN || compressed.len() > MAX_FRAME {
        return Err(Error::Protocol("oversized RPC"));
    }
    let mut decoder = Decompress::new(false);
    // One spare byte lets the decoder consume the end marker and detects
    // expansion beyond the authenticated length without unbounded allocation.
    let mut out = Vec::with_capacity(length + 1);
    let status = decoder
        .decompress_vec(compressed, &mut out, FlushDecompress::Finish)
        .map_err(|_| Error::Protocol("deflate"))?;
    if status != Status::StreamEnd
        || decoder.total_in() != compressed.len() as u64
        || out.len() != length
    {
        return Err(Error::Protocol("incomplete or trailing data"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_are_checked_before_allocation() {
        for data in [b"".as_slice(), b"hello", "温度".as_bytes()] {
            let mut encoded = compress(data).unwrap();
            assert_eq!(decompress(&encoded).unwrap(), data);
            encoded.push(0);
            assert!(decompress(&encoded).is_err());
            encoded.truncate(encoded.len() - 2);
            assert!(decompress(&encoded).is_err());
        }
        assert!(decompress(&[255; 4]).is_err());
        assert!(decompress(&[0; 3]).is_err());
    }
}
