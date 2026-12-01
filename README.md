# 合肥庐阳区杨洋工具箱 · 局域网剪贴板

独立的 Windows、macOS、Linux 和 Android 工具。Rust 负责局域网通信和持久化，Tauri 内的 React 界面使用 Tailwind CSS 和 shadcn/ui。Android 通过系统剪贴板和文件选择器读写内容。

Windows x64 绿色版下载后双击 EXE 即可打开。它使用系统的 Microsoft Edge WebView2 Runtime。若系统缺少运行时，可到微软官网下载。 [WebView2 Runtime 下载](https://developer.microsoft.com/microsoft-edge/webview2/#download-section)

## 两台设备怎么使用

1. 在同一局域网打开工具箱。先在「剪贴组」中创建小组，填写名称即可。新建小组默认使用自由模式，也可以选择主设备模式和设置加入口令。
2. 其他设备从「附近剪贴组」选中小组并点击「加入」。需要口令的小组会提示输入。点顶部刷新可重新查找附近小组，也可以按管理员设备地址和小组名加入。
3. 打开「我的小组」切换当前小组。每台设备可以保存多个小组，复制、粘贴和右键长按操作使用当前小组。每个小组保留自己的最新共享内容。
4. 小组的管理设备可切换模式、暂停加入、修改口令和移出成员。已移出的设备需经允许后才能再次加入。成员可以直接退出，离线时会在重新连接后同步退出记录。
5. 成员可以申请成为管理员或主设备。当前管理设备同意后会交接小组模式、最新共享内容和加入设置。每台电脑的「允许组内设备自动接管」独立保存。

自由模式下，任意成员都能用局域网复制发布文本、图片、文件和文件夹。在线的管理员设备为小组保留最新内容并供成员取用。主设备模式由主设备发布，其他成员可使用局域网粘贴或「取到本机剪贴板」。升级前建立的小组沿用主设备模式，参与自由模式发布的设备需要使用 0.3.0 或更新版本。

可在文件管理器中同时选择文件和文件夹，按局域网复制。接收端取用后可在目标目录粘贴，子目录和空文件夹都会保留。每次最多选择 128 项，合计上限为 4 GiB。工作台显示来源设备、文件和文件夹名称、单项大小和总大小。共享文件夹时，发送端、接收端和小组管理设备都需要 0.3.4 或更新版本。仅共享普通文件时，单次合计超过 128 MiB 需要 0.2.2 或更新版本。

小组配置、成员和当前小组保存在本机。每个小组也保留最近一次在本机发布或取用的副本。管理设备离线时，可以在工作台点击「复制本地副本」。

新建小组默认开放加入，口令留空时同一局域网的设备可以直接加入。升级保留 0.1 版的成员和共享内容，原有小组初始暂停加入。使用开放加入和多组管理时，请在各设备上使用 0.2 或更新版本。

设备信息显示在桌面侧栏左下角和安卓底部导航上方。点击 IP 地址可复制，多个地址可展开查看。点击设备名称可自定义显示名称，也可恢复系统名称。自定义名称保存在本机。应用内的「帮助」提供按功能编排的操作指南。

在「剪贴组 → 我的小组」点击名称旁的「改名」可修改本机管理的小组。组员使用 0.3.1 或更新版本时会看到更新后的名称。

## Android 收发和安装 APK

1. 让手机和电脑连接同一个网络，在手机加入电脑的剪贴组。附近发现不可用时，在「剪贴组 → 按地址加入」填写电脑端显示的 IPv4 地址和小组名。
2. 在电脑上复制文件、截图或文字并发布。打开手机工作台，点「局域网粘贴」。文本和图片可以粘贴到接受相应格式的应用。
3. 文件收取后会进入「历史」。点 APK 条目的「安装 APK」打开 Android 的安装确认。首次安装时，Android 可能提示允许此应用安装未知来源的应用，授权后返回历史重新点「安装 APK」。
4. 在手机发送时，从其他应用复制后回到工作台点「局域网复制」，或点「选择文件发送」并使用系统文件选择器。

「历史」保留取用过的文本、图片和文件。每条显示接收时间、发送设备的显示名称、小组和大小。同一份内容重新取用会更新已收到的来源名称，保留一条记录。点记录右侧的「删除」可清理记录及应用保存的接收副本。可按类型和接收日期筛选，点「管理」批量删除。顶部的「清空历史」涵盖所有类型和日期。通过「保存」导出的副本由系统文件管理器管理。

## 快捷键和手势

| 桌面环境 | 默认局域网复制 / 粘贴 | 备用入口 |
| --- | --- | --- |
| Windows | Ctrl + Alt + Shift + F9 / F10 | 托盘、窗口、右键长按 |
| macOS | Command + Option + Shift + F9 / F10 | 菜单栏、窗口、右键长按 |
| Linux X11 | Ctrl + Alt + Shift + F9 / F10 | 托盘、窗口、右键长按 |
| Linux Wayland | 使用桌面环境自定义快捷键调用程序命令 | 托盘、窗口 |

打开「设置」可以重新录入组合键，修饰键按下顺序不限。应用会显示注册结果。局域网复制会尝试复制目标窗口的选中内容，选区为空或只有空白时，发布模拟复制前的剪贴板内容。局域网粘贴会先取用共享内容，确认焦点并等待修饰键释放后再发送粘贴操作。macOS 可能需要在系统设置中开放辅助功能和本地网络权限。Wayland 的剪贴板支持取决于合成器提供的剪贴板接口。

Windows 的「设置」提供「开机自启动」，默认关闭。开启后，当前用户登录 Windows 时工具箱会在系统托盘启动。

「右键长按」默认关闭。启用后可在 0.5–5 秒之间调整触发时间，默认 2 秒。当前小组允许本机发布时，长按会先尝试从原窗口复制选区，再打开操作菜单。选区有内容时点击「发布选中内容」，选区为空或只有空白时点击「发布当前剪贴板」即可共享。程序支持 `--publish` 和 `--take`，可在系统快捷键设置中绑定到这两个命令。`--take` 将内容放入剪贴板供手动粘贴。`--tray` 启动至托盘。

## 开发和构建

先安装 Rust 和 Node.js，以及对应平台的 [Tauri 构建依赖](https://v2.tauri.app/start/prerequisites/)。Windows 使用 MSVC 工具链和 WebView2。macOS 使用 Xcode Command Line Tools。Linux 使用 GTK、WebKitGTK 及托盘相关开发库。

```sh
npm ci
npm run tauri -- dev
```

在目标操作系统上运行 `npm run tauri -- build`。Windows 默认生成可直接运行的 EXE。构建时用 `--target x86_64-pc-windows-msvc` 指定 x64，产物在 `target/x86_64-pc-windows-msvc/release/`。

Android 使用 Android SDK、JDK 21 和 NDK，设置 `ANDROID_HOME`、`JAVA_HOME` 和 `NDK_HOME`。测试 APK 包含 ARM64 和 x86_64，后者用于 MuMu 等模拟器。[Tauri Android 环境配置](https://v2.tauri.app/start/prerequisites/#android)

```sh
rustup target add aarch64-linux-android x86_64-linux-android
npm run tauri -- android build --ci --debug --apk --target aarch64 x86_64
```

```sh
npm run build
cargo test -p ay-lan-clipboard-core
cargo test -p aaron-yang-lan-clipboard
```

数据存放在 Tauri 的应用本地数据目录 `com.aaronyang.lanclipboard`。工作组和设备身份、快捷键设置、最新共享内容分开存放。首用时如收到 Windows 防火墙提示，可选择允许本应用在当前受信任的专用网络中通信。

## 自动构建与发布

向 `main` 推送或提交 PR 时，GitHub Actions 会构建前端并运行 Rust 工作区测试。维护者可从 `main` 手动运行 Windows and Android Release，也可以推送与项目版本一致的 `vX.Y.Z` 标签。Windows 绿色 EXE 和签名 APK 都通过校验后才会发布。

[下载 Windows x64 绿色 EXE、Android 通用 APK 和 SHA-256 校验文件](https://github.com/ay2015/AaronYangLanClipboard/releases)

Android 发布使用仓库 Actions secrets 中的 `ANDROID_RELEASE_KEYSTORE_BASE64` 和 `ANDROID_RELEASE_KEYSTORE_PASSWORD`。后续版本须继续使用同一签名密钥。安装过调试版的设备首次迁移到正式版时，需要先卸载调试版。

## 许可证

[MIT](LICENSE)

部分界面组件沿用 shadcn/ui 的许可，Android 工程中的 Gradle Wrapper 沿用 Apache 2.0 许可。 [shadcn/ui](src/components/ui/LICENSE) · [Gradle Wrapper](src-tauri/gen/android/gradle/LICENSE)
