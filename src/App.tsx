import { useEffect, useRef, useState } from "react";
import * as Dialog from "@radix-ui/react-dialog";
import * as ScrollArea from "@radix-ui/react-scroll-area";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Activity,
  Archive,
  ArchiveRestore,
  Blocks,
  Bot,
  Check,
  ChevronDown,
  ChevronRight,
  CircleDot,
  Database,
  FolderKanban,
  FolderOpen,
  Gauge,
  Map,
  Menu,
  MessageSquarePlus,
  MessagesSquare,
  Monitor,
  Moon,
  Plus,
  Send,
  Settings as SettingsIcon,
  ShieldCheck,
  Sparkles,
  Square,
  Sun,
  Trash2,
  Wifi,
  X,
} from "lucide-react";
import { api } from "./api";
import {
  Alert,
  Button,
  Card,
  EmptyState,
  GhostButton,
  Hint,
  Kicker,
  MarkdownMessage,
  Skeleton,
  StatusIcon,
  StatusPill,
  Switch,
  WorkerChip,
} from "./components";
import { useBackendEvents } from "./hooks";
import { cn, shortPath } from "./lib";
import {
  selectActiveConversationPending,
  selectActiveConversationQuestion,
  selectActiveConversationTaskId,
  selectConversationRunning,
  useAppStore,
} from "./store";
import { useTheme } from "./theme";
import type { ThemeMode } from "./theme";
import type { Conversation, Project, RuntimeConfig, Settings, TaskPlan } from "./types";

type Section = "agent" | "projects" | "runtime" | "settings";

const isEmbeddedPro =
  typeof window !== "undefined" &&
  new URLSearchParams(window.location.search).get("embed") === "pro";

export default function App() {
  useBackendEvents();
  const boot = useQuery({ queryKey: ["bootstrap"], queryFn: api.bootstrap });
  const setBootstrap = useAppStore((s) => s.setBootstrap);
  useEffect(() => {
    if (boot.data) setBootstrap(boot.data);
  }, [boot.data, setBootstrap]);
  if (boot.isLoading) return <LaunchScreen />;
  if (boot.error) return <FatalScreen message={String(boot.error)} />;
  return <Workspace />;
}

function LaunchScreen() {
  return (
    <main className="grid min-h-screen place-items-center bg-app text-fg">
      <div className="text-center">
        <div className="mx-auto mb-5 grid h-16 w-16 place-items-center rounded-2xl bg-accent text-accent-fg shadow-md">
          <Map className="h-8 w-8" />
        </div>
        <h1 className="text-2xl font-semibold tracking-tight">GISdo</h1>
        <p className="mt-2 animate-pulse text-sm text-fg-3">正在打开本地工作台…</p>
      </div>
    </main>
  );
}

function FatalScreen({ message }: { message: string }) {
  return (
    <main className="grid min-h-screen place-items-center bg-app p-8 text-fg">
      <Card className="max-w-xl p-8">
        <Kicker>启动失败</Kicker>
        <h1 className="text-2xl font-semibold">无法打开 GISdo</h1>
        <p className="mt-4 break-words text-sm leading-7 text-fg-2">{message}</p>
      </Card>
    </main>
  );
}

function Workspace() {
  const [section, setSection] = useState<Section>("agent");
  const [drawerOpen, setDrawerOpen] = useState(false);
  return (
    <div className="relative flex h-screen min-h-0 overflow-hidden bg-app text-fg">
      {!isEmbeddedPro && <NavRail section={section} setSection={setSection} />}
      {!isEmbeddedPro && (
        <div className="hidden lg:flex">
          <ProjectSidebar />
        </div>
      )}
      {drawerOpen && (
        <div className="fixed inset-0 z-40 flex bg-black/40 backdrop-blur-[1px]">
          <div className="flex h-full max-w-[85vw] bg-surface-2 shadow-xl">
            <ProjectSidebar onSelect={() => setDrawerOpen(false)} />
          </div>
          <button
            type="button"
            aria-label="关闭侧边栏"
            className="flex-1"
            onClick={() => setDrawerOpen(false)}
          />
        </div>
      )}
      <div className="flex min-w-0 flex-1 flex-col">
        <TopBar
          section={section}
          setSection={setSection}
          onToggleDrawer={() => setDrawerOpen((v) => !v)}
        />
        {section === "agent" && <AgentWorkspace onOpenSettings={() => setSection("settings")} />}
        {section === "projects" && <ProjectsView onOpenAgent={() => setSection("agent")} />}
        {section === "runtime" && <RuntimeView />}
        {section === "settings" && <SettingsView />}
      </div>
    </div>
  );
}

const NAV_ITEMS = [
  ["agent", Bot, "Agent"],
  ["projects", FolderKanban, "项目"],
  ["runtime", Gauge, "运行时"],
  ["settings", SettingsIcon, "设置"],
] as const;

function NavRail({
  section,
  setSection,
}: {
  section: Section;
  setSection: (value: Section) => void;
}) {
  return (
    <aside className="hidden w-[76px] shrink-0 flex-col items-center border-r border-line/80 bg-surface-2 py-5 lg:flex">
      <div className="mb-8 grid h-10 w-10 place-items-center rounded-xl bg-accent text-accent-fg shadow-sm">
        <Map className="h-5 w-5" />
      </div>
      <nav className="flex flex-1 flex-col gap-1.5">
        {NAV_ITEMS.map(([id, Icon, label]) => (
          <Hint key={id} label={label}>
            <button
              onClick={() => setSection(id)}
              className={cn(
                "flex w-14 flex-col items-center gap-1.5 rounded-xl py-2.5 text-[11px] font-medium text-fg-3 transition hover:bg-fg/[.05] hover:text-fg",
                section === id && "bg-accent/10 text-accent hover:bg-accent/15 hover:text-accent",
              )}
            >
              <Icon className="h-[19px] w-[19px]" />
              <span>{label}</span>
            </button>
          </Hint>
        ))}
      </nav>
      <Hint label="应用在线" side="left">
        <div className="h-2 w-2 rounded-full bg-success" />
      </Hint>
    </aside>
  );
}

