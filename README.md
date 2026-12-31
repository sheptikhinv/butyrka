# Butyrka

Butyrka is a planned self-hosted music server for people who own a music
collection and want to share selected libraries with a few friends.

**Status** — Design stage. The first release will focus on standalone playback.
There is no runnable server or published image yet.

## How it will work

Point Butyrka at your music folders and connect an existing Subsonic client.
Your server keeps the catalog, accounts, playlists, favorites and listening
history. You can mount the original music read-only.

Later, two friends will be able to connect their servers. If you collect
Russian rap and a friend collects Japanese music, you can search both
collections and mix tracks in a single playlist. Your player only talks to
your home server. Each owner keeps their own files.

## Getting started

Start with the [release plan](docs/roadmap.md) for the first working version.
The intended setup is to run one container, mount persistent data and music
directories, create an administrator in the web UI, scan a library and
connect a player. Build and setup commands will follow the implementation.

## Design

- [Architecture](docs/architecture.md) covers the Rust workspace, catalog, playback and performance targets.
- [Federation](docs/federation.md) describes trust, catalog sync, streaming and network options.
- [Library management](docs/libraries.md) covers permissions, indexing and the proposed beets integration.
- [Contributing conventions](AGENTS.md) cover language, branches, commits and pull requests.
