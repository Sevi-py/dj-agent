// One cursor for both channels. Network packets and audio callbacks can have
// different lengths, and the laptop's output clock can drift from the server.
export class StereoBuffer {
  private pcm = new Int16Array(0)
  private rate = 0
  private read = 0
  private written = 0
  private playing = false
  private gain = 0
  private target = 0.36
  private correction = 0

  push(packet: ArrayBuffer) {
    if (packet.byteLength < 8 || packet.byteLength % 4) return
    const rate = new DataView(packet).getUint32(0, true)
    if (rate < 8000 || rate > 384000) return
    if (rate !== this.rate) {
      this.rate = rate
      this.pcm = new Int16Array(rate * 2 * 8)
      this.written = this.read = this.gain = this.correction = 0
      this.playing = false
    }
    const input = new Int16Array(packet, 4)
    const offset = (this.written * 2) % this.pcm.length
    const split = Math.min(input.length, this.pcm.length - offset)
    this.pcm.set(input.subarray(0, split), offset)
    if (split < input.length) this.pcm.set(input.subarray(split, split + this.pcm.length), 0)
    this.written += input.length / 2
    // A sleeping tab can receive seconds of old packets at once.
    if (this.written - this.read > this.pcm.length / 2) {
      this.read = this.written - Math.ceil(rate * this.target)
      this.gain = 0
    }
  }

  render(left: Float32Array, right: Float32Array, outputRate: number) {
    left.fill(0)
    right.fill(0)
    if (!this.rate) return
    const queued = (this.written - this.read) / this.rate
    if (!this.playing && queued < this.target) return
    this.playing = true
    // Smooth out packet cadence. Only correct sustained clock differences.
    const delta = queued - this.target
    const adjustment = Math.abs(delta) < 0.05 ? 0 : Math.max(-0.003, Math.min(0.003, delta * 0.025))
    this.correction += (adjustment - this.correction) * left.length / outputRate
    const step = this.rate / outputRate * (1 + this.correction)
    const fade = 1 / (0.004 * outputRate)
    for (let i = 0; i < left.length; i++) {
      const index = Math.floor(this.read)
      if (index + 1 >= this.written) {
        this.playing = false
        this.gain = 0
        this.target = Math.min(1.5, this.target + 0.18)
        break
      }
      const a = (index * 2) % this.pcm.length
      const b = (a + 2) % this.pcm.length
      const fraction = this.read - index
      this.gain = Math.min(1, this.gain + fade, (this.written - this.read - 1) * fade / step)
      const scale = this.gain / 32768
      left[i] = (this.pcm[a] + (this.pcm[b] - this.pcm[a]) * fraction) * scale
      right[i] = (this.pcm[a + 1] + (this.pcm[b + 1] - this.pcm[a + 1]) * fraction) * scale
      this.read += step
    }
  }
}
