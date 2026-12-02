import test from 'node:test'
import assert from 'node:assert/strict'
import { buildSelectionCropPolygon } from './crop-utils.ts'

const bounds = { north: 5, south: 0, west: 0, east: 5 }
const box = (a: number, b: number) => [[a, a], [b, a], [b, b], [a, b], [a, a]]
const parts = [[box(0, 3), box(1, 2)], [box(4, 5)]]
const ring = (r: number[][]) => r.map(([lng, lat]) => ({ lng, lat }))
const outer = parts.map(part => ring(part[0]))

test('raster crop includes islands and holes, and respects the disabled preference', () => {
  for (const format of ['geotiff', 'png'] as const) {
    assert.deepEqual(buildSelectionCropPolygon(bounds, outer, true, format, parts), parts.flat().map(ring))
    assert.equal(buildSelectionCropPolygon(bounds, outer, false, format, parts), null)
  }
  assert.deepEqual(buildSelectionCropPolygon(bounds, outer, true, 'tiles', parts), outer)
})
