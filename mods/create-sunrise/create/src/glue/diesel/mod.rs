//! Create: Diesel Generators (`createdieselgenerators:`, MIT), a Create addon in its own
//! namespace, in the glue: its recipe types, its fuels (`fuel_type` data, read with each data
//! load), and the turns of its machines. The machines' state and rules are the engine's
//! (`create_engine::diesel`); each module here is the glue of one engine module.
//!
//! DIESEL-D0b laid the wiring with empty bodies; the fronts fill the modules: D1 `engines`, D2
//! `oil` and `pumpjack`, D3 `distillation`, `burner` and `canister`, D6 `tools`.

pub mod barrel;
pub mod burner;
pub mod canister;
pub mod commands;
pub mod concrete;
pub mod distillation;
pub mod engines;
pub mod oil;
pub mod pumpjack;
pub(crate) mod pumpjack_audio;
pub mod pumpjack_draw;
pub mod render;
pub mod spray;
pub mod tools;
pub mod tools_draw;

use crate::platform::serde_json::Value;
use create_engine::diesel::Machine;
use create_engine::diesel::fuel::{FuelType, Fuels, PerEngine};

fn in_audio_range(camera: [f64; 3], at: [f64; 3]) -> bool {
    distance_squared(camera, at) < 16.0 * 16.0
}

fn distance_squared(camera: [f64; 3], at: [f64; 3]) -> f64 {
    camera
        .into_iter()
        .zip(at)
        .map(|(a, b)| (a - b).powi(2))
        .sum::<f64>()
}

/// The addon's recipe types the port keeps (`tools/create-data/addons/createdieselgenerators.json`,
/// `recipe_types`): the distillation tower's and the hammer's.
pub const SERIALIZERS: [&str; 2] = [
    "createdieselgenerators:distillation",
    "createdieselgenerators:hammering",
];

/// The fuel files of the last data load (`data/<ns>/createdieselgenerators/fuel_type/*.json`),
/// by id in resource order, until [`Diesel::tags_updated`] reads them.
static FUEL_FILES: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

/// Whether the fuels wait for tags the game had not bound when they were read: read again with
/// the next level tick, as the recipes' fluid tags are.
static FUELS_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Keeps the fuel files of each data load (`FuelType`'s data registry).
struct FuelFiles;

impl crate::platform::ServerReloadListener for FuelFiles {
    fn prepare(
        &self,
        context: &crate::platform::ServerReloadContext,
    ) -> Result<Box<dyn FnOnce() + Send + 'static>, crate::platform::ReloadResourceError> {
        let files: Vec<(String, String)> = context
            .list()
            .filter_map(|id| {
                let text = std::str::from_utf8(context.read(id)?).ok()?;
                Some((id.to_string(), text.to_owned()))
            })
            .collect();
        Ok(Box::new(move || keep_fuel_files(files)))
    }
}

/// Registers the fuel files' reader with each data load.
pub(crate) fn add_reload_listeners(listeners: &mut dyn crate::platform::ServerReloadListeners) {
    if let (Ok(id), Ok(converter)) = (
        crate::platform::Identifier::parse("createdieselgenerators:fuel_types"),
        crate::platform::FileToIdConverter::json("createdieselgenerators/fuel_type"),
    ) {
        let _ = listeners.add_listener(id, converter, std::sync::Arc::new(FuelFiles));
    }
}

/// `FuelType.fluid`: a tag (`#c:diesel`), one fluid, or a list of fluids.
#[derive(Clone, Debug, PartialEq)]
enum FuelFluids {
    Tag(String),
    Ids(Vec<String>),
}

