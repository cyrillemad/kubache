//! Dye preserves the credential. Demagnetization builds a new blank with
//! only the old card's display name and colour.
use super::*;
use create_engine::dye::DyeColor;

const MODEL: &str = "minecraft:item_model";
struct DyeCard {
    key: ItemKey,
    blank: ItemKey,
    ready: ItemKey,
    dyes: [ItemKey; 16],
}
pub(super) fn register(r: &mut dyn Registrar) {
    let recipe = DyeCard {
        key: r.item_key(KEY),
        blank: r.item_key(MAG),
        ready: r.item_key(CARD),
        dyes: DyeColor::ALL.map(|c| r.item_key(&format!("minecraft:{}_dye", c.name()))),
    };
    let reset = Demagnetize {
        blank: recipe.blank,
        ready: recipe.ready,
        nugget: r.item_key("minecraft:iron_nugget"),
    };
    r.register_crafting_recipe_serializer("kubache_locks:dye_card", recipe);
    r.register_crafting_recipe_serializer("kubache_locks:demagnetize", reset);
}

fn color(card: &ItemStack, id: &str) -> Option<DyeColor> {
    let Tag::String(model) = card.components()?.as_nbt().get(&MODEL.into())? else {
        return None;
    };
    let name = model.to_string_lossy();
    let suffix = name.strip_prefix(id)?.strip_prefix('_')?;
    DyeColor::ALL.into_iter().find(|c| c.name() == suffix)
}
fn paint(mut card: ItemStack, id: &str, dye: DyeColor) -> Option<ItemStack> {
    let model = format!("{id}_{}", dye.name());
    card.apply_components(&Compound::from([(
        MODEL.into(),
        Tag::String(model.as_str().into()),
    )]))
    .ok()?;
    Some(card)
}
pub(super) fn program(blank: &ItemStack, mut ready: ItemStack) -> Option<ItemStack> {
    ready.copy_component_from(blank, "minecraft:custom_name");
    match color(blank, MAG) {
        Some(dye) => paint(ready, CARD, dye),
        None => Some(ready),
    }
}
struct Demagnetize {
    blank: ItemKey,
    ready: ItemKey,
    nugget: ItemKey,
}

impl Demagnetize {
    fn input(&self, grid: CraftingGrid) -> Option<ItemStack> {
        let mut inputs = grid.cells.into_iter().flatten();
        let (mut card, mut metal) = (inputs.next()?, inputs.next()?);
        if card.item() == self.nugget {
            std::mem::swap(&mut card, &mut metal);
        }
        (inputs.next().is_none()
            && card.item() == self.ready
            && card.count() == 1
            && metal.item() == self.nugget)
            .then_some(card)
    }
    fn reset(&self, card: &ItemStack) -> Option<ItemStack> {
        let mut blank = ItemStack::new(self.blank, 1)?;
        blank.copy_component_from(card, "minecraft:custom_name");
        match color(card, CARD) {
            Some(dye) => paint(blank, MAG, dye),
            None => Some(blank),
        }
    }
}

impl CraftingRecipeKind for Demagnetize {
    type Value = ();
    fn decode(&self, json: &str) -> Result<(), String> {
        if json.split_whitespace().collect::<String>() == "{}" {
            Ok(())
        } else {
            Err("demagnetize takes no fields".into())
        }
    }
    fn write(&self, _: &()) -> Result<String, String> {
        Ok("{}".into())
    }
    fn matches(&self, _: &dyn LoopContext, _: &(), grid: CraftingGrid) -> bool {
        self.input(grid).is_some()
    }
    fn assemble(&self, _: &dyn LoopContext, _: &(), grid: CraftingGrid) -> Option<ItemStack> {
        self.reset(&self.input(grid)?)
    }
}

