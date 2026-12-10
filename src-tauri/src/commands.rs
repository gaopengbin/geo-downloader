//! Tauri commands 模块

use crate::budget::{self, FormatClass};
use crate::config::{self, TileSource};
use crate::tile::{self, Bounds};
use crate::downloader::TileDownloader;
use crate::merger;
use crate::exporter::{self, ExportFormat};
use crate::streaming_tiff;
use crate::streaming_raster;
use crate::pyramid;
use crate::geotiff_sidecar::{self, SidecarCrs};
use crate::admin::{self, AdminRegion, GeocodeResult};
use crate::history::{DownloadRecord, DownloadStatus, HistoryPage, HistoryStore};
use crate::region_bookmarks::{
    BookmarkBounds, BookmarkPolygon, RegionBookmark, RegionBookmarkStore,
};
use crate::settings::{AppSettings, SettingsManager};
use crate::task::{BatchOptions, BatchSlots, TaskManager, TaskInfo, TaskLog, TaskStatus, PersistedTask, PauseControl};
use crate::tiles3d;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State, WebviewWindow};
use tauri_plugin_fs::FsExt;

const SHAPEFILE_SIDECAR_EXTENSIONS: [&str; 5] = ["shp", "shx", "dbf", "prj", "cpg"];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShapefileSidecarFile {
    path: String,
    name: String,
    extension: String,
}

fn discover_shapefile_sidecars(path: &Path) -> Result<Vec<PathBuf>, String> {
    if !path.is_file()
        || !path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("shp"))
    {
        return Err("请选择有效的 .shp 文件".to_string());
    }
    let parent = path
        .parent()
        .ok_or_else(|| "无法读取 Shapefile 所在目录".to_string())?;
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .ok_or_else(|| "Shapefile 文件名无效".to_string())?;
    let mut sidecars = std::fs::read_dir(parent)
        .map_err(|error| format!("无法读取 Shapefile 所在目录: {error}"))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|candidate| candidate.is_file())
        .filter(|candidate| {
            candidate
                .file_stem()
                .and_then(|value| value.to_str())
                .is_some_and(|candidate_stem| candidate_stem.eq_ignore_ascii_case(stem))
                && candidate
                    .extension()
                    .and_then(|value| value.to_str())
                    .is_some_and(|extension| {
                        SHAPEFILE_SIDECAR_EXTENSIONS
                            .iter()
                            .any(|allowed| extension.eq_ignore_ascii_case(allowed))
                    })
        })
        .collect::<Vec<_>>();
    sidecars.sort_by_key(|candidate| {
        let extension = candidate
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        SHAPEFILE_SIDECAR_EXTENSIONS
            .iter()
            .position(|allowed| extension.eq_ignore_ascii_case(allowed))
            .unwrap_or(usize::MAX)
    });
    Ok(sidecars)
}

#[tauri::command]
pub fn authorize_shapefile_sidecars(
    window: WebviewWindow,
    path: String,
) -> Result<Vec<ShapefileSidecarFile>, String> {
    let selected = PathBuf::from(path);
    let scope = window.fs_scope();
    if !scope.is_allowed(&selected) {
        return Err("请通过文件选择器重新选择 Shapefile".to_string());
    }
    discover_shapefile_sidecars(&selected)?
        .into_iter()
        .map(|sidecar| {
            scope
                .allow_file(&sidecar)
                .map_err(|error| format!("无法授权读取 {}: {error}", sidecar.display()))?;
            let name = sidecar
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or_default()
                .to_string();
            let extension = sidecar
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            Ok(ShapefileSidecarFile {
                path: sidecar.to_string_lossy().to_string(),
                name,
                extension,
            })
        })
        .collect()
}

#[cfg(test)]
mod shapefile_sidecar_tests {
    use super::discover_shapefile_sidecars;

    #[test]
    fn discovers_only_same_basename_sidecars_case_insensitively() {
        let directory = tempfile::tempdir().unwrap();
        let selected = directory.path().join("区域.SHP");
        for name in [
            "区域.SHP",
            "区域.ShX",
            "区域.dbf",
            "区域.PRJ",
            "区域.cpg",
            "区域.txt",
            "其他.prj",
        ] {
            std::fs::write(directory.path().join(name), name.as_bytes()).unwrap();
        }

        let files = discover_shapefile_sidecars(&selected).unwrap();
        let names = files
            .iter()
            .filter_map(|path| path.file_name()?.to_str())
            .collect::<Vec<_>>();

        assert_eq!(names, ["区域.SHP", "区域.ShX", "区域.dbf", "区域.PRJ", "区域.cpg"]);
    }

    #[test]
    fn rejects_non_shapefile_paths() {
        let directory = tempfile::tempdir().unwrap();
        let selected = directory.path().join("区域.geojson");
        std::fs::write(&selected, b"{}").unwrap();
        assert!(discover_shapefile_sidecars(&selected).is_err());
    }
}

async fn history_blocking<T, F>(operation: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&HistoryStore) -> Result<T, String> + Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        let store = HistoryStore::global()?;
        operation(store)
    })
    .await
    .map_err(|error| format!("历史数据库线程异常: {error}"))?
}

async fn region_bookmark_blocking<T, F>(operation: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&RegionBookmarkStore) -> Result<T, String> + Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        let store = RegionBookmarkStore::global()?;
        operation(store)
    })
    .await
    .map_err(|error| format!("范围书签数据库线程异常: {error}"))?
}

async fn remove_history_logs(
    mut paths: Vec<PathBuf>,
    active_paths: HashSet<PathBuf>,
    log_dir: Option<PathBuf>,
) -> Result<usize, String> {
    tokio::task::spawn_blocking(move || {
        for path in &paths {
            if crate::task_log::log_file_variants(path)
                .iter()
                .any(|variant| active_paths.contains(variant))
            {
                return Err(format!(
                    "日志仍被运行中的任务使用，历史记录已保留: {}",
                    path.display()
                ));
            }
        }

        if let Some(log_dir) = log_dir {
            paths.extend(
                crate::task_log::task_log_files(&log_dir)?
                    .into_iter()
                    .filter(|path| {
                        !crate::task_log::log_file_variants(path)
                            .iter()
                            .any(|variant| active_paths.contains(variant))
                    }),
            );
        }
        paths.sort();
        paths.dedup();

        let mut removed = 0;
        let mut errors = Vec::new();
        for path in paths {
            match crate::task_log::remove_log_file_variants(&path) {
                Ok(count) => removed += count,
                Err(error) => errors.push(error),
            }
        }
        if errors.is_empty() {
            Ok(removed)
        } else {
            Err(format!(
                "有 {} 组关联日志删除失败，历史记录已保留，可重试。{}",
                errors.len(),
                errors.into_iter().take(3).collect::<Vec<_>>().join("；")
            ))
        }
    })
    .await
    .map_err(|error| format!("历史日志清理线程异常: {error}"))?
}

async fn persist_history_record(app: &AppHandle, record: DownloadRecord) -> bool {
    match history_blocking(move |store| store.add(&record)).await {
        Ok(()) => { let _ = app.emit("download-history-updated", ()); true }
        Err(error) => { log::error!("下载已结束，但历史记录写入失败: {error}"); false }
    }
}

/// A small durable receipt survives the interval between publishing a raster, writing
/// SQLite history and removing a potentially large recovery directory.
#[derive(Serialize, Deserialize)]
struct FinishedOutput {
    record: DownloadRecord,
    keep_work: bool,
    #[serde(default)]
    file_stamps: Option<Vec<(u64, Option<std::time::SystemTime>)>>,
    #[serde(default)]
    attempt_started: Option<i64>,
}

impl FinishedOutput {
    fn files(record: &DownloadRecord) -> std::io::Result<Option<Vec<(u64, Option<std::time::SystemTime>)>>> {
        let base = Path::new(&record.file_path);
        let format = ExportFormat::from_str(&record.format);
        if matches!(format, ExportFormat::Pbf | ExportFormat::Tiles) {
            // A directory may predate the task and contain unrelated tiles. Only the
            // normal resume path can verify the requested grid; don't discard its work.
            if !base.is_dir() { return Err(std::io::Error::other("瓦片输出目录不存在")); }
            return Ok(None);
        }
        let paths = if record.output_zooms.is_empty() || !format.separate_file_per_zoom() { vec![base.to_owned()] } else {
            record.output_zooms.iter().map(|&z| zoom_level_output_path(base, z)).collect()
        };
        paths.iter().map(|path| {
            let metadata = std::fs::metadata(path)?;
            if !metadata.is_file() || metadata.len() == 0 { return Err(std::io::Error::other("导出成品无效")); }
            Ok((metadata.len(), metadata.modified().ok()))
        }).collect::<std::io::Result<Vec<_>>>().map(Some)
    }

    fn new(record: DownloadRecord, keep_work: bool) -> Result<Self, String> {
        let file_stamps = Self::files(&record).map_err(|e| format!("核验成品失败: {e}"))?;
        Ok(Self { record, keep_work, file_stamps, attempt_started: None })
    }

    fn outputs_still_match(&self) -> bool {
        self.file_stamps.is_some() && Self::files(&self.record).is_ok_and(|actual| actual == self.file_stamps)
    }

    fn path(dir: &Path, id: &str) -> Result<PathBuf, String> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) {
            return Err("无效的任务标识".into());
        }
        Ok(dir.join(format!("{id}.result")))
    }

    fn stage(&self, path: &Path) -> Result<(), String> {
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        crate::fs_util::atomic_write(path, &bytes).map_err(|e| format!("保存导出回执失败: {e}"))
    }

    fn read(path: &Path) -> Result<Option<Self>, String> {
        match std::fs::File::open(path) {
            Ok(file) => serde_json::from_reader(std::io::BufReader::new(file)).map(Some)
                .map_err(|e| format!("读取导出回执失败: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("打开导出回执失败: {e}")),
        }
    }

    fn commit(&self, path: &Path, store: &HistoryStore, cleanup: impl FnOnce()) -> Result<(), String> {
        store.add_finished_once(&self.record)?;
        self.retire(path, cleanup)
    }

    fn retire(&self, path: &Path, cleanup: impl FnOnce()) -> Result<(), String> {
        if !self.keep_work { cleanup(); }
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("清理已入库的导出回执失败: {e}")),
        }
    }
}

fn clean_finished_work(id: &str) {
    crate::task::cleanup_temp_dir(id);
    crate::task::remove_task_file(id);
}

async fn commit_output_history(app: &AppHandle, tm: &TaskManager, id: &str, record: DownloadRecord, keep_work: bool) -> Result<(), String> {
    let started = tm.begin_output_commit(id)?;
    let id = id.to_owned();
    tokio::task::spawn_blocking(move || {
        let path = FinishedOutput::path(&crate::task::tasks_dir(), &id)?;
        let mut record = record;
        if !keep_work { record.id = id.clone(); }
        let mut receipt = FinishedOutput::new(record, keep_work)?;
        receipt.attempt_started = Some(started);
        receipt.stage(&path)?;
        receipt.commit(&path, HistoryStore::global()?, || clean_finished_work(&id))
    }).await.map_err(|e| e.to_string())?
        .map_err(|e| format!("成品已写出，完成记录暂未保存，任务数据已保留: {e}"))?;
    let _ = app.emit("download-history-updated", ());
    Ok(())
}

/// A failed database write can be retried without downloading or encoding the output again.
/// The caller owns the per-task operation guard, so a new attempt cannot start mid-replay.
fn recover_output(id: &str) -> Result<Option<FinishedOutput>, String> {
    let path = FinishedOutput::path(&crate::task::tasks_dir(), id)?;
    let Some(receipt) = FinishedOutput::read(&path)? else { return Ok(None) };
    if !receipt.outputs_still_match() { return Ok(None); }
    let state = if receipt.keep_work { "completed_with_gaps" } else { "completed" };
    HistoryStore::global()?.record_recovered_output(&receipt.record, id, receipt.attempt_started, state)?;
    receipt.retire(&path, || clean_finished_work(id))?;
    Ok(Some(receipt))
}

fn discard_output_receipt(id: &str) -> Result<(), String> {
    let path = FinishedOutput::path(&crate::task::tasks_dir(), id)?;
    let Some(receipt) = FinishedOutput::read(&path)? else { return Ok(()) };
    if receipt.outputs_still_match() {
        // Deleting a task does not delete its history. A temporary database error
        // leaves the verified output receipt available for the next startup.
        if let Err(error) = recover_output(id) { log::warn!("保留待补记的导出历史: {error}"); }
    } else {
        std::fs::remove_file(path).map_err(|e| format!("删除任务回执失败: {e}"))?;
    }
    Ok(())
}

async fn finish_interrupted_output(app: &AppHandle, manager: &TaskManager, id: &str) -> Result<Option<u32>, String> {
    let key = id.to_owned();
    let receipt = tokio::task::spawn_blocking(move || recover_output(&key)).await.map_err(|e| e.to_string())??;
    let Some(receipt) = receipt else { return Ok(None) };
    let _ = app.emit("download-history-updated", ());
    if receipt.keep_work { return Ok(None); }
    manager.remove_finished(id);
    let _ = app.emit("task-list-updated", ());
    Ok(Some(receipt.record.tile_count))
}

/// 下载请求
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadRequest {
    pub bounds: Bounds,
    pub zoom: u8,
    /// 多级别下载的最大缩放级别（None 时退化为单级 = zoom）
    /// 当 zoom_max > zoom 时，按 zoom..=zoom_max 逐级下载，输出到 <save_path 父目录>/z<N>/<文件名>
    #[serde(default)]
    pub zoom_max: Option<u8>,
    /// 任意级别多选：当为 Some 且非空时，覆盖 zoom..=zoom_max 区段，按指定离散级别集合逐级下载
    #[serde(default)]
    pub zoom_levels: Option<Vec<u8>>,
    pub source: String,
    pub format: String,
    #[serde(default)]
    pub proxy: Option<String>,
    #[serde(default)]
    pub crop_to_shape: bool,
    /// 多边形列表（支持 MultiPolygon：多个不连续的面）
    #[serde(default)]
    pub polygon: Option<Vec<Vec<PolygonCoord>>>,
    #[serde(default)]
    pub tianditu_token: Option<String>,
    /// 保存路径 (如果提供，直接保存到文件)
    #[serde(default)]
    pub save_path: Option<String>,
    /// 并发数 (10-100, 默认30)
    #[serde(default = "default_concurrency")]
    pub concurrency: usize,
    /// TIFF 压缩方式: "none", "lzw", "deflate", "jpeg75"（默认 "lzw"）
    #[serde(default = "default_compression")]
    pub compression: String,
    /// 导出 GeoTIFF 后是否构建内置金字塔（Overview Layers）
    #[serde(default)]
    pub build_pyramid: bool,
    /// Generate .tfw and .prj files beside a successful GeoTIFF export.
    #[serde(default)]
    pub generate_sidecars: bool,
    /// 叠加图层 ID 列表（按顺序自下而上叠在主源之上，如天地图注记）。
    /// 仅对栅格输出有效（geotiff/png/jpeg/tiles/mbtiles）；为空或 None 时禁用。
    /// 叠加图层若 max_zoom 不足，将在不支持的级别静默跳过该图层。
    #[serde(default)]
    pub overlay_sources: Option<Vec<String>>,
}

fn default_concurrency() -> usize {
    30
}

// Run before registering, resuming or exporting a task, including its overlays.
fn validate_offline_sources(request: &DownloadRequest, source: &TileSource) -> Result<(), String> {
    let sources = get_tile_sources(request.tianditu_token.clone());
    validate_offline_sources_in(request, source, &sources)
}

fn validate_offline_sources_in(request: &DownloadRequest, source: &TileSource, sources: &HashMap<String, TileSource>) -> Result<(), String> {
    crate::tile_policy::ensure_offline_allowed(&source.url)?;
    if source.id.starts_with("earth_keyhole_") {
        let b=&request.bounds;let mut zooms=vec![request.zoom];zooms.extend(request.zoom_levels.iter().flatten().copied());if let Some(z)=request.zoom_max{zooms.push(z);}
        crate::earth_history::keyhole::validate_request(&source.id,[b.west,b.south,b.east,b.north],&zooms)?;
        if matches!(ExportFormat::from_str(&request.format),ExportFormat::Jpeg){return Err("EARTH_UNSUPPORTED: use GeoTIFF or PNG to preserve coverage".into());}
    }
    if let Some(id) = source.id.strip_prefix("earth_history_") {
        let plan = crate::earth_history::planner::Plan::load(id)?;
        let b = &request.bounds;
        if b.west < plan.bounds[0]-1e-8 || b.south < plan.bounds[1]-1e-8 || b.east > plan.bounds[2]+1e-8 || b.north > plan.bounds[3]+1e-8 {
            return Err("EARTH_PLAN: region changed; query dates for the new region first".into());
        }
        if request.zoom > plan.output_zoom || request.zoom_max.is_some_and(|z|z>plan.output_zoom)
            || request.zoom_levels.iter().flatten().any(|&z|z>plan.output_zoom) { return Err("EARTH_PLAN: detail exceeds the frozen plan".into()); }
        if matches!(ExportFormat::from_str(&request.format),ExportFormat::Jpeg) { return Err("EARTH_UNSUPPORTED: use GeoTIFF or PNG to preserve the coverage mask".into()); }
    }
    crate::historical_sources::validate_zoom(&source.url, request.zoom)?;
    if let Some(zoom) = request.zoom_max { crate::historical_sources::validate_zoom(&source.url, zoom)?; }
    for zoom in request.zoom_levels.iter().flatten() { crate::historical_sources::validate_zoom(&source.url, *zoom)?; }
    for id in request.overlay_sources.iter().flatten() {
        if let Some(overlay) = sources.get(id) {
            crate::tile_policy::ensure_offline_allowed(&overlay.url)?;
        }
    }
    Ok(())
}

fn default_compression() -> String {
    "lzw".to_string()
}

fn write_sidecars_for_grid(
    save_path: &Path,
    bounds: &tile::TileBounds,
    cols: u32,
    rows: u32,
) -> Result<(PathBuf, PathBuf), String> {
    let width = cols
        .checked_mul(config::TILE_SIZE)
        .ok_or_else(|| "GeoTIFF 宽度超出辅助文件支持范围".to_string())?;
    let height = rows
        .checked_mul(config::TILE_SIZE)
        .ok_or_else(|| "GeoTIFF 高度超出辅助文件支持范围".to_string())?;
    geotiff_sidecar::write_geotiff_sidecars(save_path, bounds, width, height, SidecarCrs::WebMercator)
}

/// 多边形坐标
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolygonCoord {
    pub lat: f64,
    pub lng: f64,
}

/// 下载估算结果
#[derive(Debug, Clone, Serialize)]
pub struct EstimateResult {
    pub tile_count: u32,
    pub cols: u32,
    pub rows: u32,
    /// 兼容字段：等同于 tile_download_mb（瓦片下载流量）
    pub estimated_size_mb: f64,
    pub allowed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// 内存预算检查结果（前端可据此展示提示）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget_check: Option<budget::BudgetCheckResult>,
    /// GeoTIFF 未压缩原始大小（MB）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_size_mb: Option<f64>,
    /// 大小说明（如压缩效率提示）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_note: Option<String>,
    /// 瓦片下载流量（MB）—— 来自图源的字节量
    pub tile_download_mb: f64,
    /// 输出文件大小（MB）—— 综合压缩/裁剪/金字塔后的最终文件大小
    pub estimated_output_mb: f64,
}

/// 图源类型分类（用于估算）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceKind {
    Satellite,
    Vector,
    Label,
    Dem,
}

fn classify_source(source_id: &str) -> SourceKind {
    let id = source_id.to_lowercase();
    if id.starts_with("dem_") || id.contains("terrarium") || id.contains("terrain_rgb") {
        SourceKind::Dem
    } else if id.contains("label") || id.contains("annotation") || id.ends_with("_cva") || id.ends_with("_cia") {
        SourceKind::Label
    } else if id.contains("satellite") || id.contains("imagery") || id.contains("img") || id.ends_with("_arc") {
        SourceKind::Satellite
    } else {
        SourceKind::Vector
    }
}

/// 单瓦片平均字节大小估算（KB），按图源类型 × 缩放级别分档
fn avg_tile_size_kb(kind: SourceKind, zoom: u8) -> f64 {
    match kind {
        SourceKind::Satellite => {
            if zoom < 8 { 6.0 }
            else if zoom < 12 { 14.0 }
            else if zoom < 15 { 22.0 }
            else if zoom < 18 { 38.0 }
            else { 55.0 }
        }
        SourceKind::Vector => {
            if zoom < 10 { 3.0 }
            else if zoom < 14 { 6.0 }
            else { 9.0 }
        }
        SourceKind::Label => {
            if zoom < 10 { 2.0 }
            else if zoom < 14 { 3.5 }
            else { 5.0 }
        }
        SourceKind::Dem => 28.0,
    }
}

/// GeoTIFF 压缩比（输出大小 / 未压缩 raw 大小）
fn compression_ratio(kind: SourceKind, compression: &str) -> f64 {
    let comp = compression.to_lowercase();
    match (kind, comp.as_str()) {
        (_, "none") => 1.00,
        (_, "jpeg75") => 0.20,
        (SourceKind::Satellite, "lzw") => 0.95,
        (SourceKind::Satellite, "deflate") => 0.85,
        (SourceKind::Vector, "lzw") => 0.25,
        (SourceKind::Vector, "deflate") => 0.20,
        (SourceKind::Label, "lzw") => 0.18,
        (SourceKind::Label, "deflate") => 0.15,
        (SourceKind::Dem, "lzw") => 0.85,
        (SourceKind::Dem, "deflate") => 0.75,
        // 未知压缩按 lzw 处理
        (kind, _) => compression_ratio(kind, "lzw"),
    }
}


/// 将 CustomTileSource 转换为 TileSource
fn custom_to_tile_source(cs: &crate::settings::CustomTileSource, attribution: &str) -> TileSource {
    let subdomains: Vec<String> = if cs.subdomains.is_empty() {
        vec![]
    } else {
        cs.subdomains.split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    };
    let url = if cs.scheme.eq_ignore_ascii_case("tms") {
        cs.url.replace("{y}", "{-y}")
    } else {
        cs.url.clone()
    };
    TileSource {
        cache_namespace: None,
        headers: cs.headers.clone(),
        id: cs.id.clone(),
        name: cs.name.clone(),
        url,
        subdomains,
        max_zoom: cs.max_zoom,
        attribution: attribution.to_string(),
    }.with_content_cache()
}

