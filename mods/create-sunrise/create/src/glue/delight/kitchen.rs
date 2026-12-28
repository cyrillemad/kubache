//! Native containers own the stacks. Only the recipe id and elapsed cooking time
//! are saved alongside them. The finished-meal preview is never a real slot.
use crate::glue::{processing::stacks, states};
use crate::platform::*;
use create_engine::kitchen::{self, Dish, Slots, State};
use std::{cell::RefCell, collections::HashMap, sync::Arc};

const COOK: &str = "farmersdelight:cooking";
const POT: &str = "farmersdelight:cooking_pot";
const STOVE: &str = "farmersdelight:stove";
const STEP: i32 = 5;
const TIMERS: [&str; 6] = [
    "FD_Cook0", "FD_Cook1", "FD_Cook2", "FD_Cook3", "FD_Cook4", "FD_Cook5",
];

#[derive(Default)]
struct Book {
    meals: Vec<(i32, Dish<ItemKey>)>,
    grill: HashMap<ItemKey, Dish<ItemKey>>,
}
thread_local! { static BOOK:RefCell<Book>=RefCell::default(); }

pub(super) fn clear() {
    BOOK.with_borrow_mut(|b| *b = Book::default());
}

fn serving_count(result: &serde_json::Value) -> Option<u32> {
    match result.get("count") {
        None => Some(1),
        Some(n) => u32::try_from(n.as_u64()?).ok().filter(|n| *n > 0),
    }
}

pub(super) fn reload(cx: &dyn ReloadContext) {
    let keys: HashMap<_, _> = cx
        .item_keys()
        .into_iter()
        .filter_map(|k| Some((cx.item_key_id(k)?, k)))
        .collect();
    let mut book = Book::default();
    let meals = cx.recipes_of_type(COOK);
    let mut sorted: Vec<_> = meals.iter().collect();
    sorted.sort_by_key(|r| &r.id);
    book.meals = sorted
        .into_iter()
        .enumerate()
        .filter_map(|(i, r)| {
            let j = &*r.json;
            let mut bowl = false;
            let mut ingredients = Vec::new();
            for ingredient in j["ingredients"].as_array()? {
                let name = ingredient.as_str()?;
                if name == "minecraft:bowl" && !bowl {
                    bowl = true;
                } else {
                    ingredients.push(*keys.get(name)?);
                }
            }
            let output = *keys.get(j["results"][0]["id"].as_str()?)?;
            let ticks = i32::try_from(j["processing_time"].as_i64()?).ok()?.max(1);
            Some((
                i as i32 + 1,
                Dish {
                    id: r.id.clone(),
                    ingredients,
                    bowl,
                    output,
                    count: serving_count(&j["results"][0])?,
                    ticks,
                },
            ))
        })
        .collect();
    for r in cx.recipes_of_type("minecraft:campfire_cooking").iter() {
        let (Some(input), Some(result)) = (r.ingredients.first(), r.results.first()) else {
            continue;
        };
        if result.count() != 1 {
            continue;
        }
        for key in input.order.iter().filter_map(|id| keys.get(id.as_str())) {
            book.grill.entry(*key).or_insert_with(|| Dish {
                id: r.id.clone(),
                ingredients: vec![*key],
                bowl: false,
                output: result.item(),
                count: 1,
                ticks: kitchen::STOVE_TICKS,
            });
        }
    }
    BOOK.with_borrow_mut(|b| *b = book);
}

#[derive(Clone, Copy)]
struct Machine {
    pot: bool,
    bowl: ItemKey,
}
struct Rule(Machine);
static BUBBLE: std::sync::OnceLock<ParticleKey> = std::sync::OnceLock::new();
static STEAM: std::sync::OnceLock<ParticleKey> = std::sync::OnceLock::new();
thread_local! {
    static FX_RANDOM: RefCell<create_engine::processing::Rng> = RefCell::new(create_engine::processing::Rng::new(0xC00C));
}

fn random() -> f32 {
    FX_RANDOM.with_borrow_mut(|r| r.next_float())
}

