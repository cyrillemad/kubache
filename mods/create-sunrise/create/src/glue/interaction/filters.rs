//! Client presentation for existing filter behaviours. The selected slot drives the
//! outline and tip only. Amount boards and server clicks retain their own activation rules.
use super::hud::BoxFrame;
use crate::glue::names::Named as _;
use crate::glue::{items, logistics, processing};
use crate::platform::{BlockState, ClientHost, Hand, PlayerRef, Tag};
use create_engine::kinetics::Dir;
use create_engine::parts::StateInfo;
use create_engine::{Block as B, actors, board, decor, fluids, observe};

pub(super) struct Hover {
    pub frame: BoxFrame,
    block: B,
    side: Dir,
}

pub(super) fn hovered(
    host: &dyn ClientHost,
    state: BlockState,
    player: PlayerRef,
    pos: [i32; 3],
    face: [i32; 3],
    point: [f64; 3],
) -> Option<Hover> {
    let (block, info) = crate::glue::client_state(host, state)?;
    let flipped = block == B::MechanicalSaw
        && host
            .block_state_string(state)
            .is_some_and(|s| s.contains("flipped=true"));
    let side = Dir::from_offset(face)?;
    let local = [0, 1, 2].map(|i| point[i] - f64::from(pos[i]));
    let mut frame = hit(block, &info, flipped, side, local)?;
    if items::held(host, player, Hand::Main).is_some_and(|s| {
        let id = s.item().name(host);
        id == "create:wrench"
            || (id == "create:mechanical_arm" && !matches!(block, B::CreativeCrate | B::ItemHatch))
    }) {
        return None;
    }
    for (x, origin) in frame.centre.iter_mut().zip(pos) {
        *x += f64::from(origin);
    }
    Some(Hover { frame, block, side })
}

fn hit(block: B, info: &StateInfo, flipped: bool, side: Dir, local: [f64; 3]) -> Option<BoxFrame> {
    let standard =
        |centre, face| board::hits_box(centre, local).then(|| BoxFrame::sided(centre, face));
    match block {
        B::BrassFunnel | B::BrassBeltFunnel | B::SmartChute | B::BrassTunnel => {
            let slot = logistics::client::filter_slot(block, info, side)?;
            let mut frame = standard(slot, side)?;
            frame.pitch += f64::from(logistics::client::filter_tilt(block, info));
            Some(frame)
        }
        B::Basin | B::MechanicalSaw | B::Deployer => {
            let face = if block == B::MechanicalSaw {
                Dir::Up
            } else {
                side
            };
            standard(
                processing::machine_filter_slot(block, info, flipped, face)?,
                face,
            )
        }
        B::CreativeCrate => standard(decor::CRATE_SLOT, Dir::Up),
        B::ContentObserver | B::StockpileSwitch => {
            observe::filter_side(
                info.target?,
                info.facing?,
                side,
                block == B::StockpileSwitch,
            )
            .then_some(())?;
            standard(observe::filter_slot(side), side)
        }
        B::TrackObserver if side == Dir::Up => standard(board::TRACK_FILTER_SLOT, side),
        B::SmartFluidPipe => {
            let (face, facing) = (info.face?, info.facing?);
            if !fluids::smart_pipe_filter_hit(face, facing, local) {
                return None;
            }
            let (centre, yaw, pitch) = fluids::smart_pipe_filter_slot(face, facing);
            Some(BoxFrame {
                centre,
                yaw: yaw.into(),
                pitch: pitch.into(),
                scale: fluids::SMART_PIPE_SLOT_SCALE.into(),
                filled: false,
            })
        }
        B::ItemHatch => {
            let facing = info.facing?;
            decor::hatch_filter_hit(facing, local).then(|| BoxFrame {
                centre: decor::hatch_filter_slot(facing),
                yaw: decor::horizontal_angle(facing).into(),
                pitch: -45.0,
                scale: 0.5 * 0.965,
                filled: false,
            })
        }
        B::MechanicalRoller | B::ContraptionControls => {
            let (centre, radius) = if block == B::MechanicalRoller {
                actors::roller_slot(info.facing?, true)
            } else {
                actors::controls_slot(info.facing?)
            };
            let d2: f64 = (0..3).map(|i| (centre[i] - local[i]).powi(2)).sum();
            (d2 < radius * radius).then(|| BoxFrame {
                scale: if block == B::MechanicalRoller {
                    0.5
                } else {
                    2.0 * radius
                },
                ..BoxFrame::sided(centre, Dir::Up)
            })
        }
        _ => None,
    }
}

