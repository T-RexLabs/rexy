# Install or upgrade Rexy Desktop

## Homebrew

The planned distribution channel is the [T-Rex Labs tap](https://github.com/T-RexLabs/homebrew-tap).
After the Desktop formula is published, use a Mac with full Xcode 26 or newer
selected. Homebrew builds the app from a pinned source archive and installs its
own private helpers. Run the following to install and launch it.

~~~sh
brew install t-rexlabs/tap/rexy-desktop
brew test t-rexlabs/tap/rexy-desktop
rexy-desktop
~~~

Quit Rexy before updating. Run `brew update` and
`brew upgrade t-rexlabs/tap/rexy-desktop`, then launch with `rexy-desktop`.
Homebrew’s stable app path is `$(brew --prefix rexy-desktop)/libexec/Rexy.app`.
Keep the app there. Copying it to Applications leaves an old version after upgrades.
Check the build in **Settings → Advanced**.

If you use a custom shell configuration, quit Desktop first. To inherit the
shell environment, run `"$(brew --prefix rexy-desktop)/libexec/Rexy.app/Contents/MacOS/RexyDesktop"`
in that shell. Choose **Use Rexy Configuration** in the model menu. This shows
its separate history. Select **New chat** to return to the default connection.

To remove Desktop, quit the app and run `brew uninstall t-rexlabs/tap/rexy-desktop`.
The separate `rexy` terminal client, projects, conversations, Library and settings
remain in place. Local builds use ad hoc signing. After an upgrade macOS may
require you to reconnect a saved key or renew an app permission.

## Optional packaged downloads

Use macOS 14 or later and the ZIP for your Mac. Choose `arm64` for Apple silicon or
`x86_64` for Intel if that download is available. The app includes its own server,
task checker, Lua runner and syntax highlighter. You do not need a developer toolchain
to chat. Project tasks can require their own tools.

1. Download the distribution ZIP and its matching `SHA256SUMS` from the same
   trusted release. Keep them together in an empty folder. In Terminal, go to that
   folder and run `shasum -a 256 -c SHA256SUMS`. Stop if the check fails.
2. Expand the ZIP. For an update, check **Settings → Advanced** in the old copy.
   Finish active work, quit Rexy with Command-Q and back up your data before
   installing a higher build number. Keep the old ZIP.
3. Move the entire `Rexy.app` to Applications. Choose **Replace** for an upgrade.
   Open it in Finder. If macOS blocks the app, check the download and publisher.
   Keep the system security settings enabled.
4. Compare the version and build in **Settings → Advanced** with the release.
   For a new installation, select **Connect to send**. After an update, check the
   active project, history, file access and provider before sending another prompt.

## Recovery

Before an upgrade, finish running tasks. Choose **Settings → Backups → Quit for
Recovery** and reopen Rexy. You can also hold Option while launching Rexy or
pass `--recovery` to the app executable. Quit other copies first, including
older builds that do not lock the data folder. Recovery opens without a chat,
provider connection or running workspace.

1. Choose **Back Up Now**. Use **Verify** to check file hashes and SQLite databases.
2. Choose **Reveal** and copy the entire selected folder to a private, encrypted
   disk. Backups are unencrypted. They can contain sensitive chat and file content.
   Keep the folder name. A local copy alone cannot protect against disk loss.
3. For recovery on the same Mac and user account, use **Show in Finder**. If the
   copy is on another disk, put its folder back in
   `~/Library/Application Support/RexyDesktop/Backups` and click **Refresh**.
   Use only your own trusted backups. Checksums detect damage but cannot prove origin.
4. Verify the copy and confirm **Restore**. Rexy saves the current data under
   **Before restore** before replacing it. This copy can contain the damage you
   are trying to repair. Verify it before using it. If interrupted, reopen Rexy
   to finish the restore. If it cannot finish, select another verified copy.
5. Quit and reopen Rexy. Check your chats, drafts and local Library before sending.
   Use **Reveal** to manage old copies in Finder. Backups retain content even
   after you delete it in the app.

Back up projects and external documents separately. Recovery keeps existing
provider configuration, Keychain access and account settings on the Mac.
It does not restore credentials, sign in, resume terminal jobs or send drafts.
For ChatGPT, **Renew access** refreshes the existing grant shared with the
terminal. **Sign in again** starts browser authorization for the same account.
Cancelling provider setup does not undo a completed OAuth exchange.

For API keys, an ad hoc rebuild can have a different signature. Open **Reconnect**
and keep **Use saved key** selected. Choose how this build should reconnect
before you select **Test connection**.

- For one session, leave **Reconnect on launch** off and choose **Allow** if macOS asks.
- For automatic access, turn **Reconnect on launch** on and choose **Always Allow**
  if macOS asks. Save the tested connection. Cancel leaves Rexy’s settings
  unchanged. It cannot undo a permission you granted in macOS.

Rexy remembers the original build and up to seven subsequent approvals per key.
An unfamiliar ad hoc build needs separate approval. Turning off automatic access
and saving affects only this build identity. To replace a key, turn off **Use
saved key**, enter or load it again, test and save. Replacement clears previous
build approvals for that connection. None of these actions sends a draft.

If a helper is missing, quit and run `brew reinstall t-rexlabs/tap/rexy-desktop` for a
Homebrew installation. For a ZIP installation, replace the entire app from a
verified archive.
Keep the data directory intact. If history is missing after moving to another Mac,
restore the matching data and preferences before continuing. Choose **Reconnect**
and **Test connection** only when you want to restore provider access. A local
ad hoc build can require access again after each rebuild.

For rollback, preserve the current data first. Use a recovery-capable build
with its matching pre-upgrade backup. Rexy checks the last recorded build
before opening the workspace and refuses newer snapshots. Versions that
predate Recovery have no such guard. Never point them at upgraded data.
For a Homebrew installation, use Homebrew to replace the app.

## Build and qualify a local candidate

Use a native Mac with Xcode, Swift 6.2 or newer, the pinned Rust toolchain and
Python 3. Run from the repository root. Set the version and increment the build in
`desktop/macos/Info.plist` before building. Use a higher build even for a patch.
Keep the app identifier and signing team stable.

~~~sh
python3 -B desktop/macos/test_package.py
python3 desktop/macos/package.py candidate --previous /path/to/previous/Rexy.app
~~~

For a local build with no predecessor, omit `--previous`. Each build creates
`build/desktop/Rexy-<version>-<build>-macos-<arch>-local/`. Move an existing output
folder before rebuilding. The folder contains the ZIP, a verified extraction,
`SHA256SUMS` and a build record in `BUILD.json`. Local candidates use ad hoc signing
and never submit the app to Apple. Keep them off public release pages.

Use [checks 265–268](walkthrough-checks.md) on a disposable account. To test opening
existing data, set `REXY_PREVIOUS_TEST_SERVER` to the absolute path of the older
app’s `Contents/Helpers/rexy-server`. Set `REXY_TEST_SERVER` and `REXY_TEST_HIGHLIGHT`
to the extracted app’s matching helper paths. Run the tests with
`REXY_TEST_PACKAGED_SERVER=1 swift test --package-path desktop/macos`. The offline
round trip writes a session with the older server and reopens it with the new one.
The packaged server omits debug timings. CI also runs the debug timing checks
separately. CI uses the same revision’s debug build as the source of test data.
Retain real predecessor coverage for each release.

## Prepare a distribution

Use a clean checkout and the trusted previous application. For the first public
release use the last internal build. Install a Developer ID Application identity
and configure a notarytool profile in Keychain using
[Apple’s notarization workflow](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow).
Only the following distribution command sends the signed app to Apple.

~~~sh
export REXY_DESKTOP_SIGN_IDENTITY="Developer ID Application: Example Company (TEAMID)"
export REXY_DESKTOP_NOTARY_PROFILE="rexy-distribution"
python3 desktop/macos/package.py distribution --previous /path/to/previous/Rexy.app
~~~

The packager signs the helpers first, then the app, with hardened runtime and
secure timestamps. It checks the architecture, minimum OS, dependencies, resources
and signatures. It waits for acceptance, staples the ticket to the app and makes
a new ZIP. It checks the extracted download with stapler and Gatekeeper before
writing the digest. A failure stops the distribution. No command publishes a release.

Compare the build record with the intended Git revision. Test the actual downloaded
archive on clean supported Macs, including the oldest supported system and each
advertised architecture. Verify first launch from Finder, an offline launch with
the stapled ticket, updates from the previous signed version, Keychain access,
both live connections and recovery. Publish only the tested distribution ZIP
and its matching verification files.