pub(super) fn register(r: &mut dyn Registrar) {
    let _ = BUBBLE.set(r.particle_key("minecraft:bubble_pop"));
    let _ = STEAM.set(r.particle_key("minecraft:cloud"));
    r.register_recipe_type(COOK);
    r.register_raw_recipe_serializer(COOK, COOK);
    for id in [POT, STOVE] {
        let pot = id == POT;
        let machine = Machine {
            pot,
            bowl: r.item_key("minecraft:bowl"),
        };
        let block = r.block_key(id);
        r.block_part(block, Open);
        r.block_container(
            &block,
            ModContainer {
                slots: if pot { 8 } else { 12 },
                inputs: (0..if pot { 7 } else { 6 }).collect(),
                outputs: if pot { vec![7] } else { (6..12).collect() },
                faces: std::array::from_fn(|i| match (pot, i) {
                    (true, 0) => vec![7],
                    (false, 0) => (6..12).collect(),
                    // A heater usually occupies the bottom. Side funnels can
                    // extract the meal while a hopper supplies bowls.
                    (true, 2..) => vec![6, 7],
                    _ => (0..6).collect(),
                }),
                insert_rules: vec![],
                menu: Some(id.into()),
            },
        );
        let kind = r.block_entity_type(id).blocks(&[id]).build();
        if let Err(e) = r.block_entity_part(&kind, machine) {
            r.refuse(&format!("Kitchen block entity {id}: {e:?}"));
        }
        r.menu_part(id, Rule(machine));
        if let Err(e) = r.register_menu_screen(
            id,
            Arc::new(move |host: &dyn ClientHost, _: MenuScreenOpen<'_>| Some(screen(host, pot))),
        ) {
            r.refuse(&format!("Kitchen screen {id}: {e:?}"));
        }
    }
}

impl Machine {
    fn accepts(&self, slot: usize, item: ItemKey) -> bool {
        if self.pot {
            if item == self.bowl {
                slot == 6
            } else {
                slot < 6
            }
        } else {
            slot < 6
        }
    }
}
#[crate::platform::sunrise_part]
impl MenuPart for Rule {
    fn menu_slot_rules(&self, _: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container == MenuContainer::Main && !self.0.accepts(event.slot, event.stack.item())
        {
            event.may_place = false;
        }
    }
}

// These blocks inherit orientation from glazed terracotta. Its native use
// action has no menu, so explicitly open the provider of the clicked entity.
struct Open;

#[crate::platform::sunrise_part]
impl BlockPart for Open {
    fn use_item_on(
        &self,
        _: HostSide<'_>,
        _: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        Some(InteractionResult::TryWithEmptyHand)
    }

    fn use_without_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return Some(InteractionResult::Success);
        };
        let click = event.click;
        let player = host.player(click.player)?;
        if !player.may_interact_at(&*host, click.pos)? {
            return Some(InteractionResult::Fail);
        }
        let lv = player.level(&*host)?;
        let entity = host.block_entity(lv, click.pos)?;
        Some(if player.open_menu(host, entity).ok()? {
            InteractionResult::Success
        } else {
            InteractionResult::Fail
        })
    }
}

