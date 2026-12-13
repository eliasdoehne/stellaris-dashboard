//! Native parser benchmark, memory profiler, and 0-diff correctness harness.
//!
//! Modes:
//!   time  --iters N --reps nom,tape <saves...>
//!   mem   <rep> <save>
//!   check [--threads N] <saves...>
//!   par   --rep <rep> --threads N <saves...>
//!   unzip [--iters N] <saves...>

mod alloc;
mod workload;

use std::path::{Path, PathBuf};
use std::time::Instant;

use rust_parser::convert::{diff_values, tape_to_nom_value};
use rust_parser::doc::NomDoc;
use rust_parser::extract::{
    extract_direct, extract_from_doc, unzip_and_extract_pipeline_direct,
};
use rust_parser::file_io::load_save_content;
use rust_parser::parallel_tape::{
    parallel_tape_to_nom_value, parse_parallel_from_padded, unzip_and_parse_pipeline,
};
use rust_parser::parser::parse_file;
use rust_parser::tape::{parse_tape, parse_tape_reuse, TapeEntry, TapeView};
use rust_parser::zip_io::{inflate_entry_zlib_rs, PaddedBytes};

use crate::alloc::{live_bytes, peak_bytes, peak_rss_bytes, reset_peak, CountingAlloc};
use crate::workload::run_workload;

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("Usage:");
        eprintln!("  native_bench time  [--iters N] [--reps nom,tape] <saves...>");
        eprintln!("  native_bench mem   <nom|tape> <save>");
        eprintln!("  native_bench check [--threads N] <saves...>");
        eprintln!("  native_bench par   --rep <nom|tape> [--threads N] <saves...>");
        eprintln!("  native_bench unzip [--iters N] <saves...>");
        std::process::exit(1);
    }

    match args[0].as_str() {
        "time" => cmd_time(&args[1..]),
        "mem" => cmd_mem(&args[1..]),
        "check" => cmd_check(&args[1..]),
        "par" => cmd_par(&args[1..]),
        "unzip" => cmd_unzip(&args[1..]),
        "full" => cmd_full(&args[1..]),
        other => {
            eprintln!("Unknown command: {other}");
            std::process::exit(1);
        }
    }
}

fn save_label(p: &Path) -> String {
    let parent = p
        .parent()
        .and_then(|x| x.file_name())
        .and_then(|x| x.to_str())
        .unwrap_or("");
    let file = p.file_name().and_then(|x| x.to_str()).unwrap_or("");
    format!("{parent}/{file}")
}

fn cmd_unzip(args: &[String]) {
    let mut iters = 5usize;
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--iters" && i + 1 < args.len() {
            iters = args[i + 1].parse().unwrap();
            i += 2;
        } else {
            files.push(PathBuf::from(&args[i]));
            i += 1;
        }
    }

    println!(
        "{:<58} {:>8} {:>10} {:>10} {:>10}",
        "Save", "TextMB", "zip_old", "zlib_rs", "no_crc"
    );
    for path in &files {
        let zip_bytes = std::fs::read(path).expect("read sav");
        let mut best_old = f64::MAX;
        let mut best_new = f64::MAX;
        let mut best_nocrc = f64::MAX;
        let mut text_len = 0usize;

        for _ in 0..iters {
            let t0 = Instant::now();
            let sf = load_save_content(path.to_str().unwrap()).expect("old zip");
            let dt = t0.elapsed().as_secs_f64() * 1000.0;
            text_len = sf.gamestate.len();
            drop(sf);
            best_old = best_old.min(dt);

            let t0 = Instant::now();
            let p = inflate_entry_zlib_rs(&zip_bytes, "gamestate", true).expect("zlib_rs");
            let dt = t0.elapsed().as_secs_f64() * 1000.0;
            drop(p);
            best_new = best_new.min(dt);

            let t0 = Instant::now();
            let p = inflate_entry_zlib_rs(&zip_bytes, "gamestate", false).expect("zlib_rs nocrc");
            let dt = t0.elapsed().as_secs_f64() * 1000.0;
            drop(p);
            best_nocrc = best_nocrc.min(dt);
        }

        println!(
            "{:<58} {:>7.2}M {:>8.2}ms {:>8.2}ms {:>8.2}ms",
            save_label(path),
            text_len as f64 / 1e6,
            best_old,
            best_new,
            best_nocrc
        );
    }
}

