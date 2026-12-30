//! Reference dispatch uses actual belt stores and press ticks. It never
//! calls project, uses the delivery formula, or skips sleeping ticks.
use super::super::{EXTRACTION_COOLDOWN, Item, Line, Store};
use super::{Group, Ticket};
use factory::math::exchange::Image;

struct Live {
    clock: Ticket,
    store: Store,
}

impl Live {
    fn attach(mut clock: Ticket) -> Self {
        let c = clock.shape.controller;
        let mut store = Store::default();
        store.attach_projected(c, std::mem::take(&mut clock.belt));
        store.set_shape(c, clock.shape);
        store.set_speed(c, clock.speed);
        store.take_records();
        Self { clock, store }
    }

    fn snapshot(&self) -> Ticket {
        let mut t = self.clock.clone();
        t.belt = self.store.export(t.shape.controller).unwrap();
        t
    }

    fn step(&mut self, free: &mut u32) {
        let t = &mut self.clock;
        let c = t.shape.controller;
        t.space = *free;
        if t.cooldown != 0 {
            t.cooldown -= 1;
        } else if t.supply > 0
            && self
                .store
                .can_insert_at_from_side(c, t.inlet(), t.moving, t.moving)
        {
            let mut item = Item::new(&t.input, 1, 0, false);
            item.position = if t.speed > 0. {
                0.
            } else {
                t.shape.length.into()
            };
            item.inserted_at = t.inlet();
            item.inserted_from = Some(t.moving);
            self.store.add_all(c, vec![item]);
            t.supply -= 1;
            t.cooldown = EXTRACTION_COOLDOWN;
        }
        let mut world = Line {
            ticket: t,
            press: t.press,
            given: 0,
            invalid: false,
        };
        world.press.tick(t.rpm);
        self.store.tick(&mut world);
        self.store.take_records();
        assert!(!world.invalid);
        let (press, delivered) = (world.press, world.given);
        *free -= delivered;
        t.press = press;
        t.at += 1;
        if delivered > 0 {
            assert_eq!(delivered, 1);
            // Metadata only. Delivery is decided by the actual funnel.
            t.next_exit += t.period;
        }
    }
}

enum Owner {
    Running(Vec<Live>),
    Parked(Image),
}

pub(super) struct Stand {
    owner: Owner,
    generation: u64,
    pub(super) ticks: u64,
}

impl Stand {
    pub(super) fn start(group: Group) -> Self {
        Self {
            owner: Owner::Running(group.0.into_iter().map(Live::attach).collect()),
            generation: 0,
            ticks: 0,
        }
    }

    pub(super) fn view(&self) -> Option<Group> {
        let Owner::Running(lines) = &self.owner else {
            return None;
        };
        Some(Group(lines.iter().map(Live::snapshot).collect()))
    }

    pub(super) fn run(&mut self, until: u64) -> bool {
        let Owner::Running(lines) = &mut self.owner else {
            return false;
        };
        let now = lines[0].clock.at;
        if until < now {
            return false;
        }
        for _ in now..until {
            let mut free = lines[0].clock.space;
            for l in &mut *lines {
                l.step(&mut free);
            }
            for l in &mut *lines {
                l.clock.space = free;
            }
            self.ticks += 1;
        }
        true
    }

    // Only the encoded column survives. The work request is an untrusted
    // copy, incapable of committing itself into an active or newer slot.
    pub(super) fn park(&mut self) -> Option<Image> {
        let data = self.view()?.save()?;
        Group::load(&data)?;
        let revision = self.generation.checked_add(1)?;
        let image = Image { revision, data };
        self.owner = Owner::Parked(image.clone());
        self.generation = revision;
        Some(image)
    }

    pub(super) fn resume(&mut self, request: &Image, until: u64) -> Option<u64> {
        let Owner::Parked(current) = &self.owner else {
            return None;
        };
        if current != request {
            return None;
        }
        let (next, steps) = Group::load(&current.data)?.project(until)?;
        let stores = next.0.into_iter().map(Live::attach).collect();
        self.owner = Owner::Running(stores);
        Some(steps)
    }
}
