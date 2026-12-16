use crate::{App, Settings, chrome, chrome_pipe::Browser};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    thread,
    time::{Duration, Instant},
};
use url::Url;
use uuid::Uuid;

pub const MAX_PROFILES: usize = 8;
const SIGN_IN: &str = "https://steamcommunity.com/login/home/";
const ACCOUNT: &str = "https://steamcommunity.com/my/";

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Target {
    pub profile: Uuid,
    pub url: String,
}

#[derive(Serialize)]
pub struct Profile {
    id: String,
    label: String,
}

#[derive(Serialize)]
pub struct Draft {
    id: i64,
    label: String,
    url: String,
    body: String,
    time: String,
}

fn store(root: &Path) -> Result<Connection> {
    let db = Connection::open(root.join("steam-workspace.sqlite3"))?;
    db.busy_timeout(std::time::Duration::from_secs(2))?;
    db.execute_batch(
        "PRAGMA foreign_keys=ON;
        CREATE TABLE IF NOT EXISTS profiles (id TEXT PRIMARY KEY, label TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS drafts (
            id INTEGER PRIMARY KEY,
            profile TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
            url TEXT NOT NULL,
            body TEXT NOT NULL,
            fingerprint TEXT NOT NULL,
            created TEXT NOT NULL,
            opened INTEGER NOT NULL DEFAULT 0,
            UNIQUE(url, fingerprint)
        );",
    )?;
    Ok(db)
}

pub fn profiles(root: &Path) -> Result<Vec<Profile>> {
    let db = store(root)?;
    let mut list = db.prepare("SELECT id, label FROM profiles ORDER BY rowid")?;
    let rows = list.query_map([], |row| {
        Ok(Profile {
            id: row.get(0)?,
            label: row.get(1)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn drafts(root: &Path) -> Result<Vec<Draft>> {
    let db = store(root)?;
    let mut list = db.prepare(
        "SELECT drafts.id, profiles.label, url, body, created
         FROM drafts JOIN profiles ON profile = profiles.id WHERE opened = 0 ORDER BY drafts.id DESC",
    )?;
    let rows = list.query_map([], |row| {
        Ok(Draft {
            id: row.get(0)?,
            label: row.get(1)?,
            url: row.get(2)?,
            body: row.get(3)?,
            time: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn group(value: &str) -> Result<String> {
    let url = Url::parse(value.trim()).context("Укажите ссылку на группу Steam.")?;
    ensure!(
        url.scheme() == "https"
            && url.host_str() == Some("steamcommunity.com")
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none(),
        "Укажите прямую ссылку на группу steamcommunity.com."
    );
    let segments: Vec<_> = url.path().trim_end_matches('/').split('/').collect();
    let ["", kind @ ("groups" | "gid"), name, rest @ ..] = segments.as_slice() else {
        anyhow::bail!("Укажите ссылку вида https://steamcommunity.com/groups/название.");
    };
    ensure!(
        !name.is_empty()
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
            && (*kind != "gid" || name.bytes().all(|c| c.is_ascii_digit()))
            && (matches!(rest, [] | ["discussions"])
                || matches!(rest, ["discussions", forum]
            if !forum.is_empty() && forum.bytes().all(|c| c.is_ascii_digit()))),
        "Укажите группу Steam или её раздел обсуждений."
    );
    Ok(format!(
        "https://steamcommunity.com/{}/{}{}",
        kind,
        name.to_ascii_lowercase(),
        match rest {
            ["discussions", forum] => format!("/discussions/{forum}/"),
            ["discussions"] => "/discussions/".into(),
            _ => "/".into(),
        }
    ))
}

pub fn add(app: &App, label: &str, confirmed: bool) -> Result<()> {
    ensure!(
        confirmed,
        "Подтвердите, что используете отдельный аккаунт Steam."
    );
    let label = label.trim();
    ensure!(
        !label.is_empty() && label.chars().count() <= 60,
        "Укажите название профиля до 60 символов."
    );
    let id = Uuid::new_v4();
    let db = store(&app.root)?;
    let inserted = db.execute(
        "INSERT INTO profiles SELECT ?, ? WHERE (SELECT COUNT(*) FROM profiles) < ?",
        params![id.to_string(), label, MAX_PROFILES as i64],
    )?;
    ensure!(
        inserted == 1,
        "Можно подключить максимум восемь профилей Steam."
    );
    app.refresh_steam()?;
    Ok(())
}

pub fn open_profile(app: &App, id: Uuid, sign_in: bool) -> Result<()> {
    let url = if sign_in { SIGN_IN } else { ACCOUNT };
    open_group_or_login(app, id, url)
}

pub fn open_group(app: &App, id: Uuid, url: &str) -> Result<()> {
    open_group_or_login(app, id, &group(url)?)
}

fn open_group_or_login(app: &App, id: Uuid, url: &str) -> Result<()> {
    let db = store(&app.root)?;
    ensure!(
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM profiles WHERE id=?)",
            [id.to_string()],
            |row| row.get::<_, bool>(0)
        )?,
        "Профиль Steam не найден."
    );
    open(app, id, &[url])
}

fn open(app: &App, id: Uuid, urls: &[&str]) -> Result<()> {
    chrome::launch_detached(&browser_profile(app, id)?, urls)
}

fn browser_profile(app: &App, id: Uuid) -> Result<PathBuf> {
    let (_, browser) = chrome::executable()?;
    Ok(app
        .root
        .join("steam-browser")
        .join(browser)
        .join(id.to_string()))
}

fn prepared_browser(
    profile: &Path,
) -> Result<std::sync::MutexGuard<'static, HashMap<PathBuf, Browser>>> {
    static BROWSERS: OnceLock<Mutex<HashMap<PathBuf, Browser>>> = OnceLock::new();
    let mut browsers = BROWSERS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .expect("Steam browsers");
    browsers.retain(|_, browser| browser.alive());
    if !browsers.contains_key(profile) {
        let mut browser = Browser::spawn(profile)?;
        browser.call("Browser.getVersion", serde_json::json!({}), None)?;
        browsers.insert(profile.to_owned(), browser);
    }
    Ok(browsers)
}

fn fill_all(
    browser: &mut Browser,
    urls: &[String],
    body: &str,
) -> (Vec<String>, Vec<(String, String)>) {
    use serde_json::json;
    let mut errors = Vec::new();
    let mut tabs = Vec::new();
    for url in urls {
        match browser.tab(url) {
            Ok(session) => tabs.push((url, session)),
            Err(error) => errors.push((url.clone(), format!("{error:#}"))),
        }
    }
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut filled = Vec::new();
    while !tabs.is_empty() && Instant::now() < deadline {
        tabs.retain(|(url, session)| {
            let expression = format!(
                "{}({},{})",
                include_str!("steam_editor.js").trim(),
                json!(url),
                json!(body)
            );
            let result = browser.call(
                "Runtime.evaluate",
                json!({"expression":expression,"returnByValue":true}),
                Some(session),
            );
            match result {
                Ok(reply) => match reply["result"]["value"].as_str() {
                    Some("filled") => {
                        filled.push((*url).clone());
                        false
                    }
                    Some("existing") => {
                        errors.push(((*url).clone(), "В форме уже есть текст.".into()));
                        false
                    }
                    Some("too_long") => {
                        errors.push(((*url).clone(), "Текст длиннее лимита формы.".into()));
                        false
                    }
                    _ => true,
                },
                Err(error) => {
                    errors.push(((*url).clone(), format!("{error:#}")));
                    false
                }
            }
        });
        if !tabs.is_empty() {
            thread::sleep(Duration::from_millis(200));
        }
    }
    errors.extend(tabs.into_iter().map(|(url, _)| {
        (
            url.clone(),
            "Steam не показал доступную форму. Проверьте вход и права в группе.".into(),
        )
    }));
    (filled, errors)
}

fn groups_by_profile(
    targets: &[Target],
    profiles: &HashSet<Uuid>,
) -> (BTreeMap<Uuid, Vec<String>>, usize) {
    let mut groups = BTreeMap::<Uuid, Vec<String>>::new();
    let mut skipped = 0;
    for target in targets {
        match group(&target.url) {
            Ok(url) if profiles.contains(&target.profile) => {
                let urls = groups.entry(target.profile).or_default();
                if !urls.contains(&url) {
                    urls.push(url);
                }
            }
            _ => skipped += 1,
        }
    }
    (groups, skipped)
}

pub fn open_all(app: &App, targets: &[Target], body: &str) -> Result<usize> {
    ensure!(!targets.is_empty(), "Добавьте хотя бы одну группу Steam.");
    let profiles = profiles(&app.root)?;
    let known = profiles
        .iter()
        .filter_map(|profile| profile.id.parse().ok())
        .collect();
    let (groups, skipped) = groups_by_profile(targets, &known);
    let mut filled = 0;
    let mut errors = Vec::new();
    if skipped > 0 {
        errors.push(format!(
            "Пропущено групп с недоступным профилем или неверной ссылкой: {skipped}."
        ));
    }
    for (profile, urls) in groups {
        let links = urls.iter().map(String::as_str).collect::<Vec<_>>();
        let path = browser_profile(app, profile)?;
        match prepared_browser(&path) {
            Ok(mut browsers) => {
                let browser = browsers.get_mut(&path).expect("prepared browser");
                let (completed, failures) = fill_all(browser, &urls, body);
                filled += completed.len();
                for url in completed {
                    app.delivery(
                        "Steam",
                        &url,
                        "prepared",
                        "Форма заполнена. Публикация подтверждается в Steam.",
                        None,
                    );
                }
                for (url, detail) in failures {
                    app.delivery("Steam", &url, "failed", &detail, None);
                    errors.push(format!("{url} · {detail}"));
                }
            }
            Err(error) => {
                let label = profiles
                    .iter()
                    .find(|item| item.id == profile.to_string())
                    .map(|item| item.label.as_str())
                    .unwrap_or("Steam");
                let detail = match open(app, profile, &links) {
                    Ok(()) => format!(
                        "«{label}» · вкладки открыты. Для заполнения закройте окна этого профиля и запустите открытие заново."
                    ),
                    Err(fallback) => format!("«{label}» · {error:#}. {fallback:#}"),
                };
                for url in &urls {
                    app.delivery("Steam", url, "failed", &detail, None);
                }
                errors.push(detail);
            }
        }
    }
    ensure!(
        errors.is_empty(),
        "Заполнено форм Steam: {filled}. {}",
        errors.join(" ")
    );
    Ok(filled)
}

pub fn open_draft(app: &App, draft: i64) -> Result<()> {
    let db = store(&app.root)?;
    let (profile, url): (String, String) = db
        .query_row(
            "SELECT profile, url FROM drafts WHERE id = ?",
            [draft],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .context("Черновик Steam не найден.")?;
    open(app, profile.parse()?, &[&group(&url)?])
}

pub fn close_draft(app: &App, draft: i64) -> Result<()> {
    store(&app.root)?.execute("UPDATE drafts SET opened=1 WHERE id=?", [draft])?;
    app.refresh_steam()?;
    Ok(())
}

pub fn remove(app: &App, id: Uuid) -> Result<()> {
    let (_, browser) = chrome::executable()?;
    let profile = app
        .root
        .join("steam-browser")
        .join(browser)
        .join(id.to_string());
    if profile.exists() {
        let retired = profile.with_extension("removed");
        std::fs::rename(&profile, &retired)
            .context("Закройте окно этого профиля Steam и повторите удаление.")?;
        if let Err(error) = std::fs::remove_dir_all(&retired) {
            let _ = std::fs::rename(&retired, &profile);
            return Err(error).context("Закройте окно этого профиля Steam и повторите удаление.");
        }
    }
    store(&app.root)?.execute("DELETE FROM profiles WHERE id=?", [id.to_string()])?;
    app.refresh_steam()?;
    Ok(())
}

pub fn queue(app: &App, config: &Settings) -> Result<usize> {
    let mut db = store(&app.root)?;
    let transaction = db.transaction()?;
    let body = config.message();
    let fingerprint = format!("{:x}", Sha256::digest(body.as_bytes()));
    let created = chrono::Local::now().format("%d.%m.%Y %H:%M").to_string();
    let mut inserted = 0;
    let mut queued = Vec::new();
    for target in &config.steam_targets {
        let url = group(&target.url)?;
        let count = transaction.execute(
            "INSERT OR IGNORE INTO drafts (profile, url, body, fingerprint, created)
                SELECT id, ?, ?, ?, ? FROM profiles WHERE id=?",
            params![url, body, fingerprint, created, target.profile.to_string()],
        )?;
        inserted += count;
        if count > 0 {
            queued.push(url);
        }
    }
    transaction.commit()?;
    for url in queued {
        app.delivery(
            "Steam",
            &url,
            "draft",
            "Черновик доступен на вкладке «Таймер».",
            None,
        );
    }
    app.refresh_steam()?;
    Ok(inserted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_groups_only_in_their_assigned_profiles() {
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let removed = Uuid::new_v4();
        let targets = [
            (first, "https://steamcommunity.com/groups/trades"),
            (first, "https://steamcommunity.com/groups/trades/"),
            (second, "https://steamcommunity.com/groups/another/"),
            (
                first,
                "https://steamcommunity.com/groups/exchange/discussions/0",
            ),
            (removed, "https://steamcommunity.com/groups/old"),
            (second, "https://example.com/groups/not-steam"),
        ]
        .map(|(profile, url)| Target {
            profile,
            url: url.into(),
        });

        let (groups, skipped) = groups_by_profile(&targets, &HashSet::from([first, second]));

        assert_eq!(
            groups[&first],
            [
                "https://steamcommunity.com/groups/trades/",
                "https://steamcommunity.com/groups/exchange/discussions/0/",
            ]
        );
        assert_eq!(
            groups[&second],
            ["https://steamcommunity.com/groups/another/"]
        );
        assert_eq!(groups.len(), 2);
        assert_eq!(skipped, 2);
    }
}
