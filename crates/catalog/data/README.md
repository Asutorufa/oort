`models-dev.json.gz` is <https://models.dev/api.json> as it is served, compressed. It is used offline
and until the server has fetched a newer one. Every Monday `.github/workflows/update-catalog.yml` opens
a pull request with the current one. To refresh it by hand:

```bash
python3 scripts/update_models_dev.py
cargo test -p oort-catalog
```

The tests say which entries of `src/overlay.rs` a new snapshot made stale.

The data is under the MIT license of models.dev (`LICENSE`, <https://github.com/anomalyco/models.dev>).
