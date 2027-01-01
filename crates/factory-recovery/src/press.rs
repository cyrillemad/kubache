//! Exclusive pre-streaming application of one confirmed iron press window.
//! Every participating column guards the decision, including unchanged ones.
//! This is not a topology or power detector. No live SaveDir may be shared.
use super::*;
pub use create::press_journal::Window;
use create::press_journal::{INPUT, OUTPUT, Projection};
use factory::{
    Pos,
    save::{self, SavedLine},
};
use std::collections::BTreeSet;
use sunrise_core::nbt::{self, Limits, Tag};

mod inventory;

pub(super) const MAGIC: &[u8; 4] = b"PR01";
type Snapshots = BTreeMap<Column, NamedTag>;

fn column([x, _, z]: Pos) -> Column {
    [x >> 4, z >> 4]
}

fn participants(p: &Projection) -> BTreeSet<Column> {
    p.segments
        .iter()
        .copied()
        .chain([p.source, p.inlet, p.press, p.outlet, p.target])
        .map(column)
        .collect()
}

fn lines_tag(root: &mut NamedTag) -> io::Result<&mut Vec<u8>> {
    let mut tag = &mut root.tag;
    for key in ["sunrise:attachments", "create", "belts", "value"] {
        tag = tag.get_mut(key).ok_or_else(invalid)?;
    }
    if tag.get("format") != Some(&Tag::Int(save::FORMAT.into())) || tag.get("offline_v1").is_some()
    {
        return Err(invalid());
    }
    let Some(Tag::ByteArray(bytes)) = tag.get_mut("lines") else {
        return Err(invalid());
    };
    Ok(bytes)
}

fn line(root: &mut NamedTag, controller: Pos) -> io::Result<(Vec<SavedLine>, usize)> {
    let bytes = lines_tag(root)?;
    let lines = save::decode(bytes).map_err(|_| invalid())?;
    let mut seen = BTreeSet::new();
    if lines
        .iter()
        .any(|l| column(l.controller) != column(controller) || !seen.insert(l.controller))
        || save::encode(&lines) != *bytes
    {
        return Err(invalid());
    }
    let at = lines
        .iter()
        .position(|l| l.controller == controller)
        .ok_or_else(invalid)?;
    Ok((lines, at))
}

fn entity(root: &mut NamedTag, pos: Pos) -> io::Result<&mut Tag> {
    let Some(Tag::List(entries)) = root.tag.get_mut("block_entities") else {
        return Err(invalid());
    };
    let mut found = entries.iter_mut().filter(|e| {
        ["x", "y", "z"]
            .into_iter()
            .zip(pos)
            .all(|(k, n)| e.get(k) == Some(&Tag::Int(n)))
    });
    let e = found.next().ok_or_else(invalid)?;
    if found.next().is_some() {
        return Err(invalid());
    }
    Ok(e)
}

fn kinetic(world: &mut Snapshots, pos: Pos) -> io::Result<&mut Tag> {
    let e = entity(world.get_mut(&column(pos)).ok_or_else(invalid)?, pos)?;
    if e.get("id") != Some(&Tag::String("create:kinetic".into()))
        || e.get("create:fields") != Some(&Tag::Byte(1))
        || e.get("Inventory").is_some()
    {
        return Err(invalid());
    }
    Ok(e)
}

fn apply(
    world: &mut Snapshots,
    w: Window,
    prepared: Option<(&SavedLine, Projection)>,
) -> io::Result<()> {
    for (&[x, z], root) in world.iter() {
        if root.tag.get("xPos") != Some(&Tag::Int(x))
            || root.tag.get("zPos") != Some(&Tag::Int(z))
            || root.tag.get("Status") != Some(&Tag::String("minecraft:full".into()))
        {
            return Err(invalid());
        }
    }
    let home = column(w.controller());
    let (mut lines, at) = line(world.get_mut(&home).ok_or_else(invalid)?, w.controller())?;
    let p = match prepared {
        Some((expected, p)) if expected == &lines[at] => p,
        Some(_) => return Err(invalid()),
        None => w.project(&lines[at]).ok_or_else(invalid)?,
    };
    if participants(&p) != world.keys().copied().collect()
        || lines[at].items.len() + p.taken as usize != p.line.items.len() + p.given as usize
    {
        return Err(invalid());
    }
    // A competing clock or a second saved owner must not reissue in-flight items.
    for (&c, root) in world.iter_mut() {
        if c != home
            && root
                .tag
                .get("sunrise:attachments")
                .and_then(|a| a.get("create"))
                .and_then(|a| a.get("belts"))
                .is_some()
        {
            let other = save::decode(lines_tag(root)?).map_err(|_| invalid())?;
            if other
                .iter()
                .any(|l| column(l.controller) != c || p.segments.contains(&l.controller))
            {
                return Err(invalid());
            }
        }
    }
    if lines
        .iter()
        .enumerate()
        .any(|(i, l)| i != at && p.segments.contains(&l.controller))
    {
        return Err(invalid());
    }
    for &pos in &p.segments {
        kinetic(world, pos)?;
    }
    let press = kinetic(world, p.press)?;
    let f = w.fields;
    for (name, old, new) in [
        ("Mode", Tag::Int(f[9]), Tag::Int(p.mode)),
        (
            "Running",
            Tag::Byte(f[10] as i8),
            Tag::Byte(p.running as i8),
        ),
        (
            "Finished",
            Tag::Byte(f[11] as i8),
            Tag::Byte(p.finished as i8),
        ),
        ("Ticks", Tag::Int(f[12]), Tag::Int(p.ticks)),
    ] {
        let v = press.get_mut(name).ok_or_else(invalid)?;
        if *v != old {
            return Err(invalid());
        }
        *v = new;
    }
    // Extraction is timed. The passive receiving funnel must be idle.
    for (pos, before, after) in [(p.inlet, f[13], p.cooldown as i32), (p.outlet, 0, 0)] {
        let e = kinetic(world, pos)?;
        let key = "TransferCooldown";
        if e.get(key).unwrap_or(&Tag::Int(0)) != &Tag::Int(before) || e.get("Filter").is_some() {
            return Err(invalid());
        }
        let Tag::Compound(fields) = e else {
            return Err(invalid());
        };
        if before != after {
            if after == 0 {
                fields.remove(&key.into());
            } else {
                fields.insert(key.into(), Tag::Int(after));
            }
        }
    }
    inventory::move_items(world, p.source, INPUT, f[14] as u32, p.taken, false)?;
    inventory::move_items(world, p.target, OUTPUT, f[15] as u32, p.given, true)?;
    lines[at] = p.line;
    *lines_tag(world.get_mut(&home).ok_or_else(invalid)?)? = save::encode(&lines);
    Ok(())
}

