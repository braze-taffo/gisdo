import { create } from "zustand";
import type { BootstrapPayload, Conversation, Project, Settings, TaskPlan, TaskRecord, UiMessage, WorkerState } from "./types";
import { newId } from "./lib";

const RUNNING_STATUSES = new Set(["planning", "running", "awaiting_approval", "needs_input", "cancelling"]);
/** 流式 token 的合并窗口：高频 token 逐条写入会造成 O(n²) 的数组复制与 Markdown 重解析。 */
const TOKEN_FLUSH_MS = 80;

/**
 * 按 task 聚合 token，窗口到期一次性 flush 进 store。
 * 切走的会话不丢弃：条目保留在缓冲里，切回时一次性落地——
 * 否则流式期间切会话再切回，内容只剩 token 尾巴（审查 M2）。
 */
const tokenBuffers = new Map<string, { text: string; timer?: ReturnType<typeof setTimeout>; ended?: boolean; finalText?: string }>();

function flushTokens(taskId: string) {
  const entry = tokenBuffers.get(taskId);
  if (!entry) return;
  const state = useAppStore.getState();
  // 不在当前视图：保留缓冲等切回，但停掉定时器避免空转。
  if (!state.taskInView(taskId)) {
    if (entry.timer) clearTimeout(entry.timer);
    entry.timer = undefined;
    return;
  }
  tokenBuffers.delete(taskId);
  if (entry.timer) clearTimeout(entry.timer);
  if (entry.text) useAppStore.getState().appendAssistantToken(taskId, entry.text);
}

/** zustand 响应式选择器：布尔结果才能正确触发重渲染（审查 H3-3）。 */
export function selectConversationRunning(state: AppStore): boolean {
  return Object.entries(state.taskConversations).some(([taskId, conversationId]) => {
    if (conversationId !== state.activeConversationId) return false;
    const status = state.tasks[taskId]?.status;
    return Boolean(status && RUNNING_STATUSES.has(status));
  });
}

export function selectActiveConversationPending(
  state: AppStore,
): PendingPlan | undefined {
  for (const [taskId, pending] of Object.entries(state.pendingPlans)) {
    if (state.taskConversations[taskId] === state.activeConversationId) {
      return pending;
    }
  }
  return undefined;
}

export function selectActiveConversationQuestion(
  state: AppStore,
): PendingQuestion | undefined {
  for (const [taskId, pending] of Object.entries(state.pendingQuestions)) {
    if (state.taskConversations[taskId] === state.activeConversationId) {
      return pending;
    }
  }
  return undefined;
}

/** 返回当前会话中正在运行的任务 ID（优先）或最近绑定的活跃任务 ID。 */
export function selectActiveConversationTaskId(state: AppStore): string | undefined {
  const entries = Object.entries(state.taskConversations).filter(
    ([, conversationId]) => conversationId === state.activeConversationId,
  );
  const running = entries.find(([taskId]) => {
    const status = state.tasks[taskId]?.status;
    return Boolean(status && RUNNING_STATUSES.has(status));
  });
  if (running) return running[0];
  if (state.activeTaskId && state.taskConversations[state.activeTaskId] === state.activeConversationId) {
    return state.activeTaskId;
  }
  return entries[entries.length - 1]?.[0];
}

interface PendingPlan {
  taskId: string;
  plan: TaskPlan;
  hash: string;
}
interface PendingQuestion {
  taskId: string;
  question: string;
  options: string[];
}

