import { defineConfig } from 'vite'
import { effectweb } from '@effectweb/compiler/vite'
export default defineConfig({
  base: './', plugins: [effectweb()],
  build: { outDir: '../../target/shell-web/dist', emptyOutDir: true, target: 'es2022' },
})
