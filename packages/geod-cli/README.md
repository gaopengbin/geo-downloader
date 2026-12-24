# GeoD CLI

Optional anonymous usage reporting is off by default. Use `geod telemetry
enable|disable|status` to manage it. Statistics contain tool types and outcomes,
not arguments, paths, coordinates, source URLs or keys. An existing login may
associate observations with the GeoD account; reporting never requires login.

Install the GeoD command line on **Windows x64** with **Node.js 18 or newer**:

```powershell
npm install --global geod-cli@0.4.0
geod --version
geod --help
```

Or run without a permanent global installation:

```powershell
npx --yes geod-cli@0.4.0 --help
```

GeoD plans and acquires geodata from a JSON request, writes imagery and GeoJSON with source metadata, and inspects existing bundles:

Imagery levels 0–5 can be downloaded anonymously. If any selected level is 6 or higher, run `geod auth login` once and complete GeoD account authorization in your own browser. `geod auth status` checks the current session; `geod auth logout` removes the local credentials. `geod plan` remains available without login and reports `loginRequired` for the requested levels. The imagery download still runs locally.

```powershell
geod plan --request request.json
geod fetch --request request.json --out ./geod-output
geod inspect --bundle ./geod-output
```

Choose a built-in raster source or register your own licensed tile URL locally:

```powershell
geod sources list
geod sources default --id nasa_gibs_blue_marble
geod sources register --id my_tiles --name "My imagery" --url "https://example.com/{z}/{x}/{y}.png" --attribution "Provider"
geod sources probe --id my_tiles --zoom 5 --x 26 --y 12
geod plan --request request.json --source my_tiles
```

Requests may use `imagery.sourceId` (and `overlays[].sourceId`) instead of a URL. `sources update` and `sources remove` manage custom entries. CLI registrations stay in the current user's own configuration, separate from the desktop app and GeoStyle. Tianditu sources require your own `GEOD_TIANDITU_TOKEN`; standard OSM public tiles and CARTO Basemaps are blocked for offline exports. A 512px source needs `--tile-size 512` at registration, or `imagery.tileSize: 512` for a direct URL. Check the dimensions returned by `sources probe` before downloading.

Imagery requests support multiple zoom levels, GeoTIFF/PNG/JPEG mosaics, MBTiles, GeoPackage, raw XYZ tiles, overlays, polygon clipping, TIFF compression and overviews. Add `--work-dir ./geod-work` to `fetch` to reuse validated tiles after an interruption. The download and export run on your own computer.

See the [GeoD CLI 0.3 guide](https://github.com/gaopengbin/geo-downloader/blob/geod-cli-v0.4.0/docs/geod-cli-0.3.md) for request examples and limits.

Version 0.4.0 includes the Windows x64 `geod.exe` directly in this npm package. Installation does not fetch a binary from GitHub, run a postinstall script, or require Rust, Tauri, GDAL or a separate Visual C++ runtime installation. The Node launcher passes arguments directly to the executable, preserves the current directory and native stdout/stderr, and returns its exit code (including cancellation code 130).

macOS, Linux and Windows ARM64 are not supported by this package version. The npm launcher requires Node.js; the separately published [portable ZIP and Windows installer](https://github.com/gaopengbin/geo-downloader/releases/tag/geod-cli-v0.4.0) run without Node.js. Fetching map data requires access to the sources in the request and remains subject to their terms and availability. This package does not include map data or an AI service.

## Package integrity

The build verifies the frozen upstream portable ZIP, its executable and build metadata before packaging. `build-info.json` records the native source revision and executable hash. There are no runtime npm dependencies or install hooks.

For maintainers, run `node scripts/package-geod-cli-npm.mjs` from the repository. The resulting tarball is staged under `output/geod-cli-public-0.4.0/npm/`; the executable is not checked into the package source directory. Direct packing without the verified executable fails.

## GeoD CLI 0.4 · Wayback

List Esri releases or compare regional metadata using WGS84 bounds.

```powershell
geod wayback versions --limit 10
geod wayback scan --bounds 116.3,39.9,116.301,39.901 --zoom 17 --limit 3
```

Use optional inclusive --from and --to dates. Scan up to 32 of the newest matching releases within a 1° by 1° area. Changes compare coverage metadata. Publication dates differ from capture dates. Null indicates that a comparison is unavailable.

Set imagery.sourceId to wayback and imagery.waybackDate to an exact YYYY-MM-DD publication date for geod plan. The [public Wayback layer](https://www.arcgis.com/home/item.html?id=b4c5c1b59c4141c5b503335b5baa2df4) is not intended for offline export. If you have separate export rights, confirm with imagery.offlineAuthorized set to true. For a batch, omit waybackDate from the template and run `geod wayback batch --dates 2026-10-29,2026-11-18 --request job.json --out ./history --work-dir ./tiles`. Use up to 12 distinct dates and check failed and results for individual outcomes. Output folders use release dates.

NASA GIBS sources include nasa_modis_terra and nasa_viirs_snpp (true color up to zoom 9). Drawn polygon crops exclude non-intersecting input tiles. Raster memory estimates retain the full output dimensions.
