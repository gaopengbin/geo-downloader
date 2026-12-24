import assert from 'node:assert/strict';
import { createHash, randomBytes } from 'node:crypto';
import { createServer, request } from 'node:http';
import { Script } from 'node:vm';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { Client, StreamableHTTPClientTransport } from '@modelcontextprotocol/client';
import { createGeoDHttpServer } from '../src/http.mjs';

const root = fileURLToPath(new URL('../../..', import.meta.url));
const bin = process.env.GEOD_TEST_BIN || path.join(root, 'target', 'release', process.platform === 'win32' ? 'geod.exe' : 'geod');
const post = (url, value, form = false, headers = {}) => fetch(url, { method: 'POST', headers: { 'content-type': form ? 'application/x-www-form-urlencoded' : 'application/json', ...headers }, body: form ? new URLSearchParams(value) : JSON.stringify(value) });

// Model the two HTTPS virtual hosts while connecting only to the test listener.
function viaHost(url, host, { data, origin, cookie } = {}) {
  return new Promise((resolve, reject) => {
    const headers = { host, ...(origin && { origin }), ...(cookie && { cookie }) };
    const req = request(url, { method: data ? 'POST' : 'GET', headers }, res => {
      let text = '';
      res.setEncoding('utf8');
      res.on('data', chunk => { text += chunk; });
      res.on('end', () => resolve({ status: res.statusCode, headers: res.headers, text }));
    });
    req.on('error', reject);
    req.end(data ? JSON.stringify(data) : undefined);
  });
}

