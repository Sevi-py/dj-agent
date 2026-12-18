import { expect, test } from 'bun:test'
import { StereoBuffer } from '../src/lib/stereo-buffer'

function packet(frames: number) {
  const data = new ArrayBuffer(4 + frames * 4)
  new DataView(data).setUint32(0, 48000, true)
  const pcm = new Int16Array(data, 4)
  for (let i = 0; i < frames; i++) {
    pcm[2 * i] = 16384
    pcm[2 * i + 1] = -8192
  }
  return data
}

for (const [rate, block] of [[44100, 128], [48000, 128], [44100, 2048]]) {
  test(`stereo stays continuous through delayed bursts at ${rate} Hz, ${block} frames`, () => {
    const queue = new StereoBuffer()
    const l = new Float32Array(block)
    const r = new Float32Array(block)
    let sent = 0
    let errors = 0
    for (let i = 0; i < rate * 30; i += block) {
      // Hold up to three packets, then deliver them together in order.
      const now = i / rate
      if (now % 1 > 0.09 || now < 0.5) {
        while (sent + 1536 <= now * 48000) {
          queue.push(packet(1536))
          sent += 1536
        }
      }
      queue.render(l, r, rate)
      if (now > 0.48) {
        for (let j = 0; j < block; j++) {
          if (l[j] !== 0.5 || r[j] !== -0.25) errors++
        }
      }
    }
    expect(errors).toBe(0)
  })
}

test('restarts together after an underrun and fades back in', () => {
  const queue = new StereoBuffer()
  const l = new Float32Array(1024)
  const r = new Float32Array(1024)
  queue.push(packet(18000))
  for (let i = 0; i < 20; i++) queue.render(l, r, 48000)
  expect(l[0]).toBe(0)
  queue.push(packet(27000))
  queue.render(l, r, 48000)
  expect(l[0]).toBeLessThan(0.01)
  expect(l[1023]).toBe(0.5)
  expect(r[1023]).toBe(-0.25)
})

test('a late one-second burst preserves every beat in order', () => {
  const queue = new StereoBuffer()
  const l = new Float32Array(960)
  const r = new Float32Array(960)
  const enqueue = (beat: number) => {
    const data = packet(960)
    new Int16Array(data, 4).fill(beat * 256)
    queue.push(data)
  }
  for (let i = 1; i <= 20; i++) enqueue(i)
  for (let i = 0; i < 30; i++) queue.render(l, r, 48000)
  for (let i = 21; i <= 70; i++) enqueue(i)
  for (let i = 21; i <= 70; i++) {
    queue.render(l, r, 48000)
    expect(l[480]).toBe(i / 128)
    expect(r[480]).toBe(l[480])
  }
})
