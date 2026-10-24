import { useEffect, useRef, useState } from "react";
import * as Dialog from "@radix-ui/react-dialog";
import * as ScrollArea from "@radix-ui/react-scroll-area";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Activity, Blocks, Bot, Check, ChevronRight, CircleDot, Database, FolderKanban, FolderOpen, Gauge, Map, MessageSquarePlus, MessagesSquare, Monitor, Moon, Plus, Send, Settings as SettingsIcon, ShieldCheck, Sparkles, Square, Sun, X } from "lucide-react";
import { api } from "./api";
import { Alert, Button, Card, EmptyState, GhostButton, Hint, Kicker, MarkdownMessage, Skeleton, StatusIcon, StatusPill, Switch, WorkerChip } from "./components";
import { useBackendEvents } from "./hooks";
import { cn, shortPath } from "./lib";
import { selectActiveConversationPending, selectActiveConversationQuestion, selectConversationRunning, useAppStore } from "./store";
import { useTheme } from "./theme";
import type { ThemeMode } from "./theme";
import type { Project, Settings, TaskPlan } from "./types";

export default function App() {
  useBackendEvents();
  const boot = useQuery({ queryKey: ["bootstrap"], queryFn: api.bootstrap });
  const setBootstrap = useAppStore((s) => s.setBootstrap);
  useEffect(() => { if (boot.data) setBootstrap(boot.data); }, [boot.data, setBootstrap]);
  if (boot.isLoading) return <LaunchScreen />;
  if (boot.error) return <FatalScreen message={String(boot.error)} />;
  return <Workspace />;
}

function LaunchScreen() {
  return <main className="grid min-h-screen place-items-center bg-app text-fg"><div className="text-center"><div className="mx-auto mb-5 grid h-16 w-16 place-items-center rounded-2xl bg-accent text-accent-fg shadow-md"><Map className="h-8 w-8" /></div><h1 className="text-2xl font-semibold tracking-tight">GISdo</h1><p className="mt-2 animate-pulse text-sm text-fg-3">正在打开本地工作台…</p></div></main>;
}

function FatalScreen({ message }: { message: string }) {
  return <main className="grid min-h-screen place-items-center bg-app p-8 text-fg"><Card className="max-w-xl p-8"><Kicker>启动失败</Kicker><h1 className="text-2xl font-semibold">无法打开 GISdo</h1><p className="mt-4 break-words text-sm leading-7 text-fg-2">{message}</p></Card></main>;
}

function Workspace() {
  const [section, setSection] = useState<"agent" | "projects" | "runtime" | "settings">("agent");
  return <div className="flex h-screen min-h-[700px] overflow-hidden bg-app text-fg">
    <NavRail section={section} setSection={setSection} />
    <ProjectSidebar />
    <div className="flex min-w-0 flex-1 flex-col">
      <TopBar />
      {section === "agent" && <AgentWorkspace />}
      {section === "projects" && <ProjectsView />}
      {section === "runtime" && <RuntimeView />}
      {section === "settings" && <SettingsView />}
    </div>
  </div>;
}

function NavRail({ section, setSection }: { section: string; setSection: (value: "agent" | "projects" | "runtime" | "settings") => void }) {
  const items = [
    ["agent", Bot, "Agent"], ["projects", FolderKanban, "项目"], ["runtime", Gauge, "运行时"], ["settings", SettingsIcon, "设置"],
  ] as const;
  return <aside className="flex w-[76px] shrink-0 flex-col items-center border-r border-line/80 bg-surface-2 py-5">
    <div className="mb-8 grid h-10 w-10 place-items-center rounded-xl bg-accent text-accent-fg shadow-sm"><Map className="h-5 w-5" /></div>
    <nav className="flex flex-1 flex-col gap-1.5">{items.map(([id, Icon, label]) => <Hint key={id} label={label}><button onClick={() => setSection(id)} className={cn("flex w-14 flex-col items-center gap-1.5 rounded-xl py-2.5 text-[11px] font-medium text-fg-3 transition hover:bg-fg/[.05] hover:text-fg", section === id && "bg-accent/10 text-accent hover:bg-accent/15 hover:text-accent")}><Icon className="h-[19px] w-[19px]" /><span>{label}</span></button></Hint>)}</nav>
    <Hint label="应用在线" side="left"><div className="h-2 w-2 rounded-full bg-success" /></Hint>
  </aside>;
}

