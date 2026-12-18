import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Kbd } from '@/components/ui/kbd'
import { SHORTCUTS } from '@/hooks/use-keyboard-shortcuts'
import { useUi } from '@/lib/ui-store'

export function ShortcutsDialog() {
  const open = useUi((s) => s.shortcutsOpen)
  const setOpen = useUi((s) => s.setShortcutsOpen)
  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogContent>
        <DialogTitle className="text-base font-semibold">Keyboard shortcuts</DialogTitle>
        <DialogDescription className="mb-4 text-xs text-muted">
          Knobs and faders: drag, scroll or arrow keys; hold Shift for fine control, double-click to reset.
        </DialogDescription>
        <div className="grid gap-5 sm:grid-cols-2">
          {SHORTCUTS.map((g) => (
            <div key={g.group}>
              <div className="label mb-1.5">{g.group}</div>
              <ul className="space-y-1.5">
                {g.items.map((i) => (
                  <li key={i.label} className="flex items-center justify-between gap-3 text-xs">
                    <span className="text-fg/85">{i.label}</span>
                    <span className="flex shrink-0 gap-1">
                      {i.keys.map((k) => (
                        <Kbd key={k}>{k}</Kbd>
                      ))}
                    </span>
                  </li>
                ))}
              </ul>
            </div>
          ))}
        </div>
      </DialogContent>
    </Dialog>
  )
}
