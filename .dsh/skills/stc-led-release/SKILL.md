---
name: stc-led-release
description: "发布 stc-led 桌面版：用 scripts/release.py 一次完成版本号更新、测试、release 构建、刷新 bin 桌面副本、生成 dist 版本包，并提交、打 tag、推送和发布 GitHub Release。"
whenToUse: "当用户要求给 stc-led / maxsun-fan-led 打包、刷新桌面快捷方式指向的版本、做发布前检查、发版、打 tag 或发布/重发 GitHub Release 时使用。"
---

# stc-led 打包与发布

所有构建、桌面副本刷新和 GitHub Release 都只走 [`scripts/release.py`](../../../scripts/release.py)。不要手工重复 `cargo build`、复制 exe、另造 zip 名字或在网页上手动上传资产；那样正是过去多个副本版本不一致的原因。

本流程参考 `C:\code\communicator\.dsh\skills\lanlink-release`，但产物名与本仓库的目录布局不同。

## 产物只有一个来源

| 位置 | 内容 | 谁维护 |
|---|---|---|
| `rust/target/release/stc-led-gui.exe`、`stc-led.exe` | cargo 的原始 release 输出 | 仅 `release.py` 构建一次 |
| `bin/stc-led-gui.exe` + `bin/stc-led.exe` | 桌面快捷方式 `stc-led-gui.lnk` 实际启动的副本（本机快捷方式指向 `C:\code\maxsun-fan-led\bin\stc-led-gui.exe`） | `release.py build` 原子替换（git 跟踪；随版本提交一起提交） |
| `dist/stc-led-v<版本>-win-x64/` | 同一批 bin 副本 + `README.md`（由 `packaging/windows/README.md` 生成）+ `SHA256SUMS.txt` + `gui.png` + `stc-led.png` | `release.py build` 重建 |
| `dist/stc-led-v<版本>-win-x64.zip` | 上面那个文件夹打成的 zip（顶层目录 `stc-led-v<版本>-win-x64/`） | `release.py build` |
| GitHub Release `v<版本>` | 只上传上面同一个 zip；下载列表和 SHA-256 由脚本追加到说明 | `release.py release` |

`bin/` 被 git 跟踪，所以 `build` 之后 `git status` 会看到两个 exe 修改，这是预期的；提交时把它们和源码/文档一起提交。`dist/` 被 `.gitignore` 忽略，只留在本地。`dist/` 里旧版本的文件夹和 zip 不删除（历史本地产物）。

## 运行环境

- Windows x64；需要 Python 3.10+、Rust 1.100+、Git；发布还需要已登录的 `gh`（`gh auth status` 成功）。
- 本机 `python` 可能是 Microsoft Store 的占位程序。若 `python --version` 不是真 Python，改用 DSH 内置解释器（先用 `load_workspace_dependencies` 取路径），本机为：
  `C:\Users\zunff\.dsh\dsh-runtimes\dsh-primary-runtime\dependencies\python\python.exe`
- 本机 cargo 在 `%USERPROFILE%\.cargo\bin`、默认不在 PATH；`release.py` 会自己把它补进 PATH。也可以先执行 `$env:Path="$env:USERPROFILE\.cargo\bin;$env:Path"`。
- 下文命令都从仓库根目录运行；把 `<py>` 换成可用的 Python 解释器。

## 只打包 / 刷新桌面副本（不发布）

```powershell
& <py> scripts/release.py build
# 已确认不需要测试时才用：
& <py> scripts/release.py build --skip-tests
```

它会先在 `rust/` 下跑 `cargo test`，再执行一次 `cargo build --release`；然后把 `rust/target/release` 的两个 exe 原子替换到 `bin/`（桌面快捷方式启动的就是这个副本），生成当前版本 `dist/stc-led-v<版本>-win-x64/` 文件夹与 `.zip`（含按同批 exe 计算的 `SHA256SUMS.txt`、包内 README 和截图），并打印每个产物的 SHA-256。不会提交、推送或碰 GitHub。`--dist-dir PATH` 可把 `dist` 版本包写到别的目录（试跑用；`bin/` 桌面副本仍会刷新）。

**运行中的 exe 不能被覆盖**：关闭窗口只是隐藏到托盘，必须先托盘右键「退出」（或确认 `Get-Process stc-led-gui` 没有结果）。脚本会在构建前检查 `bin/stc-led-gui.exe`、`bin/stc-led.exe` 是否被占用并给出明确报错；不要为了打包去杀用户正在用的实例而不说明。

## 正式发布（需要用户明确给出目标版本）

前提：

1. 要发布的代码改动（包括 `docs/releases/v<版本>.md` 发布说明）已经提交并推送到 `origin/main`，工作区干净；发布必须在 `main` 上。
2. 在 `docs/releases/v<版本>.md` 写好并提交给用户看的变更说明（新增、修复、已知限制）。不要在里面写下载大小/SHA-256，脚本会自动追加「下载与校验」一节。
3. **关闭正在运行的 stc-led-gui**（托盘右键「退出」）。Windows 不允许覆盖运行中的 exe，脚本会在构建前检测并给出明确报错。
4. 用户已明确同意发布该版本。版本号 `X.Y.Z` 是 semver，由用户指定或确认；不要自行猜测并公开发布。

一条命令完成剩余全部步骤：

```powershell
& <py> scripts/release.py release 0.3.5 --title "stc-led v0.3.5 — 桌面再次打开直接唤回托盘实例" --notes docs/releases/v0.3.5.md
```