fn cmd_time(args: &[String]) {
    let mut iters = 5usize;
    let mut reps: Vec<String> = vec!["tape".to_string()];
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--iters" && i + 1 < args.len() {
            iters = args[i + 1].parse().unwrap();
            i += 2;
        } else if args[i] == "--reps" && i + 1 < args.len() {
            reps = args[i + 1].split(',').map(|s| s.to_string()).collect();
            i += 2;
        } else {
            files.push(PathBuf::from(&args[i]));
            i += 1;
        }
    }

    println!(
        "{:<50} {:>7} {:>6} | {:>8} {:>9} {:>8} {:>7} | {:>9} ({:>7})",
        "Save", "TextMB", "Rep", "Unzip", "Build", "Extract", "Drop", "Total", "MB/s"
    );
    println!("{}", "-".repeat(122));

    for path in &files {
        let zip_bytes = std::fs::read(path).expect("read .sav");

        for rep in &reps {
            let mut unzip_ms = Vec::with_capacity(iters);
            let mut build_ms = Vec::with_capacity(iters);
            let mut extract_ms = Vec::with_capacity(iters);
            let mut drop_ms = Vec::with_capacity(iters);
            let mut total_ms = Vec::with_capacity(iters);
            let mut text_len = 0usize;

            // 1 warmup iteration when iters > 1
            let runs = if iters > 1 { iters } else { 1 };
            for _ in 0..runs {
                if rep == "pipeline" {
                    let t_pipe_all = Instant::now();
                    let pt = unzip_and_parse_pipeline(&zip_bytes, "gamestate", 3, true)
                        .expect("pipeline");
                    let dt_pipe = t_pipe_all.elapsed().as_secs_f64() * 1000.0;
                    text_len = pt.raw.len();

                    let t2 = Instant::now();
                    let sum = run_workload(pt.doc());
                    let dt_ext = t2.elapsed().as_secs_f64() * 1000.0;
                    std::hint::black_box(&sum);

                    let t3 = Instant::now();
                    drop(pt);
                    let dt_drop = t3.elapsed().as_secs_f64() * 1000.0;

                    let dt_tot = t_pipe_all.elapsed().as_secs_f64() * 1000.0;
                    unzip_ms.push(0.0);
                    build_ms.push(dt_pipe);
                    extract_ms.push(dt_ext);
                    drop_ms.push(dt_drop);
                    total_ms.push(dt_tot);
                    continue;
                }

                let t_all = Instant::now();
                let t0 = Instant::now();
                let padded = inflate_entry_zlib_rs(&zip_bytes, "gamestate", true).expect("unzip");
                let dt_unzip = t0.elapsed().as_secs_f64() * 1000.0;
                text_len = padded.len();

                match rep.as_str() {
                    "nom" => {
                        let s = std::str::from_utf8(padded.as_bytes()).expect("utf8");
                        let t1 = Instant::now();
                        let val = parse_file(s).expect("nom parse");
                        let dt_build = t1.elapsed().as_secs_f64() * 1000.0;

                        let t2 = Instant::now();
                        let sum = run_workload(NomDoc::new(&val));
                        let dt_ext = t2.elapsed().as_secs_f64() * 1000.0;
                        std::hint::black_box(&sum);

                        let t3 = Instant::now();
                        drop(val);
                        let dt_drop = t3.elapsed().as_secs_f64() * 1000.0;
                        drop(padded);

                        let dt_tot = t_all.elapsed().as_secs_f64() * 1000.0;
                        unzip_ms.push(dt_unzip);
                        build_ms.push(dt_build);
                        extract_ms.push(dt_ext);
                        drop_ms.push(dt_drop);
                        total_ms.push(dt_tot);
                    }
                    "tape" => {
                        let t1 = Instant::now();
                        let tape = parse_tape(padded).expect("tape parse");
                        let dt_build = t1.elapsed().as_secs_f64() * 1000.0;

                        let t2 = Instant::now();
                        let sum = run_workload(tape.view());
                        let dt_ext = t2.elapsed().as_secs_f64() * 1000.0;
                        std::hint::black_box(&sum);

                        let t3 = Instant::now();
                        drop(tape);
                        let dt_drop = t3.elapsed().as_secs_f64() * 1000.0;

                        let dt_tot = t_all.elapsed().as_secs_f64() * 1000.0;
                        unzip_ms.push(dt_unzip);
                        build_ms.push(dt_build);
                        extract_ms.push(dt_ext);
                        drop_ms.push(dt_drop);
                        total_ms.push(dt_tot);
                    }
                    "tape_warm" => {
                        // Reuse Vec<TapeEntry> across iterations (models a long-lived import worker)
                        let mut scratch: Vec<TapeEntry> = Vec::with_capacity(padded.len() / 9 + 64);
                        // Warm up scratch pages once
                        parse_tape_reuse(&padded, &mut scratch).expect("warmup");
                        let t1 = Instant::now();
                        parse_tape_reuse(&padded, &mut scratch).expect("tape reuse");
                        let dt_build = t1.elapsed().as_secs_f64() * 1000.0;

                        let view = TapeView {
                            raw: padded.as_bytes(),
                            entries: &scratch,
                        };
                        let t2 = Instant::now();
                        let sum = run_workload(view);
                        let dt_ext = t2.elapsed().as_secs_f64() * 1000.0;
                        std::hint::black_box(&sum);

                        let dt_drop = 0.0;
                        drop(scratch);
                        drop(padded);

                        let dt_tot = dt_unzip + dt_build + dt_ext;
                        unzip_ms.push(dt_unzip);
                        build_ms.push(dt_build);
                        extract_ms.push(dt_ext);
                        drop_ms.push(dt_drop);
                        total_ms.push(dt_tot);
                    }
                    "ptape" => {
                        let t1 = Instant::now();
                        let pt = parse_parallel_from_padded(padded, 4).expect("ptape parse");
                        let dt_build = t1.elapsed().as_secs_f64() * 1000.0;

                        let t2 = Instant::now();
                        let sum = run_workload(pt.doc());
                        let dt_ext = t2.elapsed().as_secs_f64() * 1000.0;
                        std::hint::black_box(&sum);

                        let t3 = Instant::now();
                        drop(pt);
                        let dt_drop = t3.elapsed().as_secs_f64() * 1000.0;

                        let dt_tot = t_all.elapsed().as_secs_f64() * 1000.0;
                        unzip_ms.push(dt_unzip);
                        build_ms.push(dt_build);
                        extract_ms.push(dt_ext);
                        drop_ms.push(dt_drop);
                        total_ms.push(dt_tot);
                    }
                    "pipeline" => {
                        // Drop the separate unzip we did above and measure the unified overlapped
                        // streaming inflate + CRC + parallel parse pipeline!
                        drop(padded);
                        let t_pipe_all = Instant::now();
                        let pt = unzip_and_parse_pipeline(&zip_bytes, "gamestate", 3, true)
                            .expect("pipeline");
                        let dt_pipe = t_pipe_all.elapsed().as_secs_f64() * 1000.0;
                        text_len = pt.raw.len();

                        let t2 = Instant::now();
                        let sum = run_workload(pt.doc());
                        let dt_ext = t2.elapsed().as_secs_f64() * 1000.0;
                        std::hint::black_box(&sum);

                        let t3 = Instant::now();
                        drop(pt);
                        let dt_drop = t3.elapsed().as_secs_f64() * 1000.0;

                        let dt_tot = t_pipe_all.elapsed().as_secs_f64() * 1000.0;
                        unzip_ms.push(0.0); // overlapped inside Build column (Unzip+Parse combined)
                        build_ms.push(dt_pipe);
                        extract_ms.push(dt_ext);
                        drop_ms.push(dt_drop);
                        total_ms.push(dt_tot);
                    }
                    "pipe_direct" => {
            drop(padded);
            let zip_bytes = std::fs::read(path).expect("read sav");
            let before = live_bytes();
            reset_peak();
            let owned = unzip_and_extract_pipeline_direct(&zip_bytes, "gamestate", 3, true)
                .expect("pipe_direct");
            let total_live = live_bytes().saturating_sub(before);
            let rss = peak_rss_bytes();
            let d = owned.data().digest();
            std::hint::black_box(&d);
            println!(
                "rep=pipe_direct text={:.2} MiB live_total={:.2} MiB (struct={:.2} MiB) peak_rss={:.2} MiB",
                owned.raw_len() as f64 / 1048576.0,
                total_live as f64 / 1048576.0,
                total_live.saturating_sub(owned.raw_len()) as f64 / 1048576.0,
                rss as f64 / 1048576.0
            );
        }
        other => {
                        eprintln!("Unknown rep: {other}");
                        std::process::exit(1);
                    }
                }
            }

            let best = |v: &[f64]| v.iter().copied().fold(f64::MAX, f64::min);
            let b_unzip = best(&unzip_ms);
            let b_build = best(&build_ms);
            let b_ext = best(&extract_ms);
            let b_drop = best(&drop_ms);
            let b_tot = best(&total_ms);
            let parse_mbs = (text_len as f64 / 1e6) / (b_build / 1000.0);

            println!(
                "{:<50} {:>6.2}M {:>6} | {:>6.2}ms {:>7.2}ms {:>6.2}ms {:>5.2}ms | {:>7.2}ms ({:>5.0} MB/s)",
                save_label(path),
                text_len as f64 / 1e6,
                rep,
                b_unzip,
                b_build,
                b_ext,
                b_drop,
                b_tot,
                parse_mbs
            );
        }
    }
}

