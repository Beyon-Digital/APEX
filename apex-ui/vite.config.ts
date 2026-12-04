import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import path from 'path';

export default defineConfig({
  plugins: [react()],
  resolve: {
    alias: {
      '@': path.resolve(__dirname, './src'),
    },
  },
  server: {
    port: 3000,
  },
  build: {
    outDir: 'dist',
    // Maps are for debugging a build by hand; shipping them added about 18 MB.
    sourcemap: Boolean(process.env.APEX_SOURCEMAP),
    rollupOptions: {
      treeshake: {
        // The browser mock is only reachable in development, so drop it unless something uses it.
        moduleSideEffects: (id: string) => !/\/lib\/mock(Ml|Ledger)\.ts$/.test(id),
      },
    },
  },
});
