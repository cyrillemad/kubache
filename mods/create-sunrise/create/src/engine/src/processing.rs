//! Create's processing recipes (`ProcessingRecipe`, `ProcessingOutput`) as typed tables, and the
//! machines that run them. Recipes are read once per world load or `/reload` into a `Book`
//! indexed by input item; nothing reads recipe JSON during a tick.

use std::collections::HashMap;

/// `ProcessingOutput`: an item, a count, and the chance each of the count is made.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub item: String,
    pub count: u8,
    pub chance: f32,
}

/// One processing recipe: its ingredients (each a list of items any of which fits), results
/// and `processing_time` (0 when the recipe has none, as Create reads it).
#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    pub id: String,
    pub ingredients: Vec<Vec<String>>,
    pub results: Vec<Output>,
    pub time: i32,
}

/// The recipes of one type, indexed by the items their first ingredient takes.
#[derive(Clone, Debug, Default)]
pub struct Book {
    pub recipes: Vec<Recipe>,
    by_item: HashMap<String, Vec<u32>>,
}

impl Book {
    pub fn new(recipes: Vec<Recipe>) -> Book {
        let mut by_item: HashMap<String, Vec<u32>> = HashMap::new();
        for (i, r) in recipes.iter().enumerate() {
            if let Some(first) = r.ingredients.first() {
                for item in first {
                    by_item.entry(item.clone()).or_default().push(i as u32);
                }
            }
        }
        Book { recipes, by_item }
    }

    /// The first recipe (in data order) a single input item fits: one hash lookup.
    pub fn find_single(&self, item: &str) -> Option<u32> {
        self.by_item
            .get(item)?
            .iter()
            .copied()
            .find(|&i| self.recipes[i as usize].ingredients.len() == 1)
    }

    /// Every single-ingredient recipe the item fits, in data order (`firstIngredientMatches`).
    pub fn matching(&self, item: &str) -> Vec<u32> {
        self.by_item.get(item).map_or_else(Vec::new, |v| {
            v.iter()
                .copied()
                .filter(|&i| self.recipes[i as usize].ingredients.len() == 1)
                .collect()
        })
    }

    pub fn get(&self, id: u32) -> &Recipe {
        &self.recipes[id as usize]
    }

    pub fn is_empty(&self) -> bool {
        self.recipes.is_empty()
    }
}

/// A small random source for result rolls (xorshift64*). Create rolls with the level's random;
/// the odds are the same, the sequence is not.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed | 1)
    }
    pub fn next_float(&mut self) -> f32 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        let v = self.0.wrapping_mul(0x2545_F491_4F6C_DD1D);
        (v >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// `ProcessingRecipe.rollResults`: each output's count, less one for each roll above its chance.
pub fn roll(recipe: &Recipe, rng: &mut Rng) -> Vec<(String, u8)> {
    recipe
        .results
        .iter()
        .filter_map(|o| {
            let count = if o.chance < 1.0 {
                (0..o.count)
                    .filter(|_| rng.next_float() <= o.chance)
                    .count() as u8
            } else {
                o.count
            };
            (count > 0).then(|| (o.item.clone(), count))
        })
        .collect()
}

/// A slot: an item and its count, with the item's stack limit.
pub type Slot = Option<(String, u8)>;

/// `ProcessingInventory`'s slots (`super(32)`).
pub const INVENTORY_SLOTS: usize = 32;

/// A crushing wheel controller's or saw's `ProcessingInventory` slot by slot, as
/// `ItemHelper.dropContents` walks it: the input in slot 0, the results from slot 1 once applied.
pub fn inventory_slots(slots: Vec<(String, u8)>, applied: bool) -> Vec<Slot> {
    let mut out = vec![None; INVENTORY_SLOTS];
    for (slot, stack) in out.iter_mut().skip(usize::from(applied)).zip(slots) {
        *slot = Some(stack);
    }
    out
}

/// `ItemHandlerHelper.insertItemStacked`: onto stacks of the same item first, then into empty
/// slots. Returns what did not fit (Create's machines throw it away).
pub fn insert_stacked(slots: &mut [Slot], item: &str, mut count: u8, max: u8) -> u8 {
    for (it, n) in slots.iter_mut().flatten() {
        if count == 0 {
            break;
        }
        if it == item && *n < max {
            let moved = count.min(max - *n);
            *n += moved;
            count -= moved;
        }
    }
    for slot in slots.iter_mut() {
        if count == 0 {
            break;
        }
        if slot.is_none() {
            let moved = count.min(max);
            *slot = Some((item.to_owned(), moved));
            count -= moved;
        }
    }
    count
}

/// `MillstoneBlockEntity`'s state: its timer and the recipe it last found.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Millstone {
    pub timer: i32,
    pub recipe: Option<u32>,
    /// Its last turn found it idle ([`millstone_idle`]) and nothing was put into it since: the
    /// level's walk skips its turns until its slots change (`contents_changed`, a write of the
    /// glue's own) or its data is read again. Not saved: a loaded millstone looks once.
    pub idle: bool,
    /// At work at this speed with room in its outputs, as its last turn found it: the walk runs
    /// its timer down ([`Millstone::coast_turn`]) until the turn it processes, its slots change,
    /// its speed changes or the recipes are read again. Not saved.
    pub coast: Option<f32>,
}

