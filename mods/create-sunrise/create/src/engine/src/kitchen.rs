//! Cooking pot and stove rules. Only a finished serving commits its ingredients.
pub const STOVE_TICKS: i32 = 200;

#[derive(Debug)]
pub struct Dish<K> {
    pub id: String,
    pub ingredients: Vec<K>,
    pub bowl: bool,
    pub output: K,
    pub count: u32,
    pub ticks: i32,
}

pub type Slots<K> = [Option<(K, u32)>; 6];

impl<K: Eq + Copy> Dish<K> {
    /// A serving must fit in full before any ingredient is consumed.
    pub fn fits(&self, occupied: u32, limit: u32) -> bool {
        self.count != 0 && self.count <= limit.saturating_sub(occupied)
    }

    /// Shapeless. A duplicate may be spread over slots or in one stack.
    /// Additional stacks of a matching ingredient are stock for later servings.
    pub fn portion(&self, slots: &Slots<K>) -> Option<[u32; 6]> {
        if self.ingredients.is_empty()
            || slots
                .iter()
                .flatten()
                .any(|(k, _)| !self.ingredients.contains(k))
        {
            return None;
        }
        let mut take = [0; 6];
        for &key in &self.ingredients {
            let i = slots
                .iter()
                .enumerate()
                .position(|(i, s)| s.is_some_and(|(k, n)| key == k && n > take[i]))?;
            take[i] += 1;
        }
        Some(take)
    }
}

pub fn heated(id: &str, props: &[(&str, &str)]) -> bool {
    match id {
        "farmersdelight:stove"
        | "minecraft:fire"
        | "minecraft:soul_fire"
        | "minecraft:lava"
        | "minecraft:magma_block" => true,
        "minecraft:campfire" | "minecraft:soul_campfire" => props.contains(&("lit", "true")),
        "create:blaze_burner" => props
            .iter()
            .any(|&(k, v)| k == "blaze" && matches!(v, "fading" | "kindled" | "seething")),
        _ => false,
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
#[repr(i32)]
pub enum State {
    Empty,
    Cold,
    Cooking,
    Bowl,
    Full,
    Serve,
}

pub fn advance(
    elapsed: i32,
    duration: i32,
    heat: bool,
    has_container: bool,
    room: bool,
    step: i32,
) -> (i32, State) {
    if !heat && elapsed < duration {
        return (elapsed, State::Cold);
    }
    let next = elapsed.saturating_add(step).min(duration);
    if next < duration {
        (next, State::Cooking)
    } else if !has_container {
        (next, State::Bowl)
    } else if !room {
        (next, State::Full)
    } else {
        (0, State::Serve)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_portions() {
        let soup = Dish {
            id: "soup".into(),
            ingredients: vec![1, 1, 2],
            bowl: true,
            output: 4,
            count: 2,
            ticks: 100,
        };
        assert!(soup.fits(62, 64));
        assert!(!soup.fits(63, 64));
        assert!(!soup.fits(0, 1));
        let mut slots = [Some((2, 3)), None, Some((1, 1)), None, None, None];
        assert_eq!(soup.portion(&slots), None);
        slots[4] = Some((1, 2));
        assert_eq!(soup.portion(&slots), Some([1, 0, 1, 0, 1, 0]));
        slots[2] = None;
        assert_eq!(soup.portion(&slots), Some([1, 0, 0, 0, 2, 0]));
        slots[0] = Some((3, 1));
        assert_eq!(soup.portion(&slots), None);
        slots[1] = Some((2, 1));
        assert_eq!(soup.portion(&slots), None);
    }
    #[test]
    fn no_free_meals() {
        assert_eq!(advance(90, 100, false, true, true, 10), (90, State::Cold));
        assert_eq!(advance(90, 100, true, false, true, 10), (100, State::Bowl));
        assert_eq!(
            advance(100, 100, false, true, false, 10),
            (100, State::Full)
        );
        assert_eq!(advance(100, 100, false, true, true, 10), (0, State::Serve));
    }
    #[test]
    fn heat_sources() {
        assert!(!heated("minecraft:campfire", &[("lit", "false")]));
        assert!(heated("farmersdelight:stove", &[]));
        assert!(!heated("create:blaze_burner", &[("blaze", "smouldering")]));
        assert!(heated("create:blaze_burner", &[("blaze", "kindled")]));
    }
}
