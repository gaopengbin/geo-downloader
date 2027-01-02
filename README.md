<h1 align="center"><img src="website/public/geod-site/g/geod-256.png" width="44" align="absmiddle" alt="" /> GeoD</h1>

<p align="center">
  <a href="https://github.com/gaopengbin/geo-downloader/releases/latest"><strong>下载 GeoD</strong></a> ·
  <a href="https://geod.laogao.xyz/agent?utm_source=github&amp;utm_medium=readme&amp;utm_campaign=geo-downloader-zh"><strong>GeoD Agent</strong></a> ·
  <a href="https://geod.laogao.xyz/">官网</a> ·
  <a href="README_EN.md">English</a>
</p>

<p align="center">
  <img src="https://img.shields.io/github/v/release/gaopengbin/geo-downloader?color=2563eb" alt="最新版本">
  <img src="https://img.shields.io/github/downloads/gaopengbin/geo-downloader/total?color=brightgreen&amp;label=downloads" alt="总下载量">
  <img src="https://img.shields.io/github/stars/gaopengbin/geo-downloader?style=flat" alt="GitHub Stars">
</p>

**GeoD** 是免费开源的地图下载工具，支持 Windows、macOS 和 Linux。选定范围，下载 OpenStreetMap 矢量数据、导出 GeoTIFF，或浏览历史影像和 3D Tiles。

## GeoD Agent · 对话式下载

> 下载北京鸟巢周边 1 公里的影像，按我的边界裁剪成 GeoTIFF。

**GeoD Agent** 是独立的 Windows 应用，可接入自己的模型。演示中，用户说“改成 Z16，其余参数不变”，计划就从 324 张瓦片减到 25 张。确认后，Agent 在本机下载、裁剪并显示成果。

