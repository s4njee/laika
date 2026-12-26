# Large-catalog performance

The performance check creates a temporary catalog of 50,000 entries with capture dates, folders,
cameras, ratings, and readable JPEG originals. It needs no downloads. The files use distinct paths
and share eight generated JPEGs through hard links where the filesystem supports them.

Run the same release-mode checks as CI. Each starts a fresh test process.

```sh
for benchmark in large_catalog_performance timeline_large_catalog_performance map_large_catalog_performance album_canvas_performance similarity_large_catalog_performance; do
  LAIKA_GPU=off cargo test --release --locked --bin laika "performance::tests::$benchmark" -- --exact --ignored --nocapture --test-threads=1
done
```

To open the fixture interactively, pass a new directory and use the printed catalog path.

```sh
cargo run --release --locked -- --make-performance-catalog /tmp/laika-performance
LAIKA_CATALOG=/tmp/laika-performance/performance.sqlite cargo run --release --locked
```

| Check | Budget | Measurement |
| --- | ---: | --- |
| Open catalog | 3 s | Start of app-window construction through the first grid draw while disk checks run in the background |
| Grid scroll | 16.67 ms at p95 | Wheel event through CPU-side layout and paint in the default Library workspace, with a histogram of 48 frames |
| Seek in the filmstrip | 16.67 ms at p95 | Enable the Library filmstrip and redraw after 25 wheel jumps between its ends |
| Build the Timeline model | 50 ms per scale | Cold query and Days layout, then first Months and Years layouts from the same catalog |
| Timeline scroll | 16.67 ms at p95 per scale | Wheel event through layout and paint in Days, Months and Years |
| Reopen a cached Timeline scale | 16.67 ms | Switch back to Days at the same geometry |
| Update a Timeline rating or capture date | 16.67 ms per edit | Check counts and photo position, and assert that only the affected day sections were rebuilt |
| Timeline thumbnail demand | Visible rows only | Compare thumbnail requests with the rows intersecting the viewport at every scale |
| Change the text filter | 100 ms | Apply a filename query and draw the filtered grid |
| Switch photos | 150 ms at p95 | Select each of four JPEGs and install its first Develop preview |
| Map pan and zoom | 16.67 ms at p95 | Pan and wheel zoom with 50,000 located photos in the offline Map view |
| Find Similar | 1 s | Request through the first Library render of the ranked result with 50,000 entries already indexed |
| Album canvas scroll | 16.67 ms at p95 | Cold and cached scroll passes through a 200-photo album at 100%, with image requests confined to the viewport |
| Resident memory | 1.5 GB | Process RSS after the scripted workload |

The check uses CPU Develop on both runners. The frame measurements cover Laika's layout and paint
work in a 1,440 × 900 GPUI test window. Compositor presentation and monitor refresh rate depend on the host.
Memory is a resident-size sample, and the fixture's small JPEGs keep input costs repeatable across
runners. CI saves the named metrics and test output for macOS and Linux.

Find Similar seeds the catalog with deterministic feature vectors. This keeps the check offline
and measures query and result latency independently of model download and initial indexing.

Timeline edits update the affected calendar sections and invalidate their cached month and year
layouts. Changing an event boundary or which photos a stack represents can rebuild the projection.
Timeline covers and strips share the regular thumbnail cache.
