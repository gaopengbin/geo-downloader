import L from 'leaflet'
import type { LatLngRing, MapBounds, SelectionAreas } from '@/store/selection-store'

type Ring = LatLngRing | number[][]
type Part = { rings: Ring[]; north: number; south: number; east: number; west: number }
const lng = (p: LatLngRing[number] | number[]) => Array.isArray(p) ? p[0] : p.lng
const lat = (p: LatLngRing[number] | number[]) => Array.isArray(p) ? p[1] : p.lat
const style = { color: '#2563eb' }

type EditedAreas = (changed: L.LayerGroup) => SelectionAreas | null

function contains(part: Part, point: L.LatLng) {
  if (point.lng < part.west || point.lng > part.east || point.lat < part.south || point.lat > part.north) return false
  let inside = false
  for (const ring of part.rings) {
    let last = ring[ring.length - 1]
    for (const next of ring) {
      if ((lat(next) > point.lat) !== (lat(last) > point.lat) &&
        point.lng < (lng(last) - lng(next)) * (point.lat - lat(next)) / (lat(last) - lat(next)) + lng(next)) inside = !inside
      last = next
    }
  }
  return inside
}

export function renderSelection(map: L.Map, drawn: L.FeatureGroup, bounds: MapBounds, polygon: LatLngRing[], areas: SelectionAreas | null, onEdit: (collect: EditedAreas | null) => void) {
  const parts: Ring[][] = areas ?? polygon.map(ring => [ring])
  const frame = L.latLngBounds([bounds.south, bounds.west], [bounds.north, bounds.east])
  map.fitBounds(frame, { animate: false, maxZoom: 14 })

  const editable = () => {
    for (const rings of parts) {
      const points = rings.map(ring => ring.map(p => L.latLng(lat(p), lng(p))))
      drawn.addLayer(L.polygon(points, style))
    }
  }
  if (parts.length <= 128 && parts.reduce((n, part) => n + part.reduce((k,r) => k+r.length,0),0) <= 20000) {
    editable()
    return
  }

  // Keep the authoritative coordinates for downloads and edits. The overview
  // only needs visible rings at the current screen resolution.
  const indexed: Part[] = parts.map(rings => {
    let north = -Infinity, south = Infinity, east = -Infinity, west = Infinity
    for (const point of rings[0]) {
      const x = lng(point), y = lat(point)
      north = Math.max(north, y); south = Math.min(south, y)
      east = Math.max(east, x); west = Math.min(west, x)
    }
    return { rings, north, south, east, west }
  })
  // An empty path gives Leaflet.draw its toolbar target. The overview bitmap
  // paints each visible part separately to avoid one enormous compound path.
  const preview = L.polygon([], { interactive: false, stroke: false, fill: false })
  const canvas = L.DomUtil.create('canvas', 'leaflet-zoom-hide', map.getPane('overlayPane'))
  canvas.style.position = 'absolute'
  canvas.style.pointerEvents = 'none'
  const opened = new Map<Part, L.Polygon>()
  let mode: 'edit' | 'delete' | null = null
  const redraw = () => {
    const ctx = canvas.getContext('2d')
    if (!ctx) return
    const size = map.getSize()
    const origin = map.containerPointToLayerPoint([0, 0])
    L.DomUtil.setPosition(canvas, origin)
    const scale = Math.min(window.devicePixelRatio || 1, 2)
    canvas.width = Math.round(size.x * scale)
    canvas.height = Math.round(size.y * scale)
    canvas.style.width = size.x + 'px'
    canvas.style.height = size.y + 'px'
    ctx.scale(scale, scale)
    ctx.strokeStyle = style.color
    ctx.fillStyle = 'rgba(37,99,235,0.2)'
    ctx.lineWidth = 2
    const view = map.getBounds()
    const dx = 360 / (256 * 2 ** map.getZoom())
    const dy = dx * Math.max(0.08, Math.cos(Math.max(Math.abs(view.getNorth()), Math.abs(view.getSouth())) * Math.PI / 180))
    const dots = new Set<number>()
    for (const part of indexed) {
      if (opened.has(part) || part.east < view.getWest() || part.west > view.getEast() ||
        part.north < view.getSouth() || part.south > view.getNorth()) continue
      if (part.east - part.west < dx && part.north - part.south < dy) {
        const p = map.latLngToContainerPoint([(part.north + part.south) / 2, (part.east + part.west) / 2])
        if (p.x >= 0 && p.x < size.x && p.y >= 0 && p.y < size.y) dots.add(p.y * size.x + p.x)
        continue
      }
      ctx.beginPath()
      for (const ring of part.rings) {
        let lastX = Infinity, lastY = Infinity, first = true
        for (const point of ring) {
          const x = lng(point), y = lat(point)
          if (Math.abs(x - lastX) < dx * 0.65 && Math.abs(y - lastY) < dy * 0.65) continue
          const p = map.latLngToContainerPoint([y, x])
          if (first) ctx.moveTo(p.x, p.y)
          else ctx.lineTo(p.x, p.y)
          first = false
          lastX = x
          lastY = y
        }
        ctx.closePath()
      }
      ctx.fill('evenodd')
      ctx.stroke()
    }
    ctx.fillStyle = style.color
    for (const pixel of dots) ctx.fillRect(pixel % size.x, Math.floor(pixel / size.x), 1, 1)
  }
  // Leaflet.draw creates a draggable marker for every editable vertex.
  // Materialize only the polygon the user picks, at its original precision.
  const pick = (event: L.LeafletMouseEvent) => {
    const part = indexed.find(part => !opened.has(part) && contains(part, event.latlng))
    if (!part) return
    const points = part.rings.map(ring => ring.map(p => L.latLng(lat(p), lng(p))))
    const layer = L.polygon(points, style)
    opened.set(part, layer)
    drawn.addLayer(layer)
    if (mode === 'delete') layer.fire('click')
    redraw()
  }
  const beginEdit = (event: L.LeafletEvent) => {
    mode = event.type === 'draw:editstart' ? 'edit' : 'delete'
    if (mode === 'edit') {
      drawn.removeLayer(preview)
      preview.addTo(map)
    }
    map.on('click', pick)
    onEdit(changed => {
      if (mode === 'delete' && changed.hasLayer(preview)) return []
      if (changed.getLayers().length === 0) return null
      return indexed.flatMap((part, index) => {
        const layer = opened.get(part)
        if (layer && changed.hasLayer(layer)) {
          if (mode === 'delete') return []
          const geometry = layer.toGeoJSON(false).geometry
          return geometry.type === 'Polygon' ? [geometry.coordinates] : geometry.coordinates
        }
        return [areas?.[index] ?? part.rings.map(ring => ring.map(p => [lng(p), lat(p)]))]
      })
    })
  }
  const endEdit = () => {
    map.off('click', pick)
    onEdit(null)
    mode = null
    opened.clear()
    drawn.clearLayers()
    drawn.addLayer(preview)
    redraw()
  }
  drawn.addLayer(preview)
  redraw()
  map.on('moveend resize', redraw)
  map.on('draw:editstart draw:deletestart', beginEdit)
  map.on('draw:editstop draw:deletestop', endEdit)
  return () => {
    onEdit(null)
    map.off('click', pick)
    map.off('moveend resize', redraw)
    map.off('draw:editstart draw:deletestart', beginEdit)
    map.off('draw:editstop draw:deletestop', endEdit)
    drawn.removeLayer(preview)
    preview.remove()
    canvas.remove()
  }
}
