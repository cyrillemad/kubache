//! Client presentation of the loaded recipe manager. No parallel crafting simulation.
//! Each occurrence is a slot (including holes), each alternative within it is a choice.
use super::*;
use crate::glue::names::Named as _;
use crate::platform::serde_json::Value;
use std::collections::HashMap;

#[derive(Clone, Default)]
pub(super) struct Slot {
    pub items: Vec<ItemStack>,
    pub fluid: Option<(String, u64)>,
    pub chance: Option<f64>,
}
impl Slot {
    pub(super) fn subjects(&self) -> impl Iterator<Item = Subject> + '_ {
        let virtual_fluid = self
            .fluid
            .as_ref()
            .and_then(|(id, _)| catalog::lookup(id))
            .map(|(id, _)| Subject::Fluid(id));
        self.items
            .iter()
            .map(|s| Subject::Item(s.item()))
            .chain(virtual_fluid)
    }

    fn one(item: ItemStack) -> Self {
        Self {
            items: vec![item],
            ..Self::default()
        }
    }
    fn choices(h: &dyn ClientHost, ids: &[String]) -> Option<Self> {
        let items: Vec<_> = ids
            .iter()
            .filter_map(|id| stacks::stack(h, id, 1))
            .collect();
        (!items.is_empty()).then_some(Self {
            items,
            ..Self::default()
        })
    }
    fn liquid(h: &dyn ClientHost, j: &Value) -> Option<Self> {
        let amount = j["amount"].as_u64()?;
        let j = j.get("ingredient").unwrap_or(j);
        let id = if let Some(tag) = j["tag"].as_str() {
            super::super::processing::recipes::read_tag(
                h.tags(),
                &|f| Some(f.name(h)).filter(|n| !n.is_empty()),
                tag,
            )?
            .into_iter()
            .next()?
        } else {
            ["fluid", "id", "fluids"]
                .into_iter()
                .find_map(|k| j[k].as_str())?
                .to_owned()
        };
        // A bucket is also a way to look up this fluid (the amount remains in mB).
        let items = stacks::stack(h, &format!("{id}_bucket"), 1)
            .into_iter()
            .collect();
        Some(Self {
            items,
            fluid: Some((id, amount)),
            chance: None,
        })
    }
    fn input(h: &dyn ClientHost, j: &Value) -> Option<Self> {
        if j.get("amount").is_some() {
            return Self::liquid(h, j);
        }
        if j["type"] == "neoforge:block_tag" {
            let tag = j["tag"].as_str()?;
            let items: Vec<_> = h
                .block_keys()
                .into_iter()
                .filter(|&b| crate::glue::block_in_tag(h.tags(), b, tag) == Some(true))
                .filter_map(|b| h.block_item(b))
                .map(ItemStack::of)
                .collect();
            return (!items.is_empty()).then_some(Self {
                items,
                ..Self::default()
            });
        }
        let i = h.recipe_ingredient(&j.to_string()).ok()??;
        Self::choices(h, &i.order)
    }
    fn output(h: &dyn ClientHost, j: &Value) -> Option<Self> {
        if j.get("amount").is_some() {
            return Self::liquid(h, j);
        }
        Some(Self::one(h.recipe_result(&j.to_string()).ok()??))
    }
}

