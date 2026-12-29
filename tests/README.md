# Local regression fixture

Only use a throwaway loopback Samba server. No NAS credentials or personal
media are needed. Generate a fresh fixture with
`python3 tests/create_cover_fixture.py /tmp/new-smb-cover-fixture`
(Python Pillow and FFmpeg). Export its `Music` subdirectory as a **read-only**
Samba share named Music on a disposable container, require SMB2+ signing,
and use the throwaway credentials lab / lab-test-only. Bind to a unique
127.0.0.1 port, not a public interface.

Run `python3 tests/smb_covers.py <0.1.1 executable> <0.1.2 executable> 127.0.0.1:<port> <fixture dir> <rpc-output.json>`.
ARM64 executables may be invoked through wrapper scripts for QEMU.
This test deliberately replaces/deletes only the synthetic JPEGs inside the
marker-guarded fixture. Recreate it before another run. `smb_rpc.py` validates
audio streaming/pause/resume/seek and credential isolation.

Optional: with Playwright and Google Chrome, run
`python3 tests/panel_cover.py <exact YaJarvis 0.11.7 jarvisd/ui/src/state/player.js> <rpc-output.json>`.
It executes the exact artOf/setArt helpers and decodes the real IPC artwork
in Chromium; it is not a full-device panel test.

## Dashboard regression (0.1.3)

Use a fresh synthetic Samba fixture with one valid cover (the test expects one
cover; remove Other Artist and Cyrillic JPEGs from your throwaway fixture).
Run `python3 tests/smb_dashboard.py <0.1.2 executable> <0.1.3 executable> 127.0.0.1:<port> <dashboard-rpc.json>`.
This verifies the actual provider snapshots before/after, unchanged Remote
state, pause/resume, and the unchanged cached tracks and artwork.

For the actual dashboard component test, prepare a separate scratch directory
from public YaJarvis 0.11.7 commit
`3afeeed0eaf8e0d36cbf8d46964133c4bae3f087`, containing its root
package.json, package-lock.json and jarvisd/ui/src. Use the pinned dependencies
from that lockfile. Copy `dashboard_widget_main.js` to scratch as main.js,
`dashboard_widget_index.html` as index.html and
`dashboard_widget_vite.config.js` as vite.config.js; build with Vite
(`node node_modules/vite/bin/vite.js build`). The harness mounts the original
HomePlayer component and its actual state management and CSS; only the local
API responses are simulated. Run
`python3 tests/dashboard_browser.py <scratch/dist> <dashboard-rpc.json> <results>`
with Playwright + Chrome. It asserts the 0.1.2 red state, 0.1.3 green state,
and retained cover on pause. This is not a physical-station test.

## Library grouping regression (0.1.4)

`python3 tests/smb_grouping.py <0.1.3 executable> <0.1.4 executable> <grouping-rpc.json>`
creates a fully synthetic existing cache (including 8 albums/82 tracks
with mixed Latin/Japanese tag names). No SMB server is contacted. It checks
actual API2 grouping, track membership, raw tags, old album IDs, cover data,
URI setup and unchanged cache, plus separate roots/compilation/case variants.

To render the original YaJarvis 0.11.7 collection UI from these RPC values,
prepare the same exact-commit Vite scratch described above. Copy
`grouping_widget_main.js` as main.js, `grouping_widget_index.html` as
index.html, `grouping_widget_vite.config.js` as vite.config.js and
LibraryHarness.svelte at the scratch root. Build, then run
`python3 tests/grouping_browser.py <scratch/dist> <grouping-rpc.json> <results>`
with Playwright + Chrome. This mounts the original PluginLibrary component
and its actual filters; the harness forwards synthetic API results and uses
the same externalPlaylist key-change flow as its Player parent. It is not
a physical-station test.

## Folder-based grouping mode (0.1.5)

`python3 tests/smb_folder_mode.py <0.1.4 executable> <0.1.5 executable> <folder-mode-rpc.json>`
uses an entirely synthetic existing cache with 40 guest-artist credits in
one physical album; verifies exact membership, raw tags, old IDs, search,
covers, reversible switching and unchanged cache bytes and modification time.

Use the same unmodified PluginLibrary harness from the grouping regression:
`python3 tests/folder_mode_browser.py <scratch/dist> <folder-mode-rpc.json> <results>`.
The old UI renders 40 guest-name rows in tag mode and one artist/album in
folder mode, and opens all 40 tracks.

`python3 tests/smb_mode_during_play.py <0.1.5 executable> 127.0.0.1:<port>`
uses the original synthetic Samba fixture from the cover test; toggles
grouping during actual PCM streaming and verifies playback isn't interrupted.

## Natural next-track and native collection context (0.1.6)

`python3 tests/smb_autonext.py <executable> 127.0.0.1:<port> [rpc.json]`
uses only the synthetic local SMB fixture. The original 0.1.5 fails on its
first album-row playback assertion (queue empty); 0.1.6 preserves the exact
collection queue from the selected position, natural EOF, stop/pause/seek,
repeat, single-track search and contextual enqueue. Invalid cross-group
membership is rejected; index stays byte-identical.
`python3 tests/autonext_browser.py <original 0.11.7 full static panel> <folder-mode-rpc.json> <results>`
checks native desktop and mobile collection-row clicks and add-to-queue
actions from actual RPC-derived collection rows; no core UI changes.

## Combined folder tree + natural auto-next (0.1.7)

Use a disposable loopback Samba share with the generated original test tones and JPEGs only. Run these on the exact candidate (and repeat through QEMU for ARM64):

- `python3 tests/smb_tree.py <0.1.6-autonext executable> <0.1.7 executable> <tree-rpc.json>` — hierarchy, opaque contextual folder rows, pagination, same-name paths, ordinary collections/search/cache parity without NAS access.
- `python3 tests/smb_autonext.py <0.1.7 executable> 127.0.0.1:<port>` — ordinary collection row context, natural EOF, last/raw ID, stop/seek/pause/resume, repeat, forged context.
- `python3 tests/smb_folder_autonext.py <0.1.7 executable> 127.0.0.1:<port>` — direct folder row click in actual Samba, natural ordered next and confirmed title/art/duration, raw IDs and folder membership, explicit recursive folder play, one-row enqueue, repeat and unchanged index.
- `python3 tests/smb_tree_play.py <0.1.7 executable> 127.0.0.1:<port>` — recursive tree play emits PCM and widget identity/art.
- `python3 tests/smb_mode_during_play.py <0.1.7 executable> 127.0.0.1:<port>` — grouping-mode switch does not interrupt PCM or mutate the index.

Folder row IDs are `c:d-<opaque folder digest>:<raw track digest>`. The raw ID in player/search/cache/queue is unchanged. For >250 tracks the selected file plus up to 249 ordered successors remain playable (also covered by Rust `folders::tests::exact_subtree_and_limit`). The actual user UI requires the independent feature-detected core frontend extension; test it against `tree-rpc.json` using the `tree_browser.py` harness. The fixture is synthetic; never use personal media or a real SMB password.