/// 获取瓦片图源列表（内置 + 覆盖 + 自定义）
#[cfg(test)]
mod source_headers_tests {
    #[test]
    fn edited_source_changes_preview_and_download_cache_together() {
        let mut source: crate::settings::CustomTileSource = serde_json::from_str(
            r#"{"id":"local","name":"test","url":"https://a.example.test/{z}/{x}/{y}","subdomains":"a,b"}"#).unwrap();
        let old = super::custom_to_tile_source(&source, "");
        source.url = "https://b.example.test/{z}/{x}/{y}".into();
        let current = super::custom_to_tile_source(&source, "");
        let native = current.cache_key();
        assert_ne!(old.cache_key(),native);
        let preview = serde_json::to_value(&current).unwrap();
        assert_eq!(preview["cache_namespace"].as_str(),Some(native.as_str()));
        source.subdomains = "c,d".into();
        assert_ne!(native,super::custom_to_tile_source(&source,"").cache_key());
        let builtin = &crate::config::get_tile_sources(None)["google_satellite"];
        assert_eq!(builtin.cache_key(),builtin.id);
    }
    #[test]
    fn custom_and_override_headers_reach_tile_source() {
        let source: crate::settings::CustomTileSource = serde_json::from_str(
            r#"{"id":"custom_test","name":"test","url":"https://example.test/{z}/{x}/{y}.png","scheme":"tms","headers":{"authorization":"Bearer test-only"}}"#).unwrap();
        for attribution in ["自定义图源", "Built-in attribution"] {
            let converted = super::custom_to_tile_source(&source,attribution);
            assert_eq!(converted.headers["authorization"],"Bearer test-only");
            assert!(converted.url.contains("{-y}"));
            assert_eq!(converted.attribution,attribution);
            assert!(!format!("{converted:?}").contains("test-only"));
        }
    }
}

/// 获取瓦片图源列表（内置 + 覆盖 + 自定义）
#[tauri::command]
pub fn get_tile_sources(tianditu_token: Option<String>) -> HashMap<String, TileSource> {
    let mut sources = config::get_tile_sources(tianditu_token.as_deref());
    
    if let Ok(manager) = SettingsManager::new() {
        if let Ok(settings) = manager.get() {
            // 应用内置图源覆盖配置
            for ovr in &settings.source_overrides {
                let attr = sources.get(&ovr.id)
                    .map(|s| s.attribution.clone())
                    .unwrap_or_default();
                let mut source = custom_to_tile_source(ovr, &attr);
                if sources.get(&ovr.id).is_some_and(|builtin| builtin.url == source.url &&
                    builtin.subdomains == source.subdomains && builtin.headers == source.headers) {
                    source.cache_namespace = None;
                }
                sources.insert(ovr.id.clone(), source);
            }
            
            // 合并自定义图源
            for cs in &settings.custom_sources {
                sources.insert(cs.id.clone(), custom_to_tile_source(cs, "自定义图源"));
            }
        }
    }
    
    sources.extend(crate::geovis::available_sources());
    sources.extend(crate::earth_history::planner::active_sources());
    sources.extend(crate::earth_history::keyhole::active_sources());
    sources
}

#[cfg(test)]
mod geovis_live_acceptance_tests {
    /// Exercises the same catalogue command used by the main workspace, without UI input.
    #[test]
    #[ignore = "requires locally stored, user-authorized Geovis credentials and a completed access probe"]
    fn main_source_list_includes_authorized_history_versions() {
        let token = crate::geovis::get_token()
            .expect("credential store must be readable")
            .expect("Geovis credential must be configured");
        let sources = super::get_tile_sources(None);
        let mut verified = Vec::new();
        for id in ["geovis_2021", "geovis_2022", "geovis_2025"] {
            let source = sources.get(id).expect("authorized source missing from main catalogue");
            assert_eq!(source.id, id);
            assert!(crate::geovis::is_geovis_url(&source.url));
            assert!(!source.url.contains("token="));
            verified.push(source);
        }
        assert!(!sources.contains_key("geovis_city_history"));
        let evidence = serde_json::to_string_pretty(&serde_json::json!({
            "checkedAt": chrono::Utc::now().to_rfc3339(),
            "command": "get_tile_sources",
            "uiInputUsed": false,
            "sources": verified,
            "cityHistoryRasterRegistered": false
        })).expect("source evidence must serialize");
        assert!(!evidence.contains(&token), "public source records must exclude credentials");
        let output = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent().unwrap()
            .join("artifacts/research/geovis-authorized-20261026/main-source-list.json");
        std::fs::create_dir_all(output.parent().unwrap()).unwrap();
        std::fs::write(output, evidence).unwrap();
    }
}

/// 获取内置图源原始默认配置（用于前端重置）
#[tauri::command]
pub fn get_builtin_sources(tianditu_token: Option<String>) -> HashMap<String, TileSource> {
    config::get_tile_sources(tianditu_token.as_deref())
}

/// 从一条实际瓦片请求 URL 推导模板并验证样例响应
#[tauri::command]
pub async fn analyze_tile_source_url(
    raw_url: String,
    proxy: Option<String>,
    headers: Option<crate::source_headers::SourceHeaders>,
) -> Result<crate::source_analyzer::SourceUrlAnalysis, String> {
    crate::source_analyzer::analyze_with_headers(&raw_url, proxy.as_deref(), &headers.unwrap_or_default()).await
}

/// Resolve credentials and URL from the saved source; the WebView sends only its ID.
#[tauri::command]
pub async fn source_preview_tile(source_key: String, z: u8, x: u32, y: u32) -> Result<String, String> {
    let tile = source_preview_payload(source_key, z, x, y).await?;
    Ok(format!("data:{};base64,{}", tile.content_type, base64::engine::general_purpose::STANDARD.encode(tile.bytes)))
}

pub async fn source_preview_payload(source_key: String, z: u8, x: u32, y: u32) -> Result<StoredTile, String> {
    let settings = SettingsManager::new()?.get()?;
    let source = get_tile_sources(settings.tianditu_token.clone()).remove(&source_key)
        .ok_or_else(|| "图源不存在，请重新选择".to_string())?;
    if z > 22 || x as u64 >= (1_u64 << z) || y as u64 >= (1_u64 << z) {
        return Err("瓦片坐标无效".into());
    }
    let proxy = settings.proxy_enabled.then_some(settings.proxy_url.as_str());
    let downloader = TileDownloader::new_preview(source, proxy)?;
    downloader.preview_tile_payload(&crate::tile::TileCoord { z, x, y }).await
}

/// 获取系统内存信息
#[tauri::command]
pub fn get_system_memory() -> Option<budget::SystemMemoryInfo> {
    budget::get_system_memory()
}

/// 估算下载大小
#[tauri::command]
pub fn estimate_download(
    bounds: Bounds,
    zoom: u8,
    zoom_max: Option<u8>,
    format: Option<String>,
    crop_to_shape: Option<bool>,
    zoom_levels: Option<Vec<u8>>,
    source_id: Option<String>,
    build_pyramid: Option<bool>,
    compression: Option<String>,
    polygon: Option<Vec<Vec<PolygonCoord>>>,
) -> EstimateResult {
    let settings = SettingsManager::new().and_then(|m| m.get()).unwrap_or_default();
    estimate_download_with_settings(
        bounds, zoom, zoom_max, format, crop_to_shape, zoom_levels, source_id,
        build_pyramid, compression, polygon.as_deref(), &settings,
    )
}

fn estimate_download_with_settings(
    bounds: Bounds,
    zoom: u8,
    zoom_max: Option<u8>,
    format: Option<String>,
    crop_to_shape: Option<bool>,
    zoom_levels: Option<Vec<u8>>,
    source_id: Option<String>,
    build_pyramid: Option<bool>,
    compression: Option<String>,
    polygon: Option<&[Vec<PolygonCoord>]>,
    settings: &AppSettings,
) -> EstimateResult {
    let z_min = zoom;
    let z_max = zoom_max.unwrap_or(zoom).max(zoom);
    // 优先使用离散级别集合
    let levels: Vec<u8> = if let Some(ls) = zoom_levels.as_ref().filter(|l| !l.is_empty()) {
        let mut v: Vec<u8> = ls.iter().copied().filter(|z| (1..=22).contains(z)).collect();
        v.sort_unstable();
        v.dedup();
        if v.is_empty() { (z_min..=z_max).collect() } else { v }
    } else {
        (z_min..=z_max).collect()
    };
    let multi_zoom = levels.len() > 1;
    let level_max = *levels.iter().max().unwrap_or(&z_max);
    let level_min = *levels.iter().min().unwrap_or(&z_min);

    // 当前最大级的矩阵作为预算/警告基准
    let (_x_min, _y_min, _x_max, _y_max, cols, rows) = tile::get_tile_matrix_size(&bounds, level_max);

    // 图源分类（用于 LUT）
    let kind = source_id.as_deref()
        .map(classify_source)
        .unwrap_or(SourceKind::Satellite);

    // 跨级总瓦片数（按指定级别求和）+ 按级别加权的下载流量
    let fmt = format.as_deref().unwrap_or("geotiff");
    let has_crop = crop_to_shape.unwrap_or(false);
    let format_class_export = ExportFormat::from_str(fmt);
    let mut grid_tiles: u64 = 0;
    let mut tile_count: u32 = 0;
    let mut tile_download_mb: f64 = 0.0;
    for z in &levels {
        grid_tiles += u64::from(tile::estimate_tile_count(&bounds, *z));
        let n = crop_coverage(bounds, *z, has_crop, &format_class_export, polygon).count();
        tile_count = tile_count.saturating_add(n);
        tile_download_mb += (n as f64 * avg_tile_size_kb(kind, *z)) / 1024.0;
    }
    // 兼容老前端：estimated_size_mb 等同于 tile_download_mb
    let estimated_size_mb = tile_download_mb;

    let large_download_warning_tiles = settings.tile_count_warning;

    let is_geotiff = format_class_export == ExportFormat::GeoTiff;
    let is_tile_pack = matches!(
        format_class_export,
        ExportFormat::Mbtiles | ExportFormat::Tiles | ExportFormat::Gpkg | ExportFormat::Pbf
    );
    let pyramid_on = build_pyramid.unwrap_or(false);
    let comp = compression.as_deref().unwrap_or("lzw");

    // 输出文件大小估算
    // - GeoTIFF：raw_rgb × pyramid_mul × comp_mul（裁剪走 RGBA 4 通道）
    // - 单图栅格 (png/jpeg)：未压缩 raster 大小 × ~0.4（PNG/JPEG 压缩）
    // - mbtiles/tiles：≈ tile_download_mb（直接打包瓦片）
    let pyramid_mul = if pyramid_on { 1.33 } else { 1.0 };
    let comp_mul = compression_ratio(kind, comp);
    let channels = if has_crop { 4.0 } else { 3.0 };
    let raster_tiles = if format_class_export == ExportFormat::Tiles { u64::from(tile_count) } else { grid_tiles };
    let raw_rgb_mb = raster_tiles as f64 * 256.0 * 256.0 * channels / (1024.0 * 1024.0);

    let estimated_output_mb: f64 = if is_geotiff {
        raw_rgb_mb * pyramid_mul * comp_mul
    } else if format_class_export == ExportFormat::Tiles && has_crop {
        // Cropped tile directories encode PNG instead of copying original JPEG bytes.
        raw_rgb_mb * 0.4
    } else if is_tile_pack {
        tile_download_mb
    } else {
        // png/jpeg 单图：按 RGB 未压缩 × 0.4 简单估算
        raw_rgb_mb * 0.4
    };

    // GeoTIFF raw_size_mb（仅当 GeoTIFF 时填充）
    let raw_size_mb_opt = if is_geotiff { Some(raw_rgb_mb * pyramid_mul) } else { None };

    // 大小说明
    let mut notes: Vec<String> = Vec::new();
    if is_geotiff {
        match kind {
            SourceKind::Satellite => {
                if comp != "none" {
                    notes.push("压缩体积为粗估，导出时按已写入的瓦片行更新估算".to_string());
                }
            }
            SourceKind::Vector | SourceKind::Label => {
                notes.push("矢量/标签地图压缩效率高（可达 1/5~1/8）".to_string());
            }
            SourceKind::Dem => {
                notes.push("DEM 数据压缩效率中等".to_string());
            }
        }
        if pyramid_on {
            notes.push("已计入金字塔附加 ~33% 体积".to_string());
        }
        if has_crop {
            notes.push(if comp == "jpeg75" { "裁剪范围以无损有效区掩膜保存" } else { "裁剪输出含 alpha 通道（RGBA）" }.to_string());
        }
    }
    if format_class_export == ExportFormat::Tiles && has_crop {
        notes.push("边界裁剪将输出透明 PNG 瓦片，保留原瓦片尺寸及 z/x/y 编号；体积可能大于原始 JPG".to_string());
    }
    if multi_zoom {
        notes.push(format!("将生成 {} 个文件（z{}~z{}），按子目录分级保存", levels.len(), level_min, level_max));
    }
    let size_note = if notes.is_empty() { None } else { Some(notes.join("；")) };

    // 自定义阈值仅作预警；0 表示不限，不是下载上限。
    let warning = if large_download_warning_tiles > 0 && u64::from(tile_count) > large_download_warning_tiles {
        Some(format!(
            "瓦片数量较多（{} 个瓦片{}），下载和导出可能耗时较长。仅作提示，仍可继续下载。",
            tile_count,
            if multi_zoom { format!("，跨 z{}~z{} 共 {} 级", level_min, level_max, levels.len()) } else { String::new() },
        ))
    } else {
        None
    };

    // GeoTIFF 一律走流式路径（含裁剪），内存占用极低
    let format_class = if is_geotiff {
        FormatClass::StreamingTiff
    } else if is_tile_pack {
        FormatClass::TileByTile
    } else {
        FormatClass::RasterImage
    };

    let bc = budget::check_budget(cols, rows, format_class, has_crop, settings.memory_budget_mb);
    let budget_check = Some(bc);

    // 预算仅用于预警，不决定任务是否允许下载。
    EstimateResult {
        tile_count,
        cols,
        rows,
        estimated_size_mb,
        allowed: true,
        warning,
        budget_check,
        raw_size_mb: raw_size_mb_opt,
        size_note,
        tile_download_mb,
        estimated_output_mb,
    }
}

fn uses_measured_tiff_space(format: &str, compression: &str) -> bool {
    ExportFormat::from_str(format) == ExportFormat::GeoTiff
        && matches!(compression, "lzw" | "deflate" | "jpeg75")
}

fn ensure_download_disk_space(
    request: &DownloadRequest,
    save_path: &str,
    work_dir: Option<&Path>,
) -> Result<(), String> {
    let check_path = work_dir.unwrap_or_else(|| Path::new(save_path));
    check_download_disk_space(request, check_path, crate::fs_util::available_space_for_path(check_path)?)
}

fn check_download_disk_space(request: &DownloadRequest, check_path: &Path, available: u64) -> Result<(), String> {
    if uses_measured_tiff_space(&request.format, &request.compression) {
        // The compressed size is unknown until image data has been encoded.
        // Both tile acquisition and the TIFF writer monitor their actual volumes.
        return crate::fs_util::check_write_space(available, 0);
    }
    let settings = SettingsManager::new().and_then(|m| m.get()).unwrap_or_default();
    let estimate = estimate_download_with_settings(
        request.bounds,
        request.zoom,
        request.zoom_max,
        Some(request.format.clone()),
        Some(request.crop_to_shape),
        request.zoom_levels.clone(),
        Some(request.source.clone()),
        Some(request.build_pyramid),
        Some(request.compression.clone()),
        request.polygon.as_deref(), &settings,
    );
    let is_raw = matches!(
        ExportFormat::from_str(&request.format),
        ExportFormat::Tiles | ExportFormat::Pbf
    );
    let peak_mb = if is_raw {
        estimate.estimated_output_mb
    } else {
        estimate.tile_download_mb + estimate.estimated_output_mb
    };
    let required = (peak_mb * 1.15 * 1024.0 * 1024.0).ceil() as u64
        + crate::fs_util::MIN_FREE_SPACE_BYTES;
    if available < required {
        return Err(format!(
            "磁盘空间不足：预计任务峰值占用约 {:.1} GB，含预留需 {:.1} GB，{} 当前可用 {:.1} GB。请更换保存目录或释放空间后重试。",
            peak_mb / 1024.0,
            required as f64 / 1_073_741_824.0,
            check_path.display(),
            available as f64 / 1024.0 / 1024.0 / 1024.0
        ));
    }
    Ok(())
}

/// 创建下载任务的返回值
#[derive(Debug, Clone, Serialize)]
pub struct CreateTaskResult {
    pub task_id: String,
    pub tile_count: u32,
}

fn request_levels(request: &DownloadRequest) -> Vec<u8> {
    let mut levels: Vec<_> = request.zoom_levels.iter().flatten().copied().filter(|z| (1..=22).contains(z)).collect();
    levels.sort_unstable();
    levels.dedup();
    if levels.is_empty() { levels.extend(request.zoom..=request.zoom_max.unwrap_or(request.zoom).max(request.zoom)); }
    levels
}

fn request_coverage(request: &DownloadRequest, zoom: u8) -> crate::tile_coverage::TileCoverage {
    crop_coverage(request.bounds, zoom, request.crop_to_shape, &ExportFormat::from_str(&request.format), request.polygon.as_deref())
}

fn crop_coverage(bounds: Bounds, zoom: u8, crop: bool, format: &ExportFormat, rings: Option<&[Vec<PolygonCoord>]>) -> crate::tile_coverage::TileCoverage {
    let clipped = crop && matches!(format, ExportFormat::GeoTiff | ExportFormat::Png | ExportFormat::Tiles);
    crate::tile_coverage::TileCoverage::new(bounds, zoom, if clipped { rings } else { None }, *format == ExportFormat::Tiles)
}

fn requested_tile_count(request: &DownloadRequest) -> u32 {
    request_levels(request).iter().map(|z| request_coverage(request, *z).count()).fold(0, u32::saturating_add)
}

/// 创建下载任务（非阻塞，立即返回 task_id）
#[tauri::command]
pub async fn create_download_task(
    app: AppHandle,
    task_manager: State<'_, Arc<TaskManager>>,
    request: DownloadRequest,
    task_name: String,
    source_name: String,
    batch: Option<BatchOptions>,
) -> Result<CreateTaskResult, String> {
    let work = crate::update_download::begin_work()?;
    let save_path = request.save_path.clone()
        .ok_or_else(|| "未指定保存路径".to_string())?;
    
    if request.compression == "jpeg75" && crate::dem::is_dem_source(&request.source) {
        return Err("高程 GeoTIFF 需要无损压缩，请选择 LZW 或 Deflate".into());
    }

    // 获取图源配置（包含覆盖 + 自定义图源）
    let sources = get_tile_sources(request.tianditu_token.clone());
    let source = sources.get(&request.source).cloned().or_else(|| {
        if crate::earth_history::is_source(&request.source) { crate::earth_history::source(&request.source).ok() } else { None }
    }).ok_or_else(|| format!("未知图源或历史计划不可用: {}", request.source))?;
    validate_offline_sources(&request, &source)?;
    
    let tile_count = requested_tile_count(&request);

    // 生成任务 ID
    let task_id = uuid::Uuid::new_v4().to_string();
    let work_dir = crate::task::task_work_dir(&task_id, &request);
    ensure_download_disk_space(&request, &save_path, work_dir.as_deref())?;
    
    // 持久化任务（用于断点续传）
    let slots = task_manager.slots_for_batch(batch.as_ref())?;
    let persisted = PersistedTask {
        batch,
        task_id: task_id.clone(),
        task_name: task_name.clone(),
        source_name: source_name.clone(),
        request: request.clone(),
        tile_count,
        created_at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        work_dir: work_dir
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned()),
    };
    crate::task::save_task_file(&persisted)?;
    
    // 注册任务
    let (cancel_token, pause_control, worker) = task_manager.create_worker(
        task_id.clone(),
        task_name.clone(),
        request.source.clone(),
        source_name.clone(),
        request.zoom,
        request.format.clone(),
        save_path.clone(),
        tile_count,
    );
    
    // spawn 后台任务
    let tm = Arc::clone(&task_manager);
    let tid = task_id.clone();
    // 保留用于失败时记录历史
    let req_source = request.source.clone();
    let req_zoom = request.zoom;
    let req_format = request.format.clone();
    
    tokio::spawn(async move {
        let _work = work;
        let _worker = worker;
        let result = execute_download_task(
            &app, &tm, &tid, &cancel_token, &pause_control,
            request, source, save_path.clone(), work_dir, slots,
            tile_count, &task_name, &source_name,
        ).await;

        // 原始瓦片完成的级别已写入目标目录，取消时保留这些最终文件。
        let is_raw_fmt = matches!(
            ExportFormat::from_str(&req_format),
            ExportFormat::Tiles | ExportFormat::Pbf
        );

        match result {
            Ok(_) => {},
            Err(e) => {
                let failed = tm.try_fail_task(&tid, e.clone());
                if cancel_token.is_cancelled() {
                    task_log(&app, &tm, &tid, "WARN", "任务已取消");
                    if is_raw_fmt {
                        task_log(&app, &tm, &tid, "INFO", "已下载的瓦片保留在目标目录，可重新提交任务续传");
                    }
                    crate::task::cleanup_temp_dir(&tid);
                    crate::task::remove_task_file(&tid);
                    tm.mark_cancelled(&tid);
                    let _ = app.emit(&format!("task-progress-{}", tid), TaskProgressPayload {
                        task_id: tid,
                        status: "cancelled".to_string(),
                        progress: 0.0,
                        completed: 0,
                        total: tile_count,
                        message: Some("已取消".to_string()),
                    });
                } else if failed {
                    let recoverable_message = format!("任务失败: {}。任务数据已保留，可稍后恢复", e);
                    task_log(&app, &tm, &tid, "ERROR", &recoverable_message);
                    // 失败也记录到历史（failed_count=0 因为是整体失败而非逐瓦片失败）
                    let log_metadata = tm.get_log_metadata(&tid).unwrap_or_default();
                    let mut record = DownloadRecord::new(
                        task_name.to_string(),
                        req_source.clone(),
                        source_name.to_string(),
                        req_zoom,
                        req_format.clone(),
                        save_path.clone(),
                        0,
                        tile_count,
                        0,
                        DownloadStatus::Failed,
                    ).with_log_metadata(&log_metadata);
                    record.error = Some(e);
                    persist_history_record(&app, record).await;
                    let _ = app.emit(&format!("task-progress-{}", tid), TaskProgressPayload {
                        task_id: tid,
                        status: "failed".to_string(),
                        progress: 0.0,
                        completed: 0,
                        total: tile_count,
                        message: Some(recoverable_message),
                    });
                }
            }
        }
    });
    
    Ok(CreateTaskResult { task_id, tile_count })
}

/// 任务进度事件负载
#[derive(Debug, Clone, Serialize)]
pub struct TaskProgressPayload {
    pub task_id: String,
    pub status: String,
    pub progress: f64,
    pub completed: u32,
    pub total: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// 任务日志辅助函数：追加日志 + emit 事件到前端
fn task_log(app: &AppHandle, tm: &Arc<TaskManager>, task_id: &str, level: &str, msg: &str) {
    if let Some(log) = tm.append_log(task_id, level, msg) {
        let _ = app.emit(&format!("task-log-{}", task_id), &log);
    }
}

/// 单级别下载结果（execute_zoom_level 返回值）
struct ZoomLevelResult {
    file_size: u64,
    actual_count: u32,
    /// 真实下载失败数，不包含图源明确返回的无数据瓦片。
    failed_count: u32,
    no_data: u32,
    pyramid_built: bool,
    /// 有数据的瓦片数（网络下载成功 + 缓存命中），不含 no_data。
    /// 这样设计是为了让"全 404 区域"也能被 `min_export_success_ratio` 阈值拦截，
    /// 避免生成大片留白的 GeoTIFF。
    success_count: u32,
    /// 该级别是否已导出（Issue #31）：成功率 < 阈值时跳过导出停留为 Paused
    exported: bool,
}

fn real_failure_count(missing_count: u32, no_data_count: u32) -> u32 {
    missing_count.saturating_sub(no_data_count)
}

fn tiff_progress(
    app: &AppHandle, tm: &Arc<TaskManager>, task_id: &str, range: std::ops::Range<f64>,
    completed: u32, failed: u32, total_tiles: u32,
) -> streaming_tiff::StripWriteOptions {
    let app = app.clone();
    let tm = Arc::clone(tm);
    let id = task_id.to_owned();
    let event = format!("task-progress-{id}");
    let start = std::time::Instant::now();
    let mut reporter = crate::overlay::TileStageReporter::new(range.start, range.end, "GeoTIFF 瓦片行");
    streaming_tiff::StripWriteOptions::reporting(Box::new(move |rows, total, bytes, times| {
        let Some(update) = reporter.update(rows as usize, total as usize) else { return };
        let written_mb = bytes as f64 / 1_048_576.0;
        let mut message = format!("{}，已写 {:.1} MB，耗时 {}s", update.message, written_mb, start.elapsed().as_secs());
        if rows < total {
            let projected_mb = written_mb * f64::from(total) / f64::from(rows);
            message.push_str(&format!("，按已写行估计主图 {:.1} MB", projected_mb));
        }
        if update.log { task_log(&app, &tm, &id, "INFO", &message); }
        if rows == total {
            task_log(&app, &tm, &id, "INFO", &format!(
                "GeoTIFF 各阶段累计耗时：读取解码 {:.2}s，拼接裁剪 {:.2}s，编码 {:.2}s，条带写入 {:.2}s（写入与处理可并行）",
                times.read_decode.as_secs_f64(), times.assemble_crop.as_secs_f64(),
                times.encode.as_secs_f64(), times.write.as_secs_f64(),
            ));
        }
        tm.update_progress(&id, TaskStatus::Exporting, update.percent, completed, failed, Some(message.clone()));
        let _ = app.emit(&event, TaskProgressPayload {
            task_id: id.clone(), status: "exporting".into(), progress: update.percent,
            completed, total: total_tiles, message: Some(message),
        });
    }))
}

/// 执行单个 zoom 级别的下载（核心逻辑，被 execute_download_task 循环调用）
async fn execute_zoom_level(
    app: &AppHandle,
    tm: &Arc<TaskManager>,
    task_id: &str,
    cancel_token: &tokio_util::sync::CancellationToken,
    pause_control: &PauseControl,
    request: &DownloadRequest,
    source: TileSource,
    overlay_list: &[TileSource],
    current_zoom: u8,
    save_path: String,
    temp_dir: std::path::PathBuf,
    progress_offset: f64,
    progress_span: f64,
    completed_offset: u32,
    failed_offset: u32,
    total_tiles: u32,
    // Issue #31：本级别成功率低于此阈值时跳过导出，停留为待用户决策 Paused
    min_export_success_ratio: f32,
    tianditu_tokens: &Arc<crate::tianditu_tokens::TiandituTokens>,
    repair_waiters: Option<&Arc<std::sync::atomic::AtomicUsize>>,
) -> Result<ZoomLevelResult, String> {
    let event_name = format!("task-progress-{}", task_id);
    let level_start = std::time::Instant::now();
    let prog_off = progress_offset;
    let prog_span = progress_span;
    let map_progress = |p: f64| -> f64 { prog_off + p * prog_span / 100.0 };

    task_log(app, tm, task_id, "INFO", &format!("--- 级别 z{} 开始 ---", current_zoom));
    task_log(app, tm, task_id, "INFO", &format!("保存路径: {}", save_path));
    if request.crop_to_shape {
        task_log(app, tm, task_id, "INFO", "启用边界裁剪");
    }
    
    // 记录原始 bounds 坐标（便于问题诊断）
    let b = &request.bounds;
    task_log(app, tm, task_id, "INFO", &format!(
        "选区坐标: 北={:.8} 南={:.8} 东={:.8} 西={:.8}",
        b.north, b.south, b.east, b.west
    ));
    
    // bounds 有效性校验
    if b.north < b.south {
        task_log(app, tm, task_id, "WARN", &format!(
            "异常: 北纬({:.6}) < 南纬({:.6})，bounds 可能翻转", b.north, b.south
        ));
    }
    if b.east < b.west {
        task_log(app, tm, task_id, "WARN", &format!(
            "异常: 东经({:.6}) < 西经({:.6})，bounds 可能翻转", b.east, b.west
        ));
    }
    if b.north.abs() > 85.06 || b.south.abs() > 85.06 {
        task_log(app, tm, task_id, "WARN", &format!(
            "异常: 纬度超出 Web Mercator 范围 (±85.06°): N={:.6} S={:.6}", b.north, b.south
        ));
    }
    if b.east.abs() > 180.0 || b.west.abs() > 180.0 {
        task_log(app, tm, task_id, "WARN", &format!(
            "异常: 经度超出有效范围 (±180°): E={:.6} W={:.6}", b.east, b.west
        ));
    }
    
    // 获取瓦片列表
    let coverage = request_coverage(request, current_zoom);
    let mut tiles = coverage.tiles().peekable();
    let actual_count = coverage.count();
    let (x_min, y_min, x_max, y_max, cols, rows) = tile::get_tile_matrix_size(&request.bounds, current_zoom);
    task_log(app, tm, task_id, "INFO", &format!(
        "瓦片数量: {}，矩阵: {}列×{}行，范围: x[{}-{}] y[{}-{}]",
        actual_count, cols, rows, x_min, x_max, y_min, y_max
    ));
    
    // 宽高比异常警告
    if cols > 0 && rows > 0 {
        let ratio = if cols > rows { cols as f64 / rows as f64 } else { rows as f64 / cols as f64 };
        if ratio > 50.0 {
            task_log(app, tm, task_id, "WARN", &format!(
                "异常: 瓦片矩阵宽高比 {:.1}:1 极不平衡，可能是坐标错误", ratio
            ));
        }
    }
    
    // 临时目录由调用方传入并已创建（多 zoom 时按 zoom 区分子目录）
    std::fs::create_dir_all(&temp_dir)
        .map_err(|e| format!("创建临时目录失败: {}", e))?;
    task_log(app, tm, task_id, "INFO", &format!("瓦片临时目录: {}", temp_dir.display()));
    
    let main_download_end = crate::overlay::main_download_end(overlay_list.len());

    if let Some(sample)=tiles.peek(){
        let mut layers=vec![source.clone()];layers.extend(overlay_list.iter().cloned());
        task_log(app,tm,task_id,"INFO","下载前核验底图与注记访问；成功瓦片将直接复用。");
        crate::downloader::preflight_layer_access(&layers,sample.clone(),&temp_dir,request.proxy.as_deref(),tianditu_tokens,Some(cancel_token),Some(pause_control)).await?;
    }

    // 创建下载器
    tianditu_tokens.set_stage("base_download", crate::tianditu_tokens::is_tianditu_url(&source.url));
    tianditu_tokens.select_diagnostic_source(0);
    let downloader = TileDownloader::new(source.clone(), request.proxy.as_deref())?
        .with_batch_waiters(repair_waiters)
        .with_tianditu_tokens(tianditu_tokens.clone());
    
    // 更新状态: 下载中
    task_log(app, tm, task_id, "INFO", "开始下载瓦片...");
    tm.update_progress(task_id, TaskStatus::Downloading, progress_offset, completed_offset, failed_offset, Some("开始下载...".to_string()));
    
    let app_c = app.clone();
    let en = event_name.clone();
    let tid = task_id.to_string();
    let tm_c = Arc::clone(tm);
    let concurrency = request.concurrency;
    let mut last_log_pct: f64 = 0.0;
    
    let mut last_status = String::new();
    let mut last_download_emit: Option<std::time::Instant> = None;
    let no_data_tracker = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let no_data_tracker_c = no_data_tracker.clone();
    
    let prog_off_dl = prog_off;
    let prog_span_dl = prog_span;
    let mut tile_files = downloader.download_iter(tiles, actual_count, concurrency, &temp_dir, Some(cancel_token), Some(pause_control), move |progress| {
        no_data_tracker_c.store(progress.no_data, std::sync::atomic::Ordering::Relaxed);
        let p = progress.percent();
        // Reserve progress for annotation downloads instead of declaring 85% at main completion.
        let local_mapped = p * main_download_end / 100.0;
        let mapped = prog_off_dl + local_mapped * prog_span_dl / 100.0;
        
        // 检测重试状态变化，记录日志
        let is_terminal = progress.status == "completed" || progress.status == "completed_with_errors" || progress.status == "completed_with_no_data";
        // Cache counters change every batch; keep them in the live message without
        // appending thousands of log entries or refreshing the UI for every tile.
        let status_key = if progress.status.starts_with("检查已有瓦片") { "checking_existing" }
            else if progress.status.starts_with("查询缓存索引") { "checking_cache" }
            else if progress.status.starts_with("读取缓存瓦片") { "reading_cache" }
            else { progress.status.as_str() };
        let is_normal = progress.status == "downloading" || is_terminal
            || matches!(status_key, "checking_existing" | "checking_cache" | "reading_cache")
            || progress.status.starts_with("缓存命中") || progress.status.starts_with("已跳过");
        let status_changed = status_key != last_status;
        if !is_terminal && !status_changed
            && last_download_emit.is_some_and(|last| last.elapsed().as_millis() < 500) { return; }
        last_download_emit = Some(std::time::Instant::now());
        if status_changed {
            last_status = status_key.to_string();
            if let Some(log) = tm_c.append_log(&tid, if is_normal { "INFO" } else { "WARN" }, &progress.status) {
                let _ = app_c.emit(&format!("task-log-{}", tid), &log);
            }
        }
        
        let display_msg = if is_terminal {
            if progress.status == "completed_with_no_data" {
                format!("全部 {} 张瓦片均无数据", progress.total)
            } else {
                format!("下载完成 {}/{}", progress.completed, progress.total)
            }
        } else if progress.status == "downloading" {
            let mut s = if progress.browse_filled > 0 {
                format!("下载中 {}/{}（浏览补齐 {}）", progress.completed, progress.total, progress.browse_filled)
            } else {
                format!("下载中 {}/{}", progress.completed, progress.total)
            };
            if progress.no_data > 0 {
                s.push_str(&format!("，无数据 {}", progress.no_data));
            }
            s
        } else {
            format!("{} ({}/{})", progress.status, progress.completed, progress.total)
        };
        
        let completed_global = completed_offset.saturating_add(progress.completed);
        let failed_global = failed_offset.saturating_add(progress.failed);
        // 根据 progress.status 映射回 TaskStatus，避免暂停状态被覆盖
        let mapped_status = match progress.status.as_str() {
            "paused" => TaskStatus::Paused,
            _ => TaskStatus::Downloading,
        };
        tm_c.update_progress(&tid, mapped_status, mapped, completed_global, failed_global, Some(display_msg.clone()));
        let _ = app_c.emit(&en, TaskProgressPayload {
            task_id: tid.clone(),
            status: progress.status.clone(),
            progress: mapped,
            completed: completed_global,
            total: total_tiles,
            message: Some(display_msg),
        });
        // 每10%记录一次日志
        if p - last_log_pct >= 10.0 {
            last_log_pct = (p / 10.0).floor() * 10.0;
            let log_line = if progress.no_data > 0 {
                format!("下载进度 {:.0}% ({}/{}，无数据 {})", p, progress.completed, progress.total, progress.no_data)
            } else {
                format!("下载进度 {:.0}% ({}/{})", p, progress.completed, progress.total)
            };
            if let Some(log) = tm_c.append_log(&tid, "INFO", &log_line) {
                let _ = app_c.emit(&format!("task-log-{}", tid), &log);
            }
        }
    }).await?;
    
    // 检查取消
    if cancel_token.is_cancelled() {
        return Err("任务已取消".to_string());
    }
    
    let missing_count = actual_count.saturating_sub(tile_files.len() as u32);
    let no_data_final = no_data_tracker.load(std::sync::atomic::Ordering::Relaxed);
    let failed_count = real_failure_count(missing_count, no_data_final);
    let download_elapsed = level_start.elapsed();
    let completed_after_download = completed_offset.saturating_add(actual_count.saturating_sub(failed_count));
    let failed_after_download = failed_offset.saturating_add(failed_count);
    
    let mut summary_parts = vec![format!("成功 {} 张", tile_files.len())];
    if no_data_final > 0 {
        summary_parts.push(format!("无数据 {} 张", no_data_final));
    }
    if failed_count > 0 {
        summary_parts.push(format!("失败 {} 张", failed_count));
    }
    task_log(app, tm, task_id, "INFO", &format!(
        "下载完成，{}，耗时 {:.1}s",
        summary_parts.join("，"),
        download_elapsed.as_secs_f64()
    ));
    
    if no_data_final > 0 {
        let pct = (no_data_final as f64 / actual_count as f64 * 100.0).round();
        if pct > 50.0 {
            task_log(app, tm, task_id, "WARN", &format!(
                "有 {:.0}% 的瓦片返回无数据（404），该区域在此缩放级别可能不完整",
                pct
            ));
        }
    }

    // ===== 叠加图层合成 =====
    // 当 request.overlay_sources 非空时，对每个叠加图层下载相同 z/x/y 瓦片，并按顺序
    // alpha-composite 到独立的 PNG 文件中，保留原始输入供中断恢复。downstream 流程（流式 GeoTIFF /
    // PNG / Mbtiles / 原始目录）随后会看到合成后的 PNG 内容，无须额外改造。
    let mut composited = false;
    if !overlay_list.is_empty() && !tile_files.is_empty() {
        task_log(app, tm, task_id, "INFO", &format!(
            "叠加图层启用：{} 层 ({})",
            overlay_list.len(),
            overlay_list.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")
        ));
        let p_overlay_start = map_progress(main_download_end);
        tm.update_progress(task_id, TaskStatus::Downloading, p_overlay_start, completed_after_download, failed_after_download, Some("下载叠加图层...".to_string()));
        let _ = app.emit(&event_name, TaskProgressPayload {
            task_id: task_id.to_string(),
            status: "downloading".to_string(),
            progress: p_overlay_start,
            completed: completed_after_download,
            total: total_tiles,
            message: Some("下载叠加图层...".to_string()),
        });

        // 收集每层 overlay 的 tile_files
        let mut per_layer_files: Vec<HashMap<(u32, u32), crate::merger::TileSource>> = Vec::with_capacity(overlay_list.len());
        for (idx, ov_src) in overlay_list.iter().enumerate() {
            if cancel_token.is_cancelled() {
                return Err("任务已取消".to_string());
            }
            if current_zoom > ov_src.max_zoom {
                task_log(app, tm, task_id, "WARN", &format!(
                    "叠加图层 [{}] max_zoom={} 不支持当前 z{}，本级跳过",
                    ov_src.name, ov_src.max_zoom, current_zoom
                ));
                per_layer_files.push(HashMap::new());
                continue;
            }
            let ov_temp_dir = temp_dir.join(format!("__overlay_{}", idx));
            tianditu_tokens.set_stage("overlay_download", crate::tianditu_tokens::is_tianditu_url(&ov_src.url));
            tianditu_tokens.select_diagnostic_source(idx+1);
            std::fs::create_dir_all(&ov_temp_dir).map_err(|e| format!("创建叠加图层临时目录失败: {}", e))?;
            let ov_dl = TileDownloader::new(ov_src.clone(), request.proxy.as_deref())?
                .with_batch_waiters(repair_waiters)
                .with_tianditu_tokens(tianditu_tokens.clone());
            task_log(app, tm, task_id, "INFO", &format!(
                "开始注记 {}/{} [{}]：{} 张瓦片（检查已有文件 / 读取缓存 / 网络下载）",
                idx + 1, overlay_list.len(), ov_src.name, tile_files.len()
            ));
            let mut reporter = crate::overlay::LayerDownloadReporter::new(idx, overlay_list.len(), &ov_src.name);
            let coords = tile_files.keys().copied().map(|(x,y)| crate::tile::TileCoord {x,y,z:current_zoom});
            let ov_files = ov_dl.download_iter(
                coords, tile_files.len() as u32,
                request.concurrency,
                &ov_temp_dir,
                Some(cancel_token),
                Some(pause_control),
                |download| {
                    let Some(update) = reporter.update(&download) else { return };
                    let progress = map_progress(update.percent);
                    let status = if update.paused { TaskStatus::Paused } else { TaskStatus::Downloading };
                    tm.update_progress(task_id, status, progress, completed_after_download,
                        failed_after_download, Some(update.message.clone()));
                    let _ = app.emit(&event_name, TaskProgressPayload {
                        task_id: task_id.to_string(),
                        status: if update.paused { "paused" } else { "downloading" }.into(),
                        progress, completed: completed_after_download, total: total_tiles,
                        message: Some(update.message.clone()),
                    });
                    if update.log { task_log(app, tm, task_id, "INFO", &update.message); }
                },
            ).await.or_else(|e| {
                if cancel_token.is_cancelled() || e == crate::downloader::DEFER_GAP_REPAIR || crate::tile_policy::is_terminal_download_error(&e) { return Err(e); }
                task_log(app, tm, task_id, "WARN", &format!("叠加图层 [{}] 下载异常: {}（本层瓦片缺失部分将被跳过）", ov_src.name, e));
                Ok(HashMap::new())
            })?;
            task_log(app, tm, task_id, "INFO", &format!(
                "叠加图层 [{}] 完成：{}/{}",
                ov_src.name, ov_files.len(), tile_files.len()
            ));
            per_layer_files.push(ov_files);
        }

        tianditu_tokens.set_stage("composite", false);
        // 逐张合成落盘，导出仅持有路径；图像处理在 blocking worker 中进行。
        let p_composite = map_progress(crate::overlay::OVERLAY_DOWNLOAD_END);
        let composite_message = format!("合成叠加瓦片：0/{}", tile_files.len());
        tm.update_progress(task_id, TaskStatus::Downloading, p_composite, completed_after_download, failed_after_download, Some(composite_message.clone()));
        let _ = app.emit(&event_name, TaskProgressPayload {
            task_id: task_id.to_string(), status: "downloading".into(), progress: p_composite,
            completed: completed_after_download, total: total_tiles, message: Some(composite_message),
        });
        task_log(app, tm, task_id, "INFO", &format!("开始合成叠加瓦片：{} 张，{} 层", tile_files.len(), per_layer_files.len()));
        let mut composite_reporter = crate::overlay::TileStageReporter::new(
            crate::overlay::OVERLAY_DOWNLOAD_END, crate::overlay::COMPOSITE_END, "合成叠加瓦片");
        let (composite_ok, composite_err) = crate::overlay::composite_tiles_to_disk(
            &mut tile_files,
            &per_layer_files,
            &temp_dir.join("__composited"),
            cancel_token,
            pause_control,
            |processed, total| {
                let Some(update) = composite_reporter.update(processed, total) else { return };
                let progress = map_progress(update.percent);
                let message = update.message;
                if update.log { task_log(app, tm, task_id, "INFO", &message); }
                tm.update_progress(task_id, TaskStatus::Downloading, progress, completed_after_download, failed_after_download, Some(message.clone()));
                let _ = app.emit(&event_name, TaskProgressPayload {
                    task_id: task_id.to_string(),
                    status: "downloading".to_string(),
                    progress,
                    completed: completed_after_download,
                    total: total_tiles,
                    message: Some(message),
                });
            },
        ).await?;
        drop(per_layer_files);
        // 清理 overlay 临时目录
        for idx in 0..overlay_list.len() {
            let _ = std::fs::remove_dir_all(temp_dir.join(format!("__overlay_{}", idx)));
        }
        task_log(app, tm, task_id, "INFO", &format!(
            "叠加合成完成：成功 {} / 跳过或失败 {}",
            composite_ok, composite_err
        ));
        if composite_ok > 0 {
            composited = true;
        }
    }

    // ===== Issue #31：成功率阈值判断 =====
    // 在导出之前，根据 AppSettings.min_export_success_ratio 决定本级别去向：
    // - success_count == 0：硬规则失败，return Err 让上层 mark Failed
    // - success_ratio < min_ratio：跳过导出，缓存保留，标 exported=false（上层会 mark Paused 待用户决策）
    // - 否则正常导出（即使有少量失败，仍走自动导出流水线，上层根据真实失败数决定 Completed / CompletedWithGaps）
    //
    // 注：这里的 success_count = tile_files.len()（有图像数据的瓦片），
    // missing_count 包含真失败 + no_data。这样"全 404 无覆盖"任务也能被阈值拦截，
    // 避免直接生成大片留白的 GeoTIFF。
    let level_success_count = actual_count.saturating_sub(missing_count);
    let level_success_ratio = if actual_count > 0 {
        level_success_count as f32 / actual_count as f32
    } else {
        1.0
    };

    if actual_count > 0 && level_success_count == 0 {
        // 全失败（0 张成功），return Err 让上层 mark Failed
        return Err(format!(
            "z{} 全部 {} 张瓦片下载失败，无可导出内容",
            current_zoom, actual_count
        ));
    }

    if level_success_ratio < min_export_success_ratio {
        // 低于阈值：跳过导出，缓存保留，让用户决策
        task_log(app, tm, task_id, "WARN", &format!(
            "z{} 成功率 {:.1}% 低于阈值 {:.0}%，跳过导出，缓存保留待用户决策",
            current_zoom,
            level_success_ratio * 100.0,
            min_export_success_ratio * 100.0
        ));
        return Ok(ZoomLevelResult {
            file_size: 0,
            actual_count,
            failed_count,
            no_data: no_data_final,
            pyramid_built: false,
            success_count: level_success_count,
            exported: false,
        });
    }

    tianditu_tokens.set_stage("export", false);
    // 判断是否使用流式写入路径
    // GeoTIFF: 流式 BigTIFF（streaming_tiff）
    // PNG: 流式 PNG（streaming_raster）
    // JPEG: 全量内存路径（需全图编码，但已优化为直写文件）
    // DEM (Terrarium): 强制流式 BigTIFF Float32
    let format = ExportFormat::from_str(&request.format);
    let is_dem = crate::dem::is_dem_source(&request.source);
    let is_geotiff = format == ExportFormat::GeoTiff || is_dem;
    let is_png = format == ExportFormat::Png;
    let is_pack = format == ExportFormat::Mbtiles || format == ExportFormat::Gpkg;
    let is_raw_tiles = matches!(format, ExportFormat::Tiles | ExportFormat::Pbf);
    let use_streaming = is_geotiff || is_png;
    let format_hint: Option<&str> = match format {
        ExportFormat::Pbf => Some("pbf"),
        ExportFormat::Png => Some("png"),
        ExportFormat::Jpeg => Some("jpg"),
        ExportFormat::Mbtiles | ExportFormat::Gpkg => {
            // 启用了叠加合成时，瓦片字节统一为 PNG
            if composited {
                Some("png")
            } else {
                // 打包格式本身不携带瓦片数据格式，依赖来源 URL 推断
                let lower = source.url.to_lowercase();
                // 去除 query 串
                let url_no_q = lower.split('?').next().unwrap_or("");
                if url_no_q.ends_with(".pbf") || url_no_q.ends_with(".mvt") || source.id.starts_with("mvt_") {
                    Some("pbf")
                } else if url_no_q.ends_with(".jpg") || url_no_q.ends_with(".jpeg") {
                    Some("jpg")
                } else if url_no_q.ends_with(".webp") {
                    Some("webp")
                } else if url_no_q.ends_with(".png") {
                    Some("png")
                } else {
                    None
                }
            }
        }
        _ => None,
    };

    let export_start = std::time::Instant::now();
    let file_size;

    if format == ExportFormat::Tiles && request.crop_to_shape {
        let polygons: Vec<Vec<merger::PolygonPoint>> = request.polygon.as_ref().map(|polygons| {
            polygons.iter().map(|ring| ring.iter().map(|point| merger::PolygonPoint { lat: point.lat, lng: point.lng }).collect()).collect()
        }).unwrap_or_else(|| vec![vec![
            merger::PolygonPoint { lat: request.bounds.north, lng: request.bounds.west },
            merger::PolygonPoint { lat: request.bounds.north, lng: request.bounds.east },
            merger::PolygonPoint { lat: request.bounds.south, lng: request.bounds.east },
            merger::PolygonPoint { lat: request.bounds.south, lng: request.bounds.west },
        ]]);
        task_log(app, tm, task_id, "INFO", "原始瓦片目录启用边界裁剪：逐张输出 PNG，保持瓦片尺寸及 z/x/y 编号");
        let exported = crate::tile_crop::export_cropped_tiles(
            &tile_files, &polygons, current_zoom, std::path::Path::new(&save_path), cancel_token, pause_control,
            |processed, total| {
                let progress = map_progress(88.0 + 11.0 * processed as f64 / total.max(1) as f64);
                let message = format!("裁剪并导出瓦片：{}/{}", processed, total);
                tm.update_progress(task_id, TaskStatus::Exporting, progress, completed_after_download, failed_after_download, Some(message.clone()));
                let _ = app.emit(&event_name, TaskProgressPayload {
                    task_id: task_id.to_string(), status: "exporting".to_string(), progress,
                    completed: completed_after_download, total: total_tiles, message: Some(message),
                });
            },
        ).await?;
        file_size = exported.bytes;
        task_log(app, tm, task_id, "INFO", &format!("边界裁剪完成：导出 {} 张 PNG，跳过界外 {} 张瓦片", exported.kept, exported.skipped));
    } else if is_raw_tiles {
        // ===== 原始瓦片目录（{z}/{x}/{y}.<ext>），不拼接不重编码 =====
        let ext = if format == ExportFormat::Pbf {
            "pbf"
        } else {
            // 原始瓦片：依据魔数推断
            // 由于 tile_files 所以作为 Cow 换 String 使用
            let detected = crate::tile_pack::detect_tile_format(&tile_files);
            // 静态转换为 &'static str 以适配接口
            match detected.as_str() {
                "jpg" => "jpg",
                "png" => "png",
                "webp" => "webp",
                "pbf" => "pbf",
                "tif" => "tif",
                _ => "bin",
            }
        };
        let label = if format == ExportFormat::Pbf { "PBF 矢量瓦片目录" } else { "原始瓦片目录" };
        task_log(app, tm, task_id, "INFO", &format!(
            "使用{}输出（{} 张，扩展名 .{}）", label, actual_count, ext
        ));
        let p_export = map_progress(88.0);
        let export_message = format!("写出{}：0/{}", label, tile_files.len());
        tm.update_progress(task_id, TaskStatus::Exporting, p_export, completed_after_download, failed_after_download, Some(export_message.clone()));
        let _ = app.emit(&event_name, TaskProgressPayload {
            task_id: task_id.to_string(),
            status: "exporting".to_string(),
            progress: p_export,
            completed: completed_after_download,
            total: total_tiles,
            message: Some(export_message),
        });
        let sp = save_path.clone();
        let cz = current_zoom;
        let tile_files_clone = tile_files.clone();
        let export_app = app.clone();
        let export_tm = tm.clone();
        let export_id = task_id.to_string();
        let export_event = event_name.clone();
        // Issue #32：瓦片已直接下载到 save_path，就地 rename 重组目录结构
        file_size = tokio::task::spawn_blocking(move || -> Result<u64, String> {
            let dir = std::path::Path::new(&sp);
            std::fs::create_dir_all(dir).map_err(|e| format!("创建输出目录失败 {}: {}", dir.display(), e))?;
            let mut reporter = crate::overlay::TileStageReporter::new(88.0, 99.0, &format!("写出{}", label));
            crate::tile_pack::rename_raw_tiles_in_place_with_progress(dir, cz, &tile_files_clone, ext, |processed, total| {
                let Some(update) = reporter.update(processed, total) else { return };
                let progress = prog_off + update.percent * prog_span / 100.0;
                if update.log { task_log(&export_app, &export_tm, &export_id, "INFO", &update.message); }
                export_tm.update_progress(&export_id, TaskStatus::Exporting, progress, completed_after_download,
                    failed_after_download, Some(update.message.clone()));
                let _ = export_app.emit(&export_event, TaskProgressPayload {
                    task_id: export_id.clone(), status: "exporting".into(), progress,
                    completed: completed_after_download, total: total_tiles, message: Some(update.message),
                });
            })
        }).await.map_err(|e| format!("原始瓦片写盘失败: {}", e))??;
    } else if is_pack {
        // ===== MBTiles / GPKG 直接打包瓦片（不拼接、不重投影）=====
        let format_label = if format == ExportFormat::Mbtiles { "MBTiles" } else { "GPKG" };
        task_log(app, tm, task_id, "INFO", &format!(
            "使用 {} 打包导出（{} 张瓦片）", format_label, actual_count
        ));
        let p_export = map_progress(88.0);
        tm.update_progress(task_id, TaskStatus::Exporting, p_export, completed_after_download, failed_after_download, Some(format!("打包 {}...", format_label)));
        let _ = app.emit(&event_name, TaskProgressPayload {
            task_id: task_id.to_string(),
            status: "exporting".to_string(),
            progress: p_export,
            completed: completed_after_download,
            total: total_tiles,
            message: Some(format!("打包 {}...", format_label)),
        });

        let sp = save_path.clone();
        let bounds = request.bounds.clone();
        let source_name = source.name.clone();
        let attribution = source.attribution.clone();
        let z_min_meta = request.zoom;
        let z_max_meta = request.zoom_max.unwrap_or(z_min_meta).max(z_min_meta);
        let is_mbtiles = format == ExportFormat::Mbtiles;
        let tile_files_clone = tile_files.clone();
        let cz = current_zoom;

        file_size = tokio::task::spawn_blocking(move || -> Result<u64, String> {
            let path = std::path::Path::new(&sp);
            let needs_init = !path.exists();
            let tile_format = crate::tile_pack::detect_tile_format_with_hint(&tile_files_clone, format_hint);
            let meta = if needs_init {
                Some(crate::tile_pack::PackMetadata {
                    name: source_name,
                    format: tile_format,
                    bounds: crate::tile::TileBounds {
                        north: bounds.north,
                        south: bounds.south,
                        east: bounds.east,
                        west: bounds.west,
                    },
                    min_zoom: z_min_meta,
                    max_zoom: z_max_meta,
                    attribution: Some(attribution),
                    description: None,
                })
            } else {
                None
            };
            if is_mbtiles {
                crate::tile_pack::append_zoom_to_mbtiles(path, cz, &tile_files_clone, meta.as_ref())
            } else {
                crate::tile_pack::append_zoom_to_gpkg(path, cz, &tile_files_clone, meta.as_ref())
            }
        }).await.map_err(|e| format!("打包失败: {}", e))??;
    } else if use_streaming {
        // ===== 流式路径：逐行写入，内存极低 =====
        let has_crop = request.crop_to_shape && request.polygon.is_some();
        let format_label = if is_geotiff { "BigTIFF" } else { "PNG" };
        task_log(app, tm, task_id, "INFO", &format!(
            "使用流式 {} 导出（{} 张瓦片{}）",
            format_label,
            actual_count,
            if has_crop { "，含多边形裁剪" } else { "" }
        ));
        let p_export = map_progress(88.0);
        tm.update_progress(task_id, TaskStatus::Exporting, p_export, completed_after_download, failed_after_download, Some(format!("流式导出 {}...", format_label)));
        let _ = app.emit(&event_name, TaskProgressPayload {
            task_id: task_id.to_string(),
            status: "exporting".to_string(),
            progress: p_export,
            completed: completed_after_download,
            total: total_tiles,
            message: Some(format!("流式导出 {}...", format_label)),
        });
        
        let merged_bounds = tile::get_merged_bounds(x_min, y_min, x_max, y_max, current_zoom);
        let sp = save_path.clone();
        let compression = request.compression.clone();

        // 构造多边形掩码数据（裁剪模式时传入）
        let polygon_data: Option<Vec<Vec<merger::PolygonPoint>>> = if has_crop {
            request.polygon.as_ref().map(|polys| {
                polys.iter()
                    .map(|ring| ring.iter().map(|p| merger::PolygonPoint { lat: p.lat, lng: p.lng }).collect())
                    .collect()
            })
        } else if crate::earth_history::is_source(&source.id) {
            Some(Vec::new()) // RGBA with the provider's coverage mask, without an extra polygon clip.
        } else {
            None
        };
        
        let end = if request.build_pyramid && is_geotiff { 95.0 } else { 99.0 };
        let progress = is_geotiff.then(|| tiff_progress(
            app, tm, task_id, p_export..map_progress(end), completed_after_download,
            failed_after_download, total_tiles,
        ).with_cancellation(cancel_token.clone()));
        let stream_cancel = cancel_token.clone();
        file_size = tokio::task::spawn_blocking(move || {
            let poly_slices: Option<&[Vec<merger::PolygonPoint>]> = polygon_data.as_deref();
            if let Some(options) = progress {
                let write = if is_dem {
                    streaming_tiff::merge_and_export_dem_streaming_with_budget
                } else {
                    streaming_tiff::merge_and_export_streaming_with_budget
                };
                write(&tile_files, x_min, y_min, x_max, y_max, &merged_bounds,
                    Path::new(&sp), &compression, poly_slices, options)
            } else {
                streaming_raster::merge_and_export_streaming_png_cancellable(
                    &tile_files, x_min, y_min, x_max, y_max,
                    &merged_bounds, Path::new(&sp),
                    poly_slices, Some(&stream_cancel),
                )
            }
        }).await.map_err(|e| format!("流式导出失败: {}", e))??;
    } else {
        // ===== 常规路径：内存拼接 + 导出（仅 JPEG）=====
        // 常规路径会全量加载画布；超出预算只记录预警，继续拼接导出。
        let has_crop = request.crop_to_shape && request.polygon.is_some();
        let format_class = FormatClass::RasterImage;
        let budget_mb = SettingsManager::new()
            .and_then(|m| m.get())
            .map(|s| s.memory_budget_mb)
            .unwrap_or(budget::DEFAULT_BUDGET_MB);
        let bc = budget::check_budget(cols, rows, format_class, has_crop, budget_mb);
        if !bc.allowed {
            let warning = budget::format_budget_warning(&bc);
            task_log(app, tm, task_id, "WARN", &warning);
        }

        task_log(app, tm, task_id, "INFO", "使用常规内存拼接路径");
        task_log(app, tm, task_id, "INFO", "开始拼接瓦片...");
        let p_merge = map_progress(88.0);
        tm.update_progress(task_id, TaskStatus::Merging, p_merge, completed_after_download, failed_after_download, Some("拼接中...".to_string()));
        let _ = app.emit(&event_name, TaskProgressPayload {
            task_id: task_id.to_string(),
            status: "merging".to_string(),
            progress: p_merge,
            completed: completed_after_download,
            total: total_tiles,
            message: Some("拼接瓦片...".to_string()),
        });
        
        let merged = tokio::task::spawn_blocking(move || {
            merger::try_merge_tiles_sized(&tile_files, x_min, y_min, x_max, y_max, config::TILE_SIZE)
        }).await.map_err(|e| format!("拼接失败: {}", e))??;
        
        if cancel_token.is_cancelled() {
            return Err("任务已取消".to_string());
        }
        
        task_log(app, tm, task_id, "INFO", &format!("拼接完成，开始导出 {}...", request.format.to_uppercase()));
        let p_export = map_progress(93.0);
        tm.update_progress(task_id, TaskStatus::Exporting, p_export, completed_after_download, failed_after_download, Some("导出中...".to_string()));
        let _ = app.emit(&event_name, TaskProgressPayload {
            task_id: task_id.to_string(),
            status: "exporting".to_string(),
            progress: p_export,
            completed: completed_after_download,
            total: total_tiles,
            message: Some(format!("导出 {}...", request.format.to_uppercase())),
        });
        
        let merged_bounds = tile::get_merged_bounds(x_min, y_min, x_max, y_max, current_zoom);
        let format = ExportFormat::from_str(&request.format);
        let crop_to_shape = request.crop_to_shape;
        let polygon_opt = request.polygon.clone();
        // 使用瓦片网格边界（而非用户选区）做多边形裁剪的坐标参考
        let grid_bounds_tuple = (merged_bounds.north, merged_bounds.south, merged_bounds.east, merged_bounds.west);
        let compression = request.compression.clone();
        let sp = save_path.clone();
        
        file_size = tokio::task::spawn_blocking(move || {
            if crop_to_shape && polygon_opt.is_some() {
                let polygons: Vec<Vec<merger::PolygonPoint>> = polygon_opt.unwrap()
                    .iter()
                    .map(|ring| ring.iter().map(|p| merger::PolygonPoint { lat: p.lat, lng: p.lng }).collect())
                    .collect();
                let masked = merger::mask_image_by_polygons(merged, &polygons, grid_bounds_tuple);
                exporter::export_rgba_image_to_file(masked, format, Path::new(&sp), Some(&merged_bounds), &compression)
            } else {
                exporter::export_image_to_file(merged, format, Path::new(&sp), Some(&merged_bounds), &compression)
            }
        }).await.map_err(|e| format!("导出失败: {}", e))??;
    }
    
    task_log(app, tm, task_id, "INFO", &format!(
        "z{} 主图导出完成，耗时 {:.1}s，大小 {:.1} MB",
        current_zoom, export_start.elapsed().as_secs_f64(), file_size as f64 / 1_048_576.0,
    ));

    if cancel_token.is_cancelled() { return Err("任务已取消".into()); }
    if crate::earth_history::is_source(&source.id) {
        let grid=tile::get_merged_bounds(x_min,y_min,x_max,y_max,current_zoom);
        crate::earth_history::write_manifest_for_grid(Path::new(&save_path), &source.id,&grid,cols*config::TILE_SIZE,rows*config::TILE_SIZE,current_zoom)?;
    }

    // 金字塔构建（仅 BigTIFF + 用户勾选时）
    let mut file_size = file_size;
    let mut pyramid_built = false;
    if request.build_pyramid && is_geotiff {
        task_log(app, tm, task_id, "INFO", "开始构建影像金字塔...");
        let p_pyr = map_progress(95.0);
        tm.update_progress(task_id, TaskStatus::Exporting, p_pyr, completed_after_download, failed_after_download, Some("构建金字塔...".to_string()));
        let _ = app.emit(&event_name, TaskProgressPayload {
            task_id: task_id.to_string(),
            status: "building_pyramid".to_string(),
            progress: p_pyr,
            completed: completed_after_download,
            total: total_tiles,
            message: Some("构建金字塔...".to_string()),
        });

        let pyramid_path = save_path.clone();
        let pyramid_compression = request.compression.clone();
        let app_clone = app.clone();
        let event_clone = event_name.clone();
        let pyramid_task_id = task_id.to_string();
        let pyramid_completed = completed_after_download;
        let pyramid_total = total_tiles;
        let pyramid_tm = Arc::clone(tm);

        let pyr_off = prog_off;
        let pyr_span = prog_span;
        let pyramid_cancel = cancel_token.clone();
        let pyramid_result = tokio::task::spawn_blocking(move || {
            pyramid::build_pyramid_cancellable(
                &pyramid_path,
                pyramid::PyramidOptions {
                    compression: pyramid_compression,
                    progress_cb: Some(Box::new(move |current, total| {
                        let local_p = 95.0 + (current as f64 / total as f64) * 4.0;
                        let mapped_p = pyr_off + local_p * pyr_span / 100.0;
                        let message = format!("构建金字塔 {}/{}...", (current + 1).min(total), total);
                        pyramid_tm.update_progress(&pyramid_task_id, TaskStatus::Exporting, mapped_p,
                            pyramid_completed, failed_after_download, Some(message.clone()));
                        let _ = app_clone.emit(&event_clone, TaskProgressPayload {
                            task_id: pyramid_task_id.clone(),
                            status: "building_pyramid".to_string(),
                            progress: mapped_p,
                            completed: pyramid_completed,
                            total: pyramid_total,
                            message: Some(message),
                        });
                    })),
                    ..Default::default()
                },
                &pyramid_cancel,
            )
        }).await;

        match pyramid_result {
            Ok(Ok(stats)) => {
                task_log(app, tm, task_id, "INFO", &format!(
                    "金字塔构建完成：{} 层，增加 {:.1} MB，耗时 {:.1}s",
                    stats.levels_generated,
                    stats.size_added_bytes as f64 / 1024.0 / 1024.0,
                    stats.elapsed_ms as f64 / 1000.0,
                ));
                file_size += stats.size_added_bytes;
                pyramid_built = true;
            }
            Ok(Err(e)) => {
                task_log(app, tm, task_id, "WARN", &format!("金字塔构建失败（不影响导出文件）: {}", e));
            }
            Err(e) => {
                task_log(app, tm, task_id, "WARN", &format!("金字塔构建线程异常: {}", e));
            }
        }
    }

    if cancel_token.is_cancelled() { return Err("任务已取消".into()); }
    if request.generate_sidecars && is_geotiff {
        let merged_bounds = tile::get_merged_bounds(x_min, y_min, x_max, y_max, current_zoom);
        let (tfw_path, prj_path) = write_sidecars_for_grid(
            Path::new(&save_path),
            &merged_bounds,
            cols,
            rows,
        )?;
        task_log(app, tm, task_id, "INFO", &format!(
            "已生成辅助文件: {}、{}",
            tfw_path.display(),
            prj_path.display()
        ));
    }

    let size_mb = file_size as f64 / 1024.0 / 1024.0;
    task_log(app, tm, task_id, "INFO", &format!(
        "--- 级别 z{} 完成 --- 文件大小: {:.1} MB，耗时: {:.1}s",
        current_zoom,
        size_mb,
        level_start.elapsed().as_secs_f64()
    ));

    Ok(ZoomLevelResult {
        file_size,
        actual_count,
        failed_count,
        no_data: no_data_final,
        pyramid_built,
        success_count: level_success_count,
        exported: true,
    })
}

fn zoom_level_save_path(save_path: &str, zoom: u8, multi_zoom: bool) -> Result<String, String> {
    if !multi_zoom {
        return Ok(save_path.to_string());
    }

    let output = zoom_level_output_path(Path::new(save_path), zoom);
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("创建级别输出目录失败: {}", e))?;
    }
    Ok(output.to_string_lossy().into_owned())
}