#[crate::platform::sunrise_part]
impl BlockPart for Machine {}
#[crate::platform::sunrise_part]
impl BlockEntityPart for Machine {
    fn block_entity_client_tick(&self, event: &mut BlockEntityClientTickEvent<'_>) {
        if !self.pot {
            return;
        }
        let bubbles = random() < 0.2;
        let steam = random() < 0.05;
        let boil = random() < 0.01;
        if !(bubbles || steam || boil) {
            return;
        }
        let Some(([x, y, z], meal)) = event.subject.with_view(|v| {
            (
                v.position(),
                v.item_slot(7).and_then(|s| s.item()).is_some(),
            )
        }) else {
            return;
        };
        let host = event.subject.host();
        let at = [x, y, z].map(|i| f64::from(i) + 0.5);
        let Some(camera) = host.camera_entity().and_then(|e| e.position(&*host)) else {
            return;
        };
        let d2 = camera
            .into_iter()
            .zip(at)
            .map(|(a, b)| (a - b).powi(2))
            .sum::<f64>();
        if d2 >= 32.0 * 32.0 {
            return;
        }
        let hot = host
            .level(host.dimension())
            .and_then(|l| l.block_state(&*host, [x, y - 1, z]))
            .and_then(|s| host.block_state_string(s))
            .is_some_and(|text| {
                let (id, props) = states::split(&text);
                kitchen::heated(id, &props)
            });
        if !hot {
            return;
        }
        if boil && d2 < 16.0 * 16.0 {
            let id = if meal {
                "farmersdelight:block.cooking_pot.boil_soup"
            } else {
                "farmersdelight:block.cooking_pot.boil"
            };
            host.play_local_sound(
                &SoundPlay::at(id, SoundSource::Blocks, at)
                    .with_volume(0.5)
                    .with_pitch(0.9 + 0.2 * random()),
                0,
            );
        }
        let offset = |width: f64| (f64::from(random()) - 0.5) * width;
        if bubbles && let Some(&key) = BUBBLE.get() {
            host.add_particle(
                &ParticleOptions::simple(key),
                [at[0] + offset(0.6), at[1] + 0.2, at[2] + offset(0.6)],
                [0.0; 3],
            );
        }
        if steam && let Some(&key) = STEAM.get() {
            let rise = if random() < 0.5 { 0.015 } else { 0.005 };
            host.add_particle(
                &ParticleOptions::simple(key),
                [at[0] + offset(0.4), at[1], at[2] + offset(0.4)],
                [0.0, rise, 0.0],
            );
        }
    }

    fn can_place_item(&self, event: &mut CanPlaceItemEvent<'_>) -> Option<bool> {
        Some(self.accepts(event.slot, event.stack.item()))
    }
    fn block_entity_tick(&self, event: &mut BlockEntityTickEvent<'_>) {
        let tick = &mut event.subject;
        let Some((lv, [x, y, z])) = tick
            .with_view(|v| {
                if (0..6).any(|i| v.item_slot(i).and_then(|s| s.item()).is_some())
                    || v.data_slots().iter().any(|&x| x != 0)
                    || !v.nbt().is_empty()
                        && TIMERS
                            .iter()
                            .take(if self.pot { 1 } else { 6 })
                            .any(|k| v.nbt().contains_key(&(*k).into()))
                {
                    Some((v.level(), v.position()))
                } else {
                    None
                }
            })
            .flatten()
        else {
            return;
        };
        if (lv.game_time(tick.host()).unwrap_or_default() + i64::from(x) + i64::from(z))
            % i64::from(STEP)
            != 0
        {
            return;
        }
        let Some(slots): Option<Slots<ItemKey>> = tick.with_view(|v| {
            std::array::from_fn(|i| {
                let s = v.item_slot(i as u32)?;
                Some((s.item()?, s.count()))
            })
        }) else {
            return;
        };
        BOOK.with_borrow(|book| {
            if self.pot {
                let recipe = book
                    .meals
                    .iter()
                    .find_map(|(index, d)| Some((*index, d, d.portion(&slots)?)));
                let heat = recipe.is_some()
                    && lv
                        .block_state(tick.host(), [x, y - 1, z])
                        .and_then(|s| tick.host().block_state_string(s))
                        .is_some_and(|text| {
                            let (id, props) = states::split(&text);
                            kitchen::heated(id, &props)
                        });
                self.lane(tick, 0, recipe, heat);
            } else {
                tick.with_view(|mut v| {
                    if v.data_slots().len() != 6 {
                        v.set_data_slots(&[0; 6]);
                    }
                });
                for (i, s) in slots.iter().enumerate() {
                    let dish = s.and_then(|(key, _)| book.grill.get(&key)).map(|d| {
                        let mut take = [0; 6];
                        take[i] = 1;
                        (0, d, take)
                    });
                    self.lane(tick, i, dish, true);
                }
            }
        });
    }
}

