export interface Device {
  id: string
  name: string
  platform: string
  online: boolean
}

export const groupModes = {
  free: { title: "自由模式", description: "每台成员设备都能发布和取用", authority: "管理员", member: "成员" },
  mainDevice: { title: "主设备模式", description: "主设备发布，其他设备取用", authority: "主设备", member: "副设备" },
} as const

export type GroupMode = keyof typeof groupModes

export interface NearbyGroup {
  id: string
  name: string
  device: { id: string; name: string; addresses: string[] }
  codeRequired: boolean
  mode: GroupMode
}

export interface Item {
  id: string
  kind: "text" | "image" | "files" | "folders"
  createdAt: number
  preview: string
  dimensions: [number, number] | null
  parts: { name: string; bytes: number; folder?: boolean }[]
}

export interface HistoryEntry {
  id: string
  groupId: string
  groupName: string
  publisher: string
  receivedAt: number
  item: Item
}

export interface HistoryDeletion {
  removed: number
  retainedCopies: number
  pendingCleanup: boolean
}

export function formatBytes(bytes: number) {
  if (bytes >= 1024 ** 3) return (bytes / 1024 ** 3).toFixed(2) + " GiB"
  if (bytes >= 1024 ** 2) return (bytes / 1024 ** 2).toFixed(1) + " MB"
  if (bytes >= 1024) return (bytes / 1024).toFixed(1) + " KB"
  return bytes + " B"
}

export interface Group {
  id: string
  name: string
  leaderId: string
  mode: GroupMode
  devices: Device[]
  blocked: Device[]
  admission: { open: boolean; code: string } | null
}

export interface GroupSummary {
  id: string
  name: string
  isMain: boolean
  mode: GroupMode
}

export interface HandoffRequest {
  groupId: string
  groupName: string
  deviceName: string
  ticket: string
  problem: string | null
  mode: GroupMode
}

export interface Preferences {
  copyKey: string
  pasteKey: string
  gestureEnabled: boolean
  holdMs: number
}

export interface ShortcutStatus {
  preferences: Preferences
  available: boolean
  gestureAvailable: boolean
  copyRegistered: boolean
  pasteRegistered: boolean
  warning: string | null
}

export interface Workspace {
  device: Device
  systemDeviceName: string
  customDeviceName: string | null
  group: Group | null
  groups: GroupSummary[]
  nearbyGroups: NearbyGroup[]
  autoHandoff: boolean
  latest: Item | null
  latestPublisher: string | null
  latestIsLocal: boolean
  canPublish: boolean
  incoming: HandoffRequest[]
  outgoing: string | null
  mainOnline: boolean
  handingOff: boolean
  discoveryActive: boolean
  notice: { id: string; message: string } | null
  shortcuts?: ShortcutStatus
  addresses?: string[]
  localIps: string[]
}

export interface QuickMenu {
  groupId: string | null
  selection: string | null
  fromSelection: boolean
}

export interface Feedback {
  message: string
  error: boolean
}

export function displayKey(shortcut: string, mac: boolean) {
  const labels: Record<string, string> = {
    control: "Ctrl", ctrl: "Ctrl", alt: mac ? "Option" : "Alt", shift: "Shift",
    super: mac ? "Command" : "Win", meta: mac ? "Command" : "Win",
  }
  const keys = shortcut.split("+").map((key) => key.trim())
  const priority = ["Ctrl", "Win", "Command", "Alt", "Option", "Shift"]
  return keys.map((key) => labels[key.toLowerCase()] ?? key.replace(/^Key|^Digit/, ""))
    .sort((left, right) => {
      const order = (key: string) => priority.includes(key) ? priority.indexOf(key) : priority.length
      return order(left) - order(right)
    })
}

export function platformName(platform: string) {
  return ({ windows: "Windows", macos: "macOS", linux: "Linux", android: "Android" })[platform] ?? platform
}
