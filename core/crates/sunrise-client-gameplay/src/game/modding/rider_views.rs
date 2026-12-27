//! Display-only coordinates. Keep prediction, collisions and position reports in
//! world space. Interpolate walking in deck space, then apply the block renderer
//! at the *same* fractional tick for the camera and either player's body.
use crate::game::ClientGame;
use mod_api::{CarrierProjection, EntityRef};
use std::collections::HashMap;
use sunrise_core::geometry::Vec3;

struct Ride {
    carrier: EntityRef,
    vehicle: Option<EntityRef>,
    tick: Option<u64>,
    from: Vec3,
    to: Vec3,
    project: CarrierProjection,
}

#[derive(Default)]
pub(in crate::game) struct RiderViews {
    /// Snapshot of the local setting for all contacts in this playback tick.
    stabilize: bool,
    pub(in crate::game) was_crouching: bool,
    last: HashMap<u32, Ride>,
    now: HashMap<u32, Ride>,
}

/// The expected horizontal point of a remote player on this deck. At rest
/// update the running mean with 1/4 of the new observation. Fade to the
/// observed position by the 0.05-block stride threshold used for body yaw.
/// Never average height, seats, local inputs or positions on different decks.
fn expected_contact(last: Vec3, sample: Vec3) -> Vec3 {
    let d = sample.subtract(last);
    let distance2 = d.x * d.x + d.z * d.z;
    if distance2 >= 0.05 * 0.05 || d.y.abs() > 0.01 {
        return sample;
    }
    let weight = 0.25 + 0.75 * (distance2 / (0.05 * 0.05));
    let p = last.lerp(sample, weight);
    Vec3::new(p.x, sample.y, p.z)
}

impl RiderViews {
    pub(in crate::game) fn begin(&mut self, stabilize: bool) {
        if self.stabilize != stabilize && ClientGame::rider_trace_clock().is_some() {
            eprintln!("YARDFILTER {}", u8::from(stabilize));
        }
        self.stabilize = stabilize;
        std::mem::swap(&mut self.now, &mut self.last);
        self.now.clear();
    }

    pub(in crate::game) fn forget(&mut self, id: u32) {
        for entries in [&mut self.last, &mut self.now] {
            entries.retain(|&player, ride| {
                player != id && ride.carrier.id() != id && ride.vehicle.is_none_or(|v| v.id() != id)
            });
        }
    }

    fn bind(
        &mut self,
        player: u32,
        carrier: EntityRef,
        vehicle: Option<EntityRef>,
        tick: Option<u64>,
        to: Vec3,
        project: &CarrierProjection,
    ) {
        if vehicle.is_none() && self.now.get(&player).is_some_and(|r| r.vehicle.is_some()) {
            return;
        }
        let old = self
            .last
            .get(&player)
            .filter(|r| r.carrier == carrier && r.vehicle == vehicle);
        let from = old.map_or(to, |r| r.to);
        let to = if self.stabilize
            && vehicle.is_none()
            && tick.is_some()
            && let Some(prev) = old
        {
            if prev.tick == tick {
                from
            } else {
                expected_contact(from, to)
            }
        } else {
            to
        };
        self.now.insert(
            player,
            Ride {
                carrier,
                vehicle,
                tick,
                from,
                to,
                project: project.clone(),
            },
        );
    }
}

