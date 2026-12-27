import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import tailwindcss from '@tailwindcss/vite'
import { fileURLToPath, URL } from 'node:url'
import { readFileSync } from 'node:fs'

// https://vite.dev/config/
export default defineConfig({
  plugins: [
    {
      name: 'geod-first-screen',
      transformIndexHtml: {
        order: 'pre',
        handler(html) {
          const logo = readFileSync(new URL('./src/brand/geod.svg', import.meta.url), 'utf8')
          return html.replace('%GEOD_STARTUP_MARKUP%', logo)
        },
      },
    },
    react(), tailwindcss(),
  ],
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./src', import.meta.url)),
    },
  },
  server: {
    host: '127.0.0.1',
    port: 1420,
    strictPort: true,
  },
  clearScreen: false,
})
