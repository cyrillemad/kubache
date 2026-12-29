<h1 align="center">
  <img src="docs/media/kubache-banner.png" width="100%" alt="Kubache">
</h1>

<p align="center"><strong>Factory must grow</strong></p>

<p align="center">
  <a href="https://t.me/kubache_app"><img src="https://img.shields.io/badge/Telegram-26A5E4?style=for-the-badge&amp;logo=telegram&amp;logoColor=white" alt="Telegram"></a>
  <a href="https://discord.gg/CaGkWHPpbw"><img src="https://img.shields.io/badge/Discord-5865F2?style=for-the-badge&amp;logo=discord&amp;logoColor=white" alt="Discord"></a>
</p>

<p align="center">
  <a href="https://github.com/cyrillemad/kubache/actions/workflows/build.yml"><img src="https://github.com/cyrillemad/kubache/actions/workflows/build.yml/badge.svg?branch=main" alt="Kubache build"></a>
  <a href="https://github.com/cyrillemad/kubache/actions/workflows/source.yml"><img src="https://github.com/cyrillemad/kubache/actions/workflows/source.yml/badge.svg?branch=main" alt="Kubache tests"></a>
  <a href="https://github.com/cyrillemad/kubache-mods/actions/workflows/build.yml"><img src="https://github.com/cyrillemad/kubache-mods/actions/workflows/build.yml/badge.svg?branch=main" alt="Kubache Mods build"></a>
  <a href="https://github.com/cyrillemad/kubache-mods/actions/workflows/source.yml"><img src="https://github.com/cyrillemad/kubache-mods/actions/workflows/source.yml/badge.svg?branch=main" alt="Kubache Mods tests"></a>
</p>

<p align="center">
  <a href="#start"><strong>Quick start</strong></a> ·
  <a href="#threads">Multithreading</a> ·
  <a href="#simulation">Simulation</a> ·
  <a href="#client">Client</a> ·
  <a href="https://github.com/cyrillemad/kubache-mods">Kubache Mods</a> ·
  <a href="docs/architecture.md">Architecture</a> ·
  <a href="CONTRIBUTING.md">Contributing</a> ·
  <a href="README.ru.md">Русский</a>
</p>

