import { defineConfig } from 'vite';
import { fileURLToPath } from 'node:url';

// The page is served from mk7s under /laika/, so every built URL is relative.
export default defineConfig({
  base: './',
  server: { port: 5183, strictPort: true },
  preview: { port: 5184, strictPort: true },
  build: {
    assetsInlineLimit: 0,
    rollupOptions: {
      input: {
        home: fileURLToPath(new URL('./index.html', import.meta.url)),
        help: fileURLToPath(new URL('./help/index.html', import.meta.url)),
      },
    },
  },
});
