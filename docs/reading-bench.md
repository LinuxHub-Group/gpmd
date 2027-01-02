# Reading and editing benchmarks

Run from the repository root. The [standalone tool](../tools/reading-bench/src/main.rs) uses the real Markdown parser, outline builder and source buffer without launching GPUI. Its manifest and lockfile are separate. Add `--offline` if the locked crates are already cached.

```sh
cargo run --locked --manifest-path tools/reading-bench/Cargo.toml --target-dir target/reading-bench --release
cargo run --locked --manifest-path tools/reading-bench/Cargo.toml --target-dir target/reading-bench --profile speed
```

`release` optimizes for size (`s`); `speed` changes only the optimization level to `3`. Compare the same machine, storage, toolchain and load. Build both first and alternate their order. The output reports the benchmark binary's size, not the desktop package size. Each stage has one warm-up and seven measured runs. Medians are independent; do not sum them as launch latency. File reads are warm and do not include vault checks. No window, GPU, IME or backup is timed here.

## Disposable fixtures

Append `-- --fixtures-only` to generate just the files. Each invocation creates a fresh `target/reading-bench/fixtures-N` directory. Copy the whole folder including `assets/` before testing edits. The data is synthetic.

| File | Size | What to check |
| --- | ---: | --- |
| `01-note.md` | 100 KiB | Short Chinese paragraphs and lists |
| `02-report.md` | 1 MiB | Long paragraphs, nested headings and quotes |
| `03-mixed.md` | 3 MiB | Register tables, C snippets and the final `TIM1_CCR4` marker |
| `04-scope.md` | 40,142 bytes | UTF-8 BOM, CRLF, formulas, C, a relative BMP and 513 table rows |

Use `04-scope.md` to check virtual selection. From the right half of the last character in row 513, drag a short distance left. Release, scroll back to the top of the table, then Shift-click the left half of the first header character. Copy and paste as plain text into a scratch buffer. Expect one header and 513 data rows, seven columns each. Rows 64 and 65 cross a virtual block boundary; their A/B values are 2050/2046 and 2054/2042. The last pair is 2046/2050. Check that Undo removes the entire paste and that Redo restores it.

## Editing pressure

Set `GPMD_READING_FIXTURES` to the absolute directory printed by the tool. Example for a POSIX shell (replace `fixtures-1` as needed):

```sh
export GPMD_READING_FIXTURES="$PWD/target/reading-bench/fixtures-1"
cargo test --locked --release --manifest-path tools/reading-bench/Cargo.toml --target-dir target/reading-bench benchmark_index_pressure -- --ignored --nocapture
cargo test --locked --bin mdview benchmark_verified_reopen -- --ignored --nocapture
```

The pressure test measures individual insertions in mixed text, a long ASCII line, short lines and blank lines. Compare the buffer with plain `String` insertion. Index capacity is not resident memory. The second test requires desktop build dependencies. It alternates fresh parsing with reuse after a guarded read, checking document identity. Neither path includes drawing. To check cache churn separately, cycle through `01`–`04`, a math/diagram note, copies of `02` and `03`, and several short notes in different tabs. Measure process memory after each complete cycle. The estimated 48 MiB budget applies only to the parse cache, not the whole process.

See also [search benchmarks](search-bench.md) and [desktop field checks](platform-notes.md#workspace-field-checks).