fn cmd_mem(args: &[String]) {
    if args.len() < 2 {
        eprintln!("Usage: native_bench mem <nom|tape> <save>");
        std::process::exit(1);
    }
    let rep = &args[0];
    let path = Path::new(&args[1]);
    let zip_bytes = std::fs::read(path).expect("read sav");
    let padded = inflate_entry_zlib_rs(&zip_bytes, "gamestate", true).expect("unzip");
    drop(zip_bytes);
    let text_bytes = padded.len();

    let before_live = live_bytes();
    reset_peak();

    match rep.as_str() {
        "nom" => {
            let s = std::str::from_utf8(padded.as_bytes()).expect("utf8");
            let val = parse_file(s).expect("nom");
            let rep_live = live_bytes().saturating_sub(before_live);
            let rep_peak = peak_bytes().saturating_sub(before_live);
            let rss = peak_rss_bytes();
            let sum = run_workload(NomDoc::new(&val));
            std::hint::black_box(&sum);
            println!(
                "rep=nom text={:.2} MiB rep_size={:.2} MiB rep_peak={:.2} MiB peak_rss={:.2} MiB",
                text_bytes as f64 / 1048576.0,
                rep_live as f64 / 1048576.0,
                rep_peak as f64 / 1048576.0,
                rss as f64 / 1048576.0
            );
        }
        "tape" => {
            let tape = parse_tape(padded).expect("tape");
            let entries_bytes = tape.entries.capacity() * std::mem::size_of::<rust_parser::tape::TapeEntry>();
            let rep_live = live_bytes().saturating_sub(before_live);
            let rss = peak_rss_bytes();
            let sum = run_workload(tape.view());
            std::hint::black_box(&sum);
            println!(
                "rep=tape text={:.2} MiB entries={} ({:.2} MiB) rep_delta={:.2} MiB peak_rss={:.2} MiB",
                text_bytes as f64 / 1048576.0,
                tape.entries.len(),
                entries_bytes as f64 / 1048576.0,
                rep_live as f64 / 1048576.0,
                rss as f64 / 1048576.0
            );
        }
        "direct" => {
            let gs = extract_direct(&padded).expect("direct");
            let rep_live = live_bytes().saturating_sub(before_live);
            let rep_peak = peak_bytes().saturating_sub(before_live);
            let rss = peak_rss_bytes();
            let d = gs.digest();
            std::hint::black_box(&d);
            println!(
                "rep=direct text={:.2} MiB struct_size={:.2} MiB struct_peak={:.2} MiB peak_rss={:.2} MiB",
                text_bytes as f64 / 1048576.0,
                rep_live as f64 / 1048576.0,
                rep_peak as f64 / 1048576.0,
                rss as f64 / 1048576.0
            );
        }
        "pipeline" => {
            drop(padded);
            let zip_bytes = std::fs::read(path).expect("read sav");
            let before = live_bytes();
            reset_peak();
            let pt = unzip_and_parse_pipeline(&zip_bytes, "gamestate", 3, true).expect("pipeline");
            let total_live = live_bytes().saturating_sub(before);
            let rss = peak_rss_bytes();
            let sum = run_workload(pt.doc());
            std::hint::black_box(&sum);
            println!(
                "rep=pipeline text={:.2} MiB entries={} slabs={} live_total={:.2} MiB peak_rss={:.2} MiB",
                pt.raw.len() as f64 / 1048576.0,
                pt.total_entries(),
                pt.slabs.len(),
                total_live as f64 / 1048576.0,
                rss as f64 / 1048576.0
            );
        }
        "pipe_direct" => {
            drop(padded);
            let zip_bytes = std::fs::read(path).expect("read sav");
            let before = live_bytes();
            reset_peak();
            let owned = unzip_and_extract_pipeline_direct(&zip_bytes, "gamestate", 3, true)
                .expect("pipe_direct");
            let total_live = live_bytes().saturating_sub(before);
            let rss = peak_rss_bytes();
            let d = owned.data().digest();
            std::hint::black_box(&d);
            println!(
                "rep=pipe_direct text={:.2} MiB live_total={:.2} MiB (struct={:.2} MiB) peak_rss={:.2} MiB",
                owned.raw_len() as f64 / 1048576.0,
                total_live as f64 / 1048576.0,
                total_live.saturating_sub(owned.raw_len()) as f64 / 1048576.0,
                rss as f64 / 1048576.0
            );
        }
        other => {
            eprintln!("Unknown rep: {other}");
            std::process::exit(1);
        }
    }
}