function ProjectSidebar({ onSelect }: { onSelect?: () => void }) {
  const projects = useAppStore((s) => s.projects);
  const activeProjectId = useAppStore((s) => s.activeProjectId);
  const activeConversationId = useAppStore((s) => s.activeConversationId);
  const setActiveProject = useAppStore((s) => s.setActiveProject);
  const setActiveConversation = useAppStore((s) => s.setActiveConversation);
  const removeProject = useAppStore((s) => s.removeProject);
  const removeConversation = useAppStore((s) => s.removeConversation);
  const setMessages = useAppStore((s) => s.setMessages);
  const setConversations = useAppStore((s) => s.setConversations);
  const conversations = useAppStore((s) => s.conversations);
  const [showArchivedProjects, setShowArchivedProjects] = useState(false);
  const [showArchivedConversations, setShowArchivedConversations] = useState(false);
  const [pendingDelete, setPendingDelete] = useState<
    | { kind: "project"; item: Project }
    | { kind: "conversation"; item: Conversation }
    | null
  >(null);
  const [actionError, setActionError] = useState("");
  const queryClient = useQueryClient();
  const conversationsQuery = useQuery({
    queryKey: ["conversations", activeProjectId],
    queryFn: () => api.listConversations(activeProjectId!),
    enabled: Boolean(activeProjectId),
  });
  const messagesQuery = useQuery({
    queryKey: ["messages", activeConversationId],
    queryFn: () => api.listMessages(activeConversationId!),
    enabled: Boolean(activeConversationId),
  });
  useEffect(() => {
    if (conversationsQuery.data) setConversations(conversationsQuery.data);
  }, [conversationsQuery.data, setConversations]);
  const streaming = useAppStore((s) => s.messages.some((message) => message.streaming));
  const conversationRunning = useAppStore(selectConversationRunning);
  useEffect(() => {
    // 流式输出或任务进行中不用旧数据库快照覆盖本地消息：执行中只有用户消息落库，
    // 覆盖会把刚发送的乐观消息或正在生成的气泡抹掉。
    if (!messagesQuery.data || streaming) return;
    if (conversationRunning && messagesQuery.data.length === 0) return;
    // 快照必须新于最后一次流式收尾：完成瞬间旧缓存还在途，应用它会把
    // 刚完成的回复抹掉（审查 M14）。
    const endedAt = useAppStore.getState().lastStreamEndedAt[activeConversationId ?? ""] ?? 0;
    if ((messagesQuery.dataUpdatedAt ?? 0) < endedAt) return;
    setMessages(messagesQuery.data.map(({ id, role, content }) => ({ id, role, content })));
  }, [
    messagesQuery.data,
    messagesQuery.dataUpdatedAt,
    streaming,
    conversationRunning,
    activeConversationId,
    setMessages,
  ]);
  const createConversation = useMutation({
    mutationFn: () => api.createConversation(activeProjectId!),
    onSuccess: async (conversation) => {
      await queryClient.invalidateQueries({ queryKey: ["conversations", activeProjectId] });
      setActiveConversation(conversation.id);
      onSelect?.();
    },
    onError: () => setActiveConversation(undefined),
  });
  const archiveProject = useMutation({
    mutationFn: ({ id, archived }: { id: string; archived: boolean }) =>
      api.archiveProject(id, archived),
    onSuccess: async () => {
      setActionError("");
      await queryClient.invalidateQueries({ queryKey: ["bootstrap"] });
    },
    onError: (reason) => setActionError(String(reason)),
  });
  const deleteProject = useMutation({
    mutationFn: (id: string) => api.deleteProject(id),
    onSuccess: async (_, id) => {
      setActionError("");
      removeProject(id);
      setPendingDelete(null);
      await queryClient.invalidateQueries({ queryKey: ["bootstrap"] });
    },
    onError: (reason) => setActionError(String(reason)),
  });
  const archiveConversation = useMutation({
    mutationFn: ({ id, archived }: { id: string; archived: boolean }) =>
      api.archiveConversation(activeProjectId!, id, archived),
    onSuccess: async () => {
      setActionError("");
      await queryClient.invalidateQueries({ queryKey: ["conversations", activeProjectId] });
    },
    onError: (reason) => setActionError(String(reason)),
  });
  const deleteConversation = useMutation({
    mutationFn: (id: string) => api.deleteConversation(id),
    onSuccess: async (_, id) => {
      setActionError("");
      removeConversation(id);
      setPendingDelete(null);
      await queryClient.invalidateQueries({ queryKey: ["conversations", activeProjectId] });
    },
    onError: (reason) => setActionError(String(reason)),
  });

  const activeProjects = projects.filter((p) => !p.archived);
  const archivedProjects = projects.filter((p) => p.archived);
  const activeConversations = conversations.filter((c) => !c.archived);
  const archivedConversations = conversations.filter((c) => c.archived);

  function renderProjectRow(project: Project) {
    const isArchived = Boolean(project.archived);
    return (
      <div
        key={project.id}
        className={cn(
          "group flex items-center gap-1 rounded-xl px-2 py-1.5 text-sm text-fg-2 transition hover:bg-fg/[.05] hover:text-fg",
          activeProjectId === project.id && "bg-fg/[.07] font-medium text-fg",
          isArchived && "opacity-70",
        )}
      >
        <button
          type="button"
          onClick={() => setActiveProject(project.id)}
          className="flex min-w-0 flex-1 items-center gap-2 py-1 text-left"
        >
          <Database className="h-4 w-4 shrink-0 text-accent/80" />
          <span className="min-w-0 flex-1 truncate">{project.name}</span>
        </button>
        <div className="flex shrink-0 items-center gap-0.5 opacity-0 transition group-hover:opacity-100 focus-within:opacity-100">
          <button
            type="button"
            title={isArchived ? "恢复项目" : "归档项目"}
            aria-label={isArchived ? "恢复项目" : "归档项目"}
            onClick={(event) => {
              event.stopPropagation();
              archiveProject.mutate({ id: project.id, archived: !isArchived });
            }}
            className="rounded-md p-1 text-fg-3 transition hover:bg-fg/[.08] hover:text-fg"
          >
            {isArchived ? <ArchiveRestore className="h-3.5 w-3.5" /> : <Archive className="h-3.5 w-3.5" />}
          </button>
          <button
            type="button"
            title="删除项目"
            aria-label="删除项目"
            onClick={(event) => {
              event.stopPropagation();
              setPendingDelete({ kind: "project", item: project });
            }}
            className="rounded-md p-1 text-fg-3 transition hover:bg-danger-subtle hover:text-danger"
          >
            <Trash2 className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>
    );
  }

  function renderConversationRow(conversation: Conversation) {
    const isArchived = Boolean(conversation.archived);
    return (
      <div
        key={conversation.id}
        className={cn(
          "group flex items-center gap-1 rounded-xl px-2 py-1.5 text-xs leading-5 text-fg-2 transition hover:bg-fg/[.05] hover:text-fg",
          activeConversationId === conversation.id && "bg-accent/[.08] font-medium text-fg",
          isArchived && "opacity-70",
        )}
      >
        <button
          type="button"
          onClick={() => {
            setActiveConversation(conversation.id);
            onSelect?.();
          }}
          className="min-w-0 flex-1 py-1 pl-1 text-left"
        >
          <div className="line-clamp-2">{conversation.title}</div>
        </button>
        <div className="flex shrink-0 items-center gap-0.5 opacity-0 transition group-hover:opacity-100 focus-within:opacity-100">
          <button
            type="button"
            title={isArchived ? "恢复会话" : "归档会话"}
            aria-label={isArchived ? "恢复会话" : "归档会话"}
            onClick={(event) => {
              event.stopPropagation();
              archiveConversation.mutate({ id: conversation.id, archived: !isArchived });
            }}
            className="rounded-md p-1 text-fg-3 transition hover:bg-fg/[.08] hover:text-fg"
          >
            {isArchived ? <ArchiveRestore className="h-3.5 w-3.5" /> : <Archive className="h-3.5 w-3.5" />}
          </button>
          <button
            type="button"
            title="删除会话"
            aria-label="删除会话"
            onClick={(event) => {
              event.stopPropagation();
              setPendingDelete({ kind: "conversation", item: conversation });
            }}
            className="rounded-md p-1 text-fg-3 transition hover:bg-danger-subtle hover:text-danger"
          >
            <Trash2 className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>
    );
  }

  return (
    <aside className="flex w-[260px] shrink-0 flex-col border-r border-line/80 bg-surface-2">
      <div className="border-b border-line/70 px-4 py-4">
        <div className="flex items-center justify-between">
          <div>
            <Kicker>Workspace</Kicker>
            <div className="text-sm font-semibold">项目与会话</div>
          </div>
          <Hint label="新建会话">
            <GhostButton
              className="h-8 w-8 p-0"
              aria-label="新建会话"
              onClick={() => createConversation.mutate()}
              disabled={!activeProjectId}
            >
              <MessageSquarePlus className="h-4 w-4" />
            </GhostButton>
          </Hint>
        </div>
      </div>
      <ScrollArea.Root className="min-h-0 flex-1">
        <ScrollArea.Viewport className="h-full w-full p-3 [&>div]:!block">
          {actionError && (
            <Alert tone="error" className="mb-3">
              {actionError}
            </Alert>
          )}
          {projects.length === 0 ? (
            <EmptyState
              icon={<FolderOpen className="h-5 w-5" />}
              title="还没有项目"
              hint="发送首条消息时会自动创建默认工作区，也可在「项目」页新建"
              className="border-0 py-6"
            />
          ) : (
            <div className="space-y-1">
              {activeProjects.map(renderProjectRow)}
              {archivedProjects.length > 0 && (
                <div className="pt-1">
                  <button
                    type="button"
                    onClick={() => setShowArchivedProjects((v) => !v)}
                    className="flex w-full items-center gap-1.5 rounded-lg px-2 py-1 text-[11px] font-medium text-fg-3 transition hover:bg-fg/[.04] hover:text-fg-2"
                  >
                    {showArchivedProjects ? (
                      <ChevronDown className="h-3.5 w-3.5" />
                    ) : (
                      <ChevronRight className="h-3.5 w-3.5" />
                    )}
                    已归档项目（{archivedProjects.length}）
                  </button>
                  {showArchivedProjects && (
                    <div className="mt-1 space-y-1">{archivedProjects.map(renderProjectRow)}</div>
                  )}
                </div>
              )}
            </div>
          )}
          <div className="my-4 h-px bg-line/70" />
          <div className="mb-2 px-3 text-[11px] font-semibold uppercase tracking-[.14em] text-fg-3">
            会话
          </div>
          {conversations.length === 0 ? (
            <div className="flex items-center gap-2.5 rounded-xl border border-dashed border-line px-3 py-4 text-xs leading-5 text-fg-3">
              <MessagesSquare className="h-4 w-4 shrink-0" />
              暂无会话，直接发消息即可开始
            </div>
          ) : (
            <div className="space-y-1">
              {activeConversations.map(renderConversationRow)}
              {archivedConversations.length > 0 && (
                <div className="pt-1">
                  <button
                    type="button"
                    onClick={() => setShowArchivedConversations((v) => !v)}
                    className="flex w-full items-center gap-1.5 rounded-lg px-2 py-1 text-[11px] font-medium text-fg-3 transition hover:bg-fg/[.04] hover:text-fg-2"
                  >
                    {showArchivedConversations ? (
                      <ChevronDown className="h-3.5 w-3.5" />
                    ) : (
                      <ChevronRight className="h-3.5 w-3.5" />
                    )}
                    已归档会话（{archivedConversations.length}）
                  </button>
                  {showArchivedConversations && (
                    <div className="mt-1 space-y-1">
                      {archivedConversations.map(renderConversationRow)}
                    </div>
                  )}
                </div>
              )}
            </div>
          )}
        </ScrollArea.Viewport>
        <ScrollArea.Scrollbar orientation="vertical" className="w-2 p-0.5">
          <ScrollArea.Thumb className="rounded-full bg-line-strong" />
        </ScrollArea.Scrollbar>
      </ScrollArea.Root>
      <div className="border-t border-line/70 p-4 text-[11px] leading-5 text-fg-3">
        项目和任务记录
        <br />
        仅保存在这台电脑
      </div>
      <ConfirmDeleteDialog
        open={Boolean(pendingDelete)}
        onOpenChange={(open) => {
          if (!open) setPendingDelete(null);
        }}
        title={pendingDelete?.kind === "project" ? "删除项目" : "删除会话"}
        description={
          pendingDelete?.kind === "project"
            ? `确定要删除项目「${pendingDelete.item.name}」吗？该操作会清除此项目在 GISdo 内的所有会话与消息记录，不会删除你电脑上的本地 GIS 数据文件。`
            : `确定要删除会话「${pendingDelete?.item.title ?? ""}」及其全部消息记录吗？不会删除任何本地 GIS 数据文件。`
        }
        busy={deleteProject.isPending || deleteConversation.isPending}
        onConfirm={() => {
          if (!pendingDelete) return;
          if (pendingDelete.kind === "project") {
            deleteProject.mutate(pendingDelete.item.id);
          } else {
            deleteConversation.mutate(pendingDelete.item.id);
          }
        }}
      />
    </aside>
  );
}