执行顺序：

1. 预检：`main`、干净工作区、`gh auth`、`origin/main` 是 HEAD 祖先、本地/远端 tag 与 Release 不冲突、桌面 exe 未被占用、发布说明存在。
2. 把 `0.3.5` 写进 `rust/Cargo.toml`（`[package]`）、`rust/Cargo.lock`（`stc-led` 包）、`README.md`（`Rust 主程序已到 **vX.Y.Z**` 那一处标记）、`rust/README.md`（标题 `# stc-led (Rust, vX.Y.Z)`）。不要手改这些版本字段。
3. 测试 → release 构建一次 → 原子刷新 `bin/stc-led-gui.exe` / `bin/stc-led.exe` → 生成 `dist/stc-led-v<版本>-win-x64/` 与 `.zip`。
4. 提交 `chore(release): v<版本>`（版本文件 + 更新后的 `bin/` 两个 exe），创建附注 tag `v<版本>`，推送 `main` 和 tag。
5. 创建**草稿** Release，只上传同一个 `stc-led-v<版本>-win-x64.zip`，写入说明与校验值，最后才设为 published + latest。
6. 打印 Release URL、桌面副本路径、各资产大小和 SHA-256。

常用选项：

- `--title`：Release 标题与附注 tag 的消息；默认 `stc-led v<版本>`。
- `--notes`：发布说明 Markdown 路径，默认 `docs/releases/v<版本>.md`。
- `--skip-tests`：只限用户明确要求跳过；发版默认必须跑测试。

发布说明模板：

```markdown
一句话概括这个版本。

## 新增
- ...

## 修复
- ...

## 已知限制
- ...
```

## 桌面再次打开（v0.3.5+ 行为，改动 GUI 时不要回退）

`rust/src/gui.rs` 第一个实例持有 `Local\stc-led-gui-single-instance` 互斥量，并创建一个隐藏的顶层激活窗口。再次普通启动 `stc-led-gui.exe`（双击桌面快捷方式就是这种）时，第二个进程：

1. `AllowSetForegroundWindow(ASFW_ANY)`，并 `PostMessageW(HWND_BROADCAST, RegisterWindowMessageW("stc-led-gui-show-window-v1"), 0, 0)`；
2. 写日志 `another instance is already running; asked it to show the window (...)` 后立即退出。

第一实例的 WndProc 收到注册消息后置 `SHOW_PENDING` 并 `request_repaint()`，走到与托盘左键相同的 `show_window`（`Visible(true)` / `Minimized(false)` / `Focus`），所以隐藏在右下角通知区域（包括 `^` 溢出区）的窗口会被直接显示并置前。`--autostart` 触发的第二个实例只记日志并静默退出，不弹窗。

手工验证（会短暂显示窗口）：

```powershell
$gui = "C:\code\maxsun-fan-led\bin\stc-led-gui.exe"
Start-Process $gui --ArgumentList "--autostart"; Start-Sleep 3   # 隐藏到托盘
Get-Process stc-led-gui | Select-Object Id                    # 1 个进程
Start-Process $gui; Start-Sleep 2                              # 桌面再次打开
Get-Process stc-led-gui | Select-Object Id                    # 仍是 1 个进程，窗口已显示/置前
```

不要用 `taskkill` 之类误杀正在运行的用户实例；确实要替换 exe 时先说明，再让用户托盘「退出」。

## 失败与续跑

- **构建/测试失败**：脚本会把已改写的版本文件恢复到 git 干净状态；修复后重跑同一命令。看最后一段错误和 `git status`。
- **网络/TLS 抖动**：`git fetch/push`、`gh` 都带自动重试。`gh auth status` 报 TLS handshake timeout 通常是暂时网络问题，不是没登录；稍后重跑或先测 `git ls-remote origin`。
- **提交已产生但推送/上传失败**：版本文件与 tag 已在本地。先确认 `git log -1 --oneline` 是 `chore(release): v<版本>` 且 `git status` 干净，然后**重跑同一条 release 命令**。脚本识别 `rust/Cargo.toml` 已是目标版本，会复用本地 tag、补推、复用草稿 Release 并以 `--clobber` 补传缺失资产；不要手工删除 tag 或重建版本提交。
- **`bin\stc-led-gui.exe` 被占用**：打开托盘右键「退出」（必要时确认 `Get-Process stc-led-gui` 已退出）后重跑；不要杀掉用户正在用的窗口而不说明。
- 任何一步失败都要如实报告卡在哪里、哪些远端状态已改变（是否已 push/tag、是否留下 draft Release）；不要把未完成的发布说成已发布。

## 发布后核对

```powershell
git status -sb
git log -1 --oneline
gh release view v0.3.5 --json isDraft,url,assets,body
Get-FileHash bin\stc-led-gui.exe, rust\target\release\stc-led-gui.exe -Algorithm SHA256
Get-FileHash bin\stc-led.exe, rust\target\release\stc-led.exe -Algorithm SHA256
# dist 里的 SHA256SUMS.txt 应与 bin/ 的两个 exe 一致；zip 内 exe 应与 bin/ 相同
```

Release 必须是 `isDraft: false`，资产名与 `dist/` 中脚本生成的产物一致；资产的 SHA-256 应与脚本输出、Release 说明一致。只读检查或用户问「发了吗」时，用这些命令回答，不要触发构建或发布。
