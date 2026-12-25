# ISO Manager

Looks after the ISO images on a USB drive (Ventoy or any other).

- **On the drive:** shows every image, finds newer releases and replaces outdated files. Renamed files are recognised by the label inside the image.
- **Suggestions:** worked out from what is on the drive (see below).
- **Search:** built-in systems, every distribution DistroWatch ranks, and the Windows images massgrave.dev lists.

An old file is deleted only after its replacement is complete. "Keep old versions" turns that off.

## Where files come from

- Built-in systems come from the projects' own servers or mirrors and are checked against the published checksum.
- For other distributions, the app follows links from the official download page that DistroWatch names. The result list says whether a checksum was found. If there is no direct download, it opens the page and can copy the file you downloaded.
- Windows images are found through massgrave.dev. Its file hosts ask for a human check, so a window opens for that; the download then goes straight to the drive. There is no checksum for these.

## How suggestions work

`src/recommend.rs` turns each image into traits (family, desktop, purpose), with recent files counting more. Every system in the catalog that is missing on the drive gets a score: how well it fits the prevailing traits, whether it fills a gap (many Windows images but no backup tool, for example), and its DistroWatch rank, minus overlap with what is there and the space it takes. The best one is picked, counted as present, and the rest are scored again, so the list has no near-duplicates and fits on the drive as a whole.

## How downloads work

`src/fetch.rs` splits a file into chunks and fetches them over several connections and, where a project uses them, several mirrors. Fast mirrors get more work, stalled connections are replaced, and a server that refuses many connections gets fewer. Data is written in order, which suits USB sticks.

## Build

    cargo build --release

The program is `target\release\iso-manager.exe`. Pass a folder as argument to manage that instead of a USB drive.

    cargo test                        # offline tests
    cargo test -- --include-ignored   # also asks every online source

To support another system directly, add an entry to `PRODUCTS` in `src/catalog.rs`.