function TopBar({
  section,
  setSection,
  onToggleDrawer,
}: {
  section: Section;
  setSection: (value: Section) => void;
  onToggleDrawer: () => void;
}) {
  const workerStates = useAppStore((s) => s.workerStates);
  return (
    <header className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-line/80 bg-surface/80 px-3 py-2.5 backdrop-blur-xl sm:px-6 lg:h-16 lg:flex-nowrap">
      <div className="flex min-w-0 items-center gap-2">
        <GhostButton
          className={cn("h-8 w-8 p-0", !isEmbeddedPro && "lg:hidden")}
          aria-label="打开项目与会话"
          onClick={onToggleDrawer}
        >
          <Menu className="h-4 w-4" />
        </GhostButton>
        <div className="min-w-0">
          <div className="flex items-center gap-1.5 text-sm font-semibold">
            <Sparkles className="h-4 w-4 shrink-0 text-accent" />
            <span className="truncate">GISdo 地理处理工作台</span>
          </div>
          {!isEmbeddedPro && (
            <div className="mt-0.5 hidden text-xs text-fg-3 sm:block">
              可直接粘贴路径、路线图或直接提问，我会先勘察数据再规划执行
            </div>
          )}
        </div>
      </div>
      <div className="flex items-center gap-1.5">
        <div className={cn("flex items-center gap-1 rounded-xl border border-line bg-surface-2 p-0.5", !isEmbeddedPro && "lg:hidden")}>
          {NAV_ITEMS.map(([id, Icon, label]) => (
            <button
              key={id}
              onClick={() => setSection(id)}
              title={label}
              className={cn(
                "flex items-center gap-1 rounded-lg px-2 py-1 text-[11px] font-medium text-fg-3 transition hover:text-fg",
                section === id && "bg-surface text-accent shadow-sm",
              )}
            >
              <Icon className="h-3.5 w-3.5" />
              <span className="hidden sm:inline">{label}</span>
            </button>
          ))}
        </div>
        <div className="flex items-center gap-1.5">
          {(() => {
            const entries: Array<[string, import("./types").WorkerState]> = [];
            if (workerStates.pro) entries.push(["Pro", workerStates.pro]);
            if (workerStates.arcmap) entries.push(["ArcMap", workerStates.arcmap]);
            if (entries.length === 0) entries.push(["GIS", "stopped"]);
            // 嵌入 Pro 窄屏模式优先显示已就绪/运行中的引擎；桌面端全部展示。
            const ordered = [...entries].sort(([, a], [, b]) => {
              const rank = (s: import("./types").WorkerState) =>
                s === "ready" ? 0 : s === "busy" || s === "starting" ? 1 : 2;
              return rank(a) - rank(b);
            });
            const visible = isEmbeddedPro ? ordered.slice(0, 1) : entries;
            return visible.map(([label, status], index) => (
              <div key={label} className={index > 0 ? "hidden sm:block" : undefined}>
                <WorkerChip label={label} status={status} />
              </div>
            ));
          })()}
        </div>
      </div>
    </header>
  );
}

function AgentWorkspace({ onOpenSettings }: { onOpenSettings: () => void }) {
  return (
    <main className="flex min-h-0 flex-1">
      <AgentChat onOpenSettings={onOpenSettings} />
      {!isEmbeddedPro && <TaskInspector />}
    </main>
  );
}