fn zoom_level_output_path(original: &Path, zoom: u8) -> PathBuf {
    let parent = original
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let zoom_dir = parent.join(format!("z{}", zoom));
    let stem = original
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("map");
    let file_name = match original.extension().and_then(|e| e.to_str()) {
        Some(ext) if !ext.is_empty() => format!("{}_z{}.{}", stem, zoom, ext),
        _ => format!("{}_z{}", stem, zoom),
    };

    zoom_dir.join(file_name)
}

async fn enter_task_batch<'a>(
    slots: Option<&'a BatchSlots>,
    tm: &TaskManager,
    task_id: &str,
    cancel: &tokio_util::sync::CancellationToken,
    pause: &PauseControl,
) -> Result<Option<tokio::sync::SemaphorePermit<'a>>, String> {
    let Some(slots) = slots else { return Ok(None) };
    tm.set_batch_waiting(task_id, true);
    let result = slots.enter(cancel, pause).await;
    tm.set_batch_waiting(task_id, false);
    result.map(Some)
}

/// 执行完整下载任务。
///
/// 单级别任务直接调用 `execute_zoom_level`；多级别任务按 zoom 递增串行执行，
/// 级别内仍复用现有并发下载器。成功后统一清理持久化任务并写入历史记录。
async fn execute_download_task(
    app: &AppHandle,
    tm: &Arc<TaskManager>,
    task_id: &str,
    cancel_token: &tokio_util::sync::CancellationToken,
    pause_control: &PauseControl,
    mut request: DownloadRequest,
    mut source: TileSource,
    save_path: String,
    work_dir: Option<PathBuf>,
    slots: Option<Arc<BatchSlots>>,
    tile_count: u32,
    task_name: &str,
    source_name: &str,
) -> Result<(), String> {
    // Hold the permit through download, export, pyramid generation and cleanup.
    let mut permit = enter_task_batch(slots.as_deref(), tm, task_id, cancel_token, pause_control).await?;
    let mut repair_waiters = slots.as_ref().map(|batch| &batch.waiters);
    let event_name = format!("task-progress-{}", task_id);
    validate_offline_sources(&request, &source)?;
    let app_tokens = app.clone();
    let tm_tokens = tm.clone();
    let tid_tokens = task_id.to_owned();
    let token_sources = get_tile_sources(request.tianditu_token.clone());
    let uses_tianditu = crate::tianditu_tokens::is_tianditu_url(&source.url)
        || request.overlay_sources.as_ref().is_some_and(|ids| ids.iter().any(|id|
            token_sources.get(id).is_some_and(|source| crate::tianditu_tokens::is_tianditu_url(&source.url))));
    let tianditu_tokens = crate::tianditu_tokens::TiandituTokens::for_task(
        request.tianditu_token.as_deref(), Arc::new(move |message| {
            if uses_tianditu { task_log(&app_tokens, &tm_tokens, &tid_tokens, "INFO", message); }
        }));
    let mut diagnostic_sources = vec![source.clone()];
    for id in request.overlay_sources.iter().flatten().map(|s| s.trim()) {
        if id.is_empty() || id == request.source { continue; }
        match token_sources.get(id) {
            Some(layer) => diagnostic_sources.push(layer.clone()),
            None => task_log(app, tm, task_id, "WARN", &format!("叠加图层不存在，已跳过: {}", id)),
        }
    }
    tianditu_tokens.configure_diagnostic_sources(&diagnostic_sources);
    tm.attach_token_diagnostics(task_id, tianditu_tokens.clone());
    let start_time = std::time::Instant::now();
    validate_offline_sources(&request, &source)?;
    if let Some(id)=source.id.strip_prefix("earth_keyhole_") {
        let context=crate::earth_history::keyhole::Context::load(id)?;
        if context.tiles.is_none() {
            let b=&request.bounds;
            let client=crate::earth_history::transport::Transport::new(request.proxy.as_deref(),128,128*1024*1024)?.client();
            task_log(app,tm,task_id,"INFO","准备历史影像索引与日期快照...");
            let frozen=tokio::select! {
                _=cancel_token.cancelled()=>return Err("任务已取消".into()),
                result=crate::earth_history::keyhole::plan_with_progress(&source.id,[b.west,b.south,b.east,b.north],request.zoom,client,Some(pause_control),|done,total|tm.update_preparation(task_id,done,total))=>result?,
            };
            source=frozen.source();request.source=source.id.clone();
            let mut persisted=crate::task::load_task_file(task_id).ok_or("历史任务记录不可用")?;
            persisted.request=request.clone();crate::task::save_task_file(&persisted)?;
            tm.set_task_source(task_id,source.id.clone());
            task_log(app,tm,task_id,"INFO","历史影像计划已冻结，开始读取影像块");
        }
    }

    let zooms = request_levels(&request);
    let multi_zoom = zooms.len() > 1;
    let per_level_counts: Vec<u32> = zooms
        .iter()
        .map(|z| request_coverage(&request, *z).count())
        .collect();
    let total_tiles = tile_count;
    let total_for_progress = total_tiles.max(1);

    task_log(app, tm, task_id, "INFO", "=== 任务开始 ===");
    task_log(app, tm, task_id, "INFO", &format!("任务名称: {}", task_name));
    task_log(app, tm, task_id, "INFO", &format!("图源: {}", source_name));
    let zooms_label: String = if zooms.len() == 1 {
        format!("{}", zooms[0])
    } else {
        // 检测是否为连续段
        let is_contig = zooms.windows(2).all(|w| w[1] == w[0] + 1);
        if is_contig {
            format!("{}~{}", zooms[0], zooms[zooms.len() - 1])
        } else {
            zooms.iter().map(|z| z.to_string()).collect::<Vec<_>>().join(",")
        }
    };
    task_log(app, tm, task_id, "INFO", &format!(
        "缩放级别: {}，预计瓦片: {}",
        zooms_label, total_tiles
    ));
    if multi_zoom {
        task_log(app, tm, task_id, "INFO", &format!(
            "多级别下载将按 [{}] 串行执行，输出到同级目录下的 z<N> 子目录",
            zooms_label
        ));
    }

    // 工作目录位于输出目录旁，避免大任务占满系统临时盘。
    let base_temp_dir = work_dir
        .unwrap_or_else(|| std::env::temp_dir().join(format!("tif-dl-{}", task_id)));
    std::fs::create_dir_all(&base_temp_dir)
        .map_err(|e| format!("创建任务工作目录失败: {}", e))?;
    diagnostic_sources[0] = source.clone(); // Keyhole may have frozen the source after planning.
    let base_temp_dir = crate::task::prepare_work_tiles(&base_temp_dir, &diagnostic_sources)?;
    tianditu_tokens.set_storage_diagnostics(crate::acquisition_storage::snapshot(std::path::Path::new(&save_path),&base_temp_dir,u64::from(total_tiles),diagnostic_sources.len().saturating_sub(1)));

    // Issue #31：读取自动导出阈值，clamp 到 [0.0, 1.0]
    // 0.0（默认）= 有 1 张成功就导出，1.0 = 必须全成功才导出
    let min_export_success_ratio = SettingsManager::new()
        .and_then(|m| m.get())
        .map(|s| s.min_export_success_ratio.clamp(0.0, 1.0))
        .unwrap_or(0.0);
    if min_export_success_ratio > 0.0 {
        task_log(app, tm, task_id, "INFO", &format!(
            "自动导出阈值: {:.0}%（低于此值的级别将停留为待决策状态）",
            min_export_success_ratio * 100.0
        ));
    }

    let preparation_span=if source.id.starts_with("earth_keyhole_"){10.0}else{0.0};
    let mut progress_offset = preparation_span;
    let mut completed_offset = 0u32;
    let mut failed_offset = 0u32;
    let mut total_file_size = 0u64;
    let mut actual_total = 0u32;
    let mut failed_total = 0u32;
    let mut no_data_total = 0u32;
    let mut pyramid_built = true;
    // Issue #31：跟踪是否有任意级别因低成功率跳过导出，决定末段任务状态分支
    let mut any_skipped_export = false;
    let mut skipped_zooms: Vec<u8> = Vec::new();

    for (idx, zoom) in zooms.iter().enumerate() {
        if cancel_token.is_cancelled() {
            return Err("任务已取消".to_string());
        }

        let level_count = per_level_counts.get(idx).copied().unwrap_or(0);
        let progress_span = if idx == zooms.len() - 1 {
            (100.0_f64 - progress_offset).max(0.0)
        } else {
            (level_count as f64 / total_for_progress as f64) * (100.0-preparation_span)
        };
        // MBTiles/GPKG 多 zoom 写入同一个文件，不需要为每个 zoom 单独建文件
        let req_format = ExportFormat::from_str(&request.format);
        // 单文件输出（mbtiles/gpkg）和原始瓦片目录（tiles/pbf）都共用一个 save_path，不按 zoom 切分
        let level_save_path = if req_format.separate_file_per_zoom() {
            zoom_level_save_path(&save_path, *zoom, multi_zoom)?
        } else {
            save_path.clone()
        };
        let level_temp_dir = if multi_zoom {
            base_temp_dir.join(format!("z{}", zoom))
        } else {
            base_temp_dir.clone()
        };
        crate::fs_util::ensure_minimum_free_space(&level_temp_dir)?;

        if multi_zoom {
            let msg = format!("正在处理 z{}（{}/{}）", zoom, idx + 1, zooms.len());
            tm.update_progress(task_id, TaskStatus::Downloading, progress_offset, completed_offset, failed_offset, Some(msg.clone()));
            let _ = app.emit(&event_name, TaskProgressPayload {
                task_id: task_id.to_string(),
                status: "downloading".to_string(),
                progress: progress_offset,
                completed: completed_offset,
                total: total_tiles,
                message: Some(msg),
            });
        }

        let result = loop {
            let attempt = execute_zoom_level(
                app,
                tm,
                task_id,
                cancel_token,
                pause_control,
                &request,
                source.clone(),
                &diagnostic_sources[1..],
                *zoom,
                level_save_path.clone(),
                level_temp_dir.clone(),
                progress_offset,
                progress_span,
                completed_offset,
                failed_offset,
                total_tiles,
                min_export_success_ratio,
                &tianditu_tokens,
                repair_waiters,
            ).await;
            if !matches!(&attempt, Err(reason) if reason == crate::downloader::DEFER_GAP_REPAIR) {
                break attempt?;
            }
            // Unwind the current level before queuing so parked repairs hold no tile maps.
            repair_waiters = None;
            tm.queue_gap_repair(task_id);
            task_log(app, tm, task_id, "INFO", "本批还有任务等待下载，已保留瓦片，缺块补漏排到队尾");
            drop(permit.take());
            permit = enter_task_batch(slots.as_deref(), tm, task_id, cancel_token, pause_control).await?;
        };
        if cancel_token.is_cancelled() { return Err("任务已取消".into()); }

        total_file_size = total_file_size.saturating_add(result.file_size);
        actual_total = actual_total.saturating_add(result.actual_count);
        failed_total = failed_total.saturating_add(result.failed_count);
        no_data_total = no_data_total.saturating_add(result.no_data);
        pyramid_built &= result.pyramid_built;
        completed_offset = completed_offset.saturating_add(result.actual_count.saturating_sub(result.failed_count));
        failed_offset = failed_offset.saturating_add(result.failed_count);
        progress_offset = (progress_offset + progress_span).min(100.0);

        // Issue #31：低成功率级别跳过导出，记录待决策列表
        if !result.exported {
            any_skipped_export = true;
            skipped_zooms.push(*zoom);
        }

        if multi_zoom {
            let level_msg = if !result.exported {
                format!("z{} 跳过导出（成功 {} 张 / 共 {} 张）", zoom, result.success_count, result.actual_count)
            } else {
                format!(
                    "z{} 完成（成功 {} 张，无数据 {} 张，失败 {} 张）",
                    zoom, result.success_count, result.no_data, result.failed_count
                )
            };
            tm.update_progress(task_id, TaskStatus::Downloading, progress_offset.min(99.0), completed_offset, failed_offset, Some(level_msg.clone()));
            let _ = app.emit(&event_name, TaskProgressPayload {
                task_id: task_id.to_string(),
                status: "downloading".to_string(),
                progress: progress_offset.min(99.0),
                completed: completed_offset,
                total: total_tiles,
                message: Some(level_msg),
            });
        }
    }

    let total_elapsed = start_time.elapsed();
    let size_mb = total_file_size as f64 / 1024.0 / 1024.0;
    let mut done_msg = format!("=== 任务完成 === 文件大小: {:.1} MB，总耗时: {:.1}s", size_mb, total_elapsed.as_secs_f64());
    if multi_zoom {
        done_msg.push_str(&format!("，级别: z{}~z{}", zooms[0], zooms[zooms.len() - 1]));
    }
    if no_data_total > 0 {
        done_msg.push_str(&format!("，无数据瓦片: {}", no_data_total));
    }
    task_log(app, tm, task_id, "INFO", &done_msg);

    // ===== Issue #31：按 any_skipped_export / failed_total 分支决定任务终态 =====
    if any_skipped_export {
        // 有级别成功率低于阈值，跳过导出，缓存保留待用户决策
        // 不调 remove_task_file / cleanup_temp_dir，让 export_partial_task / resume_task 可用
        let zooms_str = skipped_zooms.iter().map(|z| format!("z{}", z)).collect::<Vec<_>>().join(", ");
        let pause_msg = format!(
            "{} 级别成功率低于阈值 {:.0}%，缓存已保留，请选择「补漏重试」或「强制按现状导出」",
            zooms_str, min_export_success_ratio * 100.0
        );
        task_log(app, tm, task_id, "WARN", &pause_msg);
        if !tm.mark_pending_decision(task_id, pause_msg.clone()) { return Err("任务已停止".into()); }
        let _ = app.emit(&event_name, TaskProgressPayload {
            task_id: task_id.to_string(),
            status: "pending_decision".to_string(),
            progress: progress_offset.min(99.0),
            completed: actual_total.saturating_sub(failed_total),
            total: actual_total,
            message: Some(pause_msg),
        });
        // 不写历史记录（任务尚未完成）
        return Ok(());
    }

    // 全部级别均已导出，按 failed_total 决定 Completed / CompletedWithGaps
    let has_gaps = failed_total > 0;
    // 历史记录：CompletedWithGaps 仍记 DownloadStatus::Completed，前端按 failed_count > 0 区分
    let log_metadata = tm.get_log_metadata(task_id).unwrap_or_default();
    let mut record = DownloadRecord::new(
        task_name.to_string(),
        request.source.clone(),
        source_name.to_string(),
        request.zoom,
        request.format.clone(),
        save_path,
        total_file_size,
        actual_total,
        failed_total,
        DownloadStatus::Completed,
    ).with_log_metadata(&log_metadata)
     .with_duration(total_elapsed.as_secs())
     .with_pyramid(pyramid_built);
    if multi_zoom {
        record.output_zooms = zooms;
    }
    commit_output_history(app, tm, task_id, record, has_gaps).await?;
    let (status_str, msg) = if has_gaps {
        // Issue #31：CompletedWithGaps 保留 task_file + temp_dir 供「补漏重导」/
        // 「强制按现状导出」复用；用户从列表移除时由 remove_task 统一清理
        if !tm.complete_task_with_gaps(task_id, total_file_size, failed_total) { return Err("任务已停止".into()); }
        ("completed_with_gaps", format!("完成但有 {} 张缺块", failed_total))
    } else {
        if !tm.complete_task(task_id, total_file_size) { return Err("任务已停止".into()); }
        ("completed", "完成!".to_string())
    };

    let _ = app.emit(&event_name, TaskProgressPayload {
        task_id: task_id.to_string(),
        status: status_str.to_string(),
        progress: 100.0,
        completed: actual_total.saturating_sub(failed_total),
        total: actual_total,
        message: Some(msg),
    });

    Ok(())
}

