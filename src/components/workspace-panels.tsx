import { ArrowDownToLine, ArrowUpFromLine, Clipboard, File, Folder, Image, Laptop, Monitor, Plus, Radio, Text } from "lucide-react"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Keys } from "@/components/shortcut-editor"
import { type Item, type Workspace } from "@/lib/api"
import { cn } from "@/lib/utils"

const contentTypes = {
  text: { name: "文本", icon: Text },
  image: { name: "图片", icon: Image },
  files: { name: "文件", icon: File },
  folders: { name: "文件夹", icon: Folder },
}

export function DeviceIcon({ className, local = false }: { className?: string; local?: boolean }) {
  const Icon = local ? Laptop : Monitor
  return (
    <span className={cn("grid size-10 shrink-0 place-items-center rounded-lg bg-muted text-muted-foreground", className)}>
      <Icon size={19} strokeWidth={1.8} aria-hidden />
    </span>
  )
}

export function SetupPanel({ busy, hasGroups, create, groups }: {
  busy: boolean
  hasGroups: boolean
  create: () => void
  groups: () => void
}) {
  return (
    <section className="rounded-xl border border-[#d5e0ff] bg-[#eef3ff] p-5 sm:p-6">
      <span className="grid size-11 place-items-center rounded-lg bg-card text-primary shadow-xs"><Clipboard size={22} /></span>
      <h2 className="mt-4 text-lg font-semibold">选择要使用的剪贴组</h2>
      <p className="mt-2 mb-5 text-sm leading-relaxed text-muted-foreground">
        {hasGroups ? "切换到一个小组后，快捷键即可发布或取用该组内容。" : "给小组取个名字即可创建，也可以直接加入附近开放的小组。"}
      </p>
      <div className="flex flex-wrap gap-2.5">
        {hasGroups ? (
          <Button onClick={groups} disabled={busy} className="min-h-11">选择我的小组</Button>
        ) : (
          <>
            <Button onClick={create} disabled={busy} className="min-h-11"><Plus /> 创建小组</Button>
            <Button variant="outline" onClick={groups} disabled={busy} className="min-h-11"><Radio /> 查看附近小组</Button>
          </>
        )}
      </div>
    </section>
  )
}

export function ClipboardPanel({ data, busy, publish, take }: {
  data: Workspace
  busy: boolean
  publish: () => void
  take: () => void
}) {
  const latest = data.latest
  const prefs = data.shortcuts.preferences
  const mac = data.device.platform === "macos"
  const ready = data.mainOnline && !data.handingOff
  return (
    <section className="overflow-hidden rounded-xl border bg-card shadow-xs">
      <div className="flex flex-wrap items-center justify-between gap-3 border-b px-5 py-4">
        <h2 className="flex items-center gap-2.5 font-semibold">
          <Clipboard size={19} className="text-primary" /> {data.latestIsLocal ? "本地剪贴板副本" : "最新共享内容"}
        </h2>
        {data.latestPublisher && <span className="max-w-full truncate text-xs text-muted-foreground" title={data.latestPublisher}>来自 {data.latestPublisher}</span>}
      </div>
      {latest ? <ContentPreview item={latest} /> : (
        <div className="grid min-h-45 place-items-center p-5 text-center">
          <div>
            <span className="mx-auto mb-3 grid size-11 place-items-center rounded-xl bg-muted text-muted-foreground"><Clipboard size={21} /></span>
            <p className="font-medium">暂无共享内容</p>
            <p className="mt-2 text-sm text-muted-foreground">
              {data.canPublish ? "复制文本、图片、文件或文件夹后，即可发布。" : "主设备发布后，最新内容会显示在这里。"}
            </p>
          </div>
        </div>
      )}
      <div className="flex flex-wrap items-start justify-between gap-3 border-t bg-[#fafbfe] px-5 py-4">
        {data.canPublish && (
          <div className="space-y-2">
            <Button disabled={busy || !ready} onClick={publish} className="min-h-11"><ArrowUpFromLine /> 发布当前剪贴板</Button>
            {data.shortcuts.copyRegistered && <div><Keys shortcut={prefs.copyKey} mac={mac} /></div>}
          </div>
        )}
        <div className="space-y-2">
          <Button disabled={busy || !latest || data.handingOff || (!data.latestIsLocal && !data.mainOnline)} onClick={take}
            variant={data.canPublish ? "outline" : "default"} className="min-h-11">
            <ArrowDownToLine /> {data.latestIsLocal ? "复制本地副本" : "取到本机剪贴板"}
          </Button>
          {data.shortcuts.pasteRegistered && !data.latestIsLocal && <div><Keys shortcut={prefs.pasteKey} mac={mac} /></div>}
        </div>
      </div>
    </section>
  )
}

function formatBytes(bytes: number) {
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(2)} GiB`
  if (bytes >= 1024 ** 2) return `${(bytes / 1024 ** 2).toFixed(1)} MB`
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KB`
  return `${bytes} B`
}

function ContentPreview({ item }: { item: Item }) {
  const type = contentTypes[item.kind]
  const Icon = type.icon
  const bytes = item.parts.reduce((total, part) => total + part.bytes, 0)
  const hasPaths = item.kind === "files" || item.kind === "folders"
  const folders = item.parts.filter((part) => part.folder).length
  const files = item.parts.length - folders
  const counts = [folders && `${folders} 个文件夹`, files && `${files} 个文件`].filter(Boolean).join(" · ")
  const stamp = new Date(item.createdAt)
  return (
    <div className="min-h-45 p-5">
      <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
        <Badge variant="secondary" className="bg-accent text-accent-foreground"><Icon /> {folders && files ? "文件与文件夹" : type.name}</Badge>
        <span title={`${bytes.toLocaleString()} 字节`}>{hasPaths ? `${counts} · 共 ` : ""}{formatBytes(bytes)}</span>
        {Number.isFinite(stamp.valueOf()) && <><span aria-hidden>·</span><time dateTime={stamp.toISOString()}>{stamp.toLocaleString("zh-CN")}</time></>}
      </div>
      {item.kind === "text" && <pre className="mt-4 max-h-50 overflow-auto rounded-lg bg-muted/55 px-4 py-3 text-sm leading-relaxed whitespace-pre-wrap break-all">{item.preview}</pre>}
      {item.kind === "image" && (
        <div className="mt-4 flex items-center gap-3 rounded-lg bg-muted/55 px-4 py-3 text-sm">
          <Image size={22} className="text-primary" /> PNG 图片 · {item.dimensions?.join(" × ")} px
        </div>
      )}
      {hasPaths && (
        <ul className="mt-3 max-h-50 overflow-auto divide-y" aria-label="共享项目及大小">
          {item.parts.map((part, index) => {
            const PartIcon = part.folder ? Folder : File
            return (
              <li key={index} className="grid grid-cols-[auto_minmax(0,1fr)_auto] items-start gap-2.5 py-2.5 text-sm">
                <PartIcon size={17} className="mt-0.5 text-muted-foreground" aria-label={part.folder ? "文件夹" : "文件"} role="img" />
                <span className="break-all">{part.name}</span>
                <span className="text-xs leading-5 text-muted-foreground tabular-nums" title={`${part.bytes.toLocaleString()} 字节`}>{formatBytes(part.bytes)}</span>
              </li>
            )
          })}
        </ul>
      )}
    </div>
  )
}
