//! The hand tools' item models (`ChemicalSprayerItemRenderer`, `LighterItemRenderer`,
//! `HammerItemRenderer`), as special item model renderers drawn under the base model's display
//! transform. The model space starts at the model's corner, where Java's
//! `CustomRenderedItemModelRenderer` stands before its `translate(.5, .5, .5)`; a partial drawn by
//! `PartialItemModelRenderer.render` goes back half a block, and `ItemRenderer.renderStatic`'s
//! stack is placed by its centre.
//!
//! - The sprayer draws its own model and its cog, turned about the item's middle by 25° a tenth
//!   of a tick, 200° while the local player uses the sprayer drawn.
//! - The lighter draws its closed, open or lit model, or its skin's when the stack is named as a
//!   skin (`lighter_skins.json`).
//! - The hammer with a work piece beats it: the piece and the hammer swinging on a ten-tick beat,
//!   posed for the first-person hands, the third-person hands, or elsewhere.

use crate::glue::owned::OwnedEquipment as _;
use crate::glue::pipelines::Pose;
use crate::platform::{
    ClientHost, Identifier, ItemDisplayContext, ItemStack, SpecialModelBakeContext,
    SpecialModelCollector, SpecialModelContext, SpecialModelFactory, SpecialModelGeometry,
    SpecialModelRenderer, SpecialModelRenderers, SpecialModelStack, SpecialModelSubmitOptions,
    SpecialModelTints, Tag,
};
use create_engine::diesel::tools::{self as rules, LighterState};
use std::collections::HashMap;

/// The special model types of the item definitions (`assets/createdieselgenerators/items/`).
pub(crate) const SPRAYER: &str = "createdieselgenerators:chemical_sprayer";
pub(crate) const SPRAYER_LIGHTER: &str = "createdieselgenerators:chemical_sprayer_lighter";
pub(crate) const LIGHTER: &str = "createdieselgenerators:lighter";
pub(crate) const HAMMER: &str = "createdieselgenerators:hammer";

/// `lighter_skins.json`: a stack named so (case ignored) draws the skin.
const SKIN_NAMES: [(&str, &str); 24] = [
    ("sussy", "sussy"),
    ("fire", "fire"),
    ("heavier", "heavier"),
    ("willows", "willows"),
    ("soul", "soul"),
    ("creeper", "creeper"),
    ("titanium", "titanium"),
    ("arc", "arc"),
    ("glass", "glass"),
    ("diamond", "diamond"),
    ("dragon", "dragon"),
    ("obsidian", "obsidian"),
    ("sussy lighter", "sussy"),
    ("fire lighter", "fire"),
    ("heavier lighter", "heavier"),
    ("willows lighter", "willows"),
    ("soul lighter", "soul"),
    ("creeper lighter", "creeper"),
    ("titanium lighter", "titanium"),
    ("arc lighter", "arc"),
    ("glass lighter", "glass"),
    ("diamond lighter", "diamond"),
    ("dragon lighter", "dragon"),
    ("obsidian lighter", "obsidian"),
];

/// The skin a stack named `name` wears (`lighterSkinIDs.get(name.toLowerCase())`).
fn skin_of(name: &str) -> Option<&'static str> {
    let name = name.to_lowercase();
    SKIN_NAMES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, id)| *id)
}

/// `LighterModel.simple(id, state)`'s model, or `LighterSkinEntry.STANDARD`'s.
fn lighter_model(skin: Option<&str>, state: LighterState) -> String {
    let suffix = match state {
        LighterState::Closed => "",
        LighterState::Open => "_open",
        LighterState::OpenIgnited => "_ignited",
    };
    match skin {
        Some(id) => format!("createdieselgenerators:item/lighter/{id}{suffix}"),
        None => format!("createdieselgenerators:item/lighter{suffix}"),
    }
}

/// `minecraft:custom_name` as plain text: a string, the JSON or compound component's `text`.
struct CustomName;

