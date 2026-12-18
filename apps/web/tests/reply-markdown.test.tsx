import { expect, test } from 'bun:test'
import { renderToStaticMarkup } from 'react-dom/server'
import { ReplyMarkdown } from '../src/components/agent/reply-markdown'

const html = (text: string, writing = false) => renderToStaticMarkup(<ReplyMarkdown text={text} writing={writing} />)

test('renders the markdown a reply uses', () => {
  const out = html('## Plan\n\n**Bass swap** into `Low Orbit`\n\n1. one\n2. two\n\n- a\n\n> q\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```\nx = 1\n```')
  for (const part of ['<h3>Plan</h3>', '<strong>Bass swap</strong>', '<code>Low Orbit</code>', '<ol>', '<ul>', '<blockquote>', '<td>2</td>', '<pre>']) {
    expect(out).toContain(part)
  }
  expect(out).toContain('x = 1')
})

test('never loads images', () => {
  const out = html('![cover](https://evil.test/p.png?q=secret) ![x](data:image/png;base64,AAAA) ![r](/api/state)\n\n![ref][1]\n\n[1]: https://evil.test/ref.png')
  expect(out).not.toMatch(/<img|<link|evil\.test|base64|src=/)
  expect(out).toContain('cover')
})

test('shows raw HTML as text', () => {
  const out = html('<img src=x onerror=alert(1)><script>alert(1)</script>\n\nhi <b onclick="x()">there</b> <iframe src="https://evil.test"></iframe>')
  expect(out).not.toMatch(/<(img|script|iframe|b)\b/)
})

test('only absolute web links are clickable', () => {
  for (const url of ['javascript:alert(1)', 'JaVaScRiPt:alert(1)', 'java&#115;cript:alert(1)', 'data:text/html,x', 'vbscript:x', 'file:///etc/passwd', 'blob:https://a.test/1', '/api/agent', '//evil.test/x', 'mailto:a@b.c']) {
    const out = html(`[label](${url})`)
    expect([url, /href/.test(out)]).toEqual([url, false])
    expect(out).toContain('label')
  }
  const ok = html('[site](https://example.com/a)')
  expect(ok).toContain('href="https://example.com/a"')
  expect(ok).toContain('rel="noopener noreferrer nofollow"')
  expect(ok).toContain('target="_blank"')
})

test('every prefix of a streamed reply renders without leaking markup or unsafe output', () => {
  const full = 'Next: **Glass Cathedral** with `vocals` over *drums*. See [notes](https://example.com/n).\n\n- **one** step\n- two\n\n![x](https://evil.test/p.png)\n\n```js\nlet a = 1\n```'
  for (let i = 1; i <= full.length; i++) {
    const out = html(full.slice(0, i), true)
    expect(out).not.toMatch(/<img|src=|incomplete-link|\*\*\w/)
  }
  expect(html('Try **Glass Cath', true)).toContain('<strong>Glass Cath</strong>')
  expect(html('See [notes](https://exam', true)).not.toContain('href')
  expect(html('```\nlet a', true)).toContain('let a')
})
