// Optional design tool. Checked-in icons keep npm and Cargo builds independent
// of the rasterizer. Use sharp 0.34.5 when the vector masters change.
import { createRequire } from 'node:module'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const sharp = createRequire(import.meta.url)('sharp')
const front = fileURLToPath(new URL('../', import.meta.url))
const out = resolve(process.argv[2] || resolve(front, '../src-tauri/icons'))
const full = await readFile(resolve(front, 'src/brand/geod.svg'))
const small = await readFile(resolve(front, 'src/brand/geod-small.svg'))
await mkdir(out, { recursive: true })
const save = (file, buffer) => writeFile(resolve(out, file), buffer)
const pngs = new Map()
async function raster(size) {
  if (!pngs.has(size)) {
    const mini = size <= 24
    const density = Math.round(72 * size * (size > 256 ? 2 : 5) / (mini ? 24 : 128))
    const png = await sharp(mini ? small : full, { density })
      .resize(size, size).toColourspace('srgb').ensureAlpha()
      .png({ compressionLevel: 9 }).toBuffer()
    pngs.set(size, png)
  }
  return pngs.get(size)
}

// Keep 32 first for Tauri releases that use the first ICO entry as the
// default window icon. Windows can pick the other sizes by display scale.
const sizes = [32, 16, 20, 24, 30, 36, 40, 48, 60, 64, 72, 80, 96, 128, 256]
const dir = Buffer.alloc(6 + 16 * sizes.length)
dir.writeUInt16LE(1, 2)
dir.writeUInt16LE(sizes.length, 4)
let next = dir.length
for (const [i, size] of sizes.entries()) {
  const data = await raster(size)
  const at = 6 + 16 * i
  dir[at] = dir[at + 1] = size === 256 ? 0 : size
  dir.writeUInt16LE(1, at + 4)
  dir.writeUInt16LE(32, at + 6)
  dir.writeUInt32LE(data.length, at + 8)
  dir.writeUInt32LE(next, at + 12)
  next += data.length
  await save(size === 256 ? '128x128@2x.png' : size + 'x' + size + '.png', data)
}
await save('icon.ico', Buffer.concat([dir, ...sizes.map(s => pngs.get(s))]))

await save('icon.png', await raster(512))
for (const size of [30, 44, 71, 89, 107, 142, 150, 284, 310]) {
  await save('Square' + size + 'x' + size + 'Logo.png', await raster(size))
}
await save('StoreLogo.png', await raster(50))

// Modern ICNS chunks contain PNG artwork, including the Retina counterparts.
function chunk(type, payload) {
  const header = Buffer.alloc(8)
  header.write(type, 'ascii')
  header.writeUInt32BE(8 + payload.length, 4)
  return Buffer.concat([header, payload])
}
const macSizes = {
  icp4: 16, icp5: 32, icp6: 64, ic07: 128, ic08: 256, ic09: 512,
  ic10: 1024, ic11: 32, ic12: 64, ic13: 256, ic14: 512,
}
const icons = []
for (const [id, size] of Object.entries(macSizes)) icons.push(chunk(id, await raster(size)))
await save('icon.icns', chunk('icns', Buffer.concat(icons)))

// Native launch uses two transparent layers. Keep the SVG geometry in one place.
// The extra margin accommodates the moving crossbar and soft desktop shadow.
const source = full.toString('utf8')
const parts = source.match(/(<defs>[\s\S]*?<\/defs>)\s*(<g class="geod-body">[\s\S]*?)\s*(<g class="geod-bar">[\s\S]*?)\s*<\/svg>/)
if (!parts) throw new Error('GeoD master must contain a body and a crossbar')
const extent = 384
const layers = []
for (const [i, part] of parts.slice(2).entries()) {
  const shadow = i === 0 ? '5.6' : '2.8'
  const dy = i === 0 ? '4.2' : '1.5'
  const layer = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="-16 -16 160 160" width="768" height="768">' +
    parts[1] + '<filter id="ambient" x="-45%" y="-60%" width="200%" height="240%" color-interpolation-filters="sRGB">' +
    '<feGaussianBlur in="SourceAlpha" stdDeviation="' + shadow + '" result="blur"/>' +
    '<feOffset in="blur" dy="' + dy + '" result="shade"/>' +
    '<feFlood flood-color="#0e1648" flood-opacity=".24"/>' +
    '<feComposite in2="shade" operator="in"/>' +
    '<feMerge><feMergeNode/><feMergeNode in="SourceGraphic"/></feMerge></filter>' +
    '<g filter="url(#ambient)">' + part + '</g></svg>'
  layers.push({input: await sharp(Buffer.from(layer)).resize(extent, extent).png().toBuffer(), left: 0, top: i * extent})
}
await save('startup-layers.png', await sharp({
  create: {width: extent, height: extent * 2, channels: 4, background: '#00000000'},
}).composite(layers).png({compressionLevel: 9}).toBuffer())
