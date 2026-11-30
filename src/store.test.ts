import { beforeEach, describe, expect, it } from "vitest";
import {
  selectActiveConversationPending,
  selectConversationRunning,
  useAppStore,
} from "./store";

describe("assistant streaming is conversation-scoped", () => {
  beforeEach(() => {
    useAppStore.setState({
      messages: [],
      tasks: {},
      taskConversations: {},
      pendingPlans: {},
      pendingQuestions: {},
      stepStates: {},
      lastStreamEndedAt: {},
      activeConversationId: "conversation-a",
      activeTaskId: undefined,
    });
  });

  it("appends tokens for a task bound to the active conversation", () => {
    useAppStore.getState().bindTask("task-1", "conversation-a");
    useAppStore.getState().appendAssistantToken("task-1", "从化");
    useAppStore.getState().appendAssistantToken("task-1", "边界");
    const messages = useAppStore.getState().messages;
    expect(messages).toHaveLength(1);
    expect(messages[0].content).toBe("从化边界");
  });

  it("buffers tokens after switching away and restores on switch back", () => {
    useAppStore.getState().bindTask("task-1", "conversation-a");
    // 视图内：token 进合并缓冲（无 timer 等待，直接落地由 flush 触发）。
    useAppStore.getState().queueAssistantToken("task-1", "第一段");
    useAppStore.getState().setActiveConversation("conversation-b");
    // 切走后继续收 token：只积累，不进当前视图。
    useAppStore.getState().queueAssistantToken("task-1", "第二段");
    expect(useAppStore.getState().messages).toHaveLength(0);
    // 切回：缓冲内容应恢复为一条流式消息。
    useAppStore.getState().setActiveConversation("conversation-a");
    const messages = useAppStore.getState().messages;
    expect(messages).toHaveLength(1);
    expect(messages[0].content).toContain("第一段");
    expect(messages[0].content).toContain("第二段");
  });

  it("final report survives switching away during streaming", () => {
    useAppStore.getState().bindTask("task-1", "conversation-a");
    useAppStore.getState().queueAssistantToken("task-1", "部分");
    useAppStore.getState().setActiveConversation("conversation-b");
    useAppStore.getState().finishAssistant("task-1", "最终汇报");
    expect(useAppStore.getState().messages).toHaveLength(0);
    useAppStore.getState().setActiveConversation("conversation-a");
    const messages = useAppStore.getState().messages;
    expect(messages).toHaveLength(1);
    expect(messages[0].content).toBe("部分最终汇报");
    expect(messages[0].streaming).toBe(false);
  });

  it("running state only reflects the active conversation's tasks", () => {
    useAppStore.getState().bindTask("task-a", "conversation-a");
    useAppStore.getState().bindTask("task-b", "conversation-b");
    useAppStore.getState().setTaskStatus("task-b", "running");
    expect(selectConversationRunning(useAppStore.getState())).toBe(false);
    useAppStore.getState().setTaskStatus("task-a", "planning");
    expect(selectConversationRunning(useAppStore.getState())).toBe(true);
  });

  it("terminal status keeps the task inspectable instead of clearing activeTaskId", () => {
    useAppStore.getState().bindTask("task-1", "conversation-a");
    useAppStore.getState().setTaskStatus("task-1", "completed");
    // 终态保留 activeTaskId：完成后的结果检查不该立刻清空检查器。
    expect(useAppStore.getState().activeTaskId).toBe("task-1");
    expect(selectConversationRunning(useAppStore.getState())).toBe(false);
  });

  it("concurrent tasks keep separate pending plans and step states", () => {
    // 两个会话各有一个任务：待确认计划与步骤状态互不覆盖（审查 H3-2）。
    useAppStore.getState().bindTask("task-a", "conversation-a");
    useAppStore.getState().bindTask("task-b", "conversation-b");
    const planA = { plan: { version: 1, id: "p1", goal: "a", steps: [{ id: "step_1" }], expected_outputs: [] }, hash: "ha" } as never;
    const planB = { plan: { version: 1, id: "p2", goal: "b", steps: [{ id: "step_1" }], expected_outputs: [] }, hash: "hb" } as never;
    useAppStore.getState().setPendingPlan("task-a", planA);
    useAppStore.getState().setPendingPlan("task-b", planB);
    // 同名 step_1 在两个任务下状态独立。
    useAppStore.getState().setStepState("task-a", "step_1", "completed");
    useAppStore.getState().setStepState("task-b", "step_1", "running");
    const state = useAppStore.getState();
    expect(state.stepStates["task-a:step_1"]?.status).toBe("completed");
    expect(state.stepStates["task-b:step_1"]?.status).toBe("running");
    expect(Object.keys(state.pendingPlans)).toHaveLength(2);
    useAppStore.getState().clearPending("task-a");
    expect(Object.keys(useAppStore.getState().pendingPlans)).toEqual(["task-b"]);
  });

  it("conversation refetch no longer kicks the user back to the newest conversation", () => {
    useAppStore.getState().setConversations([
      { id: "conversation-b", title: "新", updated_at: "2" } as never,
      { id: "conversation-a", title: "旧", updated_at: "1" } as never,
    ]);
    expect(useAppStore.getState().activeConversationId).toBe("conversation-a");
    // 活跃会话被删除时才回退到最新。
    useAppStore.getState().setConversations([
      { id: "conversation-b", title: "新", updated_at: "2" } as never,
    ]);
    expect(useAppStore.getState().activeConversationId).toBe("conversation-b");
  });

  it("cancel without streaming produces no empty assistant bubble", () => {
    useAppStore.getState().bindTask("task-1", "conversation-a");
    useAppStore.getState().finishAssistant("task-1", "");
    expect(useAppStore.getState().messages).toHaveLength(0);
  });

  it("attachConversation keeps optimistic message and enables pending plan on first message", () => {
    useAppStore.setState({ activeConversationId: undefined, conversations: [], messages: [] });
    useAppStore.getState().addMessage({ role: "user", content: "裁剪建筑" });
    useAppStore.getState().attachConversation({
      id: "conv-new",
      project_id: "proj-1",
      title: "裁剪建筑",
      created_at: "1",
      updated_at: "1",
    });
    useAppStore.getState().bindTask("task-new", "conv-new");
    useAppStore.getState().setTaskStatus("task-new", "awaiting_approval");
    const plan = { plan: { version: 1, id: "p1", goal: "g", steps: [], expected_outputs: [] }, hash: "h1" } as never;
    useAppStore.getState().setPendingPlan("task-new", plan);
    const state = useAppStore.getState();
    expect(state.messages).toHaveLength(1);
    expect(state.activeConversationId).toBe("conv-new");
    expect(selectConversationRunning(state)).toBe(true);
    // 选择器必须返回稳定引用，避免 Zustand v5 + React 19 触发 #185 无限重渲染。
    expect(selectActiveConversationPending(state)).toBe(selectActiveConversationPending(state));
    expect(selectActiveConversationPending(state)?.taskId).toBe("task-new");
  });

  it("appendTaskLog records live progress lines per task", () => {
    useAppStore.getState().appendTaskLog("task-1", "正在检查 2 个数据位置…");
    useAppStore.getState().appendTaskLog("task-1", "已识别 4 个可用数据集");
    expect(useAppStore.getState().taskLogs["task-1"]).toEqual([
      "正在检查 2 个数据位置…",
      "已识别 4 个可用数据集",
    ]);
  });

  it("removeProject and removeConversation fall back to active non-archived items", () => {
    useAppStore.setState({
      projects: [
        { id: "p1", name: "一", project_dir: "", map_output_dir: "", created_at: "1", archived: false },
        { id: "p2", name: "二", project_dir: "", map_output_dir: "", created_at: "2", archived: true },
        { id: "p3", name: "三", project_dir: "", map_output_dir: "", created_at: "3", archived: false },
      ],
      activeProjectId: "p1",
      conversations: [
        { id: "c1", project_id: "p1", title: "会话1", created_at: "1", updated_at: "1", archived: false },
        { id: "c2", project_id: "p1", title: "会话2", created_at: "2", updated_at: "2", archived: false },
      ],
      activeConversationId: "c1",
      messages: [{ id: "m1", role: "user", content: "hi" }],
    });
    useAppStore.getState().removeConversation("c1");
    expect(useAppStore.getState().activeConversationId).toBe("c2");
    expect(useAppStore.getState().messages).toHaveLength(0);

    useAppStore.getState().removeProject("p1");
    expect(useAppStore.getState().activeProjectId).toBe("p3");
  });
});
