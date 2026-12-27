//! The port's own translation entries. Create's lang files come from the player's jar, but a
//! message the port adds has no key there; it is set with `ClientHost::set_translations`, in
//! English and, for the `/coe` lines, Russian.

use crate::platform::{ClientHost, Text};
use std::sync::atomic::{AtomicBool, Ordering};

/// A ride refused because a dedicated server would kick the rider.
pub(crate) const NEEDS_FLIGHT: &str = "create.chain_riding.needs_flight";

/// One of the port's own entries, in English and Russian.
pub(crate) struct Entry {
    pub(crate) key: &'static str,
    pub(crate) en: &'static str,
    pub(crate) ru: &'static str,
}

const BROWSER: &[Entry] = &[
    Entry {
        key: "kubache.browser.brewing",
        en: "Brewing",
        ru: "Зельеварение",
    },
    Entry {
        key: "kubache.browser.brewing_in_basin",
        en: "Brewing in a basin · 1000 mB",
        ru: "Зельеварение в чаше · 1000 мВ",
    },
    Entry {
        key: "kubache.browser.crafting",
        en: "Crafting",
        ru: "Верстак",
    },
    Entry {
        key: "kubache.browser.mechanical_crafting",
        en: "Mechanical crafting",
        ru: "Механический крафт",
    },
    Entry {
        key: "kubache.browser.sequenced_assembly",
        en: "Sequenced assembly",
        ru: "Последовательная сборка",
    },
    Entry {
        key: "kubache.browser.pressing",
        en: "Pressing",
        ru: "Прессование",
    },
    Entry {
        key: "kubache.browser.mixing",
        en: "Mixing",
        ru: "Смешивание",
    },
    Entry {
        key: "kubache.browser.compacting",
        en: "Compacting",
        ru: "Уплотнение",
    },
    Entry {
        key: "kubache.browser.milling",
        en: "Milling",
        ru: "Помол",
    },
    Entry {
        key: "kubache.browser.crushing",
        en: "Crushing",
        ru: "Дробление",
    },
    Entry {
        key: "kubache.browser.cutting",
        en: "Sawing",
        ru: "Распил",
    },
    Entry {
        key: "kubache.browser.item_application",
        en: "Manual application",
        ru: "Применение вручную",
    },
    Entry {
        key: "kubache.browser.deploying",
        en: "Deploying",
        ru: "Механический манипулятор",
    },
    Entry {
        key: "kubache.browser.sandpaper_polishing",
        en: "Polishing",
        ru: "Полировка",
    },
    Entry {
        key: "kubache.browser.filling",
        en: "Filling",
        ru: "Наполнение",
    },
    Entry {
        key: "kubache.browser.emptying",
        en: "Draining",
        ru: "Слив",
    },
    Entry {
        key: "kubache.browser.splashing",
        en: "Bulk washing",
        ru: "Промывка потоком воздуха",
    },
    Entry {
        key: "kubache.browser.haunting",
        en: "Haunting",
        ru: "Обдув огнём душ",
    },
    Entry {
        key: "kubache.browser.smelting",
        en: "Smelting",
        ru: "Переплавка",
    },
    Entry {
        key: "kubache.browser.blasting",
        en: "Blasting",
        ru: "Плавка в плавильной печи",
    },
    Entry {
        key: "kubache.browser.smoking",
        en: "Smoking",
        ru: "Копчение",
    },
    Entry {
        key: "kubache.browser.campfire_cooking",
        en: "Campfire cooking",
        ru: "Готовка на костре",
    },
    Entry {
        key: "kubache.browser.stonecutting",
        en: "Stonecutting",
        ru: "Камнерез",
    },
    Entry {
        key: "kubache.browser.smithing",
        en: "Smithing",
        ru: "Кузнечный стол",
    },
    Entry {
        key: "kubache.browser.distillation",
        en: "Distillation",
        ru: "Перегонка",
    },
    Entry {
        key: "kubache.browser.hammering",
        en: "Hammering",
        ru: "Ковка молотом",
    },
    Entry {
        key: "kubache.browser.drilling",
        en: "Drilling",
        ru: "Бурение",
    },
    Entry {
        key: "kubache.browser.fan_blasting",
        en: "Bulk blasting",
        ru: "Обдув лавой",
    },
    Entry {
        key: "kubache.browser.fan_smoking",
        en: "Bulk smoking",
        ru: "Обдув дымом",
    },
    Entry {
        key: "kubache.browser.search",
        en: "Search",
        ru: "Поиск",
    },
    Entry {
        key: "kubache.browser.empty",
        en: "No recipes found",
        ru: "Рецептов нет",
    },
    Entry {
        key: "kubache.browser.none",
        en: "No items",
        ru: "Нет",
    },
    Entry {
        key: "kubache.browser.uses",
        en: "Uses",
        ru: "Применения",
    },
    Entry {
        key: "kubache.browser.makes",
        en: "Recipes",
        ru: "Рецепты",
    },
    Entry {
        key: "kubache.browser.help",
        en: "LMB / R  Recipes    RMB / U  Uses",
        ru: "ЛКМ / R  Рецепты    ПКМ / U  Применения",
    },
    Entry {
        key: "kubache.browser.back",
        en: "Back",
        ru: "Назад",
    },
    Entry {
        key: "kubache.browser.close",
        en: "Close",
        ru: "Закрыть",
    },
    Entry {
        key: "kubache.browser.transfer",
        en: "Move ingredients (Shift for all)",
        ru: "Перенести ингредиенты (Shift — все)",
    },
    Entry {
        key: "kubache.browser.shapeless",
        en: "Shapeless",
        ru: "Любой порядок",
    },
    Entry {
        key: "kubache.browser.heated",
        en: "Heated",
        ru: "Нагрев",
    },
    Entry {
        key: "kubache.browser.superheated",
        en: "Superheated",
        ru: "Сильный нагрев",
    },
    Entry {
        key: "kubache.browser.keep",
        en: "Tool retained",
        ru: "Инструмент сохраняется",
    },
    Entry {
        key: "kubache.browser.loops",
        en: "Repeat",
        ru: "Повторить",
    },
    Entry {
        key: "kubache.browser.ticks",
        en: "ticks",
        ru: "тактов",
    },
    Entry {
        key: "kubache.browser.vein",
        en: "Vein",
        ru: "Жила",
    },
    Entry {
        key: "kubache.browser.step",
        en: "Step",
        ru: "Шаг",
    },
    Entry {
        key: "kubache.browser.search_help",
        en: "Right click to clear • @mod",
        ru: "ПКМ — очистить • @мод",
    },
    Entry {
        key: "kubache.browser.prev",
        en: "Previous",
        ru: "Назад",
    },
    Entry {
        key: "kubache.browser.next",
        en: "Next",
        ru: "Далее",
    },
];

