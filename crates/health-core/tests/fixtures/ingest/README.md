# Shared result fixtures

Made by the web version (`market/health/test/fixtures/ingest/make-*.ts`) and copied here unchanged; both apps run
them (`../../ingest_fixtures.rs` here). `bike-ride.json`: a synthetic power-bike ride (code table v1), from web
commit `3ee60da7`. Each case ingests its documents in order into a fresh database and expects each outcome, the rows
each code wrote, some values and the points that must be absent.