function ProjectSidebar() {
  const projects = useAppStore((s) => s.projects);
  const activeProjectId = useAppStore((s) => s.activeProjectId);
  const activeConversationId = useAppStore((s) => s.activeConversationId);
  const setActiveProject = useAppStore((s) => s.setActiveProject);
  const setActiveConversation = useAppStore((s) => s.setActiveConversation);
  const setMessages = useAppStore((s) => s.setMessages);
  const setConversations = useAppStore((s) => s.setConversations);
  const conversations = useAppStore((s) => s.conversations);
  const queryClient = useQueryClient();
  const conversationsQuery = useQuery({ queryKey: ["conversations", activeProjectId], queryFn: () => api.listConversations(activeProjectId!), enabled: Boolean(activeProjectId) });
  const messagesQuery = useQuery({ queryKey: ["messages", activeConversationId], queryFn: () => api.listMessages(activeConversationId!), enabled: Boolean(activeConversationId) });
  useEffect(() => { if (conversationsQuery.data) setConversations(conversationsQuery.data); }, [conversationsQuery.data, setConversations]);
  const streaming = useAppStore((s) => s.messages.some((message) => message.streaming));
  useEffect(() => {
    // 流式输出期间不用数据库快照覆盖本地消息：执行中只有用户消息落库，
    // 覆盖会把正在生成的气泡抹掉，后续 token 只能重建出最新一个。
    if (!messagesQuery.data || streaming) return;
    // 快照必须新于最后一次流式收尾：完成瞬间旧缓存还在途，应用它会把
    // 刚完成的回复抹掉（审查 M14）。
    const endedAt = useAppStore.getState().lastStreamEndedAt[activeConversationId ?? ""] ?? 0;
    if ((messagesQuery.dataUpdatedAt ?? 0) < endedAt) return;
    setMessages(messagesQuery.data.map(({ id, role, content }) => ({ id, role, content })));
  }, [messagesQuery.data, messagesQuery.dataUpdatedAt, streaming, activeConversationId, setMessages]);
  const createConversation = useMutation({ mutationFn: () => api.createConversation(activeProjectId!), onSuccess: async (conversation) => {
    await queryClient.invalidateQueries({ queryKey: ["conversations", activeProjectId] });
    setActiveConversation(conversation.id);
  }, onError: () => setActiveConversation(undefined) });
  return <aside className="flex w-[250px] shrink-0 flex-col border-r border-line/80 bg-surface-2">
    <div className="border-b border-line/70 px-4 py-5"><div className="flex items-center justify-between"><div><Kicker>Workspace</Kicker><div className="text-sm font-semibold">项目与会话</div></div><Hint label="新建会话"><GhostButton className="h-8 w-8 p-0" aria-label="新建会话" onClick={() => createConversation.mutate()} disabled={!activeProjectId}><MessageSquarePlus className="h-4 w-4" /></GhostButton></Hint></div></div>
    <ScrollArea.Root className="min-h-0 flex-1"><ScrollArea.Viewport className="h-full w-full p-3">
      {projects.length === 0 ? <EmptyState icon={<FolderOpen className="h-5 w-5" />} title="还没有项目" hint="到「项目」页新建一个,即可开始对话" className="border-0 py-6" /> : <div className="space-y-1">{projects.map((project) => <button key={project.id} onClick={() => setActiveProject(project.id)} className={cn("group flex w-full items-center gap-2 rounded-xl px-3 py-2.5 text-left text-sm text-fg-2 transition hover:bg-fg/[.05] hover:text-fg", activeProjectId === project.id && "bg-fg/[.07] font-medium text-fg")}><Database className="h-4 w-4 text-accent/80" /><span className="min-w-0 flex-1 truncate">{project.name}</span><ChevronRight className={cn("h-3.5 w-3.5 text-fg-3 transition", activeProjectId === project.id ? "opacity-70" : "opacity-0 group-hover:opacity-40")} /></button>)}</div>}
      <div className="my-4 h-px bg-line/70" />
      <div className="mb-2 px-3 text-[11px] font-semibold uppercase tracking-[.14em] text-fg-3">会话</div>
      {conversations.length === 0 ? <div className="flex items-center gap-2.5 rounded-xl border border-dashed border-line px-3 py-4 text-xs leading-5 text-fg-3"><MessagesSquare className="h-4 w-4 shrink-0" />暂无会话,点击右上角 + 新建</div> : <div className="space-y-1">{conversations.map((conversation) => <button key={conversation.id} onClick={() => setActiveConversation(conversation.id)} className={cn("w-full rounded-xl px-3 py-2.5 text-left text-xs leading-5 text-fg-2 transition hover:bg-fg/[.05] hover:text-fg", activeConversationId === conversation.id && "bg-accent/[.08] font-medium text-fg")}><div className="line-clamp-2">{conversation.title}</div></button>)}</div>}
    </ScrollArea.Viewport><ScrollArea.Scrollbar orientation="vertical" className="w-2 p-0.5"><ScrollArea.Thumb className="rounded-full bg-line-strong" /></ScrollArea.Scrollbar></ScrollArea.Root>
    <div className="border-t border-line/70 p-4 text-[11px] leading-5 text-fg-3">项目和任务记录<br />仅保存在这台电脑</div>
  </aside>;
}

