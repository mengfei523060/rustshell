// 设置中心面板（P6.2 主题 + P6.3 设置，PLAN §3.10/§506-507）。
// 模态框（复用 .modal-mask/.modal 样式，与 TransferPanel 同模式）：
// - 主题：12 套内置 swatch 网格 + 导入/导出 JSON + 自定义主题删除
// - 终端：字号 8-28 / 行距 1.0-2.0 / 字体族（实时生效，term.setOptions 联动）
// - 监控：采样间隔 1-60 秒（采样中自动以新间隔重启）
// - 传输：并发 1-10（重启生效，UI 注记）
// - 日志（P6.8）：目录展示 + 一键导出最新日志（保存框选路径）
import { useEffect, useRef, useState } from "react";
import { save as dialogSave } from "@tauri-apps/plugin-dialog";
import { useSettings, FONT_SIZE_RANGE, LINE_HEIGHT_RANGE, CONCURRENCY_RANGE, INTERVAL_RANGE, DEFAULT_FONT_FAMILY } from "../../stores/settings";
import { BUILTIN_THEMES, type Theme } from "../../lib/themes";
import {
  ACTION_ORDER,
  ACTION_LABELS,
  displayCombo,
  comboFromEvent,
  requiredReason,
  defaultShortcuts,
  type ShortcutAction,
} from "../../lib/shortcuts";
import { logDir, exportLogs } from "../../ipc/client";

