// Receive and decode away from layout and chat updates. The output worklet
// reports starvation directly, even when the page is in the background.
self.onmessage = async ({ data: { port, url } }) => {
  const config = { codec: "opus", numberOfChannels: 2, sampleRate: 48000 };
  const rates = [32, 48, 64, 96, 128, 160];
  const net = navigator.connection;
  let quality =
    net?.saveData || /2g/.test(net?.effectiveType)
      ? 1
      : net?.effectiveType === "3g"
        ? 2
        : 3;
  let compressed =
    typeof AudioDecoder !== "undefined" &&
    (await AudioDecoder.isConfigSupported(config)
      .then((v) => v.supported)
      .catch(() => false));
  let retry = 500,
    active,
    lastChange = -Infinity,
    stableSince = performance.now();
  function adjust(delta) {
    const now = performance.now();
    if (delta < 0) stableSince = now;
    if (
      !compressed ||
      now - lastChange < 3000 ||
      active?.readyState !== WebSocket.OPEN
    )
      return;
    const target = Math.max(
      0,
      Math.min(net?.saveData ? 2 : rates.length - 1, quality + delta),
    );
    if (quality === target) return;
    quality = target;
    active.send(String(rates[quality]));
    lastChange = stableSince = now;
  }
  port.onmessage = () => adjust(-1);
  function connect() {
    const ws = (active = new WebSocket(url + (compressed ? "/opus" : "")));
    ws.binaryType = "arraybuffer";
    let decoder,
      timestamp = 0,
      received = false,
      lastPacket = performance.now(),
      media = 0,
      baseline;
    const timer = setInterval(() => {
      const now = performance.now();
      if (now - lastPacket > 4500) reconnect();
      else if (now - stableSince > 30000) adjust(1);
    }, 1000);
    function reconnect(fallback = false) {
      if (active !== ws) return;
      clearInterval(timer);
      if (decoder?.state === "configured") decoder.close();
      active = null;
      ws.close();
      if (fallback) compressed = false;
      else quality = Math.max(0, quality - 1);
      self.postMessage("reconnecting");
      setTimeout(connect, fallback ? 0 : retry);
      retry = Math.min(8000, retry * 2);
    }
    function deliver(left, right, rate) {
      if (active !== ws) return;
      if (!received) {
        received = true;
        retry = 500;
        stableSince = performance.now();
        self.postMessage("live");
      }
      port.postMessage({ left, right, rate }, [left.buffer, right.buffer]);
    }
    ws.onopen = () => {
      if (!compressed || ws !== active) return;
      ws.send(String(rates[quality]));
      try {
        decoder = new AudioDecoder({
          output(frame) {
            try {
              const left = new Float32Array(frame.numberOfFrames),
                right = new Float32Array(frame.numberOfFrames);
              frame.copyTo(left, { planeIndex: 0, format: "f32-planar" });
              frame.copyTo(right, { planeIndex: 1, format: "f32-planar" });
              deliver(left, right, frame.sampleRate);
            } catch {
              reconnect(true);
            } finally {
              frame.close();
            }
          },
          error: () => reconnect(true),
        });
        decoder.configure(config);
      } catch {
        reconnect(true);
      }
    };
    ws.onclose = () => reconnect(compressed && !received && !decoder && ws.readyState === WebSocket.CLOSED);
    ws.onmessage = ({ data }) => {
      if (active !== ws) return;
      const now = performance.now();
      const rate = compressed ? 48000 : new DataView(data).getUint32(0, true);
      media += compressed ? 20 : ((data.byteLength - 4) * 250) / rate;
      // Compare delivered audio duration with wall time. Discard a backed-up
      // TCP connection instead of decoding several stale seconds on recovery.
      const delay = now - media;
      baseline = Math.min(baseline ?? delay, delay);
      if (delay - baseline > 1800) {
        reconnect();
        return;
      }
      if (now - lastPacket > 250 || delay - baseline > 400) {
        adjust(-1);

      }
      lastPacket = now;
      if (compressed) {
        if (decoder.state !== "configured" || decoder.decodeQueueSize > 50) {
          reconnect();
          return;
        }
        decoder.decode(new EncodedAudioChunk({ type: "key", timestamp, data }));
        timestamp += 20000;
      } else {
        const samples = new Int16Array(data, 4),
          left = new Float32Array(samples.length / 2),
          right = new Float32Array(left.length);
        for (let i = 0; i < left.length; i++) {
          left[i] = samples[2 * i] / 32768;
          right[i] = samples[2 * i + 1] / 32768;
        }
        deliver(left, right, rate);
      }
    };
  }
  connect();
};