// Label key, station, additional equipment or medium, in display order.
pub(super) const TYPES: &[(&str, &str, &str)] = &[
    ("minecraft:crafting", "minecraft:crafting_table", ""),
    (
        "create:mechanical_crafting",
        "create:mechanical_crafter",
        "",
    ),
    ("create:sequenced_assembly", "create:belt_connector", ""),
    (
        "farmersdelight:cooking",
        "farmersdelight:cooking_pot",
        "farmersdelight:stove",
    ),
    (
        "farmersdelight:cutting",
        "farmersdelight:cutting_board",
        "farmersdelight:iron_knife",
    ),
    ("farmersdelight:serving", "minecraft:bowl", ""),
    ("farmersdelight:frying", "farmersdelight:stove", ""),
    ("create:pressing", "create:mechanical_press", ""),
    ("create:mixing", "create:mechanical_mixer", "create:basin"),
    (
        "kubache_drinks:boiling",
        "create:basin",
        "create:blaze_burner",
    ),
    (
        "create:compacting",
        "create:mechanical_press",
        "create:basin",
    ),
    ("create:milling", "create:millstone", ""),
    ("create:crushing", "create:crushing_wheel", ""),
    ("create:cutting", "create:mechanical_saw", ""),
    ("create:item_application", "create:brass_hand", ""),
    ("create:deploying", "create:deployer", ""),
    ("create:sandpaper_polishing", "create:sand_paper", ""),
    ("create:filling", "create:spout", ""),
    ("create:emptying", "create:item_drain", ""),
    (
        "create:splashing",
        "create:encased_fan",
        "minecraft:water_bucket",
    ),
    (
        "create:haunting",
        "create:encased_fan",
        "minecraft:soul_campfire",
    ),
    ("minecraft:brewing", "minecraft:brewing_stand", ""),
    (
        "create:brewing_in_basin",
        "create:mechanical_mixer",
        "create:basin",
    ),
    ("minecraft:smelting", "minecraft:furnace", ""),
    ("minecraft:blasting", "minecraft:blast_furnace", ""),
    ("minecraft:smoking", "minecraft:smoker", ""),
    ("minecraft:campfire_cooking", "minecraft:campfire", ""),
    ("minecraft:stonecutting", "minecraft:stonecutter", ""),
    ("minecraft:smithing", "minecraft:smithing_table", ""),
    (
        "createdieselgenerators:distillation",
        "createdieselgenerators:distillation_controller",
        "",
    ),
    (
        "createdieselgenerators:hammering",
        "createdieselgenerators:hammer",
        "",
    ),
    (
        "createoreexcavation:drilling",
        "createoreexcavation:drilling_machine",
        "",
    ),
    (
        "create:fan_blasting",
        "create:encased_fan",
        "minecraft:lava_bucket",
    ),
    (
        "create:fan_smoking",
        "create:encased_fan",
        "minecraft:campfire",
    ),
];
pub(super) fn machine(kind: &str) -> (&'static str, &'static str) {
    TYPES
        .iter()
        .find(|t| t.0 == kind)
        .map(|t| (t.1, t.2))
        .unwrap_or_default()
}