/// `/coe`'s replies to its operator (Create Ore Excavation's commands, `ore_veins`): keys the
/// addon's language files have none of. Its own (`command.coe.setvein.success`,
/// `command.coe.locate.success`, `command.coe.locate.failed`, `chat.coe.veinFinder.*`) come
/// translated from its jar.
pub(crate) const COE: &[Entry] = &[
    Entry {
        key: "command.coe.chunk_not_loaded",
        en: "That chunk is not loaded",
        ru: "Этот чанк не загружен",
    },
    Entry {
        key: "command.coe.extract.nothing",
        en: "Nothing taken: chunk %s, %s has no vein left",
        ru: "Ничего не добыто: в чанке %s, %s не осталось жилы",
    },
    Entry {
        key: "command.coe.extract.took",
        en: "Took %s from the vein of chunk %s, %s",
        ru: "Добыто %s из жилы чанка %s, %s",
    },
    Entry {
        key: "command.coe.info.depleted",
        en: "depleted",
        ru: "исчерпана",
    },
    Entry {
        key: "command.coe.info.infinite",
        en: "infinite",
        ru: "бесконечная",
    },
    Entry {
        key: "command.coe.info.left",
        en: "%s left",
        ru: "осталось %s",
    },
    Entry {
        key: "command.coe.info.no_vein",
        en: "Chunk %s, %s: no vein",
        ru: "Чанк %s, %s: жилы нет",
    },
    Entry {
        key: "command.coe.info.not_loaded",
        en: "Chunk %s, %s: not loaded",
        ru: "Чанк %s, %s: не загружен",
    },
    Entry {
        key: "command.coe.info.vein",
        en: "Chunk %s, %s: %s (%s), size %s, extracted %s, %s",
        ru: "Чанк %s, %s: %s (%s), размер %s, добыто %s, %s",
    },
    Entry {
        key: "command.coe.level_closed",
        en: "The command's level is not open",
        ru: "Мир, в котором выполнена команда, не открыт",
    },
    Entry {
        key: "command.coe.list.any_biome",
        en: "any biome",
        ru: "любой биом",
    },
    Entry {
        key: "command.coe.list.vein",
        en: "%s (%s), %s in %sx%s chunks, size %s-%s",
        ru: "%s (%s): %s, одна на %sx%s чанков, размер %s–%s",
    },
    Entry {
        key: "command.coe.locate.usage",
        en: "usage: /coe locate <vein>",
        ru: "использование: /coe locate <vein>",
    },
    Entry {
        key: "command.coe.no_seed",
        en: "This level has no seed",
        ru: "У этого мира нет сида",
    },
    Entry {
        key: "command.coe.reload.bad_line",
        en: "%s line %s: %s (skipped)",
        ru: "%s, строка %s: %s (пропущена)",
    },
    Entry {
        key: "command.coe.reload.finite",
        en: "finite, %s cycles per unit of size",
        ru: "конечные, %s циклов на единицу размера",
    },
    Entry {
        key: "command.coe.reload.infinite",
        en: "infinite by default",
        ru: "бесконечные по умолчанию",
    },
    Entry {
        key: "command.coe.reload.settings",
        en: "Ore veins: %s; finder near %s chunk(s), distance step %s, cooldown %s ticks",
        ru: "Рудные жилы: %s; детектор жил: поблизости — %s чанк(ов), шаг расстояния %s, перезарядка %s тик(ов)",
    },
    Entry {
        key: "command.coe.reload.unread",
        en: "%s not read (%s): the defaults apply",
        ru: "Файл %s не прочитан (%s): действуют значения по умолчанию",
    },
    Entry {
        key: "command.coe.unknown_vein",
        en: "Unknown vein type `%s` (see /coe list)",
        ru: "Неизвестный тип жилы «%s» (см. /coe list)",
    },
    Entry {
        key: "command.coe.world_closed",
        en: "Create's world is not open",
        ru: "Мир Create не открыт",
    },
];

