//! Transient seat bindings on the tracked carrier. The normal riding graph
//! decides who rides, how they dismount and what to do during a portal crossing.
//! Seat endpoints update at tick end. Both seats and standing contacts use
//! the block renderer for the fractional part of the tick.
use super::{
    colliders::{self, Owner},
    draw, moving_seats,
};
use crate::glue::{names::Named as _, server::ServerLevel, trains};
use crate::platform::{
    AttachmentDescriptor, AttachmentError, AttachmentKey, AttachmentSyncCodec, ClientHost,
    CodecContext, Compound, EntityRef, Holder, Registrar, Tag,
};
use create_engine::{seat::Body, train_controls::PLAYER_ATTACHMENT};
use std::{cell::RefCell, collections::HashMap, sync::RwLock};

#[derive(Debug, Clone, PartialEq, Default)]
struct Seats {
    owner: Option<Owner>,
    stands: Vec<(u32, [i32; 3])>,
}

static KEY: RwLock<Option<AttachmentKey<Seats>>> = RwLock::new(None);
thread_local! {
    static PUBLISHED:RefCell<HashMap<usize,HashMap<u32,Seats>>> = RefCell::new(HashMap::new());
}

fn encode(s: &Seats) -> Compound {
    let mut data = match s.owner {
        Some(Owner::Anchor(at, n)) => vec![0, at[0], at[1], at[2], i32::from(n)],
        Some(Owner::Gantry(at)) => vec![1, at[0], at[1], at[2], 0],
        Some(Owner::Carriage(id, car)) => vec![2, id as i32, car as i32, 0, 0],
        _ => return Compound::new(),
    };
    for &(stand, at) in &s.stands {
        data.push(stand as i32);
        data.extend(at);
    }
    Compound::from([("Seats".into(), Tag::IntArray(data))])
}

fn decode(c: &Compound) -> Result<Seats, AttachmentError> {
    let Some(Tag::IntArray(data)) = c.get(&"Seats".into()) else {
        return Err(AttachmentError::Decode);
    };
    let &[kind, x, y, z, n, ref tail @ ..] = data.as_slice() else {
        return Err(AttachmentError::Decode);
    };
    let owner = match kind {
        0 if (0..=1).contains(&n) => Owner::Anchor([x, y, z], n as u8),
        1 => Owner::Gantry([x, y, z]),
        2 if y >= 0 => Owner::Carriage(x as u32, y as usize),
        _ => return Err(AttachmentError::Decode),
    };
    let chunks = tail.chunks_exact(4);
    if !chunks.remainder().is_empty() {
        return Err(AttachmentError::Decode);
    }
    Ok(Seats {
        owner: Some(owner),
        stands: chunks.map(|s| (s[0] as u32, [s[1], s[2], s[3]])).collect(),
    })
}

pub(super) fn register(r: &mut dyn Registrar) {
    let codec = AttachmentSyncCodec::new(
        |s: &Seats, _: &CodecContext, _| Ok(Some(encode(s))),
        |c: &Compound, _: &CodecContext| decode(c),
    );
    match r.register_attachment_type(
        AttachmentDescriptor::new("create:seat_bindings", Seats::default).sync(codec),
    ) {
        Ok(key) => *KEY.write().unwrap_or_else(|e| e.into_inner()) = Some(key),
        Err(e) => crate::create_log!("[create] declaring seat bindings: {e:?}"),
    }
}

pub(super) fn forget() {
    PUBLISHED.with_borrow_mut(HashMap::clear);
}

pub(super) fn publish(lv: &mut ServerLevel<'_>, owners: impl Iterator<Item = (u32, Owner)>) {
    let Some(key) = KEY.read().ok().and_then(|k| k.clone()) else {
        return;
    };
    let mut next: HashMap<u32, Seats> = owners
        .map(|(id, owner)| {
            (
                id,
                Seats {
                    owner: Some(owner),
                    stands: Vec::new(),
                },
            )
        })
        .collect();
    let cars = trains::riding::bindings(lv.dim)
        .into_iter()
        .map(|(train, car, id, at)| (Owner::Carriage(train, car), id, at));
    for (owner, id, at) in moving_seats::bindings(lv.dim).into_iter().chain(cars) {
        if matches!(owner, Owner::Cart(_)) {
            continue;
        }
        let Some(carrier) = colliders::carrier(lv.dim, owner) else {
            continue;
        };
        let s = next.entry(carrier.id()).or_default();
        s.owner = Some(owner);
        s.stands.push((id, at));
    }
    let old = PUBLISHED
        .with_borrow_mut(|p| p.remove(&lv.dim))
        .unwrap_or_default();
    for (&id, seats) in &next {
        if old.get(&id) == Some(seats) {
            continue;
        }
        let holder = Holder::Entity(id);
        let _ = key.set(&mut *lv.host, holder, seats.clone());
        let _ = key.sync_data(lv.host, holder);
    }
    for id in old.keys().filter(|id| !next.contains_key(id)) {
        if lv.host.entity(*id).is_none() {
            continue;
        }
        let holder = Holder::Entity(*id);
        let _ = key.remove(&mut *lv.host, holder);
        let _ = key.sync_data(lv.host, holder);
    }
    if !next.is_empty() {
        PUBLISHED.with_borrow_mut(|p| p.insert(lv.dim, next));
    }
}