impl ClientGame<'_> {
    pub(in crate::game) fn stabilize_riders(&self) -> bool {
        self.client.remote.is_some() && self.client.settings.extras.stabilize_contraptions
    }

    /// Transform both ends with a single pose. This gives a world-facing
    /// walk direction without adding the motion of the supporting blocks.
    pub(in crate::game) fn rider_stride(&self, player: u32) -> Option<Vec3> {
        let ride = self.client.remote.as_ref()?.rider_views.now.get(&player)?;
        if ride.vehicle.is_some() {
            return Some(Vec3::ZERO);
        }
        let frame = self.client_collider_now_frame(ride.carrier.id())?;
        Some(frame.to_world(ride.to).subtract(frame.to_world(ride.from)))
    }

    pub fn set_carrier_view(
        &mut self,
        carrier: EntityRef,
        seat: Option<(EntityRef, EntityRef)>,
        project: CarrierProjection,
    ) {
        if Some(carrier.epoch()) != self.common.native_lifecycle.epoch() {
            return;
        }
        let Some(remote) = self.client.remote.as_ref() else {
            return;
        };
        let id = carrier.id();
        let own = remote.entity_id as u32;
        let local = if seat.is_none()
            && remote.carry_age.hint().is_some_and(|h| h.collider == id)
            && self.common.riding.is_none()
        {
            self.common
                .player
                .as_ref()
                .filter(|p| p.ground.on_ground && !p.spectator)
                .and_then(|p| Some(self.client_collider_now_frame(id)?.to_local(p.position)))
        } else {
            None
        };
        let remote = self.client.remote.as_mut().unwrap();
        let views = &mut remote.rider_views;
        if let Some((rider, vehicle)) = seat {
            views.bind(
                rider.id(),
                carrier,
                Some(vehicle),
                None,
                Vec3::ZERO,
                &project,
            );
            return;
        }
        if let Some(local) = local {
            views.bind(own, carrier, None, None, local, &project);
        }
        let Some(playback) = remote.collider_playback.get(&id) else {
            return;
        };
        let tick = playback.tick();
        for &(player, [x, y, z]) in playback.riders() {
            if player != own
                && remote.level_players.contains_key(&(player as i32))
                && !remote.passenger_vehicles.contains_key(&player)
            {
                views.bind(player, carrier, None, tick, Vec3::new(x, y, z), &project);
            }
        }
        // When playback holds a moving deck for one missing sample, hold
        // the local point too. Never extend the binding into a new sample.
        if playback.riders().is_empty() && tick.is_some() {
            for (&player, prev) in &views.last {
                if prev.carrier == carrier
                    && prev.tick == tick
                    && prev.vehicle.is_none()
                    && player != own
                    && remote.level_players.contains_key(&(player as i32))
                    && !remote.passenger_vehicles.contains_key(&player)
                {
                    views.now.entry(player).or_insert_with(|| Ride {
                        carrier,
                        vehicle: None,
                        tick: None,
                        from: prev.to,
                        to: prev.to,
                        project: project.clone(),
                    });
                }
            }
        }
    }

    pub(in crate::game) fn rider_feet(&self, player: u32, partial: f32) -> Option<[f64; 3]> {
        let remote = self.client.remote.as_ref()?;
        let ride = remote.rider_views.now.get(&player)?;
        let rider = EntityRef::new(ride.carrier.epoch(), player);
        if rider.vehicle(self) != ride.vehicle {
            return None;
        }
        let origin = ride.carrier.position_at(self, partial)?;
        let local = ride.from.lerp(ride.to, f64::from(partial));
        let at = (ride.project)(origin, local.components(), partial, self.animation_time())?;
        at.iter().all(|v| v.is_finite()).then_some(at)
    }

    fn rider_trace_clock() -> Option<std::time::Instant> {
        use std::sync::OnceLock;
        use std::time::Instant;
        static START: OnceLock<Option<Instant>> = OnceLock::new();
        *START.get_or_init(|| {
            (std::env::var("SUNRISE_TEST_LOOPBACK").as_deref() == Ok("1")
                && std::env::var("SUNRISE_TEST_RIDER_TRACE").as_deref() == Ok("1"))
            .then(Instant::now)
        })
    }

    /// Check both models in the actual world draw. Include the submitted body
    /// bounds so a walking animation can be distinguished from a drifting root.
    pub(in crate::game) fn trace_rider_body(
        &self,
        id: u32,
        partial: f32,
        vertices: &[sunrise_client_render::render_geometry::Vertex],
    ) {
        let Some(start) = Self::rider_trace_clock() else {
            return;
        };
        let Some(remote) = self.client.remote.as_ref() else {
            return;
        };
        if vertices.is_empty() {
            return;
        }
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for v in vertices {
            for k in 0..3 {
                lo[k] = lo[k].min(v.pos[k]);
                hi[k] = hi[k].max(v.pos[k]);
            }
        }
        let ride = remote.rider_views.now.get(&id);
        let car = ride.map_or(-1, |r| i64::from(r.carrier.id()));
        let seat = ride
            .and_then(|r| r.vehicle)
            .map_or(-1, |v| i64::from(v.id()));
        let at = self.rider_feet(id, partial).unwrap_or([f64::NAN; 3]);
        let origin = ride
            .and_then(|r| r.carrier.position_at(self, partial))
            .unwrap_or([f64::NAN; 3]);
        let t = self.animation_time();
        let wall = start.elapsed().as_secs_f64();
        let own = u8::from(id == remote.entity_id as u32);
        eprintln!(
            "YARDBODY {wall} {t} {partial} {own} {id} {car} {seat} {} {} {} {} {} {} {} {} {} {} {} {}",
            at[0],
            at[1],
            at[2],
            origin[0],
            origin[1],
            origin[2],
            lo[0],
            lo[1],
            lo[2],
            hi[0],
            hi[1],
            hi[2]
        );
    }

    /// Optical motion on the isolated two-client bench. Includes the final
    /// clipped camera, so a camera-wall hit is distinguishable from a pose jump.
    pub(in crate::game) fn trace_rider_camera(&self, partial: f32, camera: [f64; 3]) {
        let Some(start) = Self::rider_trace_clock() else {
            return;
        };
        let Some(remote) = &self.client.remote else {
            return;
        };
        let id = remote.entity_id as u32;
        let Some([x, y, z]) = self.rider_feet(id, partial) else {
            return;
        };
        let [a, b, c] = camera;
        let wall = start.elapsed().as_secs_f64();
        let t = self.animation_time();
        let world = self.common.world.game_time;
        let tick = self
            .client
            .remote
            .as_ref()
            .and_then(|remote| {
                let ride = remote.rider_views.now.get(&id)?;
                remote.collider_playback.get(&ride.carrier.id())?.tick()
            })
            .unwrap_or_default();
        eprintln!("YARDPOSE {wall} {t} {partial} {x} {y} {z} {a} {b} {c} {world} {tick}");
    }

    /// Translate the entire player draw, including layers, without changing
    /// the simulated entity, or changing where the rest of the scene is drawn.
    pub(in crate::game) fn rider_camera(
        &self,
        id: u32,
        partial: f64,
        camera: glam::DVec3,
        previous: Vec3,
        position: Vec3,
    ) -> glam::DVec3 {
        let Some(at) = self.rider_feet(id, partial as f32) else {
            return camera;
        };
        camera
            + (glam::DVec3::from_array(previous.lerp(position, partial).components())
                - glam::DVec3::from_array(at))
    }
}

#[cfg(test)]
mod rider_filter_tests {
    use super::*;
    #[test]
    fn small_noise_is_reduced_but_real_steps_and_height_changes_are_immediate() {
        let mut at = Vec3::ZERO;
        for i in 0..40 {
            let dx = if i % 2 == 0 { 0.01 } else { -0.01 };
            at = expected_contact(at, Vec3::new(dx, 0., 0.));
            assert!(at.x.abs() < 0.003);
        }
        for step in [
            Vec3::new(0.2, 0., 0.),
            Vec3::new(0., 0.5, 0.),
            Vec3::new(0., 0., 5.),
        ] {
            assert_eq!(expected_contact(at, step), step);
        }
    }
}