impl Millstone {
    /// [`tick_millstone`] coasting at `speed`: the timer runs down when that is all the tick
    /// does, true. False, and nothing done, when the turn is the glue's: no coast, another
    /// speed, or the step that processes.
    pub fn coast_turn(&mut self, speed: f32) -> bool {
        let step = processing_speed(speed);
        if self.coast != Some(speed) || speed == 0.0 || self.timer <= step {
            self.coast = None;
            return false;
        }
        self.timer -= step;
        true
    }

    /// The coast after a turn the glue took at `speed`, its outputs full or not: one while
    /// the next turn only runs the timer down.
    pub fn coast_after(&self, speed: f32, outputs_full: bool) -> Option<f32> {
        (speed != 0.0 && !outputs_full && self.timer > processing_speed(speed)).then_some(speed)
    }
}

/// `MillstoneBlockEntity.getProcessingSpeed`.
pub fn processing_speed(speed: f32) -> i32 {
    ((speed / 16.0).abs() as i32).clamp(1, 512)
}

/// Whether a millstone's tick does nothing whatever its outputs hold: no work left on its timer
/// and nothing in its input ([`tick_millstone`] returns at `inputInv` being empty). Its caller
/// can skip reading the outputs then.
pub fn millstone_idle(m: &Millstone, has_input: bool) -> bool {
    m.timer <= 0 && !has_input
}

/// One tick of `MillstoneBlockEntity.tick` on the server: returns the recipe to process now
/// (`process()`), with its input taken and its results rolled by the caller. `input` is the
/// input slot's item; `outputs_full` whether any output slot is at its limit.
pub fn tick_millstone(
    m: &mut Millstone,
    speed: f32,
    input: Option<&str>,
    outputs_full: bool,
    book: &Book,
) -> Option<u32> {
    if speed == 0.0 || outputs_full {
        return None;
    }
    if m.timer > 0 {
        m.timer -= processing_speed(speed);
        if m.timer <= 0 {
            // process(): the last recipe, or the one the input fits now.
            let item = input?;
            let fits = |r: u32| book.get(r).ingredients[0].iter().any(|i| i == item);
            return match m.recipe.filter(|&r| fits(r)) {
                Some(r) => Some(r),
                None => {
                    m.recipe = book.find_single(item);
                    m.recipe
                }
            };
        }
        return None;
    }
    let item = input?;
    let fits = m
        .recipe
        .is_some_and(|r| book.get(r).ingredients[0].iter().any(|i| i == item));
    if !fits {
        match book.find_single(item) {
            None => m.timer = 100,
            Some(r) => {
                m.recipe = Some(r);
                m.timer = book.get(r).time;
            }
        }
        return None;
    }
    m.timer = book.get(m.recipe.unwrap()).time;
    None
}

