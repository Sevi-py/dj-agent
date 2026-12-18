import path from 'node:path'
import tailwindcss from '@tailwindcss/vite'
import { tanstackRouter } from '@tanstack/router-plugin/vite'
import react from '@vitejs/plugin-react'
import { defineConfig, loadEnv } from 'vite'

// Backend (Rust engine) address used by the dev proxy. Override with DJ_API_TARGET.
export default defineConfig(({ mode }) => {
  const env = loadEnv(mode, process.cwd(), '')
  const target = env.DJ_API_TARGET ?? 'http://127.0.0.1:7878'
  return {
    // Relative base so the build can be served from any path or wrapped in Tauri.
    base: './',
    plugins: [
      tanstackRouter({ target: 'react', autoCodeSplitting: true }),
      react(),
      tailwindcss(),
    ],
    resolve: {
      alias: { '@': path.resolve(import.meta.dirname, 'src') },
    },
    server: {
      port: 5173,
      proxy: {
        '/radio': { target, changeOrigin: true, ws: true },
        '/api': { target, changeOrigin: true, ws: true },
      },
    },
  }
})
