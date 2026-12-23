# 铭瑄 MS-Challenger H610M-H V1 WIFI 风扇 ARGB 灯控调研与自制控制

日期：2026-12-20  
目标机器：`Maxsun MS-Challenger H610M-H V1 WIFI`，BIOS `E1.7G`（2026-07-29，V2/V1/V0 分支最新版），CPU `i3-14100F`，Windows 11。

## 最终结果（2026-12-20 更新）

**问题已经解决到“驱动栈正常、STC MCU 能通信、颜色帧写入成功、实际灯珠已确认变绿”这一步。** 实际做法是直接用 `pnputil` 安装官方签名驱动包，没有刷 BIOS、没有改 UEFI 变量、也没有重启。Rust 主程序已到 **v0.3.5**：保留 v0.2.0 的默认 0 ms 等待和常驻 REPL，并新增与 communicator 同款 egui/eframe 0.38.1 的图形页面、系统托盘、睡眠唤醒重连、开机自启和上次颜色持久化。v0.3.5 新增「再次从桌面打开时直接唤回右下角托盘里的已有实例」，并把打包/发版统一到 `scripts/release.py`（见 [打包 skill](.dsh/skills/stc-led-release/SKILL.md) 与 [v0.3.5 发布说明](docs/releases/v0.3.5.md)）。

| 检查项 | 修复前 | 现在 |
|---|---|---|
| I2C0 `PCI\VEN_8086&DEV_7ACC` 的 Service | 空，`oem20.inf` 空占位驱动 | **`iaLPSS2_I2C_ADL`**，状态 OK |
| I2C0 驱动栈 | `\Driver\ACPI, \Driver\pci` | `\Driver\iaLPSS2_I2C_ADL, \Driver\ACPI, \Driver\pci` |
| DriverStore `ialpss2_i2c_adl.inf_*` | 不存在 | **存在**（`...\ialpss2_i2c_adl.inf_amd64_778b19a5f4d49cba`） |
| DriverStore `ialpss2_gpio2_adl.inf_*` | 不存在 | **存在**（`...\ialpss2_gpio2_adl.inf_amd64_e11257f05c0c2f89`） |
| `ACPI\STC0001\1` | 不存在 | **存在**，父设备是 I2C0，状态 OK |
| STC 驱动服务 | 未注册/未启动 | **`StcMcuI2cDriver` 正在运行**（17.31.6.621） |
| `\\.\STC0001` | Win32=2 文件不存在 | **能打开**（Win32=0） |
| 自制工具 `stc-led.exe status` | 打不开设备 | **MCU 有响应**：`ISK0001FW0012AP...`，版本字段 `0012`，通道 LED 数 `64 + 64` |
| 自制工具 `stc-led.exe fill` | — | **发送 389 字节帧成功，退出码 0**；初版 G,B,R 发 `FF6600` 显示蓝色，已修正为 G,R,B；Rust v0.1.0 发 `00FF00` 后你已确认绿色。v0.2.0 优化后再次发 `FF0000`，等待确认 |

`stc-led.exe status --verbose` 的真实 MCU 响应（64 字节）：

```
49 53 4B 30 30 30 31 46 57 30 30 31 32 41 50 00  |ISK0001FW0012AP.|
15 38 9E 43 48 02 50 57 4F 53 06 00 00 00 00 00  |.8.CH.PWOS......|
06 00 00 00 00 00 40 40 32 30 32 35 30 36 33 30  |......@@20250630|
00 42 54 30 30 30 33 00 00 00 00 00 00 00 00 00  |.BT0003.........|
```

`40 40` 即两个通道各 64 颗 LED，与 `stc-led.exe` 解析结果一致。

> **颜色顺序修正记录：** 初版工具按 G,B,R 发送了 `FF6600`（本意橙色），实物显示为蓝色；对照 HAL 代码后确认输入是 Windows `COLORREF`（`0x00BBGGRR`），实际线序是 **G,R,B**。修正后 Rust v0.1.0 发送 `00FF00`，你已确认风扇显示绿色。v0.2.0 把默认 I/O 等待从 50 ms 优化为 0 ms，并重新发送 `FF0000` 红色测试帧，等待你确认。  
> - 如果显示红色：优化后的默认参数、驱动、MCU、协议、颜色顺序全部验证通过，**不需要重启，也不需要进 BIOS**。  
> - 如果不是红色：运行 `.\bin\stc-led.exe fill FF0000 --wait-ms 50` 对比；仍不行再检查接线或 BIOS 的 `LED Configuration → External Control`。详见第 5 节。

---

## 1. 根因复盘

### 1.1 真正卡住的是 Intel I2C0 功能驱动

MaxsunSync2 和自制工具都走同一条用户态路径：

```
MaxsunSync2.exe / stc-led.exe
  └─ Aac_StcMcuMBLight\AacHal_x64.dll 或自写协议
       └─ CreateFileA("\\\\.\\STC0001")
            └─ StcMcuI2cDriver.sys（17.31.6.621）
                 └─ ACPI\STC0001（实际实例 ACPI\STC0001\1）
                      └─ Intel LPSS I2C0（PCI 00:15.0，DEV_7ACC）
                           └─ STC MCU，I2C 从地址 0x43
                                └─ 5V 3-pin ARGB 插针
```

