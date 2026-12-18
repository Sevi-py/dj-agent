import { AgentPanel } from '@/components/agent/agent-panel'
import { DeckPanel } from '@/components/deck/deck-panel'
import { LibraryBrowser } from '@/components/library/library-browser'
import { MixerPanel } from '@/components/mixer/mixer-panel'
import { WaveformStack } from '@/components/waveform/waveform-stack'
import { useKeyboardShortcuts } from '@/hooks/use-keyboard-shortcuts'
import { useUi } from '@/lib/ui-store'
import { cn } from '@/lib/utils'
import { ShortcutsDialog } from './shortcuts-dialog'
import { TopBar } from './top-bar'

export function AppShell() {
  useKeyboardShortcuts()
  const agentOpen = useUi((s) => s.agentPanelOpen)
  return (
    <div className="flex h-full flex-col overflow-hidden">
      <TopBar />
      <div className="relative flex min-h-0 flex-1">
        {/* The decks keep a usable width and scroll sideways. On phones the open panel covers them. */}
        <main
          className={cn(
            'scrollbar-thin flex min-w-0 flex-1 flex-col gap-2 overflow-auto p-2 *:min-w-[1000px]',
            agentOpen && 'max-md:invisible',
          )}
        >
          <div className="shrink-0">
            <WaveformStack />
          </div>
          <div className="grid shrink-0 grid-cols-[minmax(0,1fr)_316px_minmax(0,1fr)] gap-2">
            <DeckPanel deck="a" />
            <MixerPanel />
            <DeckPanel deck="b" />
          </div>
          <LibraryBrowser className="min-h-[190px] flex-1" />
        </main>
        <AgentPanel />
      </div>
      <ShortcutsDialog />
    </div>
  )
}
