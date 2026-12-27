import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import vm from 'node:vm'

const source = readFileSync(new URL('../public/startup-boot.js', import.meta.url), 'utf8')
function open({ native = true, reduced = false } = {}) {
  const calls = [], frames = [], timers = [], attrs = new Set()
  const root = {}
  let observer, now = 0
  const boot = {
    isConnected: true,
    setAttribute(k) { attrs.add(k) },
    removeAttribute(k) { attrs.delete(k) },
    remove() { this.isConnected = false },
  }
  const window = {
    __GEOD_DESKTOP_INTRO__: native,
    __TAURI_INTERNALS__: { invoke: async name => { calls.push(name) } },
  }
  vm.runInNewContext(source, {
    window, performance: { now: () => now },
    document: {
      documentElement: { classList: { toggle() {} } },
      getElementById: id => id === 'root' ? root : boot,
    },
    localStorage: { getItem: () => 'light' },
    MutationObserver: class {
      constructor(fn) { observer = fn }
      observe() {}
      disconnect() { observer = null }
    },
    matchMedia: () => ({ matches: reduced }),
    requestAnimationFrame: fn => frames.push(fn),
    setTimeout: (fn, ms) => timers.push({ fn, ms }),
  })
  return {
    calls, boot, attrs,
    ready(t) { now = t; root.firstElementChild = {}; observer?.() },
    frame() { for (const fn of frames.splice(0)) fn() },
    tick(ms) {
      const i = timers.findIndex(timer => timer.ms === ms)
      assert.notEqual(i, -1)
      timers.splice(i, 1)[0].fn()
    },
  }
}

test('Windows reveals content once even if the hidden view suspends animation frames', () => {
  for (const hidden of [false, true]) {
    const view = open()
    assert.ok(view.attrs.has('data-native-intro'))
    assert.deepEqual(view.calls, [])
    view.ready(225)
    assert.equal(view.boot.isConnected, false)
    if (hidden) view.tick(80)
    else { view.frame(); view.frame() }
    assert.deepEqual(view.calls, ['desktop_boot_ready'])
    if (!hidden) view.tick(80)
    view.frame(); view.frame()
    assert.equal(view.calls.length, 1)
  }
})

test('web hold overlaps loading and never delays reduced motion', () => {
  for (const [reduced, elapsed, remaining] of [[true, 50, 0], [false, 400, 1250], [false, 3200, 0]]) {
    const view = open({ native: false, reduced })
    view.ready(elapsed)
    assert.ok(view.attrs.has('data-hold'))
    view.tick(remaining)
    assert.ok(!view.attrs.has('data-hold'))
    view.tick(reduced ? 0 : 140)
    assert.equal(view.boot.isConnected, false)
    assert.deepEqual(view.calls, [])
  }
})