impl Hover {
    pub fn tip(&self, host: &dyn ClientHost, pos: [i32; 3]) -> Vec<String> {
        let t = |key: &str, en: &str| host.translate(key).unwrap_or_else(|| en.to_owned());
        let title = match self.block {
            B::CreativeCrate => t("create.logistics.creative_crate.supply", "Infinite Supply"),
            B::Basin | B::MechanicalSaw => t("create.logistics.recipe_filter", "Recipe Filter"),
            B::SmartFluidPipe => t("create.logistics.fluid_filter", "Fluid Filter"),
            _ => t("create.logistics.filter", "Filter"),
        };
        let mut lines = vec![title];
        // Some behaviours don't transmit the selected item. Do not claim their slot is empty.
        if let Some(full) = self.filled(host, pos) {
            lines.push(if full {
                t(
                    "create.logistics.filter.click_to_replace",
                    "Click with item to replace",
                )
            } else {
                t(
                    "create.logistics.filter.click_to_set",
                    "Click with item to set",
                )
            });
        }
        if matches!(
            self.block,
            B::BrassFunnel | B::BrassBeltFunnel | B::SmartChute
        ) && logistics::amount::client_shown(host, pos).is_some()
        {
            lines.push(t(
                "create.logistics.filter.hold_to_set_amount",
                "Click and hold for amount",
            ));
        }
        lines
    }