/// `FuelType.CODEC`: one fuel file. `sound_pitch` and `burner_multiplier` are 1 when absent;
/// anything else missing leaves the file out, as the codec refuses it.
fn parse_fuel(id: &str, json: &Value) -> Result<(FuelType, FuelFluids), String> {
    let engine = |key: &str| -> Result<PerEngine, String> {
        let o = &json[key];
        let num = |k: &str| {
            o[k].as_f64()
                .map(|v| v as f32)
                .ok_or_else(|| format!("{key}.{k} missing"))
        };
        Ok(PerEngine {
            speed: num("speed")?,
            strength: num("strength")?,
            burn_rate: num("burn_rate")?,
        })
    };
    let fluids = match &json["fluid"] {
        Value::String(s) => match s.strip_prefix('#') {
            Some(tag) => FuelFluids::Tag(tag.to_owned()),
            None => FuelFluids::Ids(vec![s.clone()]),
        },
        Value::Array(a) => FuelFluids::Ids(
            a.iter()
                .map(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .ok_or("fluid list of non-strings")
                })
                .collect::<Result<_, _>>()?,
        ),
        _ => return Err("fluid missing".into()),
    };
    let optional = |k: &str| json[k].as_f64().map_or(1.0, |v| v as f32);
    Ok((
        FuelType {
            id: id.to_owned(),
            normal: engine("normal")?,
            modular: engine("modular")?,
            huge: engine("huge")?,
            sound_pitch: optional("sound_pitch"),
            burner_multiplier: optional("burner_multiplier"),
        },
        fluids,
    ))
}

/// The registry of fuel files `files`, each fuel's fluids resolved by `tag` (a tag's members,
/// None while the game has not bound its tags). None when a tag waits.
fn read_fuels(
    files: &[(String, String)],
    tag: &dyn Fn(&str) -> Option<Vec<String>>,
) -> Option<Fuels> {
    let mut types = Vec::new();
    for (id, text) in files {
        let parsed = crate::platform::serde_json::from_str::<Value>(text)
            .map_err(|e| e.to_string())
            .and_then(|json| parse_fuel(id, &json));
        match parsed {
            Ok((fuel, FuelFluids::Ids(ids))) => types.push((fuel, ids)),
            Ok((fuel, FuelFluids::Tag(t))) => types.push((fuel, tag(&t)?)),
            Err(e) => crate::create_log!("[create] fuel type {id} does not read: {e}; left out"),
        }
    }
    Some(Fuels::new(types))
}

/// The listener's apply: the fuel files of the data just loaded, for the next
/// [`Diesel::tags_updated`].
fn keep_fuel_files(files: Vec<(String, String)>) {
    if let Ok(mut f) = FUEL_FILES.lock() {
        *f = files;
    }
}

/// Reads the fuels of the last data load into the engine, each tag's members by `members`;
/// marks them pending while a tag waits.
fn publish_fuels_with(members: &dyn Fn(&str) -> Option<Vec<String>>) {
    let files = FUEL_FILES.lock().map(|f| f.clone()).unwrap_or_default();
    match read_fuels(&files, members) {
        Some(fuels) => {
            FUELS_PENDING.store(false, std::sync::atomic::Ordering::Relaxed);
            create_engine::diesel::fuel::set(fuels);
        }
        None => FUELS_PENDING.store(true, std::sync::atomic::Ordering::Relaxed),
    }
}

/// [`publish_fuels_with`] the game's fluid tags.
fn publish_fuels(
    tags: &dyn crate::platform::Tags,
    name: &dyn Fn(crate::platform::FluidKey) -> Option<String>,
) {
    let members = |tag: &str| -> Option<Vec<String>> {
        let Some(key) = crate::platform::Identifier::parse(tag)
            .ok()
            .and_then(|t| tags.key(&t))
        else {
            return Some(Vec::new());
        };
        match tags.fluids(key.typed()) {
            crate::platform::TagMembers::Members(fluids) => {
                Some(fluids.into_iter().filter_map(name).collect())
            }
            crate::platform::TagMembers::Missing => Some(Vec::new()),
            _ => None,
        }
    };
    publish_fuels_with(&members);
}

/// The subsystem of Create: Diesel Generators.
pub struct Diesel;

impl crate::glue::subsystem::Subsystem for Diesel {
    fn register(
        &self,
        r: &mut dyn crate::platform::Registrar,
        _cx: &crate::platform::RegistrationContext,
    ) {
        oil::register(r);
        pumpjack::register(r);
        engines::register(r);
        render::register(r);
        tools::register(r);
        concrete::register(r);
        burner::register(r);
        canister::register(r);
        distillation::register(r);
        barrel::register(r);
    }

