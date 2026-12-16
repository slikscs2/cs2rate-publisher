use crate::{
    App, Settings,
    chrome::{self, Cdp},
    settings::{entries, facebook_group},
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    io::{BufReader, Read},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
use url::Url;

const STATUSES: [(&str, &str, &str); 4] = [
    ("published", "Объявление опубликовано", "success"),
    ("moderation", "Объявление на модерации", "moderation"),
    ("declined", "Объявление отклонено", "error"),
    ("removed", "Объявление удалено", "error"),
];

struct Delivery {
    identity: String,
    message: String,
    status: String,
    baseline: Option<Snapshot>,
}

type Snapshot = BTreeMap<String, Vec<String>>;

fn database(root: &Path) -> Result<Connection> {
    let db = Connection::open(root.join("facebook-submissions.sqlite3"))?;
    db.busy_timeout(Duration::from_secs(3))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS facebook_delivery (
            target TEXT NOT NULL, fingerprint TEXT NOT NULL, url TEXT NOT NULL,
            message TEXT NOT NULL, status TEXT NOT NULL, baseline TEXT,
            PRIMARY KEY (target, fingerprint)
        );
        DROP INDEX IF EXISTS facebook_one_open_per_group;
        CREATE TABLE IF NOT EXISTS pending (target TEXT PRIMARY KEY, url TEXT NOT NULL);",
    )?;
    Ok(db)
}

pub fn pending(root: &Path) -> Result<usize> {
    Ok(database(root)?
        .query_row(
            "SELECT COUNT(*) FROM (SELECT target FROM pending UNION
           SELECT target FROM facebook_delivery WHERE status IN ('unknown', 'moderation'))",
            [],
            |row| row.get::<_, i64>(0),
        )?
        .try_into()?)
}

fn normalized(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn python_json_string(value: &str) -> String {
    use std::fmt::Write;
    let mut encoded = String::new();
    for ch in serde_json::to_string(value)
        .expect("string serializes")
        .chars()
    {
        if (' '..='\u{7e}').contains(&ch) {
            encoded.push(ch);
        } else {
            for word in ch.encode_utf16(&mut [0; 2]) {
                write!(encoded, "\\u{word:04x}").expect("write string");
            }
        }
    }
    encoded
}

fn fingerprint(message: &str, images: &[PathBuf]) -> Result<String> {
    let mut hashes = Vec::new();
    for path in images {
        let mut digest = Sha256::new();
        let mut file = BufReader::new(std::fs::File::open(path)?);
        let mut buffer = vec![0; 1024 * 1024];
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            digest.update(&buffer[..count]);
        }
        hashes.push(format!("\"{:x}\"", digest.finalize()));
    }
    hashes.sort();
    let input = format!(
        "[{}, [{}]]",
        python_json_string(&normalized(message)),
        hashes.join(", ")
    );
    Ok(format!("{:x}", Sha256::digest(input)))
}

fn open_deliveries(root: &Path, group: &str) -> Result<Vec<Delivery>> {
    let db = database(root)?;
    let mut query = db.prepare(
        "SELECT fingerprint, message, status, baseline FROM facebook_delivery
          WHERE target = ? AND status IN ('unknown', 'moderation') ORDER BY rowid",
    )?;
    let rows = query.query_map([group], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?,
        ))
    })?;
    rows.map(|row| {
        let (identity, message, status, baseline) = row?;
        let baseline = baseline
            .map(|data| serde_json::from_str::<Option<Snapshot>>(&data))
            .transpose()?
            .flatten();
        Ok(Delivery {
            identity,
            message,
            status,
            baseline,
        })
    })
    .collect()
}

fn exists(root: &Path, group: &str, identity: &str) -> Result<bool> {
    Ok(database(root)?
        .query_row(
            "SELECT 1 FROM facebook_delivery WHERE target = ? AND fingerprint = ?",
            params![group, identity],
            |row| row.get::<_, i32>(0),
        )
        .optional()?
        .is_some())
}