function AgentChat({ onOpenSettings }: { onOpenSettings: () => void }) {
  const [input, setInput] = useState("");
  const [error, setError] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const messages = useAppStore((s) => s.messages);
  const settings = useAppStore((s) => s.settings);
  const activeConversationId = useAppStore((s) => s.activeConversationId);
  const activeProjectId = useAppStore((s) => s.activeProjectId);
  const pendingPlan = useAppStore(selectActiveConversationPending);
  const pendingQuestion = useAppStore(selectActiveConversationQuestion);
  const activeTaskId = useAppStore(selectActiveConversationTaskId);
  const activeTask = useAppStore((s) => (activeTaskId ? s.tasks[activeTaskId] : undefined));
  const activeLogs = useAppStore((s) => (activeTaskId ? s.taskLogs[activeTaskId] : undefined));
  const attachConversation = useAppStore((s) => s.attachConversation);
  const bindTask = useAppStore((s) => s.bindTask);
  const setTaskStatus = useAppStore((s) => s.setTaskStatus);
  const addMessage = useAppStore((s) => s.addMessage);
  const queryClient = useQueryClient();

  const bottom = useRef<HTMLDivElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const pinnedToBottom = useRef(true);
  const running = useAppStore(selectConversationRunning);
  const llmUnconfigured = Boolean(settings && (!settings.ai_enabled || !settings.ai_model || !settings.ai_base_url));

  useEffect(() => {
    if (pinnedToBottom.current) bottom.current?.scrollIntoView({ behavior: "smooth", block: "end" });
  }, [messages, pendingPlan, pendingQuestion, activeLogs?.length]);

  async function submit() {
    const goal = input.trim();
    if (!goal || running || submitting) return;
    setSubmitting(true);
    setInput("");
    setError("");
    addMessage({ role: "user", content: goal });
    try {
      let projectId = activeProjectId;
      if (!projectId) {
        // 新用户尚未建项目时自动创建默认工作区，避免首屏卡死在禁用状态。
        const project = await api.createProject("默认工作区", "", settings?.output_root ?? "");
        projectId = project.id;
        useAppStore.setState((state) => ({
          projects: [...state.projects, project],
          activeProjectId: project.id,
        }));
        void queryClient.invalidateQueries({ queryKey: ["bootstrap"] });
      }
      let conversationId = activeConversationId;
      if (!conversationId && projectId) {
        // 首条消息自动建会话并立即绑定到视图（保留已写入的用户消息），
        // 避免 activeConversationId 仍为 undefined 导致计划卡和流式回复全部被吞。
        const conversation = await api.createConversation(projectId, goal.slice(0, 24));
        conversationId = conversation.id;
        attachConversation(conversation);
        void queryClient.invalidateQueries({ queryKey: ["conversations", projectId] });
      }
      const taskId = await api.startTask(conversationId, goal, {
        goal,
        project_id: projectId,
        conversation_id: conversationId,
      });
      bindTask(taskId, conversationId);
      setTaskStatus(taskId, "planning");
    } catch (reason) {
      setError(String(reason));
    } finally {
      setSubmitting(false);
    }
  }

  return (
    <section className="relative flex min-w-0 flex-1 flex-col bg-[radial-gradient(circle_at_50%_-15%,rgb(var(--accent)/.06),transparent_42%)]">
      <div
        ref={scroller}
        className="min-h-0 flex-1 overflow-y-auto"
        onScroll={(event) => {
          const element = event.currentTarget;
          pinnedToBottom.current = element.scrollHeight - element.scrollTop - element.clientHeight < 80;
        }}
      >
        <div
          className={cn(
            "mx-auto flex min-h-full max-w-[940px] flex-col pb-6 pt-6 sm:pt-10",
            isEmbeddedPro ? "px-3" : "px-4 sm:px-6 lg:px-8",
          )}
        >
          {llmUnconfigured && (
            <Alert tone="warning" className="mb-4 items-center justify-between">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span>智能助手尚未完成配置（需开启并填写 Base URL、模型和 API Key）。</span>
                <Button size="sm" variant="outline" onClick={onOpenSettings}>
                  前往设置
                </Button>
              </div>
            </Alert>
          )}
          {messages.length === 0 && !pendingPlan && !pendingQuestion ? (
            <Welcome onPickExample={(text) => setInput(text)} />
          ) : (
            <div className="space-y-6">
              {messages.map((message) => (
                <MarkdownMessage key={message.id} message={message} />
              ))}
              {running && activeTask && !pendingPlan && !pendingQuestion && (
                <LiveActivityCard status={activeTask.status} logs={activeLogs ?? []} />
              )}
              {pendingQuestion && <QuestionCard {...pendingQuestion} />}
              {pendingPlan && (
                <PlanCard
                  plan={pendingPlan.plan}
                  hash={pendingPlan.hash}
                  taskId={pendingPlan.taskId}
                />
              )}
            </div>
          )}
          {error && (
            <Alert tone="error" className="mt-4">
              {error}
            </Alert>
          )}
          <div ref={bottom} />
        </div>
      </div>
      <div
        className={cn(
          "bg-gradient-to-t from-app via-app/95 to-transparent pb-4 pt-3 sm:pb-6 sm:pt-6",
          isEmbeddedPro ? "px-3" : "px-4 sm:px-6 lg:px-8",
        )}
      >
        <div className="mx-auto max-w-[940px]">
          <div className="rounded-2xl border border-line bg-surface p-2 shadow-md transition focus-within:border-accent/40 focus-within:shadow-focus">
            <textarea
              value={input}
              onChange={(event) => setInput(event.target.value)}
              onKeyDown={(event) => {
                if (event.nativeEvent.isComposing) return;
                if (event.key === "Enter" && !event.shiftKey) {
                  event.preventDefault();
                  void submit();
                }
              }}
              placeholder="告诉我想完成什么，可以直接粘贴文件、.gdb 或文件夹路径，也可以直接询问数据情况…"
              disabled={running || submitting}
              rows={2}
              className="max-h-40 min-h-[54px] w-full resize-none bg-transparent px-3 py-2 text-[14px] leading-6 text-fg outline-none placeholder:text-fg-3 disabled:opacity-50 sm:text-[15px]"
            />
            <div className="flex items-center justify-between px-2 pb-1">
              <div className="flex items-center gap-1.5 text-[11px] text-fg-3">
                <Sparkles className="h-3.5 w-3.5 shrink-0" />
                <span className="truncate">
                  {settings?.autonomy_mode === "autonomous"
                    ? "自动查看数据 · 直接执行"
                    : settings?.autonomy_mode === "confirm_every_step"
                      ? "自动查看数据 · 每步确认"
                      : "自动查看数据 · 写操作先确认"}
                </span>
              </div>
              {running ? (
                <GhostButton
                  className="h-8 px-3 text-xs"
                  onClick={() => {
                    const state = useAppStore.getState();
                    const taskId = Object.entries(state.taskConversations).find(
                      ([id, conversationId]) =>
                        conversationId === state.activeConversationId &&
                        ["planning", "running", "awaiting_approval", "needs_input"].includes(
                          state.tasks[id]?.status ?? "",
                        ),
                    )?.[0];
                    if (!taskId) return;
                    api.cancelTask(taskId).catch((reason) => setError(String(reason)));
                  }}
                >
                  <Square className="h-3.5 w-3.5 fill-current" />
                  停止
                </GhostButton>
              ) : (
                <Button
                  size="icon"
                  onClick={() => void submit()}
                  disabled={!input.trim() || submitting}
                  aria-label="发送"
                >
                  <Send className="h-4 w-4" />
                </Button>
              )}
            </div>
          </div>
        </div>
      </div>
    </section>
  );
}

function LiveActivityCard({
  status,
  logs,
}: {
  status: import("./types").TaskStatus;
  logs: string[];
}) {
  const recent = logs.slice(-3);
  return (
    <Card className="border-accent/20 bg-surface p-3.5 shadow-none">
      <div className="flex items-center gap-2.5 text-xs font-medium text-fg">
        <StatusIcon status={status} />
        <span>{statusLabel(status)}</span>
      </div>
      {recent.length > 0 && (
        <div className="mt-2 space-y-1 border-t border-line/60 pt-2 text-[11px] leading-5 text-fg-3">
          {recent.map((line, index) => (
            <div key={`${index}-${line}`} className="truncate" title={line}>
              {line}
            </div>
          ))}
        </div>
      )}
    </Card>
  );
}

function Welcome({ onPickExample }: { onPickExample: (text: string) => void }) {
  const examples = [
    "看看这个目录里有哪些数据，各是什么坐标系和要素数量",
    "把广州建筑投影到 WGS84，再按从化区边界裁剪",
    "给当前道路图层建立 500 米缓冲区并导出到新的 FileGDB",
  ];
  return (
    <div className="my-auto animate-fade-up py-6 sm:py-10">
      <div className="mb-5 flex items-center gap-3.5 sm:mb-7 sm:gap-4">
        <div className="grid h-12 w-12 shrink-0 place-items-center rounded-2xl border border-accent/20 bg-accent/10 sm:h-14 sm:w-14">
          <Blocks className="h-6 w-6 text-accent sm:h-7 sm:w-7" />
        </div>
        <div>
          <Kicker>GISdo Agent</Kicker>
          <h1 className="text-2xl font-semibold leading-tight tracking-[-.02em] sm:text-[32px]">
            今天想完成什么？
          </h1>
        </div>
      </div>
      <p className="max-w-2xl text-xs leading-6 text-fg-2 sm:text-sm sm:leading-7">
        把任务、数据目录（支持 .shp / .gdb / 栅格）或项目路线图交给我即可。我会先勘察数据与坐标系再制定完整流程，并在修改数据前请你确认。
      </p>
      <div className={cn("mt-6 grid gap-2.5 sm:mt-8 sm:gap-3", isEmbeddedPro ? "grid-cols-1" : "md:grid-cols-3")}>
        {examples.map((example) => (
          <button
            key={example}
            type="button"
            onClick={() => onPickExample(example)}
            className="rounded-2xl border border-line/70 bg-surface p-3.5 text-left text-xs leading-6 text-fg-2 transition hover:border-accent/40 hover:bg-accent/[.04] hover:text-fg sm:p-4"
          >
            <CircleDot className="mb-2 h-4 w-4 text-accent/80" />
            {example}
          </button>
        ))}
      </div>
    </div>
  );
}

const EMPTY_LOGS: string[] = [];

