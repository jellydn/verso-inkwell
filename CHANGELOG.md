# Changelog - Verso (jellydn's modifications)

This fork, [jellydn/verso-inkwell](https://github.com/jellydn/verso-inkwell), is [ShaderCompilation/Verso](https://github.com/ShaderCompilation/Verso) with support for a Kindle without Amazon's powerd, such as a Kindle running the [Inkwell](https://github.com/pragyaangaur/inkwell) home screen. Upstream keeps this out of tree ([#118](https://github.com/ShaderCompilation/Verso/pull/118)), so the fork merges upstream `master` as it moves, and this file records each sync and every change that differs from upstream.

## [2027-01-02] - Sync with upstream 0.7.2

### Base
Upstream Verso 0.7.2 (Android 1.2.0), ShaderCompilation/Verso@f22169ee, 85 commits after the last base. Fork PR [#37](https://github.com/jellydn/verso-inkwell/pull/37).

### Upstream changes
- Upstream merged all 12 of the fork's upstream PRs: ShaderCompilation/Verso#156–#159, #167, #168, #171, #172, #179, #181, #182 and #183. Several were squash-merged, so the same change is in both histories. Each `CRENGINE_FIXES` font patch is applied once.
- Android, Kobo, dictionary lookup, catalog and frontlight fixes.

### Conflicts
- `crengine-sys/shim/verso_cre.cpp`: took upstream's place for the hyphenation rule (#183), after the colour CSS, so the rule is there once.
- `docs/user-guide.md`: took upstream's text for Hyphenation and Book margins, and its new half-point Size steps. Kept the fork's sentence about the 25 MB and 64 MB book-font limits.
- `scripts/test-launcher.sh`: the cleanup list has upstream's `wait-again` and the fork's `mounts`.

## [2026-12-31] - Book fonts, Book margins and hyphenation

### Added
- **Book fonts up to 64 MB on devices with 400 MB or more of memory** ([#33](https://github.com/jellydn/verso-inkwell/pull/33)). A `CRENGINE_FIXES` patch makes crengine's 25 MB embedded-font limit a variable. The e-reader app sets 64 MB when `MemTotal` is 400 MB or more, so a PW4 shows a book such as Japan.epub (PMingLiU.ttf, 27.4 MB) in its own font. Smaller devices and the Android app keep 25 MB. There is no setting, because a switch did not fit on a 6" screen. On such a device every book is laid out again once. Fork-only; see ShaderCompilation/Verso#180.

### Fixed (now also upstream)
- **A refused book font warns once** ([#32](https://github.com/jellydn/verso-inkwell/pull/32), ShaderCompilation/Verso#181). crengine remembers, for each book, the fonts it refused for their size, and stops opening them again for each chapter.
- **Book margins off also clears a chapter-wrapping `div` or `section`** ([#35](https://github.com/jellydn/verso-inkwell/pull/35), ShaderCompilation/Verso#182). This removes the 1.7 em gap on the right of Japan.epub.
- **Hyphenation on wins over a book's `hyphens: none`** ([#36](https://github.com/jellydn/verso-inkwell/pull/36), ShaderCompilation/Verso#183). Headings and `<nobr>` still are not hyphenated.

## [2026-12-30] - Sync with upstream 0.7.1, Kindle fonts under Inkwell

### Base
Upstream Verso 0.7.1 (Android 1.1.1), ShaderCompilation/Verso@20801c24, 8 commits, no conflicts. Fork PR [#31](https://github.com/jellydn/verso-inkwell/pull/31).

### Added
- **The Kindle's own fonts under Inkwell** ([#29](https://github.com/jellydn/verso-inkwell/pull/29), `platform/storage.rs`). Inkwell's Alpine root has no `/usr/java/lib/fonts`, so Verso now reads `/proc/1/root/usr/java/lib/fonts` when that path is missing. Japanese books get TBMincho and TBGothic: 153 fonts register, not 66. The stock UI is not changed.

### Fixed
- **`wlan down` runs on its own thread** ([#26](https://github.com/jellydn/verso-inkwell/pull/26), `own_sleep.rs`). A power press while Wi-Fi goes down (up to about 6 s on a PW4) now wakes the book at once. Two `wlan` calls never overlap. On exit, Verso waits for the thread and then tries `wlan up`, which can still fail. Refs #17.

## [2026-12-29] - Syncs with upstream 0.6.x and 0.7.0, Kindle sleep fixes

### Base
- Upstream ShaderCompilation/Verso@84fc6e53, 27 commits, fork PR [#14](https://github.com/jellydn/verso-inkwell/pull/14): Simplified Chinese, report uploads, Kobo Allwinner display and power, Browse group order. One conflict in `verso-core/src/store/position.rs`: took upstream's order of `sync_home` and the cache update, and kept the fork's flush-recovery fix.
- Upstream ShaderCompilation/Verso@d817c000, 66 commits, no conflicts, fork PR [#24](https://github.com/jellydn/verso-inkwell/pull/24): Windows and macOS desktop (`verso-desktop`), progress-sync fixes, a Hungarian keyboard. Also moved `is_uuid` into `storyteller.rs`, because upstream's Kindle build failed without the `audio` feature.
- Upstream Verso 0.7.0 (Android 1.1.0), ShaderCompilation/Verso@4375c683, 52 commits, fork PR [#28](https://github.com/jellydn/verso-inkwell/pull/28): a Japanese deinflector, a Hungarian translation, Android Library folders. Two conflicts in `storyteller/downloads.rs` and `storyteller/sync.rs`: took upstream's own `is_uuid` fix.

### Fixed
- **Kindle build after the first sync** ([#16](https://github.com/jellydn/verso-inkwell/pull/16)). `own_sleep.rs` handles the shared sleep machine's new `Darken` action, so the light goes off when the sleep screen shows. A long Power hold also turns it off.
- **One press wakes, and Wi-Fi survives a refused suspend** ([#18](https://github.com/jellydn/verso-inkwell/pull/18)). A press during `wlan down` wakes the book, Wi-Fi comes back after a suspend refused with EBUSY, and presses queued behind the waking one are dropped for a second. Refs #17.
- Test flakes: Kobo fakes save `SigIgn` before they log ([#19](https://github.com/jellydn/verso-inkwell/pull/19), fixes #15), the Notes style-edit test ([#20](https://github.com/jellydn/verso-inkwell/pull/20), fixes #12), and a provider call frees its place before it answers ([#23](https://github.com/jellydn/verso-inkwell/pull/23), fixes #22).

### Changed
- **CI runs the Shared crates job on Windows only** ([#27](https://github.com/jellydn/verso-inkwell/pull/27)). The fork's macOS runners stayed queued. CONTRIBUTING.md says so.

## [2026-12-28] - Sync with upstream

### Base
Upstream Verso 0.6.8 (Android 1.0.0), ShaderCompilation/Verso@549b5542 ("CI: remove duplicate save-if key in kindle job"), 574 commits after the last base.

### Upstream changes
- The library, document engine, core `Store` and settings paths moved into the new `verso-core` crate. The app's device store is now `app_store`.
- An Android app (`crates/verso-mobile`, `mobile/`), audiobooks and readalouds, Storyteller sync, and typed intake errors.

### Conflicts
- `verso/src/library/mod.rs`, `verso/src/document/mod.rs`: upstream left only app modules here. Took upstream's files and moved the MOBI dispatch, `library/mobi.rs` and the user font folder scan into `verso-core`.
- `verso-core/src/store.rs`: took upstream's. `own_sleep` and the no-wifid Wi-Fi rule moved to `verso/src/app_store.rs`.
- `verso-core/src/library/intake.rs`: kept upstream's `metadata` and `metadata_from_reader` and added MOBI to both. The MOBI sniff error is now `InvalidFormat::Mobi`.
- `verso-core/src/document/thread.rs`: kept upstream's skip of the EPUB DRM check for a verified file. A MOBI is always checked.
- `screens/catalog/sheet.rs`, `screens/mod.rs`: MOBI ranks after FB2 and before Audio; `Action::SleepAfter` stays next to upstream's `app_store::AutoRotate`.
- `user_font_folders` is now a field of `verso_core::paths::CorePaths`, set from the Kindle's device paths.

### Fixed
- **MOBI synopsis markup and Sleep after** ([#5](https://github.com/jellydn/verso-inkwell/pull/5)). A MOBI description keeps its paragraphs and entities, and a saved Sleep after value is checked when settings load.
- **Android reader opening race** ([#6](https://github.com/jellydn/verso-inkwell/pull/6), fixes #4, ShaderCompilation/Verso#156). A new reader opens only after the one it replaced is abandoned.
- **Finish dates** ([#9](https://github.com/jellydn/verso-inkwell/pull/9), ShaderCompilation/Verso#157). A finish and its date are recorded under the book lock, and statistics seeding takes that lock. A finish made during the first library scan no longer gets its date twice.
- **Position writer recovery and library index** ([#13](https://github.com/jellydn/verso-inkwell/pull/13), ShaderCompilation/Verso#167 and #168). A flush reports a failed save recovery, and the library index is current after a drain.
- Test flakes: the catalog Open-after-download test ([#11](https://github.com/jellydn/verso-inkwell/pull/11), fixes #10, ShaderCompilation/Verso#159) and a Storyteller test that read the status too early (#9).

## [2026-12] - Kindle without powerd

### Base
Upstream Verso 0.6.8, ShaderCompilation/Verso@b788d6cd ("Mark the Kindle Scribe (2022) as tested").

### Added
- **Launcher starts where lipc is missing and `/mnt/us` is noexec** (`dist/kindle/verso/verso.sh`, `dist/launcher/shared.sh`). The awake check is skipped only when `lipc-get-prop` is not installed; the 120 s start timeout still covers a bad start. Where the userstore is mounted `noexec`, Verso runs from a copy in `/tmp`. `inkwell` is a known launch source. Fixes ShaderCompilation/Verso#102.
- **Runs without powerd** (`platform/kindle/own_sleep.rs`). When `lipc-wait-event` is not on `PATH`, the Kindle backend starts no lipc listeners and runs the Kobo sleep machine from the power button devices. A press that both PW4 devices report counts once, a hold suspends (the home screen owns power-off), and every resume wakes. It suspends with `mem`, turns the frontlight off before and on after through sysfs with a PW4 table measured in the stock UI, and keeps the awake state in memory. USB reads as unplugged.
- **Wi-Fi survives a sleep.** Where the home screen has a `wlan` script (Inkwell's `/usr/local/bin/wlan`), Verso runs `wlan down` before each suspend and `wlan up` after it, because the PW4's Broadcom driver does not survive a suspend while loaded. A `down` that fails skips that suspend.
- **Wi-Fi is read from `wlan0`** (`platform/wifi/mod.rs`). There is no wifid, so Wi-Fi reads as on while `wlan0` is up. Verso never switches it; the home screen's Wi-Fi app does.
- **MOBI books** (`verso-core/src/library/mobi.rs`). The library lists `.mobi` files, with title, authors, language, description, subjects and cover read from the EXTH records, and crengine opens them. A DRM-protected MOBI shows the DRM notice. Language detection samples PalmDOC text. Web uploads accept MOBI; OPDS catalogues still offer only the formats they did. AZW3 and KFX are still unsupported. Refs ShaderCompilation/Verso#150.
- **Fonts in subfolders of `/mnt/us/fonts`** (`verso-core/src/document/mod.rs`, `platform/storage.rs`). On the Kindle, Verso also registers the fonts in each folder directly inside `/mnt/us/fonts`, one family per folder, which is how Inkwell's Books saves its Get fonts downloads (Google Fonts and ebook-fonts' Core set). Hidden folders (a download in progress) and a folder named like a family a Downloads pack has, such as `Libron`, are skipped. Upstream reads only the files directly in `/mnt/us/fonts`. Adding or removing such a folder lays books out again once.
- **Settings → Display → Sleep after**: 5, 10, 15, 30 or 60 minutes, 15 by default. Shown only where Verso runs sleep itself.

### Tested
Kindle Paperwhite 4, firmware 5.18.1, under Inkwell: start from home, page turns, frontlight, sleep and wake on the button and on Sleep after, Wi-Fi back after the wake, progress sync, dictionary downloads, and exit to home.

### Known gaps
- `verso-mdns` still runs from the noexec userstore. It does not stop the reader.
- The frontlight table is PW4-only. A PW3 is untested.
- Once, a first sleep stayed on the sleep screen for more than a minute before the suspend. It has not happened again.

### Releases
- [v0.6.8-inkwell-poc2](https://github.com/jellydn/verso-inkwell/releases/tag/v0.6.8-inkwell-poc2), unsigned, with no `latest.json`, so Verso's own updater ignores it.

## Syncing with upstream

Merge upstream, never rebase `master`, so people who install from the fork never see history rewritten:

```sh
git fetch upstream
git switch master
git merge upstream/master
```

Then add an entry above with the upstream commit and version, the main upstream changes, any conflicts and how they were resolved, and confirm that the changes listed here are still in place. Upstream's big refactor in ShaderCompilation/Verso#146 will touch `platform/kindle`; expect that sync to need care.
