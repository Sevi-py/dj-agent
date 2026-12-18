import { useEffect } from 'react'
import { sendCommand, sendJog } from '@/lib/commands'
import type { Command, DeckId } from '@/lib/protocol'
import { engineStore, getDeck } from '@/lib/store'
import { useUi } from '@/lib/ui-store'

export interface ShortcutDef {
  keys: string[]
  label: string
}

export const SHORTCUTS: { group: string; items: ShortcutDef[] }[] = [
  {
    group: 'Transport',
    items: [
      { keys: ['Q'], label: 'Play / pause deck A' },
      { keys: ['P'], label: 'Play / pause deck B' },
      { keys: ['W'], label: 'Cue deck A' },
      { keys: ['O'], label: 'Cue deck B' },
      { keys: ['E'], label: 'Sync deck A' },
      { keys: ['I'], label: 'Sync deck B' },
    ],
  },
  {
    group: 'Hot cues',
    items: [
      { keys: ['1', '2', '3', '4'], label: 'Hot cues 1–4 deck A (Shift: clear)' },
      { keys: ['7', '8', '9', '0'], label: 'Hot cues 1–4 deck B (Shift: clear)' },
    ],
  },
  {
    group: 'Nudge & mix',
    items: [
      { keys: ['←', '→'], label: 'Nudge deck A (Shift: deck B)' },
      { keys: ['↑', '↓'], label: 'Beat jump deck A ±4 (Shift: deck B)' },
      { keys: ['Z'], label: 'Crossfader to A' },
      { keys: ['X'], label: 'Crossfader center' },
      { keys: ['C'], label: 'Crossfader to B' },
    ],
  },
  {
    group: 'View',
    items: [
      { keys: ['T'], label: 'Talk to the AI DJ (Esc: back to the decks)' },
      { keys: ['+', '−'], label: 'Zoom waveforms' },
      { keys: ['?'], label: 'Show this help' },
    ],
  },
]

const NUDGE_S = 0.02

function isTyping(t: EventTarget | null): boolean {
  if (!(t instanceof HTMLElement)) return false
  return t.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(t.tagName)
}

export function useKeyboardShortcuts(): void {
  useEffect(() => {
    const send = (command: Command) => void sendCommand(command, { source: 'keyboard' })
    const hotCue = (deck: DeckId, slot: number, clear: boolean) => {
      const d = getDeck(engineStore.getState().state, deck)
      const set = d?.hot_cues[slot] !== null && d?.hot_cues[slot] !== undefined
      if (clear) {
        if (set) send({ type: 'clear_hot_cue', deck, slot })
      } else send(set ? { type: 'trigger_hot_cue', deck, slot } : { type: 'set_hot_cue', deck, slot })
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.ctrlKey || e.metaKey || e.altKey || isTyping(e.target)) return
      const ui = useUi.getState()
      // Digits: use `code` so Shift+digit still works on every layout.
      const digit = /^Digit([0-9])$/.exec(e.code)?.[1]
      if (digit) {
        const n = Number(digit)
        if (n >= 1 && n <= 4) hotCue('a', n - 1, e.shiftKey)
        else if (n >= 7 || n === 0) hotCue('b', n === 0 ? 3 : n - 7, e.shiftKey)
        else return
        e.preventDefault()
        return
      }
      const deck: DeckId = e.shiftKey ? 'b' : 'a'
      switch (e.key) {
        case '?':
          ui.setShortcutsOpen(!ui.shortcutsOpen)
          break
        case '+':
        case '=':
          ui.zoomBy(1)
          break
        case '-':
        case '_':
          ui.zoomBy(-1)
          break
        case 'ArrowLeft':
          sendJog(deck, -NUDGE_S)
          break
        case 'ArrowRight':
          sendJog(deck, NUDGE_S)
          break
        case 'ArrowUp':
          if (!e.repeat) send({ type: 'beat_jump', deck, beats: 4 })
          break
        case 'ArrowDown':
          if (!e.repeat) send({ type: 'beat_jump', deck, beats: -4 })
          break
        default: {
          if (e.repeat) return
          switch (e.key.toLowerCase()) {
            case 'q': send({ type: 'toggle_play', deck: 'a' }); break
            case 'p': send({ type: 'toggle_play', deck: 'b' }); break
            case 'w': send({ type: 'cue', deck: 'a' }); break
            case 'o': send({ type: 'cue', deck: 'b' }); break
            case 'e': send({ type: 'sync', deck: 'a' }); break
            case 'i': send({ type: 'sync', deck: 'b' }); break
            case 'z': send({ type: 'set_param', param: { kind: 'crossfader' }, value: -1 }); break
            case 'x': send({ type: 'set_param', param: { kind: 'crossfader' }, value: 0 }); break
            case 'c': send({ type: 'set_param', param: { kind: 'crossfader' }, value: 1 }); break
            case 't': ui.openChat(); break
            default: return
          }
        }
      }
      e.preventDefault()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [])
}