/// `ItemHelper.addToList`: `n` of `item` onto the stacks of it in `list` (up to `max` each),
/// the rest as a new stack.
pub fn add_to_list(
    list: &mut Vec<(String, u8)>,
    item: String,
    mut n: u8,
    max: &impl Fn(&str) -> u8,
) {
    for (have, m) in list.iter_mut() {
        if n > 0 && *have == item {
            let moved = n.min(max(have).saturating_sub(*m));
            *m += moved;
            n -= moved;
        }
    }
    if n > 0 {
        list.push((item, n));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_applied_inventory_keeps_its_results_after_the_input_slot() {
        let gravel = ("minecraft:gravel".to_owned(), 6);
        let before = inventory_slots(vec![gravel.clone()], false);
        assert_eq!(before.len(), INVENTORY_SLOTS);
        assert_eq!(before[0], Some(gravel.clone()));
        let after = inventory_slots(vec![gravel.clone()], true);
        assert_eq!((&after[0], &after[1]), (&None, &Some(gravel)));
        assert!(after[2..].iter().all(Option::is_none));
    }

    fn wheat_book() -> Book {
        // data/create/recipe/milling/wheat.json
        Book::new(vec![Recipe {
            id: "create:milling/wheat".into(),
            ingredients: vec![vec!["minecraft:wheat".into()]],
            results: vec![
                Output {
                    item: "create:wheat_flour".into(),
                    count: 1,
                    chance: 1.0,
                },
                Output {
                    item: "create:wheat_flour".into(),
                    count: 2,
                    chance: 0.25,
                },
                Output {
                    item: "minecraft:wheat_seeds".into(),
                    count: 1,
                    chance: 0.25,
                },
            ],
            time: 150,
        }])
    }

    #[test]
    fn an_idle_millstone_tick_changes_nothing() {
        let book = wheat_book();
        for recipe in [None, Some(0)] {
            for timer in [0, -3] {
                let mut m = Millstone {
                    timer,
                    recipe,
                    idle: false,
                    coast: None,
                };
                assert!(millstone_idle(&m, false));
                let before = m;
                for full in [false, true] {
                    assert_eq!(tick_millstone(&mut m, 64.0, None, full, &book), None);
                    assert_eq!(m, before);
                }
            }
        }
        assert!(!millstone_idle(&Millstone::default(), true));
        let working = Millstone {
            timer: 5,
            recipe: Some(0),
            idle: false,
            coast: None,
        };
        assert!(!millstone_idle(&working, false));
    }

    /// S2: a millstone coasting between the glue's turns runs its timer down and processes on
    /// the same ticks as one ticked plainly, at each speed; another speed hands the turn back.
    #[test]
    fn a_coasting_millstone_mills_on_the_same_ticks() {
        let book = wheat_book();
        for speed in [16.0, 64.0, -100.0, 256.0] {
            let (mut plain, mut coasting) = (Millstone::default(), Millstone::default());
            let mut glue = 0;
            for tick in 0..400 {
                let a = tick_millstone(&mut plain, speed, Some("minecraft:wheat"), false, &book);
                let b = if coasting.coast_turn(speed) {
                    None
                } else {
                    glue += 1;
                    let done =
                        tick_millstone(&mut coasting, speed, Some("minecraft:wheat"), false, &book);
                    if done.is_none() {
                        coasting.coast = coasting.coast_after(speed, false);
                    }
                    done
                };
                assert_eq!(a, b, "at {tick}, {speed} rpm");
                assert_eq!(plain.timer, coasting.timer, "at {tick}, {speed} rpm");
            }
            assert!(glue * 4 < 400, "{glue} glue turns at {speed} rpm");
        }
        let mut m = Millstone {
            timer: 100,
            recipe: Some(0),
            idle: false,
            coast: Some(64.0),
        };
        assert!(m.coast_turn(64.0));
        assert_eq!(m.timer, 96);
        assert!(!m.coast_turn(32.0), "another speed");
        assert_eq!((m.timer, m.coast), (96, None));
        assert_eq!(m.coast_after(64.0, true), None, "outputs full");
        assert_eq!(m.coast_after(0.0, false), None);
        m.timer = 4;
        assert_eq!(m.coast_after(64.0, false), None, "the next step processes");
    }

    #[test]
    fn a_millstone_mills_wheat_in_150_ticks_of_work() {
        let book = wheat_book();
        let mut m = Millstone::default();
        // First tick with input: it finds the recipe and sets its timer.
        assert_eq!(
            tick_millstone(&mut m, 32.0, Some("minecraft:wheat"), false, &book),
            None
        );
        assert_eq!(m.timer, 150);
        // 32 RPM works 2 a tick: 75 more ticks.
        let mut ticks = 0;
        let done = loop {
            ticks += 1;
            if let Some(r) = tick_millstone(&mut m, 32.0, Some("minecraft:wheat"), false, &book) {
                break r;
            }
        };
        assert_eq!((ticks, done), (75, 0));
        // Stopped, or with a full output, nothing happens.
        let before = m;
        assert_eq!(
            tick_millstone(&mut m, 0.0, Some("minecraft:wheat"), false, &book),
            None
        );
        assert_eq!(
            tick_millstone(&mut m, 16.0, Some("minecraft:wheat"), true, &book),
            None
        );
        assert_eq!(m, before);
        // An item no recipe takes waits 100.
        let mut n = Millstone::default();
        tick_millstone(&mut n, 16.0, Some("minecraft:dirt"), false, &book);
        assert_eq!(n.timer, 100);
    }

    #[test]
    fn rolls_keep_create_s_odds() {
        let book = wheat_book();
        let mut rng = Rng::new(7);
        let mut flour = 0u32;
        let mut seeds = 0u32;
        for _ in 0..4000 {
            for (item, n) in roll(book.get(0), &mut rng) {
                match item.as_str() {
                    "create:wheat_flour" => flour += u32::from(n),
                    _ => seeds += u32::from(n),
                }
            }
        }
        // Expected: 1 + 2 * 0.25 = 1.5 flour, 0.25 seeds a wheat.
        assert!((5700..6300).contains(&flour), "{flour}");
        assert!((850..1150).contains(&seeds), "{seeds}");
    }

    #[test]
    fn stacked_insertion_fills_matching_stacks_first() {
        let mut slots: Vec<Slot> = vec![None, Some(("a".into(), 60)), None];
        assert_eq!(insert_stacked(&mut slots, "a", 10, 64), 0);
        assert_eq!(
            slots,
            vec![Some(("a".into(), 6)), Some(("a".into(), 64)), None]
        );
        assert_eq!(insert_stacked(&mut slots, "b", 200, 64), 200 - 64);
    }
}