/// 获取所有活动任务
static TRACK_OUTCOMES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[tauri::command]
pub fn set_task_outcome_tracking(enabled: bool) {
    TRACK_OUTCOMES.store(enabled, std::sync::atomic::Ordering::Release);
}

pub(crate) fn retain_task_outcome(task: &TaskInfo) {
    if !TRACK_OUTCOMES.load(std::sync::atomic::Ordering::Acquire) || task.finished_at_ms.is_none() { return; }
    if let Err(error) = crate::history::HistoryStore::global().and_then(|store| save_task_outcome_snapshot(store, task)) {
        log::warn!("无法保存任务终态: {error}");
    }
}

fn save_task_outcome_snapshot(store: &crate::history::HistoryStore, task: &TaskInfo) -> Result<(), String> {
    let Some(finished) = task.finished_at_ms else { return Ok(()) };
    let status = match task.status {
        TaskStatus::Completed => "completed",
        TaskStatus::CompletedWithGaps => "completed_with_gaps",
        TaskStatus::Failed => "failed",
        TaskStatus::Cancelled => "cancelled",
        _ => return Ok(()),
    };
    let Ok(started) = chrono::DateTime::parse_from_rfc3339(&task.created_at) else { return Ok(()) };
    if uuid::Uuid::parse_str(&task.id).is_err() { return Ok(()); }
    store.save_task_outcome(&task.id, started.timestamp_millis(), status, finished)
}

#[tauri::command]
pub async fn get_task_outcomes(after: i64, since: i64) -> Result<Vec<crate::history::StoredTaskOutcome>, String> {
    if !TRACK_OUTCOMES.load(std::sync::atomic::Ordering::Acquire) { return Ok(Vec::new()); }
    history_blocking(move |store| store.task_outcomes(after.max(0), since)).await
}

#[tauri::command]
pub fn get_active_tasks(task_manager: State<'_, Arc<TaskManager>>) -> Vec<TaskInfo> {
    task_manager.get_all_tasks()
}

/// 获取任务日志
#[tauri::command]
pub fn get_task_logs(task_manager: State<'_, Arc<TaskManager>>, task_id: String) -> Vec<TaskLog> {
    task_manager.get_logs(&task_id)
}

/// 按日志文件路径读取日志（用于历史任务日志回看）
#[tauri::command]
pub fn read_log_file(task_manager: State<'_, Arc<TaskManager>>, file_path: String) -> Result<Vec<TaskLog>, String> {
    // 安全校验：仅允许读取日志目录下的文件
    let log_dir_str = task_manager.get_log_dir();
    let log_dir = std::path::Path::new(&log_dir_str);
    let target = std::path::Path::new(&file_path);
    match (target.canonicalize(), log_dir.canonicalize()) {
        (Ok(abs_target), Ok(abs_dir)) if abs_target.starts_with(&abs_dir) => {
            TaskManager::read_log_file_by_path(&file_path)
        }
        _ if !target.exists() => Err("日志已清理或不存在".to_string()),
        _ => Err("日志路径不合法".to_string()),
    }
}

/// 获取日志目录路径
#[tauri::command]
pub fn get_log_dir(task_manager: State<'_, Arc<TaskManager>>) -> String {
    task_manager.get_log_dir()
}

/// 探测指定位置和层级的瓦片是否有数据
#[derive(Debug, Serialize)]
pub struct ProbeResult {
    pub has_data: bool,
    pub status_code: u16,
    pub content_length: usize,
    pub message: String,
}

#[tauri::command]
pub async fn probe_tile(
    source_key: String,
    zoom: u8,
    lat: f64,
    lng: f64,
    tianditu_token: Option<String>,
    proxy: Option<String>,
) -> Result<ProbeResult, String> {
    let sources = get_tile_sources(tianditu_token.clone());
    let source = sources
        .get(&source_key)
        .ok_or_else(|| format!("未知图源: {}", source_key))?
        .clone();
    crate::historical_sources::validate_zoom(&source.url, zoom)?;

    // 构造 tile 坐标
    let (tx, ty) = tile::latlng_to_tile(lat, lng, zoom);
    let tile_coord = tile::TileCoord { x: tx, y: ty, z: zoom };

    if source_key.starts_with("geovis_") {
        let bytes = crate::geovis::fetch_tile(&source_key, zoom, tx, ty).await?;
        return Ok(ProbeResult { has_data: true, status_code: 200, content_length: bytes.len(),
            message: "星图真实影像瓦片验证通过".into() });
    }

    // 复用 TileDownloader 的 URL 构造与请求头
    let downloader = TileDownloader::new_preview(source, proxy.as_deref())?;
    let url = downloader.get_tile_url_public(&tile_coord);
    let headers = downloader.get_headers_public();
    let client = downloader.client();

    // Preflight must also try backups, otherwise an exhausted primary can
    // incorrectly trigger the user's "stop on empty probe" setting.
    let token_pool = crate::tianditu_tokens::is_tianditu_url(&url).then(||
        crate::tianditu_tokens::TiandituTokens::for_task(tianditu_token.as_deref(), Arc::new(|_| {})));
    let mut probe_attempt = 0;
    let (resp, probe_used_public_token, _probe_permit) = loop {
        let selected = token_pool.as_ref().map(|pool| pool.current()).transpose()?;
        let used_public_token = selected.as_ref().is_some_and(|selected| selected.token == config::TIANDITU_DEFAULT_TOKEN);
        let request_url = selected.as_ref().map(|selected| crate::tianditu_tokens::token_url(&url, &selected.token));
        let permit = crate::tile_requests::acquire(request_url.as_deref().unwrap_or(&url)).await;
        if let (Some(pool), Some(used)) = (&token_pool, selected.as_ref()) {
            if pool.current()?.token != used.token { continue; }
        }
        let resp = client.get(request_url.as_deref().unwrap_or(&url)).headers(headers.clone())
            .send().await.map_err(|e| format!("请求失败: {}", e.without_url()))?;
        if let (Some(pool), Some(selected)) = (&token_pool, selected.as_ref()) {
            if matches!(resp.status().as_u16(), 401 | 403) {
                if pool.reject(selected, &format!("HTTP {}", resp.status().as_u16())).is_ok() {
                    drop(resp);
                    drop(permit);
                    probe_attempt = 0;
                    continue;
                }
            }
        }
        if matches!(resp.status().as_u16(), 429 | 503) {
            let delay = crate::downloader::retry_after(resp.headers(), probe_attempt);
            if let Some(permit) = &permit { permit.limited(delay); }
            if resp.status().as_u16() == 429 {
                if let (Some(pool), Some(selected)) = (&token_pool, selected.as_ref()) { pool.record_rate_limit(selected); }
            }
            if delay <= std::time::Duration::from_secs(60) && probe_attempt < 2 {
                drop(resp);
                drop(permit);
                tokio::time::sleep(delay).await;
                probe_attempt += 1;
                continue;
            }
        }
        break (resp, used_public_token, permit);
    };

    let status_code = resp.status().as_u16();

    if !resp.status().is_success() {
        let is_tianditu = crate::tianditu_tokens::is_tianditu_url(&url);
        let detail = crate::downloader::service_error_detail(resp).await;
        let uses_public_token = probe_used_public_token;
        let token_kind = if uses_public_token {
            "当前使用 GeoD 内置的公开共享 Key，其额度和可用性不受保证"
        } else {
            "当前使用你在设置中填写的天地图 Token"
        };
        let message = match (is_tianditu, status_code) {
            (true, 401) => format!(
                "天地图 HTTP 401：Token 无效或未通过认证。{}；请检查 Token，建议前往天地图控制台申请或更换自己的 Token",
                token_kind
            ),
            (true, 418) => format!(
                "天地图 HTTP 418：请求被服务防护拦截或 Token 异常。{}；请检查 Token 和服务状态后重试",
                token_kind
            ),
            (true, 403) => format!(
                "天地图 HTTP 403：Token 无权限、请求来源受限或 Key 已失效。{}；请检查授权设置或更换自己的 Token",
                token_kind
            ),
            (true, 429) => format!(
                "天地图 HTTP 429：服务限制请求，不能据此判断额度耗尽。{}；请稍后重试，当前 Token 已保留",
                token_kind
            ),
            (false, 401) => "HTTP 401（Token 未通过认证）".to_string(),
            (false, 403) if proxy.as_deref().is_some_and(|value| !value.trim().is_empty()) => {
                "HTTP 403（服务拒绝访问；当前请求经过代理，请核对请求头、授权和服务状态）"
                    .to_string()
            }
            (false, 403) => {
                "HTTP 403（服务拒绝访问；请核对请求头、授权和服务状态）"
                    .to_string()
            }
            _ => format!("HTTP {}", status_code),
        };
        return Ok(ProbeResult {
            has_data: false,
            status_code,
            content_length: 0,
            message: format!("{message}{detail}"),
        });
    }

    let bytes = resp.bytes().await.map_err(|e| format!("读取失败: {}", e))?;
    let content_length = bytes.len();
    if crate::tile_payload::validate(&bytes, None).is_ok() {
        if let Some(permit) = &_probe_permit { permit.succeeded(); }
    }

    if crate::historical_sources::is_weld_url(&url) {
        let valid_image = crate::tile_payload::validate(&bytes, None).is_ok();
        let has_data = valid_image && !crate::historical_sources::is_no_data_tile(&url, &bytes);
        return Ok(ProbeResult { has_data, status_code, content_length,
            message: if has_data { "NASA WELD imagery verified / 年度合成影像有效" }
                else { "NASA WELD has no imagery here / 该区域在此合成年份无有效影像，请切换年份或区域" }.into() });
    }

    // 启发式判断：卫星/影像 tile 通常 > 5KB，空白/占位 tile 通常 < 1KB
    let has_data = content_length > 1000;
    let message = if has_data {
        format!("瓦片有效 ({}B)", content_length)
    } else {
        format!("瓦片可能为空 ({}B)，该区域在此层级可能无数据", content_length)
    };

    Ok(ProbeResult {
        has_data,
        status_code,
        content_length,
        message,
    })
}

