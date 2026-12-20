# MaxsunSync2 官方软件逆向笔记（2.0.13.17）

日期：2026-12-21  
目标：确认官方 MaxsunSync2 是否能让自定义灯效在 BIOS/POST 阶段保持，以及它的开机自启、配置持久化和睡眠恢复机制。

## 1. 下载与版本

- 官方下载页：<https://www.maxsun.com.cn/2024/1024/6320.html>
- 页面列出的最新版本：**MaxsunSync2_v2.0.14.2**（2026-12-15），链接为
  `https://download.maxsun.com.cn:8443/mb/driver/MAXSUN_Software/RGB/MaxsunSync2_v2.0.14.2.zip`。
- 该直链在本次会话中对当前出口 IP 持续返回 **HTTP 403**，页面正文为
  `Request Temporarily Unavailable / You have made too many requests. Please wait a moment and try again.`。
  尝试了默认端口（443）官方 CDN、两个官方 CDN IP、普通/浏览器 UA、Referer、Range、HTTP/2 及 Edge headless，仍是 403。因此**没有取得 2.0.14.2 的二进制**。
- 作为替代，成功从同一官方服务器下载了上一版 **MaxsunSync2 v2.0.13.17**（2026-09-21）：

  - 文件：`official/MaxsunSync2-v2.0.13.17.zip`（本地，Git 忽略）
  - 大小：98,058,268 字节
  - SHA-256：`77a8360d66cd4811462f5b54eb1ab8284aa1fd265d6626fd51807a0b6eeb0c2b`
  - 这与之前官方下载记录中的哈希完全一致。

- 2.0.14.2 页面更新说明：优化内存/文件扫描、支持新的灯光设备 HDD、优化 service 稳定性、HID 设备稳定性。核心主板灯控逻辑没有可见的大改，但下面的结论仅对 **2.0.13.17** 的二进制负责。

## 2. 包结构

下载包实际是 InstallShield 启动器，而不是普通 ZIP 安装目录：

