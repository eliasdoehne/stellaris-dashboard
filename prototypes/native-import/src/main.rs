//! Exploratory prototype, not for merging: import one slice of the timeline (countries,
//! country data and budget items) from save files straight into the dashboard's SQLite
//! database, with no Python involved, and time each stage.
//!
//! Usage: native-import <database with the dashboard's schema> <game name> <save>...

mod import;
mod parser;
mod value;

use std::io::Read;
use std::time::Instant;

use rusqlite::Connection;

fn read_gamestate(path: &str) -> String {
    let file = std::fs::File::open(path).expect("open save");
    let mut archive = zip::ZipArchive::new(file).expect("read zip");
    let mut entry = archive.by_name("gamestate").expect("gamestate in zip");
    let mut text = String::with_capacity(entry.size() as usize);
    entry.read_to_string(&mut text).expect("read gamestate");
    text
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (db, game, saves) = (&args[1], &args[2], &args[3..]);
    let mut conn = Connection::open(db).expect("open database");
    // as datamodel's engine does
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    conn.pragma_update(None, "synchronous", "NORMAL").unwrap();

    println!("save,gamestate_mb,unzip_ms,parse_ms,import_ms,free_ms,total_ms");
    let mut cache = None;
    for save in saves {
        let t0 = Instant::now();
        let t = Instant::now();
        let text = read_gamestate(save);
        let unzip = ms(t);

        let t = Instant::now();
        let tree = parser::parse_file(&text).expect("parse");
        let parse = ms(t);
        let parser::Value::Map(gs) = &tree else { panic!("gamestate is not a map") };

        let t = Instant::now();
        let cache = cache.get_or_insert_with(|| import::open_game(&conn, game, gs).expect("open game"));
        let tx = conn.transaction().unwrap();
        import::import_gamestate(&tx, cache, gs).expect("import");
        tx.commit().unwrap();
        let import = ms(t);

        let size_mb = text.len() as f64 / 1048576.0;
        let t = Instant::now();
        drop(tree);
        drop(text);
        let free = ms(t);
        let name = std::path::Path::new(save).file_name().unwrap().to_string_lossy();
        println!("{name},{size_mb:.1},{unzip:.0},{parse:.0},{import:.1},{free:.0},{:.0}", ms(t0));
    }
}
