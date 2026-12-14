import react from '@vitejs/plugin-react'
import { defineConfig } from 'vite'

// https://vite.dev/config/
export default defineConfig({
  // Relative base so the built site works from any path, including GitHub Pages.
  base: './',
  plugins: [react()],
})
