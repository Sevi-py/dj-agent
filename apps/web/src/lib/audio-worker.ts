// Receive and decode independently of waveform drawing and UI updates.
const config = { codec: 'opus', numberOfChannels: 2, sampleRate: 48000 }

self.onmessage = async ({ data }: MessageEvent<{ url: string; port: MessagePort }>) => {
  const { url, port } = data
  let started = false
  function deliver(packet: ArrayBuffer) {
    port.postMessage(packet, [packet])
    if (!started) {
      started = true
      self.postMessage('live')
    }
  }

  function connect(compressed: boolean) {
    const socket = new WebSocket(compressed ? url + '/opus' : url)
    socket.binaryType = 'arraybuffer'
    let decoder: AudioDecoder | undefined
    let timestamp = 0
    socket.onclose = () => {
      if (decoder?.state === 'configured') decoder.close()
      if (compressed && !started) connect(false)
      else self.postMessage('closed')
    }
    if (compressed) {
      try {
        decoder = new AudioDecoder({
          output(frame) {
            try {
              const packet = new ArrayBuffer(4 + frame.numberOfFrames * 4)
              new DataView(packet).setUint32(0, frame.sampleRate, true)
              // Planar float conversion also works on decoders without s16 output.
              const pcm = new Int16Array(packet, 4)
              const plane = new Float32Array(frame.numberOfFrames)
              for (let channel = 0; channel < 2; channel++) {
                frame.copyTo(plane, { planeIndex: channel, format: 'f32-planar' })
                for (let i = 0; i < plane.length; i++) {
                  pcm[2 * i + channel] = Math.max(-32768, Math.min(32767, plane[i] * 32768))
                }
              }
              deliver(packet)
            } catch (error) {
              console.warn('Audio conversion failed', error)
              socket.close()
            } finally {
              frame.close()
            }
          },
          error(error) {
            console.warn('Audio decoding failed', error)
            socket.close()
          },
        })
        decoder.configure(config)
      } catch {
        socket.close()
        return
      }
    }
    socket.onmessage = ({ data }: MessageEvent<ArrayBuffer>) => {
      if (!decoder) return deliver(data)
      if (decoder.state !== 'configured') return
      decoder.decode(new EncodedAudioChunk({ type: 'key', timestamp, data }))
      timestamp += 20000
    }
  }

  const supported = typeof AudioDecoder !== 'undefined' &&
    await AudioDecoder.isConfigSupported(config).then(result => result.supported).catch(() => false)
  connect(!!supported)
}
