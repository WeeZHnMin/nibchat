import { defineConfig } from "vite";
import { resolve } from "node:path";

export default defineConfig({
  clearScreen: false,
  build: {
    rollupOptions: {
      // 翻译窗口是独立的 WebviewWindow，需要自己的 HTML 入口。
      // 少配一个的话，打包后那个窗口会加载不到任何东西。
      input: {
        main: resolve(import.meta.dirname, "index.html"),
        translate: resolve(import.meta.dirname, "translate.html"),
      },
    },
  },
  server: {
    host: "127.0.0.1",
    port: 1420,
    strictPort: true,
    watch: {
      // uploads 是运行时写入的用户附件，监听它会在文件被占用时报 EBUSY
      // 并拖垮整个 dev server
      ignored: [
        "**/src-tauri/**",
        "**/uploads/**",
        "**/.nibchat/**",
        // 编辑器保存文件时是「先写 .<name>.<pid>.<uuid>.tmpdir/，再原子改名」。
        // 这种目录只活几毫秒，但只要 chokidar 在它消失前挂上监听就会抛 EBUSY，
        // 而 Node 的 FSWatcher 对这个错误没有容错——整个 dev server 直接退出。
        // 实测这个坑触发过两次，所以显式忽略掉。
        "**/.*.tmpdir/**",
        "**/*.tmpdir/**",
        "**/*.tmp",
      ],
    },
  },
});
