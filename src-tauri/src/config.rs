//! 图源配置模块

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

/// 全局 TLS 严格性开关。
///
/// 默认 `false`（严格验证证书）。由应用启动流程（`lib.rs::run`）从
/// 用户设置读取 `allow_invalid_certs` 后统一调用 [`set_allow_invalid_certs`]
/// 初始化一次；运行时仅在用户显式变更设置后调用再次同步。
///
/// 读取者：`downloader.rs` / `tiles3d/fetcher.rs` / `commands.rs` 中
/// 所有 `reqwest::Client::builder()` 构造处。
static ALLOW_INVALID_CERTS: AtomicBool = AtomicBool::new(false);

/// 设置"允许无效证书"标志。**仅应从 settings 同步，不应在代码硬编码 true。**
pub fn set_allow_invalid_certs(allow: bool) {
    ALLOW_INVALID_CERTS.store(allow, Ordering::Relaxed);
}

/// 读取当前"允许无效证书"标志。**默认 false（严格 TLS 验证）。**
#[inline]
pub fn allow_invalid_certs() -> bool {
    ALLOW_INVALID_CERTS.load(Ordering::Relaxed)
}

/// 瓦片大小 (像素)
pub const TILE_SIZE: u32 = 256;

/// 最大并发下载数 (提升到 50 以提高下载速度)
pub const MAX_CONCURRENT: usize = 50;

/// 重试次数
pub const RETRY_TIMES: u32 = 2;

/// 请求超时 (秒)
pub const TIMEOUT_SECS: u64 = 15;

/// 请求间隔 (毫秒) - 减少延迟
pub const DELAY_MS: u64 = 20;

/// 瓦片图源配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TileSource {
    pub id: String,
    pub name: String,
    pub url: String,
    pub subdomains: Vec<String>,
    pub max_zoom: u8,
    pub attribution: String,
    #[serde(default, skip_serializing_if = "crate::source_headers::SourceHeaders::is_empty")]
    pub headers: crate::source_headers::SourceHeaders,
    /// Resolved native cache key for an editable source, also consumed by map preview.
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub cache_namespace: Option<String>,
}

impl TileSource {
    pub fn cache_key(&self) -> String {
        if let Some(namespace) = &self.cache_namespace { return namespace.clone(); }
        if self.headers.is_empty() { return self.id.clone(); }
        self.content_cache_key()
    }

    pub fn with_content_cache(mut self) -> Self {
        self.cache_namespace = Some(self.content_cache_key());
        self
    }

    fn content_cache_key(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        digest.update(self.url.as_bytes());
        for subdomain in &self.subdomains {
            digest.update([0]); digest.update(subdomain.as_bytes());
        }
        digest.update([0xff]);
        for (name, value) in self.headers.iter() {
            digest.update([0]); digest.update(name.to_ascii_lowercase().as_bytes());
            digest.update([0]); digest.update(value.as_bytes());
        }
        format!("{}_headers_{:x}", self.id, digest.finalize())
    }
}

/// 天地图默认 Token
pub const TIANDITU_DEFAULT_TOKEN: &str = "436ce7e50d27eede2f2929307e6b33c0";