impl Machine {
    fn lane(
        &self,
        tick: &mut BlockEntityScope<'_>,
        i: usize,
        recipe: Option<(i32, &Dish<ItemKey>, [u32; 6])>,
        heat: bool,
    ) {
        let timer = TIMERS[i];
        let Some((index, dish, take)) = recipe else {
            if let Some(Some(handle)) = tick.with_view(|mut v| {
                if self.pot {
                    v.set_data_slots(&[0; 4]);
                } else {
                    v.set_data_slot(i as u32, 0);
                }
                v.set_nbt(timer.into(), None).then(|| v.handle())
            }) {
                let _ = handle.set_changed(tick.host());
            }
            return;
        };
        let output = if self.pot { 7 } else { i as u32 + 6 };
        let limit = tick.host().max_stack_size(dish.output).unwrap_or(1);
        let Some((elapsed, bowl, room)) = tick.with_view(|v| {
            let elapsed = match v.nbt().get(&timer.into()) {
                Some(Tag::String(s)) => s
                    .to_string_lossy()
                    .split_once('/')
                    .and_then(|(n, id)| (id == dish.id).then(|| n.parse::<i32>().ok()).flatten())
                    .unwrap_or_default(),
                _ => 0,
            };
            let bowl = !dish.bowl || v.item_slot(6).and_then(|s| s.item()) == Some(self.bowl);
            let room = v
                .item_slot(output)
                .and_then(|s| {
                    s.item().map(|k| {
                        k == dish.output
                            && dish.fits(s.count(), limit)
                            && s.to_owned()
                                .is_some_and(|o| o.same_components(&ItemStack::of(k)))
                    })
                })
                .unwrap_or_else(|| dish.fits(0, limit));
            (elapsed, bowl, room)
        }) else {
            return;
        };
        let (next, state) = kitchen::advance(elapsed, dish.ticks, heat, bowl, room, STEP);
        if state == State::Serve {
            // No inventory writes outside the transaction, including when a
            // multi-ingredient portion is split across several stacks.
            let commit = tick.transaction(|scope, _| {
                scope
                    .with_view(|mut v| {
                        let mut consume = |slot, n| {
                            let input = v.item_slot(slot).and_then(|s| s.to_owned()).ok_or(())?;
                            if input.count() < n {
                                return Err(());
                            }
                            v.set_item_slot(slot, input.shrink(n)).map_err(|_| ())
                        };
                        for (j, &n) in take.iter().enumerate() {
                            if n > 0 {
                                consume(j as u32, n)?;
                            }
                        }
                        if dish.bowl {
                            consume(6, 1)?;
                        }
                        let result =
                            if let Some(mut out) = v.item_slot(output).and_then(|s| s.to_owned()) {
                                if out.item() != dish.output
                                    || !dish.fits(out.count(), limit)
                                    || !out.same_components(&ItemStack::of(dish.output))
                                {
                                    return Err(());
                                }
                                out.grow(dish.count).map_err(|_| ())?;
                                out
                            } else {
                                if !dish.fits(0, limit) {
                                    return Err(());
                                }
                                let mut stack = ItemStack::of(dish.output);
                                if dish.count > 1 {
                                    stack.grow(dish.count - 1).map_err(|_| ())?;
                                }
                                stack
                            };
                        v.set_item_slot(output, Some(result)).map_err(|_| ())?;
                        v.set_nbt(timer.into(), None);
                        Ok::<_, ()>(v.handle())
                    })
                    .ok_or(())?
            });
            let Ok(handle) = commit else {
                return;
            };
            let _ = handle.set_changed(tick.host());
        } else if let Some(Some(handle)) = tick.with_view(|mut v| {
            let value =
                (next > 0).then(|| Tag::String(format!("{next}/{}", dish.id).as_str().into()));
            v.set_nbt(timer.into(), value).then(|| v.handle())
        }) {
            let _ = handle.set_changed(tick.host());
        }
        tick.with_view(|mut v| {
            let percent = (i64::from(next) * 100 / i64::from(dish.ticks)) as i32;
            if self.pot {
                v.set_data_slots(&[percent, index, state as i32, heat as i32]);
            } else {
                v.set_data_slot(i as u32, percent);
            }
        });
    }
}

