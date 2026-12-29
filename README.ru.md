<h1 align="center">
  <img src="docs/media/kubache-banner.png" width="100%" alt="Kubache">
</h1>

<p align="center"><strong>Нет предела совершенству</strong></p>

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
  <a href="#start"><strong>Быстрый старт</strong></a> ·
  <a href="#threads">Многопоточность</a> ·
  <a href="#simulation">Симуляция</a> ·
  <a href="#client">Клиент</a> ·
  <a href="https://github.com/cyrillemad/kubache-mods">Kubache Mods</a> ·
  <a href="docs/architecture.md">Архитектура</a> ·
  <a href="CONTRIBUTING.md">Участие</a> ·
  <a href="README.md">English</a>
</p>

**Kubache** - высокопроизводительное ядро, основанное на Rust-клиенте [Sunrise](https://github.com/sunrise-org/sunrise), тесно связанном с изменённым дополнением [Create](https://github.com/Creators-of-Create/Create). Проект нацелен на адаптацию мода Create к *многопользовательской игре*, достижение высокой производительности и обеспечение возможности проводить как можно больше симуляций **в обход системы чанков**.

<p align="center">
  <img src="docs/media/factory.gif" width="100%" alt="Два вида на один зал передач с вращающимися шестернями">
  <br>
  <sub>Слева Java Edition с Create, справа Kubache.</sub>
</p>

<a id="threads"></a>

## Многопоточная игра

Во время тестирования мы выявили одну проблему: классический движок Minecraft совсем не адаптирован к работе в многопоточном режиме. Основное направление развития проекта - [работа на нескольких потоках](docs/multicore.md), что позволит многократно увеличить производительность.

> В качестве доказательства преимуществ многопоточного движка можно привести наш сервер разработчиков, размещённый на дешёвом 2-ядерном Xeon 2650 v2. Активное использование второго ядра помогло увеличить среднее значение TPS **с 6,5 до стабильных 20** без просадок в одинаковых геймплейных и технических условиях.

<a id="simulation"></a>

## Математическое представление производства

Играя в Minecraft, особенно с модом Create, вы наверняка часто сталкивались с различными неудобствами, вызванными системой чанков: фермы не растут автономно, огромные механизмы простаивают сутками. Конечно, игра позволяет постоянно поддерживать чанки в загруженном состоянии, но *сколько ресурсов понадобится на то, чтобы держать 1000 таких чанков вечно загруженными?*

Мы видим решение этой проблемы в представлении как можно большего числа игровых механик в виде математических формул или [систем графов](mods/create-sunrise/create/src/engine/src/graph.rs): очень многие вещи можно просчитать заранее. Таким образом, если вы посадили растение, оно гарантированно вырастет через определённое количество времени; если [поезд едет по маршруту](mods/create-sunrise/create/src/engine/src/trains), он точно доберётся до точки назначения, пока у него есть топливо.

При таком подходе мы можем **не останавливать производство в непрогруженных чанках**. Сами чанки нужны лишь для того, чтобы пересчитывать эти математические зависимости. Например, если игрок забрал небольшое количество материалов, игра учтёт это и определит, что производство создаст меньше продукции.

<a id="client"></a>

## Клиентская адаптация

Если вы играли в одном мире Create долгое время, то могли заметить, что со временем игра начинает зависать, а большие производства снижают количество кадров в секунду. Наш проект ставит перед собой цель оптимизировать [рендер игры](mods/create-sunrise/create/src/glue/kinetic_models.rs) для достижения наилучших показателей. Также большое внимание уделяется адаптации к сетевым нестабильностям в мультиплеере: клиент поддерживает различные [механизмы стабилизации отображения](mods/create-sunrise/create/src/engine/src/rail_forecast.rs) на основе полученных от сервера пакетов.

Уже сейчас вы можете наблюдать значительно более плавную игру за счёт изменённых механизмов рендера. В некоторых замерах Kubache в одинаковых условиях обгоняет Java-клиент по количеству FPS **в 10 раз**.

<a id="start"></a>

## Быстрый старт

Эти команды собирают Kubache с Create и запускают новый мир в творческом режиме. Для локальной игры не нужны подмодули Git, приватный сервер или лаунчер Kubache.

### 1. Подготовьте окружение

| Что понадобится | Для чего |
| --- | --- |
| [Rust](https://rustup.rs/) 1.95+ и Cargo | Сборка движка и Create |
| Python 3.11+ | Подготовка и проверка файлов |
| [JDK 25](https://adoptium.net/temurin/releases/?version=25) | Подготовка ресурсов Minecraft |
| [Minecraft Java Edition 26.3](https://www.minecraft.net/en-us/download) и [server.jar](https://piston-data.mojang.com/v1/objects/33680f5f2ac32864d6d7cf5e56a705fdb3e05f4c/server.jar) | Игровые ресурсы из вашей копии Minecraft |
| [JAR Create 6.0.10](https://cdn.modrinth.com/data/LNytGWDc/versions/UjX6dr61/create-1.21.1-6.0.10.jar) | Модели, текстуры и другие ресурсы Create |

Склонируйте репозиторий через Git или распакуйте архив из **Code → Download ZIP**. В Windows выберите короткий путь, например `C:\dev\kubache`. Откройте PowerShell или Bash в каталоге, где лежат `Cargo.toml`, `core` и `game`.

<details>
<summary><strong>Подготовка Windows и Linux</strong></summary>

- **Windows.** Для сборки Rust с MSVC установите Visual Studio Build Tools с компонентами C++ и Windows SDK. Команды запуска ниже рассчитаны на PowerShell.
- **Ubuntu / Debian.** Установите инструменты сборки, `pkg-config`, `libasound2-dev` и `libudev-dev`. Если Python доступен только как `python3`, используйте это имя в командах ниже.

Проверьте окружение командами `rustc --version`, `cargo --version`, `python --version`, `java -version` и `javac -version`. Если установлено несколько JDK, выберите JDK 25 через `JAVA_HOME` и `PATH`.

</details>

### 2. Соберите клиент

```sh
python tools/setup_dev.py
cargo build --locked --profile fast -p kubache
python tools/stage_create.py --exe-dir core/target/fast
python tools/check_base_package.py core/target/fast
```

При успешной проверке появится сообщение `Create-only package OK`.

### 3. Подготовьте игровые файлы

[Ссылки на ресурсы и закреплённый манифест Minecraft](ASSETS.md)

Один раз запустите Java Edition 26.3 через официальный лаунчер и закройте игру. Создайте папку `.local` в корне репозитория. Скопируйте в неё два архива под указанными именами.

```text
.local/
├── server.jar     # сервер Minecraft Java Edition 26.3
└── create.jar     # ресурсы Create 6.0.10
```

Подготовьте ресурсы Minecraft.

```sh
cargo run --locked --profile fast --manifest-path core/Cargo.toml -p sunrise-prepare -- --prepare --root "$PWD/core" --output "$PWD/.local/resources" --server-jar "$PWD/.local/server.jar"
```

Если Minecraft установлен в другом каталоге, добавьте к команде `--minecraft-dir "путь к Minecraft"`. Подробности есть в [руководстве Sunrise](core/README.md#build-from-source).

Следующие команды вычислят SHA-512 архива Create, скопируют его под этим именем в каталог игры и проверят файлы.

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

При успешной проверке вы увидите `create 6.0.10 OK`. Нативная логика основана на Create 6.0.11, а для ресурсов нужен архив 6.0.10. Его контрольная сумма указана в [манифесте](game/create-builtin.toml).

### 4. Откройте первый мир

**Windows · PowerShell**

```powershell
.\core\target\fast\kubache.exe --game-dir "$PWD/.local/game" --home "$PWD/.local/home" --resources "$PWD/.local/resources" --world Workshop --creative
```

**Linux · Bash**

```bash
./core/target/fast/kubache --game-dir "$PWD/.local/game" --home "$PWD/.local/home" --resources "$PWD/.local/resources" --world Workshop --creative
```

При первом запуске игра создаст мир `Workshop`. Повторный запуск откроет тот же мир.

Для первой проверки поставьте творческий мотор, присоедините к нему вал и шестерню. Если шестерня вращается, можно строить первую линию.

<details>
<summary><strong>Если игра не запускается</strong></summary>

| Что произошло | Что проверить |
| --- | --- |
| Не найден `sunrise-resources.json` | Завершилась ли подготовка ресурсов и есть ли файл в `.local/resources` |
| Проверка Create выводит `missing` | Совпадает ли SHA-512 архива с [манифестом](game/create-builtin.toml) и выполнена ли команда копирования |
| Игра не видит встроенный Create | Повторите `stage_create.py` и `check_base_package.py` для каталога с собранным клиентом |

Базовый профиль включает только Create. Для расширенного профиля с Diesel Generators и Ore Excavation используйте отдельные каталоги сборки и сохранений.

</details>

---

## Разработка

[Архитектура](docs/architecture.md) · [Многопоточность](docs/multicore.md) · [Правила участия](CONTRIBUTING.md) · [Происхождение кода](PROVENANCE.md) · [Лицензии](LICENSE.md)

Для работы над [правилами Create](mods/create-sunrise/create/src/engine) можно начать с проверок без игровых файлов. Проверку исходного дерева запускайте в копии, полученной через Git.

```sh
python tools/check_source.py
cargo test --locked --manifest-path mods/create-sunrise/create/src/engine/Cargo.toml
```

Kubache развивается как независимый форк Sunrise. У компонентов проекта [разные лицензии](LICENSE.md), включая [условия Sunrise](core/LICENSE). Проект не связан с Mojang или Microsoft и не является официальным продуктом Minecraft.