function TopBar() {
  const workerStates = useAppStore((s) => s.workerStates);
  return <header className="flex h-16 shrink-0 items-center justify-between border-b border-line/80 bg-surface/80 px-6 backdrop-blur-xl">
    <div><div className="flex items-center gap-2 text-sm font-semibold"><Sparkles className="h-4 w-4 text-accent" />智能地理处理工作台</div><div className="mt-1 text-xs text-fg-3">可以直接提供路线图、资料或数据目录，我会先阅读再执行</div></div>
    <div className="flex items-center gap-2"><WorkerChip label="Pro" status={workerStates.pro ?? "stopped"} /><WorkerChip label="ArcMap" status={workerStates.arcmap ?? "stopped"} /></div>
  </header>;
}

function AgentWorkspace() {
  return <main className="flex min-h-0 flex-1"><AgentChat /><TaskInspector /></main>;
}

function AgentChat() {
  const [input, setInput] = useState("");
  const [error, setError] = useState("");
  const messages = useAppStore((s) => s.messages);
  const activeConversationId = useAppStore((s) => s.activeConversationId);
  const activeProjectId = useAppStore((s) => s.activeProjectId);
  const pendingPlan = useAppStore(selectActiveConversationPending);
  const pendingQuestion = useAppStore(selectActiveConversationQuestion);
  const bindTask = useAppStore((s) => s.bindTask);
  const addMessage = useAppStore((s) => s.addMessage);
  // 订阅布尔结果而非稳定函数引用：planning 期间输入框/停止按钮必须实时切换。

  const bottom = useRef<HTMLDivElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const pinnedToBottom = useRef(true);
  const running = useAppStore(selectConversationRunning);
  useEffect(() => { if (pinnedToBottom.current) bottom.current?.scrollIntoView({ behavior: "smooth", block: "end" }); }, [messages]);
  async function submit() {
    const goal = input.trim(); if (!goal || running) return;
    setInput(""); setError(""); addMessage({ role: "user", content: goal });
    try {
      let conversationId = activeConversationId;
      if (!conversationId && activeProjectId) {
        // 新项目还没有会话：先建一个再发任务，否则整段对话不会落库。
        const conversation = await api.createConversation(activeProjectId, goal.slice(0, 24));
        conversationId = conversation.id;
      }
      const taskId = await api.startTask(conversationId, goal, { goal, project_id: activeProjectId, conversation_id: conversationId });
      bindTask(taskId, conversationId);
    } catch (reason) { setError(String(reason)); }
  }
  return <section className="relative flex min-w-0 flex-1 flex-col bg-[radial-gradient(circle_at_50%_-15%,rgb(var(--accent)/.06),transparent_42%)]">
    <div ref={scroller} className="min-h-0 flex-1 overflow-y-auto" onScroll={(event) => {
      const element = event.currentTarget;
      pinnedToBottom.current = element.scrollHeight - element.scrollTop - element.clientHeight < 80;
    }}><div className="mx-auto flex min-h-full max-w-[940px] flex-col px-8 pb-8 pt-12">
      {messages.length === 0 && !pendingPlan && !pendingQuestion ? <Welcome /> : <div className="space-y-8">{messages.map((message) => <MarkdownMessage key={message.id} message={message} />)}
        {pendingQuestion && <QuestionCard {...pendingQuestion} />}
        {pendingPlan && <PlanCard plan={pendingPlan.plan} hash={pendingPlan.hash} taskId={pendingPlan.taskId} />}
      </div>}
      {error && <Alert tone="error" className="mt-6">{error}</Alert>}
      <div ref={bottom} />
    </div></div>
    <div className="bg-gradient-to-t from-app via-app/95 to-transparent px-8 pb-7 pt-8"><div className="mx-auto max-w-[940px]"><div className="rounded-2xl border border-line bg-surface p-2 shadow-md transition focus-within:border-accent/40 focus-within:shadow-focus"><textarea value={input} onChange={(event) => setInput(event.target.value)} onKeyDown={(event) => {
      if (event.nativeEvent.isComposing) return; // 中文输入法确认候选词的 Enter 不发送
      if (event.key === "Enter" && !event.shiftKey) { event.preventDefault(); void submit(); }
    }} placeholder={activeProjectId ? "告诉我想完成什么，也可以直接粘贴文件或文件夹路径…" : "请先创建或选择项目…"} disabled={!activeProjectId || running} rows={2} className="max-h-40 min-h-[58px] w-full resize-none bg-transparent px-3 py-2 text-[15px] leading-6 text-fg outline-none placeholder:text-fg-3 disabled:opacity-50" /><div className="flex items-center justify-between px-2 pb-1"><div className="flex items-center gap-2 text-[11px] text-fg-3"><Sparkles className="h-3.5 w-3.5" />我会先查看数据，再决定处理方法</div>{running ? <GhostButton className="h-8 px-3 text-xs" onClick={() => {
      const state = useAppStore.getState();
      const taskId = Object.entries(state.taskConversations).find(([id, conversationId]) => conversationId === state.activeConversationId && ["planning", "running", "awaiting_approval", "needs_input"].includes(state.tasks[id]?.status ?? ""))?.[0];
      if (!taskId) return;
      api.cancelTask(taskId).catch((reason) => setError(String(reason)));
    }}><Square className="h-3.5 w-3.5 fill-current" />停止</GhostButton> : <Button size="icon" onClick={() => void submit()} disabled={!input.trim() || !activeProjectId} aria-label="发送"><Send className="h-4 w-4" /></Button>}</div></div></div></div>
  </section>;
}

