import type { SelectionAreas } from '@/store/selection-store'
import type { Bounds, OutputFormat, Polygon } from '@/types/api'

export function boundsToCropPolygon(bounds: Bounds): Polygon {
  return [
    [
      { lat: bounds.north, lng: bounds.west },
      { lat: bounds.north, lng: bounds.east },
      { lat: bounds.south, lng: bounds.east },
      { lat: bounds.south, lng: bounds.west },
    ],
  ]
}

export function buildSelectionCropPolygon(
  bounds: Bounds | null | undefined,
  polygon: Polygon | null | undefined,
  enabled: boolean,
  format?: OutputFormat,
  areas?: SelectionAreas | null,
): Polygon | null {
  if (!enabled || !bounds) return null
  if ((format === 'geotiff' || format === 'png') && areas?.some(part => part.length > 1)) {
    return areas.flatMap(part => part.map(ring => ring.map(([lng, lat]) => ({ lng, lat }))))
  }
  if (polygon && polygon.length > 0) return polygon
  return boundsToCropPolygon(bounds)
}