pub(super) fn place(host: &mut dyn ClientHost, carrier: EntityRef, now: f64) {
    let Some(key) = KEY.read().ok().and_then(|k| k.clone()) else {
        return;
    };
    let Ok(Some(seats)) =
        key.get_existing(&mut *host, Holder::Entity(carrier.id()), |v| v.cloned())
    else {
        return;
    };
    let Some(owner) = seats.owner else { return };
    let tick = now - 1.0;
    host.set_carrier_view(
        carrier,
        None,
        std::sync::Arc::new(move |origin, local, partial, anim| {
            project(owner, origin, local, None, tick, partial, Some(anim))
        }),
    );
    for (id, local) in seats.stands {
        let Some(stand) = host.entity(id) else {
            continue;
        };
        let Some(rider) = crate::glue::passengers(stand, &*host).and_then(|p| p.first().copied())
        else {
            continue;
        };
        if rider
            .kind(&*host)
            .is_none_or(|kind| kind.name(&*host) != "minecraft:player")
            || rider.vehicle(&*host) != Some(stand)
        {
            continue;
        }
        let Some(origin) = carrier.position(&*host) else {
            continue;
        };
        if let Some([x, y, z]) = project(owner, origin, [0.; 3], Some(local), tick, 1., None) {
            let _ = stand.set_pos(&mut *host, [x, y + PLAYER_ATTACHMENT, z]);
            let _ = rider.set_pos(&mut *host, [x, y, z]);
            host.set_carrier_view(
                carrier,
                Some((rider, stand)),
                std::sync::Arc::new(move |origin, _, partial, anim| {
                    project(
                        owner,
                        origin,
                        [0.; 3],
                        Some(local),
                        tick,
                        partial,
                        Some(anim),
                    )
                }),
            );
        }
    }
}

/// Collider-local coordinates start at the centre of block zero on owned
/// carriers. Seat coordinates are integer block offsets in the same structure.
fn project(
    owner: Owner,
    origin: [f64; 3],
    local: [f64; 3],
    seat: Option<[i32; 3]>,
    tick: f64,
    partial: f32,
    anim: Option<f64>,
) -> Option<[f64; 3]> {
    let point = local.map(|v| v + 0.5);
    let now = tick + f64::from(partial);
    let pose = match owner {
        Owner::Carriage(train, car) => {
            let f = trains::drawn_carriage(train, car, origin, partial, anim.is_some())?;
            let Some(s) = seat else {
                return Some(f.to_world(point));
            };
            let [x, y, z] = f.seat(s);
            return Some([x, y - PLAYER_ATTACHMENT, z]);
        }
        Owner::Anchor(p, hand) => draw::rider_pose(p, hand, now, partial, anim)?,
        Owner::Gantry(p) => draw::rider_pose(p, 0, now, partial, anim)?,
        Owner::Cart(_) => return None,
    };
    Some(match seat {
        Some(s) => create_engine::seat::moving_feet(&pose, s, PLAYER),
        None => pose.to_world(point),
    })
}

const PLAYER: Body = Body {
    y_size: 1.8,
    attach: PLAYER_ATTACHMENT,
    custom: 0.,
};

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_deck_without_seats_keeps_its_render_owner() {
        let deck = Seats {
            owner: Some(Owner::Anchor([8, 88, 18], 0)),
            stands: Vec::new(),
        };
        assert_eq!(decode(&encode(&deck)).unwrap(), deck);
    }

    #[test]
    fn tracked_seats_round_trip_signed_offsets_and_reject_cut_records() {
        for owner in [
            Owner::Anchor([-100, 65, 0], 1),
            Owner::Gantry([0, 0, -2]),
            Owner::Carriage(40, 2),
        ] {
            let s = Seats {
                owner: Some(owner),
                stands: vec![(2, [-4, 1, -2]), (12, [6, 0, 2])],
            };
            let mut c = encode(&s);
            assert_eq!(decode(&c).unwrap(), s);
            if let Some(Tag::IntArray(v)) = c.get_mut(&"Seats".into()) {
                v.pop();
            }
            assert!(decode(&c).is_err());
        }
    }
}
