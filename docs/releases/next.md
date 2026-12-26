### Fixed

- Preserved the full 30-day charge history and last-charged timestamp across long-lived and noisy devices by storing `last_charged_at` separately from the sample ring buffer and compacting samples older than 7 days into 3-hour buckets (with automatic migration from previous `samples.json` files).