/// Trains' messages the port adds (Kubache's liquid-fuel trains: fuel required).
pub(crate) const TRAINS: &[Entry] = &[
    Entry {
        key: "create.train.status.out_of_fuel",
        en: "Out of fuel: the train needs lava in a copper fluid tank on a carriage",
        ru: "Нет топлива: нужна лава в медном баке на вагоне",
    },
    Entry {
        key: "create.train.status.no_fuel_tank",
        en: "No fuel tank: without lava in a copper fluid tank on a carriage the train will not move",
        ru: "Нет топливного бака: без лавы в медном баке на вагоне поезд не поедет",
    },
];

/// Ponder 1.0.82's own screen texts (`assets/ponder/lang`, MIT): its jar lies inside Create's, which
/// the game does not look into. The scenes' texts are in Create's lang files.
const PONDER: &[Entry] = &[
    Entry {
        key: "ponder.ui.hold_to_ponder",
        en: "Hold [%1$s] to Ponder",
        ru: "Удерживайте [%1$s] для размышления",
    },
    Entry {
        key: "ponder.ui.subject",
        en: "Subject of this scene",
        ru: "Тема этой сцены",
    },
    Entry {
        key: "ponder.ui.pondering",
        en: "Pondering about...",
        ru: "Размышляем над...",
    },
    Entry {
        key: "ponder.ui.identify_mode",
        en: "Identify mode active.\nUnpause with [%1$s]",
        ru: "Режим идентификации включён.\nСнять паузу: [%1$s]",
    },
    Entry {
        key: "ponder.ui.close",
        en: "Close",
        ru: "Закрыть",
    },
    Entry {
        key: "ponder.ui.identify",
        en: "Identify",
        ru: "Определить",
    },
    Entry {
        key: "ponder.ui.next",
        en: "Next Scene",
        ru: "Следующая сцена",
    },
    Entry {
        key: "ponder.ui.next_up",
        en: "Up Next:",
        ru: "Размышлять дальше над:",
    },
    Entry {
        key: "ponder.ui.previous",
        en: "Previous Scene",
        ru: "Предыдущая сцена",
    },
    Entry {
        key: "ponder.ui.replay",
        en: "Replay",
        ru: "Повторить сцену",
    },
    Entry {
        key: "ponder.ui.think_back",
        en: "Think Back",
        ru: "Назад",
    },
    Entry {
        key: "ponder.ui.exit",
        en: "Exit",
        ru: "Выйти",
    },
    Entry {
        key: "key.ponder.ponder",
        en: "Ponder",
        ru: "Размышление",
    },
    Entry {
        key: "ponder.ui.slow_text",
        en: "Comfy Reading",
        ru: "Удобное чтение",
    },
    Entry {
        key: "ponder.ponder.shared.sneak_and",
        en: "Sneak +",
        ru: "Shift +",
    },
    Entry {
        key: "ponder.ponder.shared.ctrl_and",
        en: "Ctrl +",
        ru: "Ctrl +",
    },
];