#[derive(Clone)]
pub(super) struct Step {
    pub kind: String,
    pub extra: Option<Slot>,
    pub keep: bool,
}
#[derive(Clone, Default)]
pub(super) struct Card {
    pub id: String,
    pub kind: &'static str,
    pub width: usize,
    pub inputs: Vec<Slot>,
    pub outputs: Vec<Slot>,
    pub steps: Vec<Step>,
    pub loops: u64,
    pub heat: String,
    pub time: u64,
    pub keep: bool,
    pub shapeless: bool,
    pub vein: Option<String>,
}
fn pattern(j: &Value) -> Option<(usize, Vec<char>)> {
    let rows = j["pattern"].as_array()?;
    let w = rows.first()?.as_str()?.chars().count();
    if !(1..=9).contains(&w) || rows.len() > 9 {
        return None;
    }
    let mut cells = Vec::new();
    for row in rows {
        let s = row.as_str()?;
        if s.chars().count() != w {
            return None;
        }
        cells.extend(s.chars());
    }
    Some((w, cells))
}
fn chances(results: &[Value], weighted: bool) -> Vec<Option<f64>> {
    let weight = |r: &Value| r["chance"].as_f64().unwrap_or(1.);
    let total = if weighted {
        results.iter().map(weight).sum::<f64>()
    } else {
        1.
    };
    results
        .iter()
        .map(|r| {
            let p = weight(r) / total;
            (p.is_finite() && p < 1.).then_some(p * 100.)
        })
        .collect()
}
fn decode(h: &dyn ClientHost, kind: &'static str, r: &Recipe) -> Option<Card> {
    let j = &*r.json;
    let mut c = Card {
        id: r.id.clone(),
        kind,
        time: j["processing_time"]
            .as_u64()
            .or_else(|| j["ticks"].as_u64())
            .or(r.cooking_time.map(u64::from))
            .unwrap_or(0),
        heat: j["heat_requirement"].as_str().unwrap_or_default().into(),
        keep: j["keep_held_item"].as_bool().unwrap_or(false),
        loops: j["loops"].as_u64().unwrap_or(1),
        ..Card::default()
    };
    let input = |i: &Ingredient| Slot::choices(h, &i.order);
    if let Some((w, pattern)) = pattern(j) {
        c.width = w;
        for ch in pattern {
            c.inputs.push(if ch == ' ' {
                Slot::default()
            } else {
                Slot::input(h, &j["key"][ch.to_string()])?
            });
        }
    } else if let Some(rule) = &r.rule {
        match rule {
            RecipeRule::Stonecutting { input: i, result } => {
                c.inputs.push(input(i)?);
                c.outputs.push(Slot::one(result.clone()));
            }
            RecipeRule::SmithingTransform {
                template,
                base,
                addition,
                result,
            } => {
                for i in [template.as_ref(), Some(base), addition.as_ref()] {
                    c.inputs.push(if let Some(i) = i {
                        input(i)?
                    } else {
                        Slot::default()
                    });
                }
                c.outputs.push(Slot::one(stacks::stack(
                    h,
                    result.item.as_ref()?,
                    result.count,
                )?));
            }
            _ => return None,
        }
    } else if !r.ingredients.is_empty() {
        c.shapeless = j["type"] == "minecraft:crafting_shapeless";
        c.inputs = r.ingredients.iter().map(input).collect::<Option<_>>()?;
    } else if kind == "minecraft:brewing" {
        let bottle = j["input"]["item"].as_str()?;
        let potions = &j["input"]["potion_contents"]["potions"];
        let choices = potions
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_else(|| std::slice::from_ref(potions));
        let variants = choices
            .iter()
            .filter_map(|p| {
                let mut item = j["output"].clone();
                item["id"] = Value::String(bottle.into());
                item["components"]["minecraft:potion_contents"]["potion"] = p.clone();
                h.recipe_result(&item.to_string()).ok()?
            })
            .collect::<Vec<_>>();
        if variants.is_empty() {
            return None;
        }
        c.inputs.push(Slot {
            items: variants,
            ..Slot::default()
        });
        c.inputs.push(Slot::input(h, &j["reagent"]["item"])?);
        c.outputs.push(Slot::output(h, &j["output"])?);
    } else if kind == "create:sequenced_assembly" {
        c.inputs.push(Slot::input(h, &j["ingredient"])?);
        for step in j["sequence"].as_array()? {
            let extra = match step["ingredients"].get(1) {
                Some(v) => Some(Slot::input(h, v)?),
                None => None,
            };
            c.steps.push(Step {
                kind: step["type"].as_str()?.into(),
                extra,
                keep: step["keep_held_item"].as_bool().unwrap_or(false),
            });
        }
        if c.steps.is_empty() {
            return None;
        }
    } else if kind == "createoreexcavation:drilling" {
        c.inputs.push(Slot::input(h, &j["drill"])?);
        if let Some(f) = j.get("fluid") {
            c.inputs.push(Slot::liquid(h, f)?)
        }
        c.vein = Some(j["veinId"].as_str()?.rsplit('/').next()?.replace('_', " "));
    } else {
        c.inputs = j["ingredients"]
            .as_array()?
            .iter()
            .map(|v| Slot::input(h, v))
            .collect::<Option<_>>()?;
    }
    if kind == "farmersdelight:cutting" {
        if let Some(tool) = j.get("tool") {
            c.inputs.push(Slot::input(h, tool)?);
        }
    }
    if c.outputs.is_empty() {
        if !r.results.is_empty() {
            c.outputs = r.results.iter().cloned().map(Slot::one).collect();
        } else if let Some(outputs) = j["results"].as_array().or_else(|| j["output"].as_array()) {
            for (v, chance) in outputs.iter().zip(chances(outputs, !c.steps.is_empty())) {
                let mut s = Slot::output(h, v)?;
                s.chance = chance;
                c.outputs.push(s);
            }
        } else {
            c.outputs.push(Slot::output(h, &j["result"])?);
        }
    }
    if c.width == 0 {
        c.width = c.inputs.len().clamp(1, 3)
    }
    (!c.inputs.is_empty() && !c.outputs.is_empty()).then_some(c)
}