    /// The wrench on the pumpjack's well opens or shuts a side (D3).
    fn wrench_used(
        &self,
        lv: &mut crate::glue::server::ServerLevel<'_>,
        player: crate::platform::PlayerRef,
        pos: [i32; 3],
        block: create_engine::Block,
        clicked: create_engine::kinetics::Dir,
        _point: [f64; 3],
        sneaking: bool,
    ) -> bool {
        match block {
            create_engine::Block::CreatedieselgeneratorsPumpjackHole if !sneaking => {
                pumpjack::hole_wrenched(lv, pos, clicked)
            }
            create_engine::Block::CreatedieselgeneratorsDistillationTank => {
                distillation::wrenched(lv, player, pos, sneaking)
            }
            _ => false,
        }
    }

    /// A player breaking a canister (D3) keeps what it holds for its drop.
    fn break_block(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        event: &mut crate::platform::BreakBlockEvent<'_>,
    ) -> crate::platform::Flow {
        canister::break_block(host, event);
        crate::platform::Flow::Continue
    }

    /// A broken canister's item keeps its fluid and components (D3).
    fn block_drops(
        &self,
        _level: &dyn crate::platform::LevelHost,
        event: &mut crate::platform::BlockDropsEvent<'_>,
    ) -> crate::platform::Flow {
        canister::block_drops(event);
        crate::platform::Flow::Continue
    }

    fn world_opened(&self, host: &mut dyn crate::platform::ServerHost) {
        oil::world_opened(host);
    }

    fn world_closed(&self) {
        oil::world_closed();
    }

    fn chunk_load(
        &self,
        lv: &mut crate::glue::server::ServerLevel<'_>,
        chunk: [i32; 2],
        _data: &crate::platform::Compound,
    ) {
        oil::chunk_load(lv, chunk);
    }

    fn chunk_unload(&self, _dim: usize, chunk: [i32; 2]) {
        oil::chunk_unload(_dim, chunk);
    }

    fn speed_changed(
        &self,
        lv: &mut crate::glue::server::ServerLevel<'_>,
        pos: [i32; 3],
        speed: f32,
    ) {
        pumpjack::speed_changed(lv, pos, speed);
    }

    fn block_changed(
        &self,
        dim: usize,
        pos: [i32; 3],
        old: u32,
        new: u32,
        _: crate::platform::BlockUpdateFlags,
    ) {
        engines::block_changed(dim, pos, old, new);
    }

    fn neighbor_changed(&self, dim: usize, pos: [i32; 3], state: u32) {
        engines::neighbor_changed(dim, pos, state);
        burner::neighbor_changed(dim, pos, state);
        distillation::neighbor_changed(dim, pos, state);
    }