fn cmd_check(args: &[String]) {
    let mut threads = 2usize;
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--threads" && i + 1 < args.len() {
            threads = args[i + 1].parse().unwrap();
            i += 2;
        } else {
            files.push(PathBuf::from(&args[i]));
            i += 1;
        }
    }

    let next_idx = std::sync::atomic::AtomicUsize::new(0);
    let diff_count = std::sync::atomic::AtomicUsize::new(0);
    let total = files.len();

    std::thread::scope(|s| {
        for _ in 0..threads.min(total.max(1)) {
            s.spawn(|| loop {
                let idx = next_idx.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if idx >= total {
                    break;
                }
                let path = &files[idx];
                let zip_bytes = std::fs::read(path).expect("read");
                let padded = inflate_entry_zlib_rs(&zip_bytes, "gamestate", true).expect("unzip");
                let raw_copy = PaddedBytes::from_slice(padded.as_bytes());

                let nom_str = std::str::from_utf8(padded.as_bytes()).expect("utf8");
                let nom_val = parse_file(nom_str).expect("nom parse");
                let nom_sum = run_workload(NomDoc::new(&nom_val));

                let tape = parse_tape(raw_copy).expect("tape parse");
                let tape_sum = run_workload(tape.view());
                let tape_as_nom = tape_to_nom_value(&tape);

                let pt = unzip_and_parse_pipeline(&zip_bytes, "gamestate", 3, true)
                    .expect("pipeline parse");
                let pt_sum = run_workload(pt.doc());
                let pt_as_nom = parallel_tape_to_nom_value(&pt);

                let mut diffs = diff_values(&nom_val, &tape_as_nom, 10);
                if nom_sum != tape_sum {
                    diffs.push(format!(
                        "WorkloadSummary mismatch (tape):\n  nom : {nom_sum:?}\n  tape: {tape_sum:?}"
                    ));
                }
                let pt_diffs = diff_values(&nom_val, &pt_as_nom, 10);
                for d in pt_diffs {
                    diffs.push(format!("[pipeline] {d}"));
                }
                if nom_sum != pt_sum {
                    diffs.push(format!(
                        "WorkloadSummary mismatch (pipeline):\n  nom     : {nom_sum:?}\n  pipeline: {pt_sum:?}"
                    ));
                }

                // Also verify full-scope 46-processor extraction parity across tape, pipeline, direct, and pipe_direct!
                let d_tape = extract_from_doc(tape.view()).digest();
                let d_pt = extract_from_doc(pt.doc()).digest();
                let d_direct = extract_direct(&padded).expect("direct extract").digest();
                let d_pdirect = unzip_and_extract_pipeline_direct(&zip_bytes, "gamestate", 3, true)
                    .expect("pipe_direct")
                    .data()
                    .digest();
                if d_tape != d_pt {
                    diffs.push(format!("FullExtract mismatch (tape vs pipeline):\n  tape: {d_tape:?}\n  pt  : {d_pt:?}"));
                }
                if d_tape != d_direct {
                    diffs.push(format!("FullExtract mismatch (tape vs direct):\n  tape  : {d_tape:?}\n  direct: {d_direct:?}"));
                }
                if d_tape != d_pdirect {
                    diffs.push(format!("FullExtract mismatch (tape vs pipe_direct):\n  tape       : {d_tape:?}\n  pipe_direct: {d_pdirect:?}"));
                }

                if diffs.is_empty() {
                    println!(
                        "OK   {} ({:.2} MB, {} entries, {} slabs/{} sharded)",
                        save_label(path),
                        padded.len() as f64 / 1e6,
                        tape.entries.len(),
                        pt.slabs.len(),
                        pt.sharded_sections.len()
                    );
                } else {
                    diff_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    eprintln!("FAIL {}:", save_label(path));
                    for d in diffs {
                        eprintln!("  {d}");
                    }
                }
            });
        }
    });

    let bad = diff_count.load(std::sync::atomic::Ordering::Relaxed);
    println!("{total} saves checked, {bad} with differences");
    if bad > 0 {
        std::process::exit(1);
    }
}

