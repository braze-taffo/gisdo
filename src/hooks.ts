import { useEffect } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useAppStore } from "./store";
import { getTransport } from "./transport";
import type { TaskStatus, WorkerState } from "./types";

function workerStatusName(status: unknown): WorkerState {
  if (typeof status === "string") return status as WorkerState;
  if (status && typeof status === "object" && "status" in status) {
    const tag = (status as { status: unknown }).status;
    if (typeof tag === "string") return tag as WorkerState;
  }
  return "stopped";
}

/** 已取消/uncertain 的任务不再被 task_failed 覆盖成“任务失败”。 */
const NON_FAILURE_STATUSES = new Set(["cancelled", "uncertain", "cancelling"]);

export function useBackendEvents() {
  const queryClient = useQueryClient();
  useEffect(() => {
    const transport = getTransport();
    if (transport.kind === "demo") return undefined;
    const store = () => useAppStore.getState();
    const on = <T,>(event: string, handler: (payload: T) => void) =>
      transport.listen(event, handler as (payload: unknown) => void);
    const unlisteners = Promise.all([
      on<{ runtime: string; status: unknown }>("worker_status", ({ runtime, status }) =>
        store().setWorkerState(runtime, workerStatusName(status)),
      ),
      on<{ task_id: string; status: TaskStatus }>("task_status", ({ task_id, status }) =>
        store().setTaskStatus(task_id, status),
      ),
      on<{ task_id: string; plan: import("./types").TaskPlan; plan_hash: string }>(
        "plan_ready",
        ({ task_id, plan, plan_hash }) => store().setPendingPlan(task_id, { plan, hash: plan_hash }),
      ),
      on<{ task_id: string; question: string; options: string[] }>(
        "task_question",
        ({ task_id, question, options }) => store().setPendingQuestion(task_id, { question, options }),
      ),
      on<{ task_id: string; step_id: string }>("step_started", ({ task_id, step_id }) =>
        store().setStepState(task_id, step_id, "running"),
      ),
      on<{ task_id: string; step_id: string; message: string }>(
        "step_progress",
        ({ task_id, step_id, message }) => store().setStepState(task_id, step_id, "running", message),
      ),
      on<{ task_id: string; result: { step_id: string } }>(
        "step_completed",
        ({ task_id, result }) => store().setStepState(task_id, result.step_id, "completed"),
      ),
      on<{ task_id: string; token: string }>("assistant_token", ({ task_id, token }) =>
        store().queueAssistantToken(task_id, token),
      ),
      on<{ task_id: string; report: string }>("task_completed", ({ task_id, report }) => {
        const state = store();
        const conversationId = state.taskConversations[task_id];
        state.finishAssistant(task_id, report);
        state.setTaskStatus(task_id, "completed");
        state.clearPending(task_id);
        if (conversationId) void queryClient.invalidateQueries({ queryKey: ["messages", conversationId] });
      }),
      on<{ task_id: string; message: string; uncertain_outputs?: string[] }>(
        "task_failed",
        ({ task_id, message }) => {
          const state = store();
          const current = state.tasks[task_id]?.status;
          if (current && NON_FAILURE_STATUSES.has(current)) {
            // 取消/uncertain 的终态由 task_status 事件表达，不追加失败文案。
            state.finishAssistant(task_id, "");
            state.clearPending(task_id);
            return;
          }
          // 失败文案走合并窗口：直接 append 会排在缓冲 token 之前造成乱序（审查 M3）。
          state.queueAssistantToken(task_id, `\n\n> 任务失败：${message}`);
          state.finishAssistant(task_id, "");
          state.setTaskStatus(task_id, "failed");
          state.clearPending(task_id);
        },
      ),
      // HTTP 模式断线重连成功后：事件断档期间的状态靠全量刷新追平。
      on<unknown>("transport_ready", () => {
        void queryClient.invalidateQueries();
      }),
    ]);
    return () => {
      void unlisteners.then((items) => items.forEach((unlisten) => unlisten()));
    };
  }, [queryClient]);
}
