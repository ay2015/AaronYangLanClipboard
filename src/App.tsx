import { useCallback, useEffect, useRef, useState, type FormEvent, type ReactNode } from "react"
import { getVersion } from "@tauri-apps/api/app"
import { invoke, isTauri } from "@tauri-apps/api/core"
import { listen } from "@tauri-apps/api/event"
import {
  AlertCircle, ArrowDownToLine, ArrowLeftRight, ArrowUpFromLine, BookOpen, Check, ClipboardList,
  History, Info, LoaderCircle, Network, Pencil, Radio, RefreshCw, Settings, X,
} from "lucide-react"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import { AutostartSettings } from "@/components/autostart-settings"
import { ShortcutEditor } from "@/components/shortcut-editor"
import { ClipboardPanel, DeviceIcon, DeviceIp, SetupPanel } from "@/components/workspace-panels"
import { GroupModeChoices, GroupPanel, MyGroups, NearbyGroups } from "@/components/group-panels"
import { HelpCenter } from "@/components/help-center"
import { HistoryPanel } from "@/components/history-panel"
import { AppVersion, WindowTitleBar } from "@/components/window-title-bar"
import { groupModes, platformName, type Device, type Feedback, type Group, type GroupMode, type GroupSummary, type NearbyGroup, type QuickMenu, type Workspace } from "@/lib/api"
import { cn } from "@/lib/utils"

const icon = new URL("../src-tauri/icons/128x128.png", import.meta.url).href
const tabs = [
  { key: "clipboard", label: "工作台", icon: ClipboardList, title: "共享剪贴板", help: "发布或取用当前小组的文本、图片、文件和文件夹。" },
  { key: "devices", label: "剪贴组", icon: Network, title: "设备与剪贴组", help: "可加入多个小组，快捷键只对当前小组生效。" },
  { key: "history", label: "历史", icon: History, title: "收取历史", help: "按内容或接收日期查找已取用的记录。" },
  { key: "shortcuts", label: "设置", icon: Settings, title: "设置", help: "管理系统启动和快捷操作。" },
  { key: "help", label: "帮助", icon: BookOpen, title: "帮助中心", help: "按功能查阅操作指南和常见问题。" },
] as const
type Tab = typeof tabs[number]["key"]
type GroupDialog =
  | { kind: "create" }
  | { kind: "rename"; group: GroupSummary }
  | { kind: "join"; nearby: NearbyGroup }
  | { kind: "address" }
  | { kind: "code" | "leave"; group: Group }
  | { kind: "remove"; group: Group; device: Device }
type AppDialog = GroupDialog | { kind: "quick"; menu: QuickMenu } | { kind: "device-name" }

