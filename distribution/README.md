# Distribution components

The launcher verifies signed metadata and file packs. Gate authenticates a tester session and issues a connection ticket. Publish prepares signed artifacts. Report accepts game diagnostics. The e2e crate exercises these components with local fixtures.

This source tree ships an empty launcher trust configuration. The gate example contains deliberately invalid credentials. Do not use it as a working installation. Keep operator settings, keys and diagnostic data outside Git. Test with disposable local data.

For development use the game executable directly. The historical tester flow is for a restricted server. Public fork downloads and corresponding sources must remain available free of registration. Do not redistribute prepared Minecraft resources or external game JARs.

Run `cargo test --locked --manifest-path distribution/Cargo.toml` from the project root for the distribution test suite.