function TaskInspector() {
  const activeTaskId = useAppStore(selectActiveConversationTaskId);
  const task = useAppStore((s) => (activeTaskId ? s.tasks[activeTaskId] : undefined));
  const logs = useAppStore((s) => (activeTaskId ? s.taskLogs[activeTaskId] : undefined)) ?? EMPTY_LOGS;
  const pending = useAppStore(selectActiveConversationPending);
  const currentPlan = useAppStore((s) => s.currentPlan);
  const question = useAppStore(selectActiveConversationQuestion);
  return (
    <aside className="hidden w-[330px] shrink-0 border-l border-line/80 bg-surface-2 xl:flex xl:flex-col">
      <div className="border-b border-line/70 p-5">
        <Kicker>Task</Kicker>
        <h2 className="text-sm font-semibold">任务进度</h2>
      </div>
      <div className="min-h-0 flex-1 overflow-auto p-5">
        {!task && !pending && !question ? (
          <EmptyInspector />
        ) : (
          <>
            {task && (
              <div className="mb-4 flex items-center gap-3 rounded-xl border border-line bg-surface p-3 shadow-sm">
                <StatusIcon status={task.status} />
                <div>
                  <div className="text-xs font-semibold">{statusLabel(task.status)}</div>
                  <div className="mt-1 font-mono text-[11px] text-fg-3">{task.id.slice(0, 8)}</div>
                </div>
              </div>
            )}
            {logs.length > 0 && (
              <div className="mb-4 space-y-1 rounded-xl border border-line/70 bg-surface p-3 text-[11px] leading-5 text-fg-3">
                {logs.slice(-6).map((line, idx) => (
                  <div key={`${idx}-${line}`} className="break-words">
                    {line}
                  </div>
                ))}
              </div>
            )}
            {question && <QuestionCard {...question} />}
            {pending ? (
              <PlanCard plan={pending.plan} hash={pending.hash} taskId={pending.taskId} />
            ) : (
              currentPlan && <PlanTimeline plan={currentPlan} taskId={activeTaskId} />
            )}
          </>
        )}
      </div>
      <div className="border-t border-line/70 p-4 text-[11px] leading-5 text-fg-3">
        <div className="flex items-center gap-2">
          <Activity className="h-3.5 w-3.5 text-accent" />
          自动查看输入数据
        </div>
        <div className="mt-1 flex items-center gap-2">
          <ShieldCheck className="h-3.5 w-3.5 text-accent" />
          完成后检查处理结果
        </div>
      </div>
    </aside>
  );
}

function EmptyInspector() {
  return (
    <div className="grid h-full place-items-center text-center">
      <div>
        <Activity className="mx-auto h-8 w-8 text-fg-3/50" />
        <p className="mt-4 text-xs leading-6 text-fg-3">
          任务开始后，这里会显示
          <br />
          计划、依赖和实时进度
        </p>
      </div>
    </div>
  );
}

function PlanCard({ plan, hash, taskId }: { plan: TaskPlan; hash: string; taskId: string }) {
  const setPending = useAppStore((s) => s.setPendingPlan);
  const stepStates = useAppStore((s) => s.stepStates);
  const stepKey = (stepId: string) => `${taskId}:${stepId}`;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  async function approve() {
    setBusy(true);
    setError("");
    try {
      await api.approvePlan(taskId, hash);
      setPending(taskId, undefined);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }
  async function reject() {
    setBusy(true);
    setError("");
    try {
      await api.cancelTask(taskId);
      setPending(taskId, undefined);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }
  return (
    <Card className="border-accent/25 bg-accent/[.04] p-4 shadow-none">
      <div className="flex items-start justify-between">
        <div>
          <div className="text-xs font-semibold text-accent">请确认处理方案</div>
          <div className="mt-1 text-[11px] text-fg-3">共 {plan.steps.length} 个处理步骤</div>
        </div>
        <ShieldCheck className="h-4 w-4 text-accent" />
      </div>
      <div className="mt-4 space-y-2">
        {plan.steps.map((step, index) => (
          <div key={step.id} className="flex gap-3 rounded-lg bg-fg/[.04] p-2.5">
            <span
              className={cn(
                "grid h-5 w-5 shrink-0 place-items-center rounded-md bg-fg/[.07] text-[11px] font-medium text-fg-2",
                stepStates[stepKey(step.id)]?.status === "completed" &&
                  "bg-success-subtle text-success",
              )}
            >
              <span className="grid place-items-center">
                {stepStates[stepKey(step.id)]?.status === "completed" ? (
                  <Check className="h-3 w-3" />
                ) : (
                  index + 1
                )}
              </span>
            </span>
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-1.5">
                <span
                  className={cn(
                    "truncate text-xs font-medium",
                    isDestructiveTool(step.tool) ? "text-warning" : "text-fg",
                  )}
                >
                  {toolLabel(step.tool)}
                </span>
                {isDestructiveTool(step.tool) && (
                  <span className="shrink-0 rounded bg-warning-subtle px-1.5 py-0.5 text-[10px] font-medium text-warning">
                    删除
                  </span>
                )}
              </div>
              <div className="mt-0.5 text-[11px] tracking-wide text-fg-3">
                {step.stage ? `${step.stage} · ` : ""}
                {stepStateLabel(stepStates[stepKey(step.id)]?.status ?? "pending")}
              </div>
              {stepParamPreview(step.params)}
            </div>
          </div>
        ))}
      </div>
      {plan.expected_outputs.length > 0 && (
        <div className="mt-4 rounded-lg border border-line/70 bg-surface p-2.5 text-[11px] leading-5 text-fg-2">
          {plan.expected_outputs.map((path) => (
            <div key={path} title={path}>
              {shortPath(path, 38)}
            </div>
          ))}
        </div>
      )}
      {error && (
        <Alert tone="error" className="mt-3">
          {error}
        </Alert>
      )}
      <div className="mt-4 flex gap-2">
        <GhostButton className="px-3 text-xs" disabled={busy} onClick={() => void reject()}>
          取消
        </GhostButton>
        <Button className="flex-1" disabled={busy} onClick={() => void approve()}>
          {busy ? (
            "正在确认…"
          ) : (
            <>
              <Check className="h-4 w-4" />
              确认并执行
            </>
          )}
        </Button>
      </div>
    </Card>
  );
}

/** 展示每个步骤的输入/输出参数摘要：用户确认前必须能看到将要处理的具体数据。 */
function stepParamPreview(params: Record<string, unknown>) {
  const entries = Object.entries(params)
    .filter(([, value]) => typeof value === "string" || typeof value === "number")
    .slice(0, 3);
  if (entries.length === 0) return null;
  return (
    <div className="mt-1 space-y-0.5 text-[11px] leading-4 text-fg-3">
      {entries.map(([key, value]) => {
        const text = String(value);
        const display = text.length > 42 ? `${text.slice(0, 20)}…${text.slice(-18)}` : text;
        return (
          <div key={key} className="truncate font-mono" title={text}>
            {key}: {display}
          </div>
        );
      })}
    </div>
  );
}

function QuestionCard({
  taskId,
  question,
  options,
}: {
  taskId: string;
  question: string;
  options: string[];
}) {
  const setQuestion = useAppStore((s) => s.setPendingQuestion);
  const [busy, setBusy] = useState(false);
  const [custom, setCustom] = useState("");
  const [error, setError] = useState("");
  async function answer(value: string) {
    const cleaned = value.trim();
    if (!cleaned) return;
    setBusy(true);
    setError("");
    try {
      await api.answerTaskQuestion(taskId, cleaned);
      setQuestion(taskId, undefined);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }
  return (
    <Card className="mb-4 border-warning/30 bg-warning-subtle/60 p-4 shadow-none">
      <div className="text-xs font-semibold text-warning">需要你的选择</div>
      <p className="mt-2 text-xs leading-6 text-fg">{question}</p>
      {options.length > 0 && (
        <div className="mt-3 space-y-2">
          {options.map((option) => (
            <GhostButton
              key={option}
              disabled={busy}
              className="h-auto w-full justify-start bg-surface py-2 text-left text-xs"
              onClick={() => void answer(option)}
            >
              {option}
            </GhostButton>
          ))}
        </div>
      )}
      <div className="mt-3 flex gap-2">
        <input
          className="field h-9 text-xs"
          value={custom}
          onChange={(event) => setCustom(event.target.value)}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing) return;
            if (event.key === "Enter" && custom.trim() && !busy) {
              event.preventDefault();
              void answer(custom);
            }
          }}
          placeholder="输入答案并按回车提交"
        />
        <Button
          size="sm"
          className="px-3"
          disabled={!custom.trim() || busy}
          onClick={() => void answer(custom)}
        >
          <Send className="h-3.5 w-3.5" />
        </Button>
      </div>
      {error && (
        <Alert tone="error" className="mt-3">
          {error}
        </Alert>
      )}
    </Card>
  );
}