    /// The pumpjack crank's size (D2), the engines' sound (D1), the burner's valve and the
    /// tower's levels (D3).
    fn synced_keys(&self) -> &'static [&'static str] {
        &[
            pumpjack::CRANK_LARGE,
            engines::SOUND,
            burner::VIEW,
            distillation::VIEW,
            barrel::VIEW,
        ]
    }

    fn goggle_facts(
        &self,
        lv: &mut crate::glue::server::ServerLevel<'_>,
        _player: crate::platform::PlayerRef,
        pos: [i32; 3],
        block: create_engine::Block,
    ) -> Option<create_engine::goggles::Facts> {
        if block != create_engine::Block::CreatedieselgeneratorsCanister {
            return None;
        }
        crate::glue::world::with_world(|w| {
            let c = w.dims[lv.dim].diesel.canisters.get(&pos)?;
            Some(create_engine::goggles::Facts::Canister {
                contents: c.tank,
                capacity: c.capacity(),
            })
        })
        .flatten()
    }

    /// The goggles on a distillation tower (D3).
    fn goggle_tooltip(
        &self,
        host: &dyn crate::platform::ClientHost,
        pos: [i32; 3],
        block: create_engine::Block,
        lines: &mut Vec<Vec<(String, u32)>>,
    ) {
        if block == create_engine::Block::CreatedieselgeneratorsDistillationTank {
            distillation::goggle_tooltip(host, pos, lines);
        }
        if block == create_engine::Block::CreatedieselgeneratorsOilBarrel {
            barrel::goggle_tooltip(host, pos, lines);
        }
    }

    fn register_commands(
        &self,
        _host: &mut dyn crate::platform::ServerHost,
        commands: &mut Vec<crate::platform::Command>,
    ) {
        commands::register_commands(commands);
    }

    fn run_mod_command(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        call: &mut crate::glue::subsystem::CommandCall<'_>,
    ) -> crate::platform::Flow {
        commands::run_mod_command(host, call)
    }

    fn tags_updated(&self, cx: &dyn crate::platform::ReloadContext) {
        publish_fuels(cx.tags(), &|f| cx.fluid_key_id(f).map(str::to_owned));
        tools::read_recipes(cx);
        forget_burner_fuel();
        distillation::read_recipes(cx);
    }

    fn write_entities(&self, lv: &mut crate::glue::server::ServerLevel<'_>) {
        use crate::glue::persist;
        use create_engine::Block;
        if !persist::incremental() {
            return;
        }
        // Collect after all level ticks. The crank and its moving structure
        // must describe the same instant, including any mounted storage.
        let dim = lv.dim;
        let (burners, rigs) = crate::glue::world::with_world(|w| {
            let d = &w.dims[dim].diesel;
            let rigs = d
                .pumpjacks
                .iter()
                .filter_map(|(&pos, p)| p.rig.is_some().then_some(pos));
            (
                d.burners.keys().copied().collect::<Vec<_>>(),
                rigs.collect::<Vec<_>>(),
            )
        })
        .unwrap_or_default();
        for pos in burners {
            let mut fields = crate::platform::Compound::new();
            burner::live_fields(dim, pos, &mut fields);
            persist::patch(dim, pos, Block::CreatedieselgeneratorsBurner, fields);
        }
        for pos in rigs {
            let Some(mut fields) = crate::glue::contraptions::pumpjack_fields(lv, pos) else {
                persist::mark_pos_unsaved(dim, pos);
                continue;
            };
            let block = Block::CreatedieselgeneratorsPumpjackBearing;
            live_fields(dim, pos, block, &mut fields);
            persist::patch(dim, pos, block, fields);
        }
    }

    fn level_tick(&self, lv: &mut crate::glue::server::ServerLevel<'_>) {
        pumpjack::tick(lv);
        if FUELS_PENDING.load(std::sync::atomic::Ordering::Relaxed) {
            let host = &*lv.host;
            publish_fuels(host.tags(), &|f| {
                use crate::glue::names::Named as _;
                Some(f.name(host)).filter(|n| !n.is_empty())
            });
            forget_burner_fuel();
        }
        engines::level_tick(lv);
        concrete::level_tick(lv);
        spray::level_tick(lv);
        burner::level_tick(lv);
        distillation::level_tick(lv);
        barrel::level_tick(lv);
    }

    fn client_tick(&self, host: &mut dyn crate::platform::ClientHost) {
        engines::client_tick(host);
        pumpjack_audio::tick(host);
        spray::client_tick(host);
        burner::client_tick(host);
        distillation::client_tick(host);
    }

    fn client_reset(&self) {
        engines::client_reset();
        pumpjack_audio::reset();
        render::reset();
        pumpjack_draw::client_reset();
        spray::client_reset();
        burner::client_reset();
        distillation::client_reset();
    }

    /// The pumpjack's arm and crank (D2) or an engine (D1) is drawn moving.
    fn animated(
        &self,
        block: create_engine::Block,
        pos: [i32; 3],
        entity: crate::platform::BlockEntityDataView<'_>,
    ) -> bool {
        pumpjack_draw::animated(block)
            || render::animated(block, entity)
            || burner::animated(block, entity)
            || distillation::animated(block, pos, entity)
    }

    fn standalone_models(&self, models: &mut Vec<String>) {
        render::standalone_models(models);
        pumpjack_draw::standalone_models(models);
        burner::standalone_models(models);
        distillation::standalone_models(models);
    }

    fn models_baked(&self, host: &mut dyn crate::platform::ClientHost) {
        render::models_baked(&*host);
        pumpjack_draw::models_baked(&*host);
        burner::models_baked(&*host);
        distillation::models_baked(&*host);
    }

    /// D6: each server tick of a sprayer's or hammer's use.
    fn use_item_tick(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        event: &mut crate::platform::LivingEntityUseItemTickEvent<'_>,
    ) {
        tools::use_item_tick(host, event);
    }

    /// D6: a hammer's use ran its time.
    fn use_item_finished(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        event: &mut crate::platform::LivingEntityUseItemFinishEvent<'_>,
    ) {
        tools::use_item_finished(host, event);
    }

    /// D6: an explosion sets off a burning fluid near it (`GameEvents.onExplosion`).
    fn explosion_detonated(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        event: &mut crate::platform::ExplosionDetonateEvent<'_>,
    ) {
        spray::explosion_detonated(host, event);
    }

    /// D6: a cement source with air below falls.
    fn fluid_tick(
        &self,
        level: &dyn crate::platform::LevelHost,
        event: &mut crate::platform::FluidTickEvent<'_>,
    ) {
        concrete::fluid_tick(level, event);
    }

    /// D6: the sprayer's shot.
    fn entity_renderers(&self, renderers: &mut dyn crate::platform::EntityRenderers) {
        spray::entity_renderers(renderers);
    }

    /// D6: the sprayer's cog, the lighter's lid and the hammer's beat.
    fn special_model_renderers(&self, renderers: &mut dyn crate::platform::SpecialModelRenderers) {
        tools_draw::register(renderers);
    }
}

