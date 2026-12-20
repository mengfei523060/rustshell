// IPC 类型化封装（PLAN §2.5）：与后端 command 一一对应。
// P0 仅 app_info；其余命令随各阶段实现后在此补全。
import { invoke } from "@tauri-apps/api/core";

export interface AppInfo {
  name: string;
  version: string;
  platform: string;
  arch: string;
}

export const appInfo = () => invoke<AppInfo>("app_info");
