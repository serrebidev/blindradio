# BlindRadio

Screen-reader-first internet radio. Rust. Windows, macOS arm64, Linux.
`crates/blindradio-core` = engine, no UI. `crates/blindradio` = wxDragon app. `crates/xtask` = packaging.

## Build and test
- Build: `cargo build`. Gate: `cargo test --workspace`, `cargo clippy --workspace --all-targets`. Gate = `ci.yml` on GitHub Windows runner, run by release.
- Desktop UI, real window, takes keyboard: `cargo test -p blindradio --test ui -- --ignored --test-threads=1`.
- First UI run after rebuild loses keys, tests fail at random. Rerun before believing. Rare single flake remains, passes alone.
- Installed copy running = test exe exits, "the window appears" times out. Instance name comes from `USERNAME`: set it to anything else for the test run.
- Network tests: `tests/live*.rs`, `#[ignore]`.
- Ear check: `cargo run -p blindradio-core --example probe --release [warm_secs]`. Latency: `--example tune`, numbers in `doc/latency.md`.

## Windows prerequisites
- MSVC Build Tools 2022, CMake, Ninja, LLVM (`winget install LLVM.LLVM`).
- bindgen needs libclang: `LIBCLANG_PATH=C:\Program Files\LLVM\bin`.
- `cl.exe` missing: run `"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"` first. Ninja comes from there too.
- Link fail `wxd_PrintData_*`: wxdragon feature variants share one CMake cache, OFF sticks. Delete `target/debug/wxdragon_sys_cmake_build/build/CMakeCache.txt`, `target/debug/build/wxdragon-sys-*`, `target/debug/.fingerprint/wxdragon-sys-*`. Rebuild inside vcvars.

## Rules
- Unmaintained dep = replace now, never accept. Research first: web, GitHub by stars and by recent, best maintained wins.
- Deps never pinned: `version = "*"`, newest. `cargo update` before release. `cargo audit` clean except accepted below.
- No FFmpeg, no shipped codec DLLs. Decoders pure Rust, compiled in. FFmpeg only makes test fixtures.
- Every text a user can see or hear = `patois::t("...")`, whole sentence, `{name}` for values, in core too. Fixed table in core: `crate::t("...")` marks it, `patois::t` where shown. Then `cargo run -p blindradio --example gen_pot`, `msgmerge` into `po/pl.po`, translate. Android: same in its `native/`, its `po/` holds core texts too.
- `crates/po` compiles `po/*.po` in the build script, pure Rust. Never `patois_build::compile_translations`: needs `msgfmt`, runners have none, only warns (0.3.49 shipped English).
- Strings terse. Error Display = inner text only. UI adds prefix.
- Hard tabs, edition 2024. Never `cargo fmt --all`: repo not fmt-clean, churns ~30 files. Format touched lines only.
- Audio by ear: no pause between stations, hiss fills gap (`MixerCmd::Tune`). Ring never drops audio. Start cushion stays 1 s (`ring::CUSHION_MS`). Never trade gaps for latency.
- Every user-facing change: `CHANGELOG.md` under next version, never under published one. Update `doc/readme.md`.
- Known shortcut = `ponytail:` comment. List: `git grep 'ponytail:'`.

