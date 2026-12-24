# GeoD MCP 0.2.0

Local usage reporting is optional and off by default. Use `geod-mcp telemetry
enable|disable|status` (shared with `geod telemetry`) to control it. Hosted service
statistics distinguish authorization, actual tool execution and download
outcomes. They do not record tool arguments, paths, coordinates, source URLs or
keys. Missing results remain unknown. See `docs/operations/cli-mcp-usage.md` in
the repository for the event contract, exclusions and verification procedure.

GeoD MCP wraps the GeoD CLI imagery download workflow for AI agents: plan a bounded download, start it, follow progress, inspect the actual result, and read or download verified files. The CLI can also acquire a prepared administrative GeoJSON boundary to clip imagery; this is part of the download request.

Anonymous imagery downloads cover levels 0–5. A request containing level 6 or higher requires a GeoD account. Local MCP uses the user's `geod auth login` session; hosted MCP challenges the high-zoom fetch through OAuth. Planning and vector-only requests remain available without login.

## Let an agent connect it

Copy this prompt into Codex, WorkBuddy, Doubao Work, or another MCP-capable agent:

> Connect the GeoD imagery download MCP to this agent and install its `geod-agent` Skill from https://geod.laogao.xyz/skills/geod-agent/SKILL.md into this client's supported Skills location. If you are running on my Windows x64 computer with Node.js 22+, use `npx --yes --package geod-mcp@0.2.0 geod-mcp install codex --package geod-mcp@0.2.0` (replace `codex` with `workbuddy` for WorkBuddy); this local installer also installs the Skill. Otherwise add `https://laogao.xyz/geod-mcp/mcp` as a Streamable HTTP MCP server and let me authorize with my own GeoD account in the browser. Read the Skill before using the tools. Then call `geod_capabilities`, `geod_sources` with `action: list`, and `geod_plan` to verify without starting a download. Report the Skill and MCP installation locations and the tool results or exact blocker.

The local package runs on the recipient's computer. The HTTPS endpoint runs on the hosted service and uses per-user OAuth authorization backed by the independent GeoD account at `geod.laogao.xyz`; email registration and password login use that same account. WeChat chat generator accounts and payment records are separate. A client must support remote Streamable HTTP MCP and OAuth to use that endpoint. Doubao Work client integration still needs an in-product test.

## Local install

Run on Windows x64 with Node.js 22+:

```powershell
$pkg = 'geod-mcp@0.2.0'
npx --yes --package $pkg geod-mcp install codex --package $pkg
npx --yes --package $pkg geod-mcp install workbuddy --package $pkg
```

The installer places the package under `%LOCALAPPDATA%\GeoD\Agent`, creates `%LOCALAPPDATA%\GeoD\Workspace`, calls `geod_capabilities` and `geod_plan` through a real MCP process, then registers the selected client. An explicit `--workspace` path overrides that default. Reinstalling updates a GeoD registration made by this installer to the selected workspace after backing up client configuration; a different registration is preserved. Codex installs `geod-agent` under `$CODEX_HOME\skills` (or `%USERPROFILE%\.codex\skills`); WorkBuddy installs it under `%USERPROFILE%\.agents\skills`. Existing modified Skills are preserved. Restart the client session if it does not discover the new server or Skill. WorkBuddy configuration and MCP tool calls are checked independently; a WorkBuddy client session has not been tested on the release machine.

