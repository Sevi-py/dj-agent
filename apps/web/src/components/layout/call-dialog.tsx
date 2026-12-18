import { apiUrl } from '@/lib/config'
import { PhoneCall } from 'lucide-react'
import { QRCodeSVG } from 'qrcode.react'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogTitle, DialogTrigger } from '@/components/ui/dialog'
import { useAgent } from '@/lib/agent'

/** A QR code big enough for a projector. Guests scan it to call the DJ from their phone. */
export function CallDialog() {
  const url = useAgent(
    (s) => (s.live ? s.agent?.call_url : null) ?? new URL(apiUrl('/radio'), window.location.href).href,
  )
  return (
    <Dialog>
      <DialogTrigger asChild>
        <Button size="sm" variant="outline" className="border-ok/50 text-ok hover:text-ok">
          <PhoneCall className="size-3.5" /> Requests
        </Button>
      </DialogTrigger>
      <DialogContent className="flex w-[min(92vw,80vh)] flex-col items-center gap-5 text-center">
        <div>
          <DialogTitle className="text-3xl font-bold tracking-tight text-fg">Relay Radio</DialogTitle>
          <DialogDescription className="mt-1 text-base text-muted">
            Scan to tune in and request a song, transition or mashup.
          </DialogDescription>
        </div>

        <div className="w-full max-w-[60vh] rounded-2xl bg-white p-5">
          <QRCodeSVG value={url} marginSize={2} title="QR code for Relay Radio" className="h-auto w-full" />
        </div>
        <a href={url} target="_blank" rel="noreferrer" className="text-sm break-all text-muted underline hover:text-fg">
          {url}
        </a>
      </DialogContent>
    </Dialog>
  )
}
