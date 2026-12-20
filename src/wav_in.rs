const MAX_BYTES: usize = 512 * 1024 * 1024;
const MAX_FRAMES: usize = 60_000_000;

#[derive(Debug)]
pub(crate) struct Decoded {
    pub rate: u32,
    pub channels: u16,
    pub samples: Vec<[f32; 2]>,
}

struct Format {
    rate: u32,
    channels: u16,
    width: usize,
    float: bool,
}

// Callers establish the full header or sample width before reading fields.
fn word(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

fn dword(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn format(b: &[u8]) -> Result<Format, String> {
    if b.len() < 16 {
        return Err("Truncated WAV fmt chunk".into());
    }
    let mut tag = word(b);
    let channels = word(&b[2..]);
    let rate = dword(&b[4..]);
    let bits = word(&b[14..]);
    if !matches!(channels, 1 | 2) || rate == 0 {
        return Err("WAV requires mono or stereo and a positive sample rate".into());
    }
    if tag == 0xfffe {
        // WAVE_FORMAT_EXTENSIBLE: only full-width samples and standard layouts.
        if b.len() != 40 || word(&b[16..]) != 22 || word(&b[18..]) != bits {
            return Err("Invalid or unsupported extensible WAV format".into());
        }
        let mask = dword(&b[20..]);
        if mask != 0 && mask != if channels == 1 { 4 } else { 3 } {
            return Err("Unsupported WAV channel mask".into());
        }
        if b[26..] != [0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113] {
            return Err("Unsupported WAV subformat GUID".into());
        }
        tag = word(&b[24..]);
    } else if b.len() != 16 && !(b.len() == 18 && word(&b[16..]) == 0) {
        return Err("Invalid WAV fmt extension".into());
    }
    if !matches!((tag, bits), (1, 16 | 24 | 32) | (3, 32)) {
        return Err("Expected WAV PCM16/24/32 or IEEE float32".into());
    }
    let align = channels * (bits / 8);
    if word(&b[12..]) != align || rate.checked_mul(align.into()) != Some(dword(&b[8..])) {
        return Err("Inconsistent WAV block alignment or byte rate".into());
    }
    Ok(Format {
        rate,
        channels,
        width: usize::from(bits / 8),
        float: tag == 3,
    })
}

fn sample(b: &[u8], float: bool) -> Result<f32, String> {
    if float {
        let x = f32::from_bits(dword(b));
        if !x.is_finite() {
            return Err("Non-finite WAV float sample".into());
        }
        return Ok(x.clamp(-1.0, 1.0));
    }
    // Left-align signed PCM in i32, including the sign bit of packed PCM24.
    let mut bytes = [0; 4];
    bytes[4 - b.len()..].copy_from_slice(b);
    Ok(i32::from_le_bytes(bytes) as f32 / 2_147_483_648.0)
}

fn check_size(bytes: usize) -> Result<(), String> {
    if bytes > MAX_BYTES {
        return Err("WAV input exceeds 512 MiB".into());
    }
    Ok(())
}

fn check_frames(frames: usize, rate: u32) -> Result<(), String> {
    if frames == 0 {
        return Err("Empty WAV data".into());
    }
    if frames > MAX_FRAMES {
        return Err("WAV exceeds 60 million frames".into());
    }
    if frames as u64 > u64::from(rate) * 600 {
        return Err("WAV exceeds 600 seconds".into());
    }
    Ok(())
}

pub(crate) fn decode(bytes: &[u8]) -> Result<Decoded, String> {
    check_size(bytes.len())?;
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("Expected a complete RIFF/WAVE header".into());
    }
    if dword(&bytes[4..]) as usize != bytes.len() - 8 {
        return Err("RIFF size does not match WAV input length".into());
    }
    let mut rest = &bytes[12..];
    let mut fmt = None;
    let mut data = None;
    while !rest.is_empty() {
        if rest.len() < 8 {
            return Err("Truncated WAV chunk header".into());
        }
        let id = &rest[..4];
        let len = dword(&rest[4..]) as usize;
        rest = &rest[8..];
        let chunk = rest.get(..len).ok_or("Truncated WAV chunk payload")?;
        rest = rest
            .get(len + len % 2..)
            .ok_or("Missing WAV chunk padding")?;
        match id {
            b"fmt " if fmt.is_some() => return Err("Duplicate WAV fmt chunk".into()),
            b"fmt " => fmt = Some(format(chunk)?),
            b"data" if fmt.is_none() => return Err("WAV data precedes fmt chunk".into()),
            b"data" if data.is_some() => return Err("Duplicate WAV data chunk".into()),
            b"data" => data = Some(chunk),
            _ => {}
        }
    }
    let Format {
        rate,
        channels,
        width,
        float,
    } = fmt.ok_or("Missing WAV fmt chunk")?;
    let data = data.ok_or("Missing WAV data chunk")?;
    let stride = width * usize::from(channels);
    if data.len() % stride != 0 {
        return Err("Incomplete WAV sample frame".into());
    }
    let frames = data.len() / stride;
    check_frames(frames, rate)?;
    let mut samples = Vec::new();
    samples
        .try_reserve_exact(frames)
        .map_err(|_| "Cannot allocate WAV frames")?;
    for frame in data.chunks_exact(stride) {
        let left = sample(&frame[..width], float)?;
        let right = if channels == 1 {
            left
        } else {
            sample(&frame[width..], float)?
        };
        samples.push([left, right]);
    }
    Ok(Decoded {
        rate,
        channels,
        samples,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seal(b: &mut [u8]) {
        let size = (b.len() - 8) as u32;
        b[4..8].copy_from_slice(&size.to_le_bytes());
    }

    fn wav(tag: u16, bits: u16, channels: u16, rate: u32, data: &[u8]) -> Vec<u8> {
        let mut b = b"RIFF....WAVEfmt \x10\0\0\0".to_vec();
        let align = channels * (bits / 8);
        b.extend(tag.to_le_bytes());
        b.extend(channels.to_le_bytes());
        b.extend(rate.to_le_bytes());
        b.extend((rate * u32::from(align)).to_le_bytes());
        b.extend(align.to_le_bytes());
        b.extend(bits.to_le_bytes());
        b.extend(b"data");
        b.extend((data.len() as u32).to_le_bytes());
        b.extend(data);
        if !data.len().is_multiple_of(2) {
            b.push(0);
        }
        seal(&mut b);
        b
    }

    #[test]
    fn exact_pcm24_mono() {
        let raw = [0, 0, 128, 255, 255, 255, 1, 0, 0, 86, 52, 18, 255, 255, 127];
        let out = decode(&wav(1, 24, 1, 12345, &raw)).unwrap();
        assert_eq!((out.rate, out.channels), (12345, 1));
        let expected = [-8388608, -1, 1, 0x123456, 8388607].map(|x| [x as f32 / 8388608.0; 2]);
        assert_eq!(out.samples, expected);
    }

    #[test]
    fn stereo_pcm_and_float() {
        for (bits, raw) in [
            (16, vec![0, 128, 0, 64]),
            (32, vec![0, 0, 0, 128, 0, 0, 0, 64]),
        ] {
            let out = decode(&wav(1, bits, 2, 1, &raw)).unwrap();
            assert_eq!(out.samples, [[-1.0, 0.5]]);
        }
        let raw = [2.0f32, -0.25].map(f32::to_le_bytes).concat();
        assert_eq!(
            decode(&wav(3, 32, 2, 48000, &raw)).unwrap().samples,
            [[1.0, -0.25]]
        );
        for x in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(decode(&wav(3, 32, 1, 1, &x.to_le_bytes())).is_err());
        }
    }

    #[test]
    fn corrupt_headers_and_truncation() {
        let good = wav(1, 24, 1, 44100, &[0; 3]);
        for n in 0..good.len() {
            assert!(decode(&good[..n]).is_err());
            if n >= 12 {
                let mut short = good[..n].to_vec();
                seal(&mut short);
                assert!(decode(&short).is_err());
            }
        }
        for i in [0, 4, 8, 12, 16, 20, 22, 24, 28, 32, 34, 36, 43] {
            let mut bad = good.clone();
            bad[i] ^= 255;
            assert!(decode(&bad).is_err(), "byte {i}");
        }
        assert!(decode(&wav(1, 16, 1, 0, &[0; 2])).is_err());
        assert!(decode(&wav(1, 16, 2, 1, &[0; 2])).is_err());
        assert!(decode(&wav(1, 16, 1, 1, &[])).is_err());
    }

    #[test]
    fn metadata_padding_and_duplicates() {
        let mut b = wav(1, 16, 1, 1, &[0; 2]);
        b.splice(36..36, *b"JUNK\x01\0\0\0x\0");
        seal(&mut b);
        assert_eq!(decode(&b).unwrap().samples, [[0.0; 2]]);
        b.extend_from_within(46..);
        seal(&mut b);
        assert!(decode(&b).unwrap_err().contains("Duplicate"));
    }

    #[test]
    fn limits_without_large_allocations() {
        assert!(check_size(512 << 20).is_ok());
        assert!(check_size((512 << 20) + 1).is_err());
        assert!(check_frames(60_000_000, 100_000).is_ok());
        assert!(check_frames(60_000_001, 200_000).is_err());
        assert!(decode(&wav(1, 16, 1, 1, &[0; 1200])).is_ok());
        assert!(decode(&wav(1, 16, 1, 1, &[0; 1202])).is_err());
    }
}