function PlanTimeline({ plan, taskId }: { plan: TaskPlan; taskId?: string }) {
  const stepStates = useAppStore((s) => s.stepStates);
  return (
    <div className="space-y-2">
      {plan.steps.map((step, index) => {
        const state = (taskId ? stepStates[`${taskId}:${step.id}`] : undefined)?.status ?? "pending";
        return (
          <div
            key={step.id}
            className="flex gap-3 rounded-xl border border-line/70 bg-surface p-3"
          >
            <span
              className={cn(
                "mt-0.5 grid h-5 w-5 shrink-0 place-items-center rounded-full border border-line text-[11px] font-medium text-fg-2",
                state === "running" && "animate-pulse border-warning text-warning",
                state === "completed" && "border-success bg-success-subtle text-success",
              )}
            >
              <span className="grid place-items-center">
                {state === "completed" ? <Check className="h-3 w-3" /> : index + 1}
              </span>
            </span>
            <div className="min-w-0">
              <div className="truncate text-xs font-medium text-fg">{toolLabel(step.tool)}</div>
              <div className="mt-1 text-[11px] tracking-wide text-fg-3">
                {step.stage ? `${step.stage} · ` : ""}
                {stepStateLabel(state)}
              </div>
            </div>
          </div>
        );
      })}
    </div>
  );
}

function toolLabel(tool: string) {
  const name = tool.split(".").pop()?.toLowerCase() ?? tool.toLowerCase();
  if (name.includes("pairwiseclip") || name === "clip") return "按边界裁剪";
  if (name === "project" || name.includes("projectraster")) return "转换坐标系";
  if (name.includes("buffer")) return "生成缓冲区";
  if (name.includes("merge")) return "合并数据";
  if (name.includes("dissolve")) return "融合要素";
  if (name.includes("intersect")) return "计算相交范围";
  if (name.includes("copy") || name.includes("export")) return "导出结果";
  if (name.includes("inspect")) return "检查数据";
  if (name.includes("package")) return "打包项目";
  if (name.includes("createfilegdb")) return "创建 FileGDB";
  if (name.includes("makefeaturelayer")) return "创建内存要素图层";
  if (name.includes("selectlayerby")) return "按条件筛选图层";
  if (isDestructiveTool(tool)) return "删除数据";
  return tool;
}

/** 与 Rust safety 注册表同准则：删除族/TruncateTable 在确认卡上要显眼。 */
function isDestructiveTool(tool: string) {
  const name = tool.split(".").pop()?.toLowerCase() ?? tool.toLowerCase();
  return name.startsWith("delete") || name === "truncatetable";
}

function stepStateLabel(status: string) {
  return (
    (
      {
        pending: "等待处理",
        awaiting_approval: "等待确认",
        running: "正在处理",
        completed: "已完成",
        failed: "处理失败",
        cancelled: "已取消",
        uncertain: "需要检查",
      } as Record<string, string>
    )[status] ?? status
  );
}

function ProjectsView({ onOpenAgent }: { onOpenAgent: () => void }) {
  const projects = useAppStore((s) => s.projects);
  const setActiveProject = useAppStore((s) => s.setActiveProject);
  const removeProject = useAppStore((s) => s.removeProject);
  const [open, setOpen] = useState(false);
  const [tab, setTab] = useState<"active" | "archived">("active");
  const [deleting, setDeleting] = useState<Project | null>(null);
  const [error, setError] = useState("");
  const queryClient = useQueryClient();

  const archiveMutation = useMutation({
    mutationFn: ({ id, archived }: { id: string; archived: boolean }) =>
      api.archiveProject(id, archived),
    onSuccess: async () => {
      setError("");
      await queryClient.invalidateQueries({ queryKey: ["bootstrap"] });
    },
    onError: (reason) => setError(String(reason)),
  });
  const deleteMutation = useMutation({
    mutationFn: (id: string) => api.deleteProject(id),
    onSuccess: async (_, id) => {
      setError("");
      removeProject(id);
      setDeleting(null);
      await queryClient.invalidateQueries({ queryKey: ["bootstrap"] });
    },
    onError: (reason) => setError(String(reason)),
  });

  const activeProjects = projects.filter((project) => !project.archived);
  const archivedProjects = projects.filter((project) => project.archived);
  const visible = tab === "active" ? activeProjects : archivedProjects;

  return (
    <Page
      title="项目"
      kicker="Authoritative sources"
      action={
        <Button onClick={() => setOpen(true)}>
          <Plus className="h-4 w-4" />
          新建项目
        </Button>
      }
    >
      <div className="mb-5 inline-flex rounded-xl border border-line bg-surface-3 p-1">
        <button
          type="button"
          onClick={() => setTab("active")}
          className={cn(
            "h-8 rounded-lg px-4 text-xs font-medium transition",
            tab === "active" ? "bg-surface text-fg shadow-sm" : "text-fg-3 hover:text-fg",
          )}
        >
          活跃项目（{activeProjects.length}）
        </button>
        <button
          type="button"
          onClick={() => setTab("archived")}
          className={cn(
            "h-8 rounded-lg px-4 text-xs font-medium transition",
            tab === "archived" ? "bg-surface text-fg shadow-sm" : "text-fg-3 hover:text-fg",
          )}
        >
          已归档（{archivedProjects.length}）
        </button>
      </div>
      {error && (
        <Alert tone="error" className="mb-4">
          {error}
        </Alert>
      )}
      {visible.length === 0 ? (
        <EmptyState
          icon={<FolderKanban className="h-5 w-5" />}
          title={tab === "active" ? "还没有活跃项目" : "暂无已归档项目"}
          hint={
            tab === "active"
              ? "新建项目来指定数据位置和成果输出目录"
              : "归档后的项目会收纳在这里，随时可以恢复"
          }
        />
      ) : (
        <div className="grid gap-4 lg:grid-cols-2 2xl:grid-cols-3">
          {visible.map((project) => {
            const isArchived = Boolean(project.archived);
            return (
              <Card
                key={project.id}
                className="flex flex-col p-5 transition hover:border-line-strong hover:shadow-md"
              >
                <div className="flex items-start justify-between gap-2">
                  <div className="grid h-10 w-10 place-items-center rounded-xl bg-accent/10">
                    <Database className="h-5 w-5 text-accent" />
                  </div>
                  <StatusPill tone={isArchived ? "warning" : "neutral"}>
                    {isArchived ? "已归档" : "Local"}
                  </StatusPill>
                </div>
                <h3 className="mt-5 font-semibold">{project.name}</h3>
                <p className="mt-3 truncate text-xs text-fg-2" title={project.project_dir}>
                  {project.project_dir || "未设置项目目录"}
                </p>
                <p className="mt-1 truncate text-[11px] text-fg-3" title={project.map_output_dir}>
                  输出：{project.map_output_dir || "未设置"}
                </p>
                <div className="mt-5 flex flex-wrap items-center gap-2 border-t border-line/60 pt-4">
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() => {
                      setActiveProject(project.id);
                      onOpenAgent();
                    }}
                  >
                    进入对话
                  </Button>
                  <GhostButton
                    className="h-8 px-2.5 text-xs"
                    disabled={archiveMutation.isPending}
                    onClick={() =>
                      archiveMutation.mutate({ id: project.id, archived: !isArchived })
                    }
                  >
                    {isArchived ? (
                      <>
                        <ArchiveRestore className="h-3.5 w-3.5" />
                        恢复
                      </>
                    ) : (
                      <>
                        <Archive className="h-3.5 w-3.5" />
                        归档
                      </>
                    )}
                  </GhostButton>
                  <Button
                    size="sm"
                    variant="danger"
                    className="ml-auto px-2.5"
                    onClick={() => setDeleting(project)}
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                    删除
                  </Button>
                </div>
              </Card>
            );
          })}
        </div>
      )}
      <NewProjectDialog open={open} onOpenChange={setOpen} />
      <ConfirmDeleteDialog
        open={Boolean(deleting)}
        onOpenChange={(isOpen) => {
          if (!isOpen) setDeleting(null);
        }}
        title="删除项目"
        description={`确定要删除项目「${deleting?.name ?? ""}」吗？该操作会清除此项目在 GISdo 内的所有会话与消息记录，不会删除你电脑上的本地 GIS 数据文件。`}
        busy={deleteMutation.isPending}
        onConfirm={() => {
          if (deleting) deleteMutation.mutate(deleting.id);
        }}
      />
    </Page>
  );
}

