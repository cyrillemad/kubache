//! Virtual fluids shared by registration, hydration and the inventory recipe viewer.
//! The second field is the reserve restored by a 50 mB sip, in percentage points.
//! Zero means a processing ingredient with no drinkable glass.
pub(crate) const FLUIDS: &[(&str, u32)] = &[
    (create_engine::open_end::CARBON_DIOXIDE, 0),
    (create_engine::basin::BOILED_WATER, 6),
    ("kubache_drinks:sparkling_water", 6),
    ("kubache_drinks:apple_juice", 6),
    ("kubache_drinks:grape_juice", 6),
    ("kubache_drinks:carrot_juice", 6),
    ("kubache_drinks:melon_juice", 8),
    ("kubache_drinks:sugar_syrup", 0),
    ("kubache_drinks:berry_syrup", 0),
    ("kubache_drinks:cola_base", 0),
    ("kubache_drinks:berry_mors", 6),
    ("kubache_drinks:pink_soda", 6),
    ("kubache_drinks:cola", 6),
    ("kubache_drinks:apple_lemonade", 6),
    ("kubache_drinks:berry_milkshake", 3),
    ("kubache_drinks:hot_chocolate", 3),
    ("kubache_drinks:beer_wort", 0),
    ("kubache_drinks:beer", 2),
    ("kubache_drinks:cider", 2),
    ("kubache_drinks:wine", 1),
    ("kubache_drinks:mead", 1),
    ("kubache_drinks:sparkling_wine", 1),
];

/// Alcohol by volume for one completed sip. No alcohol is assigned to wort.
pub(crate) fn strength(id: &str) -> u32 {
    match id {
        "kubache_drinks:beer" => 5,
        "kubache_drinks:cider" => 6,
        "kubache_drinks:wine" | "kubache_drinks:sparkling_wine" => 12,
        "kubache_drinks:mead" => 10,
        _ => 0,
    }
}

pub(crate) fn lookup(id: &str) -> Option<(&'static str, u32)> {
    if !id.starts_with("kubache_drinks:") {
        return None;
    }
    FLUIDS.iter().copied().find(|&(name, _)| name == id)
}

// Empty item, suffix of the filled item, capacity in 50 mB sips.
// Keep the original glass IDs so existing inventories and filters still work.
const VESSELS: &[(&str, &str, u8)] = &[
    ("cup_coupe", "_cup_coupe", 2),
    ("wine_goblet", "_wine_goblet", 3),
    ("wide_cup", "_wide_cup", 4),
    ("glass_cup", "_glass", 5),
    ("ceramic_mug", "_ceramic_mug", 6),
    ("tulip_glass", "_tulip_glass", 7),
    ("wheat_glass", "_wheat_glass", 8),
    ("beer_mug", "_beer_mug", 10),
];

#[derive(Clone, Copy, Debug)]
pub(crate) struct Vessel {
    pub(crate) drink: Option<&'static str>,
    pub(crate) capacity: u8,
    pub(crate) sips: u8,
    empty: &'static str,
    suffix: &'static str,
}

impl Vessel {
    pub(crate) fn item(&self, drink: &str, sips: u8) -> Option<String> {
        if sips > self.capacity
            || self.drink.is_some_and(|current| current != drink)
            || lookup(drink)?.1 == 0
        {
            return None;
        }
        Some(if sips == 0 {
            format!("kubache_drinks:{}", self.empty)
        } else if sips == self.capacity {
            format!("{drink}{}", self.suffix)
        } else {
            format!("{drink}{}_{sips}", self.suffix)
        })
    }
}

/// Only partial servings have a numeric suffix. No parsing or allocations for vanilla items.
pub(crate) fn vessel(id: &str) -> Option<Vessel> {
    let path = id.strip_prefix("kubache_drinks:")?;
    let (base, partial) = match id.rsplit_once('_') {
        Some((base, n)) if matches!(n.as_bytes(), [b'1'..=b'9']) => {
            (base, Some(n.as_bytes()[0] - b'0'))
        }
        _ => (id, None),
    };
    VESSELS.iter().find_map(|&(empty, suffix, capacity)| {
        let (drink, sips) = if path == empty {
            (None, 0)
        } else {
            let (fluid, amount) = lookup(base.strip_suffix(suffix)?)?;
            if amount == 0 || partial.is_some_and(|n| n >= capacity) {
                return None;
            }
            (Some(fluid), partial.unwrap_or(capacity))
        };
        Some(Vessel {
            drink,
            capacity,
            sips,
            empty,
            suffix,
        })
    })
}

pub(super) fn contents(id: &str) -> Option<(&'static str, u32, u8)> {
    let (drink, sips) = if let Some(v) = vessel(id) {
        (v.drink?, v.sips)
    } else {
        let b = bottle(id)?;
        (b.drink?, b.sips)
    };
    let (fluid, amount) = lookup(drink)?;
    Some((fluid, amount, sips))
}