export function App() {
  const [tab, setTab] = useState<Tab>("clipboard")
  const [data, setData] = useState<Workspace>()
  const [version, setVersion] = useState<string>()
  const [dialog, setDialog] = useState<AppDialog | null>(null)
  const [busy, setBusy] = useState(false)
  const [feedback, setFeedback] = useState<Feedback>()
  const [dismissedNotice, setDismissedNotice] = useState<string>()
  const [startupError, setStartupError] = useState("")
  const [dialogError, setDialogError] = useState("")
  const [pendingShare, setPendingShare] = useState<string | null>(null)
  const [publishingShare, setPublishingShare] = useState(false)
  const attemptedShare = useRef<string | null>(null)
  const mutating = useRef(false)
  const generation = useRef(0)
  const nameDialogTrigger = useRef<HTMLElement | null>(null)
  const content = useRef<HTMLDivElement>(null)
  const selectedTab = tabs.find((page) => page.key === tab)!
  const android = data?.device.platform === "android" || /\bAndroid\b/.test(navigator.userAgent)
  const group = data?.group
  const quickTicket = dialog?.kind === "quick" && dialog.menu.groupId === group?.id ? dialog.menu.selection : null
  const notice = data?.notice?.id === dismissedNotice ? undefined : data?.notice
  const noticeId = notice?.id

  const dismissNotice = useCallback((id: string) => {
    setDismissedNotice(id)
    void invoke("dismiss_notice", { id }).catch(() => {})
  }, [])

  useEffect(() => {
    if (!android || !isTauri()) return
    let stopped = false
    let request = 0
    const refresh = () => {
      const current = ++request
      void invoke<string | null>("pending_android_share").then((id) => {
        if (!stopped && current === request) setPendingShare(id)
      }).catch(() => {})
    }
    const subscription = listen("android-shares-changed", refresh)
    void subscription.then(refresh, refresh)
    return () => {
      stopped = true
      void subscription.then((unsubscribe) => unsubscribe()).catch(() => {})
    }
  }, [android])

  useEffect(() => {
    content.current?.scrollTo(0, 0)
  }, [tab])

  useEffect(() => {
    if (!isTauri()) {
      setStartupError("请从桌面应用启动，以连接系统剪贴板和局域网。")
      return
    }
    let cancelled = false
    let timer: ReturnType<typeof setTimeout>
    void getVersion().then((value) => {
      if (!cancelled) setVersion(value)
    }).catch(() => {})

    async function load() {
      const startedAt = generation.current
      try {
        const next = await invoke<Workspace>("workspace")
        if (!cancelled && generation.current === startedAt && !mutating.current) {
          setData(next)
          setStartupError("")
        }
      } catch (error) {
        if (!cancelled) setStartupError(String(error))
      } finally {
        if (!cancelled) timer = setTimeout(load, document.hidden ? 4000 : 1300)
      }
    }
    void load()
    const subscriptions = [
      listen<Feedback>("clipboard-feedback", ({ payload }) => setFeedback(payload)),
      listen<QuickMenu>("clipboard-gesture", ({ payload }) => {
        setDialogError("")
        setDialog((open) => !open || open.kind === "quick" ? { kind: "quick", menu: payload } : open)
        void invoke<Workspace>("workspace").then((next) => {
          if (!cancelled && !mutating.current) setData(next)
        }).catch(() => {})
      }),
    ]
    return () => {
      cancelled = true
      clearTimeout(timer)
      subscriptions.forEach((subscription) => void subscription.then((unsubscribe) => unsubscribe()).catch(() => {}))
    }
  }, [])

  useEffect(() => {
    if (!feedback || feedback.error) return
    const timer = setTimeout(() => setFeedback(undefined), 4500)
    return () => clearTimeout(timer)
  }, [feedback])

  useEffect(() => {
    if (!noticeId) return
    let timer: ReturnType<typeof setTimeout> | undefined
    const schedule = () => {
      clearTimeout(timer)
      if (!document.hidden) timer = setTimeout(() => dismissNotice(noticeId), 8000)
    }
    schedule()
    document.addEventListener("visibilitychange", schedule)
    return () => {
      clearTimeout(timer)
      document.removeEventListener("visibilitychange", schedule)
    }
  }, [noticeId, dismissNotice])

  const perform = useCallback(async <T,>(action: string, args?: Record<string, unknown>, success?: (result: T) => void, inDialog = false) => {
    if (mutating.current) return false
    mutating.current = true
    generation.current += 1
    setBusy(true)
    setDialogError("")
    setFeedback(undefined)
    try {
      const result = await invoke<T>(action, args)
      setData(await invoke<Workspace>("workspace"))
      success?.(result)
      return true
    } catch (error) {
      if (inDialog) setDialogError(String(error))
      else setFeedback({ message: String(error), error: true })
      return false
    } finally {
      generation.current += 1
      mutating.current = false
      setBusy(false)
    }
  }, [])

  const publishShare = useCallback(async (id: string, groupId: string) => {
    setPublishingShare(true)
    try {
      await perform<string>("publish_android_share", { id, groupId }, (message) => {
        setFeedback({ message, error: false })
      })
    } finally {
      setPublishingShare(false)
    }
  }, [perform])

  useEffect(() => {
    if (!pendingShare || !data || busy || dialog || attemptedShare.current === pendingShare) return
    attemptedShare.current = pendingShare
    if (group) void publishShare(pendingShare, group.id)
  }, [busy, data, dialog, group, pendingShare, publishShare])

  function openDialog(value: AppDialog) {
    if ((value.kind === "device-name" || value.kind === "rename") && document.activeElement instanceof HTMLElement) {
      nameDialogTrigger.current = document.activeElement
    }
    setDialogError("")
    setDialog(value)
  }

  function closeDialog() {
    if (dialog?.kind === "quick" && dialog.menu.selection) {
      void invoke("discard_selection", { ticket: dialog.menu.selection }).catch(() => {})
    }
    setDialog(null)
  }

  function completed(message: string) {
    setFeedback({ message, error: false })
  }

  function selectTab(next: Tab) {
    setTab(next)
    setFeedback(undefined)
  }

  function saveDeviceName(name: string | null) {
    void perform("set_device_name", { name }, () => {
      closeDialog()
      completed(name === null ? "已恢复系统名称" : "已保存设备名称")
    }, true)
  }

  async function copyDeviceIp(ip: string) {
    try {
      await invoke("copy_device_ip", { ip })
      completed("已复制 IP 地址")
    } catch (error) {
      setFeedback({ message: String(error), error: true })
    }
  }

  function clipboardAction(action: "publish_clipboard" | "take_clipboard" | "publish_selection" | "copy_local_clipboard" | "publish_files", ticket?: string, inDialog = false) {
    void perform<string>(action, ticket ? { ticket } : undefined, (message) => {
      if (inDialog) closeDialog()
      if (android && action === "take_clipboard" && (data?.latest?.kind === "files" || data?.latest?.kind === "folders")) {
        selectTab("history")
      }
      completed(message)
    }, inDialog)
  }

  function joined(name: string) {
    setDialog(null)
    setTab("devices")
    completed(group ? `已加入「${name}」，可在我的小组切换` : `已加入「${name}」`)
  }

  function joinNearby(nearby: NearbyGroup, code: string, fromDialog = false) {
    void perform("join_group", { groupId: nearby.id, leaderId: nearby.device.id, code }, () => joined(nearby.name), fromDialog)
  }

  function submitGroupDialog(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    const form = new FormData(event.currentTarget)
    const name = String(form.get("name") ?? "").trim()
    const code = String(form.get("code") ?? "").trim()
    if (!dialog) return
    switch (dialog.kind) {
      case "create":
        void perform("create_group", { name, code, mode: form.get("mode") }, () => {
          setDialog(null)
          setTab("devices")
          completed(`已创建「${name}」，附近设备可加入`)
        }, true)
        break
      case "rename":
        void perform("rename_group", { groupId: dialog.group.id, name }, () => {
          closeDialog()
          completed("已保存小组名称")
        }, true)
        break
      case "join":
        joinNearby(dialog.nearby, code, true)
        break
      case "address":
        void perform("join_by_address", { name, address: String(form.get("address") ?? ""), code }, () => joined(name), true)
        break
      case "code":
        void perform("set_admission", { groupId: dialog.group.id, open: dialog.group.admission?.open ?? false, code }, () => {
          setDialog(null)
          completed("已保存加入口令")
        }, true)
        break
      case "leave":
        void perform("leave_group", { groupId: dialog.group.id }, () => {
          setDialog(null)
          completed(`已退出「${dialog.group.name}」`)
        }, true)
        break
      case "remove":
        void perform("remove_member", { groupId: dialog.group.id, device: dialog.device.id }, () => {
          setDialog(null)
          completed(`已移出「${dialog.device.name}」`)
        }, true)
        break
      default:
        break
    }
  }

  const approvals = data?.incoming.filter((request) => !data.autoHandoff || request.problem) ?? []
  const status = group
    ? data.handingOff ? "正在交接" : data.outgoing ? "等待交接" : data.mainOnline ? "当前小组在线"
      : group.mode === "free" ? "等待管理员设备上线" : "等待主设备上线"
    : "未选择小组"
  const ipControl = data && <DeviceIp addresses={data.localIps ?? []} touch={android} disabled={busy} copy={(ip) => void copyDeviceIp(ip)} />

  const navigation = tabs.filter(({ key }) => !android || key !== "shortcuts").map(({ key, label, icon: Icon }) => (
    <button type="button" key={key} aria-current={tab === key ? "page" : undefined}
      className={cn(
        "flex min-h-11 min-w-0 items-center justify-center gap-1.5 rounded-lg px-1 text-sm font-medium transition-colors",
        android ? "flex-col gap-1 text-xs" : "flex-col gap-1 text-xs sm:flex-row sm:gap-2.5 sm:px-3 sm:text-sm lg:justify-start",
        tab === key ? "bg-card text-primary shadow-xs" : "text-muted-foreground hover:bg-[#e5eaf4] hover:text-foreground",
      )}
      onClick={() => selectTab(key)}>
      <Icon size={android ? 20 : 18} strokeWidth={1.8} className="shrink-0" aria-hidden />{label}
    </button>
  ))

  return (
    <div className="flex h-dvh flex-col overflow-hidden">
      {android ? (
        <header className="flex shrink-0 items-center gap-2.5 border-b bg-[#eff2f8] px-4 py-2.5">
          <img src={icon} alt="" className="size-8 shrink-0" />
          <p className="min-w-0 truncate text-sm font-semibold">局域网剪贴板</p>
          <AppVersion version={version} />
        </header>
      ) : <WindowTitleBar icon={icon} version={version} onError={(error) => setFeedback({ message: `无法操作窗口。 ${String(error)}`, error: true })} />}
      <div ref={content} className={cn("min-h-0 flex-1 overflow-y-auto overscroll-contain", !android && "lg:grid lg:grid-cols-[230px_minmax(0,1fr)]")}>
        {!android && <aside className="flex flex-col border-b bg-[#eff2f8] px-4 py-3 sm:px-5 lg:sticky lg:top-0 lg:h-[calc(100dvh-3rem)] lg:border-r lg:border-b-0 lg:py-5">
          <nav aria-label="主导航" className="order-1 mt-2 grid grid-cols-5 gap-1 lg:order-0 lg:mt-0 lg:flex lg:flex-col lg:gap-1.5">
            {navigation}
          </nav>
          {data && (
            <div className="flex min-w-0 items-center justify-between gap-2 lg:mt-auto lg:flex-col lg:items-stretch lg:gap-0 lg:border-t lg:pt-3">
              <button type="button" aria-haspopup="dialog" aria-label={`编辑设备名称，当前名称 ${data.device.name}`}
                title={`编辑设备名称 · ${data.device.name}`} disabled={busy}
                onClick={() => openDialog({ kind: "device-name" })}
                className="group order-1 flex min-h-11 min-w-0 max-w-32 items-center gap-1.5 rounded-lg px-2 text-left hover:bg-[#e5eaf4] focus-visible:outline-primary sm:max-w-56 lg:order-0 lg:min-h-13 lg:w-full lg:max-w-none lg:gap-2.5 lg:px-1.5">
                <DeviceIcon local className="hidden size-9 bg-card lg:grid" />
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-xs font-semibold">{data.device.name}</span>
                  <span className="mt-1 hidden truncate text-[11px] text-muted-foreground lg:block">{platformName(data.device.platform)} · 本机</span>
                </span>
                <Pencil size={15} className="shrink-0 text-muted-foreground group-hover:text-primary" aria-hidden />
              </button>
              {ipControl}
            </div>
          )}
        </aside>}

        <main className="mx-auto w-full min-w-0 max-w-6xl px-4 py-6 sm:px-7 lg:px-8 lg:py-8">
          <header className="mb-6 flex flex-wrap items-start justify-between gap-3 sm:gap-4">
            <div>
              <h1 className="text-[29px] leading-tight font-semibold tracking-tight">{selectedTab.title}</h1>
              <p className="mt-2 text-sm leading-relaxed text-muted-foreground">{selectedTab.help}</p>
            </div>
            {data && tab !== "help" && tab !== "history" && (
              <div className="flex items-center gap-2">
                <Badge variant="outline" className="h-8 rounded-full bg-card px-3 font-medium text-muted-foreground">
                  <span className={cn("size-1.5 rounded-full", data.mainOnline ? "bg-emerald-600" : "bg-slate-400")} />{status}
                </Badge>
                {tab === "devices" && (
                  <Button variant="outline" size="icon" className="size-11" title="刷新附近剪贴组" aria-label="刷新附近剪贴组"
                    disabled={busy} onClick={() => void perform("refresh_devices")}><RefreshCw aria-hidden /></Button>
                )}
              </div>
            )}
          </header>
          <div className="grid gap-5">
            {tab !== "help" && startupError && !data && <Banner error>{startupError}</Banner>}
            {tab !== "help" && !data && !startupError && <p className="flex items-center gap-2 text-sm text-muted-foreground"><LoaderCircle size={18} className="animate-spin" /> 正在连接本机服务…</p>}
            {android && pendingShare && (
              <section className="flex flex-wrap items-center justify-between gap-3 rounded-xl border bg-card p-4">
                <div className="min-w-0" role="status">
                  <h2 className="flex items-center gap-2 text-sm font-semibold">
                    {publishingShare ? <LoaderCircle size={18} className="animate-spin text-primary" aria-hidden /> : <ArrowUpFromLine size={18} className="text-primary" aria-hidden />}
                    {publishingShare ? "正在发布系统分享…" : "系统分享待发布"}
                  </h2>
                  <p className="mt-1 text-sm text-muted-foreground wrap-anywhere">
                    {group ? `目标小组 · ${group.name}` : data ? "请先创建或选择一个剪贴组。" : "正在连接本机服务。"}
                  </p>
                </div>
                <div className="flex flex-wrap gap-2">
                  <Button variant="outline" className="min-h-11" disabled={busy || !data}
                    onClick={() => void perform("discard_android_share", { id: pendingShare })}>取消分享</Button>
                  {group ? (
                    <Button className="min-h-11" disabled={busy} onClick={() => void publishShare(pendingShare, group.id)}>发布分享</Button>
                  ) : (
                    <Button className="min-h-11" disabled={busy || !data} onClick={() => selectTab("devices")}>选择剪贴组</Button>
                  )}
                </div>
              </section>
            )}
            {approvals.map((request) => (
              <section key={request.ticket} className="flex flex-wrap items-center justify-between gap-4 rounded-xl border border-[#cddaff] bg-[#eef3ff] px-5 py-4">
                <div className="min-w-0">
                  <h2 className="flex items-center gap-2 font-semibold wrap-anywhere"><ArrowLeftRight size={19} className="shrink-0 text-primary" />{request.deviceName} 请求接管「{request.groupName}」</h2>
                  {request.problem && <p className="mt-1 text-sm text-muted-foreground">{request.problem}</p>}
                </div>
                <div className="flex gap-2">
                  <Button variant="outline" disabled={busy} className="min-h-11" onClick={() => void perform("resolve_handoff", {
                    groupId: request.groupId, ticket: request.ticket, approve: false,
                  }, () => completed("已拒绝请求"))}>拒绝</Button>
                  <Button disabled={busy} className="min-h-11" onClick={() => void perform("resolve_handoff", {
                    groupId: request.groupId, ticket: request.ticket, approve: true,
                  })}>同意交接</Button>
                </div>
              </section>
            ))}
            {data && tab === "clipboard" && (
              group ? (
                <>
                  <button type="button" onClick={() => setTab("devices")}
                    className="flex min-h-12 items-center justify-between gap-3 rounded-lg border bg-card px-4 py-2 text-left text-sm font-medium hover:bg-muted">
                    <span className="flex min-w-0 items-center gap-2.5"><Network size={18} className="shrink-0 text-primary" />
                      <span className="truncate">{group.name}</span>
                      <Badge variant="outline" className="shrink-0">{groupModes[group.mode].title}</Badge>
                    </span>
                    <span className="shrink-0 text-primary">管理小组</span>
                  </button>
                  <ClipboardPanel data={data} busy={busy} android={android} publish={() => clipboardAction("publish_clipboard")}
                    pickFiles={() => clipboardAction("publish_files")}
                    take={() => clipboardAction(data.latestIsLocal ? "copy_local_clipboard" : "take_clipboard")} />
                </>
              ) : (
                <SetupPanel busy={busy} hasGroups={data.groups.length > 0} create={() => openDialog({ kind: "create" })} groups={() => setTab("devices")} />
              )
            )}
            {data && tab === "devices" && (
              <div className="grid items-start gap-5 xl:grid-cols-[minmax(0,1.25fr)_minmax(0,1fr)]">
                <MyGroups groups={data.groups} active={group?.id} busy={busy} create={() => openDialog({ kind: "create" })}
                  rename={(group) => openDialog({ kind: "rename", group })}
                  select={(groupId) => void perform("switch_group", { groupId }, () => completed("已切换当前小组"))} />
                <NearbyGroups groups={data.nearbyGroups} active={data.discoveryActive} busy={busy} manual={() => openDialog({ kind: "address" })}
                  onJoin={(nearby) => nearby.codeRequired ? openDialog({ kind: "join", nearby }) : joinNearby(nearby, "")} />
                {group && (
                  <GroupPanel data={data} busy={busy} changeCode={() => openDialog({ kind: "code", group })}
                    changeMode={(mode) => void perform("set_group_mode", { groupId: group.id, mode }, () => completed(`已切换为${groupModes[mode].title}`))}
                    changeOpen={(open, code) => void perform("set_admission", { groupId: group.id, open, code }, () => completed(open ? "已开放加入" : "已暂停加入"))}
                    request={() => void perform("request_handoff", { groupId: group.id }, () => completed("接管请求已发出"))}
                    cancel={() => void perform("cancel_handoff", { groupId: group.id }, () => completed("已取消请求"))}
                    toggle={(enabled) => void perform("set_auto_handoff", { enabled })}
                    leave={() => openDialog({ kind: "leave", group })}
                    remove={(device) => openDialog({ kind: "remove", group, device })}
                    allow={(device) => void perform("allow_rejoin", { groupId: group.id, device: device.id }, () => completed("该设备可以重新加入"))} />
                )}
              </div>
            )}
            {tab === "devices" && group?.admission?.open && !!data?.addresses?.length && (
              <section className="rounded-xl border bg-card px-4 py-3">
                <h2 className="text-sm font-semibold">按地址加入本组</h2>
                <p className="mt-1 text-xs text-muted-foreground">在另一台设备选「按地址加入」，填写「{group.name}」和同一网络的地址。</p>
                <div className="mt-2 flex flex-wrap gap-1.5">
                  {data.addresses.map((address) => <code className="rounded bg-muted px-2 py-1 text-xs select-all" key={address}>{address}</code>)}
                </div>
              </section>
            )}
            {tab === "history" && <HistoryPanel android={android} feedback={setFeedback} />}
            {data?.device.platform === "windows" && tab === "shortcuts" && <AutostartSettings />}
            {data?.shortcuts && tab === "shortcuts" && (
              <ShortcutEditor status={data.shortcuts} mac={data.device.platform === "macos"} busy={busy}
                save={(copy, paste) => perform("save_shortcuts", { copy, paste }, () => completed("已保存快捷键"))}
                saveGesture={(enabled, holdMs) => perform("save_gesture", { enabled, holdMs }, () => completed("已保存右键长按设置"))} />
            )}
            {tab === "help" && (
              <HelpCenter android={android} deviceReady={Boolean(data) && !busy} onAction={(action) => {
                if (action === "device-name") openDialog({ kind: "device-name" })
                else selectTab(action)
              }} />
            )}
          </div>
        </main>
      </div>

      {android && <footer className="shrink-0 border-t bg-[#eff2f8]">
        {data && <div className="flex items-center justify-between gap-2 px-3">
          {ipControl}
          <Button variant="ghost" size="sm" aria-label="编辑设备名称" className="h-11 min-w-0 max-w-40 shrink text-muted-foreground"
            disabled={busy} onClick={() => openDialog({ kind: "device-name" })}><span className="truncate">{data.device.name}</span><Pencil /></Button>
        </div>}
        <nav aria-label="主导航" className="grid grid-cols-4 gap-1 px-2 py-1.5">
          {navigation}
        </nav>
      </footer>}
      {(notice || feedback) && (
        <div className={cn("pointer-events-none fixed right-4 left-4 z-40 mx-auto grid max-w-md gap-2 sm:right-6 sm:left-auto",
          android ? "bottom-28" : "bottom-4")}>
          {notice && (
            <Banner info dismissLabel="关闭小组通知" dismiss={() => dismissNotice(notice.id)}>{notice.message}</Banner>
          )}
          {feedback && <Banner error={feedback.error} dismiss={() => setFeedback(undefined)}>{feedback.message}</Banner>}
        </div>
      )}
      <Dialog open={dialog !== null} onOpenChange={(open) => { if (!open && !busy) closeDialog() }}>
        {dialog && (
          <DialogContent className="max-h-[90svh] overflow-auto rounded-xl p-5 sm:max-w-md sm:p-6"
            onCloseAutoFocus={(event) => {
              if (!nameDialogTrigger.current) return
              event.preventDefault()
              nameDialogTrigger.current.focus()
              nameDialogTrigger.current = null
            }}>
            {dialog.kind === "quick" ? (
              <>
                <DialogHeader>
                  <DialogTitle>剪贴板快捷操作</DialogTitle>
                  <DialogDescription>{group ? `当前小组 · ${group.name}` : "请先选择要使用的小组。"}</DialogDescription>
                </DialogHeader>
                {data?.canPublish && quickTicket && (
                  <p className="rounded-lg bg-accent px-3 py-2 text-sm text-accent-foreground">
                    {dialog.menu.fromSelection ? "已复制刚才选中的内容。" : "将发布长按前的剪贴板内容。"}
                  </p>
                )}
                <div className="grid gap-2">
                  {data?.canPublish && (
                    <Button className="min-h-11 justify-start" variant={quickTicket ? "default" : "outline"}
                      disabled={busy || !data.mainOnline || data.handingOff}
                      onClick={() => quickTicket ? clipboardAction("publish_selection", quickTicket, true) : clipboardAction("publish_clipboard", undefined, true)}>
                      <ArrowUpFromLine /> {quickTicket && dialog.menu.fromSelection ? "发布选中内容" : "发布当前剪贴板"}
                    </Button>
                  )}
                  {group && (
                    <Button className="min-h-11 justify-start" variant="outline"
                      disabled={busy || !data.latest || data.handingOff || (!data.latestIsLocal && !data.mainOnline)}
                      onClick={() => clipboardAction(data.latestIsLocal ? "copy_local_clipboard" : "take_clipboard", undefined, true)}>
                      <ArrowDownToLine /> {data.latestIsLocal ? "复制本地副本" : "取到本机剪贴板"}
                    </Button>
                  )}
                  {!group && <Button className="min-h-11 justify-start" variant="outline" onClick={() => {
                    closeDialog()
                    setTab("devices")
                  }}><Radio /> 选择剪贴组</Button>}
                </div>
                {dialogError && <Banner error>{dialogError}</Banner>}
              </>
            ) : dialog.kind === "device-name" ? (
              data && <DeviceNameForm data={data} busy={busy} error={dialogError} cancel={closeDialog} save={saveDeviceName} />
            ) : (
              <GroupForm key={dialog.kind} dialog={dialog} busy={busy} error={dialogError}
                cancel={closeDialog} submit={submitGroupDialog} />
            )}
          </DialogContent>
        )}
      </Dialog>
    </div>
  )
}

