//! Design-unit data from the packaged OpenType faces.
#[derive(Clone, Copy)]
pub(super) struct Metrics {
    pub words: [u16; 24],
    pub weight: u32,
    pub style: u32,
}

impl Metrics {
    pub fn read(data: &[u8], tables: &[(u32, u32, u32)]) -> Option<Self> {
        let table = |tag: &[u8; 4]| {
            let &(_, offset, len) = tables.iter().find(|t| t.0 == u32::from_le_bytes(*tag))?;
            data.get(offset as usize..offset as usize + len as usize)
        };
        let head = table(b"head")?;
        let os = table(b"OS/2")?;
        let hhea = table(b"hhea")?;
        let post = table(b"post")?;
        let word =
            |bytes: &[u8], i| Some(u16::from_be_bytes(bytes.get(i..i + 2)?.try_into().ok()?));
        let flags = word(os, 62)?;
        let typo = flags & 128 != 0;
        let (ascent, descent, gap) = if typo {
            (word(os, 68)?, word(os, 70)?.wrapping_neg(), word(os, 72)?)
        } else {
            let a = word(os, 74)?;
            let d = word(os, 76)?;
            let height = i32::from(word(hhea, 4)? as i16) - i32::from(word(hhea, 6)? as i16)
                + i32::from(word(hhea, 8)? as i16);
            (a, d, (height - i32::from(a) - i32::from(d)).max(0) as u16)
        };
        // DWRITE_FONT_METRICS1 starts with the ten words of DWRITE_FONT_METRICS.
        let words = [
            word(head, 18)?,
            ascent,
            descent,
            gap,
            word(os, 88)?,
            word(os, 86)?,
            word(post, 8)?,
            word(post, 10)?,
            word(os, 28)?,
            word(os, 26)?,
            word(head, 36)?,
            word(head, 42)?,
            word(head, 40)?,
            word(head, 38)?,
            word(os, 14)?,
            word(os, 16)?.wrapping_neg(),
            word(os, 10)?,
            word(os, 12)?,
            word(os, 22)?,
            word(os, 24)?,
            word(os, 18)?,
            word(os, 20)?,
            typo as u16,
            0,
        ];
        Some(Self {
            words,
            weight: word(os, 4)?.into(),
            style: if flags & 1 != 0 { 2 } else { 0 },
        })
    }

    pub fn name(self) -> &'static str {
        match (self.weight >= 600, self.style != 0) {
            (false, false) => "Regular",
            (true, false) => "Bold",
            (false, true) => "Italic",
            (true, true) => "Bold Italic",
        }
    }

    pub fn rank(self, weight: u32, style: u32) -> (bool, u32) {
        (
            (self.style != 0) != (style != 0),
            self.weight.abs_diff(weight),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metrics_follow_tables() {
        let mut bytes = [0u8; 200];
        let tables = [
            (u32::from_le_bytes(*b"head"), 0, 44),
            (u32::from_le_bytes(*b"hhea"), 44, 10),
            (u32::from_le_bytes(*b"post"), 54, 12),
            (u32::from_le_bytes(*b"OS/2"), 66, 90),
        ];
        for (i, n) in [
            (18, 1000i16),
            (48, 810),
            (50, -220),
            (70, 700),
            (128, 1),
            (140, 800),
            (142, 200),
            (152, 450),
            (154, 660),
        ] {
            bytes[i..i + 2].copy_from_slice(&n.to_be_bytes());
        }
        let m = Metrics::read(&bytes, &tables).unwrap();
        assert_eq!(&m.words[..6], &[1000, 800, 200, 30, 660, 450]);
        assert_eq!(m.name(), "Bold Italic");
        assert!(m.rank(700, 1) < m.rank(400, 0));
        assert!(Metrics::read(&bytes[..100], &tables).is_none());
    }
}