/// 取消任务
#[tauri::command]
pub fn cancel_task(
    app: AppHandle,
    task_manager: State<'_, Arc<TaskManager>>,
    task_id: String,
) -> bool {
    let ok = task_manager.cancel_task(&task_id);
    if ok {
        // 立即将 UI 状态切到"已取消"，避免等待下载循环响应 token
        task_manager.mark_cancelled(&task_id);
        let _ = app.emit(&format!("task-progress-{}", task_id), TaskProgressPayload {
            task_id: task_id.clone(),
            status: "cancelled".to_string(),
            progress: 0.0,
            completed: 0,
            total: 0,
            message: Some("已取消".to_string()),
        });
        let _ = app.emit("task-list-updated", ());
    }
    ok
}

/// 暂停/恢复任务
#[tauri::command]
pub fn toggle_pause_task(
    app: AppHandle,
    task_manager: State<'_, Arc<TaskManager>>,
    task_id: String,
) -> bool {
    let (ok, paused) = task_manager.toggle_pause(&task_id);
    if ok {
        let queued = !paused && task_manager.task_status(&task_id) == Some(TaskStatus::Pending);
        let status = if paused { "paused" } else if queued { "pending" } else { "downloading" };
        let msg = if paused { "已暂停" } else if queued { "等待批量任务名额" } else { "已恢复下载" };
        task_log(&app, &task_manager, &task_id, "INFO", msg);
        let _ = app.emit(&format!("task-progress-{}", task_id), TaskProgressPayload {
            task_id: task_id.clone(),
            status: status.to_string(),
            progress: 0.0, // 前端会保留当前进度
            completed: 0,
            total: 0,
            message: Some(msg.to_string()),
        });
    }
    ok
}

/// 移除已完成的任务
///
/// 失败和缺块完成的任务可能仍保留续传数据。确认终态后再清理。
#[tauri::command]
pub async fn remove_task(
    task_manager: State<'_, Arc<TaskManager>>,
    task_id: String,
) -> Result<(), String> {
    let _operation = task_manager.begin_task_operation(&task_id)?;
    if !matches!(task_manager.task_status(&task_id), Some(TaskStatus::Failed | TaskStatus::CompletedWithGaps | TaskStatus::Completed | TaskStatus::Cancelled)) {
        return Err("任务已不存在或仍在进行中，请刷新任务列表".into());
    }
    task_manager.wait_for_finished_worker(&task_id).await;
    let task_manager = Arc::clone(&task_manager);
    tokio::task::spawn_blocking(move || {
        discard_output_receipt(&task_id)?;
        if !task_manager.remove_finished(&task_id) {
            return Err("任务已不存在或仍在进行中，请刷新任务列表".into());
        }
        crate::task::cleanup_temp_dir(&task_id);
        crate::task::remove_task_file(&task_id);
        Ok(())
    })
    .await
    .map_err(|e| format!("处理任务文件失败: {e}"))?
}

// ============ 断点续传相关命令 ============

/// 获取可恢复的任务列表（排除仍在本次进程任务管理器中的任务）
#[tauri::command]
pub async fn get_resumable_tasks(
    app: AppHandle, task_manager: State<'_, Arc<TaskManager>>,
) -> Result<Vec<crate::task::ResumableSummary>, String> {
    let manager = Arc::clone(&task_manager);
    tokio::task::spawn_blocking(move || {
        let mut recovered = false;
        if let Ok(entries) = std::fs::read_dir(crate::task::tasks_dir()) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|ext| ext != "result") { continue; }
                let Some(id) = path.file_stem().and_then(|id| id.to_str()) else { continue };
                let Ok(_operation) = manager.begin_task_operation(id) else { continue };
                if manager.task_status(id).is_some() { continue; }
                match recover_output(id) {
                    Ok(Some(_)) => recovered = true,
                    Ok(None) => {},
                    Err(error) => log::warn!("恢复导出回执失败: {error}"),
                }
            }
        }
        if recovered { let _ = app.emit("download-history-updated", ()); }
        manager.resumable_tasks()
    })
        .await
        .map_err(|e| format!("读取中断任务失败: {e}"))
}

fn refresh_task_tianditu_token(request: &mut DownloadRequest, settings: &AppSettings) {
    request.tianditu_token = crate::tianditu_tokens::normalize_tokens(
        settings.tianditu_token.as_deref(), &settings.tianditu_backup_tokens,
    ).into_iter().next();
}

/// 恢复下载任务
#[tauri::command]
pub async fn resume_task(
    app: AppHandle,
    task_manager: State<'_, Arc<TaskManager>>,
    task_id: String,
    batch: Option<BatchOptions>,
) -> Result<CreateTaskResult, String> {
    let work = crate::update_download::begin_work()?;
    let _operation = task_manager.begin_task_operation(&task_id)?;
    // 暂停仍有工作线程，继续时使用 toggle_pause_task。
    if !matches!(
        task_manager.task_status(&task_id),
        None | Some(TaskStatus::PendingDecision | TaskStatus::CompletedWithGaps | TaskStatus::Failed)
    ) {
        return Err("当前任务状态无法重试，请刷新任务列表".into());
    }

    task_manager.wait_for_finished_worker(&task_id).await;
    if let Some(tile_count) = finish_interrupted_output(&app, &task_manager, &task_id).await? {
        return Ok(CreateTaskResult { task_id, tile_count });
    }

    // 读取持久化任务
    let mut persisted = crate::task::load_task_file(&task_id)
        .filter(|saved| saved.task_id == task_id)
        .ok_or_else(|| "未找到可恢复的任务".to_string())?;
    let regroup = batch.is_some();
    let slots = task_manager.resume_batch_slots(&mut persisted.batch, batch)?;
    let updated_count = requested_tile_count(&persisted.request);
    if regroup || persisted.tile_count != updated_count {
        persisted.tile_count = updated_count;
        crate::task::save_task_file(&persisted)?;
    }

    let mut request = persisted.request.clone();
    // A resumed task must use the latest saved credentials, including clears.
    let current_settings = SettingsManager::new()?.get()?;
    refresh_task_tianditu_token(&mut request, &current_settings);
    let task_name = persisted.task_name.clone();
    let source_name = persisted.source_name.clone();
    let tile_count = persisted.tile_count;
    let work_dir = crate::task::resolved_task_work_dir(&persisted);
    let save_path = request.save_path.clone()
        .ok_or_else(|| "未指定保存路径".to_string())?;
    
    let sources = get_tile_sources(request.tianditu_token.clone());
    let source = if let Some(src) = sources.get(&request.source) {
        src.clone()
    } else if crate::earth_history::is_source(&request.source) {
        crate::earth_history::source(&request.source)?
    } else if let Some(version_id) = request.source.strip_prefix("wayback_") {
        let date = source_name
            .rsplit(' ')
            .next()
            .filter(|s| s.len() >= 8)
            .unwrap_or("");
        crate::wayback::make_tile_source(version_id, date)
    } else {
        return Err(format!("未知图源: {}", request.source));
    };

    validate_offline_sources(&request, &source)?;

    // 注册任务（复用原 task_id）
    let (cancel_token, pause_control, worker) = task_manager.create_worker(
        task_id.clone(),
        task_name.clone(),
        request.source.clone(),
        source_name.clone(),
        request.zoom,
        request.format.clone(),
        save_path.clone(),
        tile_count,
    );
    
    let tm = Arc::clone(&task_manager);
    let tid = task_id.clone();
    let req_source_r = request.source.clone();
    let req_zoom_r = request.zoom;
    let req_format_r = request.format.clone();
    let task_name_r = task_name.clone();
    let source_name_r = source_name.clone();
    
    tokio::spawn(async move {
        let _work = work;
        let _worker = worker;
        let result = execute_download_task(
            &app, &tm, &tid, &cancel_token, &pause_control,
            request, source, save_path.clone(), work_dir, slots,
            tile_count, &task_name, &source_name,
        ).await;
        
        match result {
            Ok(_) => {},
            Err(e) => {
                let failed = tm.try_fail_task(&tid, e.clone());
                if cancel_token.is_cancelled() {
                    task_log(&app, &tm, &tid, "WARN", "任务已取消");
                    crate::task::cleanup_temp_dir(&tid);
                    crate::task::remove_task_file(&tid);
                    tm.mark_cancelled(&tid);
                    let _ = app.emit(&format!("task-progress-{}", tid), TaskProgressPayload {
                        task_id: tid,
                        status: "cancelled".to_string(),
                        progress: 0.0, completed: 0, total: tile_count,
                        message: Some("已取消".to_string()),
                    });
                } else if failed {
                    let recoverable_message = format!("任务失败: {}。任务数据已保留，可稍后恢复", e);
                    task_log(&app, &tm, &tid, "ERROR", &recoverable_message);
                    // 失败也记录到历史
                    let log_metadata = tm.get_log_metadata(&tid).unwrap_or_default();
                    let mut record = DownloadRecord::new(
                        task_name_r,
                        req_source_r,
                        source_name_r,
                        req_zoom_r,
                        req_format_r,
                        save_path.clone(),
                        0,
                        tile_count,
                        0,
                        DownloadStatus::Failed,
                    ).with_log_metadata(&log_metadata);
                    record.error = Some(e);
                    persist_history_record(&app, record).await;
                    let _ = app.emit(&format!("task-progress-{}", tid), TaskProgressPayload {
                        task_id: tid,
                        status: "failed".to_string(),
                        progress: 0.0, completed: 0, total: tile_count,
                        message: Some(recoverable_message),
                    });
                }
            }
        }
    });
    
    Ok(CreateTaskResult { task_id, tile_count })
}

/// 扫描 temp_dir 下指定 zoom 级别已下载的瓦片文件，重建 tile_files HashMap
/// （Issue #31 强制导出 / 多 zoom 级别支持子目录布局）
fn scan_temp_dir_for_zoom(
    base_temp_dir: &Path,
    current_zoom: u8,
    multi_zoom: bool,
) -> HashMap<(u32, u32), crate::merger::TileSource> {
    let zoom_dir = if multi_zoom {
        base_temp_dir.join(format!("z{}", current_zoom))
    } else {
        base_temp_dir.to_path_buf()
    };
    let mut tile_files = HashMap::new();
    collect_work_tiles(&zoom_dir, &mut tile_files);
    collect_work_tiles(&zoom_dir.join("__composited"), &mut tile_files);
    tile_files
}

// Composite tiles replace their base coordinates. Uncovered coordinates retain the base.
fn collect_work_tiles(directory: &Path, tile_files: &mut HashMap<(u32, u32), crate::merger::TileSource>) {
    if let Ok(entries) = std::fs::read_dir(directory) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let x = match path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .and_then(|value| value.parse::<u32>().ok())
                {
                    Some(x) => x,
                    None => continue,
                };
                if let Ok(y_entries) = std::fs::read_dir(&path) {
                    for y_entry in y_entries.flatten() {
                        let y_path = y_entry.path();
                        if y_path.extension().is_some_and(|ext| ext.to_string_lossy().contains("part")) { continue; }
                        let y = match y_path
                            .file_stem()
                            .and_then(|name| name.to_str())
                            .and_then(|value| value.parse::<u32>().ok())
                        {
                            Some(y) => y,
                            None => continue,
                        };
                        if crate::tile_payload::valid_file(&y_path) {
                            tile_files.insert(
                                (x, y),
                                crate::merger::TileSource::from_path(y_path),
                            );
                        }
                    }
                }
                continue;
            }
            if !path.is_file() {
                continue;
            }
            let stem = match path.file_stem().and_then(|s| s.to_str()) {
                Some(s) => s,
                None => continue,
            };
            // 文件名格式: {x}_{y}.png
            if let Some((xs, ys)) = stem.split_once('_') {
                if let (Ok(x), Ok(y)) = (xs.parse::<u32>(), ys.parse::<u32>()) {
                    if crate::tile_payload::valid_file(&path) {
                        tile_files.insert((x, y), crate::merger::TileSource::from_path(path));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod batch_export_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore = "writes and verifies 800 single-tile GeoTIFFs"]
    async fn batch_exports_800_geotiffs_with_only_two_active_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let manager = Arc::new(TaskManager::new_with_log_dir(dir.path().join("logs")));
        let batch = BatchOptions { id: uuid::Uuid::new_v4().to_string(), limit: 2 };
        let tile = dir.path().join("tile.png");
        image::RgbImage::from_pixel(256, 256, image::Rgb([44u8, 92, 124])).save(&tile).unwrap();
        let tiles = Arc::new(HashMap::from([((0, 0), merger::TileSource::from_path(tile))]));
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let mut jobs = tokio::task::JoinSet::new();
        for index in 0..800 {
            let manager = manager.clone();
            let slots = manager.slots_for_batch(Some(&batch)).unwrap().unwrap();
            let (active, peak, tiles) = (active.clone(), peak.clone(), tiles.clone());
            let id = index.to_string();
            let path = dir.path().join(format!("{id}.tif"));
            let (cancel, pause) = manager.create_task(id.clone(), id.clone(), "test".into(),
                "Test".into(), 1, "geotiff".into(), path.to_string_lossy().into_owned(), 1);
            jobs.spawn(async move {
                let _permit = enter_task_batch(Some(&slots), &manager, &id, &cancel, &pause).await.unwrap();
                peak.fetch_max(active.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                let size = tokio::task::spawn_blocking(move || {
                    let bounds = tile::get_merged_bounds(0, 0, 0, 0, 1);
                    let size = streaming_tiff::merge_and_export_streaming_with_budget(
                        &tiles, 0, 0, 0, 0, &bounds, &path, "lzw", None, 1_048_576u64,
                    ).unwrap();
                    let result = image::open(path).unwrap().to_rgb8();
                    assert_eq!(result.dimensions(), (256, 256));
                    assert_eq!(result.get_pixel(128, 128).0, [44, 92, 124]);
                    size
                }).await.unwrap();
                manager.complete_task(&id, size);
                active.fetch_sub(1, Ordering::SeqCst);
            });
        }
        while let Some(result) = jobs.join_next().await { result.unwrap(); }
        assert_eq!(peak.load(Ordering::SeqCst), 2);
        assert_eq!(manager.get_all_tasks().iter().filter(|t| t.status == TaskStatus::Completed).count(), 800);
    }
}

#[cfg(test)]
mod resumable_tile_scan_tests {
    use super::*;

    #[test]
    fn offline_validation_covers_custom_sources_and_overlays() {
        let mut request: DownloadRequest = serde_json::from_value(serde_json::json!({
            "bounds": {"north": 1, "south": 0, "east": 1, "west": 0},
            "zoom": 1, "source": "google_satellite", "format": "mbtiles"
        })).unwrap();
        // Use built-in fixtures directly, not the user's mutable source settings.
        let sources = config::get_tile_sources(None);
        let mut source = sources["google_satellite"].clone();
        source.id = "custom-osm-copy".into();
        source.url = "https://tile.openstreetmap.org./{z}/{x}/{y}.png".into();
        assert!(validate_offline_sources_in(&request, &source, &sources).unwrap_err().starts_with("OSM_OFFLINE_FORBIDDEN:"));
        request.overlay_sources = Some(vec!["osm".into()]);
        let source = &sources["google_satellite"];
        assert!(validate_offline_sources_in(&request, source, &sources).is_err());
        request.overlay_sources = None;
        assert!(validate_offline_sources_in(&request, source, &sources).is_ok());
    }

    #[test]
    fn no_data_tiles_are_not_counted_as_real_failures() {
        assert_eq!(real_failure_count(12, 12), 0);
        assert_eq!(real_failure_count(12, 7), 5);
        assert_eq!(real_failure_count(3, 8), 0);
    }

    #[test]
    fn terminal_snapshots_and_sqlite_receipts_share_the_transition_timestamp() {
        let temp = tempfile::tempdir().unwrap();
        let manager = TaskManager::new_with_log_dir(temp.path().join("logs"));
        let store = crate::history::HistoryStore::open_at(&temp.path().join("history")).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let create = || {
            manager.create_task(id.clone(), "Task".into(), "source".into(), "Source".into(), 1,
                "geotiff".into(), "sample.tif".into(), 1);
        };
        create();
        let task = || manager.get_all_tasks().pop().unwrap();
        assert!(serde_json::to_value(task()).unwrap().get("finished_at_ms").is_none());
        assert!(manager.try_fail_task(&id, "offline".into()));
        let failed = task();
        let failure_time = failed.finished_at_ms.unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert!(!manager.try_fail_task(&id, "late".into()));
        assert_eq!(task().finished_at_ms, Some(failure_time));
        save_task_outcome_snapshot(&store, &failed).unwrap();
        save_task_outcome_snapshot(&store, &task()).unwrap();
        create();
        assert!(task().finished_at_ms.is_none());
        save_task_outcome_snapshot(&store, &task()).unwrap();
        assert!(manager.complete_task(&id, 64));
        let completed = task();
        let success_time = completed.finished_at_ms.unwrap();
        assert!(success_time > failure_time);
        manager.mark_cancelled(&id);
        assert_eq!(task().status, TaskStatus::Completed);
        assert_eq!(task().finished_at_ms, Some(success_time));
        save_task_outcome_snapshot(&store, &completed).unwrap();
        let rows = store.task_outcomes(0, 0).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].finished, rows[0].status.as_str()), (failure_time, "failed"));
        assert_eq!((rows[1].finished, rows[1].status.as_str()), (success_time, "completed"));
    }

    #[test]
    fn receipt_replays_db_failure_and_post_commit_interruption_without_harming_raster() {
        const FAULT_DIR: &str = "GEOD_RECEIPT_CRASH_TEST_DIR";
        if let Some(dir) = std::env::var_os(FAULT_DIR) {
            let dir = PathBuf::from(dir);
            let receipt = FinishedOutput::read(&dir.join("job.result")).unwrap().unwrap();
            let store = HistoryStore::open_at(&dir.join("database")).unwrap();
            receipt.commit(&dir.join("job.result"), &store, || std::process::exit(73)).unwrap();
            panic!("expected child exit at work cleanup");
        }
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("database");
        let store = HistoryStore::open_at(&db).unwrap();
        let out = dir.path().join("map.tif");
        image::RgbImage::from_pixel(16, 16, image::Rgb([3, 44, 67])).save(&out).unwrap();
        let size = out.metadata().unwrap().len();
        let record = DownloadRecord::new("test".into(),"local".into(),"Local".into(),8,"geotiff".into(),
            out.to_string_lossy().into_owned(),size,1,0,DownloadStatus::Completed);
        let id = record.id.clone();
        let path = FinishedOutput::path(dir.path(), "job").unwrap();
        let checkpoint = dir.path().join("resume.json");
        std::fs::write(&checkpoint, "saved").unwrap();
        let receipt = FinishedOutput::new(record, false).unwrap();
        receipt.stage(&path).unwrap();
        let db_handle = rusqlite::Connection::open(db.join("history.db")).unwrap();
        db_handle.execute_batch("CREATE TRIGGER reject_result BEFORE INSERT ON download_history
            BEGIN SELECT RAISE(ABORT, 'injected storage failure'); END;").unwrap();
        assert!(receipt.commit(&path, &store, || panic!("cannot clean work on failure")).is_err());
        assert!(store.get(&id).unwrap().is_none());
        assert!(checkpoint.is_file() && path.is_file());
        db_handle.execute_batch("DROP TRIGGER reject_result").unwrap();
        drop(db_handle);
        drop(store);
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "commands::resumable_tile_scan_tests::receipt_replays_db_failure_and_post_commit_interruption_without_harming_raster"])
            .env(FAULT_DIR, dir.path()).status().unwrap();
        assert_eq!(child.code(), Some(73));
        assert!(checkpoint.exists() && path.exists());
        let reopened = HistoryStore::open_at(&db).unwrap();
        let recovered = FinishedOutput::read(&path).unwrap().unwrap();
        recovered.commit(&path, &reopened, || std::fs::remove_file(&checkpoint).unwrap()).unwrap();
        assert!(!path.exists() && !checkpoint.exists());
        assert_eq!(reopened.page(1, 4).unwrap().total, 1);
        assert_eq!(reopened.get(&id).unwrap().unwrap().file_size, size);
        assert_eq!(image::open(&out).unwrap().to_rgb8().get_pixel(2, 2).0, [3, 44, 67]);

        let partial = FinishedOutput { keep_work: true, ..recovered };
        partial.stage(&path).unwrap();
        partial.commit(&path, &reopened, || panic!("partial export retains work")).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn receipts_check_all_real_outputs_and_never_infer_a_raw_grid_from_its_directory() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("map.png");
        let mut record = DownloadRecord::new("set".into(),"local".into(),"Local".into(),7,"png".into(),
            base.to_string_lossy().into_owned(),12,2,0,DownloadStatus::Completed);
        record.output_zooms = vec![7, 9];
        let files: Vec<_> = [7,9].iter().map(|&z| zoom_level_output_path(&base,z)).collect();
        for p in &files {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, [1;6]).unwrap();
        }
        let receipt = FinishedOutput::new(record.clone(), false).unwrap();
        assert!(receipt.outputs_still_match());
        std::fs::write(&files[1], [1;4]).unwrap();
        assert!(!receipt.outputs_still_match());
        std::fs::remove_file(&files[0]).unwrap();
        assert!(!receipt.outputs_still_match());
        for format in ["mbtiles", "gpkg"] {
            let package = dir.path().join(format!("set.{format}"));
            std::fs::write(&package, [1;12]).unwrap();
            record.format = format.into();
            record.file_path = package.to_string_lossy().into_owned();
            let receipt = FinishedOutput::new(record.clone(), false).unwrap();
            assert_eq!(receipt.file_stamps.as_ref().unwrap().len(), 1);
            assert!(receipt.outputs_still_match());
            std::fs::remove_file(package).unwrap();
            assert!(!receipt.outputs_still_match());
        }
        record.format = "tiles".into();
        record.file_path = dir.path().to_string_lossy().into_owned();
        assert!(!FinishedOutput::new(record, false).unwrap().outputs_still_match());
    }

    #[tokio::test]
    async fn terminal_task_operations_wait_for_the_original_worker_to_release_files() {
        let dir = tempfile::tempdir().unwrap();
        let tm = TaskManager::new_with_log_dir(dir.path().into());
        let (_cancel, _pause, worker) = tm.create_worker("one".into(),"job".into(),"source".into(),
            "name".into(),8,"geotiff".into(),"one.tif".into(),1);
        assert!(tm.cancel_task("one"));
        tm.mark_cancelled("one");
        let wait = tm.wait_for_finished_worker("one");
        tokio::pin!(wait);
        assert!(tokio::time::timeout(std::time::Duration::from_millis(20), &mut wait).await.is_err());
        drop(worker);
        tokio::time::timeout(std::time::Duration::from_secs(1), wait).await.unwrap();
    }

    #[test]
    fn finished_output_commit_and_cancellation_are_mutually_exclusive() {
        let dir = tempfile::tempdir().unwrap();
        let tm = TaskManager::new_with_log_dir(dir.path().into());
        for id in ["saving", "cancelled"] {
            tm.create_task(id.into(),"job".into(),"source".into(),"name".into(),8,"geotiff".into(),"map.tif".into(),1);
        }
        assert!(tm.cancel_task("cancelled"));
        assert!(tm.begin_output_commit("cancelled").is_err());
        tm.begin_output_commit("saving").unwrap();
        assert!(!tm.cancel_task("saving"));
        assert!(tm.complete_task("saving", 2048));
    }

    #[test]
    fn forced_export_uses_composited_pixels_and_retains_uncovered_coordinates() {
        let temp = tempfile::tempdir().unwrap();
        let zoom = temp.path().join("z8");
        let x = zoom.join("7");
        std::fs::create_dir_all(&x).unwrap();
        let background = image::RgbImage::from_pixel(256, 256, image::Rgb([5u8, 10, 15]));
        background.save(x.join("4.png")).unwrap();
        background.save(x.join("5.png")).unwrap();
        let label = zoom.join("overlay.png");
        image::RgbImage::from_pixel(256, 256, image::Rgb([205u8,55,55])).save(&label).unwrap();
        let layered = zoom.join("__composited").join("7").join("4.png");
        assert!(crate::overlay::composite_tile_to_disk(&merger::TileSource::from_path(x.join("4.png")),
            &[merger::TileSource::from_path(label)], &layered).unwrap());
        std::fs::copy(&layered, layered.with_file_name("6.overlay-part")).unwrap();
        let tiles = scan_temp_dir_for_zoom(temp.path(), 8, true);
        assert_eq!(tiles.len(), 2);
        let pixel = |coord| image::load_from_memory(&tiles[&coord].bytes().unwrap()).unwrap().to_rgb8().get_pixel(3,3).0;
        assert_eq!(pixel((7,4)), [205,55,55]);
        assert_eq!(pixel((7,5)), [5,10,15]);
        let out = temp.path().join("merged.tif");
        let bounds = tile::get_merged_bounds(7,4,7,5,8);
        streaming_tiff::merge_and_export_streaming(&tiles,7,4,7,5,&bounds,&out,"none",None).unwrap();
        let rgb = image::open(&out).unwrap().to_rgb8();
        assert_eq!(rgb.get_pixel(3,3).0, [205,55,55]);
        assert_eq!(rgb.get_pixel(3,259).0, [5,10,15]);
    }

    #[test]
    fn multi_zoom_pyramids_follow_outputs_and_validate_before_touching_any_file() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("points.tif");
        let mut record = DownloadRecord::new("sample".into(),"osm".into(),"OSM".into(),8,"geotiff".into(),
            base.to_string_lossy().into(),0,2,0,DownloadStatus::Completed);
        let a = zoom_level_output_path(&base,8);
        let b = zoom_level_output_path(&base,10);
        for path in [&a,&b] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path,b"sample").unwrap();
        }
        record.output_zooms = vec![8,10];
        assert_eq!(history_pyramid_paths(&record).unwrap(), [a.clone(), b.clone()]);
        let store = crate::history::HistoryStore::open_at(&temp.path().join("history")).unwrap();
        store.add(&record).unwrap();
        assert_eq!(store.get(&record.id).unwrap().unwrap().output_zooms,[8,10]);
        record.output_zooms.clear();
        let log = temp.path().join("job.log");
        let mut writer = crate::task_log::TaskLogWriter::open(&log).unwrap();
        for msg in ["多级别下载将按 [8,10] 串行执行","--- 级别 z8 完成 --- 文件大小: 2 MB","--- 级别 z10 完成 --- 文件大小: 3 MB"] {
            writer.append("INFO", msg).unwrap();
        }
        drop(writer);
        record.log_file = Some(log.to_string_lossy().into_owned());
        assert_eq!(history_pyramid_paths(&record).unwrap(),[a,b.clone()]);
        std::fs::remove_file(&b).unwrap();
        assert!(history_pyramid_paths(&record).unwrap_err().contains("z10"));
    }

    #[test]
    fn scans_sharded_and_legacy_tile_files() {
        let dir = tempfile::tempdir().unwrap();
        let sharded_dir = dir.path().join("123");
        std::fs::create_dir_all(&sharded_dir).unwrap();
        image::RgbImage::new(2, 2).save(sharded_dir.join("456.png")).unwrap();
        image::RgbImage::new(2, 2).save(dir.path().join("7_8.png")).unwrap();
        std::fs::write(dir.path().join("9_10.png"), b"<html>Access blocked</html>").unwrap();

        let tiles = scan_temp_dir_for_zoom(dir.path(), 10, false);

        assert!(tiles.contains_key(&(123, 456)));
        assert!(tiles.contains_key(&(7, 8)));
        assert!(!tiles.contains_key(&(9, 10)));
    }
}

