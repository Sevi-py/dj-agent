import { memo, type ComponentProps } from 'react'
// `core` ships without the raw HTML parser, so HTML in a reply shows up as plain text.
import { defaultRehypePlugins, Streamdown, type Components, type StreamdownProps } from 'streamdown/core'

const [harden] = defaultRehypePlugins.harden as [never]

// Replies can repeat text from song files, so treat them as untrusted: nothing loads by itself
// and only absolute http(s) links are clickable. Streamdown's defaults allow every origin.
const REHYPE: StreamdownProps['rehypePlugins'] = [
  defaultRehypePlugins.sanitize,
  [harden, {
    allowedLinkPrefixes: ['*'],
    allowedImagePrefixes: [],
    allowedProtocols: [],
    allowDataImages: false,
    allowBlob: false,
    linkBlockPolicy: 'text-only',
    imageBlockPolicy: 'text-only',
  }],
]

function ReplyTable({ children }: ComponentProps<'table'>) {
  return <div className="reply-table"><table>{children}</table></div>
}

function ReplyLink({ href, children }: ComponentProps<'a'>) {
  // `harden` lets same-origin paths through; those would point at the engine.
  if (!href || !/^https?:\/\//i.test(href)) return <>{children}</>
  return <a href={href} title={href} target="_blank" rel="noopener noreferrer nofollow">{children}</a>
}

// Plain elements, styled by `.reply` in index.css. The built-in ones expect shadcn colours.
const COMPONENTS: Components = {
  h1: 'h3', h2: 'h3', h3: 'h3', h4: 'h4', h5: 'h4', h6: 'h4',
  strong: 'strong', ul: 'ul', ol: 'ol', li: 'li', blockquote: 'blockquote', hr: 'hr',
  code: 'code', pre: 'pre',
  thead: 'thead', tbody: 'tbody', tr: 'tr', th: 'th', td: 'td',
  table: ReplyTable as Components['table'],
  a: ReplyLink as Components['a'],
}

const REMEND: StreamdownProps['remend'] = { linkMode: 'text-only' }

/** An assistant reply, possibly cut off mid-word or mid-markup while it streams in. */
export const ReplyMarkdown = memo(function ReplyMarkdown({ text, writing = false }: { text: string; writing?: boolean }) {
  return (
    <div className="reply" data-writing={writing || undefined}>
      <Streamdown controls={false} components={COMPONENTS} rehypePlugins={REHYPE} remend={REMEND} isAnimating={writing}>
        {text}
      </Streamdown>
    </div>
  )
})
