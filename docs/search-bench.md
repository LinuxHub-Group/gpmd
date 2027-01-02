# Saved-note search benchmark

Run from the project root. This ignored test in [catalog.rs](../src/catalog.rs) builds its own disposable library. It does not index or modify a user's notes. The default contains 512 generated notes and a backlink target. To use 4,096 notes, allow at least 120 MiB of extra temporary space in addition to Cargo outputs.

```sh
cargo test --locked --release --lib synthetic_library_benchmark -- --ignored --nocapture
# POSIX shell, larger library:
GPMD_LARGE_CATALOG=1 cargo test --locked --release --lib synthetic_library_benchmark -- --ignored --nocapture
```

The runner warms up once and reports median and maximum times over five samples. It measures in-memory misses separately from file traversal, guarded reads, decoding and matching. The number of matches stays constant across library sizes, below the results cap. Expected counts: 32 each for filenames, the Chinese query `过流`, exact `TIM1_CCR4`, tags and backlinks; 64 for case-insensitive `TIM1_CCR4`. Cancellation measures time from setting the flag to observing `Interrupted`, not from starting the scan.

Compare the same build profile and storage type. Keep the temporary filesystem and cache state in the report; filesystem latency can dominate the in-memory match cost. For an interactive check, open a disposable folder and compare **View → Find in Files** with **Aa** on and off. Verify that the snippets and selected source lines are correct and that changing the query cancels the old scan. Results reflect saved notes, not unsaved editor contents.
