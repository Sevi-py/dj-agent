// UI-only preferences (not engine state). Persisted per browser.

import { create } from 'zustand'
import { persist } from 'zustand/middleware'
import type { DeckId } from './protocol'

export const ZOOM_LEVELS = [24, 40, 64, 96, 140, 200, 300] as const
export const TEMPO_RANGES = [8, 16, 50] as const
export type AgentView = 'chat' | 'mix'
export type TempoRange = (typeof TEMPO_RANGES)[number]

interface UiStore {
  zoomIndex: number
  agentPanelOpen: boolean
  agentView: AgentView
  /** Set by the chat shortcut; the composer takes focus and clears it. */
  composerFocus: boolean
  tempoRange: Record<DeckId, TempoRange>
  shortcutsOpen: boolean
  setZoomIndex: (i: number) => void
  zoomBy: (delta: number) => void
  toggleAgentPanel: () => void
  setAgentView: (view: AgentView) => void
  openChat: () => void
  clearComposerFocus: () => void
  setTempoRange: (deck: DeckId, r: TempoRange) => void
  setShortcutsOpen: (open: boolean) => void
}

export const useUi = create<UiStore>()(
  persist(
    (set) => ({
      zoomIndex: 3,
      agentPanelOpen: true,
      agentView: 'chat',
      composerFocus: false,
      tempoRange: { a: 8, b: 8 },
      shortcutsOpen: false,
      setZoomIndex: (i) => set({ zoomIndex: Math.max(0, Math.min(ZOOM_LEVELS.length - 1, i)) }),
      zoomBy: (d) =>
        set((s) => ({ zoomIndex: Math.max(0, Math.min(ZOOM_LEVELS.length - 1, s.zoomIndex + d)) })),
      toggleAgentPanel: () => set((s) => ({ agentPanelOpen: !s.agentPanelOpen })),
      setAgentView: (view) => set({ agentView: view }),
      openChat: () => set({ agentPanelOpen: true, agentView: 'chat', composerFocus: true }),
      clearComposerFocus: () => set({ composerFocus: false }),
      setTempoRange: (deck, r) => set((s) => ({ tempoRange: { ...s.tempoRange, [deck]: r } })),
      setShortcutsOpen: (open) => set({ shortcutsOpen: open }),
    }),
    {
      name: 'dj-agent-ui',
      version: 1,
      // v0 remembered a panel that was closed by default on most screens. Show the chat once.
      migrate: (old) => ({ ...(old as Partial<UiStore>), agentPanelOpen: true }) as UiStore,
      partialize: (s) => ({ zoomIndex: s.zoomIndex, agentPanelOpen: s.agentPanelOpen, tempoRange: s.tempoRange }),
    },
  ),
)