impl crate::platform::Component for CustomName {
    type Value = String;
    fn id(&self) -> &str {
        "minecraft:custom_name"
    }
    fn decode(&self, value: &Tag) -> Option<String> {
        match value {
            Tag::String(s) => {
                let s = s.to_string_lossy();
                match crate::platform::serde_json::from_str::<crate::platform::serde_json::Value>(
                    &s,
                ) {
                    Ok(crate::platform::serde_json::Value::String(t)) => Some(t),
                    Ok(v) => v["text"].as_str().map(str::to_owned).or(Some(s)),
                    Err(_) => Some(s),
                }
            }
            Tag::Compound(c) => match c.get(&"text".into()) {
                Some(Tag::String(t)) => Some(t.to_string_lossy()),
                _ => None,
            },
            _ => None,
        }
    }
    fn encode(&self, value: String) -> Tag {
        Tag::String(value.as_str().into())
    }
}

fn draw(c: &mut SpecialModelCollector<'_>, g: &SpecialModelGeometry) -> Result<(), String> {
    c.submit_model(
        g,
        SpecialModelTints::Untinted,
        SpecialModelSubmitOptions::default(),
    )
}

fn draw_at(
    c: &mut SpecialModelCollector<'_>,
    pose: Pose,
    g: &SpecialModelGeometry,
) -> Result<(), String> {
    c.with_pose(pose.affine(), |c| draw(c, g))
}

/// The client's ticks and the frame's part of one, `AnimationTickHolder.getRenderTime`.
fn render_time(context: &SpecialModelContext) -> f64 {
    context.game_time.unwrap_or(0) as f64 + f64::from(context.partial_tick)
}

const Z: [f64; 3] = [0.0, 0.0, 1.0];
const Y: [f64; 3] = [0.0, 1.0, 0.0];
const CENTRE: [f64; 3] = [0.5; 3];

// ---- the sprayer ----

struct Sprayer {
    body: SpecialModelGeometry,
    cog: SpecialModelGeometry,
}

/// The cog's turn in degrees after `time` ticks (`worldTime * (using ? -200 : -25) % 360`).
pub(crate) fn cog_angle(time: f64, using: bool) -> f64 {
    (time / 10.0 * if using { -200.0 } else { -25.0 }) % 360.0
}

impl SpecialModelRenderer for Sprayer {
    type Argument = f64;

    fn extract_argument(
        &self,
        host: &dyn ClientHost,
        stack: &SpecialModelStack<'_>,
        context: &SpecialModelContext,
    ) -> f64 {
        // `player.isUsingItem() && player.getItemInHand(usedHand) == stack`: the local player's
        // stack, in their hand or in its slot.
        let using = host.local_player().is_some_and(|p| {
            let e = p.entity();
            let own = context.holder.is_none_or(|h| h == e);
            own && host
                .living(e)
                .and_then(|l| {
                    let hand = l.used_item_hand(host)?;
                    l.hand_item(host, hand)
                })
                .is_some_and(|held| held.item() == stack.item())
        });
        cog_angle(render_time(context), using)
    }

    fn submit(
        &self,
        angle: &f64,
        _context: &SpecialModelContext,
        collector: &mut SpecialModelCollector<'_>,
    ) -> Result<(), String> {
        draw(collector, &self.body)?;
        // `mulPose(ZP angle)`, `translate(.5, .5, .53125)`, the partial's half block back.
        let pose = Pose::at(CENTRE)
            .rotate(Z, *angle, [0.0; 3])
            .translate([0.0, 0.0, 1.0 / 32.0]);
        draw_at(collector, pose, &self.cog)
    }
}

// ---- the lighter ----

struct Lighter {
    models: HashMap<String, SpecialModelGeometry>,
}

impl SpecialModelRenderer for Lighter {
    type Argument = Option<SpecialModelGeometry>;

    fn extract_argument(
        &self,
        _host: &dyn ClientHost,
        stack: &SpecialModelStack<'_>,
        _context: &SpecialModelContext,
    ) -> Option<SpecialModelGeometry> {
        let state = stack
            .get(&super::tools::LighterStateComponent)
            .unwrap_or_default();
        let skin = stack.get(&CustomName).as_deref().and_then(skin_of);
        self.models.get(&lighter_model(skin, state)).cloned()
    }

