<h1 align="center"><img src="website/public/geod-site/g/geod-256.png" width="44" align="absmiddle" alt="" /> GeoD</h1>

<p align="center">
  <a href="https://github.com/gaopengbin/geo-downloader/releases/latest"><strong>Download</strong></a> ·
  <a href="https://geod.laogao.xyz/en/agent?utm_source=github&amp;utm_medium=readme&amp;utm_campaign=geo-downloader-en"><strong>GeoD Agent</strong></a> ·
  <a href="https://geod.laogao.xyz/en">Site</a> ·
  <a href="README.md">中文</a>
</p>

<p align="center">
  <img src="https://img.shields.io/github/v/release/gaopengbin/geo-downloader?color=2563eb" alt="Latest release">
  <img src="https://img.shields.io/github/downloads/gaopengbin/geo-downloader/total?color=brightgreen&amp;label=downloads" alt="Total downloads">
  <img src="https://img.shields.io/github/stars/gaopengbin/geo-downloader?style=flat" alt="GitHub stars">
</p>

**GeoD** is a free, open-source map downloader for Windows, macOS and Linux. Export GeoTIFFs, download OpenStreetMap features and explore historical imagery or 3D Tiles.

## GeoD Agent

> Clip imagery to my 1 km boundary around Beijing’s National Stadium and save it as a GeoTIFF.

**GeoD Agent** is a standalone Windows app that lets you request maps in chat using your own model provider. Here, asking for zoom level 16 cuts the plan from 324 tiles to 25. Once you confirm, Agent downloads, clips and previews the imagery locally.

**[Get Agent](https://geod.laogao.xyz/en/agent?utm_source=github&utm_medium=readme&utm_campaign=geo-downloader-en)** · [Demo (3:52)](https://geod.laogao.xyz/en/agent?utm_source=github&utm_medium=readme&utm_campaign=geo-downloader-en#demo) · [GitHub](https://github.com/gaopengbin/geod-agent)

[![GeoD Agent, October 2026 demo with English captions. Change the zoom level in chat, confirm the 25-tile plan and preview the clipped GeoTIFF around Beijing’s National Stadium.](docs/screenshots/geod-agent-en.gif)](https://geod.laogao.xyz/en/agent?utm_source=github&utm_medium=readme&utm_campaign=geo-downloader-en#demo)

## Download

[Download GeoD from GitHub Releases](https://github.com/gaopengbin/geo-downloader/releases/latest).

| Platform | Package pattern |
|---|---|
| Windows x64 | `GeoDownloader_*_windows_x64-setup.exe` |
| macOS Apple Silicon | `GeoDownloader_*_macos_arm64.dmg` |
| macOS Intel | `GeoDownloader_*_macos_x64.dmg` |
| Debian / Ubuntu | `GeoDownloader_*_linux_amd64.deb` |
| Linux AppImage | `GeoDownloader_*_linux_amd64.AppImage` |

The macOS packages are currently unsigned. On first launch, use **Open** from the Finder context menu or allow the app under **System Settings > Privacy & Security**.

GeoD does not bundle map data or grant rights to third-party services. Choose a source that permits your intended access, download, storage and redistribution. See the [terms and disclaimer](https://geod.laogao.xyz/en/disclaimer).

## Features

- Select an area by drawing on the map, searching for a place, choosing an administrative region, or importing GeoJSON, Shapefile, KML, or KMZ.
- Download OSM roads, buildings, POIs, land use, waterways, and other selected vector features through Overpass, then save them as GeoJSON.
- Configure XYZ raster sources with URL templates, subdomains, request headers, referrers, and API keys.
- Export raster tiles as georeferenced GeoTIFF, PNG, or JPEG, with optional compression and polygon clipping.
- Preview and download Mapbox Vector Tiles and Mapbox GL style sources.
- Browse Esri Wayback imagery by capture date.
- Work with DEM sources and 3D Tiles datasets.
- Pause, resume, recover, and inspect multiple download tasks.
- Browse through a local tile cache and move the cache directory to another drive.

## OpenStreetMap

GeoD supports OpenStreetMap in two distinct ways:

1. **Interactive map display.** The built-in OpenStreetMap Standard raster layer is intended for normal interactive viewing.
2. **Vector feature export.** GeoD can query selected features through an Overpass API endpoint and convert the response to GeoJSON.

The public `tile.openstreetmap.org` service does not permit bulk downloading, prefetching, or offline tile archives. For offline raster workflows, use a self-hosted service or a provider that explicitly allows those uses. Always follow the [OSMF Tile Usage Policy](https://operations.osmfoundation.org/policies/tiles/), [OpenStreetMap copyright and ODbL requirements](https://www.openstreetmap.org/copyright), and the usage policy of the service you select.

GeoD is listed in the community-maintained [OSM Apps Catalog](https://osm-apps.org/?app=1308821580&page=app). GeoD is independent of the OpenStreetMap Foundation and has no official endorsement from it.

## Development

Requirements:

- Rust 1.77 or newer
- Node.js 20 or newer

```bash
npm ci --prefix frontend
cd src-tauri
cargo tauri dev
```

Build release packages with:

```bash
cd src-tauri
cargo tauri build
```

The desktop application uses Tauri 2 and Rust for native functionality, with a React and TypeScript frontend.

## Community

- Ask questions and share workflows in [GitHub Discussions](https://github.com/gaopengbin/geo-downloader/discussions).
- Report reproducible bugs in [GitHub Issues](https://github.com/gaopengbin/geo-downloader/issues).
- Read release notes on the [Releases page](https://github.com/gaopengbin/geo-downloader/releases).

Thank you to everyone who [supported GeoD](docs/supporters.md) in 2026.

## License

GeoD source code is available under the [MIT License](LICENSE). Third-party map data, imagery, APIs, and tile services remain subject to their own licenses and terms.

Copyright (c) 2025-2026 gaopengbin

---

## Star History

<a href="https://www.star-history.com/?repos=gaopengbin%2Fgeo-downloader&amp;type=date&amp;legend=top-left">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=gaopengbin/geo-downloader&amp;type=date&amp;theme=dark&amp;legend=top-left">
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=gaopengbin/geo-downloader&amp;type=date&amp;legend=top-left">
    <img alt="GeoD GitHub stars over time" src="https://api.star-history.com/chart?repos=gaopengbin/geo-downloader&amp;type=date&amp;legend=top-left">
  </picture>
</a>

<sub>Click to explore by date · <a href="https://github.com/gaopengbin/geo-downloader/blob/star-history-data/.github/star-history/chart.svg">Daily snapshot</a></sub>
