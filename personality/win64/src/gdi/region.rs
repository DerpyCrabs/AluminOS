//! GDI regions as non-overlapping horizontal bands, in RGNDATA order.
use super::{GdiState, RECT};
use alloc::{collections::BTreeMap, vec::Vec};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Region(Vec<RECT>);

const LIMIT: i32 = 1 << 26;
const MAX_PIECES: usize = 65536;

impl RECT {
    pub fn offset(self, x: i32, y: i32) -> Option<Self> {
        Some(Self {
            left: self.left.checked_add(x)?,
            right: self.right.checked_add(x)?,
            top: self.top.checked_add(y)?,
            bottom: self.bottom.checked_add(y)?,
        })
    }
    fn valid(self) -> bool {
        [self.left, self.right, self.top, self.bottom]
            .iter()
            .all(|n| (-LIMIT..LIMIT).contains(n))
    }
}

impl Region {
    pub fn rect(r: RECT) -> Option<Self> {
        if !r.valid() {
            return None;
        }
        let mut region = Self::default();
        if r.left != r.right && r.top != r.bottom {
            region.0.push(RECT {
                left: r.left.min(r.right),
                right: r.left.max(r.right),
                top: r.top.min(r.bottom),
                bottom: r.top.max(r.bottom),
            });
        }
        Some(region)
    }

    pub fn rectangles(&self) -> &[RECT] {
        &self.0
    }

    pub fn bounds(&self) -> Option<RECT> {
        self.0.iter().copied().reduce(|a, b| RECT {
            left: a.left.min(b.left),
            top: a.top.min(b.top),
            right: a.right.max(b.right),
            bottom: a.bottom.max(b.bottom),
        })
    }

    pub fn complexity(&self) -> i32 {
        match self.0.len() {
            0 => 1,
            1 => 2,
            _ => 3,
        }
    }

    pub fn offset(&mut self, x: i32, y: i32) -> Option<i32> {
        if let Some(bounds) = self.bounds()
            && !bounds.offset(x, y)?.valid()
        {
            return None;
        }
        for r in &mut self.0 {
            *r = r.offset(x, y)?;
        }
        Some(self.complexity())
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        let i = self.0.partition_point(|r| r.bottom <= y);
        self.0[i..]
            .iter()
            .take_while(|r| r.top <= y && r.left <= x)
            .any(|r| x < r.right)
    }

    pub fn from_rects(rects: &[RECT]) -> Option<Self> {
        if rects.len() > MAX_PIECES
            || rects
                .iter()
                .any(|r| !r.valid() || r.left >= r.right || r.top >= r.bottom)
        {
            return None;
        }
        Self::sweep(rects, &[], 2)
    }

    pub fn combine(&self, other: &Self, mode: i32) -> Option<Self> {
        match mode {
            5 => Some(self.clone()),
            1..=4 => Self::sweep(&self.0, &other.0, mode),
            _ => None,
        }
    }

    fn sweep(a: &[RECT], b: &[RECT], mode: i32) -> Option<Self> {
        let mut edges = Vec::with_capacity(2 * (a.len() + b.len()));
        for (src, set) in [a, b].iter().enumerate() {
            for r in *set {
                edges.push((r.top, r.left, r.right, src, 1));
                edges.push((r.bottom, r.left, r.right, src, -1));
            }
        }
        edges.sort_unstable_by_key(|e| e.0);
        let mut active = BTreeMap::<i32, [i32; 2]>::new();
        let mut out = Vec::<RECT>::new();
        let mut band = Vec::new();
        let mut previous = 0;
        let mut edges = edges.into_iter().peekable();
        while let Some((top, left, right, src, d)) = edges.next() {
            for (x, delta) in [(left, d), (right, -d)] {
                let edge = active.entry(x).or_default();
                edge[src] += delta;
                if *edge == [0, 0] {
                    active.remove(&x);
                }
            }
            let Some(&(bottom, ..)) = edges.peek() else {
                break;
            };
            if bottom == top {
                continue;
            }
            band.clear();
            let [mut n, mut m] = [0i32; 2];
            let mut start = None;
            for (&x, &[da, db]) in &active {
                n += da;
                m += db;
                let inside = match mode {
                    1 => n > 0 && m > 0,
                    2 => n > 0 || m > 0,
                    3 => (n > 0) ^ (m > 0),
                    4 => n > 0 && m == 0,
                    _ => return None,
                };
                if inside {
                    start.get_or_insert(x);
                } else if let Some(left) = start.take() {
                    band.push(RECT {
                        left,
                        top,
                        right: x,
                        bottom,
                    })
                }
            }
            if out.len() - previous == band.len()
                && out[previous..]
                    .iter()
                    .zip(&band)
                    .all(|(p, r)| p.bottom == top && p.left == r.left && p.right == r.right)
            {
                for p in &mut out[previous..] {
                    p.bottom = bottom;
                }
            } else {
                if out.len() + band.len() > MAX_PIECES {
                    return None;
                }
                previous = out.len();
                out.extend_from_slice(&band);
            }
        }
        Some(Self(out))
    }
}

