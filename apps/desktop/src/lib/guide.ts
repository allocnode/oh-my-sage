import { tool } from 'ai'
import { z } from 'zod'

// Only ship the project's reviewed card references. No filesystem or network
// access is available to a model requesting a document.
const files = import.meta.glob('../../../../.agents/skills/mijia-automation/references/**/*.md', {
  query: '?raw',
  import: 'default',
}) as Record<string, () => Promise<string>>
const docs = new Map(
  Object.entries(files).map(([key, read]) => [key.slice(key.indexOf('references/')), read]),
)
export const guideTools = {
  read_skill_file: tool({
    description:
      'Read built-in mijia-automation syntax and examples. Use section to match one heading or line. Files: ' +
      [...docs.keys()].join(', '),
    parameters: z
      .object({
        skillName: z.literal('mijia-automation').optional(),
        filePath: z.string(),
        section: z.string().trim().min(1).max(120).optional(),
        startLine: z.number().int().positive().optional(),
      })
      .strict(),
    execute: async ({ filePath, section, startLine }) => {
      const read = docs.get(filePath)
      if (!read) return { success: false, error: 'unknown_reference' }
      const lines = (await read()).split(/\r?\n/)
      const start = section
        ? lines.findIndex((l) => l.toLowerCase().includes(section.toLowerCase()))
        : (startLine ?? 1) - 1
      if (start < 0 || start >= lines.length) return { success: false, error: 'no_matching_line' }
      const end = Math.min(start + 120, lines.length)
      return {
        success: true,
        filePath,
        content: lines.slice(start, end).join('\n'),
        startLine: start + 1,
        nextLine: end < lines.length ? end + 1 : undefined,
      }
    },
  }),
}