function DeviceNameForm({ data, busy, error, cancel, save }: {
  data: Workspace
  busy: boolean
  error: string
  cancel: () => void
  save: (name: string | null) => void
}) {
  return (
    <form className="grid gap-5" onSubmit={(event) => {
      event.preventDefault()
      save(String(new FormData(event.currentTarget).get("name") ?? ""))
    }}>
      <DialogHeader>
        <DialogTitle>编辑设备名称</DialogTitle>
        <DialogDescription>这个名称会显示在工具箱和剪贴组中，并保存在本机。</DialogDescription>
      </DialogHeader>
      <div className="grid gap-2">
        <Label htmlFor="device-name">显示名称</Label>
        <Input id="device-name" name="name" className="h-11" required autoComplete="off" spellCheck={false}
          defaultValue={data.device.name} aria-describedby="system-device-name" />
        <p id="system-device-name" className="text-xs leading-relaxed wrap-anywhere text-muted-foreground">
          系统名称 <span className="font-medium text-foreground">{data.systemDeviceName}</span>
        </p>
      </div>
      {error && <Banner error>{error}</Banner>}
      <DialogFooter>
        {data.customDeviceName !== null && (
          <Button type="button" variant="ghost" className="min-h-11 text-primary sm:mr-auto"
            disabled={busy} onClick={() => save(null)}>恢复系统名称</Button>
        )}
        <Button type="button" variant="outline" className="min-h-11" disabled={busy} onClick={cancel}>取消</Button>
        <Button type="submit" className="min-h-11" disabled={busy}>
          {busy && <LoaderCircle className="animate-spin" />}保存
        </Button>
      </DialogFooter>
    </form>
  )
}