/// 强制按现状导出部分失败任务（Issue #31）
///
/// 适用场景：任务因成功率低于 `min_export_success_ratio` 停留在 `Paused` 待决策状态时，
/// 用户主动选择"强制按现状导出"。跳过下载循环，从 temp_dir 重建 tile_files 直接走流式导出。
/// 缺失瓦片在输出栅格中表现为白底（PNG/GeoTIFF）或 NoData（DEM）。
///
/// 完成后任务标 `CompletedWithGaps`，写历史记录，清理 temp_dir + 持久化文件。
///
/// 当前支持：GeoTIFF / DEM (Terrarium GeoTIFF) / PNG 三种流式格式。
/// MBTiles / GPKG / 原始瓦片目录请走"补漏重试"路径补齐再导出。
#[tauri::command]
pub async fn export_partial_task(
    app: AppHandle,
    task_manager: State<'_, Arc<TaskManager>>,
    task_id: String,
) -> Result<(), String> {
    let work = crate::update_download::begin_work()?;
    let _operation = task_manager.begin_task_operation(&task_id)?;
    if !matches!(task_manager.task_status(&task_id),
        None | Some(TaskStatus::PendingDecision | TaskStatus::CompletedWithGaps | TaskStatus::Failed)
    ) {
        return Err("当前任务状态无法强制导出，请刷新任务列表".into());
    }
    task_manager.wait_for_finished_worker(&task_id).await;
    if finish_interrupted_output(&app, &task_manager, &task_id).await?.is_some() { return Ok(()) }
    let persisted = crate::task::load_task_file(&task_id)
        .filter(|saved| saved.task_id == task_id)
        .ok_or_else(|| "未找到可恢复的任务".to_string())?;
    let slots = task_manager.slots_for_batch(persisted.batch.as_ref())?;

    let mut request = persisted.request.clone();
    // A resumed task must use the latest saved credentials, including clears.
    let current_settings = SettingsManager::new()?.get()?;
    refresh_task_tianditu_token(&mut request, &current_settings);
    let task_name = persisted.task_name.clone();
    let source_name = persisted.source_name.clone();
    let total_estimated = requested_tile_count(&request);
    let save_path = request
        .save_path
        .clone()
        .ok_or_else(|| "未指定保存路径".to_string())?;

    let sources = get_tile_sources(request.tianditu_token.clone());
    let source = if let Some(source) = sources.get(&request.source) {
        source.clone()
    } else if crate::earth_history::is_source(&request.source) {
        crate::earth_history::source(&request.source)?
    } else if let Some(version_id) = request.source.strip_prefix("wayback_") {
        crate::wayback::make_tile_source(version_id, "")
    } else {
        return Err(format!("未知图源: {}", request.source));
    };
    if let Some(id)=request.source.strip_prefix("earth_keyhole_") { if crate::earth_history::keyhole::Context::load(id)?.tiles.is_none(){return Err("历史影像索引尚未准备完成，请先继续任务".into());} }
    validate_offline_sources(&request, &source)?;

    // 2) 校验格式（仅支持流式格式）
    let format = ExportFormat::from_str(&request.format);
    let is_dem = crate::dem::is_dem_source(&request.source);
    if !matches!(format, ExportFormat::GeoTiff | ExportFormat::Png) && !is_dem {
        return Err(format!(
            "强制导出当前仅支持 GeoTIFF / DEM / PNG，请走「补漏重试」路径补齐缺块后导出 (当前格式 {})",
            request.format
        ));
    }

    // 3) 校验 temp_dir
    let base_temp_dir = crate::task::resolved_task_work_dir(&persisted)
        .ok_or("任务缺少工作目录")?;
    if !base_temp_dir.exists() {
        return Err("临时目录不存在，缓存已被清理，无法强制导出".to_string());
    }
    let base_temp_dir = crate::task::current_work_tiles(&base_temp_dir)?;

    // 4) 推算 zoom 列表（同 execute_download_task）
    let z_min = request.zoom;
    let z_max = request.zoom_max.unwrap_or(z_min).max(z_min);
    let zooms: Vec<u8> = if let Some(levels) = request
        .zoom_levels
        .as_ref()
        .filter(|l| !l.is_empty())
    {
        let mut v: Vec<u8> = levels
            .iter()
            .copied()
            .filter(|z| (1..=22).contains(z))
            .collect();
        v.sort_unstable();
        v.dedup();
        if v.is_empty() {
            (z_min..=z_max).collect()
        } else {
            v
        }
    } else {
        (z_min..=z_max).collect()
    };
    let multi_zoom = zooms.len() > 1;

    let (cancel, pause, worker) = task_manager.create_worker(
        task_id.clone(), task_name.clone(), request.source.clone(), source_name.clone(),
        request.zoom, request.format.clone(), save_path.clone(), total_estimated,
    );

    let event_name = format!("task-progress-{}", task_id);
    let tm_arc = Arc::clone(&task_manager);
    let app_clone = app.clone();
    let tid = task_id.clone();
    let req_clone = request.clone();
    let task_name_for_record = task_name.clone();
    let source_name_for_record = source_name.clone();
    let save_path_for_record = save_path.clone();

    // 6) spawn 后台导出
    tokio::spawn(async move {
        let _work = work;
        let _worker = worker;
        let _permit = match enter_task_batch(slots.as_deref(), &tm_arc, &tid, &cancel, &pause).await {
            Ok(permit) => permit,
            Err(_) if cancel.is_cancelled() => { tm_arc.mark_cancelled(&tid); return; }
            Err(error) => { tm_arc.fail_task(&tid, error); return; }
        };
        let start = std::time::Instant::now();
        task_log(&app_clone, &tm_arc, &tid, "INFO", "=== 强制按现状导出任务开始 ===");
        task_log(&app_clone, &tm_arc, &tid, "INFO", &format!(
            "格式: {}, 级别: {:?}", req_clone.format, zooms
        ));

        let mut total_file_size = 0u64;
        let mut total_exported = 0u32;
        let mut exported_levels = Vec::new();
        let mut zoom_failures: Vec<(u8, String)> = Vec::new();

        for (idx, zoom) in zooms.iter().enumerate() {
            if cancel.is_cancelled() { tm_arc.mark_cancelled(&tid); return; }
            tm_arc.update_progress(
                &tid,
                TaskStatus::Exporting,
                (idx as f64 / zooms.len() as f64) * 100.0,
                total_exported,
                0,
                Some(format!("强制导出 z{}（{}/{}）", zoom, idx + 1, zooms.len())),
            );

            let mut tile_files = scan_temp_dir_for_zoom(&base_temp_dir, *zoom, multi_zoom);
            if req_clone.crop_to_shape && req_clone.polygon.is_some() {
                request_coverage(&req_clone, *zoom).retain_cached(&mut tile_files);
            }
            if tile_files.is_empty() {
                task_log(&app_clone, &tm_arc, &tid, "WARN", &format!(
                    "z{} 临时目录无可用瓦片，跳过", zoom
                ));
                zoom_failures.push((*zoom, "无可用瓦片".into()));
                continue;
            }

            let level_save_path = if multi_zoom {
                match zoom_level_save_path(&save_path_for_record, *zoom, multi_zoom) {
                    Ok(p) => p,
                    Err(e) => {
                        task_log(&app_clone, &tm_arc, &tid, "ERROR", &format!(
                            "z{} 计算输出路径失败: {}", zoom, e
                        ));
                        zoom_failures.push((*zoom, e));
                        continue;
                    }
                }
            } else {
                save_path_for_record.clone()
            };

            // 计算瓦片矩阵
            let (x_min, y_min, x_max, y_max, cols, rows) =
                tile::get_tile_matrix_size(&req_clone.bounds, *zoom);
            let actual_count = tile_files.len() as u32;
            task_log(&app_clone, &tm_arc, &tid, "INFO", &format!(
                "z{} 强制导出 {} 张已下载瓦片，缺失部分留白/NoData", zoom, actual_count
            ));

            // 多边形裁剪：Vec<Vec<PolygonCoord>> → Vec<Vec<merger::PolygonPoint>>
            let has_crop = req_clone.crop_to_shape && req_clone.polygon.is_some();
            let polygons_owned: Option<Vec<Vec<merger::PolygonPoint>>> = if has_crop {
                req_clone.polygon.as_ref().map(|polys| {
                    polys
                        .iter()
                        .map(|ring| {
                            ring.iter()
                                .map(|p| merger::PolygonPoint { lat: p.lat, lng: p.lng })
                                .collect()
                        })
                        .collect()
                })
            } else if crate::earth_history::is_source(&req_clone.source) {
                Some(Vec::new())
            } else {
                None
            };
            let compression = req_clone.compression.clone();
            // 从 (x_min, y_min, x_max, y_max, zoom) 推算导出 TileBounds（与 execute_zoom_level 一致）
            let merged_bounds = tile::get_merged_bounds(x_min, y_min, x_max, y_max, *zoom);
            let save_p = std::path::PathBuf::from(&level_save_path);
            let zoom_is_dem = is_dem;
            let zoom_format = format;
            let generate_sidecars = req_clone.generate_sidecars;
            let earth_source_id = req_clone.source.clone();
            let output_zoom = *zoom;

            let span = 100.0 / zooms.len() as f64;
            let progress = (zoom_is_dem || zoom_format == ExportFormat::GeoTiff).then(|| tiff_progress(
                &app_clone, &tm_arc, &tid, (idx as f64 * span)..((idx + 1) as f64 * span).min(99.0),
                total_exported, 0, total_estimated,
            ).with_cancellation(cancel.clone()));
            let stream_cancel = cancel.clone();
            let result = tokio::task::spawn_blocking(move || -> Result<u64, String> {
                let polygons = polygons_owned.as_deref();
                let size = if let Some(options) = progress {
                    let write = if zoom_is_dem {
                        streaming_tiff::merge_and_export_dem_streaming_with_budget
                    } else {
                        streaming_tiff::merge_and_export_streaming_with_budget
                    };
                    write(&tile_files, x_min, y_min, x_max, y_max, &merged_bounds,
                        &save_p, &compression, polygons, options)
                } else {
                    streaming_raster::merge_and_export_streaming_png_cancellable(
                        &tile_files, x_min, y_min, x_max, y_max,
                        &merged_bounds, &save_p, polygons, Some(&stream_cancel),
                    )
                }?;
                if crate::earth_history::is_source(&earth_source_id) {
                    crate::earth_history::write_manifest_for_grid(&save_p,&earth_source_id,&merged_bounds,cols*config::TILE_SIZE,rows*config::TILE_SIZE,output_zoom)?;
                }
                if generate_sidecars && (zoom_is_dem || zoom_format == ExportFormat::GeoTiff) {
                    write_sidecars_for_grid(
                        &save_p,
                        &merged_bounds,
                        cols,
                        rows,
                    )?;
                }
                Ok(size)
            })
            .await
            .map_err(|e| format!("spawn_blocking 失败: {}", e));

            match result {
                Ok(Ok(size)) => {
                    total_file_size = total_file_size.saturating_add(size);
                    total_exported = total_exported.saturating_add(actual_count);
                    exported_levels.push(*zoom);
                    task_log(&app_clone, &tm_arc, &tid, "INFO", &format!(
                        "z{} 强制导出完成，文件大小: {:.1} MB",
                        zoom, size as f64 / 1024.0 / 1024.0
                    ));
                }
                Ok(Err(e)) | Err(e) => {
                    task_log(&app_clone, &tm_arc, &tid, "ERROR", &format!(
                        "z{} 强制导出失败: {}", zoom, e
                    ));
                    zoom_failures.push((*zoom, e));
                }
            }
        }

        if cancel.is_cancelled() { tm_arc.mark_cancelled(&tid); return; }
        let elapsed = start.elapsed();

        if total_exported == 0 {
            let detail = zoom_failures.first().map(|(z, error)| format!("，z{z}：{error}")).unwrap_or_default();
            let err_msg = format!("强制导出全部失败：{} 个级别未导出{detail}", zoom_failures.len());
            task_log(&app_clone, &tm_arc, &tid, "ERROR", &err_msg);
            if !tm_arc.try_fail_task(&tid, err_msg.clone()) { return; }
            let metadata = tm_arc.get_log_metadata(&tid).unwrap_or_default();
            let mut record = DownloadRecord::new(task_name_for_record, req_clone.source.clone(),
                source_name_for_record, req_clone.zoom, req_clone.format.clone(), save_path_for_record,
                0, total_estimated, 0, DownloadStatus::Failed)
                .with_log_metadata(&metadata).with_duration(elapsed.as_secs());
            record.error = Some(err_msg.clone());
            persist_history_record(&app_clone, record).await;
            let _ = app_clone.emit(&event_name, TaskProgressPayload {
                task_id: tid.clone(),
                status: "failed".to_string(),
                progress: 0.0,
                completed: 0,
                total: total_estimated,
                message: Some(err_msg),
            });
            // 不清 temp_dir，方便用户重试
            return;
        }

        task_log(&app_clone, &tm_arc, &tid, "INFO", &format!(
            "=== 强制导出完成 === 文件大小: {:.1} MB，耗时: {:.1}s",
            total_file_size as f64 / 1024.0 / 1024.0,
            elapsed.as_secs_f64()
        ));

        // Issue #31：保留 task_file + temp_dir 供「补漏重导」复用，
        // 用户从列表「移除」时由 remove_task 命令统一清理
        // 估算缺块数：tile_count - total_exported
        let failed_estimate = total_estimated.saturating_sub(total_exported);
        // 历史记录
        let log_metadata = tm_arc.get_log_metadata(&tid).unwrap_or_default();
        let mut record = DownloadRecord::new(
            task_name_for_record,
            req_clone.source.clone(),
            source_name_for_record,
            req_clone.zoom,
            req_clone.format.clone(),
            save_path_for_record,
            total_file_size,
            total_estimated,
            failed_estimate,
            DownloadStatus::Completed,
        )
        .with_log_metadata(&log_metadata)
        .with_duration(elapsed.as_secs());
        if multi_zoom { record.output_zooms = exported_levels; }
        if let Err(error) = commit_output_history(&app_clone, &tm_arc, &tid, record, true).await {
            if tm_arc.try_fail_task(&tid, error.clone()) {
                task_log(&app_clone, &tm_arc, &tid, "ERROR", &error);
            }
            return;
        }
        if !tm_arc.complete_task_with_gaps(&tid, total_file_size, failed_estimate) { return; }
        let _ = app_clone.emit(&event_name, TaskProgressPayload {
            task_id: tid.clone(),
            status: "completed_with_gaps".to_string(),
            progress: 100.0,
            completed: total_exported,
            total: total_estimated,
            message: Some(format!("强制导出完成，缺失约 {} 张瓦片", failed_estimate)),
        });
    });

    Ok(())
}

/// 丢弃可恢复的任务
///
/// `delete_cache=true`：连同 .partial 缓存目录一起删除（彻底清理）
/// `delete_cache=false`：仅移除任务条目，保留缓存供下次复用
#[tauri::command]
pub async fn discard_resumable_task(
    task_manager: State<'_, Arc<TaskManager>>,
    task_id: String,
    delete_cache: Option<bool>,
) -> Result<(), String> {
    let _operation = task_manager.begin_task_operation(&task_id)?;
    if !matches!(task_manager.task_status(&task_id), None | Some(TaskStatus::Cancelled)) {
        return Err("任务状态已变化，请刷新任务列表".into());
    }
    task_manager.wait_for_finished_worker(&task_id).await;
    tokio::task::spawn_blocking(move || {
        discard_output_receipt(&task_id)?;
        if delete_cache.unwrap_or(true) {
            crate::task::cleanup_temp_dir(&task_id);
        }
        crate::task::remove_task_file(&task_id);
        Ok(())
    })
    .await
    .map_err(|e| format!("处理任务文件失败: {e}"))?
}

/// 获取省份列表
#[tauri::command]
pub fn get_provinces() -> Vec<AdminRegion> {
    admin::get_provinces()
}

/// 获取城市列表
#[tauri::command]
pub async fn get_cities(province_code: String) -> Result<Vec<AdminRegion>, String> {
    admin::get_cities(&province_code).await
}

/// 获取区县列表
#[tauri::command]
pub async fn get_districts(city_code: String) -> Result<Vec<AdminRegion>, String> {
    admin::get_districts(&city_code).await
}

/// 获取行政区边界 GeoJSON
/// to_wgs84: 是否转换为 WGS-84 坐标系（默认 true，Google 地图等 GCJ-02 图源应传 false）
#[tauri::command]
pub async fn get_admin_boundary(code: String, to_wgs84: Option<bool>) -> Result<serde_json::Value, String> {
    admin::get_admin_boundary(&code, to_wgs84.unwrap_or(true)).await
}

/// 地名搜索
#[tauri::command]
pub async fn geocode_search(
    query: String,
    tianditu_token: Option<String>,
) -> Result<Vec<GeocodeResult>, String> {
    admin::geocode_search(&query, tianditu_token.as_deref()).await
}

// ============ 下载范围书签 ============

#[tauri::command]
pub async fn list_region_bookmarks() -> Result<Vec<RegionBookmark>, String> {
    region_bookmark_blocking(|store| store.list()).await
}

#[tauri::command]
pub async fn create_region_bookmark(
    name: String,
    bounds: BookmarkBounds,
    polygon: Option<BookmarkPolygon>,
    areas: Option<crate::selection_areas::SelectionAreas>,
) -> Result<RegionBookmark, String> {
    region_bookmark_blocking(move |store| store.create(name, bounds, polygon, areas)).await
}

#[tauri::command]
pub async fn rename_region_bookmark(
    id: String,
    name: String,
) -> Result<RegionBookmark, String> {
    region_bookmark_blocking(move |store| store.rename(&id, name)).await
}

#[tauri::command]
pub async fn delete_region_bookmark(id: String) -> Result<(), String> {
    region_bookmark_blocking(move |store| store.delete(&id)).await
}

// ============ 历史记录相关命令 ============

/// 获取下载历史记录
#[tauri::command]
pub async fn get_download_history(page: Option<u32>, page_size: Option<u32>) -> Result<HistoryPage, String> {
    history_blocking(move |store| store.page(page.unwrap_or(1), page_size.unwrap_or(50))).await
}

/// 添加下载记录
#[tauri::command]
pub async fn add_download_record(
    name: String,
    source: String,
    source_name: String,
    zoom: u8,
    format: String,
    file_path: String,
    file_size: u64,
    tile_count: u32,
    failed_count: u32,
    success: bool,
) -> Result<DownloadRecord, String> {
    let status = if success { DownloadStatus::Completed } else { DownloadStatus::Failed };
    let record = DownloadRecord::new(
        name, source, source_name, zoom, format, file_path, file_size, tile_count, failed_count, status
    );
    
    let stored = record.clone();
    history_blocking(move |store| store.add(&stored)).await?;
    Ok(record)
}

/// 删除下载记录
#[tauri::command]
pub async fn delete_download_record(task_manager: State<'_, Arc<TaskManager>>, id: String) -> Result<(), String> {
    let active = task_manager.active_log_paths();
    let lookup_id = id.clone();
    let path = history_blocking(move |store| {
        Ok(store
            .get(&lookup_id)?
            .and_then(|record| record.log_file.map(PathBuf::from)))
    })
    .await?;
    if let Some(path) = path {
        remove_history_logs(vec![path], active, None).await?;
    }
    history_blocking(move |store| store.delete(&id).map(|_| ())).await?;
    Ok(())
}

/// 清空所有下载记录
#[tauri::command]
pub async fn clear_download_history(task_manager: State<'_, Arc<TaskManager>>) -> Result<(), String> {
    let active = task_manager.active_log_paths();
    let log_dir = task_manager.log_dir_path();
    let paths = history_blocking(|store| {
        Ok(store.referenced_log_paths()?.into_iter().collect::<Vec<_>>())
    })
    .await?;
    remove_history_logs(paths, active, Some(log_dir)).await?;
    history_blocking(|store| store.clear().map(|_| ())).await?;
    Ok(())
}

fn history_pyramid_paths(record: &DownloadRecord) -> Result<Vec<PathBuf>, String> {
    let base = Path::new(&record.file_path);
    let mut levels = record.output_zooms.clone();
    if levels.is_empty() {
        // Older rows have only a nominal path. Their logs identify each level actually written.
        if let Some(log) = record.log_file.as_deref().and_then(|p| crate::task_log::read_log_file(Path::new(p)).ok()) {
            let last_run = log.iter().rposition(|line| line.message == "=== 任务开始 ===").unwrap_or(0);
            let log = &log[last_run..];
            // Successful multi-level jobs write all planned levels. The level list is logged
            // before tile processing, so it survives the size cap on long task logs.
            let planned = log.iter().rev().find_map(|line| {
                let label = line.message.strip_prefix("多级别下载将按 [")?.split_once(']')?.0;
                if let Some((lo, hi)) = label.split_once('~') {
                    let (lo, hi) = (lo.parse::<u8>().ok()?, hi.parse::<u8>().ok()?);
                    return (lo <= hi && hi <= 24).then(|| (lo..=hi).collect::<Vec<_>>());
                }
                label.split(',').map(|z| z.trim().parse::<u8>().ok().filter(|z| *z <= 24)).collect()
            });
            let last_partial = log.iter().rposition(|line| line.message.starts_with("=== 强制按现状导出任务开始"));
            if let Some(start) = last_partial {
                for line in &log[start..] {
                    if let Some(z) = line.message.strip_prefix('z').and_then(|s| s.split_once(" 强制导出完成"))
                        .and_then(|(z, _)| z.parse::<u8>().ok()) {
                        levels.push(z);
                    }
                }
                // A single-level forced export writes directly to the base path.
                let partial_multi = log[start..].iter().any(|line| line.message.starts_with("格式: ") &&
                    line.message.split_once("级别: [").is_some_and(|(_, list)| list.contains(',')));
                if !partial_multi && base.is_file() { levels.clear(); }
            } else if let Some(planned) = planned {
                levels = planned;
            }
        }
    }
    levels.sort_unstable();
    levels.dedup();
    let paths = if levels.is_empty() { vec![base.to_owned()] } else {
        levels.into_iter().map(|z| zoom_level_output_path(base, z)).collect()
    };
    for path in &paths {
        if !path.is_file() { return Err(format!("文件不存在: {}", path.display())); }
    }
    Ok(paths)
}

/// 为已有 TIFF 文件补建金字塔
#[tauri::command]
pub async fn build_pyramid_for_file(
    app: tauri::AppHandle,
    record_id: String,
    file_path: String,
) -> Result<(), String> {
    let _work = crate::update_download::begin_work()?;
    let id = record_id.clone();
    let record = history_blocking(move |store| {
        store.get(&id)?.ok_or_else(|| "历史记录不存在".to_string())
    }).await?;
    if record.file_path != file_path {
        return Err("文件路径与历史记录不一致".into());
    }
    let file_size = tokio::task::spawn_blocking(move || -> Result<u64, String> {
        let paths = history_pyramid_paths(&record)?;
        let mut size = 0u64;
        for path in &paths {
            let app = app.clone();
            let id = record.id.clone();
            pyramid::build_pyramid(path, pyramid::PyramidOptions {
                progress_cb: Some(Box::new(move |current, total| {
                    let _ = app.emit("pyramid-progress", serde_json::json!({
                        "record_id": id, "current": current, "total": total,
                    }));
                })),
                ..Default::default()
            })?;
            size = size.saturating_add(path.metadata().map_err(|e| e.to_string())?.len());
        }
        Ok(size)
    }).await.map_err(|e| format!("线程异常: {}", e))??;

    history_blocking(move |store| {
        let mut record = store.get(&record_id)?.ok_or_else(|| "历史记录不存在".to_string())?;
        record.has_pyramid = true;
        record.file_size = file_size;
        store.update(&record)
    }).await?;

    Ok(())
}

/// 打开文件所在目录
///
/// 多 zoom 下载（GeoTIFF/PNG/JPEG）时，历史记录里的 `file_path` 只是原始基准路径，
/// 真实文件分布在 `z<N>/` 子目录，因此原路径并不存在。这里逐级向上回退到第一个
/// 实际存在的目录，保证「打开文件夹」按钮始终能定位到下载产物所在目录。
#[tauri::command]
pub fn open_file_location(file_path: String, require_file_exists: Option<bool>) -> Result<(), String> {
    let path = Path::new(&file_path);

    let dir: std::path::PathBuf = if require_file_exists.unwrap_or(false) {
        crate::osm_output::require_output_file(path)?;
        path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new(".")).to_path_buf()
    } else if path.is_dir() {
        path.to_path_buf()
    } else if path.is_file() {
        path.parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| path.to_path_buf())
    } else {
        // 路径不存在：向上回退寻找最近的现有目录
        let mut cur = path.parent();
        let mut found: Option<std::path::PathBuf> = None;
        while let Some(p) = cur {
            if p.exists() && p.is_dir() {
                found = Some(p.to_path_buf());
                break;
            }
            cur = p.parent();
        }
        found.unwrap_or_else(|| std::path::PathBuf::from("."))
    };

    open::that(dir)
        .map_err(|e| format!("打开文件夹失败: {}", e))
}

/// 打开文件
#[tauri::command]
pub fn open_file(file_path: String) -> Result<(), String> {
    open::that(&file_path)
        .map_err(|e| format!("打开文件失败: {}", e))
}

// ============ 设置相关命令 ============

/// 获取应用设置
#[tauri::command]
pub fn get_settings() -> Result<AppSettings, String> {
    let manager = SettingsManager::new()?;
    let mut settings = manager.get()?;
    if let Some(api_key) = settings
        .deepseek_api_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        crate::assistant::set_api_key(api_key)?;
        settings.deepseek_api_key = None;
        manager.save(&settings)?;
        log::info!("已将 DeepSeek API Key 从 settings.json 迁移到系统凭据库");
    }
    Ok(settings)
}

/// 保存应用设置
#[tauri::command]
pub fn save_settings(mut settings: AppSettings) -> Result<(), String> {
    if crate::cache_migration::is_migrating() {
        return Err("缓存正在迁移，暂时不能保存设置".to_string());
    }
    let manager = SettingsManager::new()?;
    if let Some(api_key) = settings
        .deepseek_api_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        crate::assistant::set_api_key(api_key)?;
    }
    settings.deepseek_api_key = None;
    settings.tianditu_token = settings.tianditu_token.as_deref()
        .map(str::trim).filter(|value| !value.is_empty()).map(str::to_owned);
    settings.tianditu_backup_tokens = crate::tianditu_tokens::normalize_tokens(
        None, &settings.tianditu_backup_tokens,
    ).into_iter().filter(|token| Some(token.as_str()) != settings.tianditu_token.as_deref()).collect();
    manager.save(&settings)?;
    crate::tianditu_tokens::settings_saved(&settings);
    crate::tile_requests::settings_saved(&settings);
    // 同步全局 TLS 严格性开关，避免用户变更后仍需重启才生效
    crate::config::set_allow_invalid_certs(settings.allow_invalid_certs);
    // 同步瓦片缓存配置
    crate::tile_cache::set_enabled(settings.tile_cache_enabled);
    if let Some(dir) = settings
        .tile_cache_dir
        .as_ref()
        .filter(|d| !d.trim().is_empty())
    {
        crate::tile_cache::set_root_dir(std::path::PathBuf::from(dir));
    } else {
        crate::tile_cache::set_root_dir(crate::tile_cache::CacheConfig::default_root());
    }
    crate::tile_cache::set_max_total_bytes(
        settings.tile_cache_max_size_mb.saturating_mul(1024 * 1024),
    );
    std::thread::spawn(|| crate::tile_cache::Store::global().request_capacity_check());
    Ok(())
}

