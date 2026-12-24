`models-dev.json.gz` is <https://models.dev/api.json> as it is served, compressed. It is used offline
and until the server has fetched a newer one. To refresh it:

```bash
curl -sSfL --compressed https://models.dev/api.json | gzip -9n > crates/catalog/data/models-dev.json.gz
cargo test -p oort-catalog
```

The tests say which entries of `src/overlay.rs` a new snapshot made stale.

The data is under the MIT license of models.dev (`LICENSE`, <https://github.com/anomalyco/models.dev>).