impl DyeCard {
    fn ingredients(&self, grid: CraftingGrid) -> Option<(ItemStack, &'static str, DyeColor)> {
        let mut inputs = grid.cells.into_iter().flatten();
        let (mut card, mut dye) = (inputs.next()?, inputs.next()?);
        if inputs.next().is_some() {
            return None;
        }
        if dye.item() == self.blank || dye.item() == self.ready || dye.item() == self.key {
            std::mem::swap(&mut card, &mut dye);
        }
        let id = if card.item() == self.key {
            KEY
        } else if card.item() == self.blank {
            MAG
        } else if card.item() == self.ready {
            CARD
        } else {
            return None;
        };
        let tint = DyeColor::ALL[self.dyes.iter().position(|k| *k == dye.item())?];
        if card.item() == self.blank {
            // Crafting takes one blank from the input slot per operation.
            card.set_count(1).ok()?;
        }
        (card.count() == 1 && color(&card, id) != Some(tint)).then_some((card, id, tint))
    }
}
impl CraftingRecipeKind for DyeCard {
    type Value = ();
    fn decode(&self, json: &str) -> Result<(), String> {
        if json.split_whitespace().collect::<String>() == "{}" {
            Ok(())
        } else {
            Err("dye_card takes no fields".into())
        }
    }
    fn write(&self, _: &()) -> Result<String, String> {
        Ok("{}".into())
    }
    fn matches(&self, _: &dyn LoopContext, _: &(), grid: CraftingGrid) -> bool {
        self.ingredients(grid).is_some()
    }
    fn assemble(&self, _: &dyn LoopContext, _: &(), grid: CraftingGrid) -> Option<ItemStack> {
        let (card, id, dye) = self.ingredients(grid)?;
        paint(card, id, dye)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::testing::FakeHost;

    #[test]
    fn demagnetizing_keeps_the_label_but_discards_the_credential() {
        let mut h = FakeHost::new();
        let nugget = "minecraft:iron_nugget";
        h.registries
            .resolve_items(
                [MAG, CARD, KEY, nugget]
                    .into_iter()
                    .map(|s| Identifier::parse(s).unwrap()),
            )
            .unwrap();
        let key = |id| stacks::key(&h, id).unwrap();
        let r = Demagnetize {
            ready: key(CARD),
            blank: key(MAG),
            nugget: key(nugget),
        };
        let mut card = paint(server::marked(&h, CARD, 42).unwrap(), CARD, DyeColor::Blue).unwrap();
        card.apply_components(&Compound::from([(
            "minecraft:custom_name".into(),
            Tag::String("Workshop".into()),
        )]))
        .unwrap();
        let one = |k| ItemStack::new(k, 1);
        let grid = |a, b| CraftingGrid::new(2, 2, vec![a, b, None, None]).unwrap();
        assert!(r.input(grid(one(r.blank), one(r.nugget))).is_none());
        assert!(r.input(grid(one(key(KEY)), one(r.nugget))).is_none());
        assert!(r.input(grid(Some(card.clone()), one(r.blank))).is_none());
        for g in [
            grid(Some(card.clone()), one(r.nugget)),
            grid(one(r.nugget), Some(card.clone())),
        ] {
            let blank = r.reset(&r.input(g).unwrap()).unwrap();
            assert_eq!(color(&blank, MAG), Some(DyeColor::Blue));
            assert_eq!(blank.item(), r.blank);
            let meta = blank.components().unwrap().as_nbt();
            assert!(!meta.contains_key(&"minecraft:custom_data".into()));
            assert_eq!(
                meta.get(&"minecraft:custom_name".into()),
                card.components()
                    .unwrap()
                    .as_nbt()
                    .get(&"minecraft:custom_name".into())
            );
            let reissued = program(&blank, server::marked(&h, CARD, 77).unwrap()).unwrap();
            assert_eq!(server::credential(&h, &reissued, Kind::Reader), Some(77));
            assert_eq!(server::label(&blank), None);
            assert_ne!(server::label(&reissued), server::label(&card));
        }
    }

    #[test]
    fn dye_before_and_after_binding_does_not_change_access() {
        let mut h = FakeHost::new();
        let dyes = DyeColor::ALL.map(|c| format!("minecraft:{}_dye", c.name()));
        h.registries
            .resolve_items(
                [MAG, CARD, KEY]
                    .into_iter()
                    .chain(dyes.iter().map(String::as_str))
                    .map(|id| Identifier::parse(id).unwrap()),
            )
            .unwrap();
        let key = |id: &str| stacks::key(&h, id).unwrap();
        let recipe = DyeCard {
            key: key(KEY),
            blank: key(MAG),
            ready: key(CARD),
            dyes: dyes.map(|id| key(&id)),
        };
        let one = |k| ItemStack::new(k, 1);
        let grid = |a, b| CraftingGrid::new(2, 2, vec![a, None, None, b]).unwrap();
        assert!(
            recipe
                .ingredients(grid(one(recipe.blank), one(recipe.ready)))
                .is_none()
        );
        let (single, _, _) = recipe
            .ingredients(grid(ItemStack::new(recipe.blank, 4), one(recipe.dyes[0])))
            .unwrap();
        assert_eq!(single.count(), 1);
        let cut = server::marked(&h, KEY, 789).unwrap();
        let key_id = server::label(&cut).unwrap();
        let (cut, id, tint) = recipe
            .ingredients(grid(Some(cut), one(recipe.dyes[1])))
            .unwrap();
        let cut = paint(cut, id, tint).unwrap();
        assert_eq!(color(&cut, KEY), Some(DyeColor::Orange));
        assert_eq!(server::credential(&h, &cut, Kind::Key), Some(789));
        assert_eq!(server::label(&cut), Some(key_id));
        assert!(
            recipe
                .ingredients(
                    CraftingGrid::new(
                        3,
                        1,
                        vec![one(recipe.blank), one(recipe.dyes[1]), one(recipe.dyes[2])]
                    )
                    .unwrap()
                )
                .is_none()
        );
        for (i, dye) in DyeColor::ALL.into_iter().enumerate() {
            let (blank, id, tint) = recipe
                .ingredients(grid(one(recipe.dyes[i]), one(recipe.blank)))
                .unwrap();
            assert_eq!(tint, dye);
            let blank = paint(blank, id, tint).unwrap();
            let ready = program(&blank, server::marked(&h, CARD, 1234).unwrap()).unwrap();
            assert_eq!(color(&ready, CARD), Some(dye));
            assert_eq!(server::credential(&h, &ready, Kind::Reader), Some(1234));
            assert!(
                recipe
                    .ingredients(grid(Some(ready.clone()), one(recipe.dyes[i])))
                    .is_none()
            );
            let card_id = server::label(&ready).unwrap();
            let (card, id, next) = recipe
                .ingredients(grid(Some(ready), one(recipe.dyes[(i + 1) % 16])))
                .unwrap();
            let repainted = paint(card, id, next).unwrap();
            assert_eq!(color(&repainted, CARD), Some(next));
            assert_eq!(server::label(&repainted), Some(card_id));
            assert_eq!(server::credential(&h, &repainted, Kind::Reader), Some(1234));
            assert_eq!(
                server::credential(
                    &h,
                    &paint(one(recipe.ready).unwrap(), CARD, dye).unwrap(),
                    Kind::Reader
                ),
                None
            );
        }
    }
}
