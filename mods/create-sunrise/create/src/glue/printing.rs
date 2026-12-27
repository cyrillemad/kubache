//! Printing uses ordinary deploying/filling recipes, specialized with the document
//! in the machine. Only the signed text travels to a copy, never arbitrary item data.
use super::{logistics::items, processing::stacks};
use crate::platform::{ClientHost, Compound, Host, ItemStack, ItemTooltipEvent, Tag, Text};
use create_engine::{deployer::Recipe, spout::Filling};

const PLATE: &str = "kubache_printing:printing_plate";
const BOOK: &str = "kubache_printing:book_impression";
const LEAF: &str = "kubache_printing:sheet_impression";
const CONTENT: &str = "minecraft:written_book_content";
const CUSTOM: &str = "minecraft:custom_data";
const MASTER: &str = "kubache_printing:master";
const SHEET: &str = "kubache_printing:sheet";

pub fn is_impression(id: &str) -> bool {
    matches!(id, BOOK | LEAF)
}

struct Document<'a> {
    content: &'a Compound,
    sheet: bool,
    pages: u32,
}

impl<'a> Document<'a> {
    fn read(data: &'a Compound, original: bool) -> Option<Self> {
        let extra = match data.get(&CUSTOM.into()) {
            Some(Tag::Compound(c)) => Some(c),
            _ => None,
        };
        let sheet = matches!(
            extra.and_then(|c| c.get(&SHEET.into())),
            Some(Tag::Int(1) | Tag::Byte(1))
        );
        let Tag::Compound(content) = (if original {
            data.get(&CONTENT.into())
        } else {
            extra?.get(&MASTER.into())
        })?
        else {
            return None;
        };
        if !matches!(content.get(&"generation".into()), None | Some(Tag::Int(0)))
            || !content.contains_key(&"title".into())
            || !matches!(content.get(&"author".into()), Some(Tag::String(_)))
        {
            return None;
        }
        let Tag::List(pages) = content.get(&"pages".into())? else {
            return None;
        };
        if !(1..=100).contains(&pages.len()) || (sheet && pages.len() != 1) {
            return None;
        }
        Some(Self {
            content,
            sheet,
            pages: pages.len() as u32,
        })
    }

    fn patch(&self, finished: bool) -> Compound {
        let mut patch = Compound::new();
        let mut extra = Compound::new();
        if self.sheet {
            extra.insert(SHEET.into(), Tag::Int(1));
        }
        let mut content = self.content.clone();
        if finished {
            // The final vanilla generation is readable but cannot be cloned again.
            content.insert("generation".into(), Tag::Int(2));
            patch.insert(CONTENT.into(), Tag::Compound(content));
            if self.sheet {
                patch.insert(
                    "minecraft:item_model".into(),
                    Tag::String("kubache_printing:writing_sheet".into()),
                );
            }
        } else {
            extra.insert(MASTER.into(), Tag::Compound(content));
        }
        if !extra.is_empty() {
            patch.insert(CUSTOM.into(), Tag::Compound(extra));
        }
        patch
    }

    fn output(&self, h: &dyn Host, id: &str, finished: bool) -> Option<String> {
        let mut result = stacks::stack(h, id, 1)?;
        result.apply_components(&self.patch(finished)).ok()?;
        let key = items::key_of(h, &result);
        key.contains('#').then_some(key)
    }
}

pub fn deploy(
    h: &dyn Host,
    mut r: Recipe,
    tool: impl FnOnce() -> Option<ItemStack>,
) -> Option<Recipe> {
    let Some(out) = r.results.first_mut() else {
        return Some(r);
    };
    let original = out.item == PLATE;
    if !original && !is_impression(&out.item) {
        return Some(r);
    }
    let tool = tool()?;
    let doc = Document::read(tool.components()?.as_nbt(), original)?;
    if original {
        if stacks::id(h, &tool) != "minecraft:written_book" {
            return None;
        }
        r.keep_held = true;
    } else if stacks::id(h, &tool) != PLATE || (out.item == LEAF) != doc.sheet {
        return None;
    }
    out.item = doc.output(h, &out.item, false)?;
    Some(r)
}

pub fn finish(
    h: &dyn Host,
    stack: &ItemStack,
    recipes: &[Filling],
    dispensing: bool,
) -> Option<Filling> {
    let id = stacks::id(h, stack);
    let mut step = recipes
        .iter()
        .find(|r| r.item == id && r.result == "minecraft:written_book")?
        .clone();
    let doc = Document::read(stack.components()?.as_nbt(), false)?;
    if doc.sheet != (id == LEAF) {
        return None;
    }
    step.amount = step.amount.checked_mul(doc.pages)?;
    // A spout can hold a stack indefinitely waiting for ink. Serialize a
    // complete copy only on its actual dispensing tick.
    if dispensing {
        step.result = doc.output(h, &step.result, true)?;
    }
    Some(step)
}

