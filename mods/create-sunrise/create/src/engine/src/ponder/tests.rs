//! A whole scene from its storyboard to what is drawn, against Ponder's own numbers.

use super::builder::{SceneBuilder, Util, compile};
use super::geom::{Face, V3, at, v3};
use super::scene::{Palette, Scene, Spawn};
use super::scenes::kinetics;
use super::world::{State, World};
use crate::kinetics::Axis;

/// A 3x2x3 world: a plate, a shaft and a speedometer.
fn world() -> World {
    let mut blocks = Vec::new();
    for x in 0..3 {
        for z in 0..3 {
            blocks.push(([x, 0, z], "minecraft:snow_block", None));
        }
    }
    blocks.push(([0, 1, 1], "create:shaft", Some(16.0)));
    blocks.push(([2, 1, 1], "create:speedometer", Some(16.0)));
    World::new(&super::world::tests::structure(&blocks))
}

fn play(board: fn(&mut SceneBuilder<'_>, Util)) -> Scene {
    compile(world(), board)
}
fn ticks(s: &mut Scene, n: u32) {
    (0..n).for_each(|_| s.tick());
}
fn near(a: V3, b: V3) {
    let d = a - b;
    assert!(
        d.x.abs() + d.y.abs() + d.z.abs() < 1e-4,
        "{a:?} is not {b:?}"
    );
}

#[test]
fn the_length_and_the_keyframes_are_counted_before_the_first_tick() {
    let s = play(|scene, _| {
        scene.idle(10);
        scene.add_keyframe();
        scene.idle_seconds(1);
        scene.overlay().show_text(40).text("a").attach_key_frame();
        scene.idle(5);
        scene.mark_as_finished();
        scene.idle(100);
    });
    assert_eq!((s.total_time(), s.keyframes()), (35, &[10, 36][..]));
}

#[test]
fn a_section_comes_in_over_fifteen_ticks_and_joins_the_base() {
    let mut s = play(|scene, util| {
        scene.world().show_section(util.select().layer(0), Face::Up);
        scene.idle(60);
    });
    assert!(s.sections(1.0).is_empty(), "the scene starts empty");
    ticks(&mut s, 5);
    let [section] = &s.sections(1.0)[..] else {
        panic!("one section")
    };
    // Five of fifteen ticks: 1 - (10/15)^2, moved half a block along the face at first.
    let fade = 1.0 - (10.0f64 / 15.0).powi(2);
    near(
        section.transform.point(V3::ZERO),
        v3(0.0, 0.5 * (fade - 1.0), 0.0),
    );
    assert!(section.brightness < 1.0);
    ticks(&mut s, 10);
    let [base] = &s.sections(1.0)[..] else {
        panic!("the base alone")
    };
    near(base.transform.point(V3::ZERO), V3::ZERO);
    assert_eq!(
        (base.selection.positions().len(), base.brightness),
        (9, 1.0)
    );
}

#[test]
fn a_hidden_section_leaves_the_base_at_once_and_fades() {
    let mut s = play(|scene, util| {
        scene
            .world()
            .show_section(util.select().everywhere(), Face::Up);
        scene.idle(20);
        scene
            .world()
            .hide_section(util.select().position(at(0, 1, 1)), Face::Up);
        scene.idle(60);
    });
    ticks(&mut s, 25);
    let drawn = s.sections(1.0);
    assert_eq!(drawn.len(), 2);
    assert!(!drawn[0].selection.contains(at(0, 1, 1)));
    assert!(drawn[1].selection.contains(at(0, 1, 1)));
    assert!(
        drawn[1].transform.point(V3::ZERO).y > 0.0,
        "it leaves upwards"
    );
    ticks(&mut s, 15);
    assert_eq!(s.sections(1.0).len(), 1);
}

#[test]
fn a_section_moves_and_turns_evenly_about_its_centre() {
    let mut s = play(|scene, util| {
        let shaft = util.select().position(at(0, 1, 1));
        let link = scene.world().show_independent_section_immediately(shaft);
        scene.world().move_section(link, v3(0.0, 2.0, 0.0), 10);
        scene.world().rotate_section(link, 0.0, 90.0, 0.0, 10);
        scene.idle(30);
    });
    ticks(&mut s, 5);
    let centre = at(0, 1, 1).center();
    near(
        s.sections(1.0)[0].transform.point(centre),
        centre + v3(0.0, 1.0, 0.0),
    );
    ticks(&mut s, 6);
    let m = s.sections(1.0)[0].transform;
    near(
        m.point(centre + v3(0.5, 0.0, 0.0)),
        centre + v3(0.0, 2.0, -0.5),
    );
}

#[test]
fn a_text_window_fades_in_stays_and_goes() {
    let mut s = play(|scene, util| {
        let middle = util.vector().center_of(at(1, 1, 1));
        scene
            .overlay()
            .show_text(20)
            .text("one")
            .point_at(middle)
            .colored(Palette::Green);
        scene.idle(60);
    });
    let fade = |s: &Scene| s.texts(1.0).next().map(|(_, f)| f);
    ticks(&mut s, 1);
    assert!((fade(&s).unwrap() - 0.04).abs() < 1e-6, "(1/5)^2");
    ticks(&mut s, 4);
    assert_eq!(fade(&s), Some(1.0));
    ticks(&mut s, 24);
    assert!(fade(&s).unwrap() < 0.1);
    ticks(&mut s, 1);
    assert_eq!(fade(&s), None, "20 + 2 * 5 ticks");
}

#[test]
fn a_change_of_speed_turns_the_speedometer_too() {
    let mut s = play(|scene, util| {
        scene
            .world()
            .multiply_kinetic_speed(util.select().everywhere(), 4.0);
        scene.idle(10);
    });
    ticks(&mut s, 1);
    assert_eq!(s.world.entity(at(0, 1, 1)).unwrap().speed(), 64.0);
    let dial = s.world.entity(at(2, 1, 1)).unwrap().float("Value");
    assert_eq!(dial, crate::gauge::speed_dial(64.0));
}

#[test]
fn blocks_are_replaced_with_their_particles_and_come_back_on_replay() {
    let mut s = play(|scene, _| {
        scene.world().destroy_block(at(0, 1, 1));
        scene.idle(10);
    });
    ticks(&mut s, 1);
    assert!(
        matches!(&s.take_spawns()[..], [Spawn::Break { state, .. }] if state.name == "create:shaft")
    );
    assert!(s.world.state(at(0, 1, 1)).is_none_or(State::is_air));
    s.begin();
    assert_eq!(s.world.state(at(0, 1, 1)).unwrap().name, "create:shaft");
}

#[test]
fn seeking_lands_where_playing_does() {
    let board = |scene: &mut SceneBuilder<'_>, util: Util| {
        scene.show_base_plate();
        scene.idle(20);
        scene.rotate_camera_y(70.0);
        scene
            .world()
            .hide_section(util.select().position(at(1, 0, 1)), Face::Down);
        scene.idle(60);
    };
    let (mut played, mut sought) = (play(board), play(board));
    ticks(&mut played, 40);
    sought.seek_to(70);
    sought.seek_to(40);
    assert_eq!(sought.time(), 40);
    assert_eq!(sought.sections(1.0), played.sections(1.0));
    assert_eq!(sought.camera, played.camera);
}

