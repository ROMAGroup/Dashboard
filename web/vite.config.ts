import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// In development the Rust server runs on :8080 and Vite proxies the API to it.
// Set DASHBOARD_PUBLIC_ORIGIN=http://localhost:5173 on the server while doing so.
export default defineConfig({
  plugins: [react()],
  server: {
    port: 5173,
    proxy: {
      "/api": "http://127.0.0.1:8080",
      "/feed": "http://127.0.0.1:8080",
    },
  },
  build: {
    sourcemap: false,
    // The server's CSP forbids inline scripts, so never inline assets as scripts.
    assetsInlineLimit: 0,
    rollupOptions: {
      output: {
        // Libraries change less often than app code, so they cache separately.
        manualChunks: {
          react: ["react", "react-dom", "react-router-dom"],
          markdown: ["react-markdown", "remark-gfm"],
          icons: ["lucide-react"],
        },
      },
    },
  },
});
