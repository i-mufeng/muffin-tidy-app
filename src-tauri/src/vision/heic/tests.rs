use super::*;
// pillow-heif 1.9.0 / libheif 1.23.7, 96x64 lossily encoded red,
// green, blue and white quadrants. EXIF orientations 2 and 6 on copies.
const PLAIN: &[u8] = include_bytes!("quadrants.heic");
const MIRROR: &[u8] = include_bytes!("mirror.heic");
const ROTATE: &[u8] = include_bytes!("rotate.heic");

#[test]
fn single_primary_sdr_and_matching_orientation() -> Result<()> {
    for (bytes, orientation) in [(PLAIN, 1), (MIRROR, 2), (ROTATE, 6)] {
        let item = inspect(bytes)?;
        assert_eq!(item.size, (96, 64));
        assert_eq!(item.orientation, orientation);
        for i in 0..bytes.len() {
            assert!(inspect(&bytes[..i]).is_err());
        }
    }
    Ok(())
}

#[test]
fn ambiguous_colour_direction_or_primary_stays_local() {
    for (file, tag, offset, value) in [
        (PLAIN, "pitm", 5, 2),
        (PLAIN, "ispe", 4, 255),
        (PLAIN, "hvcC", 17, 250),
        (PLAIN, "nclx", 3, 16),
        (PLAIN, "nclx", 3, 18),
        (PLAIN, "nclx", 5, 6),
        (PLAIN, "nclx", 1, 9),
        (PLAIN, "pixi", 6, 10),
        (PLAIN, "iinf", 5, 2),
        (PLAIN, "ipma", 10, 5),
        (PLAIN, "iloc", 5, 0),
        (ROTATE, "irot", 0, 2),
        (MIRROR, "imir", 0, 0),
        (ROTATE, "MM", 19, 2),
    ] {
        let mut bytes = file.to_vec();
        let begin = bytes
            .windows(tag.len())
            .position(|x| x == tag.as_bytes())
            .unwrap()
            + tag.len();
        bytes[begin + offset] = value;
        assert!(inspect(&bytes).is_err(), "{tag}");
    }
    // A bitstream with a conflicting VUI transfer cannot rely on the
    // container's sRGB declaration. The size check is independent too.
    let mut mismatch = PLAIN.to_vec();
    let i = mismatch
        .windows(5)
        .position(|b| b == [0x6e, 0x02, 0x1a, 0x02, 0x08])
        .unwrap();
    mismatch[i + 2] = 0x20;
    assert!(inspect(&mismatch).is_err());
    let mut movie = PLAIN.to_vec();
    movie.extend_from_slice(b"\0\0\0\x08mpvd");
    assert!(inspect(&movie).is_err());
}

#[test]
#[cfg(windows)]
#[ignore = "requires Windows HEIF and HEVC extensions"]
fn wic_colours_and_orientation() -> Result<()> {
    for (file, size, expected) in [
        (PLAIN, (96, 64), [0, 1, 2, 3]),
        (MIRROR, (96, 64), [1, 0, 3, 2]),
        (ROTATE, (64, 96), [2, 0, 3, 1]),
    ] {
        let rgb = decode(file)?;
        assert_eq!(rgb.dimensions(), size);
        let (w, h) = size;
        let values = [
            [235u8, 40, 34],
            [23, 221, 36],
            [21, 67, 235],
            [239, 243, 245],
        ];
        for ((x, y), i) in [
            (w / 4, h / 4),
            (3 * w / 4, h / 4),
            (w / 4, 3 * h / 4),
            (3 * w / 4, 3 * h / 4),
        ]
        .into_iter()
        .zip(expected)
        {
            let p = rgb.get_pixel(x, y);
            assert!(p.0.iter().zip(values[i]).all(|(&a, b)| a.abs_diff(b) <= 4));
        }
    }
    Ok(())
}
