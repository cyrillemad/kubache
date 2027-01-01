# Contributing to Kubache

Thanks for your interest in Kubache! All kinds of work are welcome: code, bug reports, tests, documentation, translations, textures and models, performance measurements, playtesting and ideas. Small fixes matter as much as big features.

## Pick the right repository

Kubache lives in two repositories. Please check this before you start a large change, so you don't have to move it later.

| Your change | Where it goes |
| --- | --- |
| Engine, Create port, Diesel Generators and Ore Excavation rules, launcher and build tools | This repository |
| New mods and gameplay extensions, and existing ones such as climate, Farmer's Delight, drinks, locks, printing and Slim Title | [Kubache Mods](https://github.com/cyrillemad/kubache-mods) |

**Please don't add new mods here.** If a mod needs something new from the engine, send that part here as a small separate pull request and keep the mod itself in Kubache Mods. Not sure where something belongs? Ask first in an issue in either repository or on [Discord](https://discord.gg/CaGkWHPpbw).

## Issues are optional

You don't need an issue to open a pull request. If you already have a change, send it.

We do encourage [issues](https://github.com/cyrillemad/kubache/issues), because they help organize the work and bring other contributors in. An issue lets people see what is in progress, share what they know, join in or pick up a part of it. A couple of sentences is enough.

For larger changes, such as simulation order, world formats, networking or the public API, talking early can save you from redoing work. Open an issue or a draft pull request, or ask on [Discord](https://discord.gg/CaGkWHPpbw) or [Telegram](https://t.me/kubache_app).

## Pull requests

Tell us what changed and why, and how you checked it. Unfinished work is fine as a draft, and you can ask for help with any part of it.

These things make a review easier. If you can't do some of them, send the pull request anyway and say what is missing:

- **Tests.** A regression test is very helpful for a bug fix or a new rule. The [README](README.md#development) lists checks that run without game files.
- **Create behavior.** Java Create is our reference. If your change differs from it on purpose, explain why.
- **Simulation code.** Try to keep deterministic rules separate from game hooks.
- **Performance.** Before and after numbers from the same scene and build profile help us see the gain.

## What we do need

A few rules protect you, other authors and players:

- Only submit work you have the right to share under the affected component's [license](LICENSE.md). For third-party work, include its license and origin.
- Sign off your commits with `git commit -s`. This confirms the [Developer Certificate of Origin](https://developercertificate.org/).
- Don't attach game archives, saves, private logs, credentials or decompiled game source.
- Don't commit Create's textures, models or sounds, or anything adapted from them: those assets are All Rights Reserved.
- Send security and other sensitive reports privately to the maintainers, not in a public issue.

## Nested guides

The guides in `core` and `mods/create-sunrise` come from separate projects. Their technical notes are still useful, but their rules about issues and pull requests are for contributions to those projects. For changes to Kubache, including those folders, this guide is enough.