fn claim(
    app: &App,
    group: &str,
    identity: &str,
    url: &Url,
    message: &str,
    baseline: Option<&Snapshot>,
) -> Result<bool> {
    let db = database(&app.root)?;
    let baseline = serde_json::to_string(&baseline)?;
    let inserted = db.execute(
        "INSERT OR IGNORE INTO facebook_delivery
           SELECT ?, ?, ?, ?, 'unknown', ?
            WHERE NOT EXISTS (SELECT 1 FROM facebook_delivery
                WHERE target = ? AND message = ? AND status IN ('unknown', 'moderation'))",
        params![
            group,
            identity,
            url.as_str(),
            message,
            baseline,
            group,
            message
        ],
    )? == 1;
    app.refresh_pending();
    Ok(inserted)
}

fn migrate(root: &Path, group: &str, identity: &str, message: &str) -> Result<()> {
    let mut db = database(root)?;
    let transaction = db.transaction()?;
    transaction.execute(
        "INSERT OR IGNORE INTO facebook_delivery
             SELECT target, ?, url, ?, 'unknown', NULL FROM pending WHERE target = ?",
        params![identity, message, group],
    )?;
    transaction.execute("DELETE FROM pending WHERE target = ?", [group])?;
    transaction.commit()?;
    Ok(())
}

fn record(
    app: &App,
    group: &str,
    identity: &str,
    url: &Url,
    state: &str,
    previous: &str,
) -> Result<()> {
    if state == previous {
        return Ok(());
    }
    let count = database(&app.root)?.execute(
        "UPDATE facebook_delivery SET status = ? WHERE target = ? AND fingerprint = ?
          AND status IN ('unknown', 'moderation')",
        params![state, group, identity],
    )?;
    if count > 0 {
        app.delivery("Facebook", url.as_str(), state, "", None);
        if let Some((_, label, level)) = STATUSES.iter().find(|(status, _, _)| *status == state) {
            app.emit(format!("Facebook · {label} · {url}"), level);
        }
    }
    app.refresh_pending();
    Ok(())
}

async fn inspect_command(
    page: &mut Cdp,
    action: &str,
    group: &str,
    owner: &str,
    message: &str,
    status: &str,
) -> Result<Value> {
    let params =
        json!({"action":action,"group":group,"owner":owner,"message":message,"status":status});
    page.eval(&format!(
        "({})({params})",
        include_str!("facebook_page.js").trim_end()
    ))
    .await
}

