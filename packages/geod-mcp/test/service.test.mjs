import assert from 'node:assert/strict';
import test from 'node:test';
import { mkdtemp, readFile, realpath, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { setImmediate as nextTurn } from 'node:timers/promises';
import { GeoDService } from '../src/service.mjs';

function deferred() {
  let resolve;
  const promise = new Promise(done => { resolve = done; });
  return { promise, resolve };
}

async function fixture(t, extraEnv = {}) {
  const directory = await mkdtemp(path.join(tmpdir(), 'geod-service-test-'));
  const service = new GeoDService({ GEOD_WORKSPACE: directory, GEOD_OUTPUT_DIR: path.join(directory, 'output'), GEOD_MAX_CONCURRENT_JOBS: '1', ...extraEnv });
  await service.ready;
  t.after(async () => {
    await service.close();
    const target = await realpath(directory);
    if (path.dirname(target) !== await realpath(tmpdir()) || !path.basename(target).startsWith('geod-service-test-')) throw new Error('Unexpected temporary cleanup target');
    await rm(target, { recursive: true, force: true });
  });
  return service;
}

test('hosted source catalog stays limited to NASA and refuses registration', async t => {
  const service = await fixture(t, { GEOD_PUBLIC_MCP: '1' });
  const catalog = await service.sources({ action: 'list' });
  assert.deepEqual(catalog.sources.map(source => source.id), ['nasa_gibs_blue_marble','nasa_modis_terra','nasa_viirs_snpp']);
  await assert.rejects(service.sources({ action: 'register', id: 'custom' }), { code: 'LOCAL_ONLY' });
  const request = await service.requestValue({ schemaVersion: '1.0', name: 'source test', bounds: [0, 0, 1, 1], imagery: { sourceId: 'nasa_gibs_blue_marble', zoom: 0 } });
  assert.equal(request.imagery.source, 'nasa_gibs_blue_marble');
  assert.match(request.imagery.url, /^https:\/\/gibs\.earthdata\.nasa\.gov\//);
  await assert.rejects(service.requestValue({ imagery: { sourceId: 'other', zoom: 0 } }), { code: 'SOURCE_NOT_ALLOWED' });
});

test('close waits for a reserved job and never starts its worker after shutdown', { timeout: 5000 }, async t => {
  const service = await fixture(t);
  const enteredPersist = deferred();
  const releasePersist = deferred();
  const persist = service.persist.bind(service);
  let firstPersist = true;
  let workerStarted = false;
  service.persist = async job => {
    if (firstPersist) {
      firstPersist = false;
      enteredPersist.resolve();
      await releasePersist.promise;
    }
    return persist(job);
  };
  const starting = service.startJob('test', async () => { workerStarted = true; return { ok: true }; });
  await enteredPersist.promise;
  let closeResolved = false;
  const closing = service.close().then(() => { closeResolved = true; });
  try {
    await nextTurn();
    assert.equal(closeResolved, false, 'closing must wait for a reservation that has not finished setup');
    assert.equal(workerStarted, false);
  } finally {
    releasePersist.resolve();
    await starting;
    await closing;
  }
  assert.equal(workerStarted, false, 'a worker must not start after close aborts its reservation');
  const job = [...service.jobs.values()][0];
  assert.equal(job.record.status, 'cancelled');
  const stored = JSON.parse(await readFile(path.join(job.dir, 'job.json'), 'utf8'));
  assert.equal(stored.status, 'cancelled');
  assert.equal(stored.error.code, 'CANCELLED');
});

test('failed reservation setup releases the slot and lets close finish', { timeout: 5000 }, async t => {
  const service = await fixture(t);
  const enteredPersist = deferred();
  const releasePersist = deferred();
  let workerStarted = false;
  service.persist = async () => {
    enteredPersist.resolve();
    await releasePersist.promise;
    throw Object.assign(new Error('Test persistence failure'), { code: 'TEST_PERSISTENCE' });
  };
  const starting = service.startJob('test', async () => { workerStarted = true; return { ok: true }; });
  // Attach the rejection assertion immediately, before releasing the failing write.
  const rejected = assert.rejects(starting, { code: 'TEST_PERSISTENCE' });
  await enteredPersist.promise;
  const closing = service.close();
  releasePersist.resolve();
  await rejected;
  await closing;
  assert.equal(workerStarted, false);
  assert.equal(service.jobs.size, 0);
});

test('Wayback selection and hosted metadata have separate limits from local batch downloads', async t => {
  const hosted = await fixture(t, { GEOD_PUBLIC_MCP: '1' });
  const local = await fixture(t);
  const request = { imagery: { sourceId: 'wayback', zoom: 3 } };
  await assert.rejects(hosted.wayback({action:'scan',limit:9}), {code:'RESOURCE_LIMIT'});
  await assert.rejects(hosted.startFetch(request, {waybackDates:['2026-10-29']}), {code:'LOCAL_ONLY'});
  await assert.rejects(local.startFetch(request), {code:'OFFLINE_RIGHTS_REQUIRED'});
  request.imagery.offlineAuthorized = true;
  await assert.rejects(local.startFetch(request, {waybackDates:['2026-10-29','2026-10-29']}), {code:'INVALID_REQUEST'});
  local.run = async (bin,args) => args;
  assert.deepEqual(await local.wayback({action:'scan',bounds:[0,0,1,1],zoom:0}), ['wayback','scan','--bounds','0,0,1,1','--zoom','0']);
});