function GroupForm({ dialog, busy, error, cancel, submit }: {
  dialog: GroupDialog
  busy: boolean
  error: string
  cancel: () => void
  submit: (event: FormEvent<HTMLFormElement>) => void
}) {
  const [mode, setMode] = useState<GroupMode>("free")
  const labels = {
    create: { title: "创建小组", action: "创建" },
    rename: { title: "修改小组名称", action: "保存" },
    join: { title: "加入小组", action: "加入" },
    address: { title: "按地址加入", action: "加入" },
    code: { title: "设置加入口令", action: "保存" },
    leave: { title: "退出小组", action: "退出小组" },
    remove: { title: "移出设备", action: "移出设备" },
  }[dialog.kind]
  const description = {
    create: "填写名称，并选择组内哪些设备可以发布。",
    rename: "新名称会同步给组内设备。",
    join: dialog.kind === "join" ? `输入「${dialog.nearby.name}」的加入口令。` : "",
    address: "输入小组管理员设备的局域网地址及小组名称。",
    code: "口令可留空。开放加入时，附近设备可直接加入。",
    leave: dialog.kind === "leave" ? `退出「${dialog.group.name}」后，本机将停止取用该组内容。` : "",
    remove: dialog.kind === "remove" ? `从「${dialog.group.name}」移出「${dialog.device.name}」。你可以之后允许该设备重新加入。` : "",
  }[dialog.kind]
  const destructive = dialog.kind === "leave" || dialog.kind === "remove"
  return (
    <form className="grid gap-4" onSubmit={submit}>
      <DialogHeader>
        <DialogTitle>{labels.title}</DialogTitle>
        <DialogDescription>{description}</DialogDescription>
      </DialogHeader>
      {(dialog.kind === "create" || dialog.kind === "address" || dialog.kind === "rename") && (
        <div className="grid gap-2">
          <Label htmlFor="group-name">小组名称</Label>
          <Input id="group-name" name="name" className="h-11" maxLength={48} required
            defaultValue={dialog.kind === "rename" ? dialog.group.name : undefined} placeholder="例如 办公剪贴组" autoFocus />
        </div>
      )}
      {dialog.kind === "create" && (
        <GroupModeChoices mode={mode} change={setMode} disabled={busy} name="mode" />
      )}
      {dialog.kind === "address" && (
        <div className="grid gap-2">
          <Label htmlFor="group-address">管理员设备地址</Label>
          <Input id="group-address" name="address" className="h-11" required placeholder="例如 192.168.1.10" />
        </div>
      )}
      {!destructive && dialog.kind !== "rename" && (
        <div className="grid gap-2">
          <Label htmlFor="group-code">加入口令{dialog.kind !== "join" && "（可选）"}</Label>
          <Input id="group-code" name="code" className="h-11" maxLength={32} type="password" autoComplete="off"
            defaultValue={dialog.kind === "code" ? dialog.group.admission?.code : undefined}
            required={dialog.kind === "join"} placeholder={dialog.kind === "join" ? "输入该组口令" : "留空即可直接加入"} />
        </div>
      )}
      {error && <Banner error>{error}</Banner>}
      <DialogFooter>
        <Button type="button" variant="outline" className="min-h-11" disabled={busy} onClick={cancel}>取消</Button>
        <Button type="submit" variant={destructive ? "destructive" : "default"} className="min-h-11" disabled={busy}>
          {busy && <LoaderCircle className="animate-spin" />}{labels.action}
        </Button>
      </DialogFooter>
    </form>
  )
}

function Banner({ error = false, info = false, dismiss, dismissLabel = "关闭提示", children }: {
  error?: boolean
  info?: boolean
  dismiss?: () => void
  dismissLabel?: string
  children: ReactNode
}) {
  const Icon = error ? AlertCircle : info ? Info : Check
  return (
    <div role={error ? "alert" : "status"} className={cn(
      "pointer-events-auto flex items-center gap-3 rounded-lg border px-4 py-3 text-sm shadow-xs",
      error ? "border-[#f3c9ce] bg-[#fff4f5] text-[#9a2634]" : "border-[#c9d9ff] bg-[#f3f7ff] text-accent-foreground",
    )}>
      <Icon size={18} className="shrink-0" aria-hidden />
      <p className="min-w-0 flex-1 break-words">{children}</p>
      {dismiss && <button type="button" className="grid size-8 shrink-0 place-items-center rounded hover:bg-muted" title={dismissLabel} aria-label={dismissLabel} onClick={dismiss}><X size={16} /></button>}
    </div>
  )
}