async fn wait_for(
    page: &mut Cdp,
    action: &str,
    group: &str,
    message: &str,
    seconds: u64,
) -> Result<bool> {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        if inspect_command(page, action, group, "", message, "").await? == true {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn open_group(page: &mut Cdp, url: &Url, group: &str) -> Result<String> {
    let reply = page
        .call("Page.navigate", json!({"url":url.as_str()}))
        .await?;
    ensure!(reply["errorText"].is_null(), "Не удалось открыть группу.");
    ensure!(
        wait_for(page, "ready", group, "", 12).await?,
        "Группа недоступна или требует входа. Проверьте ссылку и «Войти в Facebook»."
    );
    let reply = page
        .call("Network.getCookies", json!({"urls":[url.as_str()]}))
        .await?;
    let owner = reply["cookies"]
        .as_array()
        .and_then(|cookies| cookies.iter().find(|cookie| cookie["name"] == "c_user"))
        .and_then(|cookie| cookie["value"].as_str())
        .filter(|owner| !owner.is_empty() && owner.bytes().all(|c| c.is_ascii_digit()));
    Ok(owner
        .context("Войдите в Facebook, затем закройте окно браузера.")?
        .to_owned())
}

async fn snapshot(page: &mut Cdp, url: &Url, group: &str, message: &str) -> Result<Snapshot> {
    let owner = open_group(page, url, group).await?;
    let mut result = Snapshot::new();
    let feed = inspect_command(page, "feed", group, &owner, message, "").await?;
    if let Ok(feed) = serde_json::from_value(feed) {
        result.insert("feed".into(), feed);
    }
    if !wait_for(page, "activity", group, "", 2).await?
        && (!wait_for(page, "menu", group, "", 2).await?
            || !wait_for(page, "activity", group, "", 2).await?)
    {
        return Ok(result);
    }
    for (status, _, _) in STATUSES {
        if inspect_command(page, "tab", group, "", "", status).await? != true {
            continue;
        }
        let deadline = Instant::now() + Duration::from_millis(1800);
        loop {
            let rows = inspect_command(page, "rows", group, "", message, status).await?;
            if let Ok(rows) = serde_json::from_value(rows) {
                result.insert(status.into(), rows);
                break;
            }
            if Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(230)).await;
        }
    }
    Ok(result)
}

fn detect(before: Option<&Snapshot>, after: &Snapshot) -> Option<&'static str> {
    for (state, _, _) in STATUSES {
        let Some(current) = after.get(state).filter(|rows| !rows.is_empty()) else {
            continue;
        };
        let Some(before) = before else {
            return Some(state);
        };
        let previous = before.get(state);
        if current.iter().any(|id| {
            !id.is_empty()
                && !previous.is_some_and(|rows| rows.contains(id))
                && (previous.is_some() || before.values().any(|rows| rows.contains(id)))
        }) {
            return Some(state);
        }
        if previous.is_some_and(|rows| current.len() > rows.len()) {
            return Some(state);
        }
    }
    let feed = after.get("feed")?;
    if feed.iter().any(|id| {
        !id.is_empty()
            && (before.is_none()
                || before
                    .and_then(|rows| rows.get("feed"))
                    .is_some_and(|known| !known.contains(id)))
    }) {
        return Some("published");
    }
    None
}

async fn upload(page: &mut Cdp, group: &str, images: &[PathBuf]) -> Result<()> {
    let mut files = Vec::new();
    for path in images {
        let canonical = std::fs::canonicalize(path)?;
        let value = canonical
            .to_str()
            .context("Путь к изображению недоступен.")?;
        files.push(value.strip_prefix("\\\\?\\").unwrap_or(value).to_owned());
    }
    let _ = inspect_command(page, "photo", group, "", "", "").await?;
    ensure!(
        wait_for(page, "file", group, "", 10).await?,
        "Facebook не открыл загрузку изображений."
    );
    let document = page.call("DOM.getDocument", json!({})).await?;
    let found = page.call("DOM.querySelector", json!({
        "nodeId": document["root"]["nodeId"], "selector": "input[type=file][data-cs2-upload=true]",
    })).await?;
    let node = found["nodeId"]
        .as_i64()
        .filter(|id| *id != 0)
        .context("Поле загрузки исчезло.")?;
    page.call(
        "DOM.setFileInputFiles",
        json!({"nodeId":node,"files":files}),
    )
    .await?;
    Ok(())
}