/// The side of the machine `block` pipes connect to (`processing::fluids` `Cell::Port`): none
/// before its front (D1 the engine's, D2 the pumpjack's, D3 the tower's, burner's and
/// canister's), so pipes pass it by as before.
pub(crate) fn port(
    block: create_engine::Block,
    info: &create_engine::parts::StateInfo,
) -> Option<create_engine::kinetics::Dir> {
    match Machine::of(block) {
        Some(Machine::Engine) => engines::port(block, info),
        _ => None,
    }
}

/// What the machine `block` is to pipes: an engine's tank on its port side or sides (D1,
/// `engines::cell`); the pumpjack's well from its open horizontal sides (`sides`: the state's
/// `north`..`down` properties that are true, `Dir::bit`); the burner from all but its top; the
/// tower, the canister and the oil barrel from every side (D3); the others by [`port`].
pub(crate) fn cell(
    block: create_engine::Block,
    info: &create_engine::parts::StateInfo,
    sides: u8,
) -> Option<create_engine::fluids::Cell> {
    use create_engine::kinetics::Dir;
    match block {
        create_engine::Block::CreatedieselgeneratorsPumpjackHole => {
            let horizontal = Dir::ALL
                .into_iter()
                .filter(|d| d.axis() != create_engine::kinetics::Axis::Y)
                .fold(0, |m, d| m | d.bit());
            Some(create_engine::fluids::Cell::Ports(sides & horizontal))
        }
        create_engine::Block::CreatedieselgeneratorsBurner => Some(burner::cell()),
        // The tower's levels, the canister and the oil barrel: their tank from every side
        // (their `FluidHandler.BLOCK` takes no side).
        create_engine::Block::CreatedieselgeneratorsDistillationTank
        | create_engine::Block::CreatedieselgeneratorsCanister
        | create_engine::Block::CreatedieselgeneratorsOilBarrel => {
            Some(create_engine::fluids::Cell::Tank)
        }
        b if Machine::of(b) == Some(Machine::Engine) => engines::cell(b, info),
        _ => port(block, info).map(create_engine::fluids::Cell::Port),
    }
}

/// The block entity fields the machine `block` saves (`Subsystem::saved_keys`): none yet.
pub(crate) fn saved_keys(block: create_engine::Block) -> &'static [&'static str] {
    match block {
        create_engine::Block::CreatedieselgeneratorsPumpjackHole => pumpjack::WELL_KEYS,
        create_engine::Block::CreatedieselgeneratorsPumpjackBearing => pumpjack::BEARING_KEYS,
        create_engine::Block::CreatedieselgeneratorsPumpjackCrank => pumpjack::CRANK_KEYS,
        create_engine::Block::CreatedieselgeneratorsBurner => burner::KEYS,
        create_engine::Block::CreatedieselgeneratorsCanister => canister::KEYS,
        create_engine::Block::CreatedieselgeneratorsDistillationTank => distillation::KEYS,
        create_engine::Block::CreatedieselgeneratorsOilBarrel => barrel::KEYS,
        b if Machine::of(b) == Some(Machine::Engine) => engines::saved_keys(b),
        _ => &[],
    }
}

