use super::*;

// Plain single-material chests or barrels. Preserve the order of existing
// stacks, never overwrite a component-bearing row, merge before filling gaps.
pub(super) fn move_items(
    world: &mut Snapshots,
    pos: Pos,
    id: &str,
    budget: u32,
    amount: u32,
    output: bool,
) -> io::Result<()> {
    let e = entity(world.get_mut(&column(pos)).ok_or_else(invalid)?, pos)?;
    if !["minecraft:chest", "minecraft:barrel"]
        .into_iter()
        .any(|k| e.get("id") == Some(&Tag::String(k.into())))
        || e.get("LootTable").is_some()
    {
        return Err(invalid());
    }
    let Some(Tag::List(rows)) = e.get_mut("Items") else {
        return Err(invalid());
    };
    let stack = |slot: usize, n: u32| {
        Tag::compound([
            ("Slot", Tag::Byte(slot as i8)),
            ("id", Tag::String(id.into())),
            ("count", Tag::Int(n as i32)),
        ])
    };
    let mut slots = [0u32; 27];
    let mut order = Vec::new();
    for row in rows.iter() {
        let (Some(Tag::Byte(s @ 0..=26)), Some(Tag::Int(n @ 1..=64))) =
            (row.get("Slot"), row.get("count"))
        else {
            return Err(invalid());
        };
        let (i, n) = (*s as usize, *n as u32);
        if slots[i] != 0 || *row != stack(i, n) {
            return Err(invalid());
        }
        slots[i] = n;
        order.push(i);
    }
    let before = slots.iter().sum::<u32>();
    let available = if output { 27 * 64 - before } else { before };
    if available != budget || amount > available {
        return Err(invalid());
    }
    let mut left = amount;
    for n in &mut slots {
        if *n == 0 {
            continue;
        }
        let delta = left.min(if output { 64 - *n } else { *n });
        if output {
            *n += delta;
        } else {
            *n -= delta;
        }
        left -= delta;
    }
    if output {
        for (i, n) in slots.iter_mut().enumerate() {
            if left == 0 {
                break;
            }
            if *n == 0 {
                *n = left.min(64);
                order.push(i);
                left -= *n;
            }
        }
    }
    let after = slots.iter().sum::<u32>();
    if left != 0 || before.abs_diff(after) != amount {
        return Err(invalid());
    }
    *rows = order
        .into_iter()
        .filter(|&i| slots[i] != 0)
        .map(|i| stack(i, slots[i]))
        .collect();
    Ok(())
}
