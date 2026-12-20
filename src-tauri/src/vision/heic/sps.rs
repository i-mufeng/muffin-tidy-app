//! Cross-check container metadata with the HEVC sequence before asking WIC
//! to allocate or convert pixels. H.265 §§ 7.3.2.2 and E.2.1, single layer,
//! no crop, reference sets, scaling lists or optional PCM syntax.
use anyhow::{ensure, Context, Result};

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}
impl Bits<'_> {
    fn read(&mut self, n: usize) -> Result<u32> {
        let mut result = 0;
        for _ in 0..n {
            let byte = self.data.get(self.pos / 8).context("HEVC 参数不完整")?;
            result = (result << 1) | u32::from((byte >> (7 - self.pos % 8)) & 1);
            self.pos += 1;
        }
        Ok(result)
    }
    fn ue(&mut self) -> Result<u32> {
        let mut n = 0;
        while self.read(1)? == 0 {
            n += 1;
            ensure!(n <= 16, "HEVC 参数超限");
        }
        Ok((1 << n) - 1 + self.read(n)?)
    }
}

pub(super) fn check(payload: &[u8]) -> Result<(u32, u32)> {
    let mut rbsp = Vec::with_capacity(payload.len());
    for (i, &byte) in payload.iter().enumerate() {
        if i >= 2 && payload[i - 2..i] == [0, 0] && byte == 3 {
            ensure!(payload.get(i + 1).is_some_and(|x| *x <= 3), "HEVC 转义不明");
        } else {
            rbsp.push(byte);
        }
    }
    // Exactly one sub-layer: profile_tier_level occupies 96 bits.
    ensure!(rbsp.first() == Some(&1), "HEVC 层级不受支持");
    let mut bits = Bits {
        data: &rbsp,
        pos: 13 * 8,
    };
    ensure!(
        bits.ue()? == 0 && bits.ue()? == 1,
        "仅支持单个 4:2:0 参数集"
    );
    let size = (bits.ue()?, bits.ue()?);
    ensure!(
        bits.read(1)? == 0 && bits.ue()? == 0 && bits.ue()? == 0,
        "仅支持无裁剪的 8 位主图"
    );
    bits.ue()?; // log2_max_pic_order_cnt_lsb_minus4
    bits.read(1)?;
    for _ in 0..9 {
        bits.ue()?;
    } // ordering and coding/transform block parameters
    ensure!(bits.read(1)? == 0, "不支持自定义缩放表");
    bits.read(2)?; // AMP, SAO
    ensure!(
        bits.read(1)? == 0 && bits.ue()? == 0 && bits.read(1)? == 0,
        "HEVC 依赖其他帧"
    );
    bits.read(2)?; // temporal MVP, strong smoothing
                   // Require VUI, no aspect-ratio override or overscan, video signal
                   // present, format unspecified, full range, colour description present.
    ensure!(
        bits.read(9)? == 0b100_110_111 && bits.read(24)? == 0x01_0d_01,
        "HEVC 与容器色彩不一致"
    );
    Ok(size)
}
