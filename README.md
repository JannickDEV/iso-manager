# ISO Manager

Keeps the ISO images on a USB drive up to date, suggests new ones that suit the drive, and finds and downloads others. Made for [Ventoy](https://www.ventoy.net) sticks, but works with any USB drive that holds image files.

[![Build](https://github.com/JannickDEV/iso-manager/actions/workflows/release.yml/badge.svg)](https://github.com/JannickDEV/iso-manager/actions/workflows/release.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-0b6e78.svg)](LICENSE)

![Images on the drive with available updates](docs/drive.png)

## What it does

- **Updates what you have.** It recognises about 50 systems by file name, or by the label inside the image if you renamed the file. Outdated images are replaced in place and keep your naming style.
- **Suggests what is missing.** The suggestions are worked out from the images on the drive and the free space, not taken from a fixed list.
- **Finds everything else.** Search covers the distributions ranked on [DistroWatch](https://distrowatch.com) and the Windows images listed on [massgrave.dev](https://massgrave.dev).
- **Downloads quickly.** It uses up to 16 connections and several mirrors, and continues after dropped connections.
- **Is careful with your files.** An old image is deleted only after its replacement is complete and has passed the available checks. You can also keep old versions.

| Suggestions | Search |
| --- | --- |
| ![Suggestions with reasons](docs/suggestions.png) | ![Search results with downloads found](docs/search.png) |

## Install

Get the file for your system from the [latest release](https://github.com/JannickDEV/iso-manager/releases/latest).

| System | File | How to start it |
| --- | --- | --- |
| Windows 10 and 11 | `ISO-Manager-windows-x64.exe` | Run it, no installation needed. |
| Debian, Ubuntu, Mint | `iso-manager-linux-x64.deb` | `sudo apt install ./iso-manager-linux-x64.deb` |
| Other Linux, x64 | `iso-manager-linux-x64.tar.gz` | Unpack it and run `./iso-manager`. Needs WebKitGTK 4.1 (`webkit2gtk4.1` on Fedora, `webkit2gtk-4.1` on Arch). |
| macOS 11 or newer, Intel and Apple | `ISO-Manager-macos.zip` | Unpack it and move the app to Applications. |

The programs are not signed with a paid certificate, so the system warns you the first time:

- **Windows:** choose *More info*, then *Run anyway*.
- **macOS:** try to open the app once, then allow it under *System Settings > Privacy & Security > Open Anyway*.

`SHA256SUMS.txt` in each release lists the checksums of the files.

> [!NOTE]
> The app is developed and used on Windows. The Linux and macOS versions are built and tested automatically, but have not been tried on real machines and USB drives yet. Please [open an issue](https://github.com/JannickDEV/iso-manager/issues) if something does not work.

## Use

1. Plug in the drive and start the app. On Linux, the drive has to be mounted.
2. Updates the app can do alone are already ticked. Untick what you want to leave as it is.
3. Add images from **Suggestions** or **Search** if you like.
4. Press **Start** and confirm the list of changes.

To manage a folder instead of a USB drive, pass it as an argument: `iso-manager /path/to/folder`.

## Where the files come from

| Source | How it works | Checked against |
| --- | --- | --- |
| Built-in systems | Downloaded from the project's own servers or mirrors | The published checksum |
| Other distributions | The app follows links from the download page that DistroWatch names. This does not work for every project; then it opens the page and can copy the file you downloaded. | The published checksum if one is found; the list shows which |
| Windows | Links from massgrave.dev. Its file hosts ask for a human check, so a window opens for you to complete it, and the download then goes straight to the drive. | No checksum, only that the file is a disc image |

The app connects only to the sites it needs for this. It has no telemetry and no account.

ISO Manager is not affiliated with DistroWatch, massgrave.dev, Ventoy, Microsoft or any of the distributions. Windows needs a valid license.

## How it works

**Suggestions** ([`src/recommend.rs`](src/recommend.rs)): each image is turned into traits such as family, desktop and purpose, with recent files counting more. Every system in the catalog that is missing on the drive gets a score. It rises with how well the system fits the drive, whether it fills a gap (many Windows images but no backup tool, for example) and its DistroWatch rank. It falls with overlap and size. The best one is picked and treated as present, then the rest are scored again. That avoids near-duplicates and makes sure the whole list fits.

**Downloads** ([`src/fetch.rs`](src/fetch.rs)): a file is fetched in chunks over several connections and, where a project has them, several mirrors. Fast mirrors get more work, stalled connections are replaced, and servers that refuse many connections get fewer. Data is written in order, which suits USB sticks.

**Finding downloads** ([`src/scrape.rs`](src/scrape.rs)): starting at the project's download page, the app follows the most promising links first until it finds images that belong to the project, along with their checksums.

## Build it yourself

You need a current stable [Rust](https://rustup.rs). On Debian or Ubuntu, also install the libraries:

```sh
sudo apt install build-essential pkg-config libssl-dev libwebkit2gtk-4.1-dev
```

Then:

```sh
cargo build --release               # the program is in target/release
cargo test                          # offline tests
cargo test -- --include-ignored     # also asks every online source
python tests/gui.py target/release/iso-manager   # start and download window
```

If the linker fails on Windows with `LNK1104`, move the project to a shorter path.

### Add a system

Built-in systems are entries in `PRODUCTS` in [`src/catalog.rs`](src/catalog.rs). An entry needs the words that identify the file name, a function that finds the newest release, and the traits for the suggestions.

### Publish a release

Set the version in `Cargo.toml`, commit, and push a matching tag:

```sh
git tag v0.2.0
git push origin v0.2.0
```

The [workflow](.github/workflows/release.yml) then builds all versions and publishes the release.

## License

[MIT](LICENSE)
