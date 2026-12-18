import { PhoneCall } from 'lucide-react'
import { QRCodeSVG } from 'qrcode.react'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogTitle, DialogTrigger } from '@/components/ui/dialog'
import { useAgent } from '@/lib/agent'

/** A QR code big enough for a projector. Guests scan it to call the DJ from their phone. */
export function CallDialog() {
  const url = useAgent((s) => (s.live ? s.agent?.call_url : null) ?? null)
  return (
    <Dialog>
      <DialogTrigger asChild>
        <Button size="sm" variant="outline" className={url ? 'border-ok/50 text-ok hover:text-ok' : undefined}>
          <PhoneCall className="size-3.5" /> Requests
        </Button>
      </DialogTrigger>
      <DialogContent className="flex w-[min(92vw,80vh)] flex-col items-center gap-5 text-center">
        <div>
          <DialogTitle className="text-3xl font-bold tracking-tight text-fg">Call the DJ</DialogTitle>
          <DialogDescription className="mt-1 text-base text-muted">
            {url ? 'Scan, tap once and ask for your song out loud.' : 'The phone line is closed.'}
          </DialogDescription>
        </div>
        {url ? (
          <>
            <div className="w-full max-w-[60vh] rounded-2xl bg-white p-5">
              <QRCodeSVG value={url} marginSize={2} title="QR code to call the DJ" className="h-auto w-full" />
            </div>
            <a href={url} target="_blank" rel="noreferrer" className="text-sm break-all text-muted underline hover:text-fg">{url}</a>
          </>
        ) : (
          <p className="text-sm text-muted">
            Start it next to the engine with <code className="rounded bg-raised px-1.5 py-0.5 font-mono text-xs text-fg">uv run calls/line.py</code>
          </p>
        )}
      </DialogContent>
    </Dialog>
  )
}