/// Entries the addon's own ru_ru lacks (its en_us has them all; the English here is the same).
const DIESEL: &[Entry] = &[
    Entry {
        key: "createdieselgenerators.hint.distiller_full.title",
        en: "Output Tank Full",
        ru: "Выходной бак заполнен",
    },
    Entry {
        key: "createdieselgenerators.hint.distiller_full",
        en: "It appears this _Distillation Tower_ has a full output tank. Ensure every _Tank_ has enough space for the outputs.",
        ru: "Похоже, у этой _дистилляционной_ _башни_ заполнен выходной бак. Убедитесь, что в каждом _баке_ хватает места для продуктов.",
    },
    Entry {
        key: "createdieselgenerators.actionbar.distillation_controller.too_short",
        en: "Distillation Tower too short! Minimum height: %s",
        ru: "Дистилляционная башня слишком низкая! Минимальная высота: %s",
    },
    Entry {
        key: "createdieselgenerators.display_source.pumpjack_oil_amount",
        en: "Oil Amount",
        ru: "Количество нефти",
    },
    Entry {
        key: "block.createdieselgenerators.andesite_girder_strut",
        en: "Andesite Girder Strut",
        ru: "Андезитовая балочная распорка",
    },
    Entry {
        key: "item.createdieselgenerators.lighter.tooltip.condition3",
        en: "When Renamed.",
        ru: "При переименовании.",
    },
    Entry {
        key: "item.createdieselgenerators.lighter.tooltip.behaviour3",
        en: "Changes the lighter _skin_.",
        ru: "Меняет _вид_ зажигалки.",
    },
];

static SET: AtomicBool = AtomicBool::new(false);

/// Sets the port's own English entries, once. The game applies them again after each reload.
pub(crate) fn install(host: &dyn ClientHost) {
    if SET.swap(true, Ordering::Relaxed) {
        return;
    }
    let key = "create.placement.banned";
    let mut en = vec![
        (key.to_owned(), "Item prohibited".to_owned()),
        (
            NEEDS_FLIGHT.to_owned(),
            "Chain riding needs flight on a dedicated server".to_owned(),
        ),
    ];
    en.extend(
        COE.iter()
            .chain(TRAINS)
            .chain(BROWSER)
            .chain(PONDER)
            .chain(DIESEL)
            .map(|e| (e.key.to_owned(), e.en.to_owned())),
    );
    let _ = host.set_translations("en_us", en);
    let ru = COE
        .iter()
        .chain(TRAINS)
        .chain(BROWSER)
        .chain(PONDER)
        .chain(DIESEL)
        .map(|e| (e.key.to_owned(), e.ru.to_owned()));
    let _ = host.set_translations(
        "ru_ru",
        ru.chain(std::iter::once((
            key.to_owned(),
            "Предмет запрещён".to_owned(),
        )))
        .collect(),
    );
}

/// One of the port's own entries by key, with its English as the fallback where the entries are
/// not set (a server's console, a client without the mod).
pub(crate) fn own(key: &str, args: Vec<Text>) -> Text {
    let english = COE.iter().find(|e| e.key == key).map_or(key, |e| e.en);
    Text::translate_with_fallback(key, english, args)
}

pub(crate) fn needs_flight() -> Text {
    Text::translate(NEEDS_FLIGHT, Vec::new())
}

#[cfg(test)]
mod tests {
    use super::COE;

    #[test]
    fn the_refusal_key_is_namespaced() {
        assert!(super::NEEDS_FLIGHT.starts_with("create."));
    }

    #[test]
    fn coe_entries_are_the_port_s_own_and_say_the_same_in_both_languages() {
        let addon_s = [
            "command.coe.setvein.success",
            "command.coe.locate.success",
            "command.coe.locate.failed",
        ];
        for (i, e) in COE.iter().enumerate() {
            assert!(e.key.starts_with("command.coe."), "{}", e.key);
            assert!(!addon_s.contains(&e.key), "{} is the addon's", e.key);
            assert!(COE[..i].iter().all(|f| f.key != e.key), "{} twice", e.key);
            assert_eq!(
                e.en.matches("%s").count(),
                e.ru.matches("%s").count(),
                "{}",
                e.key
            );
            // Russian: the text has Cyrillic in it.
            assert!(
                e.ru.chars().any(|c| ('\u{400}'..='\u{4ff}').contains(&c)),
                "{}",
                e.key
            );
        }
    }
}
