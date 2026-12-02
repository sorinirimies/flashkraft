# Where FlashKraft is published

Every release (`just bump X.Y.Z`, then the tag push) runs `.github/workflows/release.yml`.
A store job whose secret is missing is skipped, so the release itself never fails on it.

| Channel | OS | What it ships | Job | Needs |
|---|---|---|---|---|
| GitHub release | all | tarballs/zips of the three binaries, `.deb`, `.rpm`, AppImage, universal DMG, Windows installer | `publish` | nothing |
| crates.io | all | `cargo install flashkraft` / `flashkraft-tui` / `flashkraft-web` | `crates-io` | `CRATES_IO_TOKEN` |
| apt repository (GitHub Pages) | Debian, Ubuntu, Pop!_OS, Mint | the three `.deb`s, amd64 and arm64, signed | `apt.yml` (after `Release`) | `APT_SIGNING_KEY`, Pages set to "GitHub Actions" |
| Fedora COPR | Fedora | the three binaries, rebuilt from source | `rpm.yml` (after `Release`) | `COPR_LOGIN`, `COPR_USERNAME`, `COPR_TOKEN` (expires every 180 days) |
| openSUSE OBS | openSUSE Tumbleweed | the same spec | `rpm.yml` | `OBS_USER`, `OBS_PASSWORD` |
| AUR `flashkraft` | Arch | built from the source tarball | `aur` | `AUR_USERNAME`, `AUR_EMAIL`, `AUR_SSH_PRIVATE_KEY` |
| AUR `flashkraft-bin` | Arch | the release `.deb`s unpacked, no compiling | `aur` | same |
| Homebrew tap | macOS, Linux | cask `flashkraft` (the app), formulae `flashkraft-tui`, `flashkraft-web` | `homebrew` | `TAP_GITHUB_TOKEN` |
| Scoop bucket | Windows | all three `.exe`s, Start-menu shortcut for the GUI | `scoop` | `TAP_GITHUB_TOKEN` |
| winget | Windows | the installer | `winget` | first submission, then `WINGET_TOKEN` |
| Nix flake | Linux | GUI and TUI, plus a NixOS module with a setuid wrapper | – | nothing |

**Not on Snap or Flathub, on purpose.** Flashing a drive needs root, which FlashKraft gets through
`pkexec` (or a setuid install). Both sandboxes block that: a strict snap or a Flatpak could list
drives but never write one, and a classic snap only works with `--classic` on the user's side.

Generators: `scripts/ci/stores.nu` (Homebrew, Scoop, `flashkraft-bin`), `scripts/ci/package_desktop.nu aur`
(`flashkraft`), `scripts/ci/rpm_spec.nu` (COPR, OBS), `scripts/ci/apt_repo.nu`. Tests: `scripts/tests/`.
Try them on a real release: `gh release download vX.Y.Z -D /tmp/rel`, then
`nu scripts/ci/stores.nu manifests X.Y.Z --dist /tmp/rel --out /tmp/manifests`.

## One-time steps (the owner's accounts)

**apt repository.** Make the signing key once and keep the file somewhere safe (a password
manager): it is the only copy, and losing it means every user has to fetch a new key.

    nu scripts/ci/apt_repo.nu key --out ~/flashkraft-apt-signing-key.asc
    gh secret set APT_SIGNING_KEY -R sorinirimies/flashkraft < ~/flashkraft-apt-signing-key.asc

Then run the `Apt repository` workflow once (`gh workflow run apt.yml`); later releases trigger it.

**Homebrew and Scoop.** The repos `sorinirimies/homebrew-tap` and `sorinirimies/scoop-bucket` exist
(nuance uses them). Create a fine-grained token: only those two repositories, *Contents: read and
write*. Save it as `TAP_GITHUB_TOKEN` in flashkraft (the same name gitkraft and nuance use):

    gh secret set TAP_GITHUB_TOKEN -R sorinirimies/flashkraft

**AUR.** Make an account on aur.archlinux.org and add an SSH public key to it (a key only for this).
The package names `flashkraft` and `flashkraft-bin` are free; the first push creates them. Then:

    gh secret set AUR_USERNAME -R sorinirimies/flashkraft
    gh secret set AUR_EMAIL -R sorinirimies/flashkraft
    gh secret set AUR_SSH_PRIVATE_KEY -R sorinirimies/flashkraft < ~/.ssh/aur

**winget.** Fork `microsoft/winget-pkgs` to your account. Submit the first version by hand with
[komac](https://github.com/russellbanks/Komac) after a release (it reads the installer, an NSIS
per-machine install with `/S` for silent):

    komac new SorinIrimies.FlashKraft --version X.Y.Z \
      --urls https://github.com/sorinirimies/flashkraft/releases/download/vX.Y.Z/flashkraft-X.Y.Z-windows-x86_64-setup.exe \
      --submit

Once Microsoft merges it, create a classic token with `public_repo` and save it as `WINGET_TOKEN`;
later versions are opened as pull requests by the `winget` job.



**Fedora COPR.** A Fedora account (accounts.fedoraproject.org), then the API token from
copr.fedorainfracloud.org/api: `COPR_LOGIN`, `COPR_USERNAME`, `COPR_TOKEN`. The token expires
after 180 days; renew it the same way. The project `flashkraft` is created on the first run.

**openSUSE OBS.** An account on build.opensuse.org: `OBS_USER`, `OBS_PASSWORD`. The job creates
`home:<user>:flashkraft` on first use.

The wizard covers every stage above:
`nu ~/.agents/skills/publish-desktop-app/scripts/wizard.nu` in this checkout.

## Known limits

- **macOS Gatekeeper.** The app is signed ad hoc, not notarized (by choice: no paid Apple
  account, no Mac App Store), so a downloaded copy is refused until
  `xattr -dr com.apple.quarantine /Applications/FlashKraft.app`; the cask says so.
- **Windows.** No Microsoft Store (by choice); winget and Scoop take the unsigned installer, though
  SmartScreen may warn on first run.
- **Homebrew on Linux** uses the glibc-linked tarballs built on `ubuntu-latest`, so it needs a
  distro with that glibc or newer.
- **Homebrew trust.** Recent Homebrew versions require third-party taps to be trusted once:
  `brew trust --tap sorinirimies/tap`.
