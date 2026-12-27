# Architecture

Create as a native Rust mod on the mod SDK (`mod_api`). Paths are under `create/` unless noted.

## Layout

| Path | What it is |
|---|---|
| `sunrise-mod.toml` | Identity, the pinned Sunrise build, Create's jar (`[[jar]]`, by SHA-512). |
| `src/lib.rs` | The one `impl Hooks`. Each hook hands off to every subsystem; every Create block carries the `CreateBlock` part. |
| `src/engine/` | `create-engine`: Create's rules as plain Rust, no game types, unit-tested. |
| `src/platform.rs` | The one place the glue reaches `mod_api`; a plain re-export. Glue files name `crate::platform::...`. |
| `src/glue/` | Game glue on `mod_api`, one module per subsystem. |
| `data/`, `assets/` | Generated block, item and fluid declarations and partial-model block states. |
| `../tools/create-data/` | `compile`: Create's MIT data → `data/`, `assets/`, `src/engine/src/generated.rs`. `registry`: the jar's MIT data, and references to its assets by id. |

## Engine and glue

- **Engine** (`create_engine`): Create's behaviour, ported from its Java (kinetic networks, belts, recipes, fluids,
  contraptions, trains, schedules...). Blocks are engine ids (`create_engine::Block`); one `CreateWorld` holds each
  level's state. No `mod_api`, so everything is testable with `cargo test -p create-engine`.
- **Glue**: reads the world through `mod_api`, calls the engine, writes the result back (block states, block
  entity data, sounds, particles, draws). Rules never live in the glue.

Core glue modules:

| Module | Job |
|---|---|
| `glue/subsystem.rs` | `trait Subsystem`: every moment a subsystem can take part in, defaulting to nothing. |
| `glue/mod.rs` | `SUBSYSTEMS`, in level-tick order (also the order shared moments ask them in). |
| `glue/states.rs` | Create's block states ↔ engine ids; block keys (`states::key(Block)`). |
| `glue/world.rs` | The engine's `CreateWorld` (`with_world`) and level indices. |
| `glue/server.rs` | `ServerLevel`: a server level in engine terms (blocks as engine ids, redstone, set/destroy). |
| `glue/persist.rs` | Per-column saved data that belongs to no block entity (superglue...), in one chunk attachment. |
| `glue/trains/railway_data.rs` | The railway (trains, track, signals, stations, curves), in one attachment on the overworld that loads with the world and ticks whether or not its columns are loaded. |
| `glue/entity_data.rs` | Create's block entity fields (`write`/`read`) through `saveAdditional` and `loadAdditional`. |
| `glue/net.rs` | One payload, `create:net`, with named channels; an outbox for backpressure. |
| `glue/kinetics.rs` | The `create:kinetic` block entity type, the network solve, speeds to clients, part drawing. |

## Subsystems

Each module under `glue/` is a subsystem: kinetics and transmission, blocks, redstone, display, contraptions
(bearings, pistons, gantries, lifts, seats, controllers, drawing), processing, fluids, trains and carts,
interaction (value boxes, cranks), logistics (belts, funnels, chutes, tunnels, arms), gauges, sources (stress,
ambience), packages, stock, schematics, decor, copycats, items and equipment, advancements.

## Data flow

1. **Registration.** `lib.rs` registers states, the `CreateBlock` part on every block, the network channels, then
   each subsystem's parts, block entity types and commands.
2. **Changes.** Each subsystem hears block changes (`block_changed`), the kinetic world first.
3. **Level tick.** `SUBSYSTEMS` run in order: inputs (redstone, cranks), machines, fluids, trains, logistics, then
   the kinetic solve, then what reads its result (gauges, comparators). Within logistics,
   depots, belt controllers, tanks, valves, spouts, item drains and pumps share the level registration order:
   each transfer and processing callback is applied before visiting the next entity.
   Depots dispatch received items before held items, retaining the callback's lock. New belt chains attach kinetics before their inventory tick.
   The drills and saws break at their own turns in that same order, each with its kinetic base tick first.
4. **Clients.** The server writes what clients draw into block entity data (synced keys) or sends it on
   `create:net`; client hooks and block entity parts draw it.
