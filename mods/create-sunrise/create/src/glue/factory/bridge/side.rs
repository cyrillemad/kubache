//! The lines' surroundings (`factory::Surroundings`) answered by the old world (design 4.6,
//! "hand-off from a belt to the old path").
//!
//! The core asks about a line and an `ItemView`; the old world answers about a belt (its
//! controller) and a whole engine `belt::Item`, through the very `belt::Surroundings` the old
//! path ticks with (`logistics::belt::BeltSide`). This adapter builds the engine item from the
//! view and the bridge's side data, asks, and turns the answer back: what a callback changed in
//! the item's side data is kept, and a new item gets its key interned and a tag, by which the
//! store finds the whole item again when the core lands it.

use super::store::Parts;
use create_engine::belt::{self as eb, Item};
use create_engine::kinetics::Dir;
use factory::{Ending, FunnelOnBelt, ItemView, LineId, NewItem, Pos, Process, TunnelStep, Uid};

/// The old world around the belts: the engine's surroundings of the belt at controller `c`
/// (`belt::Surroundings`, same meanings). A belt that is gone answers as if nothing were there.
pub(crate) trait OldWorld {
    fn ending(&mut self, c: Pos) -> eb::Ending;
    fn insert(&mut self, c: Pos, item: &Item) -> Option<u8>;
    fn process(
        &mut self,
        c: Pos,
        segment: i32,
        item: &mut Item,
        locked: bool,
    ) -> Option<eb::Process>;
    fn tunnel(&mut self, c: Pos, segment: i32, item: &mut Item) -> eb::TunnelStep;
    fn funnel(&mut self, c: Pos, segment: i32) -> Option<(create_engine::funnel::OnBelt, Dir)>;
    fn funnel_insert(&mut self, c: Pos, segment: i32, item: &Item) -> Option<u8>;
    /// `BeltInventory.eject`: `item` is thrown off the end of the belt.
    fn eject(&mut self, c: Pos, item: &Item);
    /// Which segments of the belt at `c` may have a machine, funnel or tunnel to ask
    /// (`factory::Points`); everything when unsure.
    fn points(&mut self, c: Pos) -> factory::Points {
        let _ = c;
        factory::Points::ALL
    }
}

/// The core's segment for the engine's: `u8::MAX` is -1 (just past the start).
fn segment(s: u8) -> i32 {
    if s == u8::MAX { -1 } else { i32::from(s) }
}

pub(crate) struct Adapter<'a, 'w> {
    pub parts: Parts<'a>,
    pub world: &'w mut dyn OldWorld,
}

impl Adapter<'_, '_> {
    fn controller(&self, line: LineId) -> Option<Pos> {
        self.parts.by_line.get(&line).copied()
    }

    /// Keeps what a callback changed in item `uid`'s side data.
    fn keep(&mut self, uid: Uid, i: &Item) {
        if let Some(e) = self.parts.extra.get_mut(&uid) {
            e.angle = i.angle;
            e.inserted_at = i.inserted_at;
            e.inserted_from = i.inserted_from;
            e.fan = i.fan;
            e.progress = i.progress.clone();
            e.held_externally = i.held_externally;
            e.at_funnel = i.at_funnel;
            e.stalled = i.stalled;
        }
    }

    /// How much of `item` was taken when `left` of it is left. With none taken, `line` waits for
    /// the belts that had no room (`items::accepts_from_side`).
    fn took_or_waits(&mut self, line: LineId, item: &ItemView, left: Option<u8>) -> u8 {
        let took = left.map_or(0, |left| item.count.saturating_sub(left));
        if took == 0 {
            self.parts.gates.borrow_mut().wait(line);
        }
        took
    }

    /// The core's new item for an engine item the old world made on `line`, tagged so the
    /// store keeps it whole until the core lands it.
    fn new_item(&mut self, line: LineId, i: &Item) -> NewItem {
        let id = self.parts.interner.intern(&i.item);
        let tag = *self.parts.next_tag;
        *self.parts.next_tag = tag.wrapping_add(1).max(1);
        self.parts.tagged.insert(tag, (line, id, i.clone()));
        super::store::new_item(id, i, tag)
    }
}

