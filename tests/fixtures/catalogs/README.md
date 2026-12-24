# Released Laika catalogs

`laika-0.2.0.laika` was written by the published v0.2.0 source at commit
`05eba675283b1059fb052184722ef7ffca98154a`. The `v0.2.0-preview.1` tag points
to the same source. Both used SQLite `user_version` 11. The fixture contains
the generated sample shoot, plus manual and smart collections, a virtual copy,
a linear mask and a snapshot. No personal photos or paths are present.

To regenerate it, use a disposable checkout of that commit. Copy
`write-v0.2.0-fixture.rs` to `src/fixture.rs` in that checkout, add `mod fixture;`
to its `src/main.rs`, and insert the following at the top of its `main`:

```rust
if let Some(path) = std::env::var_os("LAIKA_FIXTURE_OUTPUT") {
    return fixture::write(std::path::Path::new(&path));
}
```

Run `LAIKA_FIXTURE_OUTPUT=/absolute/path/new-fixture.laika cargo run --locked`.
The helper calls that release's real catalog APIs and writer instead of recreating
its schema by hand. The current test opens a temporary copy, never the fixture itself.

Published v0.1 and v0.1.1 use a separate catalog format with a `schema_version`
table rather than the v0.2 `PRAGMA user_version` history. Their tagged source has
the same catalog and migrations code. A genuine legacy fixture and a conversion
path for that format are still required.
