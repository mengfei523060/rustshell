import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
// Tauri 开发服务器约定：固定端口 1420（与 tauri.conf.json devUrl 一致）
export default defineConfig({
    plugins: [react()],
    clearScreen: false,
    server: {
        port: 1420,
        strictPort: true,
    },
});