// ============ 矢量数据下载命令 ============

/// 创建 OSM 矢量数据下载任务（非阻塞）
#[tauri::command]
pub async fn create_osm_download_task(
    app: AppHandle,
    task_manager: State<'_, Arc<TaskManager>>,
    bounds: Bounds,
    feature_type: String,
    save_path: String,
    proxy: Option<String>,
    polygon: Option<crate::selection_areas::SelectionAreas>,
    task_name: String,
) -> Result<CreateTaskResult, String> {
    let work = crate::update_download::begin_work()?;
    let save_path = crate::osm_output::absolute_output(&save_path)?.to_string_lossy().into_owned();
    let task_id = uuid::Uuid::new_v4().to_string();
    let (cancel_token, _pause_control, worker) = task_manager.create_worker(
        task_id.clone(), task_name, "osm_vector".into(), "OSM Overpass".into(),
        0, "geojson".into(), save_path.clone(), 0,
    );
    let tm = Arc::clone(&task_manager);
    let tid = task_id.clone();
    tokio::spawn(async move {
        let _work = work;
        let _worker = worker;
        let event_name = format!("task-progress-{}", tid);
        task_log(&app, &tm, &tid, "INFO", &format!("OSM 保存位置: {}", save_path));
        tm.update_progress(&tid, TaskStatus::Downloading, 20.0, 0, 0, Some("正在请求 Overpass API...".into()));
        let _ = app.emit(&event_name, TaskProgressPayload {
            task_id: tid.clone(), status: "downloading".into(), progress: 20.0,
            completed: 0, total: 0, message: Some("正在请求 Overpass API...".into()),
        });
        let result: Result<u64, String> = async {
            let geojson = tokio::select! {
                biased;
                _ = cancel_token.cancelled() => return Err("已取消".into()),
                result = crate::admin::download_osm_features_with_progress(
                    bounds.south, bounds.west, bounds.north, bounds.east,
                    &feature_type, proxy.as_deref(), polygon.as_ref(),
                    |message| {
                        if let Some(json)=message.strip_prefix("OVERPASS_DIAGNOSTIC:") {
                            if let Ok(diagnostic)=serde_json::from_str::<crate::execution_diagnostic::ExecutionDiagnostic>(json) {
                                tm.set_execution_diagnostic(&tid,diagnostic);
                            }
                            return;
                        }
                        let level = if message.starts_with("OVERPASS_ERROR:") { "WARN" } else { "INFO" };
                        task_log(&app, &tm, &tid, level, &message);
                        tm.update_progress(&tid, TaskStatus::Downloading, 20.0, 0, 0, Some(message.clone()));
                        let _ = app.emit(&event_name, TaskProgressPayload {
                            task_id: tid.clone(), status: "downloading".into(), progress: 20.0,
                            completed: 0, total: 0, message: Some(message),
                        });
                    },
                ) => result?,
            };
            if cancel_token.is_cancelled() { return Err("已取消".into()); }
            tm.update_progress(&tid, TaskStatus::Exporting, 80.0, 0, 0, Some("正在保存并核验文件...".into()));
            let _ = app.emit(&event_name, TaskProgressPayload {
                task_id: tid.clone(), status: "exporting".into(), progress: 80.0,
                completed: 0, total: 0, message: Some("正在保存并核验文件...".into()),
            });
            let path = PathBuf::from(&save_path); let cancel = cancel_token.clone();
            tokio::task::spawn_blocking(move || crate::osm_output::write_geojson(&path, &geojson, || cancel.is_cancelled()))
                .await.map_err(|e| format!("保存线程失败: {e}"))?
        }.await;
        // Read the accepted terminal state: cancellation must never be emitted
        // or archived as completion if it won the task manager's terminal guard.
        let Some(task) = crate::osm_output::settle_task(&tm, &tid, result, cancel_token.is_cancelled()) else { return };
        let (status, message, progress) = match &task.status {
            TaskStatus::Completed => ("completed", format!("文件已保存: {}", save_path), 100.0),
            TaskStatus::Failed => ("failed", task.error.clone().unwrap_or_else(|| "OSM 下载失败".into()), task.progress),
            TaskStatus::Cancelled => ("cancelled", "已取消".into(), task.progress),
            _ => return,
        };
        task_log(&app, &tm, &tid, if status == "failed" { "ERROR" } else { "INFO" }, &message);
        if let Some(record) = crate::osm_output::history_record(&task) {
            let metadata = tm.get_log_metadata(&tid).unwrap_or_default();
            if !persist_history_record(&app, record.with_log_metadata(&metadata)).await {
                task_log(&app, &tm, &tid, "WARN", "历史记录暂未写入；当前任务及保存路径仍保留，请勿删除任务。");
            }
        }
        let _ = app.emit(&event_name, TaskProgressPayload {
            task_id: tid, status: status.into(), progress, completed: 0, total: 0, message: Some(message),
        });
    });
    Ok(CreateTaskResult { task_id, tile_count: 0 })
}

/// 下载 OSM 数据
#[tauri::command]
pub async fn download_osm_data(
    bounds: Bounds,
    feature_type: String,
    save_path: String,
    proxy: Option<String>,
    polygon: Option<crate::selection_areas::SelectionAreas>,
) -> Result<String, String> {
    let _work = crate::update_download::begin_work()?;
    use crate::admin::download_osm_features;
    
    let geojson = download_osm_features(
        bounds.south, bounds.west, bounds.north, bounds.east,
        &feature_type,
        proxy.as_deref(),
        polygon.as_ref()
    ).await?;
    
    let path = crate::osm_output::absolute_output(&save_path)?;
    tokio::task::spawn_blocking(move || {
        crate::osm_output::write_geojson(&path, &geojson, || false)?;
        Ok(path.to_string_lossy().into_owned())
    }).await.map_err(|e| format!("保存线程失败: {e}"))?
}

/// 下载行政边界并保存到文件
#[tauri::command]
pub async fn download_admin_boundary_file(
    code: String,
    save_path: String,
) -> Result<String, String> {
    let _work = crate::update_download::begin_work()?;
    let geojson = admin::get_admin_boundary(&code, true).await?;
    
    let content = serde_json::to_string_pretty(&geojson)
        .map_err(|e| format!("序列化失败: {}", e))?;
    std::fs::write(&save_path, &content)
        .map_err(|e| format!("保存文件失败: {}", e))?;
    
    Ok(save_path)
}

const UPDATE_MANIFEST_URL: &str = "https://laogao.xyz/packages/latest/update.json";
const GITHUB_LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/gaopengbin/geo-downloader/releases/latest";
const GITHUB_RELEASES_URL: &str =
    "https://api.github.com/repos/gaopengbin/geo-downloader/releases?per_page=5";

#[tauri::command]
pub fn get_update_target() -> (&'static str, &'static str) {
    (std::env::consts::OS, std::env::consts::ARCH)
}

/// 获取更新信息。稳定版优先使用镜像清单，失败后回退 GitHub。
#[tauri::command]
pub async fn get_update_info(prerelease: bool) -> Result<serde_json::Value, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(12))
        .user_agent("GeoDownloader")
        .build()
        .map_err(|e| format!("创建更新检查客户端失败: {}", e))?;

    let sources: &[(&str, bool)] = if prerelease {
        &[(GITHUB_RELEASES_URL, false)]
    } else if !cfg!(target_os = "windows") {
        &[(GITHUB_LATEST_RELEASE_URL, false)]
    } else {
        &[(UPDATE_MANIFEST_URL, true), (GITHUB_LATEST_RELEASE_URL, false)]
    };
    crate::update_download::release_metadata(&client, sources).await
}

/// 下载并安装更新。
#[tauri::command]
pub async fn download_and_install_update(
    app: AppHandle,
    url: String,
    version: String,
    expected_sha256: String,
    expected_size: u64,
) -> Result<(), String> {
    if !cfg!(target_os = "windows") { return Err("当前平台暂不支持应用内安装".into()); }
    let spec = crate::update_download::Spec::new(&url, &version, &expected_sha256, expected_size)?;
    let _active = crate::update_download::lock_update()?;
    let install = crate::update_download::begin_install()?;
    let directory = std::env::temp_dir().join(format!("GeoDownloader-update-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&directory).map_err(|_| "无法创建更新临时目录")?;
    let setup_path = match crate::update_download::download(&spec, &directory, |transfer| {
        let _ = app.emit("update-download-progress", transfer.progress);
        let _ = app.emit("update-download-status", transfer);
    }).await {
        Ok(path) => path,
        Err(error) => { let _ = std::fs::remove_dir(&directory); return Err(error); }
    };
    tokio::time::sleep(tokio::time::Duration::from_millis(250)).await;

    // Only the completely received, hash-verified installer reaches this point.
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        if std::process::Command::new(&setup_path)
            .creation_flags(0x00000008) // DETACHED_PROCESS
            .spawn()
            .is_err() {
            let _ = std::fs::remove_file(&setup_path);
            let _ = std::fs::remove_dir(&directory);
            return Err("安装包已下载，但安装程序启动失败；可在应用内重试".into());
        }
    }
    
    // Keep admissions closed until the running process actually terminates.
    std::mem::forget(install);
    app.exit(0);
    Ok(())
}

// ============================================================
// 3D Tiles 下载命令
// ============================================================

/// 解析 3D Tiles 数据源，返回 tileset 概要信息
#[tauri::command]
pub async fn analyze_3dtiles(
    source: tiles3d::tileset::Tiles3dSource,
    proxy: Option<String>,
) -> Result<tiles3d::tileset::TilesetSummary, String> {
    let mut fetcher = tiles3d::fetcher::Tiles3dFetcher::new(proxy.as_deref())?;
    let (_endpoint, summary) = fetcher.analyze(&source).await?;
    Ok(summary)
}

/// 预估 3D Tiles 过滤后的下载量
#[tauri::command]
pub async fn estimate_3dtiles(
    source: tiles3d::tileset::Tiles3dSource,
    polygon: crate::selection_areas::SelectionAreas,
    proxy: Option<String>,
) -> Result<Tiles3dEstimate, String> {
    let mut fetcher = tiles3d::fetcher::Tiles3dFetcher::new(proxy.as_deref())?;
    let endpoint = fetcher.resolve_source(&source).await?;
    let tileset = fetcher.fetch_tileset(&endpoint.tileset_url).await?;

    let region = tiles3d::filter::SelectionRegion::new(&polygon);
    let result = tiles3d::filter::filter_tileset(&tileset, &region);

    Ok(Tiles3dEstimate {
        total_tiles: result.original_count as u32,
        filtered_tiles: result.filtered_count as u32,
        content_tiles: result.content_count as u32,
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct Tiles3dEstimate {
    pub total_tiles: u32,
    pub filtered_tiles: u32,
    pub content_tiles: u32,
}

/// 创建 3D Tiles 下载任务
#[tauri::command]
pub async fn create_3dtiles_task(
    app: AppHandle,
    task_manager: State<'_, Arc<TaskManager>>,
    request: tiles3d::tileset::Tiles3dRequest,
    task_name: String,
) -> Result<CreateTaskResult, String> {
    let work = crate::update_download::begin_work()?;
    let save_path = request.save_path.clone();
    let task_id = uuid::Uuid::new_v4().to_string();

    // 先解析数据源获取估算信息
    let mut fetcher = tiles3d::fetcher::Tiles3dFetcher::new(request.proxy.as_deref())?;
    let endpoint = fetcher.resolve_source(&request.source).await?;
    let tileset = fetcher.fetch_tileset(&endpoint.tileset_url).await?;

    let tile_count;
    if let Some(ref polygon) = request.polygon {
        let region = tiles3d::filter::SelectionRegion::new(polygon);
        let filter_result = tiles3d::filter::filter_tileset(&tileset, &region);
        tile_count = filter_result.content_count as u32;
        if tile_count == 0 {
            return Err("选区内无可下载的 3D Tiles 数据".to_string());
        }
    } else {
        let summary = tileset.summary();
        tile_count = summary.content_tiles as u32;
    }

    // 注册任务
    let source_name = match &request.source {
        tiles3d::tileset::Tiles3dSource::CesiumIon { asset_id, .. } => {
            format!("Cesium Ion #{}", asset_id)
        }
        tiles3d::tileset::Tiles3dSource::DirectUrl { tileset_url, .. } => {
            tiles3d::fetcher::source_label(tileset_url)
        }
    };

    let (cancel_token, pause_control, worker) = task_manager.create_worker(
        task_id.clone(),
        task_name.clone(),
        "3dtiles".to_string(),
        source_name.clone(),
        0, // zoom 对 3D Tiles 无意义
        "tileset".to_string(),
        save_path.clone(),
        tile_count,
    );

    // spawn 后台下载任务
    let tm = Arc::clone(&task_manager);
    let tid = task_id.clone();
    let sn = source_name.clone();
    let tn = task_name.clone();

    tokio::spawn(async move {
        let _work = work;
        let _worker = worker;
        let result = execute_3dtiles_task(
            &app, &tm, &tid, cancel_token.clone(), pause_control,
            fetcher, &endpoint.tileset_url, &request, tile_count, &sn, &tn,
        )
        .await;

        match result {
            Ok(_) => {}
            Err(e) => {
                if tm.try_fail_task(&tid, e.clone()) {
                    task_log(&app, &tm, &tid, "ERROR", &format!("任务失败: {}", e));
                    let log = tm.get_log_metadata(&tid).unwrap_or_default();
                    let record = tiles3d::history_record(&tid, &tn, &sn, &save_path, tile_count, Err(&e))
                        .with_log_metadata(&log);
                    persist_history_record(&app, record).await;
                    crate::task::remove_task_file(&tid);
                    let _ = app.emit(
                        &format!("task-progress-{}", tid),
                        TaskProgressPayload {
                            task_id: tid,
                            status: "failed".to_string(),
                            progress: 0.0,
                            completed: 0,
                            total: tile_count,
                            message: Some(format!("失败: {}", e)),
                        },
                    );
                } else if cancel_token.is_cancelled() {
                    task_log(&app, &tm, &tid, "WARN", "任务已取消");
                    tm.mark_cancelled(&tid);
                    let _ = app.emit(
                        &format!("task-progress-{}", tid),
                        TaskProgressPayload {
                            task_id: tid,
                            status: "cancelled".to_string(),
                            progress: 0.0,
                            completed: 0,
                            total: tile_count,
                            message: Some("已取消".to_string()),
                        },
                    );
                }
            }
        }
    });

    Ok(CreateTaskResult { task_id, tile_count })
}

/// 执行 3D Tiles 下载任务
async fn execute_3dtiles_task(
    app: &AppHandle,
    tm: &Arc<TaskManager>,
    task_id: &str,
    cancel_token: tokio_util::sync::CancellationToken,
    pause_control: PauseControl,
    mut fetcher: tiles3d::fetcher::Tiles3dFetcher,
    tileset_url: &str,
    request: &tiles3d::tileset::Tiles3dRequest,
    tile_count: u32,
    source_name: &str,
    task_name: &str,
) -> Result<(), String> {
    task_log(app, tm, task_id, "INFO", "开始 3D Tiles 下载任务");
    task_log(app, tm, task_id, "INFO", &format!("数据源: {}", tiles3d::fetcher::source_label(tileset_url)));

    tm.update_progress(
        task_id,
        TaskStatus::Processing,
        5.0,
        0,
        0,
        Some("正在解析 tileset...".to_string()),
    );

    let output_dir = std::path::Path::new(&request.save_path);

    let tid = task_id.to_string();
    let app_clone = app.clone();
    let tm_clone = Arc::clone(tm);

    let output_path = fetcher
        .download(
            tileset_url,
            request.polygon.as_ref(),
            output_dir,
            request.concurrency,
            cancel_token,
            pause_control,
            move |progress| {
                let p = if progress.total > 0 {
                    (progress.completed as f64 / progress.total as f64) * 95.0 + 5.0
                } else {
                    5.0
                };
                tm_clone.update_progress(
                    &tid,
                    TaskStatus::Downloading,
                    p,
                    progress.completed,
                    progress.failed,
                    Some(progress.status.clone()),
                );
                let _ = app_clone.emit(
                    &format!("task-progress-{}", tid),
                    TaskProgressPayload {
                        task_id: tid.clone(),
                        status: "downloading".to_string(),
                        progress: p,
                        completed: progress.completed,
                        total: progress.total,
                        message: Some(progress.status),
                    },
                );
            },
        )
        .await?;

    // 计算输出目录大小
    let dir_size = dir_size_bytes(output_dir);

    task_log(
        app,
        tm,
        task_id,
        "INFO",
        &format!("下载完成，输出: {}", output_path.display()),
    );

    if !tm.complete_task(task_id, dir_size) { return Err("任务已停止".into()); }

    // 写入下载历史记录
    let log_metadata = tm.get_log_metadata(task_id).unwrap_or_default();
    let record = tiles3d::history_record(task_id, task_name, source_name, &request.save_path, tile_count, Ok(dir_size))
        .with_log_metadata(&log_metadata);
    persist_history_record(app, record).await;

    let _ = app.emit(
        &format!("task-progress-{}", task_id),
        TaskProgressPayload {
            task_id: task_id.to_string(),
            status: "completed".to_string(),
            progress: 100.0,
            completed: tile_count,
            total: tile_count,
            message: Some("下载完成".to_string()),
        },
    );

    Ok(())
}

/// 递归计算目录大小
fn dir_size_bytes(path: &std::path::Path) -> u64 {
    let mut size = 0u64;
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            let meta = entry.metadata();
            if let Ok(m) = meta {
                if m.is_file() {
                    size += m.len();
                } else if m.is_dir() {
                    size += dir_size_bytes(&entry.path());
                }
            }
        }
    }
    size
}

// ============================================================
// 本地 3D Tiles 预览文件服务器
// ============================================================

use std::sync::atomic::{AtomicU16, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// 当前活跃的预览服务器端口（0 表示无）
static PREVIEW_SERVER_PORT: AtomicU16 = AtomicU16::new(0);

/// 扫描 `<dir>/<z>/<x>/<y>.<ext>` 布局，返回合成 TileJSON（仅当看起来像 MVT 目录时）。
async fn synthesize_mvt_tilejson(dir: &std::path::Path) -> Option<String> {
    use std::collections::BTreeMap;
    // z -> Vec<(x, y)>
    let mut z_levels: BTreeMap<u32, Vec<(u32, u32)>> = BTreeMap::new();
    let mut ext: Option<String> = None;

    // 第一层：z 目录（数字）
    let mut z_iter = tokio::fs::read_dir(dir).await.ok()?;
    while let Ok(Some(z_entry)) = z_iter.next_entry().await {
        let z_name = z_entry.file_name().to_string_lossy().to_string();
        let Ok(z) = z_name.parse::<u32>() else { continue };
        if !z_entry.file_type().await.map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        // 第二层：x
        let Ok(mut x_iter) = tokio::fs::read_dir(z_entry.path()).await else { continue };
        while let Ok(Some(x_entry)) = x_iter.next_entry().await {
            let x_name = x_entry.file_name().to_string_lossy().to_string();
            let Ok(x) = x_name.parse::<u32>() else { continue };
            if !x_entry.file_type().await.map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let Ok(mut y_iter) = tokio::fs::read_dir(x_entry.path()).await else { continue };
            while let Ok(Some(y_entry)) = y_iter.next_entry().await {
                let y_name = y_entry.file_name().to_string_lossy().to_string();
                let stem = y_name.rsplit_once('.').map(|(s, e)| (s, e));
                let Some((stem, e)) = stem else { continue };
                if !matches!(e, "pbf" | "mvt") {
                    continue;
                }
                let Ok(y) = stem.parse::<u32>() else { continue };
                z_levels.entry(z).or_default().push((x, y));
                if ext.is_none() {
                    ext = Some(e.to_string());
                }
            }
        }
    }

    let ext = ext?; // 没找到任何 pbf/mvt 就放弃
    let minzoom = *z_levels.keys().next()?;
    let maxzoom = *z_levels.keys().last()?;

    // 在 maxzoom 计算 bounds（最精确）
    let coords = z_levels.get(&maxzoom)?;
    if coords.is_empty() {
        return None;
    }
    let z = maxzoom as f64;
    let n = 2f64.powf(z);
    let mut min_x = u32::MAX;
    let mut max_x = 0u32;
    let mut min_y = u32::MAX;
    let mut max_y = 0u32;
    for &(x, y) in coords {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    let lon_w = (min_x as f64) / n * 360.0 - 180.0;
    let lon_e = ((max_x as f64) + 1.0) / n * 360.0 - 180.0;
    let lat_n = (std::f64::consts::PI * (1.0 - 2.0 * (min_y as f64) / n))
        .sinh()
        .atan()
        .to_degrees();
    let lat_s = (std::f64::consts::PI * (1.0 - 2.0 * ((max_y as f64) + 1.0) / n))
        .sinh()
        .atan()
        .to_degrees();
    let center_lon = (lon_w + lon_e) / 2.0;
    let center_lat = (lat_s + lat_n) / 2.0;

    let port = PREVIEW_SERVER_PORT.load(Ordering::Relaxed);
    let tile_url = format!(
        "http://127.0.0.1:{}/{{z}}/{{x}}/{{y}}.{}",
        port, ext
    );

    // 不带 vector_layers（前端会回退到首块瓦片探测真实图层）
    let json = format!(
        "{{\"tilejson\":\"3.0.0\",\"tiles\":[\"{}\"],\"minzoom\":{},\"maxzoom\":{},\"bounds\":[{:.6},{:.6},{:.6},{:.6}],\"center\":[{:.6},{:.6},{}],\"scheme\":\"xyz\"}}",
        tile_url, minzoom, maxzoom, lon_w, lat_s, lon_e, lat_n, center_lon, center_lat, maxzoom
    );
    Some(json)
}

/// 启动本地文件服务器以预览 3D Tiles
#[tauri::command]
pub async fn serve_local_tiles(dir_path: String) -> Result<String, String> {
    let path = std::path::PathBuf::from(&dir_path);
    if !path.exists() || !path.is_dir() {
        return Err(format!("目录不存在: {}", dir_path));
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("绑定端口失败: {}", e))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("获取端口失败: {}", e))?
        .port();

    PREVIEW_SERVER_PORT.store(port, Ordering::Relaxed);

    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let dir = path.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = match stream.read(&mut buf).await {
                    Ok(n) if n > 0 => n,
                    _ => return,
                };
                let request = String::from_utf8_lossy(&buf[..n]);
                let req_path = match request.lines().next() {
                    Some(line) => {
                        let parts: Vec<&str> = line.split_whitespace().collect();
                        if parts.len() >= 2 { parts[1].to_string() } else { return }
                    }
                    None => return,
                };

                // URL 解码
                let decoded = urlencoding::decode(&req_path).unwrap_or_default();
                let rel = decoded.trim_start_matches('/');

                // MVT 目录的合成 TileJSON：扫描 z/x/y 推断 zoom 范围 + bounds，
                // 让前端 MapLibre 不必盲探瓦片位置即可加载图层。
                if rel.is_empty()
                    || rel == "tilejson.json"
                    || rel == "index.json"
                    || rel == "metadata.json"
                {
                    if let Some(json) = synthesize_mvt_tilejson(&dir).await {
                        let body = json.into_bytes();
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: *\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes()).await;
                        let _ = stream.write_all(&body).await;
                        return;
                    }
                }

                let file_path = dir.join(rel);

                // 安全检查：防止路径穿越
                let canonical = match file_path.canonicalize() {
                    Ok(p) => p,
                    Err(_) => {
                        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: 0\r\n\r\n").await;
                        return;
                    }
                };
                let dir_canonical = dir.canonicalize().unwrap_or_default();
                if !canonical.starts_with(&dir_canonical) {
                    let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n").await;
                    return;
                }

                match tokio::fs::read(&canonical).await {
                    Ok(data) => {
                        let ext = canonical.extension().and_then(|e| e.to_str());
                        let mime = match ext {
                            Some("json") => "application/json",
                            Some("glb") => "model/gltf-binary",
                            Some("gltf") => "model/gltf+json",
                            Some("b3dm") => "application/octet-stream",
                            Some("i3dm") => "application/octet-stream",
                            Some("pnts") => "application/octet-stream",
                            Some("cmpt") => "application/octet-stream",
                            Some("png") => "image/png",
                            Some("jpg" | "jpeg") => "image/jpeg",
                            Some("ktx2") => "image/ktx2",
                            Some("pbf" | "mvt") => "application/x-protobuf",
                            Some("webp") => "image/webp",
                            _ => "application/octet-stream",
                        };
                        // 矢量瓦片往往以 gzip 落盘，浏览器需要 Content-Encoding: gzip 才能透明解压
                        let is_gzip = data.len() >= 2 && data[0] == 0x1f && data[1] == 0x8b;
                        let encoding_header = if is_gzip && matches!(ext, Some("pbf" | "mvt")) {
                            "Content-Encoding: gzip\r\n"
                        } else {
                            ""
                        };
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: *\r\nContent-Type: {}\r\n{}Content-Length: {}\r\n\r\n",
                            mime,
                            encoding_header,
                            data.len()
                        );
                        let _ = stream.write_all(header.as_bytes()).await;
                        let _ = stream.write_all(&data).await;
                    }
                    Err(_) => {
                        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: 0\r\n\r\n").await;
                    }
                }
            });
        }
    });

    log::info!("本地预览服务器启动: http://127.0.0.1:{} -> {}", port, dir_path);
    Ok(format!("http://127.0.0.1:{}", port))
}

/// 启动反向代理服务器，为 CesiumJS 预览带 Referer 保护的远端 3D Tiles
#[tauri::command]
pub async fn start_tile_proxy(
    base_url: String,
    headers: HashMap<String, String>,
    proxy: Option<String>,
) -> Result<String, String> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("绑定端口失败: {}", e))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("获取端口失败: {}", e))?
        .port();

    // 分离 base_url 中的 query 参数（如 ?token=mars3d），代理时附加到每个请求
    let (base_clean, query_suffix) = if let Some(pos) = base_url.find('?') {
        (base_url[..pos].trim_end_matches('/').to_string(), base_url[pos..].to_string())
    } else {
        (base_url.trim_end_matches('/').to_string(), String::new())
    };
    let base_url_log = base_clean.clone();

    // 构建一个带自定义 header 的 reqwest client
    let mut default_headers = reqwest::header::HeaderMap::new();
    for (k, v) in &headers {
        if let (Ok(name), Ok(val)) = (
            reqwest::header::HeaderName::from_bytes(k.as_bytes()),
            reqwest::header::HeaderValue::from_str(v),
        ) {
            default_headers.insert(name, val);
        }
    }
    let mut builder = reqwest::Client::builder()
        .default_headers(default_headers)
        .danger_accept_invalid_certs(crate::config::allow_invalid_certs())
        .timeout(std::time::Duration::from_secs(30));
    if let Some(proxy_url) = proxy.as_deref() {
        if !proxy_url.is_empty() {
            builder = builder.proxy(
                reqwest::Proxy::all(proxy_url)
                    .map_err(|e| format!("代理配置错误: {}", e))?,
            );
        }
    }
    let client = builder
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {}", e))?;

    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let client = client.clone();
            let base = base_clean.clone();
            let qs = query_suffix.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = match stream.read(&mut buf).await {
                    Ok(n) if n > 0 => n,
                    _ => return,
                };
                let request = String::from_utf8_lossy(&buf[..n]);
                let req_path = match request.lines().next() {
                    Some(line) => {
                        let parts: Vec<&str> = line.split_whitespace().collect();
                        if parts.len() >= 2 { parts[1].to_string() } else { return }
                    }
                    None => return,
                };

                // 构造远端 URL：base + 请求路径 + 原始 query 参数
                let decoded = urlencoding::decode(&req_path).unwrap_or_default();
                let rel = decoded.trim_start_matches('/');
                let path_part = if rel.is_empty() {
                    format!("{}/", base)
                } else {
                    format!("{}/{}", base, rel)
                };
                // 合并 query：代理固有 query + 请求自带 query
                let remote_url = if qs.is_empty() {
                    path_part
                } else if path_part.contains('?') {
                    format!("{}&{}", path_part, qs.trim_start_matches('?'))
                } else {
                    format!("{}{}", path_part, qs)
                };

                match client.get(&remote_url).send().await {
                    Ok(resp) => {
                        let status = resp.status().as_u16();
                        let content_type = resp
                            .headers()
                            .get("content-type")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("application/octet-stream")
                            .to_string();
                        match resp.bytes().await {
                            Ok(body) => {
                                let header = format!(
                                    "HTTP/1.1 {} OK\r\nAccess-Control-Allow-Origin: *\r\nContent-Type: {}\r\nContent-Length: {}\r\n\r\n",
                                    status, content_type, body.len()
                                );
                                let _ = stream.write_all(header.as_bytes()).await;
                                let _ = stream.write_all(&body).await;
                            }
                            Err(_) => {
                                let _ = stream.write_all(b"HTTP/1.1 502 Bad Gateway\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: 0\r\n\r\n").await;
                            }
                        }
                    }
                    Err(_) => {
                        let _ = stream.write_all(b"HTTP/1.1 502 Bad Gateway\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: 0\r\n\r\n").await;
                    }
                }
            });
        }
    });

    log::info!("反向代理服务器启动: http://127.0.0.1:{} -> {}", port, base_url_log);
    Ok(format!("http://127.0.0.1:{}", port))
}