function Welcome() {
  const examples = ["把广州建筑投影到 WGS84，再按从化区边界裁剪", "检查 APRX 中的断裂数据源并生成清单", "从 MXD 导出道路并生成分级 PNG"];
  return <div className="my-auto animate-fade-up py-10"><div className="mb-7 flex items-center gap-4"><div className="grid h-14 w-14 place-items-center rounded-2xl border border-accent/20 bg-accent/10"><Blocks className="h-7 w-7 text-accent" /></div><div><Kicker>GISdo Agent</Kicker><h1 className="text-[32px] font-semibold leading-tight tracking-[-.02em]">今天想完成什么？</h1></div></div><p className="max-w-2xl text-sm leading-7 text-fg-2">把任务、项目路线图和相关资料交给我即可。我会先阅读要求，再查看数据、识别坐标系并组织完整流程；只有资料和数据都无法回答的业务选择才会询问你。</p><div className="mt-8 grid gap-3 md:grid-cols-3">{examples.map((example) => <Card key={example} className="border-line/70 bg-surface p-4 text-xs leading-6 text-fg-2 shadow-none"><CircleDot className="mb-3 h-4 w-4 text-accent/80" />{example}</Card>)}</div></div>;
}

function TaskInspector() {
  const activeTaskId = useAppStore((s) => s.activeTaskId);
  const task = useAppStore((s) => activeTaskId ? s.tasks[activeTaskId] : undefined);
  const pending = useAppStore(selectActiveConversationPending);
  const currentPlan = useAppStore((s) => s.currentPlan);
  const question = useAppStore(selectActiveConversationQuestion);
  return <aside className="hidden w-[330px] shrink-0 border-l border-line/80 bg-surface-2 xl:flex xl:flex-col"><div className="border-b border-line/70 p-5"><Kicker>Task</Kicker><h2 className="text-sm font-semibold">任务进度</h2></div><div className="min-h-0 flex-1 overflow-auto p-5">{!task && !pending && !question ? <EmptyInspector /> : <>{task && <div className="mb-5 flex items-center gap-3 rounded-xl border border-line bg-surface p-3 shadow-sm"><StatusIcon status={task.status} /><div><div className="text-xs font-semibold">{statusLabel(task.status)}</div><div className="mt-1 font-mono text-[11px] text-fg-3">{task.id.slice(0, 8)}</div></div></div>}{question && <QuestionCard {...question} />}{pending ? <PlanCard plan={pending.plan} hash={pending.hash} taskId={pending.taskId} /> : currentPlan && <PlanTimeline plan={currentPlan} taskId={activeTaskId} />}</>}</div><div className="border-t border-line/70 p-4 text-[11px] leading-5 text-fg-3"><div className="flex items-center gap-2"><Activity className="h-3.5 w-3.5 text-accent" />自动查看输入数据</div><div className="mt-1 flex items-center gap-2"><ShieldCheck className="h-3.5 w-3.5 text-accent" />完成后检查处理结果</div></div></aside>;
}