async fn publish(
    app: &App,
    page: &mut Cdp,
    group: &str,
    url: &Url,
    identity: &str,
    config: &Settings,
) -> Result<()> {
    let message = config.message();
    let initial = snapshot(page, url, group, &message).await?;
    if let Some(status) = detect(None, &initial) {
        if claim(app, group, identity, url, &message, None)? {
            record(app, group, identity, url, status, "unknown")?;
        }
        return Ok(());
    }
    let owner = open_group(page, url, group).await?;
    ensure!(
        wait_for(page, "start", group, "", 12).await?,
        "Facebook не показывает форму публикации."
    );
    ensure!(
        wait_for(page, "edit", group, "", 12).await?,
        "Facebook не показывает поле для объявления."
    );
    page.call("Input.insertText", json!({"text":message}))
        .await?;
    if !config.images.is_empty() {
        upload(page, group, &config.images).await?;
    }
    ensure!(
        wait_for(page, "submit-ready", group, &message, 25).await?,
        "Facebook не подготовил кнопку публикации."
    );
    if !claim(app, group, identity, url, &message, Some(&initial))? {
        return Ok(());
    }
    app.delivery(
        "Facebook",
        url.as_str(),
        "unknown",
        "Начата отправка. Ожидается подтверждение Facebook.",
        None,
    );
    if inspect_command(page, "submit", group, "", &message, "").await? != true {
        bail!("Нажатие не подтверждено. Запись сохранена для проверки.");
    }
    let deadline = Instant::now() + Duration::from_secs(12);
    while Instant::now() < deadline {
        let notice = inspect_command(page, "notice", group, "", "", "").await?;
        if let Some(status) = notice.as_str().filter(|s| !s.is_empty()) {
            if status == "failed" {
                bail!("Facebook сообщил об ошибке. Запись сохранена для проверки.");
            }
            record(app, group, identity, url, status, "unknown")?;
            return Ok(());
        }
        let feed = inspect_command(page, "feed", group, &owner, &message, "").await?;
        if let Ok(feed) = serde_json::from_value(feed) {
            if let Some(status) = detect(Some(&initial), &Snapshot::from([("feed".into(), feed)])) {
                record(app, group, identity, url, status, "unknown")?;
                return Ok(());
            }
        }
        tokio::time::sleep(Duration::from_millis(350)).await;
    }
    let after = snapshot(page, url, group, &message).await?;
    if let Some(status) = detect(Some(&initial), &after) {
        record(app, group, identity, url, status, "unknown")?;
    } else {
        app.emit(
            format!("Facebook · результат ещё не подтверждён, проверка продолжится · {url}"),
            "info",
        );
    }
    Ok(())
}

pub async fn login(app: &App, cancel: &CancellationToken) -> Result<()> {
    let profile = app.profile()?;
    let mut browser = chrome::launch(&profile, &["https://www.facebook.com/"])?;
    app.emit(
        "Войдите в Facebook в открывшемся браузере, затем закройте его окно.",
        "info",
    );
    tokio::select! {
        _ = cancel.cancelled() => { let _ = browser.kill().await; return Ok(()); },
        status = browser.wait() => {
            ensure!(status?.success(), "Окно Facebook закрылось с ошибкой.");
        }
    }
    let mut page = Cdp::open(&profile).await?;
    let signed_in = async {
        let cookies = page
            .call(
                "Network.getCookies",
                json!({"urls":["https://www.facebook.com/"]}),
            )
            .await?;
        Ok::<bool, anyhow::Error>(
            cookies["cookies"]
                .as_array()
                .is_some_and(|cookies| cookies.iter().any(|cookie| cookie["name"] == "c_user")),
        )
    }
    .await;
    page.close().await;
    ensure!(signed_in?, "Сеанс Facebook не найден. Повторите вход.");
    app.emit("Вход в Facebook выполнен.", "success");
    Ok(())
}

