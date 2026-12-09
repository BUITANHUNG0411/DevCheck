# DevDeck RPM candidate

Run the packaging gate from the repository root on Fedora 45 x86_64 with
the pinned Node and Rust toolchains, the native build prerequisites, and
the npm and Cargo caches for both lockfiles. The verifier also uses RPM,
rpm2cpio, cpio, Fedora's RPM ELF dependency generator, desktop-file-validate,
readelf (from binutils), and sha256sum. [Build baseline](build-baseline.md)

```sh
tools/devdeck_verify/task-026.py
```

The gate runs `npm ci --offline` followed by
`npm run tauri -- build --bundles rpm -- --locked` in a scratch checkout,
with Cargo offline. It checks the generated RPM metadata, launcher, icon,
package file list, and dependencies without installing or launching DevDeck.
The Fedora RPM declares `python3` for the headless sandbox bootstrap.

The Tauri RPM bundler includes a GStreamer plugin for WebKitGTK asset-protocol
media even with the asset protocol disabled in DevDeck. The RPM verifier accepts
the four standard files by themselves or with exactly the package-owned
directories `/usr/lib/DevDeck` and `/usr/lib/DevDeck/gstreamer-1.0` and the
`libgsttauriasset.so` file in the latter. It checks the RPM file types and
uses `readelf` to verify the extracted plugin is an ELF shared object. Any
other payload path fails verification.

On success the RPM and its `.rpm.sha256` are in `target/release/bundle/rpm/`
or `release/bundle/rpm/` under `CARGO_TARGET_DIR` if set. Check the delivered
pair from that directory with `sha256sum --check <filename>.rpm.sha256`.

This local candidate uses `LicenseRef-All-Rights-Reserved` and an installed
product information page for the RPM URL. The repository currently has no
distribution licence or published project homepage.