impl factory::Surroundings for Adapter<'_, '_> {
    fn ending(&mut self, line: LineId) -> Ending {
        let Some(c) = self.controller(line) else {
            return Ending::Blocked;
        };
        match self.world.ending(c) {
            eb::Ending::Eject => Ending::Eject,
            eb::Ending::Insert => Ending::Insert,
            eb::Ending::Blocked => Ending::Blocked,
        }
    }

    fn insert_at_end(&mut self, line: LineId, item: &ItemView) -> u8 {
        let Some(c) = self.controller(line) else {
            return 0;
        };
        let i = self.parts.item(item);
        self.parts.gates.borrow_mut().asking();
        let left = self.world.insert(c, &i);
        self.took_or_waits(line, item, left)
    }

    fn process(&mut self, line: LineId, seg: u8, item: &ItemView, locked: bool) -> Option<Process> {
        let c = self.controller(line)?;
        let mut i = self.parts.item(item);
        let out = self.world.process(c, segment(seg), &mut i, locked);
        self.keep(item.uid, &i);
        Some(match out? {
            eb::Process::Pass => Process::Pass,
            eb::Process::Hold => Process::Hold,
            eb::Process::Remove => Process::Remove,
            eb::Process::Convert { held, outputs } => Process::Convert {
                // Legacy callbacks may still return Some(empty).
                // Discard it before assigning a tag or queuing another operation.
                held: held.filter(|h| !h.is_empty()).map(|mut h| {
                    // Exactly at the centre, a reload would skip this machine.
                    h.position =
                        factory::lines::held_position(segment(seg), self.parts.positive(c));
                    self.new_item(line, &h)
                }),
                outputs: outputs
                    .iter()
                    .filter(|o| !o.is_empty())
                    .map(|o| self.new_item(line, o))
                    .collect(),
            },
        })
    }

    fn eject(&mut self, line: LineId, item: &ItemView) {
        let Some(c) = self.controller(line) else {
            return;
        };
        let i = self.parts.item(item);
        self.world.eject(c, &i);
    }

    fn tunnel(&mut self, line: LineId, seg: u8, item: &ItemView) -> (TunnelStep, u8) {
        let Some(c) = self.controller(line) else {
            return (TunnelStep::Pass, 0);
        };
        let mut i = self.parts.item(item);
        let step = self.world.tunnel(c, segment(seg), &mut i);
        self.keep(item.uid, &i);
        let took = item.count.saturating_sub(i.count);
        let step = match step {
            eb::TunnelStep::Pass => TunnelStep::Pass,
            eb::TunnelStep::Stuck => TunnelStep::Stuck,
            eb::TunnelStep::Hold => TunnelStep::Hold,
        };
        (step, took)
    }

    fn funnel(&mut self, line: LineId, seg: u8) -> Option<FunnelOnBelt> {
        let c = self.controller(line)?;
        let (f, _movement) = self.world.funnel(c, segment(seg))?;
        use create_engine::funnel::BeltShape;
        if f.shape == BeltShape::Pushing {
            return None;
        }
        Some(FunnelOnBelt {
            facing: super::store::dir_to_core(f.facing),
            powered: f.powered,
            extended: f.shape == BeltShape::Extended,
        })
    }

    fn funnel_insert(&mut self, line: LineId, seg: u8, item: &ItemView) -> u8 {
        let Some(c) = self.controller(line) else {
            return 0;
        };
        let i = self.parts.item(item);
        self.parts.gates.borrow_mut().asking();
        let left = self.world.funnel_insert(c, segment(seg), &i);
        self.took_or_waits(line, item, left)
    }