    pub(super) fn filled(&self, host: &dyn ClientHost, pos: [i32; 3]) -> Option<bool> {
        let data = host
            .level(host.dimension())
            .and_then(|l| host.block_entity(l, pos))
            .and_then(|e| e.data(host))
            .unwrap_or_default();
        let tag = match self.block {
            B::CreativeCrate
            | B::Basin
            | B::MechanicalSaw
            | B::Deployer
            | B::BrassFunnel
            | B::BrassBeltFunnel
            | B::SmartChute => data.get(&logistics::FILTER_SHOWN.into()),
            B::BrassTunnel => match data.get(&logistics::tunnel::SIDE_FILTERS.into()) {
                Some(Tag::List(ids)) => ids.get(self.side as usize),
                _ => None,
            },
            B::SmartFluidPipe => data.get(&crate::glue::fluids::plumbing::FILTER.into()),
            B::ItemHatch => {
                return Some(
                    matches!(data.get(&"Filter".into()),Some(Tag::Compound(c)) if !c.is_empty()),
                );
            }
            _ => return None,
        };
        Some(matches!(tag,Some(Tag::String(id)) if !id.to_string_lossy().is_empty()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use create_engine::{funnel::BeltShape, steam::Face, tunnel::Shape};

    fn check(block: B, info: StateInfo, face: Dir, centre: [f64; 3]) -> BoxFrame {
        let frame = hit(block, &info, false, face, centre).expect("slot centre should be active");
        assert_eq!(frame.centre, centre);
        assert!(hit(block, &info, false, face, [0.0; 3]).is_none());
        frame
    }

    #[test]
    fn filter_frames_reuse_the_clicked_face_and_slope() {
        for side in [Dir::North, Dir::East, Dir::South, Dir::West] {
            let mut info = StateInfo {
                facing: Some(side),
                ..Default::default()
            };
            let centre = create_engine::funnel::filter_slot(side, None, side).unwrap();
            let frame = check(B::BrassFunnel, info, side, centre);
            assert_eq!(frame.pitch, -22.5);
            assert!(hit(B::BrassFunnel, &info, false, side.opposite(), centre).is_none());
            assert!(hit(B::AndesiteFunnel, &info, false, side, centre).is_none());
            info.belt_funnel = Some(BeltShape::Extended);
            let top = create_engine::funnel::filter_slot(side, info.belt_funnel, Dir::Up).unwrap();
            assert_eq!(check(B::BrassBeltFunnel, info, Dir::Up, top).pitch, 90.0);
            let slot = create_engine::chute::filter_slot(side).unwrap();
            check(B::SmartChute, info, side, slot);
            assert!(hit(B::SmartChute, &info, false, Dir::Up, slot).is_none());
            info.axis = Some(side.axis());
            info.tunnel = Some(Shape::Straight);
            let tunnel =
                create_engine::tunnel::filter_slot(side.axis(), Shape::Straight, side).unwrap();
            check(B::BrassTunnel, info, side, tunnel);
            assert!(hit(B::BrassTunnel, &info, false, Dir::Up, tunnel).is_none());
        }
    }

    #[test]
    fn machines_and_sensors_reject_inactive_faces() {
        let mut info = StateInfo {
            facing: Some(Dir::North),
            target: Some(Face::Wall),
            ..Default::default()
        };
        let basin = processing::machine_filter_slot(B::Basin, &info, false, Dir::North).unwrap();
        check(B::Basin, info, Dir::North, basin);
        assert!(hit(B::Basin, &info, false, Dir::Up, basin).is_none());
        let deployer =
            processing::machine_filter_slot(B::Deployer, &info, false, Dir::East).unwrap();
        check(B::Deployer, info, Dir::East, deployer);
        assert!(hit(B::Deployer, &info, false, Dir::North, deployer).is_none());
        for b in [B::StockpileSwitch, B::ContentObserver] {
            check(b, info, Dir::South, observe::filter_slot(Dir::South));
            assert!(
                hit(
                    b,
                    &info,
                    false,
                    Dir::North,
                    observe::filter_slot(Dir::North)
                )
                .is_none()
            );
        }
        check(B::TrackObserver, info, Dir::Up, board::TRACK_FILTER_SLOT);
        assert!(
            hit(
                B::TrackObserver,
                &info,
                false,
                Dir::East,
                board::TRACK_FILTER_SLOT
            )
            .is_none()
        );
        info.facing = Some(Dir::Up);
        let slot = processing::machine_filter_slot(B::MechanicalSaw, &info, true, Dir::Up).unwrap();
        assert!(hit(B::MechanicalSaw, &info, true, Dir::Up, slot).is_some());
        assert!(hit(B::MechanicalSaw, &info, false, Dir::Up, slot).is_none());
    }

    #[test]
    fn special_filters_preserve_their_own_transforms_and_reach() {
        let info = StateInfo {
            facing: Some(Dir::North),
            face: Some(Face::Wall),
            ..Default::default()
        };
        check(B::CreativeCrate, info, Dir::Up, decor::CRATE_SLOT);
        let hatch = decor::hatch_filter_slot(Dir::North);
        let mut click = hatch;
        click[1] -= 0.125;
        let frame = hit(B::ItemHatch, &info, false, Dir::South, click).unwrap();
        assert_eq!(frame.centre, hatch);
        assert_eq!(frame.pitch, -45.0);
        let (centre, _, tilt) = fluids::smart_pipe_filter_slot(Face::Wall, Dir::North);
        assert_eq!(
            check(B::SmartFluidPipe, info, Dir::North, centre).pitch,
            f64::from(tilt)
        );
        check(
            B::ContraptionControls,
            info,
            Dir::Up,
            actors::controls_slot(Dir::North).0,
        );
        check(
            B::MechanicalRoller,
            info,
            Dir::Up,
            actors::roller_slot(Dir::North, true).0,
        );
        let mode = actors::roller_slot(Dir::North, false).0;
        assert!(hit(B::MechanicalRoller, &info, false, Dir::Up, mode).is_none());
    }
}
