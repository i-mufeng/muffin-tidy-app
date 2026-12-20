//! Cross-check H.264 sequence metadata independently of the container.
//! MF sometimes substitutes a default matrix for unsupported VUI values.
//! Only progressive 8-bit 4:2:0 with one unambiguous SPS is eligible.
use super::*;

struct Bits {
    data: Vec<u8>,
    at: usize,
}

impl Bits {
    fn read(&mut self, n: usize) -> Option<u32> {
        let mut out = 0;
        for _ in 0..n {
            out = (out << 1) | u32::from((*self.data.get(self.at / 8)? >> (7 - self.at % 8)) & 1);
            self.at += 1;
        }
        Some(out)
    }
    fn flag(&mut self) -> Option<bool> {
        self.read(1).map(|v| v == 1)
    }
    fn ue(&mut self) -> Option<u32> {
        let mut width = 0;
        while !self.flag()? {
            width += 1;
            if width > 30 {
                return None;
            }
        }
        Some((1 << width) - 1 + self.read(width)?)
    }
}

fn supported(config: &[u8], width: u32, height: u32, full: bool) -> Option<bool> {
    if config.len() < 9 || config[0] != 1 || config[5] & 31 != 1 || config[8] & 0x9f != 7 {
        return None;
    }
    let n = u16::from_be_bytes([config[6], config[7]]) as usize;
    let nal = config.get(9..8 + n)?;
    let mut data = Vec::with_capacity(nal.len());
    for (i, &v) in nal.iter().enumerate() {
        if v == 3 && i >= 2 && nal[i - 2..i] == [0, 0] {
            if *nal.get(i + 1)? > 3 {
                return None;
            }
            continue;
        }
        data.push(v);
    }
    let mut b = Bits { data, at: 0 };
    let profile = b.read(8)?;
    b.read(16)?; // constraints, level
    b.ue()?; // sequence id
    match profile {
        66 | 77 | 88 => {}
        100 => {
            if b.ue()? != 1 || b.ue()? != 0 || b.ue()? != 0 {
                return None;
            }
            b.flag()?;
            if b.flag()? {
                return None;
            } // custom scaling list
        }
        _ => return None,
    }
    b.ue()?; // log2_max_frame_num_minus4
    match b.ue()? {
        0 => {
            b.ue()?;
        }
        1 => {
            b.flag()?;
            b.ue()?;
            b.ue()?;
            let n = b.ue()?;
            if n > 255 {
                return None;
            }
            for _ in 0..n {
                b.ue()?;
            }
        }
        2 => {}
        _ => return None,
    }
    b.ue()?; // max reference frames
    b.flag()?;
    let w = (i64::from(b.ue()?) + 1) * 16;
    let h = (i64::from(b.ue()?) + 1) * 16;
    // Enforce the decode budget before applying any display cropping.
    if !dimensions(u32::try_from(w).ok()?, u32::try_from(h).ok()?) || !b.flag()? {
        return None;
    }
    b.flag()?;
    let mut size = [w, h];
    if b.flag()? {
        for edge in &mut size {
            *edge -= 2 * (i64::from(b.ue()?) + i64::from(b.ue()?));
        }
    }
    if size != [i64::from(width), i64::from(height)] || !b.flag()? {
        return None;
    }
    if b.flag()? {
        match b.read(8)? {
            1 => {}
            255 => {
                let n = b.read(16)?;
                if n == 0 || b.read(16)? != n {
                    return None;
                }
            }
            _ => return None,
        }
    }
    if b.flag()? {
        b.flag()?;
    }
    if !b.flag()? {
        return None;
    }
    b.read(3)?; // video_format
    Some(b.flag()? == full && b.flag()? && b.read(24)? == 0x010101)
}

pub(super) fn validate(config: &[u8], width: u32, height: u32, full: bool) -> Result<()> {
    ensure!(
        supported(config, width, height, full) == Some(true),
        FrameError(media::METADATA)
    );
    Ok(())
}