#[test]
fn the_base_plate_stands_level_in_the_middle_of_the_screen() {
    let s = play(|scene, _| scene.configure_base_plate(0, 0, 3));
    let m = s.transform([800.0, 600.0], 0.0, 1.0);
    near(m.point(s.pivot()), v3(400.0, 300.0, 200.0));
    let up = m.point(s.pivot() + v3(0.0, 1.0, 0.0)) - m.point(s.pivot());
    assert!(
        up.x.abs() < 1e-9 && up.y < 0.0,
        "up is up on the screen: {up:?}"
    );
    // 35 degrees from above: a block's height is cos 35 of thirty pixels.
    assert!((up.y + 30.0 * 35f64.to_radians().cos()).abs() < 1e-3);
}

#[test]
fn an_axis_along_the_first_coordinate_follows_java() {
    let axis = |facing: Face, along: bool| {
        State::of("create:mechanical_arm_like")
            .facing(facing)
            .with("axis_along_first", along)
            .rotation_axis()
    };
    assert_eq!(axis(Face::East, true), Some(Axis::Y));
    assert_eq!(axis(Face::East, false), Some(Axis::Z));
    assert_eq!(axis(Face::Up, true), Some(Axis::X));
    assert_eq!(axis(Face::Up, false), Some(Axis::Z));
    assert_eq!(axis(Face::North, true), Some(Axis::X));
    assert_eq!(axis(Face::North, false), Some(Axis::Y));
}