/// 获取所有图源配置
pub fn get_tile_sources(tianditu_token: Option<&str>) -> HashMap<String, TileSource> {
    let token = tianditu_token.unwrap_or(TIANDITU_DEFAULT_TOKEN);
    let mut sources = HashMap::new();

    sources.insert(
        "google_satellite".to_string(),
        TileSource {
            cache_namespace: None,
            headers: Default::default(),
            id: "google_satellite".to_string(),
            name: "Google 卫星".to_string(),
            url: "https://mt{s}.google.com/vt/lyrs=s&x={x}&y={y}&z={z}".to_string(),
            subdomains: vec!["0", "1", "2", "3"]
                .into_iter()
                .map(String::from)
                .collect(),
            max_zoom: 20,
            attribution: "© Google".to_string(),
        },
    );

    sources.insert(
        "google_map".to_string(),
        TileSource {
            cache_namespace: None,
            headers: Default::default(),
            id: "google_map".to_string(),
            name: "Google 地图".to_string(),
            url: "https://mt{s}.google.com/vt/lyrs=m&x={x}&y={y}&z={z}".to_string(),
            subdomains: vec!["0", "1", "2", "3"]
                .into_iter()
                .map(String::from)
                .collect(),
            max_zoom: 20,
            attribution: "© Google".to_string(),
        },
    );

    sources.insert(
        "google_hybrid".to_string(),
        TileSource {
            cache_namespace: None,
            headers: Default::default(),
            id: "google_hybrid".to_string(),
            name: "Google 混合".to_string(),
            url: "https://mt{s}.google.com/vt/lyrs=y&x={x}&y={y}&z={z}".to_string(),
            subdomains: vec!["0", "1", "2", "3"]
                .into_iter()
                .map(String::from)
                .collect(),
            max_zoom: 20,
            attribution: "© Google".to_string(),
        },
    );

    sources.insert(
        "osm".to_string(),
        TileSource {
            cache_namespace: None,
            headers: Default::default(),
            id: "osm".to_string(),
            name: "OpenStreetMap".to_string(),
            url: "https://tile.openstreetmap.org/{z}/{x}/{y}.png".to_string(),
            subdomains: vec![],
            max_zoom: 19,
            attribution: "© OpenStreetMap contributors".to_string(),
        },
    );

    sources.insert(
        "arcgis_satellite".to_string(),
        TileSource {
            cache_namespace: None,
            headers: Default::default(),
            id: "arcgis_satellite".to_string(),
            name: "ArcGIS 卫星".to_string(),
            url: "https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}".to_string(),
            subdomains: vec![],
            max_zoom: 19,
            attribution: "© Esri".to_string(),
        },
    );

    for (id, name, style) in [
        ("carto_light", "Carto Light", "light_all"),
        ("carto_dark", "Carto Dark", "dark_all"),
    ] {
        let mut url = format!("https://{{s}}.basemaps.cartocdn.com/{style}/{{z}}/{{x}}/{{y}}.png");
        if let Some(key) = option_env!("GEOD_CARTO_BASEMAP_KEY").map(str::trim).filter(|k| !k.is_empty()) {
            url.push_str("?key=");
            url.push_str(&urlencoding::encode(key));
        }
        sources.insert(id.to_string(), TileSource {
            cache_namespace: None,
            headers: Default::default(),
            id: id.to_string(),
            name: name.to_string(),
            url,
            subdomains: ["a", "b", "c", "d"].into_iter().map(String::from).collect(),
            max_zoom: 19,
            attribution: "© OpenStreetMap contributors, © CARTO".to_string(),
        });
    }

    sources.insert(
        "arcgis_topo".to_string(),
        TileSource {
            cache_namespace: None,
            headers: Default::default(),
            id: "arcgis_topo".to_string(),
            name: "ArcGIS 地形".to_string(),
            url: "https://server.arcgisonline.com/ArcGIS/rest/services/World_Topo_Map/MapServer/tile/{z}/{y}/{x}".to_string(),
            subdomains: vec![],
            max_zoom: 19,
            attribution: "© Esri".to_string(),
        },
    );

    sources.insert(
        "arcgis_street".to_string(),
        TileSource {
            cache_namespace: None,
            headers: Default::default(),
            id: "arcgis_street".to_string(),
            name: "ArcGIS 街道".to_string(),
            url: "https://server.arcgisonline.com/ArcGIS/rest/services/World_Street_Map/MapServer/tile/{z}/{y}/{x}".to_string(),
            subdomains: vec![],
            max_zoom: 19,
            attribution: "© Esri".to_string(),
        },
    );

    sources.insert(
        "opentopomap".to_string(),
        TileSource {
            cache_namespace: None,
            headers: Default::default(),
            id: "opentopomap".to_string(),
            name: "OpenTopoMap".to_string(),
            url: "https://{s}.tile.opentopomap.org/{z}/{x}/{y}.png".to_string(),
            subdomains: vec!["a", "b", "c"]
                .into_iter()
                .map(String::from)
                .collect(),
            max_zoom: 17,
            attribution: "© OpenTopoMap".to_string(),
        },
    );

    sources.insert(
        "gaode_map".to_string(),
        TileSource {
            cache_namespace: None,
            headers: Default::default(),
            id: "gaode_map".to_string(),
            name: "高德 地图".to_string(),
            url: "https://webrd0{s}.is.autonavi.com/appmaptile?lang=zh_cn&size=1&scale=1&style=8&x={x}&y={y}&z={z}".to_string(),
            subdomains: vec!["1", "2", "3", "4"]
                .into_iter()
                .map(String::from)
                .collect(),
            max_zoom: 18,
            attribution: "© 高德地图".to_string(),
        },
    );

    sources.insert(
        "gaode_satellite".to_string(),
        TileSource {
            cache_namespace: None,
            headers: Default::default(),
            id: "gaode_satellite".to_string(),
            name: "高德 卫星".to_string(),
            url: "https://webst0{s}.is.autonavi.com/appmaptile?style=6&x={x}&y={y}&z={z}".to_string(),
            subdomains: vec!["1", "2", "3", "4"]
                .into_iter()
                .map(String::from)
                .collect(),
            max_zoom: 18,
            attribution: "© 高德地图".to_string(),
        },
    );

    sources.insert(
        "tianditu_satellite".to_string(),
        TileSource {
            cache_namespace: None,
            headers: Default::default(),
            id: "tianditu_satellite".to_string(),
            name: "天地图 卫星".to_string(),
            url: format!(
                "https://t{{s}}.tianditu.gov.cn/img_w/wmts?SERVICE=WMTS&REQUEST=GetTile&VERSION=1.0.0&LAYER=img&STYLE=default&TILEMATRIXSET=w&FORMAT=tiles&TILEMATRIX={{z}}&TILEROW={{y}}&TILECOL={{x}}&tk={}",
                token
            ),
            subdomains: vec!["0", "1", "2", "3", "4", "5", "6", "7"]
                .into_iter()
                .map(String::from)
                .collect(),
            max_zoom: 18,
            attribution: "© 天地图".to_string(),
        },
    );

    sources.insert(
        "tianditu_vector".to_string(),
        TileSource {
            cache_namespace: None,
            headers: Default::default(),
            id: "tianditu_vector".to_string(),
            name: "天地图 矢量".to_string(),
            url: format!(
                "https://t{{s}}.tianditu.gov.cn/vec_w/wmts?SERVICE=WMTS&REQUEST=GetTile&VERSION=1.0.0&LAYER=vec&STYLE=default&TILEMATRIXSET=w&FORMAT=tiles&TILEMATRIX={{z}}&TILEROW={{y}}&TILECOL={{x}}&tk={}",
                token
            ),
            subdomains: vec!["0", "1", "2", "3", "4", "5", "6", "7"]
                .into_iter()
                .map(String::from)
                .collect(),
            max_zoom: 18,
            attribution: "© 天地图".to_string(),
        },
    );

    // 天地图注记图层（带 alpha 通道的 PNG，用于叠加在影像/矢量底图之上）
    // cia_w: 影像注记（白字描边，配合卫星影像）
    // cva_w: 矢量注记（黑字，配合矢量地图）
    // cta_w: 地形注记（配合地形图）
    sources.insert(
        "tianditu_satellite_label".to_string(),
        TileSource {
            cache_namespace: None,
            headers: Default::default(),
            id: "tianditu_satellite_label".to_string(),
            name: "天地图 影像注记".to_string(),
            url: format!(
                "https://t{{s}}.tianditu.gov.cn/cia_w/wmts?SERVICE=WMTS&REQUEST=GetTile&VERSION=1.0.0&LAYER=cia&STYLE=default&TILEMATRIXSET=w&FORMAT=tiles&TILEMATRIX={{z}}&TILEROW={{y}}&TILECOL={{x}}&tk={}",
                token
            ),
            subdomains: vec!["0", "1", "2", "3", "4", "5", "6", "7"]
                .into_iter()
                .map(String::from)
                .collect(),
            max_zoom: 18,
            attribution: "© 天地图".to_string(),
        },
    );

    sources.insert(
        "tianditu_vector_label".to_string(),
        TileSource {
            cache_namespace: None,
            headers: Default::default(),
            id: "tianditu_vector_label".to_string(),
            name: "天地图 矢量注记".to_string(),
            url: format!(
                "https://t{{s}}.tianditu.gov.cn/cva_w/wmts?SERVICE=WMTS&REQUEST=GetTile&VERSION=1.0.0&LAYER=cva&STYLE=default&TILEMATRIXSET=w&FORMAT=tiles&TILEMATRIX={{z}}&TILEROW={{y}}&TILECOL={{x}}&tk={}",
                token
            ),
            subdomains: vec!["0", "1", "2", "3", "4", "5", "6", "7"]
                .into_iter()
                .map(String::from)
                .collect(),
            max_zoom: 18,
            attribution: "© 天地图".to_string(),
        },
    );

    sources.insert(
        "tianditu_terrain_label".to_string(),
        TileSource {
            cache_namespace: None,
            headers: Default::default(),
            id: "tianditu_terrain_label".to_string(),
            name: "天地图 地形注记".to_string(),
            url: format!(
                "https://t{{s}}.tianditu.gov.cn/cta_w/wmts?SERVICE=WMTS&REQUEST=GetTile&VERSION=1.0.0&LAYER=cta&STYLE=default&TILEMATRIXSET=w&FORMAT=tiles&TILEMATRIX={{z}}&TILEROW={{y}}&TILECOL={{x}}&tk={}",
                token
            ),
            subdomains: vec!["0", "1", "2", "3", "4", "5", "6", "7"]
                .into_iter()
                .map(String::from)
                .collect(),
            max_zoom: 18,
            attribution: "© 天地图".to_string(),
        },
    );

    // DEM: AWS Terrain Tiles (Terrarium 编码) - 全球免费
    sources.insert(
        "dem_terrarium".to_string(),
        TileSource {
            cache_namespace: None,
            headers: Default::default(),
            id: "dem_terrarium".to_string(),
            name: "DEM 高程 (Terrarium)".to_string(),
            url: "https://s3.amazonaws.com/elevation-tiles-prod/terrarium/{z}/{x}/{y}.png".to_string(),
            subdomains: vec![],
            max_zoom: 15,
            attribution: "Mapzen / AWS / NASADEM".to_string(),
        },
    );

    // MVT 矢量瓦片：OpenFreeMap (Planet)，免 token / 免费 / 公开
    // 注意：OpenFreeMap 要求版本化 URL；裸 /planet/{z}/{x}/{y}.pbf 返回 200 空体。
    // 当版本过期时，重新访问 https://tiles.openfreemap.org/planet 取 tiles[0] 更新。
    sources.insert(
        "mvt_openfreemap".to_string(),
        TileSource {
            cache_namespace: None,
            headers: Default::default(),
            id: "mvt_openfreemap".to_string(),
            name: "OpenFreeMap (MVT 全球)".to_string(),
            url: "https://tiles.openfreemap.org/planet/20260429_001001_pt/{z}/{x}/{y}.pbf"
                .to_string(),
            subdomains: vec![],
            max_zoom: 14,
            attribution: "© OpenStreetMap / OpenMapTiles / OpenFreeMap".to_string(),
        },
    );

    // MVT 矢量瓦片：VersaTiles OSM，免 token / 免费 / 公开
    sources.insert(
        "mvt_versatiles_osm".to_string(),
        TileSource {
            cache_namespace: None,
            headers: Default::default(),
            id: "mvt_versatiles_osm".to_string(),
            name: "VersaTiles OSM (MVT 全球)".to_string(),
            url: "https://tiles.versatiles.org/tiles/osm/{z}/{x}/{y}".to_string(),
            subdomains: vec![],
            max_zoom: 14,
            attribution: "© OpenStreetMap / VersaTiles".to_string(),
        },
    );

    sources.extend(crate::historical_sources::sources());
    sources
}