The installer refuses to overwrite a different `geod` registration. A copy and SHA-256 checksum are on the [GitHub Release](https://github.com/gaopengbin/geo-downloader/releases/tag/geod-mcp-v0.2.0).

## Hosted HTTPS MCP

Endpoint: `https://laogao.xyz/geod-mcp/mcp`

Install the public [GeoD Agent Skill](https://geod.laogao.xyz/skills/geod-agent/SKILL.md) into the client's supported Skills folder before using the remote tools. WorkBuddy also supports importing a [Skill ZIP](https://geod.laogao.xyz/skills/geod-agent.zip) in its Skills interface. If the client does not support Skills, read the Skill as the usage guide in the current conversation.

For clients accepting `mcpServers` JSON and supporting OAuth discovery:

```json
{
  "mcpServers": {
    "geod": {
      "type": "http",
      "url": "https://laogao.xyz/geod-mcp/mcp"
    }
  }
}
```

Anonymous clients can plan and download imagery through zoom 5. A higher zoom fetch returns an OAuth challenge; after the user logs in or registers, the server issues a GeoD-specific token and keeps their jobs in a separate workspace. Hosted imagery includes `nasa_gibs_blue_marble`, `nasa_modis_terra` and `nasa_viirs_snpp`, with optional DataV administrative GeoJSON boundaries. Hosted custom source registration is unavailable because hosted jobs use GeoD server resources. Limits are 64 tiles, 4 million pixels and 180 seconds per job; signed-in accounts have three fetch jobs per day, while the anonymous pool has a shared daily capacity. Only one public fetch runs at a time. For other sources or larger downloads, use the local package where the user controls the data source and machine.

The hosted server has ten tools because it adds `geod_artifact_link`, which issues a signed HTTPS download URL valid for ten minutes. The local package has nine tools and returns local artifact paths. Neither exposes `geod_render`.

### Website session reuse for hosted deployments

Install `deploy-linux/website-consent.nginx.conf` inside the existing
`geod.laogao.xyz` HTTPS server before enabling `GEOD_MCP_WEBSITE_CONSENT=1`
on the MCP service. Check the Nginx configuration and both exact routes first.
Leave OAuth discovery, registration, token exchange and the CLI entry point on
`laogao.xyz`. Unset the flag to revert to the standalone login page.

The browser follows a redirect to the website and checks its existing
`/api/account` session. The user confirms the displayed email or switches
accounts. Signing in with another account also changes the website session.
Approval rechecks the session and account ID. Keep the website cookie host-only.


## Historical imagery

For Esri Wayback, call `geod_wayback` with `{"action":"versions","limit":8}`. Use `{"action":"scan","bounds":[116.3,39.9,116.301,39.901],"zoom":17,"limit":3}` to compare coverage metadata. Filter with inclusive `from` and `to` publication dates. The most recent matching releases are compared in chronological order. Scan a maximum of 1° per side and 8 releases on hosted MCP or 32 locally. A new release may reuse old imagery. Report capture dates separately and treat null changes and unavailable metadata as unknown.

Plan locally with `imagery.sourceId` set to `wayback` and `imagery.waybackDate` set to an exact release date. The public layer is not intended for offline export. Only when the user has separately confirmed export rights, set `imagery.offlineAuthorized` to true for a local fetch. For a batch, omit waybackDate and pass 1–12 distinct dates as top-level `waybackDates` to geod_fetch. Inspect each dated result and its artifacts, including failures. Never infer permission from a GeoD login.

Retry failed or cancelled local imagery jobs using the same request and top-level `resumeJobId`.

## Download workflow

1. Call `geod_capabilities` and `geod_sources` with `{ "action": "list" }` to see available sources. Local MCP shares GeoD CLI 0.3's current-user source registry: `register`, `update`, `remove`, `default` and single-tile `probe` are available. Use `imagery.sourceId` (also `imagery.overlays[].sourceId`) in a request, or set a local default. Read `geod://examples/sichuan` or `geod://examples/henan` for sample bounds. NASA Blue Marble is overview imagery, not current high-resolution satellite imagery.
2. Call `geod_plan` with `{ "request": { ... } }`. It validates the request and estimates the image footprint without downloading data.
3. Call `geod_fetch` with that request. It returns a job ID immediately. Poll `geod_job_status` until `completed`, `failed`, or `cancelled`.
4. Check the manifest's source, bounds, quality, missing tiles, and warnings. Use `geod_get_artifact` for the preview PNG and small data files. On the hosted server, use `geod_artifact_link` for large files such as GeoTIFF.

Example request to an agent after connection:

> 用 GeoD 的河南示例先规划，再下载允许的概览影像和行政区边界。完成后展示实际下载得到的影像预览，返回 GeoTIFF、GeoJSON 和成果路径或下载链接，并根据 manifest 如实说明来源、范围、缺失瓦片和质量。

| Tool | Purpose |
| --- | --- |
| `geod_capabilities` | CLI availability, limits and examples |
| `geod_sources` | List sources; local MCP can register, update, remove, set a default and probe one tile |
| `geod_plan` | Validate and estimate a download |
| `geod_fetch` | Start an imagery download job |
| `geod_job_status` | Read progress, result and artifact metadata |
| `geod_cancel_job` | Cancel a running job |
| `geod_inspect` | Validate an existing GeoD bundle |
| `geod_get_artifact` | Read registered image or data artifacts |
| `geod_artifact_link` | Hosted only: signed URL for large artifacts |

## Run from source

```powershell
cd C:\path\to\geo-downloader\packages\geod-mcp
npm ci --ignore-scripts
$env:GEOD_WORKSPACE = 'C:\path\to\your\workspace'
node src/index.mjs
```

This starts a stdio MCP server. It emits protocol messages on stdout and waits for a client on stdin. `GEOD_WORKSPACE` confines local file inputs and bundle inspection. `GEOD_OUTPUT_DIR` can choose a separate output directory. Completed jobs and artifacts remain readable after a restart; interrupted jobs are marked failed and do not resume.

## Verification

From this source checkout, run `npm test` for local protocol, download, artifact, cancellation, OAuth and boundary tests. `npm run test:live` downloads real example imagery and reads its preview through MCP; it requires network access to the example sources.
