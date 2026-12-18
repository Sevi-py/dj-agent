import { cva, type VariantProps } from 'class-variance-authority'
import type { ComponentProps } from 'react'
import { cn } from '@/lib/utils'

const badgeVariants = cva(
  'inline-flex items-center gap-1 rounded-[5px] border px-1.5 py-px text-[10px] font-semibold leading-4 tracking-wide whitespace-nowrap',
  {
    variants: {
      variant: {
        default: 'border-line-2 bg-raised text-muted',
        ok: 'border-ok/30 bg-ok/10 text-ok',
        warn: 'border-warn/30 bg-warn/10 text-warn',
        danger: 'border-danger/30 bg-danger/10 text-danger',
        deck: 'border-deck/40 bg-deck-dim text-deck',
        master: 'border-master/40 bg-master/15 text-master',
      },
    },
    defaultVariants: { variant: 'default' },
  },
)

export function Badge({ className, variant, ...props }: ComponentProps<'span'> & VariantProps<typeof badgeVariants>) {
  return <span className={cn(badgeVariants({ variant }), className)} {...props} />
}