fn cmd_par(args: &[String]) {
    let mut threads = 4usize;
    let mut rep = "tape".to_string();
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--threads" && i + 1 < args.len() {
            threads = args[i + 1].parse().unwrap();
            i += 2;
        } else if args[i] == "--rep" && i + 1 < args.len() {
            rep = args[i + 1].clone();
            i += 2;
        } else {
            files.push(PathBuf::from(&args[i]));
            i += 1;
        }
    }

    let next_idx = std::sync::atomic::AtomicUsize::new(0);
    let total_text = std::sync::atomic::AtomicUsize::new(0);
    let total = files.len();

    let t0 = Instant::now();
    std::thread::scope(|s| {
        for _ in 0..threads.min(total.max(1)) {
            s.spawn(|| loop {
                let idx = next_idx.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if idx >= total {
                    break;
                }
                let path = &files[idx];
                let zip_bytes = std::fs::read(path).expect("read");
                let padded = inflate_entry_zlib_rs(&zip_bytes, "gamestate", true).expect("unzip");
                total_text.fetch_add(padded.len(), std::sync::atomic::Ordering::Relaxed);
                match rep.as_str() {
                    "nom" => {
                        let st = std::str::from_utf8(padded.as_bytes()).expect("utf8");
                        let val = parse_file(st).expect("nom");
                        let sum = run_workload(NomDoc::new(&val));
                        std::hint::black_box(&sum);
                    }
                    "tape" => {
                        let tape = parse_tape(padded).expect("tape");
                        let sum = run_workload(tape.view());
                        std::hint::black_box(&sum);
                    }
                    "direct" => {
                        let gs = extract_direct(&padded).expect("direct");
                        std::hint::black_box(&gs);
                    }
                    other => panic!("unknown rep {other}"),
                }
            });
        }
    });
    let elapsed = t0.elapsed().as_secs_f64();
    let bytes = total_text.load(std::sync::atomic::Ordering::Relaxed);
    let rss = peak_rss_bytes();
    println!(
        "par rep={rep} threads={threads} saves={total} text={:.2} GB time={:.3}s ({:.1} saves/s, {:.2} GB/s) peak_rss={:.1} MiB",
        bytes as f64 / 1e9,
        elapsed,
        total as f64 / elapsed,
        (bytes as f64 / 1e9) / elapsed,
        rss as f64 / 1048576.0
    );
}