**Kubache** is a high-performance engine based on [Sunrise](https://github.com/sunrise-org/sunrise), a Minecraft client written in Rust, and tightly integrated with a modified version of [Create](https://github.com/Creators-of-Create/Create). The project aims to adapt Create for *multiplayer*, improve performance and run as much of the simulation as possible **independently of the chunk system**.

<p align="center">
  <img src="docs/media/factory.gif" width="100%" alt="Two views of the same hall of spinning gears">
  <br>
  <sub>Java Edition with Create on the left, Kubache on the right.</sub>
</p>

<a id="threads"></a>

## Multithreaded gameplay

During testing, we identified a problem with the original Minecraft engine. It's poorly suited to multithreaded workloads. Our main development priority is to [spread the work across multiple threads](docs/multicore.md), which we expect will improve performance several times over.

> Our development server is one example of the benefits of multithreading. We run it on an inexpensive two-core Xeon 2650 v2 setup. Making full use of the second core took us **from an average of 6.5 TPS to a steady 20 TPS** with no dips under the same gameplay and technical conditions.

<a id="simulation"></a>

## A mathematical model of production

If you play Minecraft, especially with Create, you've probably run into problems with the chunk system. Crops stop growing while you're away, and huge machines sit idle for days. You can keep chunks loaded permanently, of course, but *how many resources would it take to keep 1,000 of them loaded around the clock?*

We think the solution is to represent as many game mechanics as possible using mathematical formulas or [graphs](mods/create-sunrise/create/src/engine/src/graph.rs). Much of what happens in the game can be calculated in advance. Once you plant a crop, it would be guaranteed to mature after a certain amount of time. A [train following a route](mods/create-sunrise/create/src/engine/src/trains) would reach its destination as long as it had fuel.

This approach would let **production continue in unloaded chunks**. The game would only need the chunks themselves to recalculate those relationships. For example, if a player took some raw materials, the game would account for the missing supplies and reduce the expected output.

<a id="client"></a>

## Client improvements

If you've spent a long time in the same Create world, you may have noticed the game starting to stutter as your factories grow and your frame rate drops. We aim to get the best possible performance out of the [renderer](mods/create-sunrise/create/src/glue/kinetic_models.rs). We also pay close attention to unstable network conditions in multiplayer. The client uses data from incoming server packets to [smooth out what you see on screen](mods/create-sunrise/create/src/engine/src/rail_forecast.rs).

The rendering changes already make the game noticeably smoother. In some of our tests, Kubache delivered **10 times the frame rate** of the Java client under the same conditions.

<a id="start"></a>

## Quick start

These commands build Kubache with Create and launch a new Creative world. You can play locally without Git submodules, a private server or the Kubache launcher.

### 1. Set up your environment

| Requirement | Purpose |
| --- | --- |
| [Rust](https://rustup.rs/) 1.95+ and Cargo | Build the engine and Create |
| Python 3.11+ | Prepare and check files |
| [JDK 25](https://adoptium.net/temurin/releases/?version=25) | Prepare Minecraft resources |
| [Minecraft Java Edition 26.3](https://www.minecraft.net/en-us/download) and [server.jar](https://piston-data.mojang.com/v1/objects/33680f5f2ac32864d6d7cf5e56a705fdb3e05f4c/server.jar) | Import game resources from your own copy of Minecraft |
| [Create 6.0.10 JAR](https://cdn.modrinth.com/data/LNytGWDc/versions/UjX6dr61/create-1.21.1-6.0.10.jar) | Load Create models, textures and other assets |

Clone the repository with Git or extract the archive from **Code → Download ZIP**. On Windows, use a short path such as `C:\dev\kubache`. Open PowerShell or Bash in the directory containing `Cargo.toml`, `core` and `game`.

<details>
<summary><strong>Windows and Linux setup</strong></summary>

- **Windows.** For Rust with MSVC, install Visual Studio Build Tools with the C++ components and Windows SDK. The Windows commands below use PowerShell.
- **Ubuntu / Debian.** Install the build tools, `pkg-config`, `libasound2-dev` and `libudev-dev`. If Python is only available as `python3`, use that command in place of `python` below.

Check your environment with `rustc --version`, `cargo --version`, `python --version`, `java -version` and `javac -version`. If you have multiple JDKs installed, select JDK 25 using `JAVA_HOME` and `PATH`.

</details>

### 2. Build the client

```sh
python tools/setup_dev.py
cargo build --locked --profile fast -p kubache
python tools/stage_create.py --exe-dir core/target/fast
python tools/check_base_package.py core/target/fast
```

A successful check prints `Create-only package OK`.

### 3. Prepare game files

[Asset downloads and the pinned Minecraft manifest](ASSETS.md)

Launch Java Edition 26.3 once through the official launcher, then close the game. Create a directory named `.local` at the repository root. Copy both archives into it using the filenames below.

```text
.local/
├── server.jar     # Minecraft Java Edition 26.3 server
└── create.jar     # Create 6.0.10 assets
```

Prepare the Minecraft resources.

```sh
cargo run --locked --profile fast --manifest-path core/Cargo.toml -p sunrise-prepare -- --prepare --root "$PWD/core" --output "$PWD/.local/resources" --server-jar "$PWD/.local/server.jar"
```

If you installed Minecraft in a custom location, append `--minecraft-dir "path to Minecraft"` to the command. See the [Sunrise guide](core/README.md#build-from-source) for details.

Copy the Create JAR into the game's resource directory, using its SHA-512 digest as the filename, then verify the files.

**Windows · PowerShell**

```powershell
$hash = (Get-FileHash .local/create.jar -Algorithm SHA512).Hash.ToLowerInvariant()
New-Item -ItemType Directory -Force .local/home/jars | Out-Null
Copy-Item .local/create.jar ".local/home/jars/$hash.jar"
python tools/check_inputs.py
```

**Linux · Bash**

```bash
hash=$(sha512sum .local/create.jar | cut -d ' ' -f 1)
mkdir -p .local/home/jars
cp .local/create.jar ".local/home/jars/$hash.jar"
python tools/check_inputs.py
```

You should see `create 6.0.10 OK`. The native implementation is based on Create 6.0.11 and uses assets from the 6.0.10 JAR. The [manifest](game/create-builtin.toml) lists the expected checksum.

### 4. Open your first world

**Windows · PowerShell**

```powershell
.\core\target\fast\kubache.exe --game-dir "$PWD/.local/game" --home "$PWD/.local/home" --resources "$PWD/.local/resources" --world Workshop --creative
```

**Linux · Bash**

```bash
./core/target/fast/kubache --game-dir "$PWD/.local/game" --home "$PWD/.local/home" --resources "$PWD/.local/resources" --world Workshop --creative
```

The first launch creates a world named `Workshop`. Running the command again opens the same world.

Place a Creative Motor and attach a Shaft and a Cogwheel. If the cogwheel spins, you're ready to build your first production line.

<details>
<summary><strong>Troubleshooting</strong></summary>

| Symptom | What to check |
| --- | --- |
| Missing `sunrise-resources.json` | Check that resource preparation finished and the file exists in `.local/resources`. |
| The Create check reports `missing` | Compare the JAR's SHA-512 digest with the [manifest](game/create-builtin.toml) and check that you ran the copy command. |
| The game can't find the built-in Create mod | Run `stage_create.py` and `check_base_package.py` again for the directory containing the client executable. |

The base profile includes Create alone. Use separate build and save directories for the extended profile with Diesel Generators and Ore Excavation.

</details>

---

## Development

[Architecture](docs/architecture.md) · [Multithreading](docs/multicore.md) · [Contributing](CONTRIBUTING.md) · [Source origins](PROVENANCE.md) · [Licenses](LICENSE.md)

You can start working on [Create's simulation rules](mods/create-sunrise/create/src/engine) with these checks, which run without game files. The source tree check requires a Git clone.

```sh
python tools/check_source.py
cargo test --locked --manifest-path mods/create-sunrise/create/src/engine/Cargo.toml
```

Kubache is an independent fork of Sunrise. The components have [separate licenses](LICENSE.md), including the [Sunrise terms](core/LICENSE). Kubache is an unofficial project with no affiliation with Mojang or Microsoft.
