# PiStream

A small, self-hosted media server written in Rust (a lightweight Plex alternative), built to run
comfortably on a Raspberry Pi. It's one binary with the web UI built in.

- **Libraries**: movies, TV shows and music, scanned from your folders. Names like
  `The.Matrix.1999.1080p.mkv` and `Show/Season 1/Show.S01E02.Title.mkv` are recognized.
- **Smart playback**: plays files **directly** when the browser can (zero CPU). Otherwise it
  **remuxes** (copies the video and converts audio to AAC: cheap, works on any Pi) or fully
  **transcodes** (uses the Pi 4 hardware H.264 encoder if you enable it). It falls back
  automatically if direct play fails.
- **Resume**: picks up where you stopped, with Continue watching, Recently added, watched marks
  and auto-play of the next episode.
- **Subtitles**: `.srt` and `.vtt` files next to the video (`Movie.en.srt`), converted on the fly.
- **Artwork**: `poster.jpg`, `folder.jpg` and `cover.jpg` next to your files, embedded album art,
  or a frame grabbed by ffmpeg (cached).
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
sudo ./deploy/install.sh ./pistream
sudo nano /etc/pistream/config.toml     # set your library paths
sudo systemctl restart pistream
journalctl -u pistream -f               # logs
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
| GET | `/api/media/{id}/thumb[?poster=true]` | artwork |
| PUT | `/api/media/{id}/progress` | `{"position": s, "duration": s, "watched": bool}` |
| POST | `/api/scan` | start a rescan |

## Known limitations / roadmap

- **Safari / iOS** need HLS for remuxed and transcoded streams; those currently play only in
  Chrome, Firefox and Edge. Direct play works everywhere. HLS output is the next big item.
- Embedded subtitles (inside MKV) aren't extracted yet; only sidecar files are used.
- No online metadata (TMDB posters and plots) and no multi-user profiles yet.
- No DLNA or Chromecast.

## Development

```bash
cargo test                      # name parsing + subtitle conversion tests
RUST_LOG=pistream=debug cargo run -- config.toml   # debug also prints ffmpeg errors
```
