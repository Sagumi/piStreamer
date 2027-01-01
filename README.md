# PiStream

A small, self-hosted media server written in Rust (a lightweight Plex alternative), built to run
comfortably on a Raspberry Pi. It's one binary with the web UI built in.

- **Libraries**: movies, TV shows and music, scanned from your folders. Names like
  `The.Matrix.1999.1080p.mkv` and `Show/Season 1/Show.S01E02.Title.mkv` are recognized.
- **Smart playback**: plays files **directly** when the browser can (zero CPU). Otherwise it
  **remuxes** (copies the video and converts audio to AAC: cheap, works on any Pi) or fully
  **transcodes** (uses the Pi 4 hardware H.264 encoder if you enable it). It falls back
  automatically if direct play fails.
- **Safari, iPhone and iPad**: remuxed and transcoded streams are sent as **HLS**. On Apple
  devices, HEVC files are remuxed instead of transcoded, because the device decodes HEVC itself.
- **Resume**: picks up where you stopped, with Continue watching, Recently added, watched marks
  and auto-play of the next episode.
- **Subtitles**: `.srt` and `.vtt` files next to the video (`Movie.en.srt`), and the text
  subtitle tracks inside the file (SubRip, ASS/SSA, MP4 text), converted on the fly.
- **Posters and info**: optional [TMDB](https://www.themoviedb.org) support adds posters,
  backgrounds, plots and ratings. Your own `poster.jpg`, `folder.jpg` or `cover.jpg` always wins.
  Without TMDB, a representative video frame is used (embedded art for music).
- **Music player**: album queue, plus media keys and lock-screen controls through the Media Session API.
- **Optional login** (HTTP Basic auth). SQLite database. Rescans every N minutes or on demand.
- Doesn't wipe a library if its USB drive isn't mounted.

## Quick start (build on the Pi)

Use Raspberry Pi OS **64-bit** (Bookworm or later).

```bash
sudo apt install -y ffmpeg build-essential
curl https://sh.rustup.rs -sSf | sh          # if Rust isn't installed
git clone <this repo> pistream && cd pistream
cargo build --release                          # ~10-15 min on a Pi 4
cp config.example.toml config.toml             # edit the [[library]] paths
./target/release/pistream config.toml
```

Open `http://<pi-ip>:8096`.

## Cross-compile from a PC (faster)

Pick one of these:

```bash
# Option A: cross (needs Docker or Podman)
cargo install cross
cross build --release --target aarch64-unknown-linux-gnu

# Option B: cargo-zigbuild (no Docker)
cargo install cargo-zigbuild && pip install ziglang   # or install zig another way
rustup target add aarch64-unknown-linux-gnu
cargo zigbuild --release --target aarch64-unknown-linux-gnu
```

The binary is at `target/aarch64-unknown-linux-gnu/release/pistream`. For a 32-bit OS use
`armv7-unknown-linux-gnueabihf` instead.

## Install as a service

Copy the binary and the `deploy/` folder plus `config.example.toml` to the Pi, then:

```bash
# On the Pi, from the repo folder:
cargo build --release
ls -lh target/release/pistream        # should be several MB
sudo systemctl stop pistream
sudo install -m 755 target/release/pistream /usr/local/bin/pistream
sudo systemctl start pistream
systemctl status pistream
```

The service runs as a `pistream` system user. That user needs read access to your media folders.

## Organizing media

```
Movies/
  The Matrix (1999)/The Matrix (1999).mkv
  The Matrix (1999)/The Matrix (1999).en.srt
  Inception.2010.1080p.BluRay.mkv
TV/
  Breaking Bad/poster.jpg
  Breaking Bad/Season 1/Breaking.Bad.S01E01.Pilot.mkv     # also 1x01 style
Music/
  Daft Punk/Discovery/cover.jpg
  Daft Punk/Discovery/01 - One More Time.flac             # tags override names
```

A `kind = "mixed"` library guesses per file: audio becomes tracks, `SxxEyy` names become
episodes, and everything else becomes a movie.

## Posters and metadata (TMDB)

1. Create a free account at [themoviedb.org](https://www.themoviedb.org) and copy your key from
   [Settings → API](https://www.themoviedb.org/settings/api). Either the "API Key" or the
   "API Read Access Token" works.
2. Put it in `config.toml`:
   ```toml
   [metadata]
   tmdb_api_key = "your key"
   language = "en-US"   # titles and plots in this language
   ```
3. Restart. After the next scan, each movie and show is looked up once.

How it works:
- **Privacy**: movie and show titles (with years) are sent to TMDB. Nothing is sent without a key.
- **Caching**: results are stored in the database, including "not found" (retried after 30 days).
  Images are downloaded the first time they're shown and kept in `data_dir/meta/`, so they keep
  working offline. If TMDB can't be reached, PiStream retries after the next scan.
- **Wrong match**: add the TMDB id to the folder name (it's in the movie's TMDB URL), e.g.
  `Dredd (2012) {tmdb-49049}/`. `[tmdbid-49049]` also works, the convention Plex and Jellyfin use.
  This works for show folders too.
- **Which image is used**: your own image file first, then the TMDB poster, then a video frame.
  Episodes keep a frame from the episode itself; show cards use the show poster.
- **Attribution**: when TMDB is enabled, the page footer shows the notice TMDB's terms require.

## Raspberry Pi performance notes

| File | What happens | Pi 4 | Pi 5 |
|---|---|---|---|
| H.264/AAC MP4 | direct play | ✅ any number | ✅ |
| H.264 MKV / AC3 / DTS audio | remux | ✅ several streams | ✅ |
| HEVC / MPEG-2 / VC-1 | transcode | 🟡 720p with `h264_v4l2m2m` | 🟡 software only (no HW encoder): 480–720p |

- On a **Pi 4**, set `video_encoder = "h264_v4l2m2m"` to use the hardware encoder.
- On a **Pi 5**, keep `libx264` and lower `max_height` to 480 if playback stutters.
- Best experience: keep your library in H.264 (or convert HEVC files once ahead of time) so
  everything plays directly or remuxes.
- Keep `data_dir` on the SD card or SSD. Media can live on a USB drive or NAS mount.

### How streaming works

- **Chrome, Firefox, Edge**: remux and transcode go out as one continuous fragmented-MP4 stream.
  Seeking restarts ffmpeg at the new position.
- **Safari, iOS, and any browser that plays HLS natively** (recent Chrome does too): ffmpeg writes
  4-second HLS segments into `data_dir/hls/<session>/`.
  - ffmpeg is paused once it gets about a minute ahead of the player, and resumed when the player
    catches up. A remux therefore never copies a whole movie onto the SD card.
  - Segments the player has passed are deleted.
  - A seek replaces the session, closing the player stops it, and abandoned sessions are removed
    after 3 minutes.
  - Playback starts once about 12 seconds are ready. For a full transcode on a Pi this is the
    startup delay.
  - To force HLS on or off in a browser, run `localStorage.hls = "1"` (or `"0"`) in its console.

You can force a mode in the player (the dropdown next to subtitles). The file info in the detail
view explains why a mode was chosen.

## Remote access

Basic auth sends the password with every request, so use HTTPS if you go beyond your LAN.
For example, with [Caddy](https://caddyserver.com):

```
media.example.com {
    reverse_proxy 127.0.0.1:8096
}
```

Then set `bind = "127.0.0.1:8096"` so only Caddy can reach PiStream. Tailscale or WireGuard are
good alternatives.

## API

| Method | Path | |
|---|---|---|
| GET | `/api/status` | version, scan state, ffmpeg availability |
| GET | `/api/libraries` | libraries with item counts |
| GET | `/api/home` | continue watching and recently added |
| GET | `/api/media?library=X` / `?q=search` | list or search items |
| GET | `/api/media/{id}` | details, chosen playback mode, subtitles, next episode |
| GET | `/api/media/{id}/direct` | original file (supports Range) |
| GET | `/api/media/{id}/stream?mode=remux\|transcode&start=SECS` | fragmented MP4 from ffmpeg |
| GET | `/api/media/{id}/subtitles/{n}?offset=SECS` | WebVTT |
| GET | `/api/media/{id}/thumb[?poster=true]` | artwork (local file, TMDB poster or video frame) |
| GET | `/api/media/{id}/backdrop` | TMDB background image (404 if none) |
| GET | `/api/media/{id}/keyframe?t=SECS` | keyframe at or before `t` (exact start for remux seeks) |
| POST | `/api/media/{id}/hls?mode=remux\|transcode&start=SECS[&replace=SID]` | start an HLS session → `{session, playlist}` |
| GET | `/api/hls/{sid}/index.m3u8`, `/api/hls/{sid}/{segment}` | HLS playlist and segments (the session id acts as the key; no login needed) |
| POST | `/api/hls/{sid}/stop` | end an HLS session |
| PUT | `/api/media/{id}/progress` | `{"position": s, "duration": s, "watched": bool}` |
| POST | `/api/scan` | start a rescan |

## Known limitations / roadmap

- **iPhone fullscreen** uses the native iOS player, so its scrubber only covers the part of
  the stream ffmpeg has already produced. Use the PiStream controls to jump further.
- **Basic auth on iOS**: HLS doesn't need it, but direct play on an iPhone or iPad with login
  enabled is untested. If it fails, the player falls back to HLS remux.
- Picture subtitles inside a file (DVD, Blu-ray PGS) aren't offered by the server: they'd have
  to be burnt into the video. The TV app still shows them in direct play, marked "(in file)".
  Text tracks are extracted once per file into `data_dir/subs`.
- TMDB fills in movies and shows only. There are no per-episode titles or stills, no cast, and
  nothing for music. There are no multi-user profiles yet.
- No DLNA or Chromecast.

## Development

```bash
cargo test                      # name parsing + subtitle conversion tests
RUST_LOG=pistream=debug cargo run -- config.toml   # debug also prints ffmpeg errors
```
