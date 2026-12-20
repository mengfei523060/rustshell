// Monaco 懒加载封装（P5.1，PLAN §2 依赖表「懒加载」）：本地 monaco（离线可用，
// 不走 CDN loader）+ Vite worker 配置。仅 RemoteEditor 首次打开时动态 import，
// 数 MB 级 monaco chunk 不拖累启动。
import * as monaco from "monaco-editor";
import { loader } from "@monaco-editor/react";
// monaco-editor 0.58 的 exports 映射：`monaco-editor/X` → `esm/vs/X.js`
// （不再带 esm/vs/ 前缀，否则双重路径解析失败）
import EditorWorker from "monaco-editor/editor/editor.worker?worker";
import JsonWorker from "monaco-editor/language/json/json.worker?worker";
import CssWorker from "monaco-editor/language/css/css.worker?worker";
import HtmlWorker from "monaco-editor/language/html/html.worker?worker";
import TsWorker from "monaco-editor/language/typescript/ts.worker?worker";

(self as unknown as { MonacoEnvironment: monaco.Environment }).MonacoEnvironment = {
  getWorker(_workerId: string, label: string) {
    switch (label) {
      case "json":
        return new JsonWorker();
      case "css":
      case "scss":
      case "less":
        return new CssWorker();
      case "html":
      case "handlebars":
      case "razor":
        return new HtmlWorker();
      case "ts":
      case "javascript":
        return new TsWorker();
      default:
        return new EditorWorker();
    }
  },
};

loader.config({ monaco });

export { default } from "@monaco-editor/react";