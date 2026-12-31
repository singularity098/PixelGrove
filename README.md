# <picture><source media="(prefers-color-scheme: dark)" srcset="docs/logo-dark.svg"><img src="docs/logo-light.svg" alt="PixelGrove" height="84"></picture>

An ultra-light, fast, self-hosted photo and video library written in Rust.

![The Photos view: folders as cards, newest first, each with its newest photo as cover](docs/screenshots/photos.webp)

- Browse folders the way Android does, plus a timeline, search, map, explore, favorites,
  trash and a File View of the real folder tree.
- Previews are made on the fly and kept in memory: nothing is written next to your
  photos, and `/config` holds just a small database (about 20 MB for 100k files). A
  thumbnail cache on disk can be turned on if you want one (off by default).
- Photos in JPEG, PNG, WebP, GIF, AVIF and JPEG XL (at full resolution when
  zoomed in, in any browser and in PixelG; playing animated JPEG XL needs a browser that
  supports it, and PixelG shows a still); videos in MP4, M4V, MOV, WebM and MKV (MKV is repackaged on the
  fly by the server so any browser can play it, with AC-3/DTS audio converted to AAC).
- Share a photo, a selection of photos or a folder with a link that needs no account.
- Copy, move, trash or delete photos and videos, one at a time from the viewer or many
  at once: **Select** on a page (or a long press on a phone), then pick an action.
- **PixelG**, an Android app with the same features and a native interface, runs the
  same engine on the phone itself (see [android/README.md](android/README.md)).
- Slideshows, nine colour themes (dark, light, AMOLED black, Dracula, Tokyo Night and the
  four Catppuccin flavours), works on phones (swipe from the left edge for the menu,
  2, 3 or 4 per row for folders and for photos, a handle to drag through long pages,
  fling zoomed photos around) and installs as an app.
- Video thumbnails made on the server by a small bundled FFmpeg, so they appear quickly
  for any video (including iPhone HEVC), and are kept in memory only.
- One small static binary (plus FFmpeg) in a `scratch` Docker image, for `linux/amd64`
  and `linux/arm64`.

> **Status:** all milestones (M0–M8 for the server, M9 for PixelG) are complete. See
> [docs/requirements.md](docs/requirements.md) and [docs/plan.md](docs/plan.md).

## Screenshots

| | |
|---|---|
| ![The timeline: photos grouped by day, with a list of months to jump to](docs/screenshots/timeline.webp) | ![The photo viewer with the info panel showing date, camera, lens and location](docs/screenshots/viewer.webp) |
| The timeline, by day, with months to jump to | The viewer: zoom, copy, favorite, share, download, slideshow and info |
| ![Explore: places, countries and cameras with cover photos](docs/screenshots/explore.webp) | ![The timeline in the light theme](docs/screenshots/light.webp) |
| Explore by place, country, camera and year, worked out offline | Light theme (dark is the default; there are nine) |
| ![A shared folder as a visitor sees it, with no sign-in](docs/screenshots/share.webp) | ![PixelGrove on a phone: folders, the timeline and the viewer](docs/screenshots/mobile.webp) |
| A shared folder, as a visitor sees it (no account needed); videos show their length | On a phone, where it can also be installed as an app |

