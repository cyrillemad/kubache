# From block event to factory tick

The game entry point loads the staged manifest, then registers Create hooks through Sunrise. Engine changes and the gameplay code exercising them share a commit. Keep the mod boundary explicit.

1. [Host entry](../game/src/main.rs) binds Create to the game.
2. [Hooks](../mods/create-sunrise/create/src/lib.rs) dispatch world events.
3. [Subsystem order](../mods/create-sunrise/create/src/glue/mod.rs) determines when networks, processors, logistics and trains see each other.
4. [Rules](../mods/create-sunrise/create/src/engine/src) hold deterministic mechanics. [Factory storage](../mods/create-sunrise/create/src/factory) contains dense line storage and journals.

Use the [simulation design notes](create-port/sim-pipeline.md) and [multicore notes](multicore.md) as historical context. They may refer to other internal documents. For benchmarks report workload, tick percentiles, active machine count, CPU, commit and build profile. Compare equal worlds and equal profiles.

The base wrapper disables the `kubache` extension feature. Its conditional hooks still live in Create. The extensions profile supplies their data and registers climate and optional title UI. The base wrapper disables the `addons` feature and stages only Create. The extensions wrapper enables Diesel and Ore Excavation together with their data and external pins. The static engine table still includes all three namespaces. Registration selects the Create prefix for the base game, preserving its indices. Do not mix the two profiles in one save or reuse the staged output across profiles.

The root, core and distribution have independent Cargo workspaces. The legacy upstream README and automation inside core describe upstream development. Do not use upstream release services for this fork.

## World settings

A fresh instance allows TNT, elytra, fire spread (subject to game rules) and blast damage.
Create placement limits start disabled. Settings in `sunrise-mod-data/create/placement_bans.toml`
and `limits.cfg` persist across updates. Existing placement lists without world options keep
fire spread and blast damage off. An unreadable or malformed placement file activates protective
rules for that session. Inspect the warning and repair the file before reopening the world.

## Native tags and network identity

A native tag file with `sunrise:adapt_jar` names a passive JAR in the same mod.
The loader accepts the adaptation only when every original string ID appears in
the same order as an optional entry. It retains other packages' contributions
and the base game entries. Recheck these four files when updating Create.
Early registry passes cannot see every native ID. At server data load and after
reload, verify both tea fluids, all four contraption types and both Create
enchantments in the enchanting and non-treasure tags.

World generation resolves nested fluid tags before projecting them onto fluids
with block states. Item lookups include native general entities. Both peers
append their entity IDs after existing protocol IDs in sorted order. Use the
same engine revision and content on both sides when testing multiplayer.