/// Every kinetic scene plays to its end on an empty stage and replays the same.
#[test]
fn every_kinetic_scene_plays_through() {
    for board in [
        kinetics::shaft_as_relay,
        kinetics::cogs_speed_up,
        kinetics::gearbox,
        kinetics::water_wheel,
        kinetics::valve_handle,
        kinetics::speedometer,
        kinetics::stressometer,
    ] {
        let mut s = play(board);
        // The last windows may outlast the clock: a schedule ends once it is empty.
        let length = s.total_time() + 100;
        assert!(s.total_time() > 60, "{}", s.id);
        ticks(&mut s, length);
        assert!(s.finished(), "{}", s.id);
        let end = s.sections(1.0);
        s.begin();
        assert!(!s.finished());
        ticks(&mut s, length);
        assert_eq!(s.sections(1.0), end, "{}", s.id);
    }
}

#[test]
fn identifying_finds_the_nearest_block_but_not_the_plate() {
    let mut s = play(|scene, util| {
        scene.configure_base_plate(0, 0, 3);
        scene.show_base_plate();
        scene
            .world()
            .show_section(util.select().layer(1), Face::Down);
        scene.idle(30);
    });
    ticks(&mut s, 20);
    let cube = |_: &State| vec![super::geom::Aabb::of(at(0, 0, 0))];
    // The way a pixel is looked through: from the viewer into the screen.
    let m = s.transform([800.0, 600.0], 0.0, 1.0);
    let hit = |p: V3| {
        let on = m.point(p);
        let back = m.inverse();
        let [near, far] = [1000.0, -1000.0].map(|z| back.point(v3(on.x, on.y, z)));
        s.block_at(near, far, 1.0, &cube)
    };
    assert_eq!(hit(at(2, 1, 1).center()), Some(at(2, 1, 1)));
    assert_eq!(
        hit(at(1, 0, 1).center() + v3(0.0, 0.5, 0.0)),
        None,
        "the plate"
    );
    assert_eq!(hit(v3(40.0, 40.0, 40.0)), None);
}