function EmptyInspector() { return <div className="grid h-full place-items-center text-center"><div><Activity className="mx-auto h-8 w-8 text-fg-3/50" /><p className="mt-4 text-xs leading-6 text-fg-3">任务开始后，这里会显示<br />计划、依赖和实时进度</p></div></div>; }

function PlanCard({ plan, hash, taskId }: { plan: TaskPlan; hash: string; taskId: string }) {
  const setPending = useAppStore((s) => s.setPendingPlan);
  const stepStates = useAppStore((s) => s.stepStates);
  const stepKey = (stepId: string) => `${taskId}:${stepId}`;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  async function approve() {
    setBusy(true); setError("");
    try { await api.approvePlan(taskId, hash); setPending(taskId, undefined); }
    catch (reason) { setError(String(reason)); }
    finally { setBusy(false); }
  }
  return <Card className="border-accent/25 bg-accent/[.04] p-4 shadow-none"><div className="flex items-start justify-between"><div><div className="text-xs font-semibold text-accent">请确认处理方案</div><div className="mt-1 text-[11px] text-fg-3">共 {plan.steps.length} 个处理步骤</div></div><ShieldCheck className="h-4 w-4 text-accent" /></div><div className="mt-4 space-y-2">{plan.steps.map((step, index) => <div key={step.id} className="flex gap-3 rounded-lg bg-fg/[.04] p-2.5"><span className={cn("grid h-5 w-5 shrink-0 place-items-center rounded-md bg-fg/[.07] text-[11px] font-medium text-fg-2", stepStates[stepKey(step.id)]?.status === "completed" && "bg-success-subtle text-success")}><span className="grid place-items-center">{stepStates[stepKey(step.id)]?.status === "completed" ? <Check className="h-3 w-3" /> : index + 1}</span></span><div className="min-w-0 flex-1"><div className="flex items-center gap-1.5"><span className={cn("truncate text-xs font-medium", isDestructiveTool(step.tool) ? "text-warning" : "text-fg")}>{toolLabel(step.tool)}</span>{isDestructiveTool(step.tool) && <span className="shrink-0 rounded bg-warning-subtle px-1.5 py-0.5 text-[10px] font-medium text-warning">删除</span>}</div><div className="mt-0.5 text-[11px] tracking-wide text-fg-3">{step.stage ? `${step.stage} · ` : ""}{stepStateLabel(stepStates[stepKey(step.id)]?.status ?? "pending")}</div>{stepParamPreview(step.params)}</div></div>)}</div>{plan.expected_outputs.length > 0 && <div className="mt-4 rounded-lg border border-line/70 bg-surface p-2.5 text-[11px] leading-5 text-fg-2">{plan.expected_outputs.map((path) => <div key={path} title={path}>{shortPath(path, 38)}</div>)}</div>}{error && <Alert tone="error" className="mt-3">{error}</Alert>}<Button className="mt-4 w-full" disabled={busy} onClick={() => void approve()}>{busy ? "正在确认…" : <><Check className="h-4 w-4" />确认并执行</>}</Button></Card>;
}

/** 展示每个步骤的输入/输出参数摘要：用户确认前必须能看到将要处理的具体数据。 */
function stepParamPreview(params: Record<string, unknown>) {
  const entries = Object.entries(params).filter(([, value]) => typeof value === "string" || typeof value === "number").slice(0, 3);
  if (entries.length === 0) return null;
  return <div className="mt-1 space-y-0.5 text-[11px] leading-4 text-fg-3">{entries.map(([key, value]) => {
    const text = String(value);
    const display = text.length > 42 ? `${text.slice(0, 20)}…${text.slice(-18)}` : text;
    return <div key={key} className="truncate font-mono" title={text}>{key}: {display}</div>;
  })}</div>;
}

function QuestionCard({ taskId, question, options }: { taskId: string; question: string; options: string[] }) {
  const setQuestion = useAppStore((s) => s.setPendingQuestion); const [busy, setBusy] = useState(false); const [custom, setCustom] = useState(""); const [error, setError] = useState("");
  async function answer(value: string) {
    setBusy(true); setError("");
    try { await api.answerTaskQuestion(taskId, value); setQuestion(taskId, undefined); }
    catch (reason) { setError(String(reason)); }
    finally { setBusy(false); }
  }
  return <Card className="mb-4 border-warning/30 bg-warning-subtle/60 p-4 shadow-none"><div className="text-xs font-semibold text-warning">需要你的选择</div><p className="mt-2 text-xs leading-6 text-fg">{question}</p><div className="mt-3 space-y-2">{options.map((option) => <GhostButton key={option} disabled={busy} className="h-auto w-full justify-start bg-surface py-2 text-left text-xs" onClick={() => void answer(option)}>{option}</GhostButton>)}</div><div className="mt-3 flex gap-2"><input className="field h-9 text-xs" value={custom} onChange={(event) => setCustom(event.target.value)} placeholder="或输入其他答案" /><Button size="sm" className="px-3" disabled={!custom.trim() || busy} onClick={() => void answer(custom)}><Send className="h-3.5 w-3.5" /></Button></div>{error && <Alert tone="error" className="mt-3">{error}</Alert>}</Card>;
}

