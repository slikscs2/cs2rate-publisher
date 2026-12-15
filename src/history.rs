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
