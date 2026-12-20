// 监控四联曲线（P3.4，PLAN §5 3.4）：CPU / 内存 / 网络 / 磁盘 各一条 ECharts 折线。
// 性能要点（PLAN §3.4「前端需要更平滑曲线时自行插值」）：
// - 只渲染最近 WINDOW 点（600 点 = 3s 间隔 30 分钟），避免 1200 点全量重绘；
// - animation 关闭 + symbol none + 增量 setOption（仅更新 xAxis.data 与 series.data）；
// - 模块化引入（echarts/core + LineChart），控制 bundle 体积。
import { useEffect, useRef } from "react";
import * as echarts from "echarts/core";
import { LineChart } from "echarts/charts";
import { GridComponent, TooltipComponent } from "echarts/components";
import { CanvasRenderer } from "echarts/renderers";
import type { SampleMetrics } from "../../ipc/client";

echarts.use([LineChart, GridComponent, TooltipComponent, CanvasRenderer]);

type Chart = ReturnType<typeof echarts.init>;

/** 曲线窗口：最近 600 点（3s 间隔 ≈ 30 分钟）。 */
const WINDOW = 600;

/** 暗色主题公共配置（与 styles.css 变量一致）。 */
const AXIS_COLOR = "#313244";
const TEXT_COLOR = "#a6adc8";

function baseOption(): echarts.EChartsCoreOption {
  return {
    animation: false,
    backgroundColor: "transparent",
    grid: { left: 34, right: 8, top: 18, bottom: 18 },
    textStyle: { color: TEXT_COLOR, fontSize: 10 },
    tooltip: {
      trigger: "axis",
      backgroundColor: "#181825",
      borderColor: AXIS_COLOR,
      textStyle: { color: "#cdd6f4", fontSize: 11 },
      confine: true,
    },
    xAxis: {
      type: "category",
      boundaryGap: false,
      axisLine: { lineStyle: { color: AXIS_COLOR } },
      axisLabel: { color: TEXT_COLOR, fontSize: 9, hideOverlap: true },
      axisTick: { show: false },
    },
    yAxis: {
      type: "value",
      axisLine: { show: false },
      axisLabel: { color: TEXT_COLOR, fontSize: 9 },
      splitLine: { lineStyle: { color: AXIS_COLOR, type: "dashed" } },
    },
  };
}

function lineSeries(name: string, color: string, data: (number | null)[]): object {
  return {
    name,
    type: "line",
    data,
    symbol: "none",
    lineStyle: { width: 1.5, color },
    itemStyle: { color },
    areaStyle: { opacity: 0.08, color },
    connectNulls: false,
  };
}

interface MonitorChartsProps {
  points: SampleMetrics[];
}

export default function MonitorCharts({ points }: MonitorChartsProps) {
  const cpuRef = useRef<HTMLDivElement>(null);
  const memRef = useRef<HTMLDivElement>(null);
  const netRef = useRef<HTMLDivElement>(null);
  const diskRef = useRef<HTMLDivElement>(null);
  const wrapRef = useRef<HTMLDivElement>(null);
  const chartsRef = useRef<Chart[]>([]);
  const initedRef = useRef(false);

  // 初始化（一次）+ 容器尺寸变化 → resize。
  useEffect(() => {
    const els = [cpuRef.current, memRef.current, netRef.current, diskRef.current];
    if (els.some((e) => !e)) return;
    chartsRef.current = els.map((el) => echarts.init(el!));
    initedRef.current = true;
    const ro = new ResizeObserver(() => {
      chartsRef.current.forEach((c) => c.resize());
    });
    if (wrapRef.current) ro.observe(wrapRef.current);
    return () => {
      ro.disconnect();
      chartsRef.current.forEach((c) => c.dispose());
      chartsRef.current = [];
      initedRef.current = false;
    };
  }, []);

  // 数据更新：窗口切片 → 增量 setOption。
  useEffect(() => {
    if (!initedRef.current || chartsRef.current.length !== 4) return;
    const win = points.length > WINDOW ? points.slice(-WINDOW) : points;
    const xs = win.map((p) =>
      new Date(p.tsMs).toLocaleTimeString("zh-CN", { hour12: false }),
    );
    const cpu = win.map((p) =>
      p.cpuPercent == null ? null : Math.round(p.cpuPercent * 10) / 10,
    );
    const mem = win.map((p) =>
      p.memUsedPercent == null ? null : Math.round(p.memUsedPercent * 10) / 10,
    );
    const rx = win.map((p) =>
      Math.round((p.netRates.reduce((a, r) => a + r.rxBps, 0) / 1024) * 10) / 10,
    );
    const tx = win.map((p) =>
      Math.round((p.netRates.reduce((a, r) => a + r.txBps, 0) / 1024) * 10) / 10,
    );
    const disk = win.map((p) =>
      p.disks.length === 0
        ? null
        : Math.max(...p.disks.map((d) => d.percent)),
    );

    const [cpuChart, memChart, netChart, diskChart] = chartsRef.current;
    const opt = (series: object[], yMax?: number): echarts.EChartsCoreOption => {
      const o = baseOption();
      (o.xAxis as Record<string, unknown>).data = xs;
      if (yMax != null) {
        const y = o.yAxis as Record<string, unknown>;
        y.max = yMax;
        y.min = 0;
      }
      o.series = series;
      return o;
    };
    cpuChart.setOption(opt([lineSeries("CPU%", "#89b4fa", cpu)], 100));
    memChart.setOption(opt([lineSeries("内存%", "#a6e3a1", mem)], 100));
    netChart.setOption(
      opt(
        [
          lineSeries("↓接收 KB/s", "#f9e2af", rx),
          lineSeries("↑发送 KB/s", "#fab387", tx),
        ],
      ),
    );
    diskChart.setOption(opt([lineSeries("磁盘最高%", "#f38ba8", disk)], 100));
  }, [points]);

  return (
    <div className="mon-charts" ref={wrapRef}>
      <div className="mon-chart-cell">
        <div className="mon-chart-title">CPU</div>
        <div className="mon-chart" ref={cpuRef} />
      </div>
      <div className="mon-chart-cell">
        <div className="mon-chart-title">内存</div>
        <div className="mon-chart" ref={memRef} />
      </div>
      <div className="mon-chart-cell">
        <div className="mon-chart-title">网络</div>
        <div className="mon-chart" ref={netRef} />
      </div>
      <div className="mon-chart-cell">
        <div className="mon-chart-title">磁盘</div>
        <div className="mon-chart" ref={diskRef} />
      </div>
    </div>
  );
}