//! Per-key IDs from beatoraja SkinPropertyMapper. Timer and judge IDs are
//! separate namespaces (e.g. 1510 is both 2P KEYON 10 and 1P JUDGE 10).

use bmz_core::key_mode::LayoutKeyMode;
use bmz_core::lane::Lane;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkinKeyProperty {
    Bomb,
    Hold,
    KeyOn,
    KeyOff,
    HcnActive,
    HcnDamage,
    Judge,
}

impl SkinKeyProperty {
    /// Base for key 0..9, then 10..26. Side strides are 10 and 100.
    const fn bases(self) -> (i32, i32) {
        match self {
            Self::Bomb => (50, 1010),
            Self::Hold => (70, 1210),
            Self::KeyOn => (100, 1410),
            Self::KeyOff => (120, 1610),
            Self::HcnActive => (250, 1810),
            Self::HcnDamage => (270, 2010),
            Self::Judge => (500, 1510),
        }
    }

    fn side_key(self, id: i32) -> Option<(i32, i32)> {
        let (normal, extended) = self.bases();
        if (normal..normal + 20).contains(&id) {
            let offset = id - normal;
            return Some((offset / 10, offset % 10));
        }
        let offset = id.checked_sub(extended)?;
        matches!(offset, 0..=16 | 100..=116).then_some((offset / 100, offset % 100 + 10))
    }

    pub fn contains(self, id: i32) -> bool {
        self.side_key(id).is_some()
    }

    pub fn remap(self, id: i32, target: Self) -> Option<i32> {
        let (side, key) = self.side_key(id)?;
        let (normal, extended) = target.bases();
        Some(if key < 10 { normal + side * 10 + key } else { extended + side * 100 + key - 10 })
    }

    pub fn lane(self, id: i32, mode: LayoutKeyMode) -> Option<Lane> {
        let (side, key) = self.side_key(id)?;
        if mode.is_keyboard() {
            if key == 0 {
                return None;
            }
            return mode.active_lanes().get((side * 26 + key - 1) as usize).copied();
        }
        match (side, key) {
            (0, 0..=9) => Some(Lane::ALL[key as usize]),
            (1, 0) => Some(Lane::Scratch2),
            (1, 1..=7) => Some(Lane::ALL[key as usize + 7]),
            _ => None,
        }
    }

    pub fn for_timer(id: i32) -> Option<Self> {
        let property = match id {
            50..=69 | 1010..=1126 => Self::Bomb,
            70..=89 | 1210..=1326 => Self::Hold,
            100..=119 | 1410..=1526 => Self::KeyOn,
            120..=139 | 1610..=1726 => Self::KeyOff,
            250..=269 | 1810..=1926 => Self::HcnActive,
            270..=289 | 2010..=2126 => Self::HcnDamage,
            _ => return None,
        };
        property.contains(id).then_some(property)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_keyboards_have_distinct_timers_and_judges() {
        use SkinKeyProperty::*;
        for (property, normal, extended) in [
            (Bomb, 50, 1000),
            (Hold, 70, 1200),
            (KeyOn, 100, 1400),
            (KeyOff, 120, 1600),
            (HcnActive, 250, 1800),
            (HcnDamage, 270, 2000),
            (Judge, 500, 1500),
        ] {
            for (index, &lane) in LayoutKeyMode::K48.active_lanes().iter().enumerate() {
                let side = index as i32 / 26;
                let key = index as i32 % 26 + 1;
                let id =
                    if key < 10 { normal + side * 10 + key } else { extended + side * 100 + key };
                if property != Judge {
                    assert_eq!(SkinKeyProperty::for_timer(id), Some(property));
                }
                assert_eq!(property.lane(id, LayoutKeyMode::K48), Some(lane));
                assert_eq!(property.lane(id, LayoutKeyMode::K24), (side == 0).then_some(lane));
                let judge = property.remap(id, Judge).unwrap();
                assert_eq!(Judge.remap(judge, property), Some(id));
                assert_eq!(Judge.lane(judge, LayoutKeyMode::K48), Some(lane));
            }
            for id in [
                normal,
                normal + 10,
                extended + 9,
                extended + 27,
                extended + 109,
                extended + 127,
                i32::MIN,
                i32::MAX,
            ] {
                assert_eq!(property.lane(id, LayoutKeyMode::K48), None);
            }
            assert_eq!(property.lane(extended + 10, LayoutKeyMode::K14), None);
            assert_eq!(property.lane(normal, LayoutKeyMode::K7), Some(Lane::Scratch));
            assert_eq!(property.lane(normal + 10, LayoutKeyMode::K14), Some(Lane::Scratch2));
        }
    }
}