/// The scenes on Create's own structures and against its language file. Neither may be
/// committed: `CREATE_PONDER` names a folder with the jar's `assets/create/ponder` and its
/// `create.ponder.*` lines of `en_us.json` as `en_us.tsv`.
mod originals {
    use super::super::registry::ENTRIES;
    use super::super::scene::Words;
    use super::*;
    use crate::schematic::{Nbt, Structure};
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    struct Reader<'a>(&'a [u8]);
    impl Reader<'_> {
        fn take<const N: usize>(&mut self) -> [u8; N] {
            let (head, rest) = self.0.split_first_chunk().unwrap();
            self.0 = rest;
            *head
        }
        fn int(&mut self) -> i32 {
            i32::from_be_bytes(self.take())
        }
        fn string(&mut self) -> String {
            let len = usize::from(u16::from_be_bytes(self.take()));
            let (s, rest) = self.0.split_at(len);
            self.0 = rest;
            String::from_utf8(s.to_vec()).unwrap()
        }
        fn tag(&mut self, kind: u8) -> Nbt {
            match kind {
                1 => Nbt::Byte(self.take::<1>()[0] as i8),
                2 => Nbt::Short(i16::from_be_bytes(self.take())),
                3 => Nbt::Int(self.int()),
                4 => Nbt::Long(i64::from_be_bytes(self.take())),
                5 => Nbt::Float(u32::from_be_bytes(self.take())),
                6 => Nbt::Double(u64::from_be_bytes(self.take())),
                8 => Nbt::String(self.string()),
                9 => {
                    let [kind] = self.take();
                    let n = self.int();
                    Nbt::List((0..n).map(|_| self.tag(kind)).collect())
                }
                10 => {
                    let mut all = Vec::new();
                    loop {
                        let [kind] = self.take();
                        if kind == 0 {
                            break;
                        }
                        let name = self.string();
                        all.push((name, self.tag(kind)));
                    }
                    Nbt::compound(all.iter().map(|(k, v)| (k.as_str(), v.clone())))
                }
                11 => {
                    let n = self.int();
                    Nbt::IntArray((0..n).map(|_| self.int()).collect())
                }
                _ => panic!("tag {kind}"),
            }
        }
    }

    fn dir() -> PathBuf {
        std::env::var_os("CREATE_PONDER")
            .expect("CREATE_PONDER")
            .into()
    }
    fn load(schematic: &str) -> World {
        let bytes = std::fs::read(dir().join(format!("{schematic}.nbt"))).unwrap();
        let raw = crate::gzip::decode(&bytes, 1 << 24).unwrap();
        let mut r = Reader(&raw);
        let [kind] = r.take();
        r.string();
        World::new(&Structure::from_nbt(&r.tag(kind)).unwrap())
    }

    #[test]
    #[ignore = "needs Create's structures"]
    fn every_registered_scene_plays_to_its_end() {
        for e in ENTRIES {
            let mut s = compile(load(e.schematic), e.board);
            let length = s.total_time();
            assert!(length > 60, "{}", s.id);
            for _ in 0..length + 100 {
                s.tick();
                for section in s.sections(0.5) {
                    let at = section.transform.point(V3::ZERO);
                    assert!((at.x + at.y + at.z).is_finite(), "{}", s.id);
                }
            }
            assert!(s.finished(), "{}", s.id);
            let blocks: usize = s
                .sections(1.0)
                .iter()
                .flat_map(|d| d.selection.positions())
                .filter(|&p| s.world.state(p).is_some_and(|b| !b.is_air()))
                .count();
            assert!(blocks > 15, "{} ends with {blocks} blocks", s.id);
            println!("{:28} {length:5} ticks, {blocks:4} blocks", s.id);
        }
    }

    /// The scenes' pipes, tanks and hoses end up holding what the texts tell of.
    #[test]
    #[ignore = "needs Create's structures"]
    fn fluids_go_where_the_scenes_tell() {
        use crate::ponder::geom::at;
        use crate::ponder::machines::Machine;
        use crate::tank::Fluid;
        let play = |schematic: &str, ticks: Option<u32>| {
            let e = ENTRIES.iter().find(|e| e.schematic == schematic).unwrap();
            let mut s = compile(load(schematic), e.board);
            let run = |s: &mut Scene| (0..ticks.unwrap_or(s.total_time())).for_each(|_| s.tick());
            run(&mut s);
            let first = s.world.clone();
            s.begin();
            run(&mut s);
            for p in first.entity_positions() {
                let [a, b] = [&first, &s.world].map(|w| w.entity(p).map(|e| &e.machine));
                assert_eq!(a, b, "{schematic} at {p:?} the second time");
            }
            s.world
        };
        let tank = |w: &World, x, y, z| match &w.entity(at(x, y, z)).unwrap().machine {
            Machine::Tank(t) => (t.multi.tank.fluid, t.multi.tank.amount),
            m => panic!("{m:?}"),
        };

        let w = play("fluid_pipe/flow", None);
        let ((left, a), (come, b)) = (tank(&w, 4, 1, 2), tank(&w, 0, 1, 3));
        assert_eq!((left, come, a + b), (Some(Fluid::Lava), left, 10_000));
        assert!(b > 1000, "{b}");

        let w = play("fluid_pipe/interaction", None);
        assert_eq!(tank(&w, 3, 1, 2), (Some(Fluid::Honey), 250));
        assert_eq!(w.state(at(3, 1, 1)).unwrap().name, "minecraft:water");

        let w = play("smart_pipe", None);
        // The basin's chocolate went by, its milk did not.
        assert_eq!(tank(&w, 4, 1, 3), (Some(Fluid::Chocolate), 1000));
        let Machine::Basin(b) = &w.entity(at(4, 1, 1)).unwrap().machine else {
            panic!("a basin")
        };
        let milk = b.fluids.iter().find(|c| c.tank.fluid == Some(Fluid::Milk));
        assert_eq!(milk.map(|c| c.tank.amount), Some(1000));

        // An endless tank gives, then takes back.
        let [most, least] = [330, 440].map(|t| {
            let w = play("fluid_tank/storage_creative", Some(t));
            tank(&w, 1, 1, 3).1
        });
        assert!(most > 5000 && least < 3000, "{most} {least}");

        let w = play("item_drain", Some(380));
        assert_eq!(tank(&w, 1, 1, 4), (Some(Fluid::Lava), 1500));

        let w = play("hose_pulley/infinite", None);
        let Machine::Hose(h) = &w.entity(at(1, 3, 2)).unwrap().machine else {
            panic!("a pulley")
        };
        assert!(h.hose.offset > 3.0 && !h.hose.moving, "{h:?}");
    }

    #[test]
    #[ignore = "needs Create's structures"]
    fn logic_lessons_replay_the_same_readings_after_seeking() {
        use super::super::registry::scenes_for;
        use crate::schematic::Nbt;
        for (item, scene_id, pos, key, expected) in [
            (
                "redstone_link",
                "redstone_link",
                at(1, 2, 2),
                "PonderLast",
                "minecraft:apple",
            ),
            (
                "redstone_link",
                "redstone_link",
                at(1, 1, 1),
                "PonderFirst",
                "minecraft:iron_ingot",
            ),
            (
                "clipboard",
                "kubache_clipboard",
                at(3, 2, 3),
                "PonderLine1",
                "16 IRON",
            ),
            (
                "display_board",
                "display_board",
                at(3, 2, 3),
                "PonderLine1",
                "CARROT",
            ),
            (
                "display_link",
                "display_link_redstone",
                at(3, 2, 3),
                "PonderLine0",
                "15",
            ),
            (
                "display_link",
                "display_link",
                at(2, 1, 3),
                "PonderText",
                "12:00",
            ),
            (
                "nixie_tube",
                "nixie_tube",
                at(2, 1, 3),
                "PonderText",
                "CREATE",
            ),
        ] {
            let mut s = scenes_for(&format!("create:{item}"))
                .map(|e| compile(load(e.schematic), e.board))
                .find(|s| s.id == scene_id)
                .unwrap();
            let end = s.total_time();
            for _ in 0..2 {
                s.seek_to(end);
                assert_eq!(
                    s.world.entity(pos).unwrap().nbt.get(key),
                    Some(&Nbt::String(expected.into())),
                    "{scene_id}"
                );
                s.seek_to(0);
                assert!(s.world.entity(pos).is_none_or(|e| !e.nbt.contains_key(key)));
            }
        }
    }

    #[test]
    #[ignore = "needs Create's language file"]
    fn texts_match_the_language_file() {
        let tsv = std::fs::read_to_string(dir().join("en_us.tsv")).unwrap();
        let mut lang: BTreeMap<&str, &str> =
            tsv.lines().map(|l| l.split_once('\t').unwrap()).collect();
        let mut wrong = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for e in ENTRIES {
            let mut s = compile(load(e.schematic), e.board);
            // Kubache's additional lesson has its own translations outside Create's jar.
            if s.id == "kubache_clipboard" {
                continue;
            }
            // Two blocks may share a scene.
            if !seen.insert(s.id.clone()) {
                continue;
            }
            let mut check = |key: String, ours: &str, take: bool| {
                let theirs = if take {
                    lang.remove(&*key)
                } else {
                    lang.get(&*key).copied()
                };
                if theirs != Some(ours) && take {
                    wrong.push(format!("{key}: {ours:?} / {theirs:?}"));
                } else if theirs.is_none() {
                    wrong.push(format!("no {key}"));
                }
            };
            check(
                format!("create.ponder.{}.header", s.id),
                &s.title.clone(),
                true,
            );
            let mut n = 0;
            for t in s.all_texts() {
                match &t.words {
                    Words::Scene(i, english) => {
                        n = n.max(*i);
                        check(format!("create.ponder.{}.text_{i}", s.id), english, true);
                    }
                    Words::Shared(key) => check(format!("create.ponder.shared.{key}"), "", false),
                }
            }
            let next = format!("create.ponder.{}.text_{}", s.id, n + 1);
            if lang.contains_key(&*next) {
                wrong.push(format!("{next} is never shown"));
            }
            s.tick();
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}
