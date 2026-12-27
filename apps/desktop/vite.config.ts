import { fileURLToPath, URL } from 'node:url'
import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import tailwindcss from '@tailwindcss/vite'

export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: { alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) },
    dedupe: ['ai','@ai-sdk/openai','@ai-sdk/ui-utils','zod','react','react-dom'] },
  server: { watch: { ignored: ['**/src-tauri/**'] } },
  build: { target: ['es2022', 'safari16'] },
})
