// Verify the public brand surface, including images embedded in older product demos.
const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');
const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const root = join(__dirname, '..');
const asset = path => readFileSync(join(root, 'public', path));
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const products = ['geod', 'agent'];
for (const id of products) {
  for (const suffix of ['', '-small']) {
    const svg = asset('/geod-site/g/' + id + suffix + '.svg').toString();
    assert.match(svg, /viewBox="0 0 128 128"/);
    assert.doesNotMatch(svg, /<script|<foreignObject|href="https?:/i);
  }
  for (const size of [32, 180, 512]) {
    const png = asset('/geod-site/g/' + id + '-' + size + '.png');
    assert.equal(png.readUInt32BE(16), size);
    assert.equal(png.readUInt32BE(20), size);
  }
  for (const locale of ['en', 'zh']) {
    const cover = asset('/geod-site/g/' + id + '-cover-' + locale + '.jpg');
    assert.equal(cover.readUInt16BE(0), 0xffd8);
  }
}
assert.notEqual(digest(asset('/geod-site/g/geod.svg')), digest(asset('/geod-site/g/agent.svg')));
for (const alias of ['/favicon.ico', '/geod-site/favicon.ico']) {
  assert.deepEqual(asset(alias), asset('/geod-site/g/geod.ico'));
}
for (const alias of ['/geod-site/icon.png', '/geod-site/logo-symbol.png']) {
  assert.deepEqual(asset(alias), asset('/geod-site/g/geod-512.png'));
}
const shots = require('../src/lib/agent-screenshots.json');
for (const image of shots.images) {
  const file = asset(image.target);
  assert.equal(digest(file), image.sha256, image.target);
  assert.equal(file.readUInt32BE(16), image.width);
  assert.equal(file.readUInt32BE(20), image.height);
}
console.log('Verified both product marks, localized previews, favicon aliases and ' + shots.images.length + ' gallery images.');