function PlanTimeline({ plan, taskId }: { plan: TaskPlan; taskId?: string }) {
  const stepStates = useAppStore((s) => s.stepStates);
  return <div className="space-y-2">{plan.steps.map((step, index) => { const state = (taskId ? stepStates[`${taskId}:${step.id}`] : undefined)?.status ?? "pending"; return <div key={step.id} className="flex gap-3 rounded-xl border border-line/70 bg-surface p-3"><span className={cn("mt-0.5 grid h-5 w-5 shrink-0 place-items-center rounded-full border border-line text-[11px] font-medium text-fg-2", state === "running" && "animate-pulse border-warning text-warning", state === "completed" && "border-success bg-success-subtle text-success")}><span className="grid place-items-center">{state === "completed" ? <Check className="h-3 w-3" /> : index + 1}</span></span><div className="min-w-0"><div className="truncate text-xs font-medium text-fg">{toolLabel(step.tool)}</div><div className="mt-1 text-[11px] tracking-wide text-fg-3">{step.stage ? `${step.stage} · ` : ""}{stepStateLabel(state)}</div></div></div>; })}</div>;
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
  if (isDestructiveTool(tool)) return "删除数据";
  return tool;
}

/** 与 Rust safety 注册表同准则：删除族/TruncateTable 在确认卡上要显眼。 */
function isDestructiveTool(tool: string) {
  const name = tool.split(".").pop()?.toLowerCase() ?? tool.toLowerCase();
  return name.startsWith("delete") || name === "truncatetable";
}

function stepStateLabel(status: string) {
  return ({ pending: "等待处理", awaiting_approval: "等待确认", running: "正在处理", completed: "已完成", failed: "处理失败", cancelled: "已取消", uncertain: "需要检查" } as Record<string, string>)[status] ?? status;
}

function ProjectsView() {
  const projects = useAppStore((s) => s.projects);
  const [open, setOpen] = useState(false);
  return <Page title="项目" kicker="Authoritative sources" action={<Button onClick={() => setOpen(true)}><Plus className="h-4 w-4" />新建项目</Button>}>{projects.length === 0 ? <EmptyState icon={<FolderKanban className="h-5 w-5" />} title="还没有项目" hint="新建项目来指定数据位置和成果输出目录" /> : <div className="grid gap-4 lg:grid-cols-2 2xl:grid-cols-3">{projects.map((project) => <Card key={project.id} className="p-5 transition hover:border-line-strong hover:shadow-md"><div className="flex items-start justify-between"><div className="grid h-10 w-10 place-items-center rounded-xl bg-accent/10"><Database className="h-5 w-5 text-accent" /></div><StatusPill tone="neutral">Local</StatusPill></div><h3 className="mt-5 font-semibold">{project.name}</h3><p className="mt-3 truncate text-xs text-fg-2" title={project.project_dir}>{project.project_dir || "未设置项目目录"}</p><p className="mt-1 truncate text-[11px] text-fg-3" title={project.map_output_dir}>输出：{project.map_output_dir || "未设置"}</p></Card>)}</div>}<NewProjectDialog open={open} onOpenChange={setOpen} /></Page>;
}

function NewProjectDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
  const [form, setForm] = useState({ name: "", projectDir: "", mapOutputDir: "" }); const [error, setError] = useState(""); const queryClient = useQueryClient();
  const mutation = useMutation({ mutationFn: () => api.createProject(form.name, form.projectDir, form.mapOutputDir), onSuccess: async () => { onOpenChange(false); setError(""); await queryClient.invalidateQueries({ queryKey: ["bootstrap"] }); }, onError: (reason) => setError(String(reason)) });
  return <Dialog.Root open={open} onOpenChange={onOpenChange}><Dialog.Portal><Dialog.Overlay className="fixed inset-0 bg-black/40 backdrop-blur-[2px]" /><Dialog.Content className="fixed left-1/2 top-1/2 w-[520px] max-w-[calc(100vw-2rem)] -translate-x-1/2 -translate-y-1/2 rounded-2xl border border-line bg-surface p-6 shadow-lg"><Dialog.Title className="text-lg font-semibold">新建 GIS 项目</Dialog.Title><Dialog.Description className="mt-2 text-xs leading-6 text-fg-2">设置常用数据位置和结果保存位置，之后可以直接描述任务。</Dialog.Description><div className="mt-6 space-y-4"><Field label="项目名称" value={form.name} onChange={(name) => setForm({ ...form, name })} /><Field label="项目文件夹" value={form.projectDir} onChange={(projectDir) => setForm({ ...form, projectDir })} placeholder="E:\\GIS\\项目" /><Field label="地图输出文件夹" value={form.mapOutputDir} onChange={(mapOutputDir) => setForm({ ...form, mapOutputDir })} placeholder="E:\\GIS\\项目\\outputs" /></div>{error && <Alert tone="error" className="mt-4">{error}</Alert>}<div className="mt-6 flex justify-end gap-2"><Dialog.Close asChild><GhostButton>取消</GhostButton></Dialog.Close><Button onClick={() => mutation.mutate()} disabled={!form.name.trim() || mutation.isPending}>{mutation.isPending ? "正在创建…" : "创建"}</Button></div><Dialog.Close className="absolute right-4 top-4 rounded-lg p-1.5 text-fg-3 transition hover:bg-fg/[.06] hover:text-fg"><X className="h-4 w-4" /></Dialog.Close></Dialog.Content></Dialog.Portal></Dialog.Root>;
}

function RuntimeView() {
  const query = useQuery({ queryKey: ["runtimes"], queryFn: api.discoverRuntimes });
  return <Page title="运行时" kicker="Persistent workers" action={<GhostButton onClick={() => query.refetch()}><Activity className="h-4 w-4" />重新探测</GhostButton>}>{query.isLoading ? <div className="grid gap-4 lg:grid-cols-2">{[0, 1].map((key) => <Card key={key} className="p-5"><Skeleton className="h-5 w-44" /><Skeleton className="mt-5 h-10 w-full" /><Skeleton className="mt-3 h-4 w-28" /></Card>)}</div> : query.data && query.data.length > 0 ? <div className="grid gap-4 lg:grid-cols-2">{query.data.map((runtime) => <Card key={`${runtime.kind}-${runtime.python_path}`} className="p-5"><div className="flex items-center justify-between"><div className="text-sm font-semibold">{runtime.kind === "pro" ? "GeoScene / ArcGIS Pro" : "ArcMap Desktop"}</div><StatusPill tone={runtime.healthy ? "success" : "danger"}>{runtime.healthy ? "可用" : "不可用"}</StatusPill></div><div className="mt-5 break-all rounded-xl bg-surface-3 p-3 font-mono text-xs leading-5 text-fg-2">{runtime.python_path}</div><div className="mt-3 text-xs text-fg-3">{runtime.version}</div></Card>)}</div> : <EmptyState icon={<Activity className="h-5 w-5" />} title="尚未发现运行时" hint="请在设置中填写 ArcGIS Pro / ArcMap 的 Python 路径" />}</Page>;
}

