import { afterEach, describe, expect, it, vi } from "vitest";
import { createHttpTransport, toWsUrl } from "./transport";

describe("http transport", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("invoke 以 cmd/args 提交并解包 ok/data", async () => {
    const fetchMock = vi.fn(
      async () =>
        new Response(JSON.stringify({ ok: true, data: { answer: 42 } }), { status: 200 }),
    );
    vi.stubGlobal("fetch", fetchMock);
    const transport = createHttpTransport("http://127.0.0.1:8687");
    const data = await transport.invoke<{ answer: number }>("get_settings", { x: 1 });
    expect(data.answer).toBe(42);
    const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("http://127.0.0.1:8687/api/invoke");
    expect(JSON.parse(String(init.body)).cmd).toBe("get_settings");
    expect(JSON.parse(String(init.body)).args).toEqual({ x: 1 });
  });

  it("后端 ok=false 时抛出原始错误消息", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(
        async () =>
          new Response(JSON.stringify({ ok: false, error: "LLM 尚未配置，无法规划任务" }), {
            status: 200,
          }),
      ),
    );
    const transport = createHttpTransport("http://127.0.0.1:8687");
    await expect(transport.invoke("start_task", { goal: "x" })).rejects.toThrow("LLM 尚未配置");
  });

  it("HTTP 非 2xx 时抛出状态码错误", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response("gateway timeout", { status: 504 })),
    );
    const transport = createHttpTransport("http://127.0.0.1:8687");
    await expect(transport.invoke("bootstrap")).rejects.toThrow("504");
  });

  it("ws 地址推导：http→ws、https→wss、尾斜杠剔除", () => {
    expect(toWsUrl("http://127.0.0.1:8687")).toBe("ws://127.0.0.1:8687/ws");
    expect(toWsUrl("https://gisdo.local/")).toBe("wss://gisdo.local/ws");
  });
});
