import { fileURLToPath, URL } from 'node:url'
import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import tailwindcss from '@tailwindcss/vite'

export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) },
    dedupe: ['ai', '@ai-sdk/openai', '@ai-sdk/ui-utils', 'zod', 'react', 'react-dom'],
  },
  server: {
    watch: { ignored: ['**/src-tauri/**'] },
    fs: {
      allow: ['.', '../../src', '../../.agents/skills/mijia-automation/references'].map((path) =>
        fileURLToPath(new URL(path, import.meta.url)),
      ),
    },
  },
  build: {
    target: ['es2022', 'safari16'],
    rollupOptions: {
      output: {
        manualChunks: { framework: ['react', 'react-dom', 'react-dom/client'], motion: ['motion/react'] },
      },
    },
  },
})
