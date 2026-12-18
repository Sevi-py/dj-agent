import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'

const source = (name) =>
  readFileSync(new URL('../../../crates/dj-server/src/radio-' + name + '.js', import.meta.url), 'utf8')

test('a late burst keeps the live edge bounded and plays at normal speed', () => {
  let Output
  runInNewContext(source('output'), {
    sampleRate: 48000,
    AudioWorkletProcessor: class {
      port = {}
    },
    registerProcessor(_, cls) {
      Output = cls
    },
  })
  const output = new Output()
  let underruns = 0
  output.port.onmessage({
    data: {
      postMessage() {
        underruns++
      },
    },
  })
  const send = (count) => {
    for (let n = 0; n < count; n++)
      output.push({ left: new Float32Array(960).fill(0.5), right: new Float32Array(960).fill(-0.5), rate: 48000 })
  }
  const block = [new Float32Array(128), new Float32Array(128)]
  const render = () => output.process([], [block])
  send(40)
  for (let n = 0; n < 150; n++) render()
  assert.equal(underruns, 0)
  send(300)
  assert.ok(output.written - output.read < 48000 * 1.31)
  const before = output.read
  for (let n = 0; n < 100; n++) render()
  assert.equal(output.read - before, 12800)
  assert.equal(block[0][127], 0.5)
  assert.equal(block[1][127], -0.5)
  for (let n = 0; n < 600; n++) render()
  assert.equal(underruns, 1)
  send(50)
  render()
  assert.equal(output.playing, true)
})

test('slow delivery reduces bitrate and a stable connection recovers quality', async () => {
  let time = 0,
    socket,
    tick
  const sent = [],
    self = { postMessage() {} },
    port = {}
  class Socket {
    static OPEN = 1
    readyState = 1
    constructor() {
      socket = this
    }
    send(value) {
      sent.push(value)
    }
  }
  class Decoder {
    static async isConfigSupported() {
      return { supported: true }
    }
    configure() {
      this.state = 'configured'
    }
    decode() {}
  }
  runInNewContext(source('worker'), {
    self,
    performance: { now: () => time },
    navigator: {},
    WebSocket: Socket,
    AudioDecoder: Decoder,
    EncodedAudioChunk: class {},
    setInterval(fn) {
      tick = fn
    },
  })
  await self.onmessage({ data: { port, url: 'ws://test' } })
  socket.onopen()
  const packet = () => socket.onmessage({ data: new ArrayBuffer(16) })
  packet()
  time = 350
  packet()
  for (let n = 0; n < 1600; n++) {
    time += 20
    packet()
  }
  tick()
  assert.deepEqual(sent, ['96', '64', '96'])
})
