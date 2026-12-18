import { Slot } from '@radix-ui/react-slot'
import { cva, type VariantProps } from 'class-variance-authority'
import type { ComponentProps } from 'react'
import { cn } from '@/lib/utils'

export const buttonVariants = cva(
  'no-select inline-flex shrink-0 items-center justify-center gap-1.5 whitespace-nowrap rounded-md font-semibold transition-[background,color,box-shadow,border-color,transform] duration-100 active:translate-y-px disabled:pointer-events-none disabled:opacity-40 [&_svg]:pointer-events-none [&_svg]:shrink-0',
  {
    variants: {
      variant: {
        default:
          'border border-line-2 bg-raised text-fg shadow-[inset_0_1px_0_rgb(255_255_255/0.06)] hover:bg-raised-2 hover:border-[#363d4b]',
        ghost: 'text-muted hover:bg-raised hover:text-fg',
        outline: 'border border-line-2 bg-transparent text-muted hover:bg-raised hover:text-fg',
        /** Lit with the surrounding deck colour when `data-active`. */
        deck:
          'border border-line-2 bg-raised text-muted shadow-[inset_0_1px_0_rgb(255_255_255/0.05)] hover:text-fg hover:border-[#363d4b] data-[active=true]:border-deck data-[active=true]:bg-deck-dim data-[active=true]:text-deck data-[active=true]:shadow-[0_0_14px_-3px_var(--deck)]',
        accent: 'bg-deck text-black hover:brightness-110',
        danger: 'border border-danger/40 bg-danger/10 text-danger hover:bg-danger/20',
      },
      size: {
        xs: 'h-6 px-2 text-[10px] tracking-wide',
        sm: 'h-7 px-2.5 text-[11px] tracking-wide',
        md: 'h-8 px-3 text-xs',
        lg: 'h-10 px-4 text-sm',
        icon: 'size-8',
        'icon-sm': 'size-7',
        'icon-xs': 'size-6',
      },
    },
    defaultVariants: { variant: 'default', size: 'sm' },
  },
)

export interface ButtonProps extends ComponentProps<'button'>, VariantProps<typeof buttonVariants> {
  asChild?: boolean
  active?: boolean
}

export function Button({ className, variant, size, asChild, active, type, ...props }: ButtonProps) {
  const Comp = asChild ? Slot : 'button'
  return (
    <Comp
      type={asChild ? undefined : (type ?? 'button')}
      data-active={active ? 'true' : undefined}
      className={cn(buttonVariants({ variant, size }), className)}
      {...props}
    />
  )
}
