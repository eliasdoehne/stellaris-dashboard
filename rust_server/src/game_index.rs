use crate::dates::days_to_date;
use crate::db::DbPool;
use crate::loc::Localizer;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

const MIN_SCAN_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    mtime_ns: i128,
    len: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StatKey {
    db: FileStamp,
    wal: Option<FileStamp>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GameSummary {
    pub game_id: String,
    pub game_date: String,
    pub latest_date_days: i64,
    pub num_saves: i64,
    pub country_name: String,
    pub difficulty: String,
    pub galaxy: String,
    pub last_updated: String,
}

struct CachedEntry {
    key: StatKey,
    summary: Option<GameSummary>,
}

struct Inner {
    entries: FxHashMap<String, CachedEntry>,
    order: Vec<String>,
    last_scan: Option<Instant>,
}

pub struct GameIndex {
    db_dir: PathBuf,
    db_pool: Arc<DbPool>,
    loc: Arc<Localizer>,
    inner: Mutex<Inner>,
}

fn system_time_ns(t: SystemTime) -> i128 {
    match t.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i128,
        Err(e) => -(e.duration().as_nanos() as i128),
    }
}

fn stat_file(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mtime_ns = meta.modified().map(system_time_ns).unwrap_or(0);
    Some(FileStamp {
        mtime_ns,
        len: meta.len(),
    })
}

fn stat_key(path: &Path) -> Option<StatKey> {
    let db = stat_file(path)?;
    let mut wal_os = path.as_os_str().to_os_string();
    wal_os.push("-wal");
    let wal = stat_file(Path::new(&wal_os));
    Some(StatKey { db, wal })
}

fn format_galaxy(template: Option<&str>, shape: Option<&str>) -> String {
    let t = template.unwrap_or("").trim();
    let s = shape.unwrap_or("").trim();
    let cap = |x: &str| {
        let mut c = x.chars();
        match c.next() {
            None => String::new(),
            Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        }
    };
    let clean = |x: &str| cap(&x.replace('_', " "));
    match (t.is_empty(), s.is_empty()) {
        (true, true) => "Unknown".into(),
        (false, true) => clean(t),
        (true, false) => clean(s),
        (false, false) => format!("{} {}", clean(t), clean(s)),
    }
}

fn format_difficulty(raw: Option<&str>) -> String {
    let s = raw.unwrap_or("ensign").replace('_', " ");
    let mut parts = Vec::new();
    for w in s.split_whitespace() {
        let mut c = w.chars();
        if let Some(f) = c.next() {
            parts.push(f.to_uppercase().collect::<String>() + c.as_str());
        }
    }
    if parts.is_empty() {
        "Ensign".into()
    } else {
        parts.join(" ")
    }
}

fn format_last_updated(raw: Option<&str>) -> String {
    let Some(s) = raw else {
        return String::new();
    };
    // SQLAlchemy stores DATETIME as "YYYY-MM-DD HH:MM:SS.ffffff"
    let s = s.trim();
    if s.len() >= 16 {
        let date = s[..10].replace('-', ".");
        let hm = &s[11..16];
        format!("{} {}", date, hm)
    } else {
        s.to_string()
    }
}

impl GameIndex {
    pub fn new(db_dir: PathBuf, db_pool: Arc<DbPool>, loc: Arc<Localizer>) -> Self {
        Self {
            db_dir,
            db_pool,
            loc,
            inner: Mutex::new(Inner {
                entries: FxHashMap::default(),
                order: Vec::new(),
                last_scan: None,
            }),
        }
    }

    pub fn refresh(&self) {
        self.refresh_with_interval(MIN_SCAN_INTERVAL);
    }

    pub fn force_refresh(&self) {
        self.refresh_with_interval(Duration::ZERO);
    }

    fn refresh_with_interval(&self, min_interval: Duration) {
        // Fast path: check throttle under lock without doing any disk or SQLite I/O.
        let snapshot_keys: FxHashMap<String, StatKey> = {
            let guard = self.inner.lock().unwrap();
            if let Some(last) = guard.last_scan {
                if last.elapsed() < min_interval {
                    return;
                }
            }
            guard
                .entries
                .iter()
                .map(|(k, v)| (k.clone(), v.key.clone()))
                .collect()
        };

        // Scan directory outside the lock.
        let mut found: Vec<(i128, String, StatKey)> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&self.db_dir) {
            for entry in rd.flatten() {
                let path = entry.path();
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if !name.ends_with(".db") {
                    continue;
                }
                let Some(key) = stat_key(&path) else {
                    continue;
                };
                let gid = name[..name.len() - 3].to_string();
                found.push((key.db.mtime_ns, gid, key));
            }
        }
        found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

