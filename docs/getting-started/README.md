# Getting started

## Install

Download from the [latest release](https://github.com/talaatmagdyx/TupleNest/releases/latest).
Every platform is built from the same source by the release workflow in CI.

| Platform | Download | Notes |
|---|---|---|
| **macOS** 10.15+, Apple Silicon (M1 and later) | `TupleNest_<version>_aarch64.dmg` | Not sure which Mac you have? Apple menu → **About This Mac**: "Chip: Apple M…" means Apple Silicon |
| **macOS** 10.15+, Intel | `TupleNest_<version>_x64.dmg` | `x64` means Intel, not "64-bit". On Apple Silicon it would only run through Rosetta |
| **Windows** 10+ | `TupleNest_<version>_x64-setup.exe` or `TupleNest_<version>_x64_en-US.msi` | WebView2 is installed if it is missing |
| **Linux** (glibc 2.35+), x86-64 | `.deb` (Debian, Ubuntu), `.rpm` (Fedora, RHEL, openSUSE) or `.AppImage` (any) | Needs `webkit2gtk-4.1`. Saving passwords needs a keyring daemon such as GNOME Keyring or KWallet |

The installers are not yet signed with an Apple Developer ID or a Windows
code-signing certificate, and the macOS builds are not notarized. Both need
paid certificates. So the OS warns the first time you open the app. The
steps below include the one extra click. Because the OS can't vouch for the
file, you can [verify the download](#verify-a-download) yourself first.

## Install and run

### macOS

With [Homebrew](https://brew.sh), instead of steps 1–3:

```sh
brew trust talaatmagdyx/tuplenest
brew install --cask talaatmagdyx/tuplenest/tuplenest
```

The first line is needed once: Homebrew asks you to trust a tap before it
loads casks from it. The first launch still needs step 4. TupleNest updates
itself, so `brew upgrade` leaves it alone unless you pass `--greedy`.

1. Download the `.dmg` for your Mac (see the table above).
2. Open it: double-click it in Finder, or run
   `open ~/Downloads/TupleNest_<version>_aarch64.dmg`. Typing the file's path
   on its own gives "permission denied", because a `.dmg` is a disk image, not
   a program.
3. Drag **TupleNest** onto **Applications**. Choose **Replace** if an older
   copy is there.
4. Open TupleNest from Applications or Spotlight. macOS says it "could not
   verify TupleNest is free of malware". Click **Done**, not Move to Trash.
5. Open **System Settings → Privacy & Security**, scroll down to
   "TupleNest was blocked…", click **Open Anyway**, and confirm with your
   password or Touch ID.
6. TupleNest opens. From now on it opens normally, and later versions arrive
   as in-app updates.

Eject the TupleNest disk in Finder's sidebar, and delete the `.dmg`.

**Instead of steps 4–5**, or if macOS says the app "is damaged" (Gatekeeper's
message for a quarantined app without a trusted signature), remove the
quarantine flag, then open the app:

```sh
xattr -dr com.apple.quarantine /Applications/TupleNest.app
```

On macOS 14 and earlier you can also right-click the app → **Open** → **Open**.

### Windows

1. Download `TupleNest_<version>_x64-setup.exe` (or the `.msi`, for managed
   installs).
2. Run it. SmartScreen shows "Windows protected your PC": choose
   **More info → Run anyway**.
3. Finish the installer. It installs WebView2 if it is missing.
4. Start **TupleNest** from the Start menu.

### Linux

Debian or Ubuntu (`.deb`):

```sh
sudo apt install ./TupleNest_<version>_amd64.deb
```

Fedora, RHEL or openSUSE (`.rpm`):

```sh
sudo dnf install ./TupleNest-<version>-1.x86_64.rpm     # openSUSE: sudo zypper install ./TupleNest-<version>-1.x86_64.rpm
```

Either way, start **TupleNest** from your app menu, or run `tuplenest-desktop`
in a terminal. The package manager installs `webkit2gtk-4.1` if it is
missing. The package is named `tuple-nest`, so it is removed with
`sudo apt remove tuple-nest` or `sudo dnf remove tuple-nest`.

Any distribution (`.AppImage`, nothing to install):

```sh
chmod +x TupleNest_<version>_amd64.AppImage
./TupleNest_<version>_amd64.AppImage
```

If it says FUSE is missing, install `libfuse2` (`libfuse2t64` on Ubuntu 24.04
and later).

### Uninstall

- **macOS:** quit TupleNest and move it from Applications to the Trash.
- **Windows:** **Settings → Apps → Installed apps → TupleNest → Uninstall**.
- **Linux:** `sudo apt remove tuple-nest` or `sudo dnf remove tuple-nest`, or
  delete the `.AppImage`.

Uninstalling leaves your connections, history and settings in place.
[PRIVACY.md](../../PRIVACY.md) lists where each file lives and how to delete
it.

## Verify a download

Each release publishes a `SHA256SUMS` file. Every installer except the macOS
`.dmg` also has a minisign signature (`.sig`), which is the key the updater
checks. To check a file against the published checksum:

```sh
shasum -a 256 -c SHA256SUMS --ignore-missing
```

Every release also carries a GitHub build-provenance attestation. It proves
the file was built by this repository's release workflow:

```sh
gh attestation verify <downloaded-file> --repo talaatmagdyx/TupleNest
```

CI runs these same checks, plus the updater signature, on each published
release before installing it.

## Updates

At each start-up the app asks GitHub for `latest.json` on the latest *stable*
release. If a newer version exists, it offers to install it. The update is
signed, and the app checks the signature before installing. GitHub sees your
IP address and an ordinary request; no identifier is sent.

Pre-releases are never offered as updates. 0.2.0 is the first stable
release: install it by downloading it, and later stable releases are offered
in the app.

## Your first connection

1. Choose **New connection**.
2. Pick **PostgreSQL** (host, port, database, user; TLS `verify-full` by
   default) or **SQLite** (a file path).
3. Set the environment: `dev`, `test`, `staging` or `prod`. `staging` and
   `prod` turn on the full set of confirmations (other tags still ask before
   the worst statements), both turn on the audit log, and `prod` also keeps
   SQL out of history.
4. Turn on **Read-only connection** if you only need to read. The database
   session enforces it. For data that must not change, also connect as a role
   without write privileges.
5. Connect, open a table from the sidebar or write a query, and press
   <kbd>⌘↵</kbd> (<kbd>Ctrl</kbd>+<kbd>Enter</kbd> on Windows and Linux).

Next: the [user guide](../user-guide/README.md).
