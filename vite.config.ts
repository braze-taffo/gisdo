import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

// `--mode web`：无头服务（gisdo-service）形态。端口与代理指向 127.0.0.1:8687，
// 前端以同源地址（VITE_GISDO_API=auto）走 HTTP/WS；Tauri 桌面形态保持 1420 不变。
export default defineConfig(({ mode }) => ({
  plugins: [react()],
  clearScreen: false,
  server:
    mode === "web"
      ? {
          strictPort: true,
          host: "127.0.0.1",
          port: 1421,
          proxy: {
            "/api": "http://127.0.0.1:8687",
            "/ws": { target: "ws://127.0.0.1:8687", ws: true },
          },
        }
      : { strictPort: true, host: "127.0.0.1", port: 1420 },
  envPrefix: ["VITE_", "TAURI_ENV_*"],
  build: {
    target: ["es2021", "chrome105", "safari13"], minify: "esbuild", sourcemap: true,
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (id.includes("node_modules/react-markdown") || id.includes("node_modules/remark-") || id.includes("node_modules/unified")) return "markdown";
          if (id.includes("node_modules/@radix-ui")) return "radix";
          if (id.includes("node_modules/@tanstack") || id.includes("node_modules/zustand")) return "state";
          if (id.includes("node_modules/react") || id.includes("node_modules/scheduler")) return "react";
          return undefined;
        },
      },
    },
  },
  test: { environment: "jsdom", setupFiles: ["./src/test-setup.ts"], css: true, globals: true },
}));