/// Writes the live fields of the machine at `pos` (`persist::live_fields`): none yet.
pub(crate) fn live_fields(
    dim: usize,
    pos: [i32; 3],
    block: create_engine::Block,
    fields: &mut crate::platform::Compound,
) {
    if Machine::of(block) == Some(Machine::Engine) {
        engines::live_fields(dim, pos, fields);
    }
    if Machine::of(block) == Some(Machine::Burner) {
        burner::live_fields(dim, pos, fields);
    }
    if block == create_engine::Block::CreatedieselgeneratorsCanister {
        canister::live_fields(dim, pos, fields);
    }
    if block == create_engine::Block::CreatedieselgeneratorsDistillationTank {
        distillation::live_fields(dim, pos, fields);
    }
    if block == create_engine::Block::CreatedieselgeneratorsOilBarrel {
        barrel::live_fields(dim, pos, fields);
    }
    if Machine::of(block) == Some(Machine::Pumpjack) {
        crate::glue::world::with_world(|w| {
            let p = w.dims[dim].diesel.pumpjacks.get(&pos)?;
            let held = w.committed_fluid(
                dim,
                create_engine::journal::Store::Diesel(Machine::Pumpjack),
                pos,
                p.tank,
            );
            pumpjack::write(p, held, block, fields);
            Some(())
        });
    }
}

/// Writes the machines of column `chunk` into its save (`persist::save_entities`): none yet.
pub(crate) fn save_entities(
    dim: usize,
    chunk: [i32; 2],
    out: &mut crate::glue::entity_data::Entities,
) {
    engines::save_entities(dim, chunk, out);
    burner::save_entities(dim, chunk, out);
    canister::save_entities(dim, chunk, out);
    distillation::save_entities(dim, chunk, out);
    barrel::save_entities(dim, chunk, out);
    crate::glue::world::with_world(|w| {
        for (p, j) in w.dims[dim].diesel.pumpjacks.iter() {
            if [p[0] >> 4, p[2] >> 4] != chunk {
                continue;
            }
            let Some(block) = j.block() else { continue };
            let held = w.committed_fluid(
                dim,
                create_engine::journal::Store::Diesel(Machine::Pumpjack),
                *p,
                j.tank,
            );
            pumpjack::write(j, held, block, out.entry(*p).or_default());
        }
    });
}

/// Reads a machine's saved fields (`persist::load_entity`): none yet.
pub(crate) fn load_entity(
    dim: usize,
    pos: [i32; 3],
    block: create_engine::Block,
    tag: &crate::platform::Compound,
) {
    if Machine::of(block) == Some(Machine::Engine) {
        engines::load_entity(dim, pos, block, tag);
    }
    if Machine::of(block) == Some(Machine::Burner) {
        burner::load_entity(dim, pos, tag);
    }
    if block == create_engine::Block::CreatedieselgeneratorsCanister {
        canister::load_entity(dim, pos, tag);
    }
    if block == create_engine::Block::CreatedieselgeneratorsDistillationTank {
        distillation::load_entity(dim, pos, tag);
    }
    if block == create_engine::Block::CreatedieselgeneratorsOilBarrel {
        barrel::load_entity(dim, pos, tag);
    }
    if Machine::of(block) == Some(Machine::Pumpjack) {
        crate::glue::world::with_world(|w| {
            let p = w.dims[dim]
                .diesel
                .pumpjacks
                .entry(pos)
                .or_insert_with(|| create_engine::diesel::pumpjack::Pumpjack::of(block));
            pumpjack::read(p, block, tag);
        });
        pumpjack::crank_loaded(dim, pos, block);
    }
}

/// New fuels: every burner looks its fuel up again (D3).
fn forget_burner_fuel() {
    crate::glue::world::with_world(|w| {
        for d in w.dims.iter_mut() {
            for b in d.diesel.burners.values_mut() {
                b.forget_fuel();
            }
        }
    });
}