interface AppStore {
  boot?: BootstrapPayload;
  settings?: Settings;
  projects: Project[];
  conversations: Conversation[];
  activeProjectId?: string;
  activeConversationId?: string;
  activeTaskId?: string;
  /** taskId -> conversationId：流式 token 只应写入任务所属的会话视图。 */
  taskConversations: Record<string, string | undefined>;
  tasks: Record<string, TaskRecord>;
  messages: UiMessage[];
  /** 待确认计划/提问按任务键控：并发任务互相覆盖会让确认入口永久丢失（审查 H3-2）。 */
  pendingPlans: Record<string, PendingPlan>;
  pendingQuestions: Record<string, PendingQuestion>;
  currentPlan?: TaskPlan;
  /** 按任务记录的实时进度日志（数据扫描、文档读取、规划重试等）。 */
  taskLogs: Record<string, string[]>;
  /** 步骤状态以 `${taskId}:${stepId}` 为键——LLM 生成的 step_1 跨任务必然撞名。 */
  stepStates: Record<string, { status: "pending" | "running" | "completed"; message?: string }>;
  /** 会话最后一次流式收尾时间：DB 快照只有比它新才允许应用（审查 M14）。 */
  lastStreamEndedAt: Record<string, number>;
  workerStates: Record<string, WorkerState>;
  setBootstrap: (boot: BootstrapPayload) => void;
  setConversations: (items: Conversation[]) => void;
  setActiveProject: (id?: string) => void;
  setActiveConversation: (id?: string) => void;
  /** 首条消息自动建会话时绑定到视图，但保留当前乐观写入的消息列表。 */
  attachConversation: (conversation: Conversation) => void;
  removeProject: (id: string) => void;
  removeConversation: (id: string) => void;
  addMessage: (message: Omit<UiMessage, "id">) => string;
  setMessages: (messages: UiMessage[]) => void;
  /** 流式 token 是否属于当前会话；不属于时丢弃（切走会话后不再串台）。 */
  taskInView: (taskId: string) => boolean;
  appendAssistantToken: (taskId: string, token: string) => void;
  /** 事件监听入口：token 进入 80ms 合并窗口，到期批量写入。 */
  queueAssistantToken: (taskId: string, token: string) => void;
  finishAssistant: (taskId: string, fallback: string) => void;
  setTask: (task: TaskRecord) => void;
  setTaskStatus: (taskId: string, status: TaskRecord["status"]) => void;
  bindTask: (taskId: string, conversationId: string | undefined) => void;
  appendTaskLog: (taskId: string, line: string) => void;
  setPendingPlan: (taskId: string, pending?: Omit<PendingPlan, "taskId">) => void;
  setPendingQuestion: (taskId: string, pending?: Omit<PendingQuestion, "taskId">) => void;
  clearPending: (taskId: string) => void;
  setStepState: (taskId: string, stepId: string, status: "pending" | "running" | "completed", message?: string) => void;
  setWorkerState: (runtime: string, status: WorkerState) => void;
  setSettings: (settings: Settings) => void;
}

