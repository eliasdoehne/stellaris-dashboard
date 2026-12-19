//! Read-only SQLite galaxy map loader + pure-Rust Voronoi builder.

use rustc_hash::{FxHashMap, FxHashSet};

use crate::serving::open_readonly;
use crate::serving::voronoi::{build_voronoi, round1};

pub struct RawGalaxyMap {
    pub raw_names: Vec<String>,
    pub sysids: Vec<i64>,
    pub xy: Vec<f64>,
    pub verts: Vec<f64>,
    pub terr: Vec<Vec<usize>>,
    pub ridges: Vec<i32>,
    pub lanes: Vec<usize>,
    pub own: Vec<Vec<Option<i64>>>,
    pub cur: Vec<Option<i64>>,
    /// Visible countries referenced by `own` or `cur`: `(country_id, country_id_in_game, raw_name)`.
    pub visible_countries: Vec<(i64, i64, String)>,
}

struct SystemRow {
    system_id: i64,
    #[allow(dead_code)]
    id_in_game: i64,
    name: String,
    pos_x: f64,
    pos_y: f64,
    country_id: Option<i64>,
}

/// Load a campaign's galaxy geometry, hyperlanes, ownership intervals, and visible country metadata.
pub fn load_galaxy_map_raw(db_path: &str, show_everything: bool) -> Result<RawGalaxyMap, String> {
    let conn = open_readonly(db_path).map_err(|e| format!("open galaxy db: {e}"))?;
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| format!("begin galaxy tx: {e}"))?;

    // Systems ordered by in-game ID (matches galaxy_payload.build_payload).
    let mut systems: Vec<SystemRow> = Vec::new();
    {
        let mut stmt = tx
            .prepare_cached(
                "SELECT system_id, system_id_in_game, name, coordinate_x, coordinate_y, country_id \
                 FROM system ORDER BY system_id_in_game ASC, system_id ASC",
            )
            .map_err(|e| format!("prepare systems: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                let x = r.get::<_, Option<f64>>(3)?.unwrap_or(0.0);
                let y = r.get::<_, Option<f64>>(4)?.unwrap_or(0.0);
                Ok(SystemRow {
                    system_id: r.get(0)?,
                    id_in_game: r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                    name: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    pos_x: -x,
                    pos_y: -y,
                    country_id: r.get(5)?,
                })
            })
            .map_err(|e| format!("query systems: {e}"))?;
        for row in rows {
            systems.push(row.map_err(|e| format!("read system: {e}"))?);
        }
    }

    let n = systems.len();
    let mut sys_idx_by_db_id: FxHashMap<i64, usize> = FxHashMap::with_capacity_and_hasher(n, Default::default());
    let mut coords: Vec<(f64, f64)> = Vec::with_capacity(n);
    let mut raw_names: Vec<String> = Vec::with_capacity(n);
    let mut sysids: Vec<i64> = Vec::with_capacity(n);
    let mut xy: Vec<f64> = Vec::with_capacity(n * 2);
    for (i, s) in systems.iter().enumerate() {
        sys_idx_by_db_id.insert(s.system_id, i);
        coords.push((s.pos_x, s.pos_y));
        raw_names.push(s.name.clone());
        sysids.push(s.system_id);
        xy.push(round1(s.pos_x));
        xy.push(round1(s.pos_y));
    }

    let vor = build_voronoi(&coords);

    // Undirected deduplicated hyperlanes (matches networkx.Graph edge set).
    let mut lane_set: FxHashSet<(usize, usize)> = FxHashSet::default();
    let mut lanes: Vec<usize> = Vec::new();
    {
        let mut stmt = tx
            .prepare_cached("SELECT system_one_id, system_two_id FROM hyperlane")
            .map_err(|e| format!("prepare hyperlanes: {e}"))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
            .map_err(|e| format!("query hyperlanes: {e}"))?;
        for row in rows {
            let (s1, s2) = row.map_err(|e| format!("read hyperlane: {e}"))?;
            if let (Some(&i1), Some(&i2)) = (sys_idx_by_db_id.get(&s1), sys_idx_by_db_id.get(&s2)) {
                let edge = if i1 <= i2 { (i1, i2) } else { (i2, i1) };
                if lane_set.insert(edge) {
                    lanes.push(i1);
                    lanes.push(i2);
                }
            }
        }
    }

    // Countries.
    struct CountryRow {
        db_id: i64,
        key: i64,
        name: String,
        shown: bool,
    }
    let mut countries: Vec<CountryRow> = Vec::new();
    let mut key_by_db_id: FxHashMap<i64, i64> = FxHashMap::default();
    {
        let mut stmt = tx
            .prepare_cached(
                "SELECT country_id, country_id_in_game, country_name, is_player, first_player_contact_date \
                 FROM country ORDER BY country_id ASC",
            )
            .map_err(|e| format!("prepare countries: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                let db_id: i64 = r.get(0)?;
                let key: i64 = r.get::<_, Option<i64>>(1)?.unwrap_or(0);
                let name: String = r.get::<_, Option<String>>(2)?.unwrap_or_default();
                let is_player: bool = r.get::<_, Option<bool>>(3)?.unwrap_or(false);
                let contact: Option<i64> = r.get(4)?;
                Ok(CountryRow {
                    db_id,
                    key,
                    name,
                    shown: show_everything || is_player || contact.is_some(),
                })
            })
            .map_err(|e| format!("query countries: {e}"))?;
        for row in rows {
            let c = row.map_err(|e| format!("read country: {e}"))?;
            key_by_db_id.insert(c.db_id, c.key);
            countries.push(c);
        }
    }

    // Ownership intervals sorted identically to galaxy_payload.build_payload.
    let mut own: Vec<Vec<Option<i64>>> = vec![Vec::new(); n];
    let mut referenced: FxHashSet<i64> = FxHashSet::default();
    {
        let mut stmt = tx
            .prepare_cached(
                "SELECT system_id, start_date_days, end_date_days, owner_country_id \
                 FROM system_ownership \
                 ORDER BY system_id ASC, start_date_days ASC, system_ownership_id ASC",
            )
            .map_err(|e| format!("prepare ownership: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                ))
            })
            .map_err(|e| format!("query ownership: {e}"))?;
        for row in rows {
            let (sys_id, start_d, end_d, owner_db_id) =
                row.map_err(|e| format!("read ownership: {e}"))?;
            let Some(&i) = sys_idx_by_db_id.get(&sys_id) else {
                continue;
            };
            let key = owner_db_id.and_then(|id| key_by_db_id.get(&id).copied());
            own[i].push(start_d);
            own[i].push(end_d);
            own[i].push(key);
            if let Some(k) = key {
                referenced.insert(k);
            }
        }
    }

    let mut cur: Vec<Option<i64>> = vec![None; n];
    for (i, s) in systems.iter().enumerate() {
        let key = s.country_id.and_then(|id| key_by_db_id.get(&id).copied());
        cur[i] = key;
        if let Some(k) = key {
            referenced.insert(k);
        }
    }

    let visible_countries: Vec<(i64, i64, String)> = countries
        .into_iter()
        .filter(|c| c.shown && referenced.contains(&c.key))
        .map(|c| (c.db_id, c.key, c.name))
        .collect();

    Ok(RawGalaxyMap {
        raw_names,
        sysids,
        xy,
        verts: vor.verts,
        terr: vor.terr,
        ridges: vor.ridges,
        lanes,
        own,
        cur,
        visible_countries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn create_test_db() -> String {
        let path = std::env::temp_dir().join(format!(
            "sd_galaxy_test_{}_{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path_str = path.to_string_lossy().to_string();
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE country (
                country_id INTEGER PRIMARY KEY,
                country_id_in_game INTEGER,
                country_name TEXT,
                is_player INTEGER,
                first_player_contact_date INTEGER
            );
            CREATE TABLE system (
                system_id INTEGER PRIMARY KEY,
                system_id_in_game INTEGER,
                name TEXT,
                coordinate_x REAL,
                coordinate_y REAL,
                country_id INTEGER
            );
            CREATE TABLE hyperlane (
                system_one_id INTEGER,
                system_two_id INTEGER
            );
            CREATE TABLE system_ownership (
                system_ownership_id INTEGER PRIMARY KEY,
                system_id INTEGER,
                start_date_days INTEGER,
                end_date_days INTEGER,
                owner_country_id INTEGER
            );
            INSERT INTO country VALUES (1, 7, 'Alpha', 1, 0);
            INSERT INTO country VALUES (2, 8, 'Beta', 0, NULL);
            INSERT INTO system VALUES (10, 1003, 'SysB', 100.0, 0.0, 1);
            INSERT INTO system VALUES (20, 1000, 'SysA', -100.0, 0.0, 2);
            INSERT INTO system VALUES (30, 1006, 'SysC', 0.0, 100.0, NULL);
            INSERT INTO system VALUES (40, 1009, 'SysD', 0.0, -100.0, NULL);
            INSERT INTO hyperlane VALUES (10, 20);
            INSERT INTO hyperlane VALUES (20, 10);
            INSERT INTO hyperlane VALUES (20, 30);
            INSERT INTO system_ownership VALUES (1, 10, 0, 150, 1);
            INSERT INTO system_ownership VALUES (2, 20, 50, 100, 2);",
        )
        .unwrap();
        path_str
    }

    #[test]
    fn loads_sorted_systems_deduped_lanes_and_visibility() {
        let path = create_test_db();
        let hidden = load_galaxy_map_raw(&path, false).unwrap();
        let all = load_galaxy_map_raw(&path, true).unwrap();
        let _ = std::fs::remove_file(&path);

        assert_eq!(hidden.raw_names, vec!["SysA", "SysB", "SysC", "SysD"]);
        assert_eq!(hidden.sysids, vec![20, 10, 30, 40]);
        assert_eq!(hidden.lanes.len(), 4); // duplicate reversed (20, 10) deduped
        assert_eq!(hidden.visible_countries.len(), 1);
        assert_eq!(hidden.visible_countries[0].1, 7);
        assert_eq!(all.visible_countries.len(), 2);
        assert_eq!(hidden.own[1], vec![Some(0), Some(150), Some(7)]);
        assert_eq!(hidden.cur[0], Some(8));
        assert_eq!(hidden.cur[1], Some(7));
        assert!(!hidden.ridges.is_empty());
        assert!(hidden
            .ridges
            .chunks_exact(4)
            .all(|c| !(c[0] == -1 && c[1] == -1)));
    }
}