function SettingsView() {
  const current = useAppStore((s) => s.settings); const setSettings = useAppStore((s) => s.setSettings);
  const [draft, setDraft] = useState<Settings | undefined>(current); const [apiKey, setApiKey] = useState(""); const [saved, setSaved] = useState(false); const [error, setError] = useState("");
  useEffect(() => setDraft(current), [current]);
  const mutation = useMutation({
    mutationFn: () => api.saveSettings(draft!, apiKey),
    onSuccess: (settings) => { setSettings(settings); setApiKey(""); setSaved(true); setError(""); setTimeout(() => setSaved(false), 1800); },
    onError: (reason) => setError(String(reason)),
  });
  if (!draft) return null;
  return <Page title="设置" kicker="Local configuration" action={<Button onClick={() => mutation.mutate()} disabled={mutation.isPending}>{mutation.isPending ? "正在保存…" : saved ? <><Check className="h-4 w-4" />已保存</> : "保存设置"}</Button>}><div className="grid max-w-5xl gap-5 lg:grid-cols-2">
    <Card className="p-6 lg:col-span-2"><Kicker>Appearance</Kicker><h3 className="mb-5 font-semibold">外观</h3><AppearanceSwitch /></Card>
    <Card className="p-6"><Kicker>GIS Environment</Kicker><h3 className="mb-5 font-semibold">GIS 软件位置</h3><div className="space-y-4"><Field label="Pro / GeoScene Python 3" value={draft.modern_python} onChange={(modern_python) => setDraft({ ...draft, modern_python })} /><Field label="ArcMap Python 2.7" value={draft.arcmap_python} onChange={(arcmap_python) => setDraft({ ...draft, arcmap_python })} /><Field label="默认输出目录" value={draft.output_root} onChange={(output_root) => setDraft({ ...draft, output_root })} /><Field label="单任务执行超时（秒，默认 1800）" value={String(draft.worker_timeout_seconds)} onChange={(value) => setDraft({ ...draft, worker_timeout_seconds: Number(value.replace(/\D/g, "")) || 1800 })} /></div></Card>
    <Card className="p-6"><Kicker>AI Connection</Kicker><h3 className="mb-5 font-semibold">智能助手</h3><div className="space-y-4"><label className="flex items-center justify-between rounded-xl border border-line bg-surface-3 px-3 py-2.5 text-xs text-fg"><span>启用智能规划</span><Switch checked={draft.ai_enabled} onCheckedChange={(ai_enabled) => setDraft({ ...draft, ai_enabled })} /></label><Field label="Base URL" value={draft.ai_base_url} onChange={(ai_base_url) => setDraft({ ...draft, ai_base_url })} placeholder="https://.../v1" /><Field label="模型" value={draft.ai_model} onChange={(ai_model) => setDraft({ ...draft, ai_model })} /><Field label="API Key（留空即保留原凭据）" value={apiKey} onChange={setApiKey} type="password" /><Field label="模型请求超时（秒，默认 300）" value={String(draft.ai_timeout_seconds)} onChange={(value) => setDraft({ ...draft, ai_timeout_seconds: Number(value.replace(/\D/g, "")) || 300 })} /><label className="block"><span className="mb-2 block text-xs text-fg-2">执行前确认</span><select value={draft.autonomy_mode} onChange={(event) => setDraft({ ...draft, autonomy_mode: event.target.value as Settings["autonomy_mode"] })} className="field"><option value="confirm_writes">执行前确认一次</option><option value="autonomous">直接执行</option><option value="confirm_every_step">每一步都确认</option></select></label></div><div className="mt-5 rounded-xl border border-line bg-surface-3 p-3 text-[11px] leading-5 text-fg-2">API Key 由 Windows 安全保存，不会写入项目文件。</div>{error && <Alert tone="error" className="mt-3">{error}</Alert>}</Card>
  </div></Page>;
}

function AppearanceSwitch() {
  const { mode, setMode } = useTheme();
  const options: [ThemeMode, typeof Sun, string][] = [["light", Sun, "亮色"], ["dark", Moon, "暗色"], ["system", Monitor, "跟随系统"]];
  return <div className="inline-flex rounded-xl border border-line bg-surface-3 p-1">{options.map(([value, Icon, label]) => <button key={value} onClick={() => setMode(value)} className={cn("flex h-8 items-center gap-2 rounded-lg px-4 text-xs font-medium transition", mode === value ? "bg-surface text-fg shadow-sm" : "text-fg-3 hover:text-fg")}><Icon className="h-3.5 w-3.5" />{label}</button>)}</div>;
}

function Page({ title, kicker, action, children }: { title: string; kicker: string; action?: React.ReactNode; children: React.ReactNode }) { return <main className="min-h-0 flex-1 overflow-auto bg-[radial-gradient(circle_at_65%_0%,rgb(var(--accent)/.05),transparent_35%)] p-8"><div className="mx-auto max-w-7xl"><div className="mb-8 flex items-end justify-between"><div><Kicker>{kicker}</Kicker><h1 className="text-3xl font-semibold tracking-[-.02em]">{title}</h1></div>{action}</div>{children}</div></main>; }
function Field({ label, value, onChange, placeholder, type = "text" }: { label: string; value: string; onChange: (value: string) => void; placeholder?: string; type?: string }) { return <label className="block"><span className="mb-2 block text-xs text-fg-2">{label}</span><input className="field" type={type} value={value} placeholder={placeholder} onChange={(event) => onChange(event.target.value)} /></label>; }
function statusLabel(status: string) { return ({ queued: "等待中", planning: "正在查看数据并制定方案", needs_input: "等待补充信息", awaiting_approval: "等待确认", running: "正在处理", cancelling: "正在停止", completed: "任务完成", failed: "任务失败", cancelled: "已取消", uncertain: "结果需要检查" } as Record<string, string>)[status] ?? status; }
