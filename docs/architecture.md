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