5. **Saving.** After all subsystem ticks, `write_entities` publishes live entity state (including
   mutations made by later subsystems) into its attachments, whose codecs encode it when the holder
   is saved (a cart's contraption, `glue/trains/carts.rs`). Then each changed column is
   published: every subsystem writes its block entities' fields (`save_entities`, Create's `write`),
   which `saveAdditional` gives each entity and a changed one is marked for its chunk's save, and
   what belongs to no block entity goes into the column's attachment (`chunk_data_save`). A block
   entity's loaded data reaches every subsystem's `load_entity` (Create's `read`) once its column's
   attachment is read (`chunk_load`, which also reads what older versions kept there for block
   entities). Accepted value settings and handle interactions run the same publication and column
   flush immediately, without advancing simulation. What Create keeps as the overworld's `SavedData` (the railway,
   the logistics networks) is written, when it changed, as the server starts a world save (`world_save_start`).

## Addons

Create addons the port carries (Create Ore Excavation first, Create Diesel Generators next) live inside this mod,
each in its own namespace, because Create has no API another mod could build kinetic blocks on:

- `tools/create-data/addons/<namespace>.json` describes one: its MIT source commit, its jar on Modrinth (by
  SHA-512), the blocks and items ported now (each with its declaration and a `why` naming the registration it
  follows) and those that wait (`pending`). It is the port's decision, like `blocks.rs` for Create.
- `create/sunrise-mod.toml` (and Kubache's `game/create-builtin.toml`, which the game stages) claims the namespace
  (`namespaces`) and layers the addon's jar after Create's (a second `[[jar]]`, `data = false`): its models,
  textures and language files come from the player's copy; its data does not, since 1.21.1's would not load.
- `create-data addons --out <repository>` writes the engine's table (`generated.rs`: Create's blocks, then each
  addon's, from `tools/create-data/src/create_blocks.json`, which `compile` keeps, and the descriptions) and the
  addon's declarations (`data/<namespace>/sunrise/`). With `--jar <namespace>=<jar>` it also converts the jar's data
  to 26.3 (`data/<namespace>/`: recipes, loot tables, tags, its `minecraft:` recipes moved into its namespace;
  its additions to vanilla's tags stay in `data/minecraft/tags/`; what names a block or item not ported yet is left
  out) and
  writes the item definitions (`assets/<namespace>/items/`). It downloads nothing. `--check` says whether the
  committed files are current.
- The engine names an addon's block `Block::<Namespace><Name>` (`Block::CreateoreexcavationDrillingMachine`).
  `Block::id()` is the full id; `Block::from_id` reads one; `Block::from_name` is Create's namespace only.
  Glue and engine never build an id as `create:{name}` from a `Block`, nor strip `create:` to find one.

To add an addon:

1. Write `tools/create-data/addons/<namespace>.json` (the file is named after `namespace`): `source` (repository,
   commit, Java roots), `jar` (Modrinth `project`, `version`, `version_id`, `file`, a `url` ending in `/<file>`, the
   128-digit `sha512`), `creative_tab`, then `blocks` and `items`, each with a `why` and a `declaration` naming a
   `template` (`"entity": true`, `impact` and `capacity` on blocks as the engine needs them), and `pending`: what
   waits and why. A name may be in one list only. `create-data` tests refuse a description that breaks these.
   Optional: `fluids` (world fluids with buckets; each `declaration` is its `data/<namespace>/sunrise/fluid/` file,
   and the fluid, its `flowing_` form and its `_bucket` are the addon's ids), `copy` (folders of the jar's
   `data/<namespace>/` kept as they are, such as a registry of the addon's own), `recipe_types` (the addon's own
   recipe types the port carries; a recipe of another one waits), `overrides` (a converted file's top-level keys
   replaced, each with a `why`: the owner's numbers against the jar's), `creative_tab.title` and
   `creative_tab.items` (the tab's key when it is not Registrate's, and its order). Additions to tags outside the
   addon's namespace (`data/minecraft/tags/`, `data/c/tags/`) are merged across addons, by namespace; additions to
   Create's own tags are left out, since Create's jar layers those files and a file here would replace them.
2. In `create/sunrise-mod.toml` and Kubache's `game/create-builtin.toml`, add the namespace to `namespaces` and a
   `[[jar]]` with the same version and SHA-512 (a test compares them) and `data = false`.
3. Add the addon's licence notice to `THIRD_PARTY_NOTICES.md`; `create/NOTICE.md` is a byte copy of it.
4. Put the pinned jar in the cache and run `create-data addons --out <repository> --jar <namespace>=<jar>`; check
   with `--check`. A jar with another SHA-512 is refused.
5. Commit the description, the manifest, the notices and what the generator wrote (`generated.rs`,
   `data/<namespace>/`, `assets/<namespace>/items/`), never the jar or the addon's own assets.
6. Port its rules as for any block (`Block::<Namespace><Name>`).

## Adding a block

1. Make sure `tools/create-data compile` (an addon's: `addons`) declares it (`tools/create-data/src/blocks.rs` picks the vanilla
   template whose properties and shapes it needs); regenerate, never edit `data/`, `assets/` or `generated.rs`.
2. Put the rules in the engine, with tests.
3. In the subsystem's glue: handle its moments (`Subsystem` methods, or a `BlockPart` / `ItemPart` /
   `BlockEntityPart` on its own block or item), call the engine, write back.