// The marker distinguishes an unchanged guard from an ordinary slot image.
// Both snapshots include the identical replay contract. No caller-supplied
// after-image is trusted without regenerating the result from all preimages.
fn encode(w: Window, after: bool, root: &NamedTag) -> io::Result<Vec<u8>> {
    let mut data = MAGIC.to_vec();
    data.push(u8::from(after));
    for n in [w.tick, w.next_exit, w.through] {
        data.extend(n.to_le_bytes());
    }
    for v in w.fields {
        data.extend(v.to_le_bytes());
    }
    data.extend(nbt::write_named(root, Limits::saved()).map_err(failure)?);
    Ok(data)
}

fn decode(data: &[u8], after: bool) -> io::Result<(Window, NamedTag)> {
    let mut rest = data.strip_prefix(MAGIC).ok_or_else(invalid)?;
    fn take<const N: usize>(r: &mut &[u8]) -> io::Result<[u8; N]> {
        let mut bytes = [0; N];
        r.read_exact(&mut bytes)?;
        Ok(bytes)
    }
    if take::<1>(&mut rest)? != [u8::from(after)] {
        return Err(invalid());
    }
    let mut w = Window {
        tick: u64::from_le_bytes(take(&mut rest)?),
        next_exit: u64::from_le_bytes(take(&mut rest)?),
        through: u64::from_le_bytes(take(&mut rest)?),
        fields: [0; 18],
    };
    for v in &mut w.fields {
        *v = i32::from_le_bytes(take(&mut rest)?);
    }
    let (root, n) = nbt::read_named(rest, Limits::saved()).map_err(failure)?;
    if n != rest.len() {
        return Err(invalid());
    }
    Ok((w, root))
}

pub(super) fn validate(
    store: &mut Columns<'_>,
    changes: &BTreeMap<Column, (Image, Image)>,
) -> io::Result<()> {
    let mut window = None;
    let mut world = Snapshots::new();
    for (&c, (a, b)) in changes {
        if a.revision != store.version || b.revision != store.version + 1 {
            return Err(invalid());
        }
        let (w, old) = decode(&a.data, false)?;
        let (other, new) = decode(&b.data, true)?;
        if other != w || window.replace(w).is_some_and(|prev| prev != w) {
            return Err(invalid());
        }
        world.insert(c, old.clone());
        store.plan.insert(
            c,
            Participant {
                before: (old, a.clone()),
                after: (new, b.clone()),
            },
        );
    }
    apply(&mut world, window.ok_or_else(invalid)?, None)?;
    if world.iter().any(|(c, tag)| *tag != store.plan[c].after.0)
        || store.plan.values().all(|p| p.before.0 == p.after.0)
    {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn prepare(
    save: &mut SaveDir,
    dimension: &str,
    w: Window,
    expected: &SavedLine,
) -> io::Result<()> {
    if dimension.is_empty() || expected.controller != w.controller() {
        return Err(invalid());
    }
    let projection = w.project(expected).ok_or_else(invalid)?;
    let mut old = Snapshots::new();
    for c in participants(&projection) {
        old.insert(c, save.read_exclusive_column(c).map_err(failure)?);
    }
    if old.len() < 2 {
        return Err(invalid());
    }
    let mut new = old.clone();
    apply(&mut new, w, Some((expected, projection)))?;
    let (dir, epoch) = begin(save)?;
    let mut tx = Exchange::new(epoch.scope(dimension));
    for (c, root) in old {
        tx.add(
            c,
            Image {
                revision: epoch.version(),
                data: encode(w, false, &root)?,
            },
            encode(w, true, &new[&c])?,
        )?;
    }
    tx.prepare(&dir, &mut Columns::new(save, &epoch))
}

/// Requires an independently confirmed closed interval, a world lock and
/// an exclusive directory before streaming. On failure abort the open.
/// The result counts rewritten columns, excluding read-only participants.
pub fn transfer(
    save: &mut SaveDir,
    dimension: &str,
    w: Window,
    expected: &SavedLine,
) -> io::Result<usize> {
    prepare(save, dimension, w, expected)?;
    replay(save, dimension)
}

#[cfg(test)]
mod tests;