**[下载 Agent](https://geod.laogao.xyz/agent?utm_source=github&utm_medium=readme&utm_campaign=geo-downloader-zh)** · [完整实录 3:52](https://geod.laogao.xyz/agent?utm_source=github&utm_medium=readme&utm_campaign=geo-downloader-zh#demo) · [项目源码](https://github.com/gaopengbin/geod-agent)

[![GeoD Agent 2026 年 10 月实录节选。导入鸟巢周边边界，对话调整级别，确认后下载 25 张瓦片并预览裁剪后的 GeoTIFF](docs/screenshots/geod-agent-zh.gif)](https://geod.laogao.xyz/agent?utm_source=github&utm_medium=readme&utm_campaign=geo-downloader-zh#demo)

## 下载安装

从 [GitHub Releases](https://github.com/gaopengbin/geo-downloader/releases/latest) 下载 **GeoD 桌面版**。

| 平台 | 安装包 | 下载入口 |
|---|---|---|
| Windows x64 | `GeoDownloader_*_windows_x64-setup.exe` | [Latest Release](https://github.com/gaopengbin/geo-downloader/releases/latest) |
| macOS Apple Silicon | `GeoDownloader_*_macos_arm64.dmg` | [Latest Release](https://github.com/gaopengbin/geo-downloader/releases/latest) |
| macOS Intel | `GeoDownloader_*_macos_x64.dmg` | [Latest Release](https://github.com/gaopengbin/geo-downloader/releases/latest) |
| Linux (Debian/Ubuntu) | `GeoDownloader_*_linux_amd64.deb` | [Latest Release](https://github.com/gaopengbin/geo-downloader/releases/latest) |
| Linux (AppImage) | `GeoDownloader_*_linux_amd64.AppImage` | [Latest Release](https://github.com/gaopengbin/geo-downloader/releases/latest) |

每个版本的更新内容和校验信息以 [Releases](https://github.com/gaopengbin/geo-downloader/releases) 页面为准。

> macOS 首次打开提示"无法验证开发者"时：右键安装包 → 打开，或在「系统设置 → 隐私与安全性」放行。

### 命令行与浏览器

[GeoD CLI](https://geod.laogao.xyz/cli#install) 可独立运行。Windows x64 用户安装 Node.js 18+ 后，可执行 `npm install -g geod-cli`，再用 `geod --help` 查看命令。也可以查看[命令行下载示例](https://geod.laogao.xyz/cli#example)，或直接打开[浏览器版](https://geod.laogao.xyz/browser)。

### 数据来源与授权

GeoD 不内置地图数据。使用第三方服务前，请确认图源允许你的下载、保存和使用方式。数据版权归原数据方所有。详见[使用条款与免责声明](https://geod.laogao.xyz/disclaimer)。

GeoD 可通过 Overpass 下载 OpenStreetMap 道路、建筑等矢量要素。项目已收录于社区维护的 [OSM Apps Catalog](https://osm-apps.org/?app=1308821580&page=app)。该目录收录不代表 OpenStreetMap Foundation 的官方认可或背书。

---

## 功能总览

### 影像瓦片下载
- 内置 OpenStreetMap（OSM）标准底图用于交互预览，并提供 ArcGIS、天地图、Carto、高德等图源配置
- 支持自定义任意 `{z}/{x}/{y}` 模板，可配置 Subdomains、Referer、API Key
- 多任务并行 + 可调并发（10–100），实时进度
- 缩放级别区间下载，自动按图源最大级别约束
- 导出 GeoTIFF（带地理坐标，可选 LZW / Deflate 压缩）/ PNG / JPEG
- 按多边形边界裁剪（透明背景）

> OpenStreetMap 标准瓦片服务器不允许批量抓取、预取或离线下载。此类任务请使用自建服务，或选择明确允许下载和离线使用的服务商。详见 [OSMF Tile Usage Policy](https://operations.osmfoundation.org/policies/tiles/)；使用 OSM 数据时还须遵守 [ODbL 与署名要求](https://www.openstreetmap.org/copyright)。

### 矢量瓦片
- MapboxVector / Mapbox GL Style 数据源
- 区域选择 + 缩放级别批量下载
- 模式独立的数据源记忆

### 3D Tiles
- Cesium Ion 资产、Google 3D Tiles（全球倾斜摄影）、自定义 URL
- 在 3D 视图框选区域裁剪下载
- 递归解析子 tileset，完整下载多层级 LOD
- 下载后 URI 自动本地化，支持离线 3D 浏览

<p align="center"><img src="site/images/3dtiles.png" alt="3D Tiles 下载与预览" width="640"></p>

### DEM 数字高程模型
- 多源 DEM（COP30 / SRTM 等）
- 按区域批量下载并拼接

### Esri Wayback 历史影像
- 浏览 Esri 卫星影像所有历史版本
- 时间轴交互，按拍摄日期切换
- 支持下载历史时刻的瓦片

<p align="center"><img src="site/images/wayback.png" alt="Wayback 历史影像" width="640"></p>

### 区域选择
- 地名搜索定位
- 中国省 / 市 / 区县三级行政区划
- 上传 GeoJSON / Shapefile（`.zip` / `.shp + .shx + .dbf`） / KML / KMZ
- 地图绘制矩形或多边形

### 任务系统
- 多任务并行，独立进度与日志
- 崩溃重启可恢复任务
- 下载历史，一键打开输出文件夹

<p align="center"><img src="site/images/geotiff.png" alt="GeoTIFF 导出预览" width="640"></p>

---

## 开发

### 环境要求
- [Rust](https://www.rust-lang.org/tools/install) 1.77+
- [Node.js](https://nodejs.org/) 20+（前端构建必需）

### 运行（开发模式）
```bash
# 安装前端依赖
npm ci --prefix frontend

# 启动 Tauri 开发服务（自动 vite dev + cargo build）
cd src-tauri
cargo tauri dev
```

### 构建发布
```bash
cd src-tauri
cargo tauri build
```
产物位于 `src-tauri/target/release/bundle/`。

### 项目结构
```
geo-downloader/
├── src-tauri/              # Rust 后端 (Tauri 2.x)
│   └── src/
│       ├── lib.rs / main.rs
│       ├── commands.rs     # Tauri 命令入口
│       ├── config.rs       # 内置图源 + 全局配置
│       ├── tile.rs         # 瓦片坐标计算
│       ├── downloader.rs   # 异步并发下载器
│       ├── merger.rs       # 拼接 / 裁剪
│       ├── exporter.rs     # GeoTIFF / PNG / JPEG 导出
│       ├── streaming_tiff.rs # BigTIFF 流式写入器
│       ├── wayback.rs      # Esri Wayback
│       ├── tiles3d/        # 3D Tiles 模块
│       ├── task.rs / history.rs / settings.rs
│       └── ...
├── frontend/               # React 19 + Vite + shadcn/ui + Tailwind
│   └── src/
├── site/                   # 官网静态站（Cloudflare Pages）
└── docs/                   # 设计 / 工作日志
```

---

## 配置说明

在应用「设置 / 高级选项」中可配置：

- **天地图 / Cesium Ion / Google API** Token
- **代理**：访问 Google 等海外图源时启用
- **并发数**：根据网络稳定性调整
- **TIFF 压缩**：无压缩 / LZW / Deflate

---

## 社区与反馈

- 使用问题、功能建议、案例分享 → [Discussions](https://github.com/gaopengbin/geo-downloader/discussions)
- Bug 报告 → [Issues](https://github.com/gaopengbin/geo-downloader/issues)
- 技术交流社区 → [LINUX DO](https://linux.do/)
- 微信公众号 / 交流群

<p align="center">
  <img src="https://laogao.xyz/packages/qr-assets/gzh.jpg" alt="公众号" width="200">
  &nbsp;&nbsp;&nbsp;&nbsp;
  <img src="https://laogao.xyz/packages/qr-assets/wxq_sq.png" alt="微信群" width="200">
</p>

---

## 更新历史

完整发布说明见 [Releases](https://github.com/gaopengbin/geo-downloader/releases)。近期亮点：

- **v3.4.0**：前端整体迁移到 React 19 + shadcn/ui；浏览即缓存（browse-as-cache）；3D Tiles 表面拾取与 Cesium Ion 自动预览；Wayback 时间轴重设计；矢量区域选择器
- **v3.3.x**：Wayback 历史影像批量下载；DEM 下载模块
- **v3.2.x**：TIFF 压缩三选一；任务日志系统；断点续传增强；BigTIFF 兼容性修复
- **v3.0.0**：产品更名 GeoDownloader；3D Tiles 下载与离线预览

---

## 许可证

GeoD 源代码按照 [MIT License](LICENSE) 免费开放使用。第三方地图与数据仍受各自许可和使用条款约束。

Copyright © 2025–2026 gaopengbin

---

## 赞助

如果这个项目对你有帮助，欢迎请作者喝杯咖啡。

<p align="center">
  <img src="static/images/wx.jpg" alt="微信赞赏" width="220">
  &nbsp;&nbsp;&nbsp;&nbsp;
  <img src="static/images/zfb.jpg" alt="支付宝赞赏" width="220">
</p>

### 感谢支持

感谢每一位支持 GeoD 的朋友。2026 年共收到 **15 笔现金支持，合计 ¥213.79**，其中有 14 笔二维码赞助（¥193.79）和 1 笔公众号文章赞赏（¥20.00）。

| 日期 | 支持者 | 金额 |
| --- | --- | ---: |
| 2026-12-14 | Gin. | ¥9.99 |
| 2026-11-25 | Sam | ¥20.00 |
| 2026-11-17 | Haessler | ¥10.00 |
| 2026-11-10 | 柏山 | ¥50.00 |
| 2026-09-07 | 陈三皮 | ¥20.00 |
| 2026-08-22 | '-Yu-z | ¥10.00 |
| 2026-08-13 | 林冲 | ¥20.00 |
| 2026-07-20 | Hi-cc | ¥0.01 |
| 2026-05-10 | lulu | ¥10.00 |
| 2026-05-08 | jojo | ¥19.90 |
| 2026-04-22 | 可以超载 | ¥9.90 |
| 2026-04-20 | 风停在左肩 | ¥10.00 |
| 2026-04-18 | 注定风雨兼程😊 | ¥10.00 |
| 2026-04-13 | 邓 | ¥10.00 |
| 2026-04-10 | jojo | ¥3.99 |

完整记录与说明见 [GeoD 支持者记录](docs/supporters.md)。如希望匿名、更改昵称或移除记录，请联系作者。

---

## Star History

<a href="https://www.star-history.com/?repos=gaopengbin%2Fgeo-downloader&amp;type=date&amp;legend=top-left">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=gaopengbin/geo-downloader&amp;type=date&amp;theme=dark&amp;legend=top-left">
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=gaopengbin/geo-downloader&amp;type=date&amp;legend=top-left">
    <img alt="GeoD 在 GitHub 上的 Star 增长曲线" src="https://api.star-history.com/chart?repos=gaopengbin/geo-downloader&amp;type=date&amp;legend=top-left">
  </picture>
</a>

<sub>点击曲线查看不同日期的 Star 数 · <a href="https://github.com/gaopengbin/geo-downloader/blob/star-history-data/.github/star-history/chart.svg">每日快照</a></sub>
