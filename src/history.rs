use anyhow::Result;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::Path;

fn database(root: &Path) -> Result<Connection> {
    let db = Connection::open(root.join("publisher-history.sqlite3"))?;
    db.busy_timeout(std::time::Duration::from_secs(2))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS events (
        id INTEGER PRIMARY KEY, time TEXT NOT NULL, message TEXT NOT NULL, kind TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS deliveries (
        id TEXT PRIMARY KEY, platform TEXT NOT NULL, target TEXT NOT NULL, time TEXT NOT NULL,
        status TEXT NOT NULL, detail TEXT NOT NULL, payload TEXT, UNIQUE(platform,target)
    )",
    )?;
    Ok(db)
}

pub fn load(root: &Path) -> Result<VecDeque<Value>> {
    let db = database(root)?;
    let mut list = db.prepare(
        "SELECT time, message, kind FROM (SELECT * FROM events ORDER BY id DESC LIMIT 250) ORDER BY id",
    )?;
    let rows = list.query_map([], |row| {
        Ok(json!({
            "time": row.get::<_, String>(0)?, "message": row.get::<_, String>(1)?,
            "kind": row.get::<_, String>(2)?,
        }))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn write(root: &Path, time: &str, message: &str, kind: &str) -> Result<()> {
    let db = database(root)?;
    db.execute(
        "INSERT INTO events(time, message, kind) VALUES (?, ?, ?)",
        params![time, message, kind],
    )?;
    db.execute(
        "DELETE FROM events WHERE id <= (SELECT MAX(id)-250 FROM events)",
        [],
    )?;
    Ok(())
}

pub fn deliveries(root: &Path) -> Result<Vec<Value>> {
    let db = database(root)?;
    let mut list = db.prepare(
        "SELECT id, platform, target, time, status, detail, payload IS NOT NULL
        FROM deliveries ORDER BY rowid DESC LIMIT 250",
    )?;
    let rows = list.query_map([], |row| {
        Ok(json!({
            "id":row.get::<_, String>(0)?, "platform":row.get::<_, String>(1)?,
            "target":row.get::<_, String>(2)?, "time":row.get::<_, String>(3)?,
            "status":row.get::<_, String>(4)?, "detail":row.get::<_, String>(5)?,
            "retry":row.get::<_, bool>(6)?,
        }))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn record(
    root: &Path,
    platform: &str,
    target: &str,
    status: &str,
    detail: &str,
    draft: Option<&crate::Settings>,
) -> Result<()> {
    let db = database(root)?;
    let time = chrono::Local::now().format("%d.%m.%Y %H:%M:%S").to_string();
    let payload = draft
        .map(|config| serde_json::to_string(&crate::campaigns::clean(config.clone())))
        .transpose()?;
    db.execute("INSERT OR REPLACE INTO deliveries(id,platform,target,time,status,detail,payload) VALUES(?,?,?,?,?,?,?)",
        params![uuid::Uuid::new_v4().to_string(), platform, target, time, status, detail, payload])?;
    Ok(())
}

pub fn retry(root: &Path, id: &str) -> Result<(String, String, crate::Settings)> {
    let db = database(root)?;
    let (platform, target, payload): (String, String, String) = db
        .query_row(
            "SELECT platform,target,payload FROM deliveries WHERE id=? AND payload IS NOT NULL",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(|error| {
            if matches!(error, rusqlite::Error::QueryReturnedNoRows) {
                anyhow::anyhow!("Эта отправка не доступна для безопасного повтора.")
            } else {
                error.into()
            }
        })?;
    Ok((platform, target, serde_json::from_str(&payload)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_failure_before_sending_can_be_retried() {
        let root = tempfile::tempdir().unwrap();
        let config = crate::Settings {
            ad: "Обмен".into(),
            api: "12345".into(),
            hash: "fixture-secret".into(),
            ..Default::default()
        };
        record(
            root.path(),
            "Telegram",
            "@test",
            "failed",
            "Не найден чат.",
            Some(&config),
        )
        .unwrap();
        let rows = deliveries(root.path()).unwrap();
        let id = rows[0]["id"].as_str().unwrap();
        let (platform, target, draft) = retry(root.path(), id).unwrap();
        assert_eq!(
            (platform.as_str(), target.as_str(), draft.ad.as_str()),
            ("Telegram", "@test", "Обмен")
        );
        assert!(draft.api.is_empty() && draft.hash.is_empty());
        record(
            root.path(),
            "Telegram",
            "@test",
            "unknown",
            "Начата отправка.",
            None,
        )
        .unwrap();
        assert!(retry(root.path(), id).is_err());
        assert_eq!(deliveries(root.path()).unwrap()[0]["retry"], false);
    }
}