/// The turn in the level's walk of the machine at `pos` (`EntityTurn::Diesel`), when the engine
/// found it something to do: none do before their fronts.
pub(crate) fn turn(lv: &mut crate::glue::server::ServerLevel<'_>, pos: [i32; 3], machine: Machine) {
    match machine {
        Machine::Engine => engines::turn(lv, pos),
        Machine::Pumpjack => pumpjack::turn(lv, pos),
        Machine::Distillation => distillation::turn(lv, pos),
        Machine::Burner => burner::turn(lv, pos),
        Machine::Canister => canister::turn(lv, pos),
        Machine::Barrel => barrel::turn(lv, pos),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Every recipe file under `dir`, with its path.
    fn recipes(dir: &Path, out: &mut Vec<(String, crate::platform::serde_json::Value)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                recipes(&path, out);
            } else if path.extension().is_some_and(|e| e == "json") {
                let text = std::fs::read_to_string(&path).unwrap();
                let json = crate::platform::serde_json::from_str(&text)
                    .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                out.push((path.display().to_string(), json));
            }
        }
    }

    #[test]
    fn every_addon_recipe_type_in_the_data_has_its_serializer() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("data/createdieselgenerators/recipe");
        let mut all = Vec::new();
        recipes(&dir, &mut all);
        let ours: Vec<_> = all
            .iter()
            .filter_map(|(path, json)| {
                let kind = json["type"].as_str()?;
                kind.starts_with("createdieselgenerators:")
                    .then_some((path.as_str(), kind))
            })
            .collect();
        for (path, kind) in &ours {
            assert!(
                SERIALIZERS.contains(kind),
                "{path}: {kind} has no serializer: the game would refuse to load"
            );
        }
        // Six recipes: distillation of crude oil (plain and superheated) and four hammerings.
        assert_eq!(ours.len(), 6, "{ours:?}");
        for kind in SERIALIZERS {
            assert!(ours.iter().any(|(_, k)| *k == kind), "no recipe of {kind}");
        }
    }

    const DIESEL: &str = r##"{"fluid":"#c:diesel","normal":{"speed":96.0,"strength":6144.0,"burn_rate":0.05},"modular":{"speed":96.0,"strength":8192.0,"burn_rate":0.05},"huge":{"speed":224.0,"strength":16384.0,"burn_rate":0.05},"sound_pitch":0.9,"burner_multiplier":0.6}"##;

    fn json(text: &str) -> Value {
        crate::platform::serde_json::from_str(text).unwrap()
    }

    #[test]
    fn a_fuel_file_reads_as_the_codec_reads_it() {
        let (fuel, fluids) = parse_fuel("createdieselgenerators:diesel", &json(DIESEL)).unwrap();
        assert_eq!(fluids, FuelFluids::Tag("c:diesel".into()));
        assert_eq!(fuel.id, "createdieselgenerators:diesel");
        assert_eq!(
            (
                fuel.normal.speed,
                fuel.normal.strength,
                fuel.normal.burn_rate
            ),
            (96.0, 6144.0, 0.05)
        );
        assert_eq!(fuel.modular.strength, 8192.0);
        assert_eq!(fuel.huge.speed, 224.0);
        assert_eq!((fuel.sound_pitch, fuel.burner_multiplier), (0.9, 0.6));
        // Without the two optional fields: 1 each.
        let mut bare = json(DIESEL);
        bare.as_object_mut().unwrap().remove("sound_pitch");
        bare.as_object_mut().unwrap().remove("burner_multiplier");
        let (fuel, _) = parse_fuel("a:b", &bare).unwrap();
        assert_eq!((fuel.sound_pitch, fuel.burner_multiplier), (1.0, 1.0));
        // One fluid, or a list.
        let mut one = json(DIESEL);
        one["fluid"] = Value::from("minecraft:lava");
        assert_eq!(
            parse_fuel("a:b", &one).unwrap().1,
            FuelFluids::Ids(vec!["minecraft:lava".into()])
        );
        one["fluid"] = Value::from(vec!["a:x", "a:y"]);
        assert_eq!(
            parse_fuel("a:b", &one).unwrap().1,
            FuelFluids::Ids(vec!["a:x".into(), "a:y".into()])
        );
    }

    #[test]
    fn a_fuel_file_missing_a_field_is_left_out() {
        let mut no_huge = json(DIESEL);
        no_huge.as_object_mut().unwrap().remove("huge");
        assert!(parse_fuel("a:b", &no_huge).is_err());
        let mut no_burn = json(DIESEL);
        no_burn["normal"]
            .as_object_mut()
            .unwrap()
            .remove("burn_rate");
        assert!(parse_fuel("a:b", &no_burn).is_err());
        let mut no_fluid = json(DIESEL);
        no_fluid.as_object_mut().unwrap().remove("fluid");
        assert!(parse_fuel("a:b", &no_fluid).is_err());
        // In a registry: the bad file goes, the good one stays.
        let files = vec![
            ("a:bad".to_owned(), "not json".to_owned()),
            ("a:good".to_owned(), DIESEL.to_owned()),
        ];
        let fuels = read_fuels(&files, &|_| Some(vec!["m:diesel".into()])).unwrap();
        assert_eq!(fuels.len(), 1);
        assert_eq!(fuels.of("m:diesel").id, "a:good");
    }

    #[test]
    fn the_fuels_wait_for_a_tag_the_game_has_not_bound() {
        let files = vec![("a:good".to_owned(), DIESEL.to_owned())];
        assert_eq!(read_fuels(&files, &|_| None), None);
    }

    /// The jar's five fuel files, as the generator copied them, all read.
    #[test]
    fn the_mod_s_fuel_files_all_read() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data/createdieselgenerators/createdieselgenerators/fuel_type");
        let mut files = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
            files.push((
                format!("createdieselgenerators:{stem}"),
                std::fs::read_to_string(&path).unwrap(),
            ));
        }
        files.sort();
        let fuels = read_fuels(&files, &|tag| Some(vec![format!("{tag}-member")])).unwrap();
        assert_eq!(fuels.len(), 5);
        let diesel = fuels.of("c:diesel-member");
        assert_eq!(
            (diesel.id.as_str(), diesel.huge.speed),
            ("createdieselgenerators:diesel", 224.0)
        );
        assert!(fuels.of("c:plantoil-member").flammable());
    }

    /// The members of fluid tag `tag` as the mod's data defines them (`data/<ns>/tags/fluid`).
    fn data_tag(tag: &str) -> Option<Vec<String>> {
        let (ns, path) = tag.split_once(':')?;
        let file =
            Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("data/{ns}/tags/fluid/{path}.json"));
        let Ok(text) = std::fs::read_to_string(file) else {
            // A tag nothing defines is empty, as `TagMembers::Missing`.
            return Some(Vec::new());
        };
        let json = json(&text);
        Some(
            json["values"]
                .as_array()?
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect(),
        )
    }

    /// A data reload as the game runs it: the listener's apply keeps the jar's fuel files, then
    /// `tags_updated` resolves their tags; diesel is a fuel through `#c:diesel`, its source and
    /// flowing fluid alike.
    #[test]
    fn after_a_data_reload_the_fuels_know_diesel_through_its_tag() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data/createdieselgenerators/createdieselgenerators/fuel_type");
        let mut files = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
            files.push((
                format!("createdieselgenerators:{stem}"),
                std::fs::read_to_string(&path).unwrap(),
            ));
        }
        files.sort();
        assert!(
            files.iter().any(|(_, text)| text.contains("\"#c:diesel\"")),
            "the diesel fuel names its fluid by the tag"
        );
        keep_fuel_files(files);
        publish_fuels_with(&data_tag);
        let fuels = create_engine::diesel::fuel::fuels();
        for id in [
            "createdieselgenerators:diesel",
            "createdieselgenerators:flowing_diesel",
        ] {
            let fuel = fuels.of(id);
            assert_eq!(fuel.id, "createdieselgenerators:diesel", "{id}");
            assert!(fuel.flammable());
            assert_eq!(fuel.huge.speed, 224.0);
        }
        assert!(!FUELS_PENDING.load(std::sync::atomic::Ordering::Relaxed));
        // Water is no fuel.
        assert!(!fuels.of("minecraft:water").flammable());
    }
}
