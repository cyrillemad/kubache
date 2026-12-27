# Source provenance

Snapshot import with new Git history. Original authors retain their rights. The originating Git revisions below identify inputs before the snapshot edits.

| Component | Source revision |
| --- | --- |
| Kubache integration | `2092a66561a638a9f28b3774486dd4735efb4774` |
| [Sunrise](https://github.com/sunrise-org/sunrise) with downstream changes | `848cfda2bcce5057b69a865683a564b4aed4eaf4` |
| Native Create port with downstream changes | `b65c272d7f67505304aa2b05e37b5d62faefb77c` |

The vendored directories are ordinary files. The upstream revisions may not be publicly reachable. The port describes Create 6.0.11 behavior and reads assets from 6.0.10. See [the port notice](mods/create-sunrise/create/NOTICE.md) for the other components.

Snapshot edits separate profile registration, reference the in-tree API, select local dependency versions, remove operator defaults and upstream deployment workflows, and exclude internal planning material. Preserve the upstream licensing records when moving files.