const PANEL: &str = "farmersdelight:gui/cooking_pot";
fn status(data: &[i32]) -> &'static str {
    match data.get(2).copied().unwrap_or_default() {
        n if n == State::Cold as i32 => "kubache.kitchen.heat",
        n if n == State::Cooking as i32 => "kubache.kitchen.cooking",
        n if n == State::Bowl as i32 => "kubache.kitchen.bowl",
        n if n == State::Full as i32 => "kubache.kitchen.full",
        n if n == State::Serve as i32 => "kubache.kitchen.ready",
        _ => "kubache.kitchen.empty",
    }
}

fn screen(host: &dyn ClientHost, pot: bool) -> MenuScreen {
    let layout = MenuScreenLayout {
        width: 176.,
        height: 166.,
        inventory_x: 8.,
        inventory_y: 84.,
        slots: (0..if pot { 8 } else { 12 })
            .map(|i| {
                let position = if pot {
                    match i {
                        6 => [92., 55.],
                        7 => [124., 55.],
                        _ => [30. + 18. * (i % 3) as f32, 17. + 18. * (i / 3) as f32],
                    }
                } else {
                    [20. + 24. * (i % 6) as f32, 18. + 34. * (i / 6) as f32]
                };
                Some(ScreenSlot {
                    position,
                    no_item_icon: None,
                })
            })
            .collect(),
        own_labels: true,
        own_background: pot,
        ..Default::default()
    };
    let recipes = host.recipes_of_type(COOK);
    let mut sorted: Vec<_> = recipes.iter().collect();
    sorted.sort_by_key(|r| &r.id);
    let previews: Vec<_> = sorted
        .into_iter()
        .map(|r| {
            stacks::stack(
                host,
                r.json["results"][0]["id"].as_str()?,
                serving_count(&r.json["results"][0])?,
            )
        })
        .collect();
    MenuScreen::new(layout).with_draw(move |host, frame, draw| {
        let [x, y] = frame.origin;
        let title = if pot {
            "block.farmersdelight.cooking_pot"
        } else {
            "block.farmersdelight.stove"
        };
        if pot {
            draw.sprite(PANEL, [0., 0., 176., 166.], [x, y, 176., 166.], None);
            if frame.data.get(3) == Some(&1) {
                draw.sprite(
                    PANEL,
                    [176., 0., 17., 15.],
                    [x + 47., y + 55., 17., 15.],
                    None,
                );
            }
            let width = (frame.data.first().copied().unwrap_or_default() as f32 * 0.24).round();
            if width > 0. {
                draw.sprite(
                    PANEL,
                    [176., 15., width, 17.],
                    [x + 89., y + 25., width, 17.],
                    None,
                );
            }
            if let Some(Some(stack)) = frame
                .data
                .get(1)
                .and_then(|i| previews.get((*i - 1) as usize))
            {
                draw.item_stack(stack, [x + 124., y + 26.], 16.);
            }
            draw.text(
                &host.translate(status(frame.data)).unwrap_or_default(),
                [x + 8., y + 73.],
                0xff404040,
                false,
            );
        } else {
            for i in 0..6 {
                let left = x + 20. + 24. * i as f32;
                let width = frame.data.get(i).copied().unwrap_or_default() as f32 * 0.16;
                draw.fill([left, y + 41., 16., 3.], 0xff66605c);
                if width > 0. {
                    draw.fill([left, y + 41., width, 3.], 0xffffab38);
                }
            }
            draw.text(
                &host.translate("container.inventory").unwrap_or_default(),
                [x + 8., y + 73.],
                0xff404040,
                false,
            );
        }
        draw.text(
            &host.translate(title).unwrap_or_default(),
            [x + 8., y + 6.],
            0xff404040,
            false,
        );
    })
}