function ConfirmDeleteDialog({
  open,
  onOpenChange,
  title,
  description,
  busy,
  onConfirm,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description: string;
  busy?: boolean;
  onConfirm: () => void;
}) {
  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-50 bg-black/40 backdrop-blur-[2px]" />
        <Dialog.Content className="fixed left-1/2 top-1/2 z-50 w-[440px] max-w-[calc(100vw-2rem)] -translate-x-1/2 -translate-y-1/2 rounded-2xl border border-line bg-surface p-6 shadow-lg">
          <Dialog.Title className="text-base font-semibold text-fg">{title}</Dialog.Title>
          <Dialog.Description className="mt-2.5 text-xs leading-6 text-fg-2">
            {description}
          </Dialog.Description>
          <div className="mt-6 flex justify-end gap-2">
            <Dialog.Close asChild>
              <GhostButton disabled={busy}>取消</GhostButton>
            </Dialog.Close>
            <Button variant="danger" disabled={busy} onClick={onConfirm}>
              {busy ? "正在删除…" : "确认删除"}
            </Button>
          </div>
          <Dialog.Close className="absolute right-4 top-4 rounded-lg p-1.5 text-fg-3 transition hover:bg-fg/[.06] hover:text-fg">
            <X className="h-4 w-4" />
          </Dialog.Close>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

function NewProjectDialog({
  open,
  onOpenChange,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const [form, setForm] = useState({ name: "", projectDir: "", mapOutputDir: "" });
  const [error, setError] = useState("");
  const queryClient = useQueryClient();
  const mutation = useMutation({
    mutationFn: () => api.createProject(form.name, form.projectDir, form.mapOutputDir),
    onSuccess: async () => {
      onOpenChange(false);
      setError("");
      setForm({ name: "", projectDir: "", mapOutputDir: "" });
      await queryClient.invalidateQueries({ queryKey: ["bootstrap"] });
    },
    onError: (reason) => setError(String(reason)),
  });
  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 bg-black/40 backdrop-blur-[2px]" />
        <Dialog.Content className="fixed left-1/2 top-1/2 w-[520px] max-w-[calc(100vw-2rem)] -translate-x-1/2 -translate-y-1/2 rounded-2xl border border-line bg-surface p-6 shadow-lg">
          <Dialog.Title className="text-lg font-semibold">新建 GIS 项目</Dialog.Title>
          <Dialog.Description className="mt-2 text-xs leading-6 text-fg-2">
            设置常用数据位置和结果保存位置，之后可以直接描述任务。
          </Dialog.Description>
          <div className="mt-6 space-y-4">
            <Field
              label="项目名称"
              value={form.name}
              onChange={(name) => setForm({ ...form, name })}
            />
            <Field
              label="项目文件夹"
              value={form.projectDir}
              onChange={(projectDir) => setForm({ ...form, projectDir })}
              placeholder="E:\GIS\项目"
            />
            <Field
              label="地图输出文件夹"
              value={form.mapOutputDir}
              onChange={(mapOutputDir) => setForm({ ...form, mapOutputDir })}
              placeholder="E:\GIS\项目\outputs"
            />
          </div>
          {error && (
            <Alert tone="error" className="mt-4">
              {error}
            </Alert>
          )}
          <div className="mt-6 flex justify-end gap-2">
            <Dialog.Close asChild>
              <GhostButton>取消</GhostButton>
            </Dialog.Close>
            <Button
              onClick={() => mutation.mutate()}
              disabled={!form.name.trim() || mutation.isPending}
            >
              {mutation.isPending ? "正在创建…" : "创建"}
            </Button>
          </div>
          <Dialog.Close className="absolute right-4 top-4 rounded-lg p-1.5 text-fg-3 transition hover:bg-fg/[.06] hover:text-fg">
            <X className="h-4 w-4" />
          </Dialog.Close>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

function RuntimeView() {
  const query = useQuery({ queryKey: ["runtimes"], queryFn: api.discoverRuntimes });
  const settings = useAppStore((s) => s.settings);
  const setSettings = useAppStore((s) => s.setSettings);
  const [appliedPath, setAppliedPath] = useState<string>("");
  const [error, setError] = useState("");
  const applyRuntime = useMutation({
    mutationFn: (runtime: RuntimeConfig) => {
      if (!settings) throw new Error("设置尚未加载");
      const next: Settings =
        runtime.kind === "pro"
          ? { ...settings, modern_python: runtime.python_path }
          : { ...settings, arcmap_python: runtime.python_path };
      return api.saveSettings(next);
    },
    onSuccess: (updated, runtime) => {
      setSettings(updated);
      setAppliedPath(runtime.python_path);
      setError("");
    },
    onError: (reason) => setError(String(reason)),
  });
  return (
    <Page
      title="运行时"
      kicker="Persistent workers"
      action={
        <GhostButton onClick={() => query.refetch()}>
          <Activity className="h-4 w-4" />
          重新探测
        </GhostButton>
      }
    >
      {error && (
        <Alert tone="error" className="mb-4">
          {error}
        </Alert>
      )}
      {query.isLoading ? (
        <div className="grid gap-4 lg:grid-cols-2">
          {[0, 1].map((key) => (
            <Card key={key} className="p-5">
              <Skeleton className="h-5 w-44" />
              <Skeleton className="mt-5 h-10 w-full" />
              <Skeleton className="mt-3 h-4 w-28" />
            </Card>
          ))}
        </div>
      ) : query.data && query.data.length > 0 ? (
        <div className="grid gap-4 lg:grid-cols-2">
          {query.data.map((runtime) => {
            const isCurrent =
              runtime.kind === "pro"
                ? settings?.modern_python.toLowerCase() === runtime.python_path.toLowerCase()
                : settings?.arcmap_python.toLowerCase() === runtime.python_path.toLowerCase();
            return (
              <Card key={`${runtime.kind}-${runtime.python_path}`} className="p-5">
                <div className="flex items-center justify-between gap-2">
                  <div className="text-sm font-semibold">
                    {runtime.kind === "pro" ? "GeoScene / ArcGIS Pro" : "ArcMap Desktop"}
                  </div>
                  <StatusPill tone={runtime.healthy ? "success" : "danger"}>
                    {runtime.healthy ? "可用" : "不可用"}
                  </StatusPill>
                </div>
                <div className="mt-4 break-all rounded-xl bg-surface-3 p-3 font-mono text-xs leading-5 text-fg-2">
                  {runtime.python_path}
                </div>
                <div className="mt-3 flex items-center justify-between gap-2">
                  <div className="text-xs text-fg-3">{runtime.version}</div>
                  {runtime.healthy && (
                    <Button
                      size="sm"
                      variant={isCurrent ? "ghost" : "outline"}
                      disabled={isCurrent || applyRuntime.isPending}
                      onClick={() => applyRuntime.mutate(runtime)}
                    >
                      {isCurrent || appliedPath === runtime.python_path ? (
                        <>
                          <Check className="h-3.5 w-3.5" />
                          当前使用
                        </>
                      ) : (
                        "设为默认"
                      )}
                    </Button>
                  )}
                </div>
              </Card>
            );
          })}
        </div>
      ) : (
        <EmptyState
          icon={<Activity className="h-5 w-5" />}
          title="尚未发现运行时"
          hint="请在设置中填写 ArcGIS Pro / ArcMap 的 Python 路径"
        />
      )}
    </Page>
  );
}

function SettingsView() {
  const current = useAppStore((s) => s.settings);
  const setSettings = useAppStore((s) => s.setSettings);
  const [draft, setDraft] = useState<Settings | undefined>(current);
  const [apiKey, setApiKey] = useState("");
  const [saved, setSaved] = useState(false);
  const [error, setError] = useState("");
  const [testResult, setTestResult] = useState<{ ok: boolean; text: string } | null>(null);
  useEffect(() => setDraft(current), [current]);
  const mutation = useMutation({
    mutationFn: () => api.saveSettings(draft!, apiKey),
    onSuccess: (settings) => {
      setSettings(settings);
      setApiKey("");
      setSaved(true);
      setError("");
      setTimeout(() => setSaved(false), 1800);
    },
    onError: (reason) => setError(String(reason)),
  });
  const testMutation = useMutation({
    mutationFn: () => api.testLlmConnection(draft, apiKey),
    onSuccess: (res) => {
      setTestResult({ ok: true, text: `连接成功（${res.model}，耗时 ${res.elapsed_ms} ms）` });
    },
    onError: (reason) => {
      setTestResult({ ok: false, text: String(reason) });
    },
  });
  if (!draft) return null;
  return (
    <Page
      title="设置"
      kicker="Local configuration"
      action={
        <Button onClick={() => mutation.mutate()} disabled={mutation.isPending}>
          {mutation.isPending ? (
            "正在保存…"
          ) : saved ? (
            <>
              <Check className="h-4 w-4" />
              已保存
            </>
          ) : (
            "保存设置"
          )}
        </Button>
      }
    >
      <div className="grid max-w-5xl gap-5 lg:grid-cols-2">
        <Card className="p-6 lg:col-span-2">
          <Kicker>Appearance</Kicker>
          <h3 className="mb-5 font-semibold">外观</h3>
          <AppearanceSwitch />
        </Card>
        <Card className="p-6">
          <Kicker>GIS Environment</Kicker>
          <h3 className="mb-5 font-semibold">GIS 软件位置</h3>
          <div className="space-y-4">
            <Field
              label="Pro / GeoScene Python 3"
              value={draft.modern_python}
              onChange={(modern_python) => setDraft({ ...draft, modern_python })}
            />
            <Field
              label="ArcMap Python 2.7"
              value={draft.arcmap_python}
              onChange={(arcmap_python) => setDraft({ ...draft, arcmap_python })}
            />
            <Field
              label="默认输出目录"
              value={draft.output_root}
              onChange={(output_root) => setDraft({ ...draft, output_root })}
            />
            <Field
              label="单任务执行超时（秒，默认 1800）"
              value={String(draft.worker_timeout_seconds)}
              onChange={(value) =>
                setDraft({
                  ...draft,
                  worker_timeout_seconds: Number(value.replace(/\D/g, "")) || 1800,
                })
              }
            />
          </div>
        </Card>
        <Card className="p-6">
          <Kicker>AI Connection</Kicker>
          <div className="mb-5 flex items-center justify-between">
            <h3 className="font-semibold">智能助手</h3>
            <GhostButton
              className="h-8 px-3 text-xs"
              disabled={testMutation.isPending || !draft.ai_base_url || !draft.ai_model}
              onClick={() => {
                setTestResult(null);
                testMutation.mutate();
              }}
            >
              <Wifi className="h-3.5 w-3.5" />
              {testMutation.isPending ? "测试中…" : "测试连接"}
            </GhostButton>
          </div>
          <div className="space-y-4">
            <label className="flex items-center justify-between rounded-xl border border-line bg-surface-3 px-3 py-2.5 text-xs text-fg">
              <span>启用智能规划</span>
              <Switch
                checked={draft.ai_enabled}
                onCheckedChange={(ai_enabled) => setDraft({ ...draft, ai_enabled })}
              />
            </label>
            <Field
              label="Base URL"
              value={draft.ai_base_url}
              onChange={(ai_base_url) => setDraft({ ...draft, ai_base_url })}
              placeholder="https://.../v1"
            />
            <Field
              label="模型"
              value={draft.ai_model}
              onChange={(ai_model) => setDraft({ ...draft, ai_model })}
            />
            <Field
              label="API Key（留空即保留原凭据）"
              value={apiKey}
              onChange={setApiKey}
              type="password"
            />
            <label className="block">
              <span className="mb-2 block text-xs text-fg-2">思考强度</span>
              <select
                value={draft.ai_thinking_level || "auto"}
                onChange={(event) =>
                  setDraft({ ...draft, ai_thinking_level: event.target.value })
                }
                className="field"
              >
                <option value="auto">默认（由模型决定）</option>
                <option value="disabled">关闭（最快）</option>
                <option value="low">低</option>
                <option value="medium">中</option>
                <option value="high">高</option>
              </select>
            </label>
            <Field
              label="模型请求超时（秒，默认 300）"
              value={String(draft.ai_timeout_seconds)}
              onChange={(value) =>
                setDraft({
                  ...draft,
                  ai_timeout_seconds: Number(value.replace(/\D/g, "")) || 300,
                })
              }
            />
            <label className="block">
              <span className="mb-2 block text-xs text-fg-2">执行前确认</span>
              <select
                value={draft.autonomy_mode}
                onChange={(event) =>
                  setDraft({
                    ...draft,
                    autonomy_mode: event.target.value as Settings["autonomy_mode"],
                  })
                }
                className="field"
              >
                <option value="confirm_writes">执行前确认一次</option>
                <option value="autonomous">直接执行</option>
                <option value="confirm_every_step">每一步都确认</option>
              </select>
            </label>
          </div>
          {testResult && (
            <Alert tone={testResult.ok ? "info" : "error"} className="mt-4">
              {testResult.text}
            </Alert>
          )}
          <div className="mt-5 rounded-xl border border-line bg-surface-3 p-3 text-[11px] leading-5 text-fg-2">
            API Key 由 Windows 凭据管理器安全保存，不会写入项目文件。
          </div>
          {error && (
            <Alert tone="error" className="mt-3">
              {error}
            </Alert>
          )}
        </Card>
      </div>
    </Page>
  );
}

function AppearanceSwitch() {
  const { mode, setMode } = useTheme();
  const options: [ThemeMode, typeof Sun, string][] = [
    ["light", Sun, "亮色"],
    ["dark", Moon, "暗色"],
    ["system", Monitor, "跟随系统"],
  ];
  return (
    <div className="inline-flex rounded-xl border border-line bg-surface-3 p-1">
      {options.map(([value, Icon, label]) => (
        <button
          key={value}
          onClick={() => setMode(value)}
          className={cn(
            "flex h-8 items-center gap-2 rounded-lg px-4 text-xs font-medium transition",
            mode === value ? "bg-surface text-fg shadow-sm" : "text-fg-3 hover:text-fg",
          )}
        >
          <Icon className="h-3.5 w-3.5" />
          {label}
        </button>
      ))}
    </div>
  );
}

function Page({
  title,
  kicker,
  action,
  children,
}: {
  title: string;
  kicker: string;
  action?: React.ReactNode;
  children: React.ReactNode;
}) {
  return (
    <main className="min-h-0 flex-1 overflow-auto bg-[radial-gradient(circle_at_65%_0%,rgb(var(--accent)/.05),transparent_35%)] p-4 sm:p-8">
      <div className="mx-auto max-w-7xl">
        <div className="mb-6 flex flex-wrap items-end justify-between gap-3 sm:mb-8">
          <div>
            <Kicker>{kicker}</Kicker>
            <h1 className="text-2xl font-semibold tracking-[-.02em] sm:text-3xl">{title}</h1>
          </div>
          {action}
        </div>
        {children}
      </div>
    </main>
  );
}

function Field({
  label,
  value,
  onChange,
  placeholder,
  type = "text",
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  type?: string;
}) {
  return (
    <label className="block">
      <span className="mb-2 block text-xs text-fg-2">{label}</span>
      <input
        className="field"
        type={type}
        value={value}
        placeholder={placeholder}
        onChange={(event) => onChange(event.target.value)}
      />
    </label>
  );
}

function statusLabel(status: string) {
  return (
    (
      {
        queued: "等待中",
        planning: "正在查看数据并制定方案",
        needs_input: "等待补充信息",
        awaiting_approval: "等待确认",
        running: "正在处理",
        cancelling: "正在停止",
        completed: "任务完成",
        failed: "任务失败",
        cancelled: "已取消",
        uncertain: "结果需要检查",
      } as Record<string, string>
    )[status] ?? status
  );
}
