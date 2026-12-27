//! Serving a placed feast. The block state is the sole source of remaining portions.
pub const FEASTS: [&str; 6] = [
    "roast_chicken",
    "stuffed_pumpkin",
    "shepherds_pie",
    "honey_glazed_ham",
    "gleaming_salad",
    "rice_roll_medley",
];

#[derive(Debug, PartialEq, Eq)]
pub struct Serving {
    pub item: &'static str,
    pub needs_bowl: bool,
    pub remaining: Option<u8>,
}

/// A platter stays behind until collected. A pumpkin is its own edible container.
pub fn serve(name: &'static str, left: u8) -> Option<Serving> {
    let rolls = name == "rice_roll_medley";
    let pumpkin = name == "stuffed_pumpkin";
    if left > if rolls { 8 } else { 4 } || !FEASTS.contains(&name) {
        return None;
    }
    if left == 0 {
        return (!pumpkin).then_some(Serving {
            item: "minecraft:bowl",
            needs_bowl: false,
            remaining: None,
        });
    }
    let item = match (rolls, left) {
        (true, 6..=8) => "kelp_roll_slice",
        (true, 3..=5) => "salmon_roll",
        (true, _) => "cod_roll",
        _ => name,
    };
    Some(Serving {
        item,
        needs_bowl: !rolls,
        remaining: (!(pumpkin && left == 1)).then_some(left - 1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn four_servings_and_only_a_real_platter_returns_a_bowl() {
        for name in FEASTS.into_iter().filter(|n| *n != "rice_roll_medley") {
            assert!(serve(name, 5).is_none());
            let mut next = Some(4);
            for _ in 0..4 {
                let s = serve(name, next.unwrap()).unwrap();
                assert!(s.needs_bowl);
                assert_eq!(s.item, name);
                next = s.remaining;
            }
            if name == "stuffed_pumpkin" {
                assert!(next.is_none());
                assert!(serve(name, 0).is_none());
            } else {
                assert_eq!(
                    serve(name, next.unwrap()),
                    Some(Serving {
                        item: "minecraft:bowl",
                        needs_bowl: false,
                        remaining: None
                    })
                );
            }
        }
    }
    #[test]
    fn medley_unpacks_exactly_once() {
        let mut next = Some(8);
        let mut items = Vec::new();
        while let Some(left) = next {
            let s = serve("rice_roll_medley", left).unwrap();
            assert!(!s.needs_bowl);
            items.push(s.item);
            next = s.remaining;
        }
        assert_eq!(
            items,
            [
                "kelp_roll_slice",
                "kelp_roll_slice",
                "kelp_roll_slice",
                "salmon_roll",
                "salmon_roll",
                "salmon_roll",
                "cod_roll",
                "cod_roll",
                "minecraft:bowl"
            ]
        );
    }
}