4. If the API can't do part of it, leave that part out, say so in the module doc and add an entry to
   [API_GAPS.md](../API_GAPS.md). No stubs, shims or game internals.

## Rules

- Glue uses only `mod_api` and `create_engine`; no game internals or `[[native.mixin]]`. It reaches `mod_api`
  through `src/platform.rs`, never by name (a test checks). The engine uses pinned `flate2` for schematic DEFLATE
  and CRC.
- Hot paths (block changes, ticks, per-block parts) return early for anything not Create's and allocate nothing
  when nothing changed.
- Per-object helpers go on the handle they act on, in the subsystem's own module.
- A new hook: add a method to `Subsystem` and its one call in `lib.rs`.

## Create default states

`tools/create-data/src/default_states.json` records all 643 registered Create blocks' default
properties, measured from Create 6.0.11 running on Minecraft 1.21.1 / NeoForge 21.1.219.
It contains runtime observations, not extracted implementation data or assets. `compile` uses
these defaults for properties declared by the block itself, independently of domain ordering.
Inherited properties keep main's existing `TEMPLATE_PROPERTIES` table and handling. No new
template facts are included. Proposed own properties absent from Create's runtime are excluded.
A missing declared default or a value outside its declared domain fails compilation.

To refresh it: start [create-fuzz](https://github.com/OlaHulleberg/create-fuzz)'s server (`./run.sh server`), which
writes `work/default-states.json` (each Create block's `defaultBlockState()`, property and value names as serialized),
copy that file here, then regenerate with `create-data compile`.

## Copper-sound blocks

`tools/create-data/src/copper_sounds.json` lists the blocks whose base sound type is `SoundType.COPPER`, which a copper
roof joins at its own height (`RoofBlockCTBehaviour.connects`). It is a runtime observation through the mod API
(`BlockStates::sound`: every event `minecraft:block.copper.*`), not extracted implementation data. `registry` reads
vanilla's ids from it and takes Create's from the port's declarations (a block's `sounds`, or else its `template`,
among those ids); a test checks that both halves equal the file. To refresh it: in a world with the mod, run
`/create_debug copper_sounds` as an operator, copy `sunrise-mod-data/create/copper_sounds.json` from the instance
here, then regenerate with `create-data registry`.

`pending_template_decisions.json` lists 975 runtime block/property pairs neither declared nor
covered by main's partial template table, and nine inherited defaults differing from that
table's known defaults. Each has a one-line reason and awaits the owner's decision about
template data. The first list covers 263 blocks and includes the previously identified 61
modelling omissions; the partial table cannot resolve the remaining entries. The second
covers nine blocks. Neither list causes new defaults to be emitted or changes main's
inherited-property handling. Exact-list tests prevent either list from drifting silently.

Every emitted default key must exist among the declared properties or main's table.
Shape references must also be known there or explicitly tracked as unresolved Create runtime
properties. Constant spout, turntable and frogport shapes need no property selector, matching
those blocks' Java `getShape` methods. No vanilla report extract is committed on this branch.
