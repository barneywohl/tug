import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from 'node:vm'

const template = readFileSync(new URL('../../../vendor/tauri-2.11.6/src/path/init.js', import.meta.url), 'utf8')

function runPathInit(window, sep, delimiter) {
  const script = template
    .replace('__TEMPLATE_sep__', JSON.stringify(sep))
    .replace('__TEMPLATE_delimiter__', JSON.stringify(delimiter))
  runInNewContext(`(() => { ${script}\n })()`, { window })
}

test('subframes without a Tauri plugin namespace can load', () => {
  for (const window of [{}, { __TAURI_INTERNALS__: {} }]) {
    const before = structuredClone(window)
    runPathInit(window, '\\', ';')
    assert.deepEqual(window, before)
  }
})

test('the Tauri bridge keeps the original path properties', () => {
  for (const [sep, delimiter] of [['\\', ';'], ['/', ':']]) {
    const plugins = {}
    runPathInit({ __TAURI_INTERNALS__: { plugins } }, sep, delimiter)
    const path = Object.getOwnPropertyDescriptor(plugins, 'path')
    assert.deepEqual({ ...path, value: { ...path.value } }, {
      value: { sep, delimiter },
      writable: false,
      enumerable: false,
      configurable: false,
    })
  }
})
