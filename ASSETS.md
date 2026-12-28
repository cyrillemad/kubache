# Kubache Native asset downloads

Use the versions below even if Modrinth lists a newer release. Kubache reads these JARs directly. You do not need to install NeoForge or extract the JARs.

| File | Source | Destination |
| --- | --- | --- |
| Minecraft Java Edition 26.3 | [Official launcher](https://www.minecraft.net/en-us/download) | Launch 26.3 once with your own account, then close it |
| Minecraft server 26.3 | [Download server.jar](https://piston-data.mojang.com/v1/objects/33680f5f2ac32864d6d7cf5e56a705fdb3e05f4c/server.jar) | `.local/server.jar` |
| Mojang 26.3 version metadata | [Pinned JSON](https://piston-meta.mojang.com/v1/packages/8696584e8d2da5726487597e6c5777480387ec22/26.3.json) | `.local/26.3.json` only if needed (see below) |

## Mod assets

| Mod | Version and release notes | Download |
| --- | --- | --- |
| Create | [6.0.10](https://modrinth.com/mod/create/version/UjX6dr61) | [create-1.21.1-6.0.10.jar](https://cdn.modrinth.com/data/LNytGWDc/versions/UjX6dr61/create-1.21.1-6.0.10.jar) |

The native Create code tracks 6.0.11. Its assets come from **6.0.10**. The [package manifest](game/create-builtin.toml) lists the required SHA-512 hashes.

## Setup

Use the engine checkout as the working directory. Prepare Minecraft resources with [JDK 25](https://adoptium.net/temurin/releases/?version=25) and the [engine instructions](README.md#3-prepare-game-files).

If `sunrise-prepare` reports that the launcher version file is unknown, save the pinned JSON above and append `--version-json "$PWD/.local/26.3.json"` to the preparation command. Mojang revised the 26.3 library list. If the tool reports a missing library, the JSON alone cannot supply it. Keep your launcher installation unchanged.

Save the listed mod JARs in `.local/mods/`. Run the commands below from the working directory to copy them into `.local/home/jars/` under their lowercase SHA-512 filenames.

**PowerShell**

```powershell
New-Item -ItemType Directory -Force .local/home/jars | Out-Null
Get-ChildItem .local/mods/*.jar | ForEach-Object {
    $hash = (Get-FileHash $_.FullName -Algorithm SHA512).Hash.ToLowerInvariant()
    Copy-Item -LiteralPath $_.FullName -Destination ".local/home/jars/$hash.jar"
}
```

**Linux and macOS**

```sh
mkdir -p .local/home/jars
for file in .local/mods/*.jar; do
    hash=$(shasum -a 512 "$file" | cut -d ' ' -f 1)
    cp "$file" ".local/home/jars/$hash.jar"
done
```

Run `python tools/check_inputs.py` to verify the resources. For the three additional Community JARs, see [Kubache Community downloads](https://github.com/cyrillemad/kubache-mods/blob/main/ASSETS.md).