impl GdiState {
    pub fn create_region(&mut self, region: Region) -> u64 {
        if self.next_region >= 0x4970_0000 {
            return 0;
        }
        let id = self.next_region;
        self.next_region += 1;
        self.regions.insert(id, region);
        id
    }

    pub fn combine_region(&mut self, dst: u64, a: u64, b: u64, mode: i32) -> Option<i32> {
        let left = self.regions.get(&a)?;
        let right = if mode == 5 {
            left
        } else {
            self.regions.get(&b)?
        };
        let result = left.combine(right, mode)?;
        let complexity = result.complexity();
        *self.regions.get_mut(&dst)? = result;
        Some(complexity)
    }

    pub fn device_region(&self, hdc: u64) -> Option<Region> {
        let s = self.surface(self.dc_target(hdc)?)?;
        Region::rect(RECT {
            left: 0,
            top: 0,
            right: s.width as i32,
            bottom: s.height as i32,
        })
    }

    pub fn visible_region(&self, hdc: u64) -> Option<Region> {
        let bounds = self.device_region(hdc)?;
        match &self.dcs.get(&hdc)?.clip {
            Some(clip) => bounds.combine(clip, 1),
            None => Some(bounds),
        }
    }

    pub fn clip(&mut self, hdc: u64, region: Option<Region>, mode: i32) -> Option<i32> {
        let next = if mode == 5 {
            region
        } else {
            let r = region?;
            Some(
                self.dcs
                    .get(&hdc)?
                    .clip
                    .as_ref()
                    .unwrap_or(&self.device_region(hdc)?)
                    .combine(&r, mode)?,
            )
        };
        let bounds = self.device_region(hdc)?;
        let complexity = if let Some(r) = &next {
            bounds.combine(r, 1)?.complexity()
        } else {
            bounds.complexity()
        };
        self.dcs.get_mut(&hdc)?.clip = next;
        Some(complexity)
    }

    pub fn select_clip_region(&mut self, hdc: u64, region: u64, mode: i32) -> Option<i32> {
        let region = if region == 0 {
            None
        } else {
            Some(self.regions.get(&region)?.clone())
        };
        self.clip(hdc, region, mode)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }
    #[test]
    fn canonical_bands_and_boolean_operations() {
        let a =
            Region::from_rects(&[rect(0, 0, 2, 4), rect(1, 0, 4, 2), rect(2, 2, 4, 4)]).unwrap();
        assert_eq!(a, Region::rect(rect(4, 4, 0, 0)).unwrap());
        let b = Region::rect(rect(1, -1, 3, 3)).unwrap();
        for mode in 1..=5 {
            let r = a.combine(&b, mode).unwrap();
            for x in -2..6 {
                for y in -2..6 {
                    let p = (0..4).contains(&x) && (0..4).contains(&y);
                    let q = (1..3).contains(&x) && (-1..3).contains(&y);
                    assert_eq!(
                        r.contains(x, y),
                        match mode {
                            1 => p && q,
                            2 => p || q,
                            3 => p ^ q,
                            4 => p && !q,
                            _ => p,
                        }
                    );
                }
            }
        }
        let mut diff = a.combine(&b, 4).unwrap();
        assert_eq!(
            diff.rectangles(),
            &[rect(0, 0, 1, 3), rect(3, 0, 4, 3), rect(0, 3, 4, 4)]
        );
        assert_eq!(diff.offset(i32::MAX, 0), None);
        assert_eq!(diff.bounds(), a.bounds());
        assert_eq!(a.combine(&a, 3).unwrap().complexity(), 1);
    }
}

impl super::HdcEntry {
    pub fn save(&mut self) -> i32 {
        if self.saved.len() >= 1024 {
            return 0;
        }
        let mut history = core::mem::take(&mut self.saved);
        history.push(self.clone());
        self.saved = history;
        self.saved.len() as i32
    }
    pub fn restore(&mut self, level: i32) -> bool {
        if level == 0 {
            return false;
        }
        let index = if level < 0 {
            self.saved.len() as i64 + i64::from(level)
        } else {
            i64::from(level) - 1
        };
        if index < 0 || index >= self.saved.len() as i64 {
            return false;
        }
        self.saved.truncate(index as usize + 1);
        let mut restored = self.saved.pop().unwrap();
        restored.saved = core::mem::take(&mut self.saved);
        *self = restored;
        true
    }
    pub fn allows(&self, x: i32, y: i32) -> bool {
        self.clip.as_ref().is_none_or(|clip| clip.contains(x, y))
    }
}
