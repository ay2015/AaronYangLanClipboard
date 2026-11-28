import { ArrowDownToLine, ArrowUpFromLine, ChevronDown, Clipboard, Copy, File, Folder, FolderOpen, Image, Laptop, Monitor, Plus, Radio, Text } from "lucide-react"
import { Popover } from "radix-ui"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Keys } from "@/components/shortcut-editor"
import { formatBytes, type Item, type Workspace } from "@/lib/api"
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

export function DeviceIp({ addresses, touch, disabled, copy }: {
  addresses: string[]
  touch: boolean
  disabled: boolean
  copy: (ip: string) => void
}) {
  const [ip, ...others] = addresses
  if (!ip) return <span className="px-1.5 text-xs text-muted-foreground">未获取到局域网 IP</span>

  return (
    <div className="flex shrink-0 items-center gap-0.5">
      <Button type="button" variant="ghost" size="xs" title="复制本机 IP" aria-label={`复制本机 IP ${ip}`}
        className={cn("group justify-start text-muted-foreground", touch ? "h-11" : "h-8")}
        disabled={disabled} onClick={() => copy(ip)}>
        <span aria-hidden>IP</span>
        <span className="font-mono text-foreground group-hover:text-primary">{ip}</span>
        <Copy aria-hidden />
      </Button>
      {others.length > 0 && (
        <Popover.Root>
          <Popover.Trigger asChild>
            <Button type="button" variant="ghost" size="icon-xs" title="其他本机 IP" aria-label="其他本机 IP"
              className={cn("text-muted-foreground", touch ? "h-11 w-9" : "h-8")} disabled={disabled}>
              <ChevronDown aria-hidden />
            </Button>
          </Popover.Trigger>
          <Popover.Portal>
            <Popover.Content side="top" align="end" sideOffset={6} collisionPadding={8} aria-label="其他本机 IP"
              className="z-50 grid max-h-56 min-w-40 gap-0.5 overflow-y-auto rounded-lg border bg-card p-1 shadow-lg">
              {others.map((address) => (
                <Popover.Close asChild key={address}>
                  <Button type="button" variant="ghost" size="sm" aria-label={`复制本机 IP ${address}`}
                    className={cn("w-full justify-between font-mono", touch && "h-11")}
                    disabled={disabled} onClick={() => copy(address)}>{address}<Copy aria-hidden /></Button>
                </Popover.Close>
              ))}
            </Popover.Content>
          </Popover.Portal>
        </Popover.Root>
      )}
    </div>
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

export function ClipboardPanel({ data, busy, android, publish, take, pickFiles }: {
  data: Workspace
  busy: boolean
  android: boolean
  publish: () => void
  take: () => void
  pickFiles: () => void
}) {
  const latest = data.latest
  const shortcuts = data.shortcuts
  const mac = data.device.platform === "macos"
  const ready = data.mainOnline && !data.handingOff
  return (
    <section className="flex flex-col overflow-hidden rounded-xl border bg-card shadow-xs">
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
      <div className={cn("flex flex-wrap items-start justify-between gap-3 bg-[#fafbfe] px-5 py-4", android ? "order-first border-b" : "border-t")}>
        {data.canPublish && (
          <div className={cn("space-y-2", android && "flex-1")}>
            <Button disabled={busy || !ready} onClick={publish} variant={android ? "outline" : "default"}
              className={cn("min-h-11", android && "w-full")}><ArrowUpFromLine /> {android ? "局域网复制" : "发布当前剪贴板"}</Button>
            {shortcuts?.copyRegistered && <div><Keys shortcut={shortcuts.preferences.copyKey} mac={mac} /></div>}
          </div>
        )}
        <div className={cn("space-y-2", android && "flex-1")}>
          <Button disabled={busy || !latest || data.handingOff || (!data.latestIsLocal && !data.mainOnline)} onClick={take}
            variant={data.canPublish && !android ? "outline" : "default"} className={cn("min-h-11", android && "w-full")}>
            <ArrowDownToLine /> {data.latestIsLocal ? "复制本地副本" : android ? "局域网粘贴" : "取到本机剪贴板"}
          </Button>
          {shortcuts?.pasteRegistered && !data.latestIsLocal && <div><Keys shortcut={shortcuts.preferences.pasteKey} mac={mac} /></div>}
        </div>
        {android && data.canPublish && <Button variant="ghost" className="min-h-10 w-full" disabled={busy || !ready} onClick={pickFiles}>
          <FolderOpen /> 选择文件发送
        </Button>}
      </div>
    </section>
  )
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
