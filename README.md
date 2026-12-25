# fmanga

A small Rust web app for the home network: browse manga, download chapters and
read them in the browser. Open [fmanga](http://mf-asus.local:3001/).

It has a native Android app, `../fmanga-android`
([repo](https://github.com/hifebriansyah/fmanga-android)), and a native iOS app, `../fmanga-ios`
([repo](https://github.com/hifebriansyah/fmanga-ios)). A change here usually needs the
same change in both (see `AGENTS.md`).

There is no login, and it listens on every network interface. Keep it on a
trusted network.

## What it does

- Three tabs: List (your library), then Today and Week with popular titles from
  Weeb Central. Search covers several sites.
- Reads from the sites in `src/scrapers.rs`, such as Weeb Central, Asura Scans,
  Flame Comics, TCB Scans, MangaFire, MANGA Plus and WEBTOON.
- Downloads chapters one at a time. Every 30 minutes it checks each title in the
  library for new chapters and downloads the newest five if they are missing.
- Keeps covers and downloaded chapters on the server, and falls back to the
  saved chapter list when a site cannot be reached.

The download queue is kept in memory, so a restart empties it. Automatic
downloads are queued again by the next check, manual ones are not.

## Files

| File | What it is |
|---|---|
| `src/main.rs` | Server, API, download queue and automatic downloads |
| `src/scrapers.rs` | Search, details, chapters and pages for each site |
| `index.html`, `logo.png` | The web page |
| `fmanga.service` | The systemd user service |
| `deploy.sh` | Pull, build and restart on mf-asus |

On mf-asus, `~/fmanga` is a git checkout of `main` and the binary is
`~/.local/bin/fmanga`. These paths are constants at the top of `main.rs`. The
port comes from `FMANGA_PORT` in the service file.

The library (`data/`) and chapters (`downloads/`) are inside the checkout but
ignored by git. Never run `git clean -x` there: it would delete them.

## To do

- **Check the RAM.** It grew to 116 MB in 1.5 days, so on 25 December 2026 the service got `MALLOC_ARENA_MAX=1`. It was about 29 MB after the
  restart. If it is still near 30-40 MB after a day, this works; if not, look for another cause.

## Deploy

Push to `main`, then run the script on mf-asus:

```sh
ssh mf@192.168.0.42 '~/fmanga/deploy.sh'
```

It pulls only the latest commit of `main`, builds it there and restarts the
service. It stops if downloads are queued, unless you add `--force`. If the new
build does not answer, it puts the previous binary back. Do not edit files in
`~/fmanga`: the script refuses to run over local changes.

Logs: `journalctl --user -u fmanga -n 50`

## Build

`cargo build --release`. There are no tests yet.
