/**
 * 后端传输抽象：Tauri IPC、HTTP/WS（gisdo-service）与演示模式三选一，
 * api.ts（命令）与 hooks.ts（事件）是前端仅有的两个消费方。
 *
 * 选择顺序：Tauri 环境（__TAURI_INTERNALS__）→ VITE_GISDO_API 指定的
 * 无头服务 → 演示模式（纯前端假数据）。HTTP 模式下事件走单条共享
 * WebSocket（按 baseUrl 复用），断线自动重连并在恢复时派发
 * "transport_ready"，由调用方刷新查询缓存。
 */
import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen } from "@tauri-apps/api/event";

export type UnlistenFn = () => void;
export type EventHandler = (payload: unknown) => void;

export interface BackendTransport {
  readonly kind: "tauri" | "http" | "demo";
  invoke<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  listen(event: string, handler: EventHandler): Promise<UnlistenFn>;
}

const tauriTransport: BackendTransport = {
  kind: "tauri",
  invoke: (command, args) => tauriInvoke(command, args),
  listen: async (event, handler) => {
    const unlisten = await tauriListen(event, (e) => handler(e.payload));
    return unlisten;
  },
};

/** 演示模式：命令由 api.ts 的 demoCall 接管（invoke 不应被调用），无事件。 */
export const demoTransport: BackendTransport = {
  kind: "demo",
  invoke: async () => {
    throw new Error("演示模式不支持该操作");
  },
  listen: async () => () => {},
};

type WsFrame = { event: string; payload: unknown };

/** 单个 baseUrl 一条连接；多个 listen 复用并按事件名分发。 */
class WsHub {
  private handlers = new Map<string, Set<EventHandler>>();
  private socket: WebSocket | null = null;
  private backoffMs = 500;
  private connectTimer: number | null = null;
  private closed = false;

  constructor(private readonly url: string) {}

  add(event: string, handler: EventHandler): UnlistenFn {
    let set = this.handlers.get(event);
    if (!set) {
      set = new Set();
      this.handlers.set(event, set);
    }
    set.add(handler);
    this.ensureConnection();
    return () => {
      set.delete(handler);
    };
  }

  private ensureConnection() {
    if (this.closed || this.socket || this.connectTimer !== null) return;
    const socket = new WebSocket(this.url);
    this.socket = socket;
    socket.onopen = () => {
      this.backoffMs = 500;
      this.dispatch("transport_ready", null);
    };
    socket.onmessage = (message) => {
      try {
        const frame = JSON.parse(String(message.data)) as WsFrame;
        if (frame && typeof frame.event === "string") {
          this.dispatch(frame.event, frame.payload);
        }
      } catch {
        // 非 JSON 帧直接忽略，连接保持。
      }
    };
    socket.onclose = () => {
      this.socket = null;
      if (this.closed) return;
      this.connectTimer = window.setTimeout(() => {
        this.connectTimer = null;
        this.ensureConnection();
      }, this.backoffMs);
      this.backoffMs = Math.min(this.backoffMs * 2, 5000);
    };
    socket.onerror = () => socket.close();
  }

  private dispatch(event: string, payload: unknown) {
    const set = this.handlers.get(event);
    if (!set) return;
    for (const handler of set) {
      try {
        handler(payload);
      } catch (error) {
        console.error("事件处理失败", event, error);
      }
    }
  }
}

const hubs = new Map<string, WsHub>();

function hubFor(url: string): WsHub {
  let hub = hubs.get(url);
  if (!hub) {
    hub = new WsHub(url);
    hubs.set(url, hub);
  }
  return hub;
}

export function toWsUrl(baseUrl: string): string {
  const origin = baseUrl.replace(/\/+$/, "");
  if (origin.startsWith("https://")) return `${origin.replace(/^http/, "ws")}/ws`;
  if (origin.startsWith("http://")) return `${origin.replace(/^http/, "ws")}/ws`;
  throw new Error(`VITE_GISDO_API 必须是 http(s) 地址或 "auto"：${baseUrl}`);
}

/** 无头服务启用 --token 时的凭据：构建注入（VITE_GISDO_TOKEN）或页面 URL ?token=（Pro 插件场景）。 */
function currentToken(): string | null {
  const fromEnv = import.meta.env.VITE_GISDO_TOKEN;
  if (fromEnv) return fromEnv;
  if (typeof window !== "undefined" && window.location.protocol.startsWith("http")) {
    return new URLSearchParams(window.location.search).get("token");
  }
  return null;
}

export function createHttpTransport(baseUrl: string, token?: string | null): BackendTransport {
  const origin = baseUrl.replace(/\/+$/, "");
  const authHeaders = token ? { authorization: `Bearer ${token}` } : undefined;
  const wsUrl = token ? `${toWsUrl(baseUrl)}?token=${encodeURIComponent(token)}` : toWsUrl(baseUrl);
  return {
    kind: "http",
    invoke: async (command, args) => {
      const response = await fetch(`${origin}/api/invoke`, {
        method: "POST",
        headers: { "content-type": "application/json", ...authHeaders },
        body: JSON.stringify({ cmd: command, args: args ?? {} }),
      });
      if (!response.ok) throw new Error(`后端请求失败（HTTP ${response.status}）`);
      const reply = (await response.json()) as { ok: boolean; data?: unknown; error?: string };
      if (!reply.ok) throw new Error(reply.error ?? "后端返回未知错误");
      return reply.data as never;
    },
    listen: async (event, handler) => hubFor(wsUrl).add(event, handler),
  };
}

function resolveHttpBase(): string | null {
  const configured = import.meta.env.VITE_GISDO_API;
  if (!configured) return null;
  if (configured === "auto") {
    if (typeof window === "undefined" || !window.location.protocol.startsWith("http")) return null;
    return window.location.origin;
  }
  return configured;
}

let cachedTransport: BackendTransport | null = null;

/** 传输选择只做一次并缓存；切换运行形态需重载页面。 */
export function getTransport(): BackendTransport {
  if (cachedTransport) return cachedTransport;
  if (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window) {
    cachedTransport = tauriTransport;
  } else {
    const base = resolveHttpBase();
    cachedTransport = base ? createHttpTransport(base, currentToken()) : demoTransport;
  }
  return cachedTransport;
}