test('website consent reuses a GeoD session only on the website and requires confirmation for the displayed user', async t => {
  const folder = await mkdtemp(path.join(os.tmpdir(), 'geod-consent-'));
  const host = 'geod.laogao.xyz', origin = 'https://' + host;
  const cookie = 'geostyle_session=' + 'a'.repeat(43);
  const userId = 'user-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa';
  const seen = [];
  const account = createServer((req, res) => {
    seen.push([req.method, req.url, req.headers.cookie]);
    res.end(JSON.stringify({ user: req.headers.cookie === cookie ? { id: userId } : null }));
  });
  await new Promise(resolve => account.listen(0, '127.0.0.1', resolve));
  t.after(() => account.close());
  await writeFile(path.join(folder, 'owner'), randomBytes(32).toString('hex'));
  const { server, service } = await createGeoDHttpServer({
    GEOD_MCP_TOKEN_FILE: path.join(folder, 'owner'), GEOD_MCP_OAUTH_STATE_FILE: path.join(folder, 'oauth.json'),
    GEOD_ACCOUNT_API_URL: `http://127.0.0.1:${account.address().port}/api/account`,
    GEOD_MCP_WEBSITE_CONSENT: '1', GEOD_WORKSPACE: folder, GEOD_BIN: bin, GEOD_RENDER_ENABLED: '0',
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(async () => {
    await new Promise(resolve => server.close(resolve));
    await service.close();
    await rm(folder, { recursive: true, force: true });
  });
  const base = `http://127.0.0.1:${server.address().port}/oauth`;
  const redirect = 'http://127.0.0.1:49152/callback';
  const register = await viaHost(base+'/register', 'laogao.xyz', { data: { redirect_uris: [redirect], client_name: '<script>test</script>' } });
  const query = new URLSearchParams({
    client_id: JSON.parse(register.text).client_id, redirect_uri: redirect, response_type: 'code',
    code_challenge_method: 'S256', code_challenge: 'a'.repeat(43), state: 'state+&=', scope: 'geod:tools',
    resource: 'https://laogao.xyz/geod-mcp/mcp',
  });
  const url = base+'/authorize?'+query;
  const entry = await viaHost(url, 'laogao.xyz');
  assert.equal(entry.status, 303);
  assert.equal(entry.headers.location, origin+'/geod-mcp/oauth/authorize?'+query);
  assert.equal((await viaHost(base+'/token', host, { data: {} })).status, 403);
  const page = await viaHost(url, host, { cookie });
  assert.equal(page.status, 200);
  assert.equal(page.headers['cache-control'], 'no-store');
  assert.match(page.text, /website=true/);
  assert.match(page.text, /id="credentials" hidden/);
  assert.doesNotMatch(page.text, /<script>test|geostyle_session=/);
  assert.equal(seen.length, 0);
  const transaction = page.text.match(/const tx="([^"]+)"/)[1];
  const data = { transaction, userId };
  const approve = (changes, target = host) => viaHost(base+'/approve', target, { data, origin, cookie: cookie+'; other=private', ...changes });
  assert.equal((await approve({ origin: undefined })).status, 403);
  assert.equal((await approve({ origin: 'https://laogao.xyz' })).status, 403);
  assert.equal((await approve({ origin: 'https://laogao.xyz' }, 'laogao.xyz')).status, 403);
  assert.equal((await approve({ cookie: undefined })).status, 401);
  assert.equal((await approve({ cookie: 'geostyle_session='+'b'.repeat(43) })).status, 401);
  assert.equal((await approve({ data: { transaction, userId: 'different' } })).status, 409);
  assert.equal((await approve({ data: { transaction } })).status, 409);
  const results = await Promise.all([approve(), approve()]);
  assert.deepEqual(results.map(r => r.status).sort(), [200,400]);
  const callback = new URL(JSON.parse(results.find(r => r.status===200).text).redirect);
  assert.equal(callback.searchParams.get('state'), 'state+&=');
  assert.ok(callback.searchParams.get('code'));
  assert.deepEqual(seen.at(-1), ['GET', '/api/account', cookie]);
});

test('separate account OAuth uses PKCE, resource binding and isolated MCP workspace', async () => {
  const folder = await mkdtemp(path.join(os.tmpdir(), 'geod-oauth-'));
  const owner = randomBytes(32).toString('hex');
  await writeFile(path.join(folder, 'owner'), owner);
  const legacyToken = randomBytes(32).toString('base64url');
  await writeFile(path.join(folder, 'oauth.json'), JSON.stringify({ access: { [createHash('sha256').update(legacyToken).digest('hex')]: { userId: 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa', resource: 'https://laogao.xyz/geod-mcp/mcp', expires: Math.floor(Date.now() / 1000) + 3600 } } }));
  const account = createServer(async (req, res) => {
    const validSession = req.headers.cookie === 'geostyle_session=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa';
    if (req.url === '/api/account' && req.method === 'GET') {
      res.writeHead(200, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ user: validSession ? { id: 'user-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa' } : null }));
      return;
    }
    if (req.url === '/api/account/login' && req.method === 'POST' && req.headers.origin === 'http://127.0.0.1:19474') {
      res.writeHead(200, { 'content-type': 'application/json', 'set-cookie': 'geostyle_session=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa; Path=/; HttpOnly; SameSite=Lax' });
      res.end(JSON.stringify({ user: { id: 'user-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa' } }));
      return;
    }
    if (req.url === '/api/account/verification' && req.method === 'POST') {
      res.writeHead(202, { 'content-type': 'application/json' }); res.end(JSON.stringify({ challengeId: 'challenge-1' })); return;
    }
    if (req.url === '/api/account/verification' && req.method === 'PUT') {
      res.writeHead(200, { 'content-type': 'application/json', 'set-cookie': 'geostyle_session=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa; Path=/; HttpOnly; SameSite=Lax' });
      res.end(JSON.stringify({ user: { id: 'user-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa' } })); return;
    }
    res.writeHead(404, { 'content-type': 'application/json' }); res.end('{}');
  });
  await new Promise(resolve => account.listen(19474, '127.0.0.1', resolve));
  const { server, service } = await createGeoDHttpServer({ GEOD_MCP_TOKEN_FILE: path.join(folder, 'owner'), GEOD_MCP_OAUTH_STATE_FILE: path.join(folder, 'oauth.json'), GEOD_ACCOUNT_API_URL: 'http://127.0.0.1:19474/api/account', GEOD_MCP_PORT: '19475', GEOD_WORKSPACE: folder, GEOD_BIN: bin, GEOD_RENDER_ENABLED: '0' });
  await new Promise(resolve => server.listen(19475, '127.0.0.1', resolve));
  const base = 'http://127.0.0.1:19475';
  let client;
  try {
    const anonymous = new Client({ name: 'guest-client', version: '1.0.0' });
    await anonymous.connect(new StreamableHTTPClientTransport(new URL(`${base}/mcp`)));
    const guestCapabilities = (await anonymous.callTool({ name: 'geod_capabilities', arguments: {} })).structuredContent;
    assert.equal(guestCapabilities.account.anonymousMaxZoom, 5);
    assert.equal(guestCapabilities.account.authenticated, false);
    const lowRequest = { schemaVersion: '1.0', name: 'anonymous low zoom', bounds: [110, 30, 110.01, 30.01], imagery: { sourceId: 'nasa_gibs_blue_marble', zoom: 5 } };
    const lowPlan = (await anonymous.callTool({ name: 'geod_plan', arguments: { request: lowRequest } })).structuredContent;
    assert.equal(lowPlan.ok, true);
    const highRequest = { schemaVersion: '1.0', name: 'high zoom', bounds: [110, 30, 110.01, 30.01], imagery: { sourceId: 'nasa_gibs_blue_marble', zoom: 6 } };
    const challenged = await post(`${base}/mcp`, { jsonrpc: '2.0', id: 71, method: 'tools/call', params: { name: 'geod_fetch', arguments: { request: highRequest } } });
    assert.equal(challenged.status, 401);
    assert.match(challenged.headers.get('www-authenticate'), /oauth-protected-resource/);
    assert.equal((await post(`${base}/mcp`, { jsonrpc: '2.0', id: 72, method: 'tools/call', params: { name: 'geod_fetch', arguments: { request: highRequest } } }, false, { authorization: `Bearer ${legacyToken}` })).status, 401);
    await anonymous.close();
    const resourceDoc = await fetch(`${base}/.well-known/oauth-protected-resource/geod-mcp/mcp`).then(r => r.json());
    assert.equal(resourceDoc.resource, 'https://laogao.xyz/geod-mcp/mcp');
    const issuerDoc = await fetch(`${base}/.well-known/oauth-authorization-server/geod-mcp`).then(r => r.json());
    assert.equal(issuerDoc.issuer, 'https://laogao.xyz/geod-mcp');
    const nativeRegistration = await post(`${base}/oauth/register`, { client_name: 'Native Agent', redirect_uris: ['marvis://oauth/callback'], application_type: 'native', token_endpoint_auth_method: 'none' });
    assert.equal(nativeRegistration.status, 201);
    assert.deepEqual((await nativeRegistration.json()).redirect_uris, ['marvis://oauth/callback']);
    const unsafeRegistration = await post(`${base}/oauth/register`, { redirect_uris: ['javascript:alert(1)'] });
    assert.equal(unsafeRegistration.status, 400);
    assert.equal((await unsafeRegistration.json()).error, 'invalid_redirect_uri');
    const registration = await post(`${base}/oauth/register`, { client_name: 'OAuth test', redirect_uris: ['http://127.0.0.1:49152/callback'] });
    assert.equal(registration.status, 201);
    const { client_id: clientId } = await registration.json();
    const verifier = randomBytes(32).toString('base64url');
    const challenge = createHash('sha256').update(verifier).digest('base64url');
    const authorization = new URL(`${base}/oauth/authorize`);
    for (const [key, value] of Object.entries({ client_id: clientId, redirect_uri: 'http://127.0.0.1:49152/callback', response_type: 'code', code_challenge_method: 'S256', code_challenge: challenge, resource: resourceDoc.resource, state: 'test-state', scope: 'geod:tools' })) authorization.searchParams.set(key, value);
    const page = await fetch(authorization);
    assert.equal(page.status, 200);
    const html = await page.text();
    assert.doesNotMatch(html, /platform-api|platform_token/);
    assert.match(html, /注册密码为 8–128 个字符/);
    assert.match(html, /该邮箱已注册，请返回登录/);
    assert.doesNotMatch(html, /Unable to verify this identity/);
    new Script(html.match(/<script>([\s\S]*?)<\/script>/)[1]);
    const transaction = html.match(/const tx="([^"]+)"/)[1];
    const rejected = await post(`${base}/oauth/approve`, { transaction }, false, { origin: 'http://127.0.0.1:19475' });
    assert.equal(rejected.status, 401);
    const login = await post(`${base}/oauth/account/login`, { email: 'owner@example.com', password: 'sample-password-123' }, false, { origin: 'http://127.0.0.1:19475' });
    assert.equal(login.status, 200);
    assert.match(login.headers.get('set-cookie'), /Path=\/geod-mcp\/oauth\//);
    const verificationRequest = await post(`${base}/oauth/account/verification`, { channel: 'email', target: 'new@example.com', purpose: 'register' }, false, { origin: 'http://127.0.0.1:19475' });
    assert.equal(verificationRequest.status, 202);
    assert.equal((await verificationRequest.json()).challengeId, 'challenge-1');
    const verified = await fetch(`${base}/oauth/account/verification`, { method: 'PUT', headers: { origin: 'http://127.0.0.1:19475', 'content-type': 'application/json' }, body: JSON.stringify({ channel: 'email', target: 'new@example.com', purpose: 'register', challengeId: 'challenge-1', code: '123456', password: 'sample-password-123' }) });
    assert.equal(verified.status, 200);
    assert.match(verified.headers.get('set-cookie'), /Path=\/geod-mcp\/oauth\//);
    const approved = await post(`${base}/oauth/approve`, { transaction }, false, { origin: 'http://127.0.0.1:19475', cookie: login.headers.get('set-cookie').split(';')[0] });
    assert.equal(approved.status, 200);
    const code = new URL((await approved.json()).redirect).searchParams.get('code');
    const bad = await post(`${base}/oauth/token`, { grant_type: 'authorization_code', client_id: clientId, redirect_uri: 'http://127.0.0.1:49152/callback', code, code_verifier: 'wrong', resource: resourceDoc.resource }, true);
    assert.equal(bad.status, 400);
    const grant = await post(`${base}/oauth/token`, { grant_type: 'authorization_code', client_id: clientId, redirect_uri: 'http://127.0.0.1:49152/callback', code, code_verifier: verifier, resource: resourceDoc.resource }, true);
    assert.equal(grant.status, 200);
    const token = (await grant.json()).access_token;
    assert.equal((await fetch(`${base}/oauth/session`, { headers: { authorization: `Bearer ${token}` } })).status, 200);
    assert.equal((await post(`${base}/oauth/token`, { grant_type: 'authorization_code', client_id: clientId, redirect_uri: 'http://127.0.0.1:49152/callback', code, code_verifier: verifier, resource: resourceDoc.resource }, true)).status, 400);
    client = new Client({ name: 'oauth-client', version: '1.0.0' });
    await client.connect(new StreamableHTTPClientTransport(new URL(`${base}/mcp`), { requestInit: { headers: { Authorization: `Bearer ${token}` } } }));
    const result = (await client.callTool({ name: 'geod_capabilities', arguments: {} })).structuredContent;
    assert.equal(result.cli.available, true);
    assert.match(result.workspace, /users[\\/]user-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa/);
    const blocked = (await client.callTool({ name: 'geod_plan', arguments: { request: { schemaVersion: '1.0', name: 'blocked', bounds: [110, 30, 111, 31], vector: { url: 'http://127.0.0.1:19474/secret' } } } })).structuredContent;
    assert.equal(blocked.error.code, 'SOURCE_NOT_ALLOWED');
  } finally {
    await client?.close();
    await new Promise(resolve => server.close(resolve));
    await service.close();
    await new Promise(resolve => account.close(resolve));
    await rm(folder, { recursive: true, force: true });
  }
});