fn cmd_full(args: &[String]) {
    let mut iters = 5usize;
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--iters" && i + 1 < args.len() {
            iters = args[i + 1].parse().unwrap();
            i += 2;
        } else {
            files.push(PathBuf::from(&args[i]));
            i += 1;
        }
    }

    println!(
        "{:<50} {:>7} {:>10} | {:>8} {:>9} {:>9} {:>7} | {:>9}",
        "Save", "TextMB", "Engine", "Unzip", "Parse", "FullExt", "Drop", "Total"
    );
    println!("{}", "-".repeat(120));

    for path in &files {
        let zip_bytes = std::fs::read(path).expect("read sav");
        for eng in ["tape+full", "pipe+full", "direct", "pipe_direct"] {
            let mut b_u = f64::MAX;
            let mut b_p = f64::MAX;
            let mut b_e = f64::MAX;
            let mut b_d = f64::MAX;
            let mut b_t = f64::MAX;
            let mut text_len = 0usize;

            for _ in 0..iters {
                match eng {
                    "tape+full" => {
                        let tall = Instant::now();
                        let t0 = Instant::now();
                        let padded = inflate_entry_zlib_rs(&zip_bytes, "gamestate", true).unwrap();
                        let du = t0.elapsed().as_secs_f64() * 1000.0;
                        text_len = padded.len();
                        let t1 = Instant::now();
                        let tape = parse_tape(padded).unwrap();
                        let dp = t1.elapsed().as_secs_f64() * 1000.0;
                        let t2 = Instant::now();
                        let gs = extract_from_doc(tape.view());
                        let de = t2.elapsed().as_secs_f64() * 1000.0;
                        std::hint::black_box(&gs);
                        let t3 = Instant::now();
                        drop(gs);
                        drop(tape);
                        let dd = t3.elapsed().as_secs_f64() * 1000.0;
                        let dt = tall.elapsed().as_secs_f64() * 1000.0;
                        b_u = b_u.min(du);
                        b_p = b_p.min(dp);
                        b_e = b_e.min(de);
                        b_d = b_d.min(dd);
                        b_t = b_t.min(dt);
                    }
                    "pipe+full" => {
                        let tall = Instant::now();
                        let t1 = Instant::now();
                        let pt = unzip_and_parse_pipeline(&zip_bytes, "gamestate", 3, true).unwrap();
                        let dp = t1.elapsed().as_secs_f64() * 1000.0;
                        text_len = pt.raw.len();
                        let t2 = Instant::now();
                        let gs = extract_from_doc(pt.doc());
                        let de = t2.elapsed().as_secs_f64() * 1000.0;
                        std::hint::black_box(&gs);
                        let t3 = Instant::now();
                        drop(gs);
                        drop(pt);
                        let dd = t3.elapsed().as_secs_f64() * 1000.0;
                        let dt = tall.elapsed().as_secs_f64() * 1000.0;
                        b_u = 0.0;
                        b_p = b_p.min(dp);
                        b_e = b_e.min(de);
                        b_d = b_d.min(dd);
                        b_t = b_t.min(dt);
                    }
                    "direct" => {
                        let tall = Instant::now();
                        let t0 = Instant::now();
                        let padded = inflate_entry_zlib_rs(&zip_bytes, "gamestate", true).unwrap();
                        let du = t0.elapsed().as_secs_f64() * 1000.0;
                        text_len = padded.len();
                        let t2 = Instant::now();
                        let gs = extract_direct(&padded).unwrap();
                        let de = t2.elapsed().as_secs_f64() * 1000.0;
                        std::hint::black_box(&gs);
                        let t3 = Instant::now();
                        drop(gs);
                        drop(padded);
                        let dd = t3.elapsed().as_secs_f64() * 1000.0;
                        let dt = tall.elapsed().as_secs_f64() * 1000.0;
                        b_u = b_u.min(du);
                        b_p = 0.0;
                        b_e = b_e.min(de);
                        b_d = b_d.min(dd);
                        b_t = b_t.min(dt);
                    }
                    "pipe_direct" => {
                        let tall = Instant::now();
                        let t1 = Instant::now();
                        let owned =
                            unzip_and_extract_pipeline_direct(&zip_bytes, "gamestate", 3, true)
                                .unwrap();
                        let de = t1.elapsed().as_secs_f64() * 1000.0;
                        text_len = owned.raw_len();
                        std::hint::black_box(owned.data());
                        let t3 = Instant::now();
                        drop(owned);
                        let dd = t3.elapsed().as_secs_f64() * 1000.0;
                        let dt = tall.elapsed().as_secs_f64() * 1000.0;
                        b_u = 0.0;
                        b_p = 0.0;
                        b_e = b_e.min(de);
                        b_d = b_d.min(dd);
                        b_t = b_t.min(dt);
                    }
                    _ => unreachable!(),
                }
            }
            println!(
                "{:<50} {:>6.2}M {:>10} | {:>6.2}ms {:>7.2}ms {:>7.2}ms {:>5.2}ms | {:>7.2}ms",
                save_label(path),
                text_len as f64 / 1e6,
                eng,
                b_u,
                b_p,
                b_e,
                b_d,
                b_t
            );
        }
    }
}