<sub>The pictures in these screenshots are AI-generated, with made-up dates, cameras and
places ([how they're made](scripts/screenshots/README.md)).</sub>

## Downloads and updates

No GitHub account needed:

- Server: the Docker image `ghcr.io/singularity098/pixelgrove` (`latest`: the latest release;
  `edge`: the newest code, less tested)
- PixelG (Android): the [latest release](https://github.com/singularity098/pixelgrove/releases/latest)
  or the [development build](https://github.com/singularity098/pixelgrove/releases/tag/dev)

About shows the version and build. Once a day PixelGrove looks whether there's a newer build: the
server tells admins only (turn it off in Settings → Updates, or pick development builds there),
PixelG shows a notice (its Settings → Updates). The notice opens the release page; nothing is
downloaded or installed, and nothing about you or your library is sent. Builds you compile
yourself don't check unless you turn it on.

## Running with Docker

Copy [docker-compose.example.yml](docker-compose.example.yml) to `docker-compose.yml`,
point the volumes at your photos, then:

```sh
docker compose up -d
```

and open `http://<host>:8080`. Mount your libraries under `/media` and a small directory
at `/config` (database and optional config file). The first scan of ~14k photos takes
seconds on an SSD; on a NAS it's bounded by how fast the disks can read file headers.
Browsing works while it runs.

Without Compose:

```sh
docker run -d --name pixelgrove -p 8080:8080 --user 1000:1000 \
  -v ./pixelgrove-config:/config -v /path/to/photos:/media/photos \
  ghcr.io/singularity098/pixelgrove:edge
```

Images are published to `ghcr.io/singularity098/pixelgrove`: `edge` tracks `main`,
and version tags (`1.2.3`, `1.2`, `latest`) are created from `v*` git tags.

### Media folders

Every directory under `/media` is indexed (set `PIXELGROVE_MEDIA_ROOTS` to change that).
Admins can add other folders under **Settings → Media folders**, with a folder browser;
they just need to be mounted into the container. Folders added there can be removed
again (only from PixelGrove: the files are never touched). Settings also shows library
counts and the last scan, and has **Rescan now** (also on the Photos page). Every folder
page has **Rescan** for just that folder and those below it, for anyone who can see it;
on phones, pull down at the top of Photos or a folder page to do the same.

PixelGrove watches folders for changes and also rescans everything every 6 hours, since
change notifications don't work on network shares (NFS/SMB). A full rescan goes through
the media folders from the one with the fewest files to the one with the most, so a
small folder that gets new photos (a phone's DCIM) is done before big archives. Hidden folders and
`@eaDir`, `#recycle`, `#snapshot` and `lost+found` are skipped; symlinks are not followed.
To leave a folder out, put an empty `.nomedia` or `.ignore` file in it: that folder and
everything below it disappear from PixelGrove (the files are untouched), and come back
if you delete the file.
If a mounted folder is empty or can't be read (say a NAS share isn't mounted, or its
permissions changed), its index is kept rather than wiped, with the favorites, hidden marks
and share links in it, and everything is back once the files are. This goes for every
mount inside a media folder too, such as `/media/photos`. To clear one you've emptied for
good, take its volume out of the container.

### Behind a reverse proxy

Put PixelGrove behind a proxy with HTTPS (Caddy, Traefik, nginx…) and set
`PIXELGROVE_PUBLIC_URL` to its address. HTTPS is needed for copying photos to the
clipboard and for installing the app; sign-in cookies are marked `Secure` automatically
when the proxy sends `X-Forwarded-Proto: https`. For example, with Caddy:

```
photos.example.com {
    reverse_proxy pixelgrove:8080
}
```

## Accounts

On first visit PixelGrove asks you to create the administrator account (or set
`PIXELGROVE_ADMIN_USER` / `PIXELGROVE_ADMIN_PASSWORD` to create it on start-up). Admins
can add users under **Users**:

| Role | Can |
|---|---|
| Viewer | Browse and download. No changeable options, including their own password. |
| Editor | Also favorites, sharing and trash, and change their own password. |
| Admin | Everything, including settings and user management. |

Any user can be limited to specific folders. Until setup is complete, anyone who can
reach the server can create the admin account, so finish setup before exposing it.

## Trash

**Move to trash** puts an item into a hidden `.pixelgrove-trash` folder at the top of its
volume (`/media/photos`, say), so nothing is copied, mirroring where it came from; if
PixelGrove can't write there, the trash folder goes in the nearest folder where it can.
It can be restored from **Trash** for 30 days, then it is deleted for good. A restored item
gets its favorites and hidden mark back (share links end when it's trashed). Hidden items
stay out of Trash as well, for anyone who couldn't see them before. **Delete** skips the
trash and removes the file straight away (after asking). Both need the media mounted
read-write; on a read-only mount (`:ro`) the buttons are greyed out. Favorites are per
user and stored only in PixelGrove's database.

## Copying and moving

**Copy to…** and **Move to…** (editors and admins; in the viewer, or for a selection)
pick another folder of the library from the folder tree. **New folder** in the picker adds
a folder to put them in (open it and add another for folders inside folders); new folders
are only made on disk when you press Copy/Move here, so cancelling leaves nothing behind.
The file keeps its modification time; a name that's taken gets " (2)". A moved
item keeps its favorites, hidden mark and share links (also in links to several picked
items), wherever in the library it goes. Moving needs the item's folder
mounted read-write and copying needs a read-write destination: otherwise the options are
greyed out (and read-only folders are marked in the folder picker).

To act on many items at once, press **Select** on a folder, Timeline, Favorites, Search or
Explore page (on touch screens a long press on a photo also starts it), tap the items
(Shift-click selects a range), then use the bar at the bottom: share, copy, move, trash
or delete. Esc or ✕ ends the selection.

**Account → Appearance** can write folder names over their covers instead of underneath
(remembered per device; in PixelG, **Settings → Display**).

## Hiding photos and folders

The eye button in the viewer (or **h**) hides a photo or video, and **Hide** on a folder
page hides the folder with everything below it. Hidden items disappear everywhere:
Photos, Timeline, search, Explore, Map, slideshows, folder covers and share links.

- **Admins** hide things for everyone. Only admins can see them again or unhide them.
- **Other users** hide things just for themselves; nobody else is affected.
- **View-only** accounts can't hide anything.

**Show hidden** at the bottom of the sidebar (off by default, remembered per user) brings
back what you may see: your own hidden items, and for admins everything. Hidden items
are then dimmed with an eye-off mark, and the viewer and folder page offer **Unhide**.
Share links never include hidden items, and a link to something hidden afterwards stops
working (in a link to several selected items, just that item drops out). Hiding only affects PixelGrove; files are never touched.

## Sharing

Editors and admins can share a photo or video (from the viewer), several selected photos
and videos (**Share** in the selection bar; they can come from different folders), or a
folder with everything below it (from the folder page). Anyone with the link can view it without an
account. Links can expire, need a password, and allow or block downloads (with
downloads off, photos are shown as previews only and videos still play). Folder links
show items added later. Manage links under **Sharing**; admins see everyone's. Set
`PIXELGROVE_PUBLIC_URL` so links use your public address.

Files opened through a share link have their **location removed**: GPS in photos'
EXIF and XMP, and the location phones record in videos. (JPEG XL files often keep EXIF
compressed; when it holds a location, the shared copy leaves out that file's EXIF.)
Your files on disk are not changed, and signed-in users still see where photos were
taken.

## Viewer keys

In the photo viewer: ← → step, **+** / **−** zoom, **i** info, **f** favorite, **h** hide,
**Delete** moves to the trash and **Shift+Delete** deletes for good (after asking), Esc
closes. On phones, swipe to step, pinch or double-tap to zoom, and fling zoomed photos.

A bar at the bottom steps to the previous or next photo (the outer arrows). Zoomed in,
its **Keep zoom** arrows (or **Shift+← →**) step at the same zoom and position instead, to
compare takes of the same shot (say, everyone's faces in a burst) without zooming out and
in again; at normal size they're greyed out. PixelG shows the same bar along with its top
bar (tap the photo to show or hide both).

## External video player

**Open in video player** (the arrow out of a box, at the top of the viewer on a video)
plays it outside PixelGrove. Pick the player under **Account → Video player**, remembered
per device:

- **Playlist file** (the default) downloads an `.m3u` that opens in whichever app your
  computer uses for playlists: VLC, mpv, MPC-HC and most others. Make that the default app
  for `.m3u`, and let the browser open such downloads by itself if it offers to, for one
  click.
- **PotPlayer**, **IINA**, **VLC** on iPhone and iPad, and **Infuse** start straight from a
  link. A **custom link** covers other players that register one.

A browser can't start a program of your choosing, hence the two ways. The player isn't
signed in, so it gets a temporary address for that one video, which stops working after 24
hours, when you sign out, or when the server restarts; anyone who has the address can play
the video until then. The server must be reachable by the player at the address your
browser uses (a sign-in page of your proxy's own in front of it would be in the way).

In PixelG the same button starts the app picked under **Settings → Video player** (or asks
each time). Share-link pages don't have the button.

## Slideshow

Start a slideshow from any folder (**Slideshow** next to the folder name, also on shared
folder links) or from the photo you're viewing (it starts there). Its settings button
picks how long each photo shows (3 s to 1 min), shuffle, whether videos play (to the
end, then it moves on) and whether photos in subfolders are included. The choices are
remembered in the browser. Keys: space pauses, ← → step, Esc ends (and the viewer then
shows the last photo). On phones, swipe to step and tap to show the controls. It goes
full screen where the browser allows and keeps the screen awake.

## Security

PixelGrove is designed to be reachable from the internet for sharing, behind a reverse
proxy with HTTPS (see above). Before opening it up:

- **Finish setup first**, or set `PIXELGROVE_ADMIN_USER` / `PIXELGROVE_ADMIN_PASSWORD`:
  until an admin exists, anyone who reaches the server can create one.
- **Don't publish port 8080 directly**; let only the proxy reach it. PixelGrove takes a
  visitor's address from `X-Forwarded-For` when the connection comes from a private
  network (the proxy), using the rightmost public address, which the visitor can't
  forge.
- Give share links an **expiry** when they're for one occasion. "Downloads off" stops
  originals being downloaded but not screenshots; videos still stream.

What it does for you:

- **Password guessing:** after 10 wrong passwords (sign-in or share-link passwords) a
  visitor's address (or IPv6 /64) is blocked for 15 minutes; you can still sign in from
  elsewhere. An account also locks after 100 failures from all addresses together.
- **Sessions:** Argon2id password hashes; only hashes of session tokens are stored;
  cookies are `HttpOnly`, `SameSite=Lax` and `Secure` behind HTTPS; changing a password
  or disabling a user signs them out everywhere.
- **Browser protections** on every response: a Content-Security-Policy (no inline or
  third-party scripts; only OpenStreetMap tiles from elsewhere), no framing by other
  sites, `nosniff`, `Referrer-Policy: no-referrer` (share links never leak to other
  sites), and HSTS when served over HTTPS. State-changing requests need a custom header,
  which blocks cross-site request forgery.
- **Sharing:** 128-bit random link tokens, nothing outside the shared folder (or the
  selected items) is reachable, no server paths or GPS in what visitors see, and location stripped from
  shared files as described above. (Not covered: GPS kept in camera maker notes, or in
  telemetry tracks such as GoPro's.)
- **Untrusted files:** the parsers that read your library (EXIF, MP4, JPEG XL boxes,
  location stripping, image decoders) and the HTTP API are fuzz-tested (`fuzz/`). A
  file that still makes a third-party decoder crash only loses its preview or metadata;
  the server carries on.
- **Container:** a single static binary on an empty `scratch` image, run as your user;
  mount media `:ro` if you don't need Trash.

## Map and Explore

**Map** plots photos that have a GPS location on OpenStreetMap, clustered with a
thumbnail and count; click a cluster to see its photos. Map tiles come from
`tile.openstreetmap.org`, so the browser needs internet access for them (nothing else
about your library is sent anywhere).

**Explore** groups the library by place, country, camera, year and type. Places are
worked out offline at scan time from a bundled table of GeoNames cities (see
[data/README.md](data/README.md)); they're also searchable, e.g. "kyoto" or "france".

## Android app (PixelG)

[PixelG](android/README.md) is PixelGrove for Android phones: the same Rust engine,
running inside the app with a native Jetpack Compose interface, for the photos and videos
on the phone. It adds a camera button, Edit (opens another app's editor), sharing through
the system share sheet (one item or a whole selection, location removed) and HEIC support, keeps thumbnails cached on
disk, and finds changes through inotify and MediaStore generation numbers instead of
rescanning.

![PixelG on a phone: Photos and a folder in the dark theme, Timeline and Explore in the light theme](docs/screenshots/pixelg.webp)

Build it with `cd android && ./gradlew assembleRelease`; the Android workflow
also builds a signed APK (`PixelG-<version>-android-<architecture>.apk`) on every push to
`main` that touches the app or the engine, and keeps it as an Actions artifact.

## Installing as an app

PixelGrove is a Progressive Web App: in Chrome or Edge use **Install** in the address
bar, on Android **Add to Home screen**, and on iPhone/iPad **Share → Add to Home
Screen**. It then opens in its own window with its own icon. Browsers only allow this
over HTTPS (or on `localhost`), so put PixelGrove behind a reverse proxy with a
certificate to install it from other devices.

## Configuration

Settings come from `/config/pixelgrove.toml` (optional), overridden by environment variables:

| Variable | Default | Description |
|---|---|---|
| `PIXELGROVE_CONFIG_DIR` | `/config` | Database and config file location |
| `PIXELGROVE_BIND` | `0.0.0.0:8080` | Listen address |
| `PIXELGROVE_MEDIA_ROOTS` | `/media` | `:`-separated directories to scan |
| `PIXELGROVE_PUBLIC_URL` | — | External URL used in share links |
| `PIXELGROVE_PREVIEW_CACHE_MB` | `256` | In-memory preview cache size (photo previews and video thumbnails) |
| `PIXELGROVE_THUMBNAIL_CACHE` | `off` | `on` keeps thumbnails on disk too (in `<config dir>/thumbnails`), or give a directory. They're then made in the background for the whole library and survive restarts |
| `PIXELGROVE_THUMBNAIL_CACHE_MB` | `2048` | Size limit for the thumbnail cache on disk; the least recently used go first |
| `PIXELGROVE_FFMPEG` | `ffmpeg` (in the image: the bundled one) | ffmpeg used for video thumbnails and MKV playback; `off` to have browsers grab frames instead (and get MKV files as they are, which only some browsers play) |
| `PIXELGROVE_VIDEO_PRELOAD` | `1000` | Newest videos whose thumbnails are made in the background after each scan (`0`: only when viewed) |
| `PIXELGROVE_RESCAN_INTERVAL_HOURS` | `6` | Hours between full rescans |
| `PIXELGROVE_EXCLUDE` | `@eaDir,#recycle,#snapshot,lost+found` | Comma-separated name globs to skip (hidden entries are always skipped) |
| `PIXELGROVE_LOG` | `info` | Log filter (e.g. `debug`) |
| `PIXELGROVE_ADMIN_USER` / `PIXELGROVE_ADMIN_PASSWORD` | — | Creates this admin on first start, instead of the setup screen |

Apart from `PIXELGROVE_LOG` and the `PIXELGROVE_ADMIN_*` variables, the same keys (lower-case, without the prefix) can be used in `pixelgrove.toml`.

## Development

Requirements: Rust (stable, ≥ 1.89) and Node.js 22.

```sh
# Backend on :8080 (serves the UI from web/dist if it has been built)
PIXELGROVE_CONFIG_DIR=./dev-config PIXELGROVE_MEDIA_ROOTS=~/Pictures cargo run

# Frontend with hot reload on :5173, proxying /api to :8080
cd web && npm install && npm run dev
```

Checks run in CI: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
`cargo test`, and `npm run check && npm run build` in `web/`. A separate workflow
fuzzes every target for two minutes after pushes that touch the Rust code (and when
started by hand); see [`fuzz/README.md`](fuzz/README.md) for running the fuzzers locally
(nightly Rust and `cargo-fuzz`).

To benchmark the indexer, generate a synthetic library and point a release build at it:

```sh
python3 scripts/gen-bench-library.py /tmp/bench-lib 100000
PIXELGROVE_CONFIG_DIR=/tmp/bench-cfg PIXELGROVE_MEDIA_ROOTS=/tmp/bench-lib cargo run --release
curl localhost:8080/api/library/status
```

A release build (`cd web && npm run build && cd .. && cargo build --release`) embeds the
UI in the single `pixelgrove` binary.

## License

[MIT](LICENSE). The Docker image also contains FFmpeg (LGPL 2.1 or later), built from its
official source with only the parts needed for video thumbnails and MKV playback (see the
Dockerfile). Place data © GeoNames (CC BY 4.0); map data © OpenStreetMap contributors.

<p align="center">
  <sub>PixelGrove is free software by</sub><br><br>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/lunar-magma/lunar-magma-dark.svg">
    <img src="docs/lunar-magma/lunar-magma-light.svg" alt="Lunar Magma" width="200">
  </picture>
</p>