/// 阿里云 DataV 行政区划 API
pub const DATAV_API: &str = "https://geo.datav.aliyun.com/areas_v3/bound/{code}.json";
pub const DATAV_FULL_API: &str = "https://geo.datav.aliyun.com/areas_v3/bound/{code}_full.json";

/// User-Agent 列表
pub const USER_AGENTS: &[&str] = &[
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36",
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:121.0) Gecko/20100101 Firefox/121.0",
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carto_previews_use_the_release_key_for_both_styles() {
        let expected = option_env!("GEOD_CARTO_BASEMAP_KEY")
            .map(str::trim)
            .filter(|key| !key.is_empty());
        let sources = get_tile_sources(None);
        for (id, style) in [("carto_light", "light_all"), ("carto_dark", "dark_all")] {
            let sample = sources[id].url.replace("{s}", "a")
                .replace("{z}", "12").replace("{x}", "1205").replace("{y}", "1539");
            let url = reqwest::Url::parse(&sample).expect("valid CARTO tile template");
            assert_eq!(url.host_str(), Some("a.basemaps.cartocdn.com"));
            assert_eq!(url.path(), format!("/{style}/12/1205/1539.png"));
            let keys: Vec<_> = url.query_pairs().filter(|(name, _)| name == "key").collect();
            assert_eq!(keys.len(), usize::from(expected.is_some()));
            assert!(keys.first().map(|(_, v)| v.as_ref()) == expected, "wrong key for {id}");
        }
    }
}