1. ZIP 内只有 `MaxsunSync2_v2.0.13.17.exe`（98,746,816 字节，InstallShield Setup Launcher Unicode）。
2. 用 7-Zip 取出 InstallShield 的 `ISSetupStream`，再用开源 [ISx](https://github.com/lifenjoiner/ISx) 解出 MSI：
   - `MaxsunSync2.msi`：104,511,488 字节
   - `MaxsunSyncTask.xml` 的模板不在 MSI 文件表里，而是在 `MaxsunSync2.exe` 的 .NET user string 里。
3. MSI 的 `Data1.cab` 解出 17 个程序文件：

   - `maxsunsync2.exe`：2,085,184 字节，**.NET assembly**，Version 2.0.13.17
     - SHA-256：`61aad751bbb7680b2db43f093741c303beecd0118f7cdadb1f961c706f8106fe`
     - Authenticode：Valid，签名者 `CN=广州铭瑄信息科技有限公司`
     - Manifest：`requestedExecutionLevel level="requireAdministrator"`
   - `maxsunsyncservice.exe`：227,648 字节，**原生 C++**，Version 2.0.13.6（ProductVersion 2.0.13.9）
     - SHA-256：`8653202b2d1e048a06de5464de45fccbdf6a09c8e386ce5b14105349055bd017`
     - Authenticode：Valid
   - `extend_x64.dll`、`mxhm.dll`、`librehardwaremonitorlib.dll` 等辅助文件。

4. MSI 的 `ISSetupFile` 表还带有一批 HAL 安装器，包括
   `StcMcuLightHalSetup.exe`、`MaxSunENELightHalSetup.exe`、`MaxSunNCTLightHalSetup.exe`、
   `IntelVgaLightHalSetup.exe`、DRAM/VGA/外设 HAL 等。
   `StcMcuLightHalSetup.exe` 是 WiX Burn bundle，FileVersion `1.8.0.0`；
   本机此前安装时缓存目录名显示其 HAL 版本为 `v1.08.00`，与之前从
   `STC_LED_Controller.zip` 分析到的 STC HAL 版本一致。

## 3. 开机自启：官方也是登录后 30 秒计划任务

在 `maxsunsync2.exe` 里找到 `AutoStartup` 类型（IL 可直接读到）：

- `.cctor`：
  - `workingDir = AppDomain.CurrentDomain.BaseDirectory`
  - `appPath = workingDir + "MaxsunSync2.exe"`
  - `xmlPath = workingDir + "MaxsunSyncTask.xml"`
  - `userId = Environment.UserName`
- `CreateXml` 写入的 XML 模板（内嵌在 .NET user string 里）关键内容：

```xml
<Triggers>
  <LogonTrigger>
    <Enabled>true</Enabled>
    <Delay>PT30S</Delay> <!-- Delay 30 seconds -->
  </LogonTrigger>
</Triggers>
<Principals>
  <Principal id="Author">
    <UserId>{0}</UserId>
    <LogonType>InteractiveToken</LogonType>
    <RunLevel>HighestAvailable</RunLevel>
  </Principal>
</Principals>
<Actions Context="Author">
  <Exec>
    <Command>{1}</Command>
    <Arguments>-autostart</Arguments>
    <WorkingDirectory>{2}</WorkingDirectory>
  </Exec>
</Actions>
```

- `EnableAutoStartup`：
  - 执行 `schtasks /create /tn "MaxsunSync2 Startup" /xml "<xmlPath>" /f`
  - `ProcessStartInfo.Verb = "runas"`、`CreateNoWindow = true`、`UseShellExecute = true`
  - 需要管理员（`requireAdministrator`）。
- `DisableAutoStartup`：
  - 执行 `schtasks /delete /tn "MaxsunSync2 Startup" /f`（同样 `runas`）。

本机卸载后残留的计划任务 `MaxsunSync2 Startup` 与上述 XML 完全一致：
`LogonTrigger` + `Delay PT30S` + `MaxsunSync2.exe -autostart` + `HighestAvailable`。
这直接说明：**官方是用户登录后再延迟 30 秒启动 GUI，不是 BIOS/POST 阶段常驻。**

## 4. 配置持久化：ProgramData 下的 config.json

`ConfigPathHelper.GetConfigPath` 的 IL：

- `Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData)`（枚举值 35）
- 拼 `Maxsun\MaxsunSync2\config.json`
- 即 `C:\ProgramData\Maxsun\MaxsunSync2\config.json`

`ConfigManager.Load` 读取该 JSON，默认结构包含：

- `GLOBAL`：`Language`、`Theme`、`Mode`、`Effect`、`Count`、`AutoStart`、`Brightness`、`ResumeDelay`
- `DEVICES`：每个设备的亮度/灯效等
- `EFFECTS`：`Static`、`Breath`、`ColorCycle`、`StarrySky`、`Wave`、`Rainbow`、`Audio`

`Block_BasicEffect.OnActiveLastEffect` 的 IL：

1. 读取 `Config.GLOBAL.Effect`；
2. 若为空，写日志 `"No saved effect in config."` 并返回；
3. 否则在 UI 的灯效列表里 `Find`，找不到则记录 `"Effect '...' not found in items."`；
4. 找到后调用 `PerformClick()`。

也就是说，官方把“上次灯效”保存在 **Windows 用户态 JSON 配置**里；登录后由程序读取并重新下发，不是保存在 STC MCU 的 Flash/EEPROM。

## 5. 服务与睡眠唤醒

`maxsunsyncservice.exe` 是原生服务/后台程序，字符串和 IL 显示：

- 主程序 `ServiceHelper.SendCommand` 用 `127.0.0.1:5150` 的 TCP 连接发命令（IL 中直接是 `ldc.i4 5150`）。
- 服务命令包括 `status`、`capab`、`light`、`update`、`sync`、`resync`、`stop`、`setdelay` 等。
- 还有 `AudioCommandPipe`、`InputCommandPipe`、`MonitorCommandPipe` 等命名管道，用于音频/输入/监控采集。
- 服务字符串：
  - `System is entering sleep/hibernate (S3/S4) - stopping all workers`
  - `Resume from Sleep sleep/hibernate (S3/S4)`
  - `RestoreAllTasks S3` / `RestoreAllTasks S4`
- 主程序有 `SystemEvents_PowerModeChanged`、`AsyncResumeBlocking` 等处理，服务在 S3/S4 时停 worker，恢复后恢复任务。

这些机制和我们自研 GUI 的“释放设备 → 重连 → 重放颜色”属于同一层：都是 Windows 用户态恢复。

## 6. 有没有 BIOS/MCU 固件级持久化？

在本次检查的范围内没有发现：

- `maxsunsync2.exe` 的 user strings 里没有 `BIOS`、`StcArgb`、`StcMcu`、`NVRAM`、`WinRing`、`PawnIO` 等与 BIOS/MCU 写入相关的标识（只有普通 UI/设备/HAL 字符串）。
- 服务命令/字符串里没有 `save`、`flash`、`EEPROM`、`NVRAM` 之类的持久化命令；只有 `light`/`update`/`sync`/`resync`/`setdelay`/`stop` 等运行时灯效命令。
- STC HAL 仍是之前从 `STC_LED_Controller.zip` 分析的 1.08.00 COM HAL，之前已知的协议只有探测、颜色帧和开关外设事务 IOCTL；没有看到写入 MCU 非易失存储的命令。
- 包内的 `PawnIO_setup.exe` 是第三方硬件访问驱动安装器（同包的 LibreHardwareMonitorLib 等用于硬件监控），不能据此证明官方写了 BIOS。

结合第 3/4 节，官方版本的行为是：**登录后（延迟 30 秒）启动 → 读 ProgramData config.json → 把上次灯效下发给服务/STC HAL**。它没有覆盖 BIOS/POST 阶段。

## 7. 官方公开反馈也确认了这一点

官方公开的 RGB 软件问题反馈表
<https://www.maxsun.com.cn/zt/260114/result/MAXSUN_RGB_Software_DEBUG_LIST.pdf> 中，
有一条用户反馈（编号 175，Terminator B850M DARK WIFI，v2.0.12.1）：

> “旧bios里的灯光系统有静态单色模式但是新版bios没有这个模式……每次点开机是bios里的设置的灯光而且每次还要等进系统桌面，然后自启动这个灯控软件才能变成想要的颜色……”

官方回复：

> “正常。目前灯控软件逻辑设计如此。”

这与逆向结果一致：官方灯控软件按设计就是登录后恢复，并非 BIOS 阶段常驻。

## 8. 结论

- **官方 MaxsunSync2 也是“Windows 登录后恢复灯效”的用户态软件。**
- 它把上次灯效存在 `C:\ProgramData\Maxsun\MaxsunSync2\config.json`，用 `MaxsunSync2 Startup` 计划任务在用户登录后 30 秒启动 `MaxsunSync2.exe -autostart`，再由 `MaxsunSyncService` 下发给 HAL。
- 它同样不能把自定义颜色保存到 MCU/BIOS，因而 BIOS/POST 阶段仍先显示 BIOS 自己的灯效。
- 自研 `stc-led-gui.exe` 的 `HKCU\...\Run` 登录即启动、隐藏启动并重放 `state.txt` 的行为，在“登录后自动恢复”上比官方更早；但两者都无法覆盖 BIOS/POST。

## 9. 本地证据文件

以下在 `official/`（Git 忽略）中，未提交大二进制：

- `official/MaxsunSync2-v2.0.13.17.zip`
- `official/MaxsunSync2-v2.0.13.17/app/maxsunsync2.exe`
- `official/MaxsunSync2-v2.0.13.17/app/maxsunsyncservice.exe`
- `official/MaxsunSync2-v2.0.13.17/app/maxsunsync2_userstrings.txt`
- `official/MaxsunSync2-v2.0.13.17/app/maxsunsyncservice_strings.txt`
- `official/ISx.c`、`official/ISx.exe`（用于解 InstallShield 的 ISx 0.3.11 与源码）
- `official/inspect_dotnet.py`、`official/disasm_dotnet.py`、`official/find_string_xrefs.py`、`official/dump_userstrings.py`

分析工具：7-Zip 26.01（本机 NVIDIA App 自带）、ISx 0.3.11（本地 MSVC 编译）、dnfile 0.18.0、dncil。