    fn submit(
        &self,
        model: &Option<SpecialModelGeometry>,
        _context: &SpecialModelContext,
        collector: &mut SpecialModelCollector<'_>,
    ) -> Result<(), String> {
        match model {
            Some(g) => draw(collector, g),
            None => Ok(()),
        }
    }
}

// ---- the hammer ----

struct Hammer {
    body: SpecialModelGeometry,
}

/// What a hammer draws with: its piece and the beat's time (`(ticks + pt) % 10 / 10 - .5`).
struct Beat {
    piece: Option<ItemStack>,
    time: f32,
}

/// The beat's time after `time` ticks.
pub(crate) fn beat_time(time: f64) -> f32 {
    rules::hammer_phase(time.rem_euclid(rules::HAMMER_BEAT as f64) as f32)
}

impl SpecialModelRenderer for Hammer {
    type Argument = Beat;

    fn extract_argument(
        &self,
        host: &dyn ClientHost,
        stack: &SpecialModelStack<'_>,
        context: &SpecialModelContext,
    ) -> Beat {
        let piece = host.local_player().and_then(|_| {
            super::tools::processing_of(host, stack.get(&super::tools::ProcessingItem))
        });
        Beat {
            piece,
            time: beat_time(render_time(context)),
        }
    }

    fn submit(
        &self,
        beat: &Beat,
        context: &SpecialModelContext,
        collector: &mut SpecialModelCollector<'_>,
    ) -> Result<(), String> {
        let Some(piece) = &beat.piece else {
            return draw(collector, &self.body);
        };
        let [fixed, third, first] = rules::hammer_swing(beat.time).map(f64::from);
        let back = [-0.5; 3];
        let origin = Pose::at(CENTRE);
        use ItemDisplayContext as D;
        match context.display {
            D::FirstPersonLeftHand | D::FirstPersonRightHand => {
                let side = if context.display == D::FirstPersonLeftHand {
                    -1.0
                } else {
                    1.0
                };
                let hammer = origin
                    .translate([0.0, 0.0, side - 0.6])
                    .rotate(Y, 45.0, [0.0; 3])
                    .translate(back)
                    .rotate(Z, first, [0.0; 3])
                    .translate(CENTRE)
                    .translate(back);
                draw_at(collector, hammer, &self.body)?;
                let t = f64::from(beat.time);
                let item = origin
                    .translate([0.0, 0.0, side])
                    .translate([-0.5, 0.4, 0.0])
                    .translate([(t * -std::f64::consts::PI).cos() / -10.0, 0.0, 0.0])
                    .rotate(Y, -45.0, [0.0; 3]);
                collector.with_pose(item.affine(), |c| c.submit_stack(piece, D::None))
            }
            D::ThirdPersonLeftHand | D::ThirdPersonRightHand => {
                let item = origin
                    .translate([-0.2, 0.4, 0.0])
                    .scale([0.75; 3])
                    .rotate(Y, 77.0, [0.0; 3]);
                collector.with_pose(item.affine(), |c| c.submit_stack(piece, D::None))?;
                let hammer = origin
                    .rotate(Y, 90.0, [0.0; 3])
                    .translate([0.0, 0.0, -0.7])
                    .scale([0.75, 0.75, 1.1])
                    .rotate(Y, 77.0, [0.0; 3])
                    .translate(back)
                    .rotate(Z, third, [0.0; 3])
                    .translate(CENTRE)
                    .translate(back);
                draw_at(collector, hammer, &self.body)
            }
            _ => {
                collector.with_pose(origin.affine(), |c| c.submit_stack(piece, D::None))?;
                let hammer = origin
                    .translate([0.5, -0.2, 0.0])
                    .scale([0.75, 0.75, 1.1])
                    .translate(back)
                    .rotate(Z, fixed, [0.0; 3])
                    .translate(CENTRE)
                    .translate(back);
                draw_at(collector, hammer, &self.body)
            }
        }
    }
}

