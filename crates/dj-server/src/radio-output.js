// A bounded stereo jitter buffer. The output clock never speeds up to drain a burst.
class RadioOutput extends AudioWorkletProcessor {
  constructor() {
    super();
    this.rate = 0;
    this.target = 0.65;
    this.port.onmessage = ({ data: stream }) => {
      this.stream = stream;
      stream.onmessage = ({ data }) => this.push(data);
    };
  }
  push({ left, right, rate }) {
    if (rate !== this.rate) {
      this.rate = rate;
      this.left = new Float32Array(rate * 3);
      this.right = new Float32Array(rate * 3);
      this.read = this.written = this.gain = 0;
      this.playing = false;
    }
    const size = this.left.length;
    for (let i = 0; i < left.length; i++) {
      const n = this.written++ % size;
      this.left[n] = left[i];
      this.right[n] = right[i];
    }
    if (this.written - this.read > this.rate * (this.target + 0.65)) {
      this.read = this.written - Math.ceil(this.rate * this.target);
      this.gain = 0;
    }
  }
  process(_, outputs) {
    if (
      !this.rate ||
      (!this.playing && this.written - this.read < this.target * this.rate)
    )
      return true;
    this.playing = true;
    const [l, r] = outputs[0],
      step = this.rate / sampleRate,
      fade = 1 / (sampleRate * 0.006);
    for (let i = 0; i < l.length; i++) {
      const n = Math.floor(this.read);
      if (n + 1 >= this.written) {
        this.playing = false;
        this.gain = 0;
        this.target = Math.min(1.5, this.target + 0.25);
        this.stream.postMessage("underrun");
        break;
      }
      const a = n % this.left.length,
        b = (a + 1) % this.left.length,
        f = this.read - n;
      this.gain = Math.min(
        1,
        this.gain + fade,
        ((this.written - this.read - 1) * fade) / step,
      );
      l[i] = (this.left[a] * (1 - f) + this.left[b] * f) * this.gain;
      r[i] = (this.right[a] * (1 - f) + this.right[b] * f) * this.gain;
      this.read += step;
    }
    return true;
  }
}
registerProcessor("radio-output", RadioOutput);