pub fn tooltip(h: &dyn ClientHost, e: &mut ItemTooltipEvent<'_>) {
    if !matches!(e.stack.item().id(h), Some(PLATE | BOOK | LEAF)) {
        return;
    }
    let Some(stack) = e.stack.project() else {
        return;
    };
    let Some(doc) = stack
        .components()
        .and_then(|c| Document::read(c.as_nbt(), false))
    else {
        return;
    };
    let text = |key: &str| {
        let tag = doc.content.get(&key.into())?;
        let tag = if let Tag::Compound(c) = tag {
            c.get(&"raw".into())?
        } else {
            tag
        };
        if let Tag::String(s) = tag {
            Some(s.to_string_lossy())
        } else {
            None
        }
    };
    if let (Some(title), Some(author)) = (text("title"), text("author")) {
        let _ = e.lines.insert(
            e.lines.len().min(1),
            Text::literal(format!("«{title}» · {author}")),
            0xffefc276,
        );
    }
    let material = if doc.sheet {
        "minecraft:paper"
    } else {
        "minecraft:book"
    };
    if let Some(name) = stacks::stack(h, material, 1).and_then(|s| h.hover_name(&s).ok()) {
        let _ = e.lines.push(name, 0xffaaaaaa);
    }
    let _ = e
        .lines
        .push(Text::literal(format!("{} mB", doc.pages * 5)), 0xffaaaadd);
}

#[cfg(test)]
mod printing_tests {
    use super::*;
    use crate::platform::{Identifier, testing::FakeHost};
    use create_engine::{deployer::Deployer, processing::Output, tank::Ingredient};
    const WRITTEN: &str = "minecraft:written_book";

    fn recipe(id: &str) -> Recipe {
        Recipe {
            id: id.into(),
            target: vec![],
            tool: vec![],
            results: vec![Output {
                item: id.into(),
                count: 1,
                chance: 1.0,
            }],
            keep_held: false,
        }
    }

    #[test]
    fn original_plate_and_impression_round_trip_through_belt_keys() {
        let mut h = FakeHost::new();
        h.registries
            .resolve_items(
                [WRITTEN, PLATE, BOOK, LEAF]
                    .into_iter()
                    .map(|id| Identifier::parse(id).unwrap()),
            )
            .unwrap();
        for sheet in [false, true] {
            let (target, wrong, n) = if sheet {
                (LEAF, BOOK, 1)
            } else {
                (BOOK, LEAF, 3)
            };
            let page = Tag::Compound(Compound::from([
                ("text".into(), Tag::String("Тираж".into())),
                ("bold".into(), Tag::Byte(1)),
            ]));
            let mut content = Compound::from([
                ("title".into(), Tag::String("Заголовок".into())),
                ("author".into(), Tag::String("Автор".into())),
                ("pages".into(), Tag::List(vec![page; n])),
            ]);
            let mut source = stacks::stack(&h, WRITTEN, 1).unwrap();
            let mut extra = Compound::from([("other:private".into(), Tag::Int(7))]);
            if sheet {
                extra.insert(SHEET.into(), Tag::Int(1));
            }
            source
                .apply_components(&Compound::from([
                    (CUSTOM.into(), Tag::Compound(extra)),
                    (CONTENT.into(), Tag::Compound(content.clone())),
                ]))
                .unwrap();
            let plate_recipe = deploy(&h, recipe(PLATE), || Some(source.clone())).unwrap();
            let mut d = Deployer {
                held: Some((WRITTEN.into(), 1)),
                ..Default::default()
            };
            let before = d.clone();
            d.use_for(&plate_recipe, 0, None);
            assert_eq!(d, before);
            let plate = items::stack_of(&h, &plate_recipe.results[0].item, 1).unwrap();
            assert!(deploy(&h, recipe(wrong), || Some(plate.clone())).is_none());
            let stamp = deploy(&h, recipe(target), || Some(plate)).unwrap();
            d.held = Some((PLATE.into(), 1));
            for _ in 0..127 {
                d.use_for(&stamp, 128, None);
            }
            assert_eq!(d.held_damage, 127);
            d.use_for(&stamp, 128, None);
            assert!(d.held.is_none());
            let impression = items::stack_of(&h, &stamp.results[0].item, 1).unwrap();
            let filling = Filling {
                item: target.into(),
                result: WRITTEN.into(),
                amount: 5,
                fluid: Ingredient::of_key("kubache_printing:ink").unwrap(),
            };
            assert!(
                finish(
                    &h,
                    &stacks::stack(&h, target, 1).unwrap(),
                    std::slice::from_ref(&filling),
                    true
                )
                .is_none()
            );
            let step = finish(&h, &impression, &[filling], true).unwrap();
            assert_eq!(step.amount, 5 * n as u32);
            let copy = items::stack_of(&h, &step.result, 1).unwrap();
            let data = copy.components().unwrap().as_nbt();
            content.insert("generation".into(), Tag::Int(2));
            assert_eq!(data.get(&CONTENT.into()), Some(&Tag::Compound(content)));
            if sheet {
                let expected = Compound::from([(SHEET.into(), Tag::Int(1))]);
                assert_eq!(data.get(&CUSTOM.into()), Some(&Tag::Compound(expected)));
            } else {
                assert!(!data.contains_key(&CUSTOM.into()));
            }
            assert!(deploy(&h, recipe(PLATE), || Some(copy)).is_none());
        }
    }
}