/// Bottles are drinkable, but still use their own industrial spout and drain
/// steps, separate from the direct tank transfers for open vessels.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Bottle {
    drink: Option<&'static str>,
    sips: u8,
    capacity: u8,
}

impl Bottle {
    pub(crate) fn partial(&self) -> bool {
        self.sips > 0 && self.sips < self.capacity
    }
}

pub(crate) fn bottle(id: &str) -> Option<Bottle> {
    let path = id.strip_prefix("kubache_drinks:")?;
    let (drink, size) = if let Some(size) = path.strip_prefix("bottle_") {
        (None, size)
    } else {
        let (fluid, size) = id.rsplit_once("_bottle_")?;
        let (fluid, amount) = lookup(fluid)?;
        if amount == 0 {
            return None;
        }
        (Some(fluid), size)
    };
    let (size, rest) = size.split_once('_').unwrap_or((size, ""));
    let capacity = match size {
        "250" => 5,
        "500" => 10,
        "750" => 15,
        "1000" => 20,
        "3000" => 60,
        _ => return None,
    };
    let sips = match rest {
        "" if !id.ends_with('_') => {
            if drink.is_some() {
                capacity
            } else {
                0
            }
        }
        _ if drink.is_none() => return None,
        // Existing carboys in saves and filters use the number of litres.
        "1" if capacity == 60 => 20,
        "2" if capacity == 60 => 40,
        _ => {
            let n = rest.strip_prefix('s')?;
            if n.starts_with('0') || !n.as_bytes().iter().all(u8::is_ascii_digit) {
                return None;
            }
            let sips = n.parse::<u8>().ok()?;
            if sips >= capacity || sips.is_multiple_of(20) {
                return None;
            }
            sips
        }
    };
    Some(Bottle {
        drink,
        sips,
        capacity,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bottles_give_one_dose_per_sip_and_remain_separate_from_open_vessels() {
        for size in [250, 500, 750, 1000, 3000] {
            let empty = format!("kubache_drinks:bottle_{size}");
            assert!(!bottle(&empty).unwrap().partial());
            assert!(contents(&empty).is_none());
            for &(fluid, water) in FLUIDS {
                let full = format!("{fluid}_bottle_{size}");
                if water == 0 {
                    assert!(bottle(&full).is_none());
                    continue;
                }
                for n in 1..=size / 50 {
                    let id = match n {
                        _ if n == size / 50 => full.clone(),
                        20 | 40 => format!("{full}_{}", n / 20),
                        _ => format!("{full}_s{n}"),
                    };
                    assert_eq!(contents(&id), Some((fluid, water, n as u8)));
                    assert_eq!(bottle(&id).unwrap().partial(), n < size / 50);
                    assert!(vessel(&id).is_none());
                }
            }
        }
        for path in [
            "beer_wort_bottle_250",
            "wine_bottle_3000_3",
            "bottle_3000_1",
            "wine_bottle_250_",
            "wine_bottle_250_s0",
            "wine_bottle_250_s01",
            "wine_bottle_250_s5",
            "wine_bottle_3000_s20",
            "wine_bottle_3000_s40",
            "wine_bottle_3000_s61",
            "wine_bottle_1000_1",
            "bottle_500_s2",
        ] {
            assert_eq!(bottle(&format!("kubache_drinks:{path}")), None);
        }
    }

    #[test]
    fn every_vessel_round_trips_all_its_servings_and_rejects_technical_fluids() {
        assert!(vessel("minecraft:glass").is_none());
        let mut ids = std::collections::HashSet::new();
        for &(name, suffix, capacity) in VESSELS {
            let empty = format!("kubache_drinks:{name}");
            let v = vessel(&empty).unwrap();
            assert_eq!((v.capacity, v.sips, v.drink), (capacity, 0, None));
            for &(id, amount) in FLUIDS {
                assert!(vessel(&format!("{id}{suffix}_{capacity}")).is_none());
                if amount == 0 {
                    assert!(vessel(&format!("{id}{suffix}")).is_none());
                    assert!(v.item(id, 1).is_none());
                    continue;
                }
                assert!(v.item(id, capacity + 1).is_none());
                for n in 1..=capacity {
                    let item = v.item(id, n).unwrap();
                    assert_eq!(contents(&item), Some((id, amount, n)));
                    assert_eq!(vessel(&item).unwrap().item(id, 0).unwrap(), empty);
                    assert!(ids.insert(item));
                }
            }
        }
        assert_eq!(ids.len(), 17 * 45);
        for id in [
            "kubache_drinks:apple_juice_glass_5",
            "kubache_drinks:beer_beer_mug_01",
            "kubache_drinks:grape_juice_tulip_glass_0",
            "kubache_drinks:glass_cup",
            "other:cola_glass",
        ] {
            assert_eq!(contents(id), None);
        }
    }
}
