# Asset attribution

Every non-code asset in this repository (icons, images, fonts, sample and fixture files) is
listed here with its author, source and licence. `cargo xtask assets` (part of `cargo xtask ci`)
fails if an asset file has no row in this table: a file under `assets/`, or a file with an asset
extension (images, fonts, PDFs, office documents, audio, video) anywhere in the tree.

**Policy (mandatory):** NoteCraft contains **no assets taken from the reference product or from
any other proprietary product**: no icons, illustrations, templates, emoji sets, fonts, colour
themes, sample content or marketing text. Every asset is original work by NoteCraft contributors
or third-party material under a licence allowed by the Craft suite's
[licence standard](https://github.com/storytold/craft-contrib/blob/main/standards/licences.md)
and [clean-room standard](https://github.com/storytold/craft-contrib/blob/main/standards/clean-room.md).
Screenshots of other vendors' software are never committed. Font files belong in
[storytold/craft-fonts](https://github.com/storytold/craft-fonts), not here.

| Asset | Author | Source | Licence | Notes |
|---|---|---|---|---|

No asset files yet.

## Dependencies recorded here

Crates added for the folder watcher (ADR 0019), used unmodified; licences from their manifests.
`bitflags`, `libc`, `log`, `objc2-core-foundation` and `windows-sys` 0.61, which it also uses, are shared
with other dependencies.

| Crate | Version | Declared licence | Alternative used |
|---|---|---|---|
| notify | 9.0.1 | CC0-1.0 | CC0-1.0 |
| notify-types | 2.3.1 | MIT OR Apache-2.0 | MIT |
| inotify, inotify-sys (Linux, FreeBSD) | 0.11.5, 0.1.8 | ISC | ISC |
| kqueue, kqueue-sys (BSD) | 1.2.1, 1.1.2 | MIT | MIT |
| mio (Linux, BSD) | 1.2.6 | MIT | MIT |
| walkdir, same-file | 2.5.1, 1.0.6 | Unlicense/MIT | MIT |
| xxhash-rust | 0.8.21 | BSL-1.0 | BSL-1.0 |
| objc2-core-services (macOS) | 0.3.2 | Zlib OR Apache-2.0 OR MIT | MIT |
| windows-sys, windows-link (Windows) | 0.101.0 | MIT OR Apache-2.0 | MIT |

Crates that came with `craft-image-codecs` (images, US-L1-06), used unmodified; the other ones it adds
are `MIT OR Apache-2.0`.

| Crate | Version | Declared licence | Alternative used |
|---|---|---|---|
| jpeg-encoder | 0.7.1 | (MIT OR Apache-2.0) AND IJG | MIT AND IJG |
| exr, lebe | 1.74.3, 0.5.3 | BSD-3-Clause | BSD-3-Clause |
| alloc-no-stdlib, alloc-stdlib, brotli-decompressor | 3.0.0, 0.3.0, 6.4.2 | BSD-3-Clause, BSD-3-Clause/MIT | BSD-3-Clause |
| color_quant | 1.1.0 | MIT | MIT |
| zune-inflate, zune-jpegxl | 0.2.56, 0.5.2 | MIT OR Apache-2.0 OR Zlib | MIT |

Crates that came with `craft-dialogs` (the system's file dialogs, US-L1-06), used unmodified; the other
ones it adds are `MIT OR Apache-2.0`.

| Crate | Version | Declared licence | Alternative used |
|---|---|---|---|
| rfd | 0.17.2 | MIT | MIT |
| core_maths | 0.1.1 | MIT | MIT |
| calendrical_calculations | 0.2.4 | Apache-2.0 | Apache-2.0 |
| icu_calendar, icu_datetime, icu_decimal, icu_locale_fallback, icu_locale_fallback_data, icu_pattern, icu_plurals, icu_provider_adapters, icu_provider_blob, icu_time, fixed_decimal | 2.3.0, 0.5.1 (icu_pattern), 0.7.3 (fixed_decimal) | Unicode-3.0 | Unicode-3.0 |

Crates that came with `craft-settings` (the app's settings, US-L1-27), used unmodified; the other ones
it adds are `MIT OR Apache-2.0`.

| Crate | Version | Declared licence | Alternative used |
|---|---|---|---|
| option-ext | 0.2.0 | MPL-2.0 | MPL-2.0 |
| redox_users (Redox only) | in `Cargo.lock` | MIT | MIT |
