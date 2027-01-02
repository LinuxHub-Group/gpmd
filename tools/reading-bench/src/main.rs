#[allow(dead_code)]
#[path = "../../../src/note_input/buffer.rs"]
mod buffer;
mod fixtures;
#[path = "../../../src/markdown.rs"]
pub mod markdown;

use buffer::{Buffer, Selection};
use markdown::{plain_text, Block, Document};
use std::{
    collections::HashMap,
    env, fs,
    hint::black_box,
    io,
    path::Path,
    time::{Duration, Instant},
};

include!(concat!(env!("OUT_DIR"), "/outline.rs"));

const RUNS: usize = 7;
const STAGES: [&str; 8] = [
    "read_utf8",
    "parse_with_lines",
    "outline",
    "estimate_height",
    "buffer_init",
    "insert100_start",
    "insert100_middle",
    "insert100_end",
];

fn timed<T>(run: impl FnOnce() -> T) -> (Duration, T) {
    let start = Instant::now();
    let result = black_box(run());
    (start.elapsed(), result) // Destruction and validation stay outside the interval.
}

fn insert_100(text: &str, pos: usize) -> Duration {
    let mut buffer = Buffer::new(text.to_owned());
    buffer.select(Selection::caret(pos));
    let (elapsed, ()) = timed(|| {
        for _ in 0..100 {
            let at = buffer.sel.head;
            assert!(buffer.insert(at..at, "中", true));
        }
    });
    let buffer = black_box(buffer);
    assert_eq!(buffer.text.len(), text.len() + 300);
    assert_eq!(buffer.sel.head, pos + 300);
    elapsed
}

fn run(path: &Path, warmup: bool) -> io::Result<[Duration; STAGES.len()]> {
    let (read, raw) = timed(|| fs::read_to_string(path));
    let raw = raw?;
    // Fixtures are valid UTF-8 with either LF or uniform CRLF. As in a Snapshot,
    // the parser and editor see neither a BOM nor CRLF. Not a vault benchmark.
    let text = raw
        .strip_prefix('\u{feff}')
        .unwrap_or(&raw)
        .replace("\r\n", "\n");
    let (parse, (doc, lines)) = timed(|| markdown::parse_with_lines(black_box(&text)));
    let (outline, (entries, anchors)) = timed(|| build_outline(black_box(&doc)));
    let (height, mean) = timed(|| doc.estimate_mean_block_height(16.0, 880.0));
    assert_eq!(lines.len(), doc.blocks.len());
    assert!(lines.is_sorted());
    assert_eq!(entries.len(), doc.stats.heading_count);
    assert_eq!(anchors.len(), entries.len());
    assert!(mean.is_finite() && mean > 0.0);
    if warmup {
        println!(
            "\n{} bytes={} blocks={} headings={}",
            path.display(),
            raw.len(),
            lines.len(),
            entries.len()
        );
        println!("{:<18} {:>11} {:>11}", "stage", "median_ms", "max_ms");
    }
    drop((raw, doc, lines, entries, anchors));

    let (init, buffer) = timed(|| Buffer::new(black_box(text.clone())));
    assert_eq!(buffer.text, text);
    drop(buffer);
    let [start, middle, end] =
        [0, text.floor_char_boundary(text.len() / 2), text.len()].map(|pos| insert_100(&text, pos));
    Ok([read, parse, outline, height, init, start, middle, end])
}

fn main() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let only_fixtures = match args.next() {
        None => false,
        Some(arg) if arg == "--fixtures-only" && args.next().is_none() => true,
        _ => return Err(io::Error::other("usage: reading-bench [--fixtures-only]")),
    };
    let dir = fixtures::generate()?;
    println!("fixtures: {}", dir.display());
    if only_fixtures {
        return Ok(());
    }
    println!(
        "{}-{} binary_bytes={} warmup=1 runs={RUNS}",
        env::consts::OS,
        env::consts::ARCH,
        fs::metadata(env::current_exe()?)?.len()
    );
    for name in fixtures::NOTES {
        let path = dir.join(name);
        run(&path, true)?;
        let mut samples = [[Duration::ZERO; STAGES.len()]; RUNS];
        for sample in &mut samples {
            *sample = run(&path, false)?;
        }
        for (i, stage) in STAGES.iter().enumerate() {
            let mut times = samples.map(|row| row[i]);
            times.sort_unstable();
            println!(
                "{stage:<18} {:>11.4} {:>11.4}",
                times[RUNS / 2].as_secs_f64() * 1000.0,
                times[RUNS - 1].as_secs_f64() * 1000.0
            );
        }
    }
    Ok(())
}
