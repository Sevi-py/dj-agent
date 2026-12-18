import { StereoBuffer } from './stereo-buffer'

declare const sampleRate: number
declare class AudioWorkletProcessor { readonly port: MessagePort }
declare function registerProcessor(name: string, processor: typeof AudioWorkletProcessor): void

class Monitor extends AudioWorkletProcessor {
  private queue = new StereoBuffer()

  constructor() {
    super()
    this.port.onmessage = ({ data: stream }: MessageEvent<MessagePort>) => {
      stream.onmessage = ({ data }) => this.queue.push(data)
    }
  }

  process(_inputs: Float32Array[][], outputs: Float32Array[][]) {
    this.queue.render(outputs[0][0], outputs[0][1], sampleRate)
    return true
  }
}

registerProcessor('stereo-monitor', Monitor)