export const useAppStore = create<AppStore>((set, get) => ({
  projects: [], conversations: [], tasks: {}, messages: [], stepStates: {}, taskConversations: {},
  pendingPlans: {}, pendingQuestions: {}, taskLogs: {}, lastStreamEndedAt: {},
  workerStates: { pro: "stopped", arcmap: "stopped" },
  setBootstrap: (boot) => set((state) => {
    const keepProject = state.activeProjectId && boot.projects.some((p) => p.id === state.activeProjectId);
    const defaultProject = boot.projects.find((p) => !p.archived) ?? boot.projects[0];
    return {
      boot,
      settings: boot.settings,
      projects: boot.projects,
      activeProjectId: keepProject ? state.activeProjectId : defaultProject?.id,
      workerStates:
        boot.worker_statuses && Object.keys(boot.worker_statuses).length > 0
          ? { ...boot.worker_statuses }
          : state.workerStates,
    };
  }),
  // 用户停在旧会话时，任何一次列表 refetch 都不许把 TA 踢回最新会话（审查 H3-1）。
  setConversations: (conversations) => set((state) => {
    const keep =
      state.activeConversationId &&
      conversations.some((item) => item.id === state.activeConversationId);
    const fallback = conversations.find((item) => !item.archived) ?? conversations[0];
    return {
      conversations,
      activeConversationId: keep ? state.activeConversationId : fallback?.id,
    };
  }),
  setActiveProject: (activeProjectId) => set({ activeProjectId, activeConversationId: undefined, conversations: [], messages: [] }),
  attachConversation: (conversation) => set((state) => ({
    activeConversationId: conversation.id,
    conversations: [conversation, ...state.conversations.filter((item) => item.id !== conversation.id)],
  })),
  removeProject: (id) => set((state) => {
    const projects = state.projects.filter((project) => project.id !== id);
    if (state.activeProjectId !== id) return { projects };
    const nextProject = projects.find((project) => !project.archived) ?? projects[0];
    return {
      projects,
      activeProjectId: nextProject?.id,
      activeConversationId: undefined,
      conversations: [],
      messages: [],
    };
  }),
  removeConversation: (id) => set((state) => {
    const conversations = state.conversations.filter((item) => item.id !== id);
    if (state.activeConversationId !== id) return { conversations };
    const nextConversation = conversations.find((item) => !item.archived) ?? conversations[0];
    return {
      conversations,
      activeConversationId: nextConversation?.id,
      messages: [],
    };
  }),
  setActiveConversation: (activeConversationId) => {
    set({ activeConversationId, messages: [] });
    // 切回会话：把该会话任务在切走期间积累的 token/最终文本一次性落地。
    const state = get();
    for (const [taskId, conversationId] of Object.entries(state.taskConversations)) {
      if (conversationId !== activeConversationId) continue;
      const entry = tokenBuffers.get(taskId);
      if (!entry) continue;
      if (entry.ended) {
        tokenBuffers.delete(taskId);
        if (entry.timer) clearTimeout(entry.timer);
        const text = entry.text + (entry.finalText ?? "");
        if (text) state.appendAssistantToken(taskId, text);
        useAppStore.setState((current) => {
          const id = `assistant-${taskId}`;
          const messages = [...current.messages];
          const index = messages.findIndex((message) => message.id === id);
          if (index >= 0) messages[index] = { ...messages[index], streaming: false };
          return { messages };
        });
      } else {
        flushTokens(taskId);
      }
    }
  },
  addMessage: (message) => { const id = newId(); set({ messages: [...get().messages, { ...message, id }] }); return id; },
  setMessages: (messages) => set({ messages }),
  taskInView: (taskId) => {
    const state = get();
    return state.taskConversations[taskId] === undefined || state.taskConversations[taskId] === state.activeConversationId;
  },
  appendAssistantToken: (taskId, token) => set((state) => {
    if (!state.taskInView(taskId)) return {};
    const existingIndex = state.messages.findIndex((message) => message.id === `assistant-${taskId}`);
    if (existingIndex < 0) return { messages: [...state.messages, { id: `assistant-${taskId}`, role: "assistant", content: token, streaming: true }] };
    const messages = [...state.messages];
    messages[existingIndex] = { ...messages[existingIndex], content: messages[existingIndex].content + token, streaming: true };
    return { messages };
  }),
  queueAssistantToken: (taskId, token) => {
    // 始终积累缓冲（切走的会话切回后靠它恢复内容），仅在视图内才落 store。
    const entry = tokenBuffers.get(taskId);
    if (entry) {
      entry.text += token;
      return;
    }
    tokenBuffers.set(taskId, {
      text: token,
      timer: setTimeout(() => flushTokens(taskId), TOKEN_FLUSH_MS),
    });
  },
  finishAssistant: (taskId, fallback) => {
    // 收尾前把合并窗口里的剩余 token 全部落盘，避免最后一段被吞。
    flushTokens(taskId);
    const conversationId = get().taskConversations[taskId];
    set((state) => {
      if (!state.taskInView(taskId)) {
        // 切走的会话：最终文本进缓冲，setActiveConversation 时落地。
        const entry = tokenBuffers.get(taskId);
        if (entry) {
          entry.ended = true;
          entry.finalText = fallback;
        }
        return {};
      }
      const updates: Partial<AppStore> = {};
      if (conversationId) {
        updates.lastStreamEndedAt = { ...state.lastStreamEndedAt, [conversationId]: Date.now() };
      }
      const id = `assistant-${taskId}`;
      const existing = state.messages.findIndex((message) => message.id === id);
      if (existing < 0) {
        // 没有流式气泡且无兜底文本（如纯取消）时不要产生空气泡（审查 M3）。
        if (!fallback) return updates;
        return { ...updates, messages: [...state.messages, { id, role: "assistant", content: fallback, streaming: false }] };
      }
      const messages = [...state.messages]; messages[existing] = { ...messages[existing], streaming: false };
      return { ...updates, messages };
    });
  },
  setTask: (task) => set((state) => ({ tasks: { ...state.tasks, [task.id]: task }, activeTaskId: task.id })),
  setTaskStatus: (taskId, status) => set((state) => {
    // 终态保留 activeTaskId：任务完成后检查结果时检查器不该立刻清空。
    const task = (state.tasks[taskId] ?? { id: taskId, goal: "", created_at: "", updated_at: "" }) as TaskRecord;
    return { tasks: { ...state.tasks, [taskId]: { ...task, status } }, activeTaskId: state.activeTaskId ?? taskId };
  }),
  bindTask: (taskId, conversationId) => set((state) => ({
    taskConversations: { ...state.taskConversations, [taskId]: conversationId },
    activeTaskId: taskId,
  })),
  appendTaskLog: (taskId, line) => set((state) => {
    const trimmed = line.trim();
    if (!trimmed) return {};
    const existing = state.taskLogs[taskId] ?? [];
    const next = [...existing, trimmed].slice(-30);
    return { taskLogs: { ...state.taskLogs, [taskId]: next } };
  }),
  setPendingPlan: (taskId, pending) => set((state) => {
    const pendingPlans = { ...state.pendingPlans };
    if (pending) pendingPlans[taskId] = { taskId, ...pending };
    else delete pendingPlans[taskId];
    return { pendingPlans, currentPlan: pending?.plan ?? state.currentPlan };
  }),
  setPendingQuestion: (taskId, pending) => set((state) => {
    const pendingQuestions = { ...state.pendingQuestions };
    if (pending) pendingQuestions[taskId] = { taskId, ...pending };
    else delete pendingQuestions[taskId];
    return { pendingQuestions };
  }),
  clearPending: (taskId) => set((state) => {
    const pendingPlans = { ...state.pendingPlans };
    const pendingQuestions = { ...state.pendingQuestions };
    delete pendingPlans[taskId];
    delete pendingQuestions[taskId];
    return { pendingPlans, pendingQuestions };
  }),
  setStepState: (taskId, stepId, status, message) => set((state) => ({
    stepStates: { ...state.stepStates, [`${taskId}:${stepId}`]: { status, message } },
  })),
  setWorkerState: (runtime, status) => set((state) => ({ workerStates: { ...state.workerStates, [runtime]: status } })),
  setSettings: (settings) => set({ settings }),
}));

export { RUNNING_STATUSES };
