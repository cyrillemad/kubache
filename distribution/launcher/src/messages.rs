//! Every user-visible string of the launcher. Nothing here (or anywhere else on screen) may
//! contain the tester key or a URL.

pub const WINDOW_TITLE: &str = "Kubache Alpha";

pub const ENTER_KEY: &str = "Введите ключ";
pub const LOGIN: &str = "Войти";
pub const PASTE: &str = "Вставить";
pub const PLAY: &str = "Играть";
pub const CHANGE_KEY: &str = "Сменить ключ";
pub const CHECK_FILES: &str = "Проверить файлы";
pub const RETRY: &str = "Повторить";
pub const CLOSE: &str = "Закрыть";
pub const CANCEL: &str = "Отмена";

pub const KEY_BAD_FORMAT: &str = "Неверный формат ключа";
pub const KEY_UNKNOWN: &str = "Ключ не найден";
pub const KEY_REVOKED: &str = "Ключ отозван";
pub const UNREACHABLE: &str = "Нет связи с сервером";
pub const NO_BUILD: &str = "Сервер обновляется, попробуйте позже";
pub const OUTDATED: &str = "Вышло обновление, нажмите «Играть»";
pub const PROTOCOL: &str = "Неожиданный ответ сервера";

pub const CONNECTING: &str = "Подключаюсь к серверу…";
pub const CHECKING_FILES: &str = "Проверка файлов…";
pub const UPDATING_LAUNCHER: &str = "Обновляю лаунчер…";
pub const STARTING_GAME: &str = "Запускаю игру…";

pub const PLAYING: &str = "Идёт игра, окно можно свернуть, но не закрывать";
pub const CONFIRM_CLOSE: &str = "Игра потеряет соединение. Закрыть лаунчер?";

pub const INSTALLED_CORRUPT: &str = "Список установленных файлов повреждён";
pub const UPDATE_FAILED: &str = "Не удалось обновить игру";
pub const LAUNCH_FAILED: &str = "Не удалось запустить игру";
pub const SELF_UPDATE_FAILED: &str = "Не удалось обновить лаунчер";
pub const RESTART_MANUALLY: &str = "Лаунчер обновлён, запустите его заново вручную";
pub const ALREADY_RUNNING: &str = "Лаунчер уже запущен";
pub const STARTUP_FAILED: &str = "Не удалось запустить лаунчер";
pub const WORKER_GONE: &str = "Внутренняя ошибка лаунчера, закройте его и запустите снова";

/// The update did not take: the release still offers `target` after installing it.
pub fn self_update_loop(current: &str, target: &str) -> String {
    format!(
        "Лаунчер не смог обновиться до версии {target} (запущена {current}), скачайте новую версию вручную"
    )
}

/// The launcher cannot replace itself where it runs.
pub fn misplaced(problem: crate::selfupdate::LocationProblem) -> &'static str {
    use crate::selfupdate::LocationProblem;
    match problem {
        LocationProblem::Translocated => {
            "macOS запустила Kubache из временной папки, и он не может обновиться. \
             Перенесите Kubache в «Программы» и запустите снова"
        }
        LocationProblem::ReadOnly if cfg!(target_os = "macos") => {
            "Kubache не может обновиться в этой папке. Перенесите Kubache в «Программы» и запустите снова"
        }
        LocationProblem::ReadOnly => {
            "Лаунчер не может обновиться в этой папке. Перенесите его в свою папку \
             (например, «Документы») и запустите снова"
        }
    }
}

pub fn build_label(build: &str) -> String {
    format!("сборка {build}")
}

pub fn rate_limited(secs: u64) -> String {
    format!("Слишком много попыток, подождите {secs} с")
}

pub fn no_space(need: u64, have: u64) -> String {
    format!("Не хватает места на диске: нужно {}, свободно {}", size(need), size(have))
}

pub fn file_locked(path: &str) -> String {
    format!("Файл занят другой программой: {path}. Закройте игру или антивирус и повторите")
}

pub fn update_summary(files: usize, bytes: u64) -> String {
    format!("Обновление: {files} файлов, {}", size(bytes))
}

/// Human-readable size: whole МБ, or ГБ with one decimal from 1024 МБ.
pub fn size(bytes: u64) -> String {
    const MB: u64 = 1024 * 1024;
    let mb = bytes.div_ceil(MB);
    if mb >= 1024 {
        format!("{:.1} ГБ", bytes as f64 / (1024.0 * MB as f64)).replace('.', ",")
    } else {
        format!("{mb} МБ")
    }
}

pub const CONNECT_RETRY: &str = "Не удалось соединиться с сервером, попробуйте переподключиться в игре";
