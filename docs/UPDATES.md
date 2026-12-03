# Updates

Norse Vecpixel can look for a new version of itself and, when it runs as an AppImage, replace
itself with it. The code is `crates/nvp-update` (a small, self-contained updater) and the card in Help > About (`crates/nvp-ui/src/updateui.rs`).

## Nothing is automatic

* There is no check without the person's consent: no silent check at start-up, no timer and no
  background polling.
* A check happens only when the person presses **Help > Check for Updates…** (or the button in
  the About window's Updates card), or answers **Check now** to the reminder below. It is one
  HTTPS request to the GitHub Releases API of `Norse-Software/NorseVecPixel`
  (`https://api.github.com/repos/Norse-Software/NorseVecPixel/releases…`), with the generic
  User-Agent `norse-vecpixel-update` and no other data: no version in the address, no cookies, no
  tokens, no identifier, no machine or document data.
* Installing happens only after a second click ("Download and Install" in Help > About).
* Agents (the MCP API) have no command for it, and the reminder settings are not agent settings.

## The reminder for old versions

The program knows the day it was built (`crates/nvp-update/build.rs` writes it as `NVP_BUILD_DAY`;
with `SOURCE_DATE_EPOCH` set the day comes from there, so release builds are reproducible: the
release container sets it to the time of the commit). A build day is never taken as earlier than
the month the version names (`26.11.1` = 1 November 2026). The rules are pure functions in
`crates/nvp-update/src/remind.rs`:

* A version more than **60 days** old (by the computer's clock) may ASK, once per run, in a small
  card at the bottom right that does not block the work (`updateui::reminder_window`). It waits
  until the windows of the start (New Document, recovery, the welcome tour) are answered.
* The card says in plain words that the program will make one request to api.github.com without
  any identifier, and offers **Check now**, **Ask me later** and **Never check automatically**.
  The close cross means "Ask me later".
* **Ask me later** waits 7 days; after **Check now** the next question waits 30 days; **Never
  check automatically** turns the reminder off. Preferences > General has the same switch
  ("Remind me to check for updates when this version is over 60 days old"). The choice and the
  days are kept in `settings.txt` (`update_reminder`, `update_asked_day`, `update_checked_day`).
* **Check now** runs the ordinary check (the job of the Updates card) without opening a window.
  A newer version, or a check that did not work, becomes a short line in the status bar; a click
  on it opens Help > About with the Updates card, where the person decides. "Up to date" is a
  passing message.
* A wrong clock does no harm: a date before the release means "not old" (no question); a
  remembered day in the future counts as long ago, so the question comes once more and the new day
  is stored. No date or an unreadable one means no question.
* Only a window run asks. Headless runs (`--mcp`, `--mcp-socket`, `--run`, `--render`) and tests
  never do (the reminder is armed in `RuneApp::new` only), and unit tests point every check at an
  unused loopback port.

Failures are explained in the card: no network, GitHub's rate limit (HTTP 403/429, "try again in
an hour"), an AppImage on a read-only place or a copy that does not run from an AppImage (then
only the release page address is shown, with a button that copies it; nothing is installed).

## Versions

Versions are `YEAR.MONTH.N[-tag]`, for example `26.11.1-alpha` (tag `v26.11.1-alpha`). Cargo
needs semantic versions, so the month has no leading zero. Comparison: number by number, then a
version with a tag is older than the same version without one, and tags compare by name
(`alpha` < `beta` < `rc`). So `26.9.1 < 26.11.1-alpha < 26.11.1 < 26.12.1`. A pre-release of the
program also looks at pre-releases on GitHub (GitHub's "latest release" leaves them out); a
final version only at final releases.

The version lives in one place, `[workspace.package] version` in `Cargo.toml`. The About window,
`norsevecpixel --version`, the MCP server, the AppImage file name
(`NorseVecpixel-<version>-x86_64.AppImage`, made by `tools/deliver-appimage.sh`) all read it from
there. The `<release>` entry in `assets/no.norsesoftware.norsevecpixel.metainfo.xml` must be
added by hand for each version (a test fails when it is missing).

## What is checked before anything is replaced

A release must carry three files: the AppImage, `SHA256SUMS` (as `sha256sum` writes it) and
`SHA256SUMS.sig` (lines `sig <key id> <base64 Ed25519 signature>` over the exact bytes of
`SHA256SUMS`).

1. The program runs from an AppImage (`APPIMAGE` is set) whose file and folder can be written.
   Otherwise it says why and shows the release page address as text, with a button that copies it.
2. The build trusts at least one release key (`crates/nvp-update/release-keys.txt`, public keys
   only, built in). Without a trusted key the program refuses to install and says so; checking
   still works.
3. `SHA256SUMS.sig` holds a valid signature by a trusted key (checked before the download).
4. The version is bound to the signature. GitHub's tag and asset list are not signed, so the
   program only accepts the asset named exactly `NorseVecpixel-<version of the release>-x86_64.AppImage`
   and looks up the checksum of THAT name in the signed `SHA256SUMS`. An old signed release put
   under a newer tag (or with its AppImage renamed) is refused before anything is downloaded, and
   the version read from the signed file name must be newer than the running one.
5. The AppImage is downloaded to `<file>.new` (created new, mode 0600; a size above the 1 GB cap
   is refused before the request) while its SHA-256 is computed; it must match the line in
   `SHA256SUMS`.
6. The new file must be a plain file (not a link put there meanwhile); it gets the permission bits
   of the current file plus execute, never set-user-id, set-group-id or sticky bits. The current
   one is kept as `<file>.old` (one only) and the new one is renamed over it (atomic within the
   folder). Any failure before that leaves the installed file untouched and removes `.new`.
   Cancel works during the check and the download. Whether the folder can be written is tested
   with a probe file of a unique name, so an old probe file left in a read-only folder cannot
   make it look writable.

All addresses are https. Plain http is accepted only for a test feed on the loopback address
(`127.0.0.1`, `localhost`, `[::1]`, read strictly: user info, backslashes and anything after the
host or port are refused), and only in debug and test builds with a feed address given by
`NORSEVECPIXEL_UPDATE_FEED`; a release build and the GitHub feed never use plain http.

Not done: a signed version line inside `SHA256SUMS` itself. It would bind the version without
relying on the file name, but `sha256sum -c` warns about a line it cannot read, and the release
tool signs the file as it is, so the format stays as above (the file name already binds it).

After installing, "Restart Now" quits the ordinary way (unsaved documents are asked about) and
starts the new AppImage; "Later" leaves the new file for the next start.

## Signing a release (maintainer)

The program only verifies; it cannot sign. A release is signed with a separate release tool
(not part of this repository), on the maintainer's offline machine, with the maintainer's
offline key, and only for a release the maintainers have approved:

1. Build the AppImage in the release container (`bash tools/podman/build-appimage.sh --deliver`).
2. Write `SHA256SUMS` for the files of the release (`sha256sum NorseVecpixel-*.AppImage > SHA256SUMS`).
3. Sign it with the release tool, which writes `SHA256SUMS.sig`.
4. Upload the AppImage, `SHA256SUMS` and `SHA256SUMS.sig` to the GitHub release with the tag
   `v<version>`; mark alphas and betas as pre-releases.

The public key that goes into `release-keys.txt` is the line the release tool prints for it
(`release <id> <base64 key>`). Several lines may be trusted at once while a key is rotated. The
private key never enters this repository, a synced folder, a shared log, chat or issue.

## Tests

* `cargo test -p nvp-update`: version order, key and signature files, `SHA256SUMS`, the file swap,
  and (`tests/local_server.rs`) whole checks and installs against a small HTTP server on
  127.0.0.1 with throwaway keys made in the test: a signed release is installed, a changed
  `SHA256SUMS`, a signature by another key and a wrong checksum are refused, no trusted key and
  not an AppImage are refused, an old signed release under a fake higher tag is refused, a GitHub
  feed never fetches plain http, same or older versions are up to date, an alpha finds a newer
  pre-release, GitHub's rate limit is its own error, a check carries no version and no other header
  than the generic ones. `remind::tests`: the 60/7/30-day rules with injected dates and wrong clocks.
* `cargo test -p nvp-ui updateui`: the card's words and buttons in every state, the menu opening
  About and checking against a local server only when asked, the restart, the metainfo version;
  the reminder against a local server that counts requests (0 for a question, "Ask me later" and
  "Never", 1 for "Check now"), the status line and its click, the question's AccessKit names.
  `settings::tests` round-trips the reminder keys.
  Unit tests never reach GitHub: without an override the card points at an unused loopback port.
