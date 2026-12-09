import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { resolve } from "path";

// Pages: the translator popup, the dictation panel, Settings, History and Live.
export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: { alias: { "@": resolve(__dirname, "./src") } },
  build: {
    rollupOptions: {
      input: {
        popup: resolve(__dirname, "src/popup/index.html"),
        panel: resolve(__dirname, "src/panel/index.html"),
        settings: resolve(__dirname, "src/settings/index.html"),
        history: resolve(__dirname, "src/history/index.html"),
        live: resolve(__dirname, "src/live/index.html"),
        import: resolve(__dirname, "src/import/index.html"),
      },
    },
  },
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**"] },
  },
});