    fn points(&mut self, line: LineId) -> factory::Points {
        match self.controller(line) {
            Some(c) => self.world.points(c),
            None => factory::Points::ALL,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::fake_lines::FakeLines;
    use super::super::store::{LineStore, Store};
    use super::*;
    use create_engine::belt::Inventory;
    use factory::{Record, Surroundings};

    /// An old world that answers from fixed values and records what it was asked.
    #[derive(Default)]
    pub(crate) struct ScriptedWorld {
        pub ending: Option<eb::Ending>,
        /// What `insert` leaves of an item.
        pub insert_left: Option<u8>,
        pub tunnel_takes: u8,
        pub convert_to: Option<&'static str>,
        /// The converted item comes out locked (a press's outputs).
        pub convert_locked: bool,
        pub consume_one: bool,
        pub track: Option<(bool, [usize; 3])>,
        pub inserted: Vec<Item>,
        pub ejected: Vec<Item>,
    }

    impl OldWorld for ScriptedWorld {
        fn ending(&mut self, _c: Pos) -> eb::Ending {
            self.ending.unwrap_or(eb::Ending::Eject)
        }
        fn insert(&mut self, _c: Pos, item: &Item) -> Option<u8> {
            self.inserted.push(item.clone());
            self.insert_left
        }
        fn process(
            &mut self,
            _c: Pos,
            segment: i32,
            item: &mut Item,
            locked: bool,
        ) -> Option<eb::Process> {
            if let Some((reverse, uses)) = &mut self.track {
                let step = if *reverse { 4 - segment } else { segment };
                if !(0..3).contains(&step) {
                    return None;
                }
                assert_ne!(item.count, 0);
                assert_eq!(
                    item.progress.as_ref().map_or(0, |p| p.step),
                    step as u32,
                    "reverse={reverse} segment={segment} uses={uses:?} locked={locked} item={item:?}"
                );
                if !locked {
                    return Some(eb::Process::Hold);
                }
                uses[step as usize] += 1;
                let mut output = item.processing_copy();
                output.count = 1;
                output.item = if step == 2 {
                    "create:track"
                } else {
                    "create:incomplete_track"
                }
                .into();
                output.progress = (step != 2).then(|| create_engine::sequenced::Progress {
                    id: "create:sequenced_assembly/track".into(),
                    step: step as u32 + 1,
                });
                return Some(eb::Process::Convert {
                    held: if step == 2 {
                        item.left_after_one()
                    } else {
                        item.deployer_remainder()
                    },
                    outputs: vec![output],
                });
            }
            item.fan.time += 1;
            let name = self.convert_to?;
            let mut out = Item::new(name, item.count, 45, false);
            if self.consume_one {
                out.count = 1;
            }
            out.position = item.position;
            out.locked = self.convert_locked;
            Some(eb::Process::Convert {
                held: self.consume_one.then(|| item.left_of_one()),
                outputs: vec![out],
            })
        }
        fn tunnel(&mut self, _c: Pos, _segment: i32, item: &mut Item) -> eb::TunnelStep {
            item.count -= self.tunnel_takes;
            eb::TunnelStep::Pass
        }
        fn funnel(
            &mut self,
            _c: Pos,
            _segment: i32,
        ) -> Option<(create_engine::funnel::OnBelt, Dir)> {
            None
        }
        fn funnel_insert(&mut self, _c: Pos, _segment: i32, item: &Item) -> Option<u8> {
            Some(item.count)
        }
        fn eject(&mut self, _c: Pos, item: &Item) {
            self.ejected.push(item.clone());
        }
    }

    const C: Pos = [0, 8, 0];

    fn store_with(item: Item) -> (Store<FakeLines>, LineId, ItemView) {
        let mut s = Store::<FakeLines>::default();
        s.attach(C, Inventory::from_saved(vec![item], true));
        let line = s.line_of(C).unwrap();
        let mut view = None;
        s.lines.for_each(line, &mut |v| view = Some(v));
        (s, line, view.unwrap())
    }

    fn iron() -> Item {
        let mut i = Item::new("minecraft:iron_ingot", 4, 90, false);
        i.position = 1.5;
        i.inserted_at = 1;
        i
    }

    #[test]
    fn end_and_insert_answer_for_the_belt() {
        let (mut s, line, view) = store_with(iron());
        let mut world = ScriptedWorld {
            ending: Some(eb::Ending::Insert),
            insert_left: Some(1),
            ..Default::default()
        };
        s.with_adapter(&mut world, |a| {
            assert_eq!(a.ending(line), Ending::Insert);
            assert_eq!(a.insert_at_end(line, &view), 3);
        });
        // The old world saw the whole engine item, side data included.
        assert_eq!(world.inserted, [iron()]);
        let mut nothing = ScriptedWorld::default();
        s.with_adapter(&mut nothing, |a| {
            assert_eq!(a.ending(line), Ending::Eject);
            assert_eq!(a.insert_at_end(line, &view), 0);
        });
    }

    // Exercise the real Lines, bridge, journal and save codec. The three
    // callbacks model a single-output recipe with two deployers and a press.
    #[test]
    fn track_line_conserves_each_slab_through_stops_and_reload() {
        use crate::glue::factory::persist::{to_inventory, to_saved};
        use factory::{LineShape, Lines, Slope, save};
        for reverse in [false, true] {
            for count in [1u8, 2, 64] {
                let mut store = Store::<Lines>::default();
                let shape = LineShape {
                    controller: C,
                    length: 5,
                    facing: factory::Dir::South,
                    slope: Slope::Horizontal,
                };
                let speed = if reverse { -0.2 } else { 0.2 };
                let mut slab = Item::new("minecraft:andesite_slab", count, 0, false);
                slab.position = if reverse { 4.9 } else { 0.1 };
                store.attach(C, Inventory::from_saved(vec![slab], !reverse));
                store.set_shape(C, shape);
                let mut world = ScriptedWorld {
                    track: Some((reverse, [0; 3])),
                    ..Default::default()
                };
                let mut reloaded = false;
                for tick in 0..2000 {
                    store.set_speed(C, if (8..13).contains(&tick) { 0.0 } else { speed });
                    store.tick(&mut world);
                    let inv = store.export(C).unwrap().to_save();
                    let balance: usize = inv
                        .items
                        .iter()
                        .chain(&world.ejected)
                        .map(|i| usize::from(i.count))
                        .sum();
                    assert_eq!(
                        balance,
                        usize::from(count),
                        "tick {tick}, reverse {reverse}"
                    );
                    assert!(inv.items.iter().all(|i| i.count > 0));
                    if !reloaded && inv.items.iter().any(|i| i.progress.is_some()) {
                        if count > 1 {
                            let left = inv.items.iter().find(|i| i.progress.is_none()).unwrap();
                            assert_eq!(
                                left.position,
                                if reverse {
                                    4.5 + 1.0 / 512.0
                                } else {
                                    0.5 - 1.0 / 512.0
                                }
                            );
                        }
                        let bytes = save::encode(&[to_saved(C, &inv)]);
                        let lines = save::decode(&bytes).unwrap();
                        store.detach(C);
                        store.attach(C, to_inventory(&lines[0]));
                        store.set_shape(C, shape);
                        reloaded = true;
                    }
                    if world.ejected.len() == usize::from(count) {
                        break;
                    }
                }
                assert!(reloaded);
                assert_eq!(world.track.unwrap().1, [usize::from(count); 3]);
                assert_eq!(world.ejected.len(), usize::from(count));
                assert!(
                    world
                        .ejected
                        .iter()
                        .all(|i| i.item == "create:track" && i.count == 1)
                );
                assert!(store.is_empty(C));
            }
        }
    }

    #[test]
    fn deployer_only_returns_real_slab_remainders() {
        for count in [1, 2, 64] {
            let item = Item::new("minecraft:andesite_slab", count, 0, false);
            let (mut s, line, view) = store_with(item);
            let mut world = ScriptedWorld {
                convert_to: Some("create:incomplete_track"),
                consume_one: true,
                ..Default::default()
            };
            let made = s.with_adapter(&mut world, |a| a.process(line, 0, &view, true));
            let Some(Process::Convert { held, outputs }) = made else {
                panic!()
            };
            assert_eq!(held.map(|h| h.count), (count > 1).then_some(count - 1));
            assert_eq!(outputs.len(), 1);
            assert_eq!(outputs[0].count, 1);
        }
    }

    #[test]
    fn process_keeps_side_data_and_binds_new_items() {
        let (mut s, line, view) = store_with(iron());
        let mut world = ScriptedWorld::default();
        s.with_adapter(&mut world, |a| {
            assert_eq!(a.process(line, 1, &view, false), None);
        });
        assert_eq!(s.item(&view).fan.time, 1);
        let mut world = ScriptedWorld {
            convert_to: Some("minecraft:iron_nugget"),
            ..Default::default()
        };
        let made = s.with_adapter(&mut world, |a| a.process(line, 1, &view, false));
        let Some(Process::Convert {
            held: None,
            outputs,
        }) = made
        else {
            panic!("converted: {made:?}");
        };
        assert_eq!(outputs.len(), 1);
        assert_ne!(outputs[0].tag, 0);
        let nuggets = |s: &Store<FakeLines>| {
            s.export(C)
                .unwrap()
                .transported()
                .items
                .iter()
                .filter(|i| i.item == "minecraft:iron_nugget")
                .count()
        };
        // Before the core lands it, a reader (a save) sees it as waiting to go on.
        assert_eq!(nuggets(&s), 1);
        // The core lands it with a uid of its own; the store binds its side data by the tag.
        let uid = s.lines.queue_insert(line, outputs[0], &mut s.journal);
        s.tick(&mut ScriptedWorld::default());
        assert_eq!(nuggets(&s), 1);
        let out = s.item(&ItemView {
            uid,
            item: outputs[0].item,
            count: outputs[0].count,
            pos: outputs[0].pos,
            side: outputs[0].side,
            locked: false,
        });
        assert_eq!(out.item, "minecraft:iron_nugget");
        assert_eq!(out.angle, 45);
    }

    #[test]
    fn a_locked_output_lands_locked_and_a_free_one_free() {
        for locked in [true, false] {
            let (mut s, line, view) = store_with(iron());
            let mut world = ScriptedWorld {
                convert_to: Some("create:iron_sheet"),
                convert_locked: locked,
                ..Default::default()
            };
            let made = s.with_adapter(&mut world, |a| a.process(line, 1, &view, true));
            let Some(Process::Convert { outputs, .. }) = made else {
                panic!("converted: {made:?}");
            };
            let uid = s.lines.queue_insert(line, outputs[0], &mut s.journal);
            s.tick(&mut ScriptedWorld::default());
            let mut landed = None;
            s.lines.for_each(line, &mut |v| {
                if v.uid == uid {
                    landed = Some(v);
                }
            });
            assert_eq!(
                landed.map(|v| v.locked),
                Some(locked),
                "made locked: {locked}"
            );
            let records = s.take_records();
            assert_eq!(
                records
                    .iter()
                    .any(|r| matches!(r, Record::Locked { uid: u, .. } if *u == uid)),
                locked
            );
        }
    }

    #[test]
    fn a_tunnel_says_how_much_it_took() {
        let (mut s, line, view) = store_with(iron());
        let mut world = ScriptedWorld {
            tunnel_takes: 1,
            ..Default::default()
        };
        s.with_adapter(&mut world, |a| {
            assert_eq!(a.tunnel(line, 2, &view), (TunnelStep::Pass, 1));
        });
    }

    #[test]
    fn an_ejected_item_goes_to_the_world_whole() {
        let (mut s, line, view) = store_with(iron());
        let mut world = ScriptedWorld::default();
        s.with_adapter(&mut world, |a| a.eject(line, &view));
        assert_eq!(world.ejected, [iron()]);
    }

    #[test]
    fn a_detached_belt_keeps_what_the_core_has_not_landed() {
        let (mut s, line, view) = store_with(iron());
        let mut world = ScriptedWorld {
            convert_to: Some("minecraft:iron_nugget"),
            ..Default::default()
        };
        s.with_adapter(&mut world, |a| a.process(line, 1, &view, false));
        let id = s.interner.intern("minecraft:iron_nugget");
        s.interner.release(id);
        assert_eq!(s.interner.refs(id), 1);
        let taken = s.detach(C).unwrap().transported();
        assert!(
            taken
                .items
                .iter()
                .any(|i| i.item == "minecraft:iron_nugget")
        );
        assert_eq!(s.interner.refs(id), 0);
    }
}
