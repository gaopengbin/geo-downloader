import { renderSelection } from './selection-preview'
import { addMeasurementResult, type MeasurementLabel } from './measurement-labels'
import { primaryTiandituToken } from '@/features/settings/tianditu-tokens'
import { useEffect, useMemo, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import L from 'leaflet'
import 'leaflet-draw'
import '@maplibre/maplibre-gl-leaflet'
import 'maplibre-gl/dist/maplibre-gl.css'
import { useQuery } from '@tanstack/react-query'
import { Layers, Pentagon, Ruler, Trash2 } from 'lucide-react'
import type { TFunction } from 'i18next'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'

import 'leaflet/dist/leaflet.css'
import 'leaflet-draw/dist/leaflet.draw.css'

import {
  useSelectionStore,
  type LatLngRing,
  type MapBounds,
  type SelectionAreas,
} from '@/store/selection-store'
import { useAppStore, type AppMode } from '@/store/app-store'
import { useMapStatusStore } from '@/store/map-status-store'
import { useVectorLayersStore } from '@/store/vector-layers-store'
import { useWaybackStore } from '@/store/wayback-store'
import { isHistoricalSource, sourceMatchesHistoryContext } from '@/features/sources/historical-source-info'
import { getSettings } from '@/features/settings/settings-api'
import { probeTile } from '@/features/download/download-api'
import { trackTelemetry } from '@/features/telemetry/telemetry-client'
import { getTileSourcesMerged } from '@/features/sources/sources-api'
import { SharedOverlayPicker } from '@/features/sources/shared-overlay-picker'
import { FoundationMapPanel } from '@/features/foundation/foundation-map-panel'
import { installFoundationLayers } from '@/features/foundation/foundation-map'
import { installOsmPreview } from '@/features/vector/osm-preview-map'
import { enabledOverlayIds, EMPTY_OVERLAY_SELECTION } from '@/features/sources/layer-selection'
import { validOverlayIds } from '@/features/sources/overlay-sources'
import { Checkbox } from '@/components/ui/checkbox'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import {
  buildWaybackTileUrl,
  getWaybackVersions,
  startWaybackTileProxy,
} from '@/features/wayback/wayback-api'
import type { TileSource } from '@/types/api'
import { createCachedTileLayer } from '@/features/map/cached-tile-layer'
import { isMvtUrl } from '@/features/mvt/is-mvt-url'
import { discoverLayers as discoverMvtLayers, buildStyle as buildMvtStyle } from '@/features/mvt/mvt-style'
import {
  OSM_COPYRIGHT_URL,
  isOsmOfflineBlocked,
} from '@/features/sources/osm-download-policy'

// 修复 Leaflet 默认图标路径
const iconRetinaUrl = new URL(
  'leaflet/dist/images/marker-icon-2x.png',
  import.meta.url,
).href
const iconUrl = new URL('leaflet/dist/images/marker-icon.png', import.meta.url).href
const shadowUrl = new URL('leaflet/dist/images/marker-shadow.png', import.meta.url).href
// eslint-disable-next-line @typescript-eslint/no-explicit-any
delete (L.Icon.Default.prototype as any)._getIconUrl
L.Icon.Default.mergeOptions({ iconRetinaUrl, iconUrl, shadowUrl })

const OSM_STANDARD_ATTRIBUTION = `&copy; <a href="${OSM_COPYRIGHT_URL}" target="_blank" rel="noopener noreferrer">OpenStreetMap</a> contributors`

function isOsmStandardTileUrl(url: string): boolean {
  return isOsmOfflineBlocked('', url)
}

// 修复 leaflet-draw 1.0.4 的 readableArea ReferenceError(type is not defined)
// eslint-disable-next-line @typescript-eslint/no-explicit-any
;(L as any).GeometryUtil = (L as any).GeometryUtil || {}
// eslint-disable-next-line @typescript-eslint/no-explicit-any
;(L as any).GeometryUtil.readableArea = function (area: number) {
  if (area >= 1_000_000) return (area / 1_000_000).toFixed(2) + ' km²'
  if (area >= 10_000) return (area / 10_000).toFixed(2) + ' ha'
  return area.toFixed(0) + ' m²'
}

function boundsFromRings(rings: LatLngRing[]): MapBounds | null {
  if (rings.length === 0) return null
  let n = -Infinity
  let s = Infinity
  let e = -Infinity
  let w = Infinity
  for (const ring of rings) {
    for (const p of ring) {
      if (p.lat > n) n = p.lat
      if (p.lat < s) s = p.lat
      if (p.lng > e) e = p.lng
      if (p.lng < w) w = p.lng
    }
  }
  return { north: n, south: s, east: e, west: w }
}

function escapeHtml(s: string): string {
  return s
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;')
}

function fillTileUrl(template: string, coords: { z: number; x: number; y: number }) {
  return template
    .replace('{z}', String(coords.z))
    .replace('{x}', String(coords.x))
    .replace('{y}', String(coords.y))
}

function installClickPinnedLayersControl(
  container: HTMLElement,
  toggle: HTMLElement | null | undefined,
  onExpand?: () => void,
) {
  L.DomEvent.disableClickPropagation(container)
  L.DomEvent.disableScrollPropagation(container)

  const fitPanel = () => {
    const list = container.querySelector<HTMLElement>('.leaflet-control-layers-list')
    const map = container.closest<HTMLElement>('.leaflet-container')
    if (!list || !map || !container.classList.contains('leaflet-control-layers-expanded')) return
    const bottom = Math.min(map.getBoundingClientRect().bottom, window.innerHeight)
    list.style.maxHeight = `${Math.max(40, bottom - list.getBoundingClientRect().top - 12)}px`
    list.style.overflowY = 'auto'
    list.style.overscrollBehavior = 'contain'
  }

  const expand = () => {
    L.DomUtil.addClass(container, 'leaflet-control-layers-expanded')
    onExpand?.()
    fitPanel()
  }
  const collapse = () => {
    L.DomUtil.removeClass(container, 'leaflet-control-layers-expanded')
  }
  const isExpanded = () =>
    L.DomUtil.hasClass(container, 'leaflet-control-layers-expanded')

  const onToggleClick = (e: Event) => {
    L.DomEvent.preventDefault(e)
    L.DomEvent.stopPropagation(e)
    if (isExpanded()) collapse()
    else expand()
  }
  const onToggleKeyDown = (e: Event) => {
    if (!(e instanceof KeyboardEvent)) return
    if (e.key !== 'Enter' && e.key !== ' ') return
    onToggleClick(e)
  }
  const onDocumentPointerDown = (e: PointerEvent) => {
    const target = e.target
    if (target instanceof Node && container.contains(target)) return
    collapse()
  }
  const onEscape = (e: KeyboardEvent) => {
    if (e.key === 'Escape') collapse()
  }

  if (toggle) {
    L.DomEvent.on(toggle, 'click', onToggleClick)
    L.DomEvent.on(toggle, 'keydown', onToggleKeyDown)
  }
  document.addEventListener('pointerdown', onDocumentPointerDown, true)
  document.addEventListener('keydown', onEscape, true)
  const map = container.closest('.leaflet-container')
  const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(fitPanel)
  if (map) observer?.observe(map)

  return () => {
    if (toggle) {
      L.DomEvent.off(toggle, 'click', onToggleClick)
      L.DomEvent.off(toggle, 'keydown', onToggleKeyDown)
    }
    document.removeEventListener('pointerdown', onDocumentPointerDown, true)
    document.removeEventListener('keydown', onEscape, true)
    observer?.disconnect()
    collapse()
  }
}

function probeImageUrl(url: string, timeoutMs = 4500): Promise<boolean> {
  if (typeof Image === 'undefined') return Promise.resolve(false)
  return new Promise((resolve) => {
    const img = new Image()
    img.referrerPolicy = 'no-referrer'
    let done = false
    const finish = (ok: boolean) => {
      if (done) return
      done = true
      window.clearTimeout(timer)
      img.onload = null
      img.onerror = null
      resolve(ok)
    }
    const timer = window.setTimeout(() => finish(false), timeoutMs)
    img.onload = () => finish(true)
    img.onerror = () => finish(false)
    img.src = url
  })
}

const MAP_VIEW_STORAGE_KEY = 'geo-downloader:map-view'
const GRATICULE_INTERVALS = [0.1, 0.25, 0.5, 1, 2, 5, 10, 15, 30]
const MAX_GRATICULE_LINES = 160

interface PersistedMapView {
  center: { lat: number; lng: number }
  zoom: number
}

function isFiniteNumber(value: unknown): value is number {
  return typeof value === 'number' && Number.isFinite(value)
}

function readPersistedMapView(): PersistedMapView | null {
  try {
    if (typeof localStorage === 'undefined') return null
    const raw = localStorage.getItem(MAP_VIEW_STORAGE_KEY)
    if (!raw) return null
    const parsed = JSON.parse(raw) as Partial<PersistedMapView>
    if (
      !parsed.center ||
      !isFiniteNumber(parsed.center.lat) ||
      !isFiniteNumber(parsed.center.lng) ||
      !isFiniteNumber(parsed.zoom)
    ) {
      return null
    }
    if (parsed.center.lat < -90 || parsed.center.lat > 90) return null
    if (parsed.center.lng < -180 || parsed.center.lng > 180) return null
    if (parsed.zoom < 0 || parsed.zoom > 24) return null
    return { center: parsed.center, zoom: parsed.zoom }
  } catch {
    return null
  }
}

function writePersistedMapView(view: PersistedMapView) {
  try {
    if (typeof localStorage === 'undefined') return
    localStorage.setItem(MAP_VIEW_STORAGE_KEY, JSON.stringify(view))
  } catch {
    // localStorage may be unavailable in restricted environments.
  }
}

type MeasureMode = 'distance' | 'area'
type MeasureActions = {
  toggle: (mode: MeasureMode) => void
  clear: () => void
}

function formatMeasureDistance(meters: number) {
  if (meters >= 1000) return `${(meters / 1000).toFixed(2)} km`
  return `${meters.toFixed(meters < 100 ? 1 : 0)} m`
}

function formatMeasureArea(squareMeters: number) {
  if (squareMeters >= 1_000_000) return `${(squareMeters / 1_000_000).toFixed(2)} km²`
  if (squareMeters >= 10_000) return `${(squareMeters / 10_000).toFixed(2)} ha`
  return `${squareMeters.toFixed(0)} m²`
}

function measurePathDistance(points: L.LatLng[], closePath = false) {
  let distance = 0
  for (let index = 1; index < points.length; index += 1) {
    distance += points[index - 1].distanceTo(points[index])
  }
  if (closePath && points.length > 2) {
    distance += points[points.length - 1].distanceTo(points[0])
  }
  return distance
}

function addDistanceMeasurement(
  group: L.FeatureGroup,
  layer: L.Polyline,
  points: L.LatLng[],
  t: TFunction,
) {
  const labels: MeasurementLabel[] = []
  for (let index = 1; index < points.length; index += 1) {
    const start = points[index - 1]
    const end = points[index]
    labels.push({
      position: L.latLng((start.lat + end.lat) / 2, (start.lng + end.lng) / 2),
      primary: formatMeasureDistance(start.distanceTo(end)),
      compact: true,
    })
  }
  labels.push({
    position: points[points.length - 1],
    primary: t('map.totalLength', { value: formatMeasureDistance(measurePathDistance(points)) }),
  })
  addMeasurementResult(group, layer, labels, t('map.measureResultHint'))
}

function addAreaMeasurement(
  group: L.FeatureGroup,
  layer: L.Polygon,
  points: L.LatLng[],
  t: TFunction,
) {
  // leaflet-draw calculates geodesic polygon area in square meters.
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const area = (L as any).GeometryUtil.geodesicArea(points) as number
  addMeasurementResult(group, layer, [{
    position: layer.getBounds().getCenter(),
    primary: t('map.area', { value: formatMeasureArea(area) }),
    secondary: t('map.perimeter', { value: formatMeasureDistance(measurePathDistance(points, true)) }),
  }], t('map.measureResultHint'))
}

function clamp(value: number, min: number, max: number) {
  return Math.max(min, Math.min(max, value))
}

function normalizeLng(value: number) {
  let next = value
  while (next < -180) next += 360
  while (next > 180) next -= 360
  return next
}

function snapDown(value: number, interval: number) {
  return Math.floor(value / interval) * interval
}

function snapUp(value: number, interval: number) {
  return Math.ceil(value / interval) * interval
}

function niceGraticuleInterval(maxInterval: number) {
  if (!Number.isFinite(maxInterval) || maxInterval <= 0) return maxInterval
  const magnitude = 10 ** Math.floor(Math.log10(maxInterval))
  const normalized = maxInterval / magnitude
  const step = normalized >= 5 ? 5 : normalized >= 2 ? 2 : 1
  return step * magnitude
}

function trimDegree(value: number) {
  const rounded = Math.round(value * 1000000) / 1000000
  if (Math.abs(rounded - Math.round(rounded)) < 0.0000001) return String(Math.round(rounded))
  return String(rounded).replace(/\.?0+$/, '')
}

function formatLngLabel(lng: number) {
  const normalized = normalizeLng(lng)
  if (Math.abs(normalized) < 0.00001) return '0°'
  return `${trimDegree(Math.abs(normalized))}°${normalized > 0 ? 'E' : 'W'}`
}

function formatLatLabel(lat: number) {
  if (Math.abs(lat) < 0.00001) return '0°'
  return `${trimDegree(Math.abs(lat))}°${lat > 0 ? 'N' : 'S'}`
}

function graticuleLabelHtml(text: string) {
  return `<span style="
    display:inline-block;
    color:rgba(15,23,42,.72);
    font:600 11px/1 -apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;
    letter-spacing:0;
    text-shadow:
      0 1px 0 rgba(255,255,255,.98),
      1px 0 0 rgba(255,255,255,.98),
      0 -1px 0 rgba(255,255,255,.98),
      -1px 0 0 rgba(255,255,255,.98),
      1px 1px 0 rgba(255,255,255,.96),
      -1px 1px 0 rgba(255,255,255,.96),
      1px -1px 0 rgba(255,255,255,.96),
      -1px -1px 0 rgba(255,255,255,.96),
      0 0 4px rgba(255,255,255,.9);
    white-space:nowrap;
  ">${escapeHtml(text)}</span>`
}

function drawGraticuleLayer(
  map: L.Map,
  group: L.LayerGroup,
  requestedInterval: number,
  autoInterval: boolean,
) {
  group.clearLayers()
  const bounds = map.getBounds()
  const west = clamp(bounds.getWest(), -180, 180)
  const east = clamp(bounds.getEast(), -180, 180)
  const south = clamp(bounds.getSouth(), -85, 85)
  const north = clamp(bounds.getNorth(), -85, 85)
  if (east <= west || north <= south) return requestedInterval

  const lngSpan = east - west
  const latSpan = north - south
  const viewInterval = niceGraticuleInterval(Math.min(lngSpan, latSpan) / 4)
  let interval = autoInterval ? viewInterval : requestedInterval
  let lineCount = Math.ceil((east - west) / interval) + Math.ceil((north - south) / interval)
  while (lineCount > MAX_GRATICULE_LINES) {
    interval *= 2
    lineCount = Math.ceil((east - west) / interval) + Math.ceil((north - south) / interval)
  }

  const haloStyle: L.PolylineOptions = {
    color: '#ffffff',
    weight: 3,
    opacity: 0.55,
    dashArray: '4 6',
    interactive: false,
  }
  const lineStyle: L.PolylineOptions = {
    color: '#334155',
    weight: 1,
    opacity: 0.48,
    dashArray: '4 6',
    interactive: false,
  }
  const labelIcon = (text: string) =>
    L.divIcon({
      className: 'geod-graticule-label',
      html: graticuleLabelHtml(text),
      iconSize: [1, 1],
      iconAnchor: [0, 9],
    })

  const labelLat = south + (north - south) * 0.06
  const labelLng = west + (east - west) * 0.02
  const startLng = snapUp(west, interval)
  const endLng = snapDown(east, interval)
  for (let lng = startLng; lng <= endLng + interval * 0.001; lng += interval) {
    const roundedLng = Math.round(lng * 1000000) / 1000000
    const line: L.LatLngExpression[] = [
      [south, roundedLng],
      [north, roundedLng],
    ]
    L.polyline(line, haloStyle).addTo(group)
    L.polyline(
      [
        [south, roundedLng],
        [north, roundedLng],
      ],
      lineStyle,
    ).addTo(group)
    L.marker([labelLat, roundedLng], {
      icon: labelIcon(formatLngLabel(roundedLng)),
      interactive: false,
      keyboard: false,
    }).addTo(group)
  }

  const startLat = snapUp(south, interval)
  const endLat = snapDown(north, interval)
  for (let lat = startLat; lat <= endLat + interval * 0.001; lat += interval) {
    const roundedLat = Math.round(lat * 1000000) / 1000000
    const line: L.LatLngExpression[] = [
      [roundedLat, west],
      [roundedLat, east],
    ]
    L.polyline(line, haloStyle).addTo(group)
    L.polyline(
      [
        [roundedLat, west],
        [roundedLat, east],
      ],
      lineStyle,
    ).addTo(group)
    L.marker([roundedLat, labelLng], {
      icon: labelIcon(formatLatLabel(roundedLat)),
      interactive: false,
      keyboard: false,
    }).addTo(group)
  }

  return interval
}

export function MapCanvas({ onMapReady }: { onMapReady?: (map: L.Map) => void } = {}) {
  const { t } = useTranslation()
  const translationRef = useRef(t)
  useEffect(() => {
    translationRef.current = t
  }, [t])
  const containerRef = useRef<HTMLDivElement>(null)
  const mapRef = useRef<L.Map | null>(null)
  const editedAreas = useRef<((changed: L.LayerGroup) => SelectionAreas | null) | null>(null)
  const drawnRef = useRef<L.FeatureGroup | null>(null)
  const measureActionsRef = useRef<MeasureActions | null>(null)
  const mapViewSaveTimerRef = useRef<number | null>(null)
  // 图层管理
  const baseLayersRef = useRef<Map<string, L.TileLayer>>(new Map())
  const waybackLayersRef = useRef<Map<string, L.TileLayer>>(new Map())
  // MVT 专用：MapLibre GL 作为 Leaflet 图层涪加（@maplibre/maplibre-gl-leaflet）
  const mvtLayerRef = useRef<L.Layer | null>(null)
  const mvtKeyRef = useRef<string | null>(null)
  const mvtConfigRef = useRef('')
  const currentBaseLayerKeyRef = useRef<string | null>(null)
  const lastTiandituProbeKeyRef = useRef<string | null>(null)
  const customControlRef = useRef<L.Control | null>(null)
  const customControlRadiosRef = useRef<HTMLInputElement[]>([])
  const overlayLayersRef = useRef(new Map<string, { signature: string; layer: L.TileLayer }>())
  const [overlayControlContainer, setOverlayControlContainer] = useState<HTMLElement | null>(null)
  const [overlayDialogOpen, setOverlayDialogOpen] = useState(false)
  const graticuleLayerRef = useRef<L.LayerGroup | null>(null)
  // 本地加载的矢量图层
  const vectorLayerMapRef = useRef<Map<string, L.GeoJSON>>(new Map())
  const [error] = useState<string | null>(null)
  const [measureMode, setMeasureMode] = useState<MeasureMode | null>(null)
  const [measureControlContainer, setMeasureControlContainer] = useState<HTMLElement | null>(null)
  const [waybackProxyBaseUrl, setWaybackProxyBaseUrl] = useState<string | null>(null)
  const [effectiveGraticuleInterval, setEffectiveGraticuleInterval] = useState<number | null>(
    null,
  )

  const setSelection = useSelectionStore((s) => s.setSelection)
  const areas = useSelectionStore((s) => s.areas)
  const externalRevision = useSelectionStore((s) => s.externalRevision)
  const bounds = useSelectionStore((s) => s.bounds)
  const polygon = useSelectionStore((s) => s.polygon)
  const mode = useAppStore((s) => s.mode)
  const selectedSourceByMode = useAppStore((s) => s.selectedSourceByMode)
  const setSelectedSourceForMode = useAppStore((s) => s.setSelectedSourceForMode)
  const overlaySelection = useAppStore((s) => s.overlayLayersByMode[mode]) ?? EMPTY_OVERLAY_SELECTION
  const setOverlayVisibility = useAppStore((s) => s.setOverlayVisibility)
  const graticuleVisible = useAppStore((s) => s.graticuleVisible)
  const setGraticuleVisible = useAppStore((s) => s.setGraticuleVisible)
  const graticuleInterval = useAppStore((s) => s.graticuleInterval)
  const setGraticuleInterval = useAppStore((s) => s.setGraticuleInterval)
  const graticuleAuto = useAppStore((s) => s.graticuleAuto)
  const setGraticuleAuto = useAppStore((s) => s.setGraticuleAuto)
  const vectorLayers = useVectorLayersStore((s) => s.layers)
  const vectorRevision = useVectorLayersStore((s) => s.revision)
  const waybackPreviewId = useWaybackStore((s) => s.previewVersionId)
  const historyProvider = useWaybackStore((s) => s.provider)
  const earthPreview = useWaybackStore((s) => s.earthPreview)
  const esriHistoryMode = mode === 'wayback' && historyProvider === 'esri'
  const setWaybackPreviewId = useWaybackStore((s) => s.setPreviewVersionId)

  const settingsQuery = useQuery({ queryKey: ['settings'], queryFn: getSettings })
  const tdtToken = primaryTiandituToken(settingsQuery.data)
  const proxyUrl = useMemo(() => {
    const s = settingsQuery.data
    if (!s?.proxy_enabled) return null
    return s.proxy_url || null
  }, [settingsQuery.data])
  const sourcesQuery = useQuery({
    queryKey: ['tile-sources-merged', tdtToken],
    queryFn: () => getTileSourcesMerged(tdtToken),
  })
  const waybackVersionsQuery = useQuery({
    queryKey: ['wayback-versions', proxyUrl ?? ''],
    queryFn: () => getWaybackVersions(proxyUrl),
    enabled: esriHistoryMode,
    staleTime: 5 * 60 * 1000,
    select: (data) => data,
  })
  const waybackVersions = useMemo(
    () => waybackVersionsQuery.data?.versions ?? [],
    [waybackVersionsQuery.data?.versions],
  )
  const waybackFromCache = waybackVersionsQuery.data?.from_cache ?? false
  // 初始化地图
  useEffect(() => {
    if (!containerRef.current || mapRef.current) return
    const restoredView = readPersistedMapView()
    const map = L.map(containerRef.current, { zoomControl: true }).setView(
      [restoredView?.center.lat ?? 35.8617, restoredView?.center.lng ?? 104.1954],
      restoredView?.zoom ?? 4,
    )
    const publishHistoryView = () => {
      const centre = map.getCenter()
      const longitude = ((centre.lng + 180) % 360 + 360) % 360 - 180
      useWaybackStore.getState().setEarthView({ longitude, latitude: Math.max(-85, Math.min(85, centre.lat)), zoom: map.getZoom() })
    }
    map.on('moveend zoomend', publishHistoryView)
    publishHistoryView()
    // 占位底图，等图源列表加载后会切换
    const fallback = L.tileLayer('https://tile.openstreetmap.org/{z}/{x}/{y}.png', {
      attribution: OSM_STANDARD_ATTRIBUTION,
      maxZoom: 19,
    }).addTo(map)
    baseLayersRef.current.set('__fallback', fallback)
    currentBaseLayerKeyRef.current = '__fallback'
    const drawn = new L.FeatureGroup()
    map.addLayer(drawn)
    const measurements = new L.FeatureGroup()
    map.addLayer(measurements)
    let activeMeasureMode: MeasureMode | null = null
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    let activeMeasureHandler: any = null

    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const drawControl = new (L as any).Control.Draw({
      position: 'topleft',
      draw: {
        polyline: false,
        marker: false,
        circle: false,
        circlemarker: false,
        polygon: { allowIntersection: false, showArea: true },
        rectangle: {},
      },
      edit: { featureGroup: drawn, remove: true },
    })
    map.addControl(drawControl)

    const MeasureControl = L.Control.extend({
      options: { position: 'topleft' as L.ControlPosition },
      onAdd: () => {
        const container = L.DomUtil.create('div', 'leaflet-bar geod-measure-toolbar')
        container.dataset.tour = 'measure-tools'
        L.DomEvent.disableClickPropagation(container)
        L.DomEvent.disableScrollPropagation(container)
        setMeasureControlContainer(container)
        return container
      },
    })
    const measureControl = new MeasureControl()
    measureControl.addTo(map)

    const stopMeasurement = (syncState = true) => {
      if (activeMeasureHandler?.enabled?.()) activeMeasureHandler.disable()
      activeMeasureHandler = null
      activeMeasureMode = null
      if (syncState) setMeasureMode(null)
    }
    const startMeasurement = (mode: MeasureMode) => {
      if (activeMeasureMode === mode) {
        stopMeasurement()
        return
      }
      stopMeasurement()
      activeMeasureMode = mode
      const shapeOptions = {
        color: '#2563eb',
        weight: 3,
        opacity: 0.95,
        fillColor: '#3b82f6',
        fillOpacity: mode === 'area' ? 0.14 : 0,
        dashArray: '8 6',
        className: 'geod-measure-path',
      }
      if (mode === 'distance') {
        // eslint-disable-next-line @typescript-eslint/no-explicit-any
        activeMeasureHandler = new (L as any).Draw.Polyline(map, {
          shapeOptions,
          metric: true,
          showLength: true,
        })
      } else {
        // eslint-disable-next-line @typescript-eslint/no-explicit-any
        activeMeasureHandler = new (L as any).Draw.Polygon(map, {
          allowIntersection: false,
          showArea: true,
          metric: true,
          shapeOptions,
        })
      }
      activeMeasureHandler.enable()
      setMeasureMode(mode)
    }
    measureActionsRef.current = {
      toggle: startMeasurement,
      clear: () => {
        stopMeasurement()
        measurements.clearLayers()
      },
    }

    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    map.on((L as any).Draw.Event.CREATED, (e: any) => {
      const isMeasurement = String(e.layer?.options?.className ?? '').includes(
        'geod-measure-path',
      )
      if (isMeasurement) {
        if (e.layerType === 'polyline') {
          const points = e.layer.getLatLngs() as L.LatLng[]
          addDistanceMeasurement(
            measurements,
            e.layer as L.Polyline,
            points,
            translationRef.current,
          )
        } else if (e.layerType === 'polygon') {
          const points = e.layer.getLatLngs()[0] as L.LatLng[]
          addAreaMeasurement(
            measurements,
            e.layer as L.Polygon,
            points,
            translationRef.current,
          )
        }
        activeMeasureHandler = null
        activeMeasureMode = null
        setMeasureMode(null)
        return
      }
      drawn.clearLayers()
      drawn.addLayer(e.layer)
      if (e.layerType === 'rectangle') {
        const b = e.layer.getBounds() as L.LatLngBounds
        setSelection({
          bounds: {
            north: b.getNorth(),
            south: b.getSouth(),
            east: b.getEast(),
            west: b.getWest(),
          },
          polygon: null,
        })
        void trackTelemetry('selection_changed', {
          method: 'draw_rectangle',
          geometry: 'bounds',
          complexity: '0',
        })
      } else if (e.layerType === 'polygon') {
        const latlngs = (e.layer.getLatLngs()[0] as L.LatLng[]).map((ll) => ({
          lat: ll.lat,
          lng: ll.lng,
        }))
        const rings = [latlngs]
        setSelection({ bounds: boundsFromRings(rings), polygon: rings })
        void trackTelemetry('selection_changed', {
          method: 'draw_polygon',
          geometry: 'polygon',
          complexity: latlngs.length <= 10 ? '2-10' : latlngs.length <= 100 ? '11-100' : '100+',
        })
      }
    })
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const syncDrawnSelection = (event: L.LeafletEvent) => {
      if (editedAreas.current) {
        const areas = editedAreas.current((event as L.LeafletEvent & { layers: L.LayerGroup }).layers)
        if (areas) {
          const polygon = areas.map(part => part[0].map(([lng, lat]) => ({ lat, lng })))
          setSelection({ bounds: polygon.length ? boundsFromRings(polygon) : null, polygon: polygon.length ? polygon : null, areas })
        }
        return
      }
      const layers = drawn.getLayers()
      if (!layers.length) {
        setSelection({ bounds: null, polygon: null })
        return
      }
      if (layers.length === 1 && layers[0] instanceof L.Rectangle) {
        const b = layers[0].getBounds()
        setSelection({ bounds: { north: b.getNorth(), south: b.getSouth(), east: b.getEast(), west: b.getWest() }, polygon: null })
        return
      }
      const areas = layers.flatMap(layer => {
        if (!(layer instanceof L.Polygon)) return []
        const geometry = layer.toGeoJSON(false).geometry
        return geometry.type === 'Polygon' ? [geometry.coordinates] : geometry.coordinates
      })
      const rings = areas.map(part => part[0].map(([lng, lat]) => ({ lat, lng })))
      setSelection({ bounds: boundsFromRings(rings), polygon: rings, areas })
    }
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    map.on((L as any).Draw.Event.DELETED, syncDrawnSelection)
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    map.on((L as any).Draw.Event.EDITED, syncDrawnSelection)

    mapRef.current = map
    const removeFoundationLayers = installFoundationLayers(map)
    const removeOsmPreview = installOsmPreview(map)
    drawnRef.current = drawn
    onMapReady?.(map)

    const persistCurrentView = () => {
      const center = map.getCenter()
      writePersistedMapView({
        center: { lat: center.lat, lng: center.lng },
        zoom: map.getZoom(),
      })
    }
    const schedulePersistCurrentView = () => {
      if (mapViewSaveTimerRef.current !== null) {
        window.clearTimeout(mapViewSaveTimerRef.current)
      }
      mapViewSaveTimerRef.current = window.setTimeout(() => {
        persistCurrentView()
        mapViewSaveTimerRef.current = null
      }, 1000)
    }

    // 状态栏：鼠标经纬度 + 缩放级别
    useMapStatusStore.getState().setLeafletZoom(map.getZoom())
    map.on('mousemove', (e: L.LeafletMouseEvent) => {
      useMapStatusStore.getState().setLeafletPointer(e.latlng.lng, e.latlng.lat)
    })
    map.on('mouseout', () => useMapStatusStore.getState().setLeafletPointer(null, null))
    map.on('moveend', schedulePersistCurrentView)
    map.on('zoomend', () => {
      useMapStatusStore.getState().setLeafletZoom(map.getZoom())
      schedulePersistCurrentView()
    })

    // 容器尺寸晚到时刷新
    requestAnimationFrame(() => map.invalidateSize())
    const ro = new ResizeObserver(() => map.invalidateSize())
    ro.observe(containerRef.current)

    return () => {
      ro.disconnect()
      if (mapViewSaveTimerRef.current !== null) {
        window.clearTimeout(mapViewSaveTimerRef.current)
        mapViewSaveTimerRef.current = null
      }
      persistCurrentView()
      stopMeasurement(false)
      measureActionsRef.current = null
      setMeasureControlContainer(null)
      removeFoundationLayers()
      removeOsmPreview()
      map.remove()
      mapRef.current = null
      drawnRef.current = null
    }
  }, [setSelection])

  // 外部数字框 / 清除按钮触发的同步：仅当 externalRevision 变化时绘制
  useEffect(() => {
    const map = mapRef.current
    const drawn = drawnRef.current
    if (!map || !drawn) return
    drawn.clearLayers()
    if (polygon?.length && bounds) {
      return renderSelection(map, drawn, bounds, polygon, areas, collect => { editedAreas.current = collect })
    } else if (bounds) {
      const rect = L.rectangle(
        [
          [bounds.south, bounds.west],
          [bounds.north, bounds.east],
        ],
        { color: '#2563eb' },
      )
      drawn.addLayer(rect)
      map.fitBounds(rect.getBounds(), { animate: false, maxZoom: 14 })
    }
  }, [externalRevision, bounds, polygon, areas])

  useEffect(() => {
    const map = mapRef.current
    if (!map) return
    if (!graticuleLayerRef.current) {
      graticuleLayerRef.current = L.layerGroup()
    }
    const layer = graticuleLayerRef.current

    const redraw = () => {
      if (!graticuleVisible) return
      const effective = drawGraticuleLayer(map, layer, graticuleInterval, graticuleAuto)
      setEffectiveGraticuleInterval(effective)
      if (!map.hasLayer(layer)) layer.addTo(map)
    }

    if (graticuleVisible) {
      redraw()
      map.on('moveend zoomend', redraw)
    } else {
      setEffectiveGraticuleInterval(null)
      layer.clearLayers()
      if (map.hasLayer(layer)) map.removeLayer(layer)
    }

    return () => {
      map.off('moveend zoomend', redraw)
    }
  }, [graticuleVisible, graticuleInterval, graticuleAuto])

  // 升序版本：oldest → newest（与 timeline 一致）
  const ascendingWaybackVersions = useMemo(() => {
    return [...waybackVersions].reverse()
  }, [waybackVersions])

  const waybackProbeVersionId = useMemo(() => {
    return waybackPreviewId ?? ascendingWaybackVersions.at(-1)?.id ?? null
  }, [ascendingWaybackVersions, waybackPreviewId])

  useEffect(() => {
    if (!esriHistoryMode || !proxyUrl || !waybackProbeVersionId) {
      setWaybackProxyBaseUrl(null)
      return
    }
    let cancelled = false
    const directProbeUrl = fillTileUrl(buildWaybackTileUrl(waybackProbeVersionId), {
      z: 0,
      x: 0,
      y: 0,
    })
    probeImageUrl(directProbeUrl)
      .then((directOk) => {
        if (cancelled) return
        if (directOk) {
          // 能直连 Esri 时保持原始 URL，避免错误/过期代理反而拖慢或超时。
          setWaybackProxyBaseUrl(null)
          return
        }
        return startWaybackTileProxy(proxyUrl).then((baseUrl) => {
          if (!cancelled) setWaybackProxyBaseUrl(baseUrl)
        })
      })
      .catch((e) => {
        console.warn('Wayback 瓦片代理启动失败', e)
        if (!cancelled) setWaybackProxyBaseUrl(null)
      })
    return () => {
      cancelled = true
    }
  }, [esriHistoryMode, proxyUrl, waybackProbeVersionId])

  // 当前 mode 期望的底图 key：'src:<key>' 或 'wb:<id>'
  const desiredBaseKey = useMemo<string | null>(() => {
    if (esriHistoryMode) {
      return waybackPreviewId ? `wb:${waybackPreviewId}` : null
    }
    if (mode === 'wayback' && historyProvider === 'earth') return earthPreview?.source.id ? `src:${earthPreview.source.id}` : '__fallback'
    const k = selectedSourceByMode[mode]
    return k ? `src:${k}` : null
  }, [mode, esriHistoryMode, historyProvider, earthPreview, selectedSourceByMode, waybackPreviewId])

  // 切换到天地图时立即探测授权状态，避免等到创建下载任务后才发现 Key 不可用。
  useEffect(() => {
    const sourceKey = selectedSourceByMode[mode]
    if (!sourceKey?.startsWith('tianditu_')) {
      lastTiandituProbeKeyRef.current = null
      return
    }
    const map = mapRef.current
    const source = sourcesQuery.data?.[sourceKey]
    if (!map || !source) return

    const probeKey = `${sourceKey}:${tdtToken?.trim() || '__public__'}`
    if (lastTiandituProbeKeyRef.current === probeKey) return
    lastTiandituProbeKeyRef.current = probeKey

    const center = map.getCenter()
    const zoom = Math.max(0, Math.min(Math.floor(map.getZoom()), source.max_zoom ?? 18))
    let cancelled = false
    void probeTile(sourceKey, zoom, center.lat, center.lng, tdtToken, null)
      .then((result) => {
        const statusCode = result.status_code
        if (
          cancelled ||
          result.has_data ||
          typeof statusCode !== 'number' ||
          ![401, 403, 418, 429].includes(statusCode)
        ) {
          return
        }
        toast.error(t('map.tiandituUnavailable'), {
          description: result.message,
          duration: 12_000,
          action: {
            label: t('map.openTokenSettings'),
            onClick: () => useAppStore.getState().setTab('settings'),
          },
        })
      })
      .catch(() => {
        // 普通网络错误交给图层自身处理；这里只提示已确认的 Token/额度错误。
      })

    return () => {
      cancelled = true
    }
  }, [mode, selectedSourceByMode, sourcesQuery.data, tdtToken, t])

  // 维护普通图源缓存
  useEffect(() => {
    const map = mapRef.current
    if (!map || !sourcesQuery.data) return
    const sources = sourcesQuery.data
    const cache = baseLayersRef.current
    for (const [k, layer] of cache) {
      if (k === '__fallback') continue
      const cfg = sources[k]
      const expectedUrl = (cfg as { url?: string } | undefined)?.url
      const layerUrl = (layer as L.TileLayer & { _url?: string })._url
      const historical = isHistoricalSource(k)
      const expectedMaxZoom = historical ? 22 : cfg?.max_zoom ?? 22
      const expectedNativeZoom = historical ? cfg?.max_zoom : undefined
      if (!cfg || layerUrl !== expectedUrl || layer.options.maxZoom !== expectedMaxZoom
        || (!isOsmStandardTileUrl(expectedUrl ?? '') && (layer.options as { cacheNamespace?: string }).cacheNamespace !== cfg.cache_namespace)
        || JSON.stringify((layer.options as { requestHeaders?: Record<string, string> }).requestHeaders ?? {}) !== JSON.stringify(cfg.headers ?? {})
        || layer.options.maxNativeZoom !== expectedNativeZoom) {
        if (map.hasLayer(layer)) map.removeLayer(layer)
        cache.delete(k)
      }
    }
    for (const [key, cfg] of Object.entries(sources)) {
      if (cache.has(key)) continue
      const c = cfg as TileSource & {
        url?: string
        subdomains?: string[]
        max_zoom?: number
        attribution?: string
      }
      if (!c.url) continue
      // 跳过 MVT 矢量瓦片源：Leaflet 选区底图只能渲染光栅，请求 PBF 浪费带宽且会报 404
      if (isMvtUrl(c.url)) continue
      try {
        const isOsmStandard =
          isOsmStandardTileUrl(c.url)
        // OSM Standard 仅用于交互预览，交给 WebView 的 HTTP 缓存处理，
        // 避免写入 GeoD 的长期离线瓦片缓存。
        const layer = isOsmStandard && !Object.keys(c.headers ?? {}).length
          ? L.tileLayer(c.url, {
              attribution: OSM_STANDARD_ATTRIBUTION,
              maxZoom: c.max_zoom ?? 19,
            })
          : createCachedTileLayer(c.url, {
              sourceKey: key,
              requestHeaders: c.headers,
              cacheNamespace: c.cache_namespace,
              displayName: c.name ?? key,
              urlTemplate: c.url,
              attribution: c.attribution ?? '',
              maxZoom: isHistoricalSource(key) ? 22 : c.max_zoom ?? 22,
              maxNativeZoom: isHistoricalSource(key) ? c.max_zoom : undefined,
              subdomains: c.subdomains ?? 'abc',
            })
        cache.set(key, layer)
      } catch {
        // skip bad url
      }
    }
  }, [sourcesQuery.data])

  // 维护 wayback 版本图层缓存
  useEffect(() => {
    const map = mapRef.current
    if (!map) return
    const cache = waybackLayersRef.current
    const validIds = new Set(ascendingWaybackVersions.map((v) => v.id))
    for (const [id, layer] of cache) {
      const expectedUrl = buildWaybackTileUrl(id, waybackProxyBaseUrl)
      const layerUrl = (layer as L.TileLayer & { _url?: string })._url
      if (!validIds.has(id) || layerUrl !== expectedUrl) {
        if (map.hasLayer(layer)) map.removeLayer(layer)
        if (currentBaseLayerKeyRef.current === `wb:${id}`) {
          currentBaseLayerKeyRef.current = null
        }
        cache.delete(id)
      }
    }
    for (const v of ascendingWaybackVersions) {
      if (cache.has(v.id)) continue
      const url = buildWaybackTileUrl(v.id, waybackProxyBaseUrl)
      const originUrl = buildWaybackTileUrl(v.id)
      const layer = createCachedTileLayer(url, {
        sourceKey: `wayback_${v.id}`,
        displayName: `Esri Wayback ${v.date ?? v.id}`,
        urlTemplate: originUrl,
        referrerPolicy: 'no-referrer',
        maxZoom: 19,
        attribution: 'Esri Wayback',
      })
      cache.set(v.id, layer)
    }
  }, [ascendingWaybackVersions, waybackProxyBaseUrl])

  const mapBaseId = desiredBaseKey?.startsWith('src:') ? desiredBaseKey.slice(4) : null
  const mapOverlayIds = useMemo(() => enabledOverlayIds(overlaySelection, sourcesQuery.data ?? {}, mapBaseId), [overlaySelection, sourcesQuery.data, mapBaseId])

  // Separate overlay instances from base layers: switching a base must not
  // remove an overlay, nor recreate unchanged overlays when toggling visibility.
  useEffect(() => {
    const map = mapRef.current
    if (!map) return
    const sources = sourcesQuery.data ?? {}
    const ids = validOverlayIds(mapOverlayIds, sources, mapBaseId)
    const cache = overlayLayersRef.current
    for (const [id, entry] of cache) {
      const cfg = sources[id]
      if (!ids.includes(id) || entry.signature !== JSON.stringify(cfg)) {
        map.removeLayer(entry.layer)
        cache.delete(id)
      }
    }
    ids.forEach((id, index) => {
      const cfg = sources[id]
      let entry = cache.get(id)
      if (!entry) {
        const url = cfg.url ?? cfg.url_template!
        const options = {
          attribution: typeof cfg.attribution === 'string' ? cfg.attribution : '',
          subdomains: cfg.subdomains ?? 'abc',
          maxZoom: 22,
          maxNativeZoom: cfg.max_zoom ?? 18,
          minZoom: cfg.min_zoom ?? 0,
        }
        const layer = isOsmStandardTileUrl(url) && !Object.keys(cfg.headers ?? {}).length
          ? L.tileLayer(url, { ...options, attribution: OSM_STANDARD_ATTRIBUTION })
          : createCachedTileLayer(url, { ...options, sourceKey: id, displayName: cfg.name,
              urlTemplate: url, requestHeaders: cfg.headers, cacheNamespace: cfg.cache_namespace })
        entry = { signature: JSON.stringify(cfg), layer }
        cache.set(id, entry)
      }
      entry.layer.setZIndex(400 + index).addTo(map)
    })
  }, [sourcesQuery.data, mapOverlayIds, mapBaseId])

  // Base-layer controls rebuild independently of overlay selection and ordering.
  useEffect(() => {
    const map = mapRef.current
    if (!map) return
    if (customControlRef.current) {
      customControlRef.current.remove()
      customControlRef.current = null
    }
    customControlRadiosRef.current = []

    if (esriHistoryMode) {
      // ---------- Wayback：自定义嵌套 control（按 年/月 分组） ----------
      const desc = [...ascendingWaybackVersions].reverse() // 最新优先
      // group: year → month → versions
      const grouped = new Map<string, Map<string, typeof desc>>()
      let waybackPanelCleanup: (() => void) | undefined
      for (const v of desc) {
        const date = v.date || ''
        const year = date.slice(0, 4) || t('map.other')
        const month = date.slice(5, 7) || '--'
        if (!grouped.has(year)) grouped.set(year, new Map())
        const monthMap = grouped.get(year)!
        if (!monthMap.has(month)) monthMap.set(month, [])
        monthMap.get(month)!.push(v)
      }

      const Custom = L.Control.extend({
        options: { position: 'topleft' as L.ControlPosition },
        onAdd() {
          const container = L.DomUtil.create(
            'div',
            'leaflet-control-layers leaflet-control',
          )
          // 阻止地图捕获滚轮 / 拖拽 / 双击
          L.DomEvent.disableClickPropagation(container)
          L.DomEvent.disableScrollPropagation(container)

          const toggle = L.DomUtil.create(
            'a',
            'leaflet-control-layers-toggle',
            container,
          )
          toggle.href = '#'
          toggle.title = t('map.waybackLayers')
          toggle.setAttribute('aria-label', t('map.waybackLayers'))

          const list = L.DomUtil.create(
            'section',
            'leaflet-control-layers-list',
            container,
          )

          // base 区域
          const baseDiv = L.DomUtil.create('div', 'leaflet-control-layers-base', list)
          baseDiv.style.minWidth = '180px'
          const updatePanelHeight = () => {
            const mapBottom = map.getContainer().getBoundingClientRect().bottom
            const timelineTop =
              document
                .querySelector<HTMLElement>('[data-wayback-timeline]')
                ?.getBoundingClientRect().top ?? mapBottom
            const controlTop = container.getBoundingClientRect().top
            list.style.maxHeight = `${Math.max(120, timelineTop - controlTop - 28)}px`
            list.style.overflowY = 'auto'
          }
          const clickCleanup = installClickPinnedLayersControl(
            container,
            toggle,
            updatePanelHeight,
          )
          window.addEventListener('resize', updatePanelHeight)
          waybackPanelCleanup = () => {
            clickCleanup()
            window.removeEventListener('resize', updatePanelHeight)
          }

          const radios: HTMLInputElement[] = []
          let firstYear = true
          for (const [year, monthMap] of grouped) {
            const yearDetails = document.createElement('details')
            yearDetails.style.marginLeft = '0'
            if (firstYear) {
              yearDetails.open = true
              firstYear = false
            }
            const yearSummary = document.createElement('summary')
            yearSummary.textContent = `${year} (${[...monthMap.values()].reduce(
              (s, vs) => s + vs.length,
              0,
            )})`
            yearSummary.style.cursor = 'pointer'
            yearSummary.style.fontWeight = '600'
            yearSummary.style.padding = '2px 0'
            yearDetails.appendChild(yearSummary)

            for (const [month, versions] of monthMap) {
              const monthDetails = document.createElement('details')
              monthDetails.style.marginLeft = '12px'
              const monthSummary = document.createElement('summary')
              monthSummary.textContent = `${t('map.month', { month })} (${versions.length})`
              monthSummary.style.cursor = 'pointer'
              monthSummary.style.color = '#555'
              monthSummary.style.padding = '1px 0'
              monthDetails.appendChild(monthSummary)

              for (const v of versions) {
                const label = document.createElement('label')
                label.style.display = 'block'
                label.style.marginLeft = '14px'
                label.style.padding = '1px 0'
                label.style.cursor = 'pointer'
                const radio = document.createElement('input')
                radio.type = 'radio'
                radio.name = 'wayback-version'
                radio.value = v.id
                radio.style.marginRight = '6px'
                if (v.id === waybackPreviewId) {
                  radio.checked = true
                  // 自动展开当前所在的月份
                  monthDetails.open = true
                  yearDetails.open = true
                }
                radio.addEventListener('change', () => {
                  if (radio.checked) setWaybackPreviewId(v.id)
                })
                label.appendChild(radio)
                label.appendChild(document.createTextNode(v.date || v.id))
                monthDetails.appendChild(label)
                radios.push(radio)
              }
              yearDetails.appendChild(monthDetails)
            }
            baseDiv.appendChild(yearDetails)
          }
          customControlRadiosRef.current = radios

          // 分隔线
          const sep = L.DomUtil.create('div', 'leaflet-control-layers-separator', list)
          sep.style.borderTop = '1px solid #ddd'
          sep.style.margin = '6px 0'

          const overlayMount = L.DomUtil.create('div', 'leaflet-control-layers-overlays', list)
          setOverlayControlContainer(overlayMount)

          return container
        },
      })
      const ctrl = new Custom()
      ctrl.addTo(map)
      customControlRef.current = ctrl
      return () => {
        waybackPanelCleanup?.()
      }
    } else {
      // ---------- Normal mode: custom click-pinned LayersControl ----------
      const sources = sourcesQuery.data ?? {}
      const cache = baseLayersRef.current
      const keys = Object.keys(sources).filter((id) => sourceMatchesHistoryContext(id,
        mode === 'wayback' && historyProvider !== 'esri' ? historyProvider : undefined))
        .filter((id) => mode !== 'imagery' || !(id === 'dem_terrarium' || id.startsWith('dem_')))
        .filter((id) => historyProvider !== 'earth' || mode !== 'wayback' || id === earthPreview?.source.id).sort((a, b) =>
        ((sources[a] as { name?: string }).name || '').localeCompare(
          (sources[b] as { name?: string }).name || '',
        ),
      )
      let normalPanelCleanup: (() => void) | undefined
      const selectedSourceKey = desiredBaseKey?.startsWith('src:')
        ? desiredBaseKey.slice(4)
        : null
      const Custom = L.Control.extend({
        options: { position: 'topleft' },
        onAdd: () => {
          const container = L.DomUtil.create(
            'div',
            'leaflet-control-layers leaflet-control',
          )
          const toggle = L.DomUtil.create(
            'a',
            'leaflet-control-layers-toggle',
            container,
          )
          toggle.href = '#'
          toggle.title = t('map.layers')
          toggle.setAttribute('role', 'button')
          toggle.setAttribute('aria-label', t('map.layers'))

          const list = L.DomUtil.create(
            'section',
            'leaflet-control-layers-list',
            container,
          )
          normalPanelCleanup = installClickPinnedLayersControl(container, toggle)

          const baseDiv = L.DomUtil.create('div', 'leaflet-control-layers-base', list)
          for (const key of keys) {
            const layer = cache.get(key)
            if (!layer) continue
            const source = sources[key] as { name?: string }
            const lbl = document.createElement('label')
            lbl.style.display = 'block'
            lbl.style.cursor = 'pointer'
            const radio = document.createElement('input')
            radio.type = 'radio'
            radio.name = 'base-layer-' + mode
            radio.value = key
            radio.style.marginRight = '6px'
            radio.checked = key === selectedSourceKey || map.hasLayer(layer)
            radio.addEventListener('change', () => {
              if (!radio.checked) return
              setSelectedSourceForMode(mode as AppMode, key)
            })
            lbl.appendChild(radio)
            lbl.appendChild(
              document.createTextNode(
                t(`download.source.names.${key}`, { defaultValue: source.name || key }),
              ),
            )
            baseDiv.appendChild(lbl)
          }

          const sep = L.DomUtil.create('div', 'leaflet-control-layers-separator', list)
          sep.setAttribute('aria-hidden', 'true')
          const overlayMount = L.DomUtil.create('div', 'leaflet-control-layers-overlays', list)
          setOverlayControlContainer(overlayMount)

          return container
        },
      })
      const ctrl = new Custom()
      ctrl.addTo(map)
      customControlRef.current = ctrl
      return () => {
        normalPanelCleanup?.()
      }
    }
  }, [
    mode,
    esriHistoryMode,
    historyProvider,
    earthPreview?.id,
    sourcesQuery.data,
    ascendingWaybackVersions,
    tdtToken,
    setSelectedSourceForMode,
    setWaybackPreviewId,
    t,
    // 注意：waybackPreviewId 不放依赖，避免每次切版本都重建 control；下面单独 effect 同步 radio checked
  ])

  // wayback 自定义 control 的 radio checked 同步（不重建）
  useEffect(() => {
    const radios = customControlRadiosRef.current
    if (!radios.length) return
    for (const r of radios) {
      r.checked = r.value === waybackPreviewId
    }
  }, [waybackPreviewId])

  useEffect(() => {
    if (esriHistoryMode) return
    const container = customControlRef.current?.getContainer()
    container?.querySelectorAll<HTMLInputElement>(`input[name="base-layer-${mode}"]`).forEach((radio) => {
      radio.checked = radio.value === selectedSourceByMode[mode]
    })
  }, [mode, esriHistoryMode, selectedSourceByMode])

  // 同步当前期望底图 key → 切换地图上的 base layer
  useEffect(() => {
    const map = mapRef.current
    if (!map || !desiredBaseKey) return

    const removePrevRaster = () => {
      const prevKey = currentBaseLayerKeyRef.current
      if (!prevKey) return
      let prev: L.TileLayer | undefined
      if (prevKey.startsWith('wb:')) {
        prev = waybackLayersRef.current.get(prevKey.slice(3))
      } else if (prevKey.startsWith('src:')) {
        prev = baseLayersRef.current.get(prevKey.slice(4))
      } else if (prevKey === '__fallback') {
        prev = baseLayersRef.current.get('__fallback')
      }
      if (prev && map.hasLayer(prev)) map.removeLayer(prev)
    }

    const removeMvtLayer = () => {
      if (mvtLayerRef.current && map.hasLayer(mvtLayerRef.current)) {
        map.removeLayer(mvtLayerRef.current)
      }
      mvtLayerRef.current = null
      mvtKeyRef.current = null
      mvtConfigRef.current = ''
    }

    // MVT 分支：根据 src:<key> 找到 MVT URL 后通过 maplibreGL 图层挂载
    if (desiredBaseKey.startsWith('src:') && sourcesQuery.data) {
      const key = desiredBaseKey.slice(4)
      const cfg = sourcesQuery.data[key] as
        | { url?: string; max_zoom?: number; name?: string; headers?: Record<string, string> }
        | undefined
      if (cfg?.url && isMvtUrl(cfg.url)) {
        const configSignature = JSON.stringify([cfg.url, cfg.max_zoom, cfg.headers ?? {}])
        if (mvtKeyRef.current === desiredBaseKey && mvtConfigRef.current === configSignature) return
        let cancelled = false
        const center = map.getCenter()
        const hasHeaders = Object.keys(cfg.headers ?? {}).length > 0
        const localPrefix = navigator.userAgent.toLowerCase().includes('windows')
          ? 'http://gdsource.localhost' : 'gdsource://localhost'
        const previewUrl = hasHeaders
          ? `${localPrefix}/${encodeURIComponent(key)}/{z}/{x}/{y}.pbf` : cfg.url
        discoverMvtLayers(previewUrl, center.lng, center.lat)
          .then((result) => {
            if (cancelled) return
            const effectiveUrl = result.canonicalTileUrl ?? previewUrl
            const style = buildMvtStyle({
              urlTemplate: effectiveUrl,
              layers: result.layers,
              maxZoom: cfg.max_zoom ?? 14,
              includeBaseRaster: false,
            })
            removePrevRaster()
            removeMvtLayer()
            const layer = L.maplibreGL({
              style,
              attributionControl: false,
            })
            layer.addTo(map)
            mvtLayerRef.current = layer
            mvtKeyRef.current = desiredBaseKey
            mvtConfigRef.current = configSignature
            currentBaseLayerKeyRef.current = desiredBaseKey
          })
          .catch((err) => {
            console.warn('[map-canvas] MVT layer build failed:', err)
          })
        return () => {
          cancelled = true
        }
      }
    }

    // 非 MVT 分支：使用 Leaflet 栅格图层；若之前是 MVT，先清理
    removeMvtLayer()
    let target: L.TileLayer | undefined
    if (desiredBaseKey.startsWith('wb:')) {
      target = waybackLayersRef.current.get(desiredBaseKey.slice(3))
    } else if (desiredBaseKey.startsWith('src:')) {
      target = baseLayersRef.current.get(desiredBaseKey.slice(4))
    } else if (desiredBaseKey === '__fallback') {
      target = baseLayersRef.current.get('__fallback')
    }
    if (!target) return
    if (currentBaseLayerKeyRef.current === desiredBaseKey && map.hasLayer(target)) return
    removePrevRaster()
    target.addTo(map)
    target.bringToBack?.()
    currentBaseLayerKeyRef.current = desiredBaseKey
  }, [desiredBaseKey, sourcesQuery.data, ascendingWaybackVersions, waybackProxyBaseUrl])

  // 同步本地矢量图层（按 revision 增量 diff）
  useEffect(() => {
    const map = mapRef.current
    if (!map) return
    const colors = ['#e74c3c', '#3498db', '#2ecc71', '#9b59b6', '#f39c12', '#1abc9c']
    const cache = vectorLayerMapRef.current
    const currentIds = new Set(vectorLayers.map((l) => l.id))

    // 移除不再存在的图层
    for (const [id, layer] of cache) {
      if (!currentIds.has(id)) {
        if (map.hasLayer(layer)) map.removeLayer(layer)
        cache.delete(id)
      }
    }

    // 新增图层
    let lastBounds: L.LatLngBounds | null = null
    vectorLayers.forEach((entry, idx) => {
      if (cache.has(entry.id)) return
      const color = colors[idx % colors.length]
      const layer = L.geoJSON(entry.geojson as never, {
        style: () => ({ color, fillColor: color, fillOpacity: 0.3, weight: 2 }),
        pointToLayer: (_f, latlng) =>
          L.circleMarker(latlng, {
            radius: 6,
            fillColor: color,
            color: '#fff',
            weight: 1,
            fillOpacity: 0.8,
          }),
        onEachFeature: (feature, lyr) => {
          if (feature?.properties) {
            const html = Object.entries(feature.properties as Record<string, unknown>)
              .filter(([, v]) => v !== null && v !== '')
              .slice(0, 10)
              .map(
                ([k, v]) =>
                  `<b>${escapeHtml(String(k))}:</b> ${escapeHtml(String(v))}`,
              )
              .join('<br>')
            if (html) lyr.bindPopup(html)
          }
        },
      })
      layer.addTo(map)
      cache.set(entry.id, layer)
      try {
        const b = layer.getBounds()
        if (b.isValid()) lastBounds = b
      } catch {
        // ignore
      }
    })

    if (lastBounds) {
      map.fitBounds(lastBounds, { animate: false })
    }
  }, [vectorLayers, vectorRevision])

  return (
    <div className="relative h-full w-full">
      <div ref={containerRef} className="absolute inset-0" />
      <FoundationMapPanel />
      {overlayControlContainer && createPortal(<div className="max-w-64 space-y-1" data-map-overlay-controls>
        {overlaySelection.length > 0 && <><p className="px-1 pt-1 text-xs font-medium">{t('download.output.overlays')}</p>
          {overlaySelection.map((entry) => <label key={entry.sourceId} className="flex cursor-pointer items-center gap-2 px-1 py-1 text-xs">
            <Checkbox checked={entry.visible} disabled={!validOverlayIds([entry.sourceId], sourcesQuery.data ?? {}, mapBaseId).length}
              onChange={(event) => setOverlayVisibility(mode, entry.sourceId, event.target.checked)}/>
            <span className="min-w-0 break-words">{sourcesQuery.data?.[entry.sourceId]?.name ?? entry.sourceId}</span>
          </label>)}</>}
        <Button type="button" variant="ghost" size="sm" className="mt-1 w-full justify-start gap-1 text-xs"
          onClick={() => setOverlayDialogOpen(true)}><Layers className="size-3.5"/>{t('overlays.configure')}</Button>
      </div>, overlayControlContainer)}
      <Dialog open={overlayDialogOpen} onOpenChange={setOverlayDialogOpen}>
        <DialogContent onCloseAutoFocus={(event) => {
          event.preventDefault()
          customControlRef.current?.getContainer()?.querySelector<HTMLElement>('.leaflet-control-layers-toggle')?.focus()
        }}>
          <DialogHeader><DialogTitle>{t('overlays.configure')}</DialogTitle>
            <DialogDescription>{t(mode === 'imagery' || mode === 'wayback' ? 'overlays.previewHint' : 'overlays.previewOnlyHint')}</DialogDescription></DialogHeader>
          {sourcesQuery.isError ? <div className="space-y-2">
            <p role="alert" className="text-sm text-destructive">{t('overlays.loadError')}</p>
            <Button type="button" variant="outline" size="sm" onClick={() => void sourcesQuery.refetch()} disabled={sourcesQuery.isFetching}>{t('overlays.retry')}</Button>
          </div>
            : sourcesQuery.isLoading ? <p className="text-sm text-muted-foreground">{t('common.loading')}</p>
            : <SharedOverlayPicker target="preview" mode={mode} sources={sourcesQuery.data ?? {}} baseId={mapBaseId}/>}
        </DialogContent>
      </Dialog>
      {mode === 'wayback' && historyProvider === 'earth' && !earthPreview && (
        <div role="status" data-earth-preview-pending className="pointer-events-none absolute left-16 right-16 top-3 z-[500] mx-auto max-w-lg rounded-md border bg-background/95 px-3 py-2 text-xs text-muted-foreground shadow-sm">
          {t('wayback.earth.previewPending')}
        </div>
      )}
      {measureControlContainer &&
        createPortal(
          <>
            <button
              type="button"
              className={measureMode === 'distance' ? 'is-active' : undefined}
              title={t('map.measureDistance')}
              aria-label={t('map.measureDistance')}
              aria-pressed={measureMode === 'distance'}
              onClick={() => {
                void trackTelemetry('measurement_used', { action: 'distance' })
                measureActionsRef.current?.toggle('distance')
              }}
            >
              <Ruler size={16} strokeWidth={2} aria-hidden />
            </button>
            <button
              type="button"
              className={measureMode === 'area' ? 'is-active' : undefined}
              title={t('map.measureArea')}
              aria-label={t('map.measureArea')}
              aria-pressed={measureMode === 'area'}
              onClick={() => {
                void trackTelemetry('measurement_used', { action: 'area' })
                measureActionsRef.current?.toggle('area')
              }}
            >
              <Pentagon size={16} strokeWidth={2} aria-hidden />
            </button>
            <button
              type="button"
              title={t('map.clearMeasure')}
              aria-label={t('map.clearMeasure')}
              onClick={() => {
                void trackTelemetry('measurement_used', { action: 'clear' })
                measureActionsRef.current?.clear()
              }}
            >
              <Trash2 size={16} strokeWidth={2} aria-hidden />
            </button>
          </>,
          measureControlContainer,
        )}
      {waybackFromCache && esriHistoryMode && (
        <div className="pointer-events-none absolute left-1/2 top-2 z-10 -translate-x-1/2">
          <div className="rounded-md border border-yellow-500/40 bg-yellow-500/10 px-3 py-1 text-xs text-yellow-700 shadow-sm backdrop-blur dark:text-yellow-400">
            {t('map.offlineVersions')}
          </div>
        </div>
      )}
      {error && (
        <div className="pointer-events-none absolute right-3 top-20 z-10 flex flex-col items-end gap-2">
          <div className="pointer-events-auto rounded-md border border-destructive/40 bg-destructive/10 px-2 py-1 text-xs text-destructive shadow-sm">
            {error}
          </div>
        </div>
      )}
      <div data-tour="graticule-control" className="pointer-events-auto absolute right-3 top-3 z-10 rounded-md border bg-background/95 p-2 text-xs shadow-sm backdrop-blur">
        <div className="flex items-center gap-2">
          <label className="flex items-center gap-1.5 whitespace-nowrap text-foreground">
            <input
              type="checkbox"
              checked={graticuleVisible}
              onChange={(e) => {
                const enabled = e.currentTarget.checked
                setGraticuleVisible(enabled)
                void trackTelemetry('graticule_changed', {
                  enabled,
                  interval_mode: graticuleAuto ? 'auto' : 'fixed',
                  interval: graticuleInterval,
                })
              }}
              className="size-3.5 accent-primary"
            />
            {t('map.graticule')}
          </label>
          <select
            value={graticuleAuto ? 'auto' : String(graticuleInterval)}
            onChange={(e) => {
              const value = e.currentTarget.value
              if (value === 'auto') {
                setGraticuleAuto(true)
                void trackTelemetry('graticule_changed', {
                  enabled: graticuleVisible,
                  interval_mode: 'auto',
                  interval: graticuleInterval,
                })
                return
              }
              const interval = Number(value)
              setGraticuleAuto(false)
              setGraticuleInterval(interval)
              void trackTelemetry('graticule_changed', {
                enabled: graticuleVisible,
                interval_mode: 'fixed',
                interval,
              })
            }}
            disabled={!graticuleVisible}
            className="h-7 rounded-md border bg-background px-2 text-xs outline-none disabled:opacity-50"
            title={t('map.graticuleInterval')}
          >
            <option value="auto">{t('map.auto')}</option>
            {GRATICULE_INTERVALS.map((interval) => (
              <option key={interval} value={interval}>
                {interval}°
              </option>
            ))}
          </select>
        </div>
        {graticuleVisible && effectiveGraticuleInterval !== null && graticuleAuto && (
          <div className="mt-1 text-[11px] text-muted-foreground">
            {t('map.currentInterval', { value: trimDegree(effectiveGraticuleInterval) })}
          </div>
        )}
        {graticuleVisible &&
          effectiveGraticuleInterval !== null &&
          !graticuleAuto &&
          effectiveGraticuleInterval !== graticuleInterval && (
            <div className="mt-1 text-[11px] text-muted-foreground">
              {t('map.denseInterval', { value: trimDegree(effectiveGraticuleInterval) })}
            </div>
          )}
      </div>
    </div>
  )
}