// ---- registration ----

fn factory<R: SpecialModelRenderer>(
    bake: impl Fn(&dyn SpecialModelBakeContext) -> Result<R, String> + Send + Sync + 'static,
) -> SpecialModelFactory {
    SpecialModelFactory::new(
        |_| Ok(()),
        move |(), b: &dyn SpecialModelBakeContext| bake(b),
    )
}

pub(crate) fn register(renderers: &mut dyn SpecialModelRenderers) {
    for (id, body) in [
        (SPRAYER, "createdieselgenerators:item/chemical_sprayer/item"),
        (
            SPRAYER_LIGHTER,
            "createdieselgenerators:item/chemical_sprayer/lighter",
        ),
    ] {
        let id = Identifier::parse(id).expect("valid identifier");
        renderers.register(
            id,
            factory(move |b| {
                Ok(Sprayer {
                    body: b.bake_model(body)?,
                    cog: b.bake_model("createdieselgenerators:item/chemical_sprayer/cog")?,
                })
            }),
        );
    }
    renderers.register(
        Identifier::parse(LIGHTER).expect("valid identifier"),
        factory(|b| {
            let skins = std::iter::once(None).chain(SKIN_NAMES.iter().map(|(_, id)| Some(*id)));
            let mut models = HashMap::new();
            for skin in skins {
                for state in [
                    LighterState::Closed,
                    LighterState::Open,
                    LighterState::OpenIgnited,
                ] {
                    let name = lighter_model(skin, state);
                    if let std::collections::hash_map::Entry::Vacant(slot) = models.entry(name) {
                        let g = b.bake_model(slot.key())?;
                        slot.insert(g);
                    }
                }
            }
            Ok(Lighter { models })
        }),
    );
    renderers.register(
        Identifier::parse(HAMMER).expect("valid identifier"),
        factory(|b| {
            Ok(Hammer {
                body: b.bake_model("createdieselgenerators:item/hammer")?,
            })
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skins_are_found_by_name_case_ignored() {
        assert_eq!(skin_of("Sussy"), Some("sussy"));
        assert_eq!(skin_of("DRAGON LIGHTER"), Some("dragon"));
        assert_eq!(skin_of("Lighter"), None);
    }

    #[test]
    fn lighter_models_follow_state_and_skin() {
        assert_eq!(
            lighter_model(None, LighterState::Closed),
            "createdieselgenerators:item/lighter"
        );
        assert_eq!(
            lighter_model(None, LighterState::OpenIgnited),
            "createdieselgenerators:item/lighter_ignited"
        );
        assert_eq!(
            lighter_model(Some("glass"), LighterState::Open),
            "createdieselgenerators:item/lighter/glass_open"
        );
    }

    #[test]
    fn the_cog_turns_faster_in_use() {
        assert_eq!(cog_angle(10.0, false), -25.0);
        assert_eq!(cog_angle(10.0, true), -200.0);
        assert_eq!(cog_angle(150.0, false), -15.0);
    }

    #[test]
    fn the_beat_repeats_every_ten_ticks() {
        assert_eq!(beat_time(0.0), beat_time(10.0));
        assert!((beat_time(5.0) - 0.0).abs() < 1e-6);
        assert!((beat_time(0.0) + 0.5).abs() < 1e-6);
    }

    #[test]
    fn a_custom_name_reads_as_text() {
        use crate::platform::Component as _;
        let plain = CustomName.decode(&Tag::String("Glass".into()));
        assert_eq!(plain.as_deref(), Some("Glass"));
        let json = CustomName.decode(&Tag::String("{\"text\":\"Soul\"}".into()));
        assert_eq!(json.as_deref(), Some("Soul"));
        let quoted = CustomName.decode(&Tag::String("\"Arc\"".into()));
        assert_eq!(quoted.as_deref(), Some("Arc"));
    }
}