export default function SettingsPanel() {
  const open = useSettings((s) => s.open);
  const setOpen = useSettings((s) => s.setOpen);
  const theme = useSettings((s) => s.theme);
  const customThemes = useSettings((s) => s.customThemes);
  const fontSize = useSettings((s) => s.fontSize);
  const lineHeight = useSettings((s) => s.lineHeight);
  const fontFamily = useSettings((s) => s.fontFamily);
  const monitorIntervalSec = useSettings((s) => s.monitorIntervalSec);
  const transferConcurrency = useSettings((s) => s.transferConcurrency);
  const error = useSettings((s) => s.error);
  const setTheme = useSettings((s) => s.setTheme);
  const importTheme = useSettings((s) => s.importTheme);
  const removeCustomTheme = useSettings((s) => s.removeCustomTheme);
  const setFontSize = useSettings((s) => s.setFontSize);
  const setLineHeight = useSettings((s) => s.setLineHeight);
  const setFontFamily = useSettings((s) => s.setFontFamily);
  const setMonitorIntervalSec = useSettings((s) => s.setMonitorIntervalSec);
  const setTransferConcurrency = useSettings((s) => s.setTransferConcurrency);
  const shortcuts = useSettings((s) => s.shortcuts);
  const setShortcut = useSettings((s) => s.setShortcut);

  const fileInputRef = useRef<HTMLInputElement>(null);
  const [importErr, setImportErr] = useState<string | null>(null);

  // ---- P6.13 快捷键录制 ----
  const [recording, setRecording] = useState<ShortcutAction | null>(null);
  const [scErr, setScErr] = useState<string | null>(null);

  // 录制中：捕获下一次按键（Esc 取消；纯修饰键忽略；必需键拒绝）
  useEffect(() => {
    if (!recording) return;
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.key === "Escape") {
        setRecording(null);
        setScErr(null);
        return;
      }
      const combo = comboFromEvent(e);
      if (!combo) return; // 纯修饰键：继续等
      const reason = requiredReason(combo);
      if (reason) {
        setScErr(`该组合键被保留：${reason}`);
        return;
      }
      void setShortcut(recording, combo).then((err) => {
        if (err) setScErr(err);
        else setScErr(null);
      });
      setRecording(null);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [recording, setShortcut]);

  // ---- P6.8 日志导出 ----
  const [logPath, setLogPath] = useState<string | null>(null);
  const [exporting, setExporting] = useState(false);
  const [exportMsg, setExportMsg] = useState<string | null>(null);

  // 打开面板时读日志目录（失败静默：stderr 回退模式无目录）
  useEffect(() => {
    if (!open) return;
    logDir()
      .then(setLogPath)
      .catch(() => setLogPath(null));
  }, [open]);

  /** 一键导出：保存框选路径 → 后端复制最新日志。 */
  const exportLog = async () => {
    setExporting(true);
    setExportMsg(null);
    try {
      const path = await dialogSave({
        defaultPath: `rustshell-${new Date().toISOString().slice(0, 10)}.log`,
        filters: [{ name: "日志", extensions: ["log"] }],
      });
      if (!path) {
        setExporting(false);
        return; // 用户取消
      }
      const saved = await exportLogs(String(path));
      setExportMsg(`已导出：${saved}`);
    } catch (e) {
      setExportMsg(e instanceof Error ? e.message : String(e));
    } finally {
      setExporting(false);
    }
  };

  // Esc 关闭
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, setOpen]);

  if (!open) return null;

  /** 导出当前主题为 JSON 文件（下载）。 */
  const exportTheme = (t: Theme) => {
    const blob = new Blob([JSON.stringify(t, null, 2)], {
      type: "application/json",
    });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `rustshell-theme-${t.name}.json`;
    a.click();
    URL.revokeObjectURL(url);
  };

  /** 导入主题 JSON 文件。 */
  const onImportFile = async (file: File) => {
    setImportErr(null);
    try {
      const text = await file.text();
      await importTheme(text);
    } catch (e) {
      setImportErr(e instanceof Error ? e.message : String(e));
    }
  };

  const allThemes = [...BUILTIN_THEMES, ...customThemes];

  return (
    <div className="modal-mask" onClick={() => setOpen(false)}>
      <div
        className="modal settings-modal"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-title">设置</div>

        {error && <p className="settings-error">{error}</p>}

        {/* ---- 主题 ---- */}
        <section className="settings-section">
          <h4>主题</h4>
          <div className="theme-grid">
            {allThemes.map((t) => (
              <button
                key={t.name}
                className={`theme-swatch${t.name === theme.name ? " on" : ""}`}
                style={{ background: t.bg, color: t.fg, borderColor: t.border }}
                onClick={() => void setTheme(t)}
                title={t.name}
              >
                <span className="swatch-dot" style={{ background: t.accent }} />
                <span className="swatch-name">{t.name}</span>
                {customThemes.some((c) => c.name === t.name) && (
                  <span
                    className="swatch-del"
                    title="删除自定义主题"
                    onClick={(e) => {
                      e.stopPropagation();
                      void removeCustomTheme(t.name);
                    }}
                  >
                    ×
                  </span>
                )}
              </button>
            ))}
          </div>
          <div className="theme-actions">
            <button
              className="tool-btn"
              onClick={() => fileInputRef.current?.click()}
            >
              导入主题 JSON
            </button>
            <button className="tool-btn" onClick={() => exportTheme(theme)}>
              导出当前主题
            </button>
            <input
              ref={fileInputRef}
              type="file"
              accept=".json,application/json"
              style={{ display: "none" }}
              onChange={(e) => {
                const f = e.target.files?.[0];
                if (f) void onImportFile(f);
                e.target.value = "";
              }}
            />
          </div>
          {importErr && <p className="settings-error">{importErr}</p>}
        </section>

        {/* ---- 终端 ---- */}
        <section className="settings-section">
          <h4>终端</h4>
          <label className="settings-row">
            <span>字号（{FONT_SIZE_RANGE[0]}-{FONT_SIZE_RANGE[1]}px）</span>
            <input
              type="range"
              min={FONT_SIZE_RANGE[0]}
              max={FONT_SIZE_RANGE[1]}
              value={fontSize}
              onChange={(e) => void setFontSize(Number(e.target.value))}
            />
            <em>{fontSize}</em>
          </label>
          <label className="settings-row">
            <span>行距（{LINE_HEIGHT_RANGE[0]}-{LINE_HEIGHT_RANGE[1]}）</span>
            <input
              type="range"
              min={LINE_HEIGHT_RANGE[0]}
              max={LINE_HEIGHT_RANGE[1]}
              step={0.1}
              value={lineHeight}
              onChange={(e) => void setLineHeight(Number(e.target.value))}
            />
            <em>{lineHeight.toFixed(1)}</em>
          </label>
          <label className="settings-row">
            <span>字体族</span>
            <input
              type="text"
              value={fontFamily}
              placeholder={DEFAULT_FONT_FAMILY}
              onChange={(e) => void setFontFamily(e.target.value)}
            />
          </label>
        </section>

        {/* ---- 监控 ---- */}
        <section className="settings-section">
          <h4>监控</h4>
          <label className="settings-row">
            <span>采样间隔（{INTERVAL_RANGE[0]}-{INTERVAL_RANGE[1]} 秒）</span>
            <input
              type="range"
              min={INTERVAL_RANGE[0]}
              max={INTERVAL_RANGE[1]}
              value={monitorIntervalSec}
              onChange={(e) => void setMonitorIntervalSec(Number(e.target.value))}
            />
            <em>{monitorIntervalSec}s</em>
          </label>
        </section>

        {/* ---- 传输 ---- */}
        <section className="settings-section">
          <h4>传输</h4>
          <label className="settings-row">
            <span>并发任务数（{CONCURRENCY_RANGE[0]}-{CONCURRENCY_RANGE[1]}，重启生效）</span>
            <input
              type="range"
              min={CONCURRENCY_RANGE[0]}
              max={CONCURRENCY_RANGE[1]}
              value={transferConcurrency}
              onChange={(e) => void setTransferConcurrency(Number(e.target.value))}
            />
            <em>{transferConcurrency}</em>
          </label>
        </section>

        {/* ---- 快捷键（P6.13）---- */}
        <section className="settings-section">
          <h4>快捷键</h4>
          {ACTION_ORDER.map((action) => (
            <div className="settings-row" key={action}>
              <span>{ACTION_LABELS[action]}</span>
              <button
                className={`tool-btn shortcut-btn${recording === action ? " recording" : ""}`}
                title={
                  recording === action
                    ? "按下新组合键（Esc 取消）"
                    : "点击录制新组合键"
                }
                onClick={() => {
                  setScErr(null);
                  setRecording(recording === action ? null : action);
                }}
              >
                {recording === action ? "按下组合键…" : displayCombo(shortcuts[action])}
              </button>
              <button
                className="tool-btn"
                title="恢复默认绑定"
                onClick={() => {
                  void setShortcut(action, defaultShortcuts()[action]);
                  setScErr(null);
                }}
              >
                重置
              </button>
            </div>
          ))}
          {scErr && <p className="settings-error">{scErr}</p>}
          <p className="settings-hint">
            复制/粘贴/Ctrl+C 等系统保留组合键不可绑定；录制时按 Esc 取消。
          </p>
        </section>

        {/* ---- 日志（P6.8）---- */}
        <section className="settings-section">
          <h4>日志</h4>
          <div className="settings-row">
            <span>目录</span>
            <code className="log-dir" title={logPath ?? undefined}>
              {logPath ?? "（读取中…）"}
            </code>
          </div>
          <div className="settings-row">
            <span>导出</span>
            <button className="tool-btn" onClick={exportLog} disabled={exporting}>
              {exporting ? "导出中…" : "导出最新日志"}
            </button>
            {exportMsg && <em className="log-msg">{exportMsg}</em>}
          </div>
        </section>

        <div className="modal-actions">
          <button className="tool-btn" onClick={() => setOpen(false)}>
            关闭
          </button>
        </div>
      </div>
    </div>
  );
}
