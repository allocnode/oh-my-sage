import Markdown from 'react-markdown'
import gfm from 'remark-gfm'

// External images can report that a conversation has been opened.
export default function RichText({ text }: { text: string }) {
  return (
    <Markdown
      remarkPlugins={[gfm]}
      skipHtml
      components={{ img: () => null, a: ({ children }) => <span>{children}</span> }}
    >
      {text}
    </Markdown>
  )
}