修复前：

- `ACPI\STC0001` 不存在，`StcMcuI2cDriver` 没有设备可绑定，`\\.\STC0001` 不存在。
- I2C0 虽然设备状态正常，但绑定的是 Intel 芯片组包的空占位驱动：
  - `oem20.inf`（`AlderLakePCH-SSystemLPSS.inf`，`Needs_NO_DRV`）
  - `Service` 为空，驱动栈只有 `ACPI + pci`
  - 它只是“消黄叹号/改设备名”的占位驱动，不做 I2C 传输。
- 官方 `Intel_SerialIO_600_30.100.2131.26.zip` 里的 `iaLPSS2_I2C_ADL` 驱动包和服务在本机都不存在。

**安装官方 `iaLPSS2_I2C_ADL` 驱动包后，I2C0 立刻绑定成功；紧接着 Windows 在 I2C0 下枚举出 `ACPI\STC0001\1`，铭瑄的 `StcMcuI2cDriver` 也自动加载了。**

也就是说：**`ACPI\STC0001` 的缺失是 I2C0 没有功能驱动导致的结果，不是另一个需要改 BIOS 的独立开关。** 这一点修正了之前仅凭固件字符串作出的“需要开启 BIOS External Control”的推断；实际结果证明不需要动 BIOS。

### 1.2 为什么之前 Intel 安装程序“修复成功”却没有效果

修复前后的对比：

- 修复事件显示：2026-12-20 20:19，`MsiInstaller` 记录 Intel Serial IO MSI “Reconfiguration success”，但没有安装任何 ADL 驱动。
- `DriverStore` 里仍没有 `ialpss2_i2c_adl.inf_*`，I2C0 的 Service 仍为空。
- Intel 安装程序在临时目录 `C:\Users\zunff\AppData\Local\Temp\IIF3C02.tmp\x64\ADL\Win10\` 解出了驱动文件，但没有把它们送进 DriverStore。
- 没有发现待重启安装的驱动（`PendingFileRenameOperations` 里没有相关项），所以重启也解决不了。

**有效的做法**：用 `pnputil /add-driver <官方 INF> /install` 直接安装官方签名的 ADL I2C 和 GPIO2 驱动包。安装结果：

- I2C 驱动包 `oem22.inf`，服务 `iaLPSS2_I2C_ADL`
- GPIO2 驱动包 `oem23.inf`，服务 `iaLPSS2_GPIO2_ADL`
- 同时匹配并安装了 6 个 I2C 控制器（7ACC、7ACD、7ACE、7ACF、7AFC、7AFD）和 `ACPI\INTC1056` GPIO 控制器。

### 1.3 和官方反馈吻合

官方 RGB 问题列表 #28（B760ITX D5 WIFI）的官方回复是：

> “IO 驱动安装为 Intel LPSS，未能挂载 I2C 驱动，主板官网下载安装 Serial IO 驱动后，STC 设备驱动才正常抓取，灯控也能正常抓到主板。”

本机实际就是这一条。其他相关记录：#43 “重点看 I2C STC Driver 是否正常挂上”；#86 “未挂载 STC 驱动，安装驱动后恢复正常”；#116 同型号 H610M-H V1 WIFI 的用户在更新 MaxsunSync2 后恢复。

### 1.4 MaxsunSync2 本身的状态

- 当前 `C:\Program Files (x86)\Maxsun\MaxsunSync2\MaxsunSync2.exe` 仍不存在，注册表卸载项、计划任务、`C:\ProgramData\Maxsun\MaxsunSync2` 残留还在。
- 这不影响自制工具 `stc-led.exe`，它不依赖 MaxsunSync2。
- 如果还想要官方图形界面，做完驱动后从官方页面重新安装最新版 MaxsunSync2（2026-12-15 页面最新为 `2.0.14.2`）。

---

## 2. 本次实际改动记录

- 以管理员权限运行了 `tools\Install-ADL-Pnp.ps1`，它只调用系统 `pnputil.exe`：
  - 添加并安装 `iaLPSS2_I2C_ADL.inf`（官方包内，签名有效）
  - 添加并安装 `iaLPSS2_GPIO2_ADL.inf`（官方包内，签名有效）
  - 执行 `pnputil /scan-devices`
- 运行结果：I2C0 服务由空变为 `iaLPSS2_I2C_ADL`；`ACPI\STC0001\1` 出现；`StcMcuI2cDriver` 自动绑定并运行。
- **没有修改 BIOS、没有改 UEFI 变量、没有刷写固件、没有重启。**
- 安装日志：`logs\adl-pnp_20261220_202829.log`；机器可读结果：`logs\adl-pnp-result.json`。
- 成功安装了官方驱动后，**不需要再运行 Intel 安装程序的“修复”模式**，也不需要卸载重装。

---

## 3. 自制软件控制

### 3.1 命令行工具

文件：

- **主实现（Rust）**：[bin/stc-led.exe](bin/stc-led.exe)；源码 [rust/src/main.rs](rust/src/main.rs)，工程 [rust/Cargo.toml](rust/Cargo.toml)
- **图形页面（Rust）**：[bin/stc-led-gui.exe](bin/stc-led-gui.exe)；源码 [rust/src/gui.rs](rust/src/gui.rs)
- C 参考源码：[src/stc-led.c](src/stc-led.c)（仅作协议对照，已不再随主程序分发）
- 只读诊断：[tools/Diagnose-StcLed.ps1](tools/Diagnose-StcLed.ps1)

它直接通过铭瑄已签名驱动暴露的 `\\.\STC0001` 发与官方 HAL 相同的协议；**不需要自己写内核驱动**。在本机普通（非管理员）PowerShell 中已经可以打开设备并完成通信。

**安全边界：** Rust 程序只调用 `CreateFileW("\\\\.\\STC0001")`、两个 LED 事务 IOCTL（`0x4001C00` 开 / `0x4001C04` 关）、以及“探测 1 字节 `00`”和“颜色帧”两类固定格式。没有 raw command 入口，不访问风扇 PWM、EC、SMBus、WMI、BIOS/UEFI 变量，也不写任何风扇曲线或温度设置。STC 单片机是 ARGB 灯控专用 MCU；风扇温控 PWM 由另一套硬件/BIOS 管理。

```powershell
cd C:\code\maxsun-fan-led