// ============================================================
// 历史影像（Esri Wayback）
// ============================================================

/// 获取 Esri Wayback 所有可用版本
#[tauri::command]
pub async fn get_wayback_versions(
    proxy: Option<String>,
) -> Result<crate::wayback::WaybackVersionsResponse, String> {
    crate::wayback::fetch_versions_with_fallback(proxy.as_deref()).await
}

/// 探测某个 Wayback 版本在指定位置的最大可用缩放级别
#[tauri::command]
pub async fn probe_wayback_max_zoom(
    version_id: String,
    lat: f64,
    lng: f64,
    proxy: Option<String>,
) -> Result<u32, String> {
    crate::wayback::probe_max_zoom(&version_id, lat, lng, proxy.as_deref()).await
}

/// 创建历史影像下载任务
///
/// 复用现有 TIF 瓦片下载流水线，仅图源来自 Wayback。
#[tauri::command]
pub async fn create_wayback_task(
    app: AppHandle,
    task_manager: State<'_, Arc<TaskManager>>,
    request: DownloadRequest,
    version_id: String,
    version_date: String,
    task_name: String,
) -> Result<CreateTaskResult, String> {
    let work = crate::update_download::begin_work()?;
    let source = crate::wayback::make_tile_source(&version_id, &version_date);
    validate_offline_sources(&request, &source)?;
    let source_name = source.name.clone();

    // 将 DownloadRequest 中的 source 字段重写为 wayback source id
    let mut request = request;
    request.source = source.id.clone();

    let save_path = request.save_path.clone()
        .ok_or_else(|| "未指定保存路径".to_string())?;

    let tile_count = requested_tile_count(&request);
    let task_id = uuid::Uuid::new_v4().to_string();
    let work_dir = crate::task::task_work_dir(&task_id, &request);
    ensure_download_disk_space(&request, &save_path, work_dir.as_deref())?;

    // 持久化任务
    let persisted = PersistedTask {
        batch: None,
        task_id: task_id.clone(),
        task_name: task_name.clone(),
        source_name: source_name.clone(),
        request: request.clone(),
        tile_count,
        created_at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        work_dir: work_dir
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned()),
    };
    crate::task::save_task_file(&persisted)?;

    let (cancel_token, pause_control, worker) = task_manager.create_worker(
        task_id.clone(),
        task_name.clone(),
        request.source.clone(),
        source_name.clone(),
        request.zoom,
        request.format.clone(),
        save_path.clone(),
        tile_count,
    );

    let tm = Arc::clone(&task_manager);
    let tid = task_id.clone();

    tokio::spawn(async move {
        let _work = work;
        let _worker = worker;
        let result = execute_download_task(
            &app, &tm, &tid, &cancel_token, &pause_control,
            request, source, save_path, work_dir, None,
            tile_count, &task_name, &source_name,
        ).await;

        match result {
            Ok(_) => {},
            Err(e) => {
                let failed = tm.try_fail_task(&tid, e.clone());
                if cancel_token.is_cancelled() {
                    task_log(&app, &tm, &tid, "WARN", "任务已取消");
                    crate::task::cleanup_temp_dir(&tid);
                    crate::task::remove_task_file(&tid);
                    tm.mark_cancelled(&tid);
                    let _ = app.emit(&format!("task-progress-{}", tid), TaskProgressPayload {
                        task_id: tid,
                        status: "cancelled".to_string(),
                        progress: 0.0,
                        completed: 0,
                        total: tile_count,
                        message: Some("已取消".to_string()),
                    });
                } else if failed {
                    let recoverable_message = format!("任务失败: {}。任务数据已保留，可稍后恢复", e);
                    task_log(&app, &tm, &tid, "ERROR", &recoverable_message);
                    let _ = app.emit(&format!("task-progress-{}", tid), TaskProgressPayload {
                        task_id: tid,
                        status: "failed".to_string(),
                        progress: 0.0,
                        completed: 0,
                        total: tile_count,
                        message: Some(recoverable_message),
                    });
                }
            }
        }
    });

    Ok(CreateTaskResult { task_id, tile_count })
}

// ============================================================
// Wayback 增量元数据扫描（按拍摄日期去重）
// ============================================================

/// 触发或读取 Wayback 元数据扫描结果
///
/// - 命中缓存（且未过期、未强制刷新）→ 同步返回
/// - 否则启动后台扫描，返回 scan_id 用于轮询进度，扫完后再次调用此命令拿结果
#[derive(Debug, Deserialize)]
pub struct ScanWaybackRequest {
    pub bbox: [f64; 4],     // [minLon, minLat, maxLon, maxLat]
    pub zoom_min: u32,
    pub zoom_max: u32,
    #[serde(default)]
    pub force_refresh: bool,
    #[serde(default)]
    pub proxy: Option<String>,
    /// 扫描模式："fast"（默认、单 layer）或 "fine"（多 layer、更准但更慢）
    #[serde(default)]
    pub scan_mode: Option<String>,
    #[serde(default)]
    pub release_date_from: Option<String>,
    #[serde(default)]
    pub release_date_to: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScanWaybackResponse {
    /// 直接返回结果（缓存命中或同步完成）
    Result(crate::wayback_metadata::WaybackScanResult),
    /// 后台扫描中
    Scanning { scan_id: String, total: u32 },
}

#[tauri::command]
pub async fn scan_wayback_metadata(
    req: ScanWaybackRequest,
    progress: State<'_, crate::wayback_metadata::ScanProgressMap>,
) -> Result<ScanWaybackResponse, String> {
    let work = crate::update_download::begin_work()?;
    let scan_mode = crate::wayback_metadata::normalize_scan_mode(req.scan_mode.as_deref());

    // 1. 缓存优先（除非强制刷新）
    if !req.force_refresh {
        if let Some(cached) = crate::wayback_metadata::try_load_cache(&req.bbox, req.zoom_min, req.zoom_max, &scan_mode) {
            let view = crate::wayback_metadata::filter_result_by_date(
                cached,
                req.release_date_from.as_deref(),
                req.release_date_to.as_deref(),
            );
            return Ok(ScanWaybackResponse::Result(view));
        }
    }

    // 2. 启动后台扫描，返回 scan_id
    let scan_id = uuid::Uuid::new_v4().to_string();
    let progress_map = progress.inner().clone();
    let layer_count = if scan_mode == "fine" {
        crate::wayback_metadata::select_layers(req.zoom_min, req.zoom_max).len() as u32
    } else {
        1
    };
    let total_estimate = 192u32 * layer_count;

    // 提前在 progress map 中占位，避免前端在 fetch_releases_raw 期间轮询到 None 后误判为"扫描已结束"
    let cancel = crate::wayback_metadata::insert_placeholder_progress(
        &progress_map,
        &scan_id,
        total_estimate,
    )
    .await;

    let sid = scan_id.clone();
    tokio::spawn(async move {
        let _work = work;
        let result = crate::wayback_metadata::scan_metadata(
            req.bbox,
            req.zoom_min,
            req.zoom_max,
            true,
            req.proxy,
            progress_map.clone(),
            sid.clone(),
            scan_mode,
            cancel,
        )
        .await;
        if let Err(error) = result {
            log::warn!("wayback metadata scan {} ended: {}", sid, error);
        }
        crate::wayback_metadata::remove_progress(&progress_map, &sid).await;
    });

    Ok(ScanWaybackResponse::Scanning {
        scan_id,
        total: total_estimate,
    })
}

#[tauri::command]
pub async fn get_wayback_scan_progress(
    scan_id: String,
    progress: State<'_, crate::wayback_metadata::ScanProgressMap>,
) -> Result<Option<crate::wayback_metadata::WaybackScanProgress>, String> {
    Ok(crate::wayback_metadata::get_progress(progress.inner(), &scan_id).await)
}

#[tauri::command]
pub async fn cancel_wayback_scan(
    scan_id: String,
    progress: State<'_, crate::wayback_metadata::ScanProgressMap>,
) -> Result<bool, String> {
    Ok(crate::wayback_metadata::cancel_scan(progress.inner(), &scan_id).await)
}

/// 按勾选的拍摄日期批量发起下载
///
/// 每个 footprint 对应一个 release_id，复用现有 `create_wayback_task` 流水线。
#[derive(Debug, Deserialize)]
pub struct WaybackIncrementalRequest {
    pub bounds: Bounds,
    pub zoom: u8,
    #[serde(default)]
    pub zoom_max: Option<u8>,
    /// 任意级别多选（Wayback 前端 chip 多选）；非空时优先于 zoom..=zoom_max
    #[serde(default)]
    pub zoom_levels: Option<Vec<u8>>,
    pub format: String,
    pub save_path: String,
    pub footprints: Vec<WaybackFootprintSelect>,
    #[serde(default)]
    pub crop_to_shape: bool,
    #[serde(default)]
    pub polygon: Option<Vec<PolygonCoord>>,
    #[serde(default)]
    pub polygons: Option<Vec<Vec<PolygonCoord>>>,
    #[serde(default = "default_compression")]
    pub compression: String,
    #[serde(default)]
    pub build_pyramid: bool,
    #[serde(default)]
    pub generate_sidecars: bool,
    #[serde(default)]
    pub task_name_prefix: Option<String>,
    #[serde(default)]
    pub proxy: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct WaybackFootprintSelect {
    pub release_id: String,
    pub release_date: String,
    pub capture_date_str: String,
    pub source_name: String,
    pub resolution_m: f64,
}

#[derive(Debug, Serialize)]
pub struct WaybackIncrementalResult {
    pub task_ids: Vec<String>,
}

#[tauri::command]
pub async fn download_wayback_incremental(
    app: AppHandle,
    task_manager: State<'_, Arc<TaskManager>>,
    req: WaybackIncrementalRequest,
) -> Result<WaybackIncrementalResult, String> {
    let _work = crate::update_download::begin_work()?;
    let mut task_ids = Vec::new();
    let polygon = req.polygons.or_else(|| req.polygon.map(|ring| vec![ring]));
    for fp in req.footprints {
        let safe_source = fp.source_name.replace([' ', '/', '\\'], "_");
        let default_task_name = format!(
            "Wayback {} · {} · {:.2}m",
            fp.capture_date_str, safe_source, fp.resolution_m
        );
        let task_name = req
            .task_name_prefix
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|prefix| format!("{} · {} · {} · {:.2}m", prefix, fp.capture_date_str, safe_source, fp.resolution_m))
            .unwrap_or(default_task_name);
        // 输出文件按拍摄日期命名，避免多个任务覆盖同一文件
        let safe_date = fp.capture_date_str.replace('-', "");
        let safe_release = fp.release_date.replace('-', "");
        let task_save_path = format!(
            "{}_{}_{}_{}m.{}",
            strip_ext(&req.save_path),
            safe_date,
            safe_release,
            (fp.resolution_m * 100.0).round() as i64,
            ext_of(&req.save_path).unwrap_or_else(|| req.format.clone()),
        );
        let polygon = polygon.clone();
        let download_request = DownloadRequest {
            bounds: req.bounds.clone(),
            zoom: req.zoom,
            zoom_max: req.zoom_max,
            zoom_levels: req.zoom_levels.clone(),
            source: format!("wayback_{}", fp.release_id),
            format: req.format.clone(),
            proxy: req.proxy.clone(),
            crop_to_shape: req.crop_to_shape,
            polygon,
            tianditu_token: None,
            save_path: Some(task_save_path),
            concurrency: default_concurrency(),
            compression: req.compression.clone(),
            build_pyramid: req.build_pyramid,
            generate_sidecars: req.generate_sidecars,
            overlay_sources: None,
        };
        let result = create_wayback_task(
            app.clone(),
            task_manager.clone(),
            download_request,
            fp.release_id.clone(),
            fp.release_date.clone(),
            task_name,
        )
        .await?;
        task_ids.push(result.task_id);
    }
    Ok(WaybackIncrementalResult { task_ids })
}

fn strip_ext(path: &str) -> String {
    match path.rfind('.') {
        Some(idx) => path[..idx].to_string(),
        None => path.to_string(),
    }
}

fn ext_of(path: &str) -> Option<String> {
    path.rfind('.').map(|i| path[i + 1..].to_string())
}

// ============================================================
// 瓦片缓存（tile_cache）
// ============================================================

use base64::Engine;
use crate::tile_cache::{self, SourceInfo, SourceKey, SourceStats, StoredTile, TileCoord};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedTilePayload {
    pub content_type: String,
    pub base64: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheStatsResponse {
    pub root_dir: String,
    pub enabled: bool,
    pub max_total_bytes: u64,
    pub used_bytes: u64,
    pub sources: Vec<SourceStats>,
}

#[tauri::command]
pub async fn cache_get_tile(
    source: String,
    z: u8,
    x: u32,
    y: u32,
) -> Result<Option<CachedTilePayload>, String> {
    let src = SourceKey::new(source);
    let store = tile_cache::Store::global();
    let result = tokio::task::spawn_blocking(move || store.get(&src, TileCoord { z, x, y }))
        .await
        .map_err(|e| e.to_string())??;
    Ok(result.map(|t| CachedTilePayload {
        content_type: t.content_type,
        base64: base64::engine::general_purpose::STANDARD.encode(&t.bytes),
    }))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachePutTileRequest {
    pub source: String,
    pub z: u8,
    pub x: u32,
    pub y: u32,
    pub content_type: String,
    pub base64: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub url_template: Option<String>,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub capture_at: Option<String>,
}

#[tauri::command]
pub async fn cache_put_tile(req: CachePutTileRequest) -> Result<(), String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(req.base64.as_bytes())
        .map_err(|e| format!("base64 decode failed: {}", e))?;
    let src = SourceKey::new(req.source);
    let coord = TileCoord {
        z: req.z,
        x: req.x,
        y: req.y,
    };
    let info = SourceInfo {
        display_name: req.display_name.unwrap_or_default(),
        url_template: req.url_template.unwrap_or_default(),
        format: req.format.unwrap_or_else(|| {
            mime_to_format(&req.content_type).to_string()
        }),
        capture_at: req.capture_at,
        ..Default::default()
    };
    let tile = StoredTile {
        bytes,
        content_type: req.content_type,
    };
    tokio::task::spawn_blocking(move || {
        tile_cache::Store::global().put(&src, coord, tile, Some(info))
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(())
}

#[derive(Deserialize)]
pub struct FetchAndCacheTileRequest {
    pub url: String,
    pub source: String,
    pub z: u8,
    pub x: u32,
    pub y: u32,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub url_template: Option<String>,
    #[serde(default)]
    pub format: Option<String>,
}

#[tauri::command]
pub async fn fetch_and_cache_tile(req: FetchAndCacheTileRequest) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .danger_accept_invalid_certs(config::allow_invalid_certs())
        .timeout(std::time::Duration::from_secs(config::TIMEOUT_SECS))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client.get(&req.url).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let content_type = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("image/png")
        .to_string();
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    if bytes.is_empty() || bytes.len() > 4 * 1024 * 1024 {
        return Ok(());
    }
    let src = SourceKey::new(req.source);
    let coord = TileCoord { z: req.z, x: req.x, y: req.y };
    let fmt = req.format.unwrap_or_else(|| mime_to_format(&content_type).to_string());
    let info = SourceInfo {
        display_name: req.display_name.unwrap_or_default(),
        url_template: req.url_template.unwrap_or_default(),
        format: fmt,
        ..Default::default()
    };
    let tile = StoredTile { bytes: bytes.to_vec(), content_type };
    tokio::task::spawn_blocking(move || {
        tile_cache::Store::global().put(&src, coord, tile, Some(info))
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(())
}

#[tauri::command]
pub async fn cache_stats() -> Result<CacheStatsResponse, String> {
    let cfg = tile_cache::get_config();
    let sources = tokio::task::spawn_blocking(|| tile_cache::Store::global().stats())
        .await
        .map_err(|e| e.to_string())??;
    let used: u64 = sources.iter().map(|s| s.size_bytes).sum();
    Ok(CacheStatsResponse {
        root_dir: cfg.root_dir.to_string_lossy().to_string(),
        enabled: cfg.enabled,
        max_total_bytes: cfg.max_total_bytes,
        used_bytes: used,
        sources,
    })
}

#[tauri::command]
pub async fn cache_clear(source: Option<String>) -> Result<u64, String> {
    if crate::cache_migration::is_migrating() {
        return Err("缓存正在迁移，暂时不能清理".to_string());
    }
    let src = source.map(SourceKey::new);
    tokio::task::spawn_blocking(move || tile_cache::Store::global().clear(src.as_ref()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn cache_set_max_size_mb(mb: u64) -> Result<u64, String> {
    if crate::cache_migration::is_migrating() {
        return Err("缓存正在迁移，暂时不能修改容量".to_string());
    }
    let bytes = mb.saturating_mul(1024 * 1024);
    tile_cache::set_max_total_bytes(bytes);
    // 立即触发一次 prune
    let report = tokio::task::spawn_blocking(move || {
        tile_cache::Store::global().prune(bytes)
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(report.freed_bytes)
}

#[tauri::command]
pub async fn cache_set_dir(dir: Option<String>) -> Result<String, String> {
    if crate::cache_migration::is_migrating() {
        return Err("缓存正在迁移，暂时不能切换目录".to_string());
    }
    let path = match &dir {
        Some(s) if !s.trim().is_empty() => std::path::PathBuf::from(s.trim()),
        _ => tile_cache::CacheConfig::default_root(),
    };
    std::fs::create_dir_all(&path)
        .map_err(|e| format!("创建缓存目录失败: {}", e))?;
    tile_cache::set_root_dir(path.clone());
    // 同时持久化到 settings.json，避免用户需要额外点击「保存」才生效
    let manager = SettingsManager::new()?;
    let mut s = manager.get()?;
    s.tile_cache_dir = match &dir {
        Some(v) if !v.trim().is_empty() => Some(v.trim().to_string()),
        _ => None,
    };
    manager.save(&s)?;
    Ok(path.to_string_lossy().to_string())
}

#[tauri::command]
pub async fn cache_set_enabled(enabled: bool) -> Result<(), String> {
    if crate::cache_migration::is_migrating() {
        return Err("缓存正在迁移，暂时不能修改开关".to_string());
    }
    tile_cache::set_enabled(enabled);
    Ok(())
}

fn mime_to_format(mime: &str) -> &'static str {
    let m = mime.to_ascii_lowercase();
    if m.contains("jpeg") || m.contains("jpg") {
        "jpg"
    } else if m.contains("webp") {
        "webp"
    } else if m.contains("protobuf") || m.contains("pbf") {
        "pbf"
    } else {
        "png"
    }
}

#[cfg(test)]
mod memory_budget_tests {
    use super::*;

    #[test]
    fn resumed_task_replaces_stale_token_with_saved_primary_backup_or_clear() {
        let mut request: DownloadRequest = serde_json::from_value(serde_json::json!({
            "bounds": {"north": 40.0, "south": 39.0, "east": 117.0, "west": 116.0},
            "zoom": 15, "source": "tianditu_img", "format": "tiles",
            "tianditu_token": "stale-task-token",
        })).unwrap();
        let mut settings = AppSettings::default();
        settings.tianditu_token = Some("saved-primary".into());
        refresh_task_tianditu_token(&mut request, &settings);
        assert_eq!(request.tianditu_token.as_deref(), Some("saved-primary"));
        settings.tianditu_token = None;
        settings.tianditu_backup_tokens = vec!["saved-backup".into()];
        refresh_task_tianditu_token(&mut request, &settings);
        assert_eq!(request.tianditu_token.as_deref(), Some("saved-backup"));
        settings.tianditu_backup_tokens.clear();
        refresh_task_tianditu_token(&mut request, &settings);
        assert!(request.tianditu_token.is_none());
    }

    #[test]
    fn reported_336660_raw_tiles_use_the_tile_working_set_estimate() {
        let nw = tile::tile_to_latlng(1000, 1000, 15);
        let se = tile::tile_to_latlng(1619, 1542, 15);
        let bounds = Bounds {
            north: (nw.north + nw.south) / 2.0,
            south: (se.north + se.south) / 2.0,
            west: (nw.west + nw.east) / 2.0,
            east: (se.west + se.east) / 2.0,
        };
        for format in ["tiles", "mbtiles", "gpkg"] {
            let result = estimate(bounds, 15, format);
            assert_eq!(result.tile_count, 336_660);
            assert_eq!((result.cols, result.rows), (620, 543));
            assert!(result.allowed);
            let budget = result.budget_check.unwrap();
            assert!(budget.allowed, "{format} should not estimate a full raster canvas");
            assert!(budget.estimated_peak_bytes < 512 * 1024 * 1024);
        }
    }

    fn estimate(bounds: Bounds, zoom: u8, format: &str) -> EstimateResult {
        estimate_download_with_settings(
            bounds, zoom, None, Some(format.to_string()), Some(false), None,
            Some("google_satellite".to_string()), Some(false), Some("lzw".to_string()),
            None, &AppSettings::default(),
        )
    }

    #[test]
    fn over_budget_raster_estimate_still_allows_download() {
        // Below the tile-count warning threshold, but exceeds the maximum 16 GB budget.
        let bounds = Bounds { north: 31.0, south: 30.0, east: 121.0, west: 120.0 };
        for format in ["png", "jpeg"] {
            let result = estimate(bounds, 17, format);
            assert!(result.tile_count < 500_000);
            let check = result.budget_check.unwrap();
            assert!(!check.allowed);
            assert!(check.estimated_peak_bytes > 16_384 * 1024 * 1024);
            assert!(result.allowed, "{} must remain downloadable", format);
            assert!(result.warning.is_none(), "budget warning is displayed separately");
            assert!(!check.suggestions.is_empty());
        }
    }

    #[test]
    fn county_compressed_geotiff_uses_real_free_space() {
        let nw = tile::tile_to_latlng(200000, 100000, 18);
        let se = tile::tile_to_latlng(200551, 100745, 18);
        let bounds = Bounds {
            north: (nw.north + nw.south) / 2.0, south: (se.north + se.south) / 2.0,
            west: (nw.west + nw.east) / 2.0, east: (se.west + se.east) / 2.0,
        };
        let mut req: DownloadRequest = serde_json::from_value(serde_json::json!({
            "bounds": bounds, "zoom": 18, "source": "arcgis_satellite",
            "format": "geotiff", "crop_to_shape": true, "compression": "lzw",
        })).unwrap();
        let estimate = estimate_download_with_settings(bounds, 18, None, Some(req.format.clone()),
            Some(true), None, Some(req.source.clone()), Some(false), Some(req.compression.clone()),
            None, &AppSettings::default());
        assert_eq!(estimate.tile_count, 411_792);
        let peak_gib = (estimate.tile_download_mb + estimate.estimated_output_mb) / 1024.0;
        assert_eq!(format!("{peak_gib:.1}"), "117.1");
        let free = (60.3 * 1_073_741_824.0) as u64;
        for compression in ["lzw", "deflate"] {
            req.compression = compression.into();
            assert!(check_download_disk_space(&req, Path::new("."), free).is_ok());
            assert!(check_download_disk_space(&req, Path::new("."), crate::fs_util::MIN_FREE_SPACE_BYTES - 1).is_err());
        }
        req.compression = "none".into();
        assert!(check_download_disk_space(&req, Path::new("."), free).is_err());
    }

    #[test]
    fn within_budget_estimate_has_no_memory_warning() {
        let bounds = Bounds { north: 30.001, south: 30.0, east: 120.001, west: 120.0 };
        let result = estimate(bounds, 15, "jpeg");
        assert!(result.allowed);
        assert!(result.budget_check.unwrap().allowed);
        assert!(result.warning.is_none());
    }

    #[test]
    fn large_tile_count_is_advisory_and_preserves_memory_warning() {
        let bounds = Bounds { north: 32.0, south: 30.0, east: 122.0, west: 120.0 };
        let result = estimate(bounds, 17, "jpeg");
        assert!(result.tile_count > 500_000);
        assert!(result.allowed);
        assert!(result.warning.unwrap().contains("仍可继续下载"));
        assert!(!result.budget_check.unwrap().allowed);
    }

    #[test]
    fn reported_603018_tiles_across_two_zooms_are_allowed() {
        // Reproduce the screenshot: z12 matrix 702 x 687, z11 + z12 = 603,018 tiles.
        let nw = tile::tile_to_latlng(1000, 1000, 12);
        let se = tile::tile_to_latlng(1701, 1686, 12);
        let bounds = Bounds {
            north: (nw.north + nw.south) / 2.0,
            south: (se.north + se.south) / 2.0,
            west: (nw.west + nw.east) / 2.0,
            east: (se.west + se.east) / 2.0,
        };
        for format in ["geotiff", "png", "jpeg"] {
            for levels in [None, Some(vec![11, 12])] {
                let result = estimate_download_with_settings(
                    bounds, 11, Some(12), Some(format.to_string()), Some(false), levels,
                    Some("google_satellite".to_string()), Some(false), Some("lzw".to_string()),
                    None, &AppSettings::default(),
                );
                assert_eq!(result.tile_count, 603_018);
                assert_eq!((result.cols, result.rows), (702, 687));
                assert!(result.allowed);
                let warning = result.warning.unwrap();
                assert!(warning.contains("603018"));
                assert!(warning.contains("跨 z11~z12 共 2 级"));
                assert!(warning.contains("仅作提示，仍可继续下载"));
                assert!(!warning.contains("上限"));
                assert!(result.budget_check.is_some());
            }
        }
    }

    #[test]
    fn custom_and_unlimited_thresholds_control_only_warnings() {
        let bounds = Bounds { north: 31.0, south: 30.0, east: 121.0, west: 120.0 };
        let run = |memory, tiles| {
            let mut settings = AppSettings::default();
            settings.memory_budget_mb = memory;
            settings.tile_count_warning = tiles;
            estimate_download_with_settings(
                bounds, 17, None, Some("jpeg".to_string()), Some(false), None,
                None, None, None, None, &settings,
            )
        };
        let warned = run(1, 1);
        assert!(warned.allowed);
        assert!(warned.warning.is_some());
        assert!(!warned.budget_check.unwrap().allowed);
        let custom = run(98_304, 1_000_000);
        assert!(custom.allowed);
        assert!(custom.warning.is_none());
        assert!(custom.budget_check.unwrap().allowed);
        let unlimited = run(0, 0);
        assert!(unlimited.allowed);
        assert!(unlimited.warning.is_none());
        assert!(unlimited.budget_check.unwrap().allowed);
        let memory_only = run(1, 0);
        assert!(memory_only.warning.is_none());
        assert!(!memory_only.budget_check.unwrap().allowed);
        let tiles_only = run(0, 1);
        assert!(tiles_only.warning.is_some());
        assert!(tiles_only.budget_check.unwrap().allowed);
    }
}
