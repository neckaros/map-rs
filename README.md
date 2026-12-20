# map-rs

A slippy map for Rust apps, without a UI framework: a Web Mercator view that pans
and zooms, map tiles drawn as RGBA images, place labels as data and weighted
points. The app shows the images and draws the labels and points with its own
toolkit; the crate never depends on one.

Work in progress: the first version is on its way.

## Publishing

The CI publishes a new version to crates.io when it lands on `main`. It needs a
`CARGO_REGISTRY_TOKEN` repository secret (a crates.io API token with the
`publish-new` and `publish-update` scopes).

## Licence

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.