# 读取 MCU 版本/通道 LED 数量（当前实测 64 + 64）
.\bin\stc-led.exe status --verbose

# 全部灯设成绿色（已用 Rust 版发送测试）
.\bin\stc-led.exe fill 00FF00

# 蓝 → 红 渐变
.\bin\stc-led.exe gradient 0000FF FF0000

# 关灯
.\bin\stc-led.exe off

# 只生成帧，不访问设备
.\bin\stc-led.exe fill FF6600 --dry-run --verbose

# 显式指定通道 LED 数量（当前探测正常，一般不需要）
.\bin\stc-led.exe fill FF6600 --counts 64,64

# v0.2.0：默认 I/O 等待已从 50 ms 优化为 0 ms；需要时可强制回退
.\bin\stc-led.exe fill FF0000 --wait-ms 50

# v0.2.0：常驻模式，一次打开设备/探测，后续从 stdin 收命令（适合动画脚本）
"fill 00FF00" | .\bin\stc-led.exe repl --counts 64,64

# 内置自检
.\bin\stc-led.exe selftest
```

Rust 构建（本机工具链在 `C:\Users\zunff\.cargo\bin`，但当前 PowerShell 的 PATH 没包含它）：

```powershell
$env:Path="$env:USERPROFILE\.cargo\bin;$env:Path"
cd C:\code\maxsun-fan-led\rust
cargo test
cargo build --release
Copy-Item .\target\release\stc-led.exe ..\bin\stc-led.exe -Force
Copy-Item .\target\release\stc-led-gui.exe ..\bin\stc-led-gui.exe -Force
```

Rust CLI 直接 FFI 调用 kernel32，没有第三方 crate；`cargo test` 的 4 个单元测试、`selftest` 和真实硬件 `status` 都已通过。v0.3.4 的 GUI 额外使用 `egui = "=0.38.1"`、`eframe = "=0.38.1"` 和 `tray-icon 0.28.0`（与 `C:\code\communicator` 的 egui/eframe 版本对齐）。

验证状态：

- 已通过：Rust `cargo test`（4/4）、`selftest`、`--dry-run`、`status --verbose` 真实 MCU 响应、颜色帧写入成功（C 版和 Rust 版）。
- 实物反馈：初版 G,B,R 顺序下 `fill FF6600` 显示蓝色（说明写入生效，但字节顺序错位）；已改为 G,R,B，Rust v0.1.0 发送 `00FF00` 后已确认绿色。
- v0.2.0 优化：默认 wait 0 下 `status` 20/20 通过；已发送 `FF0000` 红色测试帧，等待确认。

### 3.2 从官方 HAL 还原的协议

来自 `AacHal_x64.dll`（v1.08.00，SHA-256 `977971CD98713C1494046C24864C25D4F7C607467154B3E4DD0D5D4F8F8B3183`）的 `checkI2cStcMcuExist` 和 `SetEffect`：

1. 探测：
   - `WriteFile` 写入 1 字节：`00`
   - `ReadFile` 读取 64 字节
   - 要求 `resp[0..2] == 'I','S','K'`，`resp[0x0D] == 'A'`，`resp[0x0E] == 'P'`
   - 把 `resp[9..12]` 当作 ASCII 数字（`atoi`）：
     - 若值 ≥ 5：`count1 = resp[0x26]`，`count2 = resp[0x27]`（至少一个非 0）
     - 否则：`count1 = 128`，`count2 = 0`
   - 本机实际：`resp[9..12] = "0012"` → 12，`resp[0x26]=0x40`，`resp[0x27]=0x40` → 64 + 64。
2. 设置颜色帧（HAL 的静态颜色路径）：
   ```
   00 53 02 <count1> <count2>
   G0 R0 B0
   G1 R1 B1
   ...
   ```
   - 每颗 LED 3 字节，顺序是 **G, R, B**。HAL 接收的 dword 是 Windows `COLORREF`（`0x00BBGGRR`），代码依次取 `(color>>8)`、`(color&0xff)`、`(color>>16)`，所以线上实际是 G、R、B。
   - 总长度 `5 + 3*(count1+count2)` 字节；本机为 `5 + 3*128 = 389`。
   - 设备 I/O 使用 `FILE_FLAG_OVERLAPPED` 和 `OVERLAPPED` 事件；HAL 每次写完/读完 `Sleep(50)` 再 `GetOverlappedResult`。本工具 v0.2.0 默认等待 0 ms（实测可靠），需要时可 `--wait-ms 50` 回退到 HAL 的保守时序。
3. HAL 使用 `0x4001C00`（打开外设事务）/ `0x4001C04`（关闭外设事务）两个 IOCTL；本工具已实现。

### 3.3 不需要改 BIOS/UEFI

本工具不改任何 BIOS/UEFI 变量。之前基于固件字符串做的 `StcArgbSetup[0x15]`“External Control”猜测没有在本机验证，也不是本次生效的原因（真正原因是 I2C0 驱动）。相关实验脚本已清理，避免误用。

### 3.4 图形页面、托盘、开机自启与睡眠唤醒（v0.3.4）

![stc-led GUI](docs/gui.png)

```powershell
.\bin\stc-led-gui.exe
```

- 页面使用与 `C:\code\communicator` 相同的 **egui / eframe 0.38.1**（wgpu 后端）和同一套 Rust 设备库。颜色卡支持色块、RGB 滑条、Hex 输入和预设；提供“应用颜色”“关灯”“重新连接”“退出”“隐藏到托盘”。窗口底部右下角状态栏显示连接状态和版本。
- 系统托盘图标已创建：左键打开控制面板，右键菜单包含“打开控制面板 / 重新连接 / 关灯 / 退出”。**Windows 11 可能把新图标放进右下角 `^` 溢出区**，点开即可看到；也可以把它拖到任务栏固定显示。应用无法强制 Windows 把图标固定到任务栏。
- 关闭窗口只隐藏到托盘，灯控继续运行；选择托盘“退出”才真正退出。v0.3.1 已实测托盘左键显示窗口、托盘菜单“退出”正常退出；v0.3.0 的托盘事件没有被逻辑收到，原因是 `tray-icon`/`muda` 设置 handler 后不会再投递到 receiver channel，v0.3.1 改为在 handler 内记录动作并唤醒 `logic`。
- v0.3.3 紧急回滚 v0.3.2 的 500 ms 颜色帧 keepalive，并移除 v0.3.1 的每 5 秒 `0x00` 健康探测：两者都会在程序运行期间持续向 STC 设备发 I/O，而本机 2026-12-21 的多次 Windows bugcheck（`Wdf01000.sys` / `StcMcuI2cDriver.sys` 相关）与 GUI 启动后的持续 I/O 强相关。v0.3.3 连接后**不做任何周期设备 I/O**，只在用户点应用颜色/关灯/重新连接、睡眠唤醒时访问设备。
- v0.3.4 对照官方 MaxsunSync2 2.0.13.17 补齐保守时序：GUI 的 overlapped I/O 等待改为与官方 HAL 相同的 **50 ms**；睡眠唤醒恢复延迟从 800 ms 改为官方 `GlobalConfig.ResumeDelay` 默认值 **15000 ms**；新增 `Local\stc-led-gui-single-instance` 单实例互斥量；只对已处理过 suspend 的 resume 事件动作，避免自动/用户 resume 双通知导致重复释放重开；断开重连改为 2/5/10/30 秒退避。详见 [官方对照审计](research/official-comparison-2026-12-21.md)。
- v0.3.5 桌面再次打开直接唤回已有实例：第一实例持有 `Local\stc-led-gui-single-instance` 互斥量，并创建一个隐藏的顶层激活窗口；之后双击桌面快捷方式（或再次运行 `stc-led-gui.exe`）的进程会 `AllowSetForegroundWindow(ASFW_ANY)` 并广播注册窗口消息 `stc-led-gui-show-window-v1`，随即退出。已有实例的 WndProc 收到消息后置 `SHOW_PENDING` 并重绘，走与托盘左键相同的 `show_window`（显示 / 取消最小化 / 置前）——窗口即使正隐藏在右下角通知区域（包括 Windows 11 的 `^` 溢出区）也会直接出现，始终只有一个 `stc-led-gui` 进程。`--autostart` 的重复启动只记日志并静默退出，不弹窗。
- 上次颜色持久化：每次“应用颜色”/预设/“关灯”都会写入 `%LOCALAPPDATA%\stc-led\state.txt`。应用启动、重连、睡眠唤醒时会自动重放保存的颜色；当前本机保存的是 `000000`（关灯）。
- 开机自启：页面有“开机自启（登录后自动恢复上次颜色）”复选框，写 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 的 `stc-led` 值，内容为 `"<exe 路径>" --autostart`。`--autostart` 启动时窗口保持隐藏，只建立托盘并恢复颜色；点托盘图标、菜单“打开控制面板”或再次从桌面启动才显示窗口。当前本机 `Run` 值已设置（`"C:\code\maxsun-fan-led\bin\stc-led-gui.exe" --autostart`）。
- 睡眠唤醒：通过 `PowerRegisterSuspendResumeNotification` 注册系统挂起/恢复通知。收到 `PBT_APMSUSPEND` 时释放设备句柄；收到 `PBT_APMRESUMEAUTOMATIC` / `PBT_APMRESUMESUSPEND` 后，**仅当确实处于 suspended 状态**才等待 **15000 ms**（官方默认 ResumeDelay），重新 `open_device` + `probe_with_open`，成功后重放最后一次用户应用的颜色。**没有周期健康探测或 keepalive**；断开后按 2/5/10/30 秒退避重连（连接成功前不会持续写颜色帧）。启动日志确认 `power_notification=true; tray=true`。真实睡眠/唤醒还需要你实际合盖或睡眠一次确认。
- 日志：`%LOCALAPPDATA%\stc-led\gui.log`（记录启动、连接、电源回调、重连、颜色重放、自启设置和退出）。
- 依赖共用：communicator 使用 `egui = "=0.38.1"`、`eframe = "=0.38.1"`；本工程同样精确锁定，`Cargo.lock` 里 egui/eframe/wgpu/winit 版本对齐。Cargo registry 下载缓存共用；两个项目是独立 workspace，默认 `target` 各自独立（如需共享编译缓存，可设置同一个 `CARGO_TARGET_DIR` 或放入同一 workspace；本次没有修改 communicator 工程）。新增的 `tray-icon 0.28.0` 是 communicator 没有的依赖。
- 内存/体积：GUI 是 eframe/wgpu 桌面程序，本机工作集约 160 MB、发布 exe 约 12.4 MiB；CLI 仍保持轻量。若以后更在意内存，可评估改用 eframe 的 glow 后端，但那样与 communicator 的 wgpu 构建缓存不同。

### 3.5 为什么开机过程中（BIOS/POST）不能保持颜色

颜色帧是 Windows 登录后由用户态程序通过 `\\.\STC0001` 发给 STC MCU 的。每次重启/冷启动时 STC MCU 会被 BIOS/UEFI 重新初始化，先显示 BIOS 自己设定的灯效；在 Windows 启动、驱动加载、用户登录之前，我们的程序（以及任何普通用户态灯控程序）还没有运行，因此无法覆盖这一段。`state.txt` 保存的是“Windows 启动后要重放的颜色”，不是 MCU 固件里的开机颜色。

官方 MaxsunSync2 也是同一类用户态软件：它残留的计划任务 `MaxsunSync2 Startup` 是 **LogonTrigger，延迟 30 秒，执行 `MaxsunSync2.exe -autostart`**（RunLevel HighestAvailable，交互式登录用户）。也就是说，官方也是等用户登录后再自动启动并重新应用设置，而不是让 MCU 在 BIOS/POST 阶段一直保持自定义颜色。我们的 `--autostart` 由 HKCU Run 在登录时立即启动（比官方任务早），启动后隐藏窗口并从 `state.txt` 重放颜色；但它同样只能从 Windows 登录后开始生效。

2026-12-21 又下载官方 MaxsunSync2 **2.0.13.17** 做了逆向（页面最新 2.0.14.2 的下载直链被官方 CDN 持续 403，未取得该版二进制）：`AutoStartup` 内嵌的任务 XML 正是 `LogonTrigger` + 30 秒延迟 + `-autostart`；`ConfigPathHelper` 把上次灯效存在 `C:\ProgramData\Maxsun\MaxsunSync2\config.json`，`Block_BasicEffect.OnActiveLastEffect` 读取并重放；`MaxsunSyncService` 通过 `127.0.0.1:5150` 接收运行时灯效命令并在 S3/S4 恢复后重建任务。没有发现 BIOS/NVRAM/MCU 固件持久化路径。详见 [MaxsunSync2 逆向笔记](research/maxsunsync2-2.0.13.17.md)。

如果要求“从按下电源键到进入 Windows 全程都是自定义颜色”，只能从 BIOS/UEFI 的 LED 配置或 STC MCU 固件/非易失存储入手；目前没有已验证的官方接口，本工具没有改 BIOS/UEFI，也没有刷 MCU 固件。

---

## 4. 诊断工具与当前输出

```powershell
powershell -ExecutionPolicy Bypass -File C:\code\maxsun-fan-led\tools\Diagnose-StcLed.ps1
```

当前应看到：

- `ACPI\STC0001\1`：OK，Present=True，Problem=0
- `StcMcuI2cDriver` 服务：Running
- `\\.\STC0001`：Win32=0，可打开
- I2C0 的 Service：`iaLPSS2_I2C_ADL`
- `ialpss2_i2c_adl.inf_*` 在 DriverStore 中存在

`Diagnose-StcLed.ps1` 仍会提示 MaxsunSync2 的 Program Files 目录缺失，那只是“官方图形界面未安装”，不是当前驱动栈的阻塞项。

---

## 5. 如果发送颜色帧后灯没有变色

按这个顺序检查：

1. 确认风扇的灯线接在主板 **5V 3-pin ARGB** 插针上。4-pin 风扇供电针不控制 LED；3-pin 风扇的灯可能是固定的。
2. 换一个明显的颜色测试，例如 `.\bin\stc-led.exe fill 0000FF` 或 `off`，并确认 `stc-led.exe status` 仍能读回 64+64。
3. 如果 MCU 有响应但灯完全不受软件影响，才考虑 BIOS：
   - 进 BIOS `Advanced → LED Configuration` / `Motherboard Led Configuration`
   - 查看是否有 `External Control` / `Manual Control`，把手动控制切到外部/软件控制，保存重启。
   - 这个选项在 E1.7G 的字符串包里存在，但本机不需要改它就已经能通信；是否影响实际灯效尚未验证。
4. 不要刷 V3 的 E1.9G BIOS。官方明确 V3 与 V2/V1/V0 的 BIOS/驱动不通用。

---

## 6. 文件与证据索引

### 工具与脚本

| 文件 | 作用 |
|---|---|
| [bin/stc-led.exe](bin/stc-led.exe) | **Rust 版**自制灯控 CLI（主实现，已编译，64 位） |
| [bin/stc-led-gui.exe](bin/stc-led-gui.exe) | **v0.3.5** GUI：桌面再次打开直接唤回托盘实例、官方时序对齐、单实例、唤醒 15s、重连退避 |
| [scripts/release.py](scripts/release.py) | **唯一打包/发版入口**：`build` 测试 + release 构建 + 原子刷新 bin 桌面副本 + dist 版本包；`release X.Y.Z` 更新版本号、提交、tag、推送并发布 GitHub Release |
| [.dsh/skills/stc-led-release/SKILL.md](.dsh/skills/stc-led-release/SKILL.md) | 打包/发版 skill（参考 communicator 的 lanlink-release）：产物来源、命令、失败续跑、发布后核对 |
| [packaging/windows/README.md](packaging/windows/README.md) | 发行包内的 README 模板（`{{VERSION}}` 由 release.py 填入） |
| [rust/src/main.rs](rust/src/main.rs) | Rust 源码（协议、Win32 FFI、单元测试、安全边界注释） |
| [rust/src/gui.rs](rust/src/gui.rs) | GUI 页面、系统托盘、睡眠唤醒重连 |
| [rust/src/lib.rs](rust/src/lib.rs) | 让 GUI 复用 CLI 的设备/协议库 |
| [rust/build.rs](rust/build.rs) | Windows 图标资源嵌入 |
| [rust/assets/stc-led.ico](rust/assets/stc-led.ico) | 多尺寸应用/托盘图标 |
| [rust/Cargo.toml](rust/Cargo.toml) | Rust 工程清单（CLI 无第三方依赖；GUI 使用 egui/eframe 0.38.1 + tray-icon 0.28.0） |
| [rust/Cargo.lock](rust/Cargo.lock) | Rust 依赖锁文件 |
| [docs/gui.png](docs/gui.png) | 图形页面实拍截图（v0.3.2；v0.3.4 界面相同，仅底部版本号不同） |
| [src/stc-led.c](src/stc-led.c) | C 源码，含协议注释与编译命令 |
| [tools/Diagnose-StcLed.ps1](tools/Diagnose-StcLed.ps1) | 只读诊断，检查 ACPI/STC/I2C0/设备路径 |
| [tools/Install-ADL-Pnp.ps1](tools/Install-ADL-Pnp.ps1) | **本次实际生效的脚本**：用 pnputil 安装官方 ADL I2C/GPIO 驱动 |
| [benchmarks/2026-12-20.md](benchmarks/2026-12-20.md) | v0.1.0 / v0.2.0 性能实测与优化记录 |
| [research/maxsunsync2-2.0.13.17.md](research/maxsunsync2-2.0.13.17.md) | 官方 MaxsunSync2 2.0.13.17 逆向：登录后计划任务、config.json、服务与启动机制 |
| [research/official-comparison-2026-12-21.md](research/official-comparison-2026-12-21.md) | 与官方实现的差异/风险审计：50 ms HAL 等待、15 s ResumeDelay、单实例、退避与 CLI 高频风险 |

### 官方包（原下载包大多已清理；本地只保留两个重装所需包，未纳入 Git）

| 包 | SHA-256 |
|---|---|
| `STC_LED_Controller.zip` | `29B8C339F4E7D4200E4DB9614AF738E63A15AB7350B2B74567A745E7B9EA6BC2` |
| `Intel_SerialIO_600_30.100.2131.26.zip` | `CEAD1BE5C766FCE63F2CCE5762FEE17034F69B5EE2FC02BED2EEB92D188402B7` |
| `MaxsunSync2-v2.0.13.17.zip`（已清理） | `77A8360D66CD4811462F5B54EB1AB8284AA1FD265D6626FD51807A0B6EEB0C2B` |
| `MSChallengerH610MHV1WIFI17.zip`（已清理） | `B1647AA2BB05322B73C9ACBB7012F21CD709E90BB66B93118032457F40372CAC` |

### 逆向/运行时证据

- [research/acpi/STCARGB.dsl](research/acpi/STCARGB.dsl)：E1.7G 固件里的 STC SSDT（`Device STCU`，I2C0，0x43）。
- [research/hal_disasm/e710.txt](research/hal_disasm/e710.txt)：HAL `SetEffect` 反汇编（帧格式）。
- [research/hal_disasm/d400.txt](research/hal_disasm/d400.txt)：HAL `checkI2cStcMcuExist` 反汇编（探测/计数）。
- [research/hal_disasm/eaa0.txt](research/hal_disasm/eaa0.txt)：HAL `Init`（`\\.\STC0001` / `\\.\MXLC0001`）。
- [research/StcMcuI2cDriver.disasm.txt](research/StcMcuI2cDriver.disasm.txt)：STC 内核驱动反汇编。
- [research/StcArgbDxe.disasm.txt](research/StcArgbDxe.disasm.txt)：BIOS STC 灯控 DXE 反汇编。
- [research/Setup_E1.7G_en-US.ifr.txt](research/Setup_E1.7G_en-US.ifr.txt)：E1.7G Setup HII/IFR 文本。
- [research/bios_E1.7G_uefi_report.txt](research/bios_E1.7G_uefi_report.txt)：BIOS E1.7G 的 UEFI/ACPI 报告。

### 官方网页

- 产品页（中文）：<https://www.maxsun.com/zh/products/challenger-h610m-h-wifi>
- H610M-H V1 WIFI 支持/下载页：<https://www.maxsun.com.cn/2025/0603/6504.html>
- 主板灯控软件下载页：<https://www.maxsun.com.cn/2024/1024/6320.html>
- RGB 软件问题反馈列表：<https://www.maxsun.com.cn/zt/260114/result/MAXSUN_RGB_Software_DEBUG_LIST.pdf>

## 7. 安全与回滚

- 本次只安装了铭瑄官方支持页提供的 Intel Serial IO 600 包里的签名驱动（I2C 与 GPIO2），并运行了系统自带的 `pnputil` 和 `pnputil /scan-devices`。
- 没有修改 BIOS、没有改 UEFI 变量、没有刷写固件、没有重启。
- **自制工具不会碰风扇温控/PWM。** Rust 与 C 版只打开 `\\.\STC0001`，只用 STC LED 事务 IOCTL、探测帧和颜色帧；没有 raw/任意命令接口，不访问 Super I/O、EC、SMBus、WMI、ACPI/BIOS 变量，也不写风扇曲线。运行 `stc-led.exe` 不需要管理员权限。
- **风扇 LED 和风扇供电/调速是分开的。** LED 灯线应接在 5V 3-pin ARGB 插针；4-pin 风扇供电针负责供电/调速，不负责 ARGB 数据。STC MCU 的设备名是 `MaxSun MotherBoard Light Controller - 43`，HAL/固件都是灯控专用。
- STC 设备在系统里仍然保持 `ACPI\STC0001\1` 状态 OK，`StcMcuI2cDriver` 运行正常；`stc-led.exe status` 连续可读回版本 `0012`、LED 数量 `64 + 64`。
- 如需回滚 I2C 驱动，可在管理员 PowerShell 中用 `pnputil /delete-driver oem22.inf /uninstall /force`（会退回到之前没有 I2C 功能驱动的状态，不推荐；这会使 STC 设备再次消失）。
- 不建议使用来源不明的“万能灯控驱动”或强行加载 WinRing0/PawnIO 去 bit-bang I2C0；官方签名驱动已经能正常工作。

## 8. 性能、磁盘与发布状态（2026-12-20）

Rust CLI v0.2.0 是**一次性 CLI + 可选 REPL**，不是常驻后台服务：普通命令结束即退出，空闲时 CPU/RAM 都是 0。本机实测（热文件缓存；详细方法见 [benchmarks/2026-12-20.md](benchmarks/2026-12-20.md)）：

| 调用 | v0.1.0（wait 50） | v0.2.0（默认 wait 0） | 峰值工作集 | 私有内存 |
|---|---:|---:|---:|---:|
| `selftest`（无设备 I/O） | 21.4 ms | 22.2 ms | ~2.6 MB | ~0.44 MB |
| `status`（探测） | 127.6 ms | **28.0 ms**（低开销测量 16.6 ms） | ~2.6 MB | ~0.44 MB |
| `fill 00FF00 --counts 64,64` | 74.0 ms | **54.9 ms**（低开销测量 48.65 ms） | ~2.6 MB | ~0.44 MB |
| `fill 00FF00`（自动探测） | 195.4 ms | **61.3 ms** | ~2.6 MB | ~0.44 MB |
| `repl`，连续 100 帧 | 不支持 | **35.15 ms/帧**（约 28 fps） | ~2.6 MB | ~0.44 MB |

单次 CPU 时间极低（观测为 0–31 ms 的离散值，受 15.6 ms 计时粒度影响），没有持续 CPU 负载。启动 `selftest` 约 20 ms，可视为进程启动基线；`status`/`fill` 的耗时现在主要来自 1 字节探测或 389 字节 I2C 颜色帧传输（约 25 ms），不再由 `Sleep(50)` 主导。

**v0.2.0 已实现优化：**

- 默认 I/O 等待从 50 ms 降到 0 ms；`--wait-ms 50` 可回退到 HAL 的保守时序。
- 新增 `repl` 常驻模式：一次打开设备、一次探测并缓存 LED 数量，之后从 stdin 接收 `fill`/`gradient`/`off`/`status`/`counts`/`wait`/`quit`，避免每帧的进程启动和 100 ms 探测。
- `--counts 64,64` 可跳过探测。
- 可靠性：`status` 在默认 wait 0 下 20/20 通过，`--wait-ms` 0/1/5/10/50 各 20/20 通过。优化后已发送 `FF0000` 红色测试帧，等待确认。

**仍可继续优化：** 389 字节 I2C 传输约 25 ms，是 `repl` 每帧 35 ms 的主要成本；保持外设事务跨帧打开、只发实际使用的 LED 数量，或让 MCU 端执行灯效，可能进一步降低延迟，但需要额外硬件验证。历史上一次性和 REPL 模式可达到约 28 fps；但 2026-12-21 的蓝屏排查后，不建议在驱动根因确认前用 REPL/脚本做长时间高频动画，详见 [官方对照审计](research/official-comparison-2026-12-21.md)。

**磁盘占用（v0.2.0）：** `stc-led.exe` 为 186,368 字节（182 KiB）；本地 release 包 `dist/stc-led-v0.2.0-win-x64.zip` 为 92,845 字节（90.7 KiB），解压后 183.4 KiB。`rust/target` 构建缓存（约 9.4 MiB）和调研中间文件已清理，不随工具分发。没有安装器、后台服务或额外运行时依赖。

**v0.3.4 图形版（官方时序对齐）：** `stc-led-gui.exe` 为 13,052,416 字节（12.45 MiB），`stc-led.exe` 为 298,496 字节；本地 release 包 `dist/stc-led-v0.3.4-win-x64.zip` 为 5,970,491 字节（5.69 MiB），SHA-256 `98a1c3e0527eb7af001c964f26dd59d7cd619fb7615eafbb4ec95a018a981478`。v0.3.3 已撤回 v0.3.2 的 500 ms 颜色帧 keepalive 并移除 v0.3.1 的每 5 秒 `0x00` 探测；v0.3.4 进一步对照官方 MaxsunSync2 2.0.13.17：GUI 使用与官方 HAL 相同的 50 ms overlapped 等待、ResumeDelay 默认 15000 ms、新增单实例互斥量、只处理真实 suspend 后的 resume、断线重连 2/5/10/30 s 退避。已将 `bin/stc-led-gui.exe` 更新为 v0.3.4；替换前结束了旧 v0.3.3 实例，当前未运行，需手动启动。本机 `Run` 值仍为空。

**v0.3.5 图形版（桌面再次打开直接唤回托盘实例）：** `stc-led-gui.exe` 为 13,050,880 字节（12.45 MiB），`stc-led.exe` 为 298,496 字节；`dist/stc-led-v0.3.5-win-x64.zip` 为 5,971,202 字节（5.69 MiB），SHA-256 `8b049d89e8e28056f70bfb376ace27cf0e0fba8dee739cd6f8a673b13127dec4`。exe 的 SHA-256：GUI `876794f94dc306f858dd276007d9e5ac397988c6c7dd5b26acb130bb54d86fb8`，CLI `5f26eec8171fd64b04324157b8a4ca8266abf279284ee3d2ae08b47b93995cf5`。已用真实桌面快捷方式（`C:\Users\zunff\Desktop\stc-led-gui.lnk` → `bin\stc-led-gui.exe`）实测：`--autostart` 隐藏到托盘后再次双击快捷方式，仍是单个 `stc-led-gui` 进程，窗口由不可见变为可见且成为前台窗口（`GetForegroundWindow` 即该窗口）；关闭窗口后 `--autostart` 重复启动保持隐藏。打包/发版统一走 `scripts/release.py`（见 `rust/Cargo.toml` 版本与 `.dsh/skills/stc-led-release/SKILL.md`）。

**GitHub：** 仓库为 <https://github.com/zunff/maxsun-stc-led>（public）；最新 Release 为 [v0.3.5](https://github.com/zunff/maxsun-stc-led/releases/tag/v0.3.5)（2026-12-24，本机 hosts 阻断已恢复）。本地 v0.3.1–v0.3.5 的提交、tag 与 v0.3.5 发布包已推送到 origin；Release 资产只有 `stc-led-v0.3.5-win-x64.zip`（SHA-256 `8b049d89e8e28056f70bfb376ace27cf0e0fba8dee739cd6f8a673b13127dec4`）。
