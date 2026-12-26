use super::{invalid, take, word, Result};
use std::borrow::Cow;

pub struct Texture<'a> {
    pub width: u16,
    pub height: u16,
    pub pixels: Cow<'a, [u8]>,
}

impl<'a> Texture<'a> {
    pub fn read(mut data: &'a [u8]) -> Result<Self> {
        if take(&mut data, 20)? != b"Texture             " {
            return Err(invalid());
        }
        let size = word(&mut data)? as usize;
        let mut header = take(&mut data, size.checked_sub(24).ok_or_else(invalid)?)?;
        let format = word(&mut header)?;
        let flags = word(&mut header)?;
        let len = word(&mut header)? as usize;
        let dimensions = word(&mut header)?;
        let width = dimensions as u16;
        let height = (dimensions >> 16) as u16;
        if format != 0x4000 || flags & 1 != 0 || width == 0 || height == 0 {
            return Err(std::io::ErrorKind::Unsupported.into());
        }
        let expected = (width as usize * height as usize)
            .checked_mul(4)
            .ok_or_else(invalid)?;
        let body = take(&mut header, len)?;
        let pixels = if let Some(stream) = body.strip_prefix(b"LZ77") {
            Cow::Owned(expand(stream, expected)?)
        } else if body.len() == expected {
            Cow::Borrowed(body)
        } else {
            return Err(invalid());
        };
        Ok(Self {
            width,
            height,
            pixels,
        })
    }
}

pub(crate) fn expand(mut stream: &[u8], expected: usize) -> Result<Vec<u8>> {
    if word(&mut stream)? as usize != expected {
        return Err(invalid());
    }
    let count = word(&mut stream)? as usize;
    let start = word(&mut stream)? as usize;
    let bits = take(&mut stream, start.checked_sub(16).ok_or_else(invalid)?)?;
    if count.div_ceil(8) > bits.len()
        || count > stream.len()
        || expected > count.saturating_mul(258)
    {
        return Err(invalid());
    }
    let mut out = Vec::new();
    out.try_reserve_exact(expected).map_err(|_| invalid())?;
    for i in 0..count {
        if out.len() == expected {
            return Err(invalid());
        }
        if bits[i / 8] & (128 >> (i % 8)) == 0 {
            out.push(take(&mut stream, 1)?[0]);
        } else {
            let pair = take(&mut stream, 2)?;
            let distance = pair[0] as usize;
            let length = pair[1] as usize + 3;
            if distance == 0 || distance > out.len() || length > expected - out.len() {
                return Err(invalid());
            }
            // Repeated runs can read bytes produced by this same command.
            for _ in 0..length {
                out.push(out[out.len() - distance]);
            }
        }
    }
    if out.len() != expected {
        return Err(invalid());
    }
    Ok(out)
}