        // Read changed/new DBs OUTSIDE the lock. Do not cache transient errors!
        let mut updates: Vec<(String, StatKey, Option<GameSummary>)> = Vec::new();
        let mut seen: FxHashSet<String> = FxHashSet::default();
        for (_mtime, gid, key) in &found {
            seen.insert(gid.clone());
            if snapshot_keys.get(gid) == Some(key) {
                continue;
            }
            match self.read_game(gid) {
                Ok(summary) => updates.push((gid.clone(), key.clone(), summary)),
                Err(e) => {
                    eprintln!("Warning: could not read database for game {}: {}", gid, e);
                    // Intentionally do NOT insert (key, None), so the next scan retries.
                }
            }
        }

        // Apply updates under lock.
        let mut guard = self.inner.lock().unwrap();
        for (gid, key, summary) in updates {
            guard.entries.insert(gid, CachedEntry { key, summary });
        }
        guard.entries.retain(|gid, _| seen.contains(gid));
        guard.order = found.into_iter().map(|(_, gid, _)| gid).collect();
        guard.last_scan = Some(Instant::now());
    }

    fn read_game(&self, game_id: &str) -> rusqlite::Result<Option<GameSummary>> {
        let conn = self.db_pool.checkout(game_id)?;
        let mut stmt = conn.prepare_cached(
            "SELECT g.player_country_name, g.db_difficulty, g.db_galaxy_template, g.db_galaxy_shape, g.db_last_updated, \
                    (SELECT MAX(date) FROM gamestate), \
                    (SELECT COUNT(*) FROM gamestate) \
             FROM game g LIMIT 1",
        )?;
        let mut rows = stmt.query([])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let latest_date: Option<i64> = row.get(5)?;
        let Some(latest_days) = latest_date else {
            return Ok(None); // game row exists, but 0 saves yet
        };
        let player_name: Option<String> = row.get(0)?;
        let difficulty: Option<String> = row.get(1)?;
        let galaxy_tpl: Option<String> = row.get(2)?;
        let galaxy_shape: Option<String> = row.get(3)?;
        let last_updated: Option<String> = row.get(4)?;
        let num_saves: i64 = row.get(6)?;

        let rendered_country = self
            .loc
            .render_name(player_name.as_deref().unwrap_or("Unknown name"));
        Ok(Some(GameSummary {
            game_id: game_id.to_string(),
            game_date: days_to_date(latest_days),
            latest_date_days: latest_days,
            num_saves,
            country_name: rendered_country,
            difficulty: format_difficulty(difficulty.as_deref()),
            galaxy: format_galaxy(galaxy_tpl.as_deref(), galaxy_shape.as_deref()),
            last_updated: format_last_updated(last_updated.as_deref()),
        }))
    }

    pub fn known_games(&self, prefix: &str) -> Vec<String> {
        self.refresh();
        let guard = self.inner.lock().unwrap();
        guard
            .order
            .iter()
            .filter(|g| g.starts_with(prefix))
            .cloned()
            .collect()
    }

    pub fn available_games(&self) -> Vec<GameSummary> {
        self.refresh();
        let guard = self.inner.lock().unwrap();
        guard
            .order
            .iter()
            .filter_map(|g| guard.entries.get(g).and_then(|e| e.summary.clone()))
            .collect()
    }

    pub fn available_game(&self, game_id: &str) -> Option<GameSummary> {
        self.refresh();
        let guard = self.inner.lock().unwrap();
        guard.entries.get(game_id).and_then(|e| e.summary.clone())
    }

    pub fn resolve_available(&self, prefix: &str) -> Option<GameSummary> {
        self.refresh();
        let guard = self.inner.lock().unwrap();
        for g in &guard.order {
            if g.starts_with(prefix) {
                if let Some(entry) = guard.entries.get(g) {
                    if let Some(summary) = &entry.summary {
                        return Some(summary.clone());
                    }
                }
                return None;
            }
        }
        None
    }

    pub fn resolve_known(&self, prefix: &str) -> Option<String> {
        self.known_games(prefix).into_iter().next()
    }
}