## Code map
- Android app = repo `serrebi/BlindRadio-Android`. Uses `blindradio-core` from this repo's `main` by git, JNI in its `native/`. Core API change = rebuild it there too. `Output::set_paused` exists for it (phone sleeps while stopped); desktop never pauses.
- `app.rs` = `App`, `run`, `poll`. Children in `app/`: `status`, `dial`, `stations`, `recording`, `global_keys`. Child sees App privates. Child method called elsewhere = `pub(super)`.
- `dialogs/browse.rs` = model + tests. `dialogs/browse/view.rs` = window.
- `speech.rs` = message path: NVDA (`nvda.rs`), then JAWS (`jaws.rs`), then UIA live region. JAWS path never run under JAWS: won't launch it beside owner's NVDA.
- `Settings.disabled_sources` = browse ids turned off (`tunein`, `net/bbc`), Sources tab in `dialogs/features.rs`. `Sources::set_disabled` filters Browse + Search. New directory: add to `Sources::directories`. Radio Receivers stays in that list (Settings, Android), Browse filters it out of `dir`: it is a root.
- `status_strip.rs` = own window + hand-built UIA provider, so NVDA+End finds status bar. Read its header before touching.
- `sources/live365.rs` reads web page data, no open API. Site rewrite empties it. How: `docs/radio-directory-sources.md`.
- Search = `Sources::search_each`: every directory own task, batches as they answer, each station with its row, best match first (`sources/relevance.rs`), receivers last. First batch waits up to 1.2 s for Radio Browser + TuneIn: user lands on it. `search` = all of it, same order (replacement, tests). New directory: add to `SEARCHED` + `ask_one`. Whole-list directory: add to `warm`, parse in `spawn_blocking`. Late task is let go, not aborted: its download fills the cache.
- `sources/moondust.rs`: Search uses kept copy of whole dataset (`moondust.tsv.gz` in data dir), never per-country files. Browse uses those.
- `sources/orb.rs` = Online Radio Box: reads web pages, no API. Terms do not offer this use, owner's call. Browse, search, week of songs. Match by stream, or name + country: name alone shows wrong station's songs. How: `docs/radio-sources-research-2026-11-04.md`.
- `receiver/spy.rs` = SpyServer (`sdr://`): IQ over TCP, FM demodulated here. Digital gain `0xFFFFFFFF` = server picks. Address fragment `#region=2` = Americas.
- OpenWebRX folder link ends in `#fm`, `#am`, `#dab`, `#vhf` (`Want`): goes to such a band by itself only when alone. Band change = moves all on that radio, ban by score: `BandRest`. Seek capped, uneven pace: FM-DX Scan Guard bans sweeps (50 even steps, 5 MHz).
- `receiver/uber.rs` = UberSDR: POST `/connection`, then `/ws`, zstd frames. Rate changes with mode, resampled to 48 kHz. Commands gathered 100 ms, 429 = sent again.
- `Seek`: stereo or RDS = station, stop at once. Strength alone = one step past, back. FM-DX: first answer after tuning has old station's signal, stereo comes after 0.3-0.8 s, RDS 0.5-1.2 s, neither 100 kHz beside it (8 tuners measured 2026-12-31). Under 20 dBf = hiss. Below FM: strength only, 60 channels, readings settle within 1 s. Android has own seek loop over same `Seek`.
- Tune button = apply changes; nothing changed = `Fine`, best spot. AM: filter closed to 1 kHz (`Narrowed`, Drop gives it back), else strength is flat over 10 kHz and says nothing. Any new way to stop a search: drop `Seeking`.
- `receiver/chat.rs` = receiver chats. `chat::write`, `chat::news(url, &mut seen)`, `State.chat`. FM-DX: `chat` socket, only if owner turned it on, no answer = none. OpenWebRX+: `allow_chat` in config, same socket. UberSDR: `ws/dxcluster`, `chat_enabled` in description, join only on first message (join is public). Own message = the server's echo, 10 s without = `Message not sent`. FM-DX lines carry writers' IPs: never show. Live tests: read only, never post on somebody's receiver.
- `*.proxy.kiwisdr.com` = half of KiwiSDRs, listed without port. Relay limits connections per IP: too many = all refused for minutes, looks like "down", check from outside. `kiwi_direct` skips port 80 redirect, `moved` never asks again there. Tests: few plays.
- `sources/receivers.rs` speed: `said` = one shared answer per receiver, `hearing` = open after `wait`, late answers still kept. Lists up to 2 h old shown while new ones load. `receiver::KNOWN` = kind by address: Kiwi, OpenWebRX, UberSDR play without reading page, `moved` reads it when that fails.
- `sources/frequencies.rs` = EiBi schedules for Frequency Directory (`dialogs/frequencies.rs`). File name by season. Codes: `data/eibi-names.tsv`.
- Left out: WebSDR (list forbids reuse), PhantomSDR (no FM), VibeServer (11 servers, 7 one person's), TV (no decoder). Checked 2026-12-30.
- `receiver.rs` = FM-DX, KiwiSDR, OpenWebRX: page spotted in `net::open` (`Opened::Receiver`), WebSocket session feeds decoder through `Hls` struct in `stream.rs`. Station URL = receiver page, tuning in link (`?f=4625usb`, `#freq=,mod=`). `state(url)`, `tune(url)` = all UI needs. FM-DX tuning moves every listener: never tune without user. Saved FM-DX link `#freq=98500000` (SpyServer `#region=2,freq=`) tunes only when `alone`. Never warmed: holds slot. FM-DX: keep `/text` socket open whole session, server counts listeners by it, 0 left = back to default frequency after 10 s or tuner off. 8 commands in 20 ms = IP ban: `FM_GATHER`. Lists: `sources/receivers.rs`. `change(url, Change)` = width, squelch, decoder, tone, mono. Mono hits every listener too. Protocols learned from StreamSift (MIT). Live check: `cargo run -p blindradio-core --example receivers`.
- `page::find` = `detect`, then `page/browser.rs` (hidden Chrome/Edge over DevTools, own temp profile, not on Android), then `Sources::of_site`. UI calls `find`.
- `sync.rs` = favorites through a shared folder: one log per device, newest change wins. Order: `merge`, `apply`, save library, `Merged::save`. Log saved before library = favorites read as removed.
- `live.rs` = YouTube, Twitch links: own nightly yt-dlp + Deno in cache dir, process not crate, no FFmpeg. Android: `live_direct.rs` instead (no helpers there): YouTube visionOS player API + visitor id from page, Twitch GQL token + usher, audio rendition. `cfg!(target_os = "android")` in `lookup`, `needs_install`. Network check: `cargo test -p blindradio-core live_direct_network -- --ignored --nocapture`. Station saves link, never stream: expires, holds IP. Hook = `net::open_at`. Never warmed, never in `ResolveCache`. `yt-dlp` crate = GPL + FFmpeg.
- `sources/played.rs` = open song lists, picked from stream URL: Triton, Live365, laut.fm, AzuraCast, BBC, KEXP, Radio Paradise. `Sources::history`: own list first, ORB adds older rows.
- Live = what ring plays next, not newest audio. Servers burst on connect (WNYC ~15 s). Burst sits in `PcmRing`, stays ahead of listener. `ShiftStatus::live_frame` takes it off: seek, pause, behind-live use that, never `live_edge`.
- Recording taps in `stream.rs` follow the live feed. Original takes clean encoded bytes from the pump. WAV, MP3 and FLAC take PCM from the live decoder. Song splits use live titles. Background streams use their own slot and a closed playback ring so the decoder keeps running.
- `core/segments.rs` = title bookmarks, jump + write. Marks in ms on tuner timeline: decoded = frame time, ring = session time. Mode switch clears them. Title at playhead = `Tuner::heard_title`, never wall clock.

- `hls/playlist.rs` = adapter over `m3u8-parser`. Parser refuses whole playlist on one bad line: `tolerant` drops that line, retries. m3u8-rs dropped: pulled chrono, split a comma in #EXTINF into a fake segment. hls_m3u8 refused real playlists (EXT-X-VERSION 8, 10).

## UI traps
- wxDragon `Clipboard::set_text`, `get_text` open the clipboard themselves. Opened already = they fail on Linux and Mac.
- Screen reader names control from StaticText created just before it. Build label first. Creation order = name.
- NVDA reads focus ~125 ms after menu closes, cancels speech. New path that returns focus: call `speech::focus_returning()`, message waits 500 ms (`FOCUS_SETTLES`), flushed in poll.
- wxDragon passes events on. Consume with `event.skip(false)`, or key acts twice. Unhandled: `skip(true)`.
- `app.selected` survives move onto main tree folder. Station command uses `App::station_here` (Ctrl+C, Ctrl+X: `focused_station`). Set a station first, then dispatch `Play` = trap on folder: use `App::play` or `PlayFavorite`. Dialogs empty `selected` on folders themselves.
- Same station id can sit in several folders. Never find row by id first. Use row's parent (`DialTree::selected_home`).
- Per-key path stays cheap: no `refresh_dial`, no disk, no window text. Each costs NVDA more than the app. Tree rebuild was ~600 ms on 210 rows. `now_playing` defers to poll, volume uses `save_settings_soon`.
- Settings tabs: new control takes panel as parent. Alt letter unique per tab. Notebook fit ignores tab strip width: long tab title hides tabs behind arrows. UI test catches it (`Spinner`).
- Linux: wx names the outer GTK widget, focus is on the inner one. `gtk_names.rs` hooks `focus-in-event`, copies the text of the label before the control. Same rule: label first.
- Linux: wx `SetItemText` repaints only, no GTK `row-changed`, screen reader keeps old text. `a11y_tree::row_changed` sends it.
- Hidden page control cannot take focus. Dialog `first` focus = notebook.
- Mac: wx "control" = Command. Physical Control = `keys::Held.raw`, from raw key flags. Menu text must be `Ctrl`, `RawCtrl` (`menu_chord`), wx drops `Cmd`. Speech = `spoken_chord`. `global-hotkey` `Ctrl` = Control: `hotkeys::registered`.
- Windows: `replaces_window` in `dialogs/mod.rs` = closes the open one (Search, Browse, lists). All others open over it, Escape goes back. Parent = `App::top_window()`, never the frame. `App::windows` = stack. Switch asked for deeper down: `hand_down` closes each window until the one asked for.
- `context_menu::popup` adds Playing Station Info to every menu itself.
- New `Action`: `action.rs`, `keys.rs` (enum, `ALL` count, `tab`, `id`, `label`, `action`, `menu_key`), `menus.rs`, `app.rs` no-op arm if modal, `main_window::dispatch`.
- UI tests: uiautomation `{space}` never delivers Space, use `press` table. Browser opening steals foreground, next key lost.
- Windows shutdown: wx asks by closing the frame, any veto there blocks it. `main_window::bind` takes `QUERY_END_SESSION`, `END_SESSION` on the wx app, saves in `App::end_session`.
- Timer and close handlers run while a `confirm` holds `App`: `try_borrow`, never `borrow`.
- `TaskBarIcon::on_left_up` Windows only. Linux `on_left_down`. macOS no click event.
- SomaFM empty-replies any UA containing `blindradio`. Use `Blind-Radio/x`.

## Secrets
- New token in settings: `#[serde(serialize_with = "crate::secret::seal", deserialize_with = "crate::secret::open")]`.
- Windows: DPAPI, this user only. Other PC or account reads blank, next save writes blank. macOS, Linux: plain, file mode 600.
- Token fields stay unmasked on purpose: screen reader reads masked field as stars, user cannot check paste.

## Docs
- Spec: `docs/superpowers/specs/2026-10-26-blindradio-desktop-design.md`.
- Plans: `docs/superpowers/plans/`. All done, history only. Older ones mention local release, gone now.
- User guide: `doc/readme.md`. F1 in app, converted at build. Changelog embedded same way.
- NVDA manual test: `doc/nvda-test-plan.md`.
- Directories: `docs/radio-directory-sources.md`. Encoded ring: `docs/encoded-ring-buffer.md`.

## Release
- Version = BlindRadio-Android's, always the same number. Release here = release there too. Feature in one app = check the other.
- GitHub runners only, publish to Forgejo. Never Forgejo dispatch, never local build for release. Start: `gh workflow run release.yml -R serrebidev/blindradio --ref main -f version=X`. Dry run: add `-f dry_run=true`, builds + signs, publishes nothing, leaves branch `dry-run/vX` on GitHub + Forgejo: delete both. Left on Forgejo = its sync puts the old commit back on GitHub. Build jobs check out the bump's SHA, never the branch.
- `## X` in `CHANGELOG.md` on main first, pushed to both remotes. Gate (`ci.yml`), bump, Windows, Linux (ubuntu-22.04), macOS (arm64) run at once. Publish needs gate + all three: pushes bump to Forgejo main, tags, release, uploads. Failed run = nothing published, rerun starts over. Tag exists = refused.
- GitHub sync disables auto triggers: workflows = workflow_dispatch only. Push CI on GitHub off; gate runs inside release.
- Bump edits own version in `Cargo.lock` too, then `cargo metadata --locked`. Manifest alone = cargo re-resolves `*` deps, drops to older copies in lock, ships what gate never tested.
- Windows assets Authenticode-unsigned. Minisign on everything.
- Publish needs 10 files: zip, setup.exe, dmg, AppImage, tar.gz, each with `.minisig`.
- Check after: `cargo xtask update-check <old version>`: asks Forgejo, downloads, verifies.
- Build one OS by hand: `cargo xtask dist-windows` (`BLINDRADIO_UNSIGNED=1` skips signtool), `dist-macos`, `dist-linux` in `tools/linux` container. AppImage launch check passes only as exit 124.

## Sona Linux
- `package.nix` = Nix recipe. Git dependency moves in `Cargo.lock` (`cargo update`) = its `outputHashes` line too: `nix flake prefetch`.
- Sona pins rev + hash in `sona-linux/Sona` `team-software/catalog.json`. After each release: PR there with new version, rev, hash. `update::from_nix` = own updater off.
- One crate version from two sources breaks Nix vendoring: why `live-region` is patched in `Cargo.toml`.

## Signing key
- `cargo xtask minisign-key <dir>` writes `minisign.key`, `minisign.pub`. Sign any file: `cargo xtask sign <file>…`.
- Secret = repo secret `MINISIGN_KEY`, never git. Forgejo cannot read it back. Keep key file backed up.
- Key lost = rotate = installed copies never verify again. Public half: `crates/blindradio/assets/minisign.pub`. Change takes new release.

## Accepted, not fixable here
- `uiautomation` patched to `vendor/uiautomation` (`Cargo.toml`), UI tests only: upstream uses chrono, RUSTSEC-2026-0543, for one stopwatch. Upstream drops chrono = delete `vendor/`, drop patch.
- `shipfitter` patched to fork `serrebidev/shipfitter` branch `zip-9` (`Cargo.toml`): upstream pins zip 8, RUSTSEC-2026-0367, 0368, 0369, 0429. Upstream takes zip 9 = drop patch, delete fork.
- `wx-utils` = `vendor/wx-utils`, 0.5.3 + Mac Control key (`raw_control_down`, `same_keys`, Control check box): upstream capture ignores it, issue 24. Version 0.5.999: `*` and shipfitter (`^0.5`) both pick it, upstream 0.6 would win over it silently. Upstream does it = delete, drop patch.
- `paste` = `vendor/paste`, shim over `pastey` (`Cargo.toml` patch): wxdragon names paste, RUSTSEC-2024-0436. wxdragon moves to pastey = delete shim, drop patch.
- `heapless` 0.8 unsound warnings RUSTSEC-2026-0574..0582: via `flacenc` 0.5.1 only, newest, still on 0.8. flacenc uses `heapless::Vec` of f64/u8 only, advisories hit Spsc, Deque, IndexMap, SortedLinkedList, treiber stack. flacenc takes heapless 0.9 = `cargo update`, drop line.
- `unsafe` in `status_strip.rs`: COM vtables for UIA provider. No safe form without new dep.
