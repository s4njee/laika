import { defineConfig } from 'vite';

// The page is served from mk7s under /laika/, so every built URL is relative.
export default defineConfig({
  base: './',
  server: { port: 5183, strictPort: true },
  preview: { port: 5184, strictPort: true },
  build: { assetsInlineLimit: 0 },
});
