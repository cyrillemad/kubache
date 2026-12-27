# From block event to factory tick

The game entry point loads the staged manifest, then registers Create hooks through Sunrise. Engine changes and the gameplay code exercising them share a commit. Keep the mod boundary explicit.

1. [Host entry](../game/src/main.rs) binds Create to the game.
2. [Hooks](../mods/create-sunrise/create/src/lib.rs) dispatch world events.
3. [Subsystem order](../mods/create-sunrise/create/src/glue/mod.rs) determines when networks, processors, logistics and trains see each other.
4. [Rules](../mods/create-sunrise/create/src/engine/src) hold deterministic mechanics. [Factory storage](../mods/create-sunrise/create/src/factory) contains dense line storage and journals.

Use the [simulation design notes](create-port/sim-pipeline.md) and [multicore notes](multicore.md) as historical context. They may refer to other internal documents. For benchmarks report workload, tick percentiles, active machine count, CPU, commit and build profile. Compare equal worlds and equal profiles.

The base wrapper disables the `kubache` extension feature. Its conditional hooks still live in Create. The extensions profile supplies their data and registers climate and optional title UI. Diesel and Ore Excavation are currently in the shared Create package. Changes to their namespaces and pins must be coordinated with staging.

The root, core and distribution have independent Cargo workspaces. The legacy upstream README and automation inside core describe upstream development. Do not use upstream release services for this fork.