pub async fn run(
    app: &App,
    config: &Settings,
    verify_only: bool,
    cancel: &CancellationToken,
) -> Result<()> {
    let targets = entries(&config.facebook)
        .into_iter()
        .map(facebook_group)
        .collect::<Result<Vec<_>>>()?;
    let mut work = Vec::new();
    let mut seen = HashSet::new();
    let legacy_pending: bool =
        database(&app.root)?
            .query_row("SELECT EXISTS(SELECT 1 FROM pending)", [], |row| row.get(0))?;
    let identity = if !verify_only || legacy_pending {
        let message = config.message();
        let images = config.images.clone();
        match tokio::task::spawn_blocking(move || fingerprint(&message, &images)).await? {
            Ok(identity) => Some(identity),
            Err(error) => {
                app.emit(
                    format!("Facebook · один из файлов объявления недоступен · {error:#}"),
                    "error",
                );
                None
            }
        }
    } else {
        None
    };
    for (url, group) in targets {
        if !seen.insert(group.clone()) {
            continue;
        }
        if let Some(identity) = &identity {
            migrate(&app.root, &group, identity, &config.message())?;
        }
        let deliveries = open_deliveries(&app.root, &group)?;
        let can_publish = if let Some(identity) = identity.as_ref().filter(|_| !verify_only) {
            let duplicate = exists(&app.root, &group, identity)?
                || deliveries
                    .iter()
                    .any(|d| normalized(&d.message) == normalized(&config.message()));
            if duplicate && deliveries.is_empty() {
                app.emit(
                    format!("Facebook · это объявление уже обработано · {url}"),
                    "info",
                );
            }
            !duplicate
        } else {
            false
        };
        if can_publish || !deliveries.is_empty() {
            work.push((url, group, can_publish, deliveries));
        }
    }
    if work.is_empty() {
        return Ok(());
    }
    let profile = app.profile()?;
    let mut page = tokio::select! {
        _ = cancel.cancelled() => return Ok(()),
        result = Cdp::open(&profile) => match result {
            Ok(page) => page,
            Err(error) => {
                for (url, _, can_publish, _) in &work {
                    if *can_publish {
                        app.delivery("Facebook", url.as_str(), "failed", &format!("{error:#}"), Some(config));
                    }
                }
                return Err(error);
            }
        },
    };
    tokio::select! {
        _ = cancel.cancelled() => (),
        _ = async {
            for (url, group, can_publish, deliveries) in work {
                if let Some(identity) = identity.as_ref().filter(|_| can_publish) {
                    if let Err(error) = publish(app, &mut page, &group, &url, identity, config).await {
                        if matches!(exists(&app.root, &group, identity), Ok(false)) {
                            app.delivery("Facebook", url.as_str(), "failed", &format!("{error:#}"), Some(config));
                        }
                        app.emit(format!("Facebook · {url} · {error:#}"), "error");
                    }
                }
                for delivery in deliveries {
                    let result = snapshot(&mut page, &url, &group, &delivery.message).await
                        .and_then(|after| {
                            if let Some(state) = detect(delivery.baseline.as_ref(), &after) {
                                record(app, &group, &delivery.identity, &url, state, &delivery.status)?;
                            }
                            Ok(())
                        });
                    if let Err(error) = result { app.emit(format!("Facebook · проверка продолжится · {url} · {error:#}"), "error"); }
                }
            }
        } => (),
    }
    page.close().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_preserves_existing_cyrillic_records() {
        assert_eq!(
            fingerprint(" Тест 🧤\n объявление  ", &[]).unwrap(),
            "f77ea589566c6dbbcd775a01ee20e2e64d99f3c34f197a1d4bf4367169238d33"
        );
    }

    #[test]
    fn follows_post_as_it_leaves_moderation() {
        let before = Snapshot::from([
            ("published".into(), vec!["1".into()]),
            ("moderation".into(), vec!["2".into()]),
        ]);
        assert_eq!(detect(Some(&before), &before), None);
        let after = Snapshot::from([("published".into(), vec!["1".into(), "2".into()])]);
        assert_eq!(detect(Some(&before), &after), Some("published"));
    }

    #[test]
    fn migrates_old_pending_table_once() {
        let root = tempfile::tempdir().unwrap();
        let group = "/groups/test";
        let url = "https://www.facebook.com/groups/test/";
        database(root.path())
            .unwrap()
            .execute("INSERT INTO pending VALUES (?, ?)", [group, url])
            .unwrap();
        for _ in 0..2 {
            migrate(root.path(), group, "identity", "old").unwrap();
        }
        let open = open_deliveries(root.path(), group).unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(
            (&*open[0].identity, &*open[0].status),
            ("identity", "unknown")
        );
        assert_eq!(pending(root.path()).unwrap(), 1);
    }
}