#[derive(Default)]
pub(super) struct Book {
    pub cards: Vec<Card>,
    pub makes: HashMap<Subject, Vec<usize>>,
    pub uses: HashMap<Subject, Vec<usize>>,
}
fn add(index: &mut HashMap<Subject, Vec<usize>>, key: Subject, n: usize) {
    let list = index.entry(key).or_default();
    if list.last() != Some(&n) {
        list.push(n)
    }
}
impl Book {
    fn push(&mut self, h: &dyn ClientHost, c: Card) {
        let n = self.cards.len();
        for s in &c.outputs {
            for subject in s.subjects() {
                add(&mut self.makes, subject, n)
            }
        }
        for s in c
            .inputs
            .iter()
            .chain(c.steps.iter().filter_map(|s| s.extra.as_ref()))
        {
            for subject in s.subjects() {
                add(&mut self.uses, subject, n)
            }
        }
        for kind in std::iter::once(c.kind).chain(c.steps.iter().map(|s| s.kind.as_str())) {
            let (a, b) = machine(kind);
            for id in [a, b] {
                if !id.is_empty()
                    && let Some(key) = stacks::key(h, id)
                {
                    add(&mut self.uses, Subject::Item(key), n)
                }
            }
        }
        self.cards.push(c);
    }
    pub fn load(h: &dyn ClientHost) -> Self {
        let mut book = Self::default();
        for &(kind, _, _) in TYPES {
            if kind == "farmersdelight:serving" {
                for name in create_engine::feast::FEASTS {
                    if let Some(card) = platter(h, name) {
                        book.push(h, card);
                    }
                }
                continue;
            }
            if kind == "kubache_drinks:boiling" {
                // This is an uncovered basin operation, not a mixer recipe.
                use create_engine::basin;
                let liquid = |id: &str| Slot {
                    fluid: Some((id.to_owned(), u64::from(basin::TANK))),
                    items: stacks::stack(h, &format!("{id}_bucket"), 1)
                        .into_iter()
                        .collect(),
                    ..Slot::default()
                };
                book.push(
                    h,
                    Card {
                        id: basin::BOILED_WATER.into(),
                        kind,
                        width: 1,
                        inputs: vec![liquid("minecraft:water")],
                        outputs: vec![liquid(basin::BOILED_WATER)],
                        time: u64::from(basin::BOILING_TICKS),
                        heat: "heated".into(),
                        ..Card::default()
                    },
                );
                continue;
            }
            if kind.starts_with("create:fan_")
                || matches!(kind, "create:brewing_in_basin" | "farmersdelight:frying")
            {
                continue;
            }
            for r in h.recipes_of_type(kind).iter() {
                let Some(c) = decode(h, kind, r) else {
                    continue;
                };
                book.push(h, c);
            }
        }
        // Build additional machine categories from *effective* recipes after the
        // primary index is complete. A crusher prefers crushing to milling.
        // A lava fan destroys food when smoking would give the same output.
        let mut crushed = std::collections::HashSet::new();
        let mut smelted = std::collections::HashSet::new();
        let mut smoked = HashMap::new();
        for c in &book.cards {
            if c.id.ends_with("_manual_only") {
                continue;
            }
            for stack in &c.inputs[0].items {
                match c.kind {
                    "create:crushing" => {
                        crushed.insert(stack.item());
                    }
                    "minecraft:smelting" => {
                        smelted.insert(stack.item());
                    }
                    "minecraft:smoking" => {
                        if let Some(o) = c.outputs[0].items.first() {
                            smoked.entry(stack.item()).or_insert(o.item());
                        }
                    }
                    _ => {}
                }
            }
        }
        for i in 0..book.cards.len() {
            let c = &book.cards[i];
            if c.id.ends_with("_manual_only") {
                continue;
            }
            let variant = match c.kind {
                "create:item_application" | "create:sandpaper_polishing" => "create:deploying",
                "minecraft:brewing" => "create:brewing_in_basin",
                "create:milling" => "create:crushing",
                "minecraft:campfire_cooking" => "farmersdelight:frying",
                "minecraft:smoking" => "create:fan_smoking",
                "minecraft:blasting" | "minecraft:smelting" => "create:fan_blasting",
                "minecraft:stonecutting" => "create:cutting",
                "minecraft:crafting" => {
                    let mut automatic = c.clone();
                    automatic.kind = "create:mechanical_crafting";
                    let square = matches!(c.inputs.len(), 4 | 9)
                        && (c.shapeless || c.width * c.width == c.inputs.len())
                        && !c.inputs[0].items.is_empty()
                        && c.inputs.windows(2).all(|pair| {
                            pair[0]
                                .items
                                .iter()
                                .map(ItemStack::item)
                                .eq(pair[1].items.iter().map(ItemStack::item))
                        });
                    let mix = c.shapeless && c.inputs.len() > 1;
                    book.push(h, automatic);
                    if square {
                        "create:compacting"
                    } else if mix {
                        "create:mixing"
                    } else {
                        continue;
                    }
                }
                _ => continue,
            };
            let mut alt = book.cards[i].clone();
            if variant == "create:crushing" {
                alt.inputs[0].items.retain(|i| !crushed.contains(&i.item()));
                if alt.inputs[0].items.is_empty() {
                    continue;
                }
            }
            if variant == "create:fan_blasting" {
                let Some(out) = alt.outputs[0].items.first() else {
                    continue;
                };
                alt.inputs[0].items.retain(|i| {
                    !(alt.kind == "minecraft:blasting" && smelted.contains(&i.item()))
                        && smoked.get(&i.item()) != Some(&out.item())
                });
                if alt.inputs[0].items.is_empty() {
                    continue;
                }
            }
            if variant == "farmersdelight:frying" {
                alt.time = create_engine::kitchen::STOVE_TICKS as u64;
            }
            if variant.starts_with("create:fan_") {
                alt.time = 0
            }
            if alt.kind == "minecraft:stonecutting" {
                alt.time = 50
            }
            if variant == "create:brewing_in_basin" {
                alt.heat = "heated".to_owned();
            }
            alt.kind = variant;
            alt.shapeless = false;
            book.push(h, alt);
        }
        book
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::serde_json::json;
    #[test]
    fn syrups_can_be_looked_up_without_a_bucket() {
        let slot = Slot {
            fluid: Some(("kubache_drinks:berry_syrup".into(), 250)),
            ..Slot::default()
        };
        let syrup = Subject::Fluid("kubache_drinks:berry_syrup");
        assert_eq!(slot.subjects().collect::<Vec<_>>(), [syrup]);
        let mut index = HashMap::new();
        for n in [2, 2, 4] {
            add(&mut index, syrup, n);
        }
        assert_eq!(index[&syrup], [2, 4]);
        assert!(!index.contains_key(&Subject::Fluid("kubache_drinks:sugar_syrup")));
    }
    #[test]
    fn mechanical_grid_keeps_the_holes() {
        let (w, s) =
            pattern(&json!({"pattern":[" AAA ","AAPAA","APSPA","AAPAA"," AAA "]})).unwrap();
        assert_eq!((w, s.len(), s[0], s[12], s[24]), (5, 25, ' ', 'S', ' '));
        assert!(pattern(&json!({"pattern":["aa","a"]})).is_none());
    }
    #[test]
    fn assembly_weights_are_not_independent_crushing_chances() {
        let weights = [json!({"chance":120}), json!({"chance":8})];
        assert_eq!(chances(&weights, true), vec![Some(93.75), Some(6.25)]);
        assert_eq!(
            chances(&[json!({}), json!({"chance":0.25})], false),
            vec![None, Some(25.)]
        );
    }
}

/// Show the complete yield of one placed feast, including the empty platter.
fn platter(h: &dyn ClientHost, name: &'static str) -> Option<Card> {
    let slot = |id: &str, count| stacks::stack(h, id, count).map(Slot::one);
    let mut inputs = vec![slot(&format!("farmersdelight:{name}_block"), 1)?];
    let mut output: Vec<(&str, u32)> = Vec::new();
    let mut bowls = 0;
    let mut remaining = Some(if name == "rice_roll_medley" { 8 } else { 4 });
    while let Some(left) = remaining {
        let portion = create_engine::feast::serve(name, left)?;
        bowls += u32::from(portion.needs_bowl);
        if let Some((_, count)) = output.iter_mut().find(|(id, _)| *id == portion.item) {
            *count += 1;
        } else {
            output.push((portion.item, 1));
        }
        remaining = portion.remaining;
    }
    if bowls > 0 {
        inputs.push(slot("minecraft:bowl", bowls)?);
    }
    let outputs = output
        .into_iter()
        .map(|(id, count)| {
            if id.contains(':') {
                slot(id, count)
            } else {
                slot(&format!("farmersdelight:{id}"), count)
            }
        })
        .collect::<Option<_>>()?;
    Some(Card {
        id: format!("farmersdelight:serving/{name}"),
        kind: "farmersdelight:serving",
        inputs,
        outputs,
        loops: 1,
        ..Card::default()
    })
}
