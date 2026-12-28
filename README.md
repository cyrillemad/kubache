# Kubache

**Native Create simulation on a Minecraft-compatible Rust engine.**

Kubache brings the engine and Create into one source tree so a change to the tick scheduler, the transport simulation and the benchmark that measures them can land together. The engineering goal is to keep large factories running while reducing work on idle machines. Performance claims require a reproducible comparison.

[Architecture](docs/architecture.md) · [Contributing](CONTRIBUTING.md) · [Source origins](PROVENANCE.md) · [Licenses](LICENSE.md)

## What's here

| Path | Start here for |
| --- | --- |
| [core](core) | World, client, dedicated server, renderer, mod API and resource preparation |
| [Create engine](mods/create-sunrise/create/src/engine) | Industrial rules and unit tests |
| [Create glue](mods/create-sunrise/create/src/glue) | World events, machinery and rendering |
| [game](game) | Base executable and the external resource manifest |
| [tools](tools) | Staging, measurement and development commands |
| [distribution](distribution) | Launcher, gateway, reports, publishing and update format |

## Developer preview

This is a source snapshot. It has no production update channel or bundled game files. The base profile stages Create alone. Diesel Generators and Ore Excavation are part of the extensions profile. Their engine code and source data remain vendored here. No private server checkout is needed. The official gameplay profile adds climate, UI and other extensions outside this tree.

### Check the checkout

Use a short checkout path on Windows. Install Rust stable with edition 2024 support, Python 3.11+ and the native dependencies listed in [the engine guide](core/README.md). Run from the repository root. No Git submodule initialization is needed.

```sh
python tools/check_source.py
cargo test --locked --manifest-path mods/create-sunrise/create/src/engine/Cargo.toml
```

### Prepare the game

Use [Sunrise's resource instructions](core/README.md) with your own Java Edition 26.3 installation, a matching server JAR and JDK 25. Set the preparation output to `.local/resources` at this repository's root. Obtain the pinned Create JAR for the base profile or the four pinned JARs for a composed extensions profile. Put the files in `.local/home/jars`. The [manifest](game/create-builtin.toml) specifies version and SHA-512 for each. Name each file after its digest with a `.jar` suffix. The verifier below reports missing files and never downloads anything.

```sh
python tools/check_inputs.py
python tools/setup_dev.py
cargo build --locked --profile fast -p kubache
python tools/stage_create.py --exe-dir core/target/fast
```

For a local game use the built executable with `--home .local/home --resources .local/resources`. Keep separate profiles and saves. The operator launcher under `distribution/` expects a configured service and is unnecessary for this path. This preview has no confirmed platform support matrix yet.

## Project status

1. Validate clean builds and local play on Windows and Linux.
2. Make the two extensions independently selectable and split their generated source tables.
3. Publish benchmark fixtures and before/after results with workload, CPU and build profile.
4. Verify asset provenance and release notices before distributing binaries.

Based on [Sunrise](https://github.com/sunrise-org/sunrise) and [Create](https://github.com/Creators-of-Create/Create). This is an independent fork. Kubache is an unofficial Minecraft-compatible project, unaffiliated with Mojang or Microsoft. The engine is source-available under the terms in [core/LICENSE](core/LICENSE).
