//! Task history on this computer (PRD section 15). It holds the time, which
//! level did the work, action types, a count and the result. Never the
//! command, typed text, window titles or pictures.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, params};
use serde::Serialize;

use crate::prompt::Who;
use crate::types::{Error, Result};

/// Older tasks are removed.
const KEEP: i64 = 1000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub enum Level {
    #[default]
    #[serde(rename = "Built-in")]
    BuiltIn,
    #[serde(rename = "Local AI")]
    Local,
    #[serde(rename = "Cloud AI")]
    Cloud,
}

impl Level {
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::BuiltIn => "Built-in",
            Self::Local => "Local AI",
            Self::Cloud => "Cloud AI",
        }
    }
}

/// What one task did. What is saved are only fixed words, so nothing
/// private fits in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    pub level: Level,
    pub kinds: Vec<&'static str>,
    pub result: &'static str,
    /// Which AI helped last. It is shown, but not saved.
    pub by: Option<Who>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Row {
    pub id: i64,
    /// Seconds since 1970, UTC.
    pub time: i64,
    pub level: String,
    pub actions: String,
    pub count: i64,
    pub result: String,
}

pub struct History(Connection);

fn failed(_: rusqlite::Error) -> Error {
    Error::failed("the history file could not be used. Close Hukum and try again.")
}

impl History {
    /// `%LOCALAPPDATA%\Hukum\history.db`
    pub fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("LOCALAPPDATA")?;
        Some(Path::new(&base).join("Hukum").join("history.db"))
    }

    pub fn open(path: &Path) -> Result<Self> {
        if let Some(folder) = path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        Self::prepare(Connection::open(path).map_err(failed)?)
    }

    fn prepare(db: Connection) -> Result<Self> {
        db.execute_batch(
            // Deleted rows are overwritten, not just marked as free.
            "PRAGMA secure_delete = ON;
             CREATE TABLE IF NOT EXISTS tasks (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 time INTEGER NOT NULL,
                 level TEXT NOT NULL,
                 actions TEXT NOT NULL,
                 count INTEGER NOT NULL,
                 result TEXT NOT NULL
             );",
        )
        .map_err(failed)?;
        Ok(Self(db))
    }

    pub fn add(&self, task: &Summary) -> Result<()> {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |t| t.as_secs() as i64);
        let mut kinds: Vec<&str> = Vec::new();
        for kind in &task.kinds {
            if !kinds.contains(kind) {
                kinds.push(kind);
            }
        }
        self.0
            .execute(
                "INSERT INTO tasks (time, level, actions, count, result)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    time,
                    task.level.word(),
                    kinds.join(", "),
                    task.kinds.len() as i64,
                    task.result
                ],
            )
            .map_err(failed)?;
        self.0
            .execute(
                "DELETE FROM tasks WHERE id <= (SELECT MAX(id) FROM tasks) - ?1",
                [KEEP],
            )
            .map_err(failed)?;
        Ok(())
    }

    /// Newest first.
    pub fn list(&self) -> Result<Vec<Row>> {
        let mut query = self
            .0
            .prepare("SELECT id, time, level, actions, count, result FROM tasks ORDER BY id DESC")
            .map_err(failed)?;
        let rows = query
            .query_map([], |row| {
                Ok(Row {
                    id: row.get(0)?,
                    time: row.get(1)?,
                    level: row.get(2)?,
                    actions: row.get(3)?,
                    count: row.get(4)?,
                    result: row.get(5)?,
                })
            })
            .map_err(failed)?;
        rows.collect::<rusqlite::Result<_>>().map_err(failed)
    }

    pub fn delete(&self, id: i64) -> Result<()> {
        self.0
            .execute("DELETE FROM tasks WHERE id = ?1", [id])
            .map_err(failed)?;
        Ok(())
    }

    pub fn delete_all(&self) -> Result<()> {
        self.0.execute("DELETE FROM tasks", []).map_err(failed)?;
        self.0.execute_batch("VACUUM").map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history() -> History {
        History::prepare(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn task(kinds: &[&'static str]) -> Summary {
        Summary {
            level: Level::Cloud,
            kinds: kinds.to_vec(),
            result: "done",
            by: None,
        }
    }

    #[test]
    fn tasks_are_kept_newest_first() {
        let history = history();
        history.add(&task(&["open app"])).unwrap();
        history.add(&task(&["click", "type", "click"])).unwrap();
        let rows = history.list().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            (rows[0].actions.as_str(), rows[0].count),
            ("click, type", 3)
        );
        assert_eq!(rows[0].level, "Cloud AI");
        assert!(rows[0].time > 1_700_000_000);
    }

    #[test]
    fn deleting_removes_one_or_all() {
        let history = history();
        for _ in 0..3 {
            history.add(&task(&["click"])).unwrap();
        }
        let id = history.list().unwrap()[1].id;
        history.delete(id).unwrap();
        let left = history.list().unwrap();
        assert!(left.len() == 2 && left.iter().all(|r| r.id != id));
        history.delete_all().unwrap();
        assert!(history.list().unwrap().is_empty());
    }

    #[test]
    fn deleted_tasks_are_gone_from_the_file() {
        let folder = std::env::temp_dir().join(format!("hukum-history-{}", std::process::id()));
        let path = folder.join("history.db");
        let history = History::open(&path).unwrap();
        history.add(&task(&["findable-word"])).unwrap();
        let has = || {
            let bytes = std::fs::read(&path).unwrap();
            bytes.windows(13).any(|w| w == b"findable-word")
        };
        assert!(has());
        history.delete_all().unwrap();
        assert!(!has());
        drop(history);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
