use sunrise_items::items::{ItemStack, Items};

/// Allowed equipment accepted by `LivingEntity.canGlideUsing`, including both hands.
/// Check policy here too: gear may already be worn when a world changes its bans.
/// Armor indices precede main hand (4) and off hand (5).
/// An iterator, so the per-tick glide checks allocate nothing.
pub fn gliding_slots<'a>(
    items: &'a Items,
    armor: &'a [Option<ItemStack>; 4],
    mainhand: Option<&'a ItemStack>,
    offhand: Option<&'a ItemStack>,
    banned: impl Fn(&str) -> bool + 'a,
) -> impl Iterator<Item = usize> + 'a {
    armor
        .iter()
        .map(Option::as_ref)
        .chain([mainhand, offhand])
        .zip(["head", "chest", "legs", "feet", "mainhand", "offhand"])
        .enumerate()
        .filter_map(move |(i, (stack, slot))| {
            stack
                .filter(|s| sunrise_sim::item_sync::can_glide_using(s, slot, items))
                .filter(|s| !banned(&s.item))
                .map(|_| i)
        })
}
