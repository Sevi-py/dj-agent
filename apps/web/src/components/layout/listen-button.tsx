import { Headphones } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import { Button } from '@/components/ui/button'
import monitorUrl from '@/lib/monitor-worklet?worker&url'
import { StereoBuffer } from '@/lib/stereo-buffer'
import { wsUrl } from '@/lib/config'

export function ListenButton() {
  const stop = useRef<(() => void) | null>(null)
  const [status, setStatus] = useState<'idle' | 'starting' | 'live' | 'failed'>('idle')
  useEffect(() => () => stop.current?.(), [])

  function toggle() {
    if (stop.current) {
      stop.current()
      setStatus('idle')
      return
    }

    setStatus('starting')
    try {
      const context = new AudioContext({ latencyHint: 'interactive' })
      let socket: WebSocket | undefined
      let active = true
      let output: AudioNode | undefined
      stop.current = () => {
        active = false
        stop.current = null
        socket?.close()
        output?.disconnect()
        void context.close()
      }
      const fail = (error: unknown) => {
        if (!active) return
        console.warn('Audio playback interrupted', error)
        stop.current?.()
        setStatus('failed')
      }
      void context.resume().then(async () => {
        if (!active) return
        let send: ((packet: ArrayBuffer) => void) | undefined
        if (context.audioWorklet) {
          try {
            await context.audioWorklet.addModule(monitorUrl)
            if (!active) return
            const node = new AudioWorkletNode(context, 'stereo-monitor', {
              numberOfInputs: 0, numberOfOutputs: 1, outputChannelCount: [2],
            })
            node.onprocessorerror = fail
            output = node
            send = packet => node.port.postMessage(packet, [packet])
          } catch (error) {
            console.warn('Using compatibility playback', error)
          }
        }
        if (!active) return
        // Plain HTTP over a LAN may not provide AudioWorklet.
        if (!output) {
          const queue = new StereoBuffer()
          const node = context.createScriptProcessor(2048, 0, 2)
          node.onaudioprocess = ({ outputBuffer: buffer }) =>
            queue.render(buffer.getChannelData(0), buffer.getChannelData(1), context.sampleRate)
          output = node
          send = packet => queue.push(packet)
        }
        output.connect(context.destination)
        socket = new WebSocket(wsUrl().replace(/\/ws$/, '/audio'))
        socket.binaryType = 'arraybuffer'
        socket.onclose = fail
        let started = false
        socket.onmessage = ({ data }: MessageEvent<ArrayBuffer>) => {
          if (!active || context.state !== 'running') return
          send?.(data)
          if (!started) {
            started = true
            setStatus('live')
          }
        }
      }).catch(fail)
    } catch (error) {
      console.warn('Audio playback unavailable', error)
      setStatus('failed')
    }
  }

  return (
    <Button size="sm" variant="outline" aria-pressed={status === 'live'} onClick={toggle}
      className={status === 'live' ? 'border-master/50 text-master' : ''}>
      <Headphones className="size-4" />
      {{ idle: 'Listen here', starting: 'Connecting…', live: 'Mute here', failed: 'Retry audio' }[status]}
    </Button>
  )
}
