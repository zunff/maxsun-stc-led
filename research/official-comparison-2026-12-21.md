# 与官方 MaxsunSync2 的对照审计（2026-12-21）

对照对象：官方 MaxsunSync2 **2.0.13.17** 的 .NET GUI、原生 `MaxsunSyncService.exe` 字符串/IL，以及之前从官方 STC HAL `AacHal_x64.dll`（v1.08.00）还原的 I/O 时序。  
我方基线：v0.3.3（已移除全部周期 I/O）；本次审计后新增 v0.3.4 的保守对齐项。

## 已确认的差异与处理

| 项目 | 官方实现 | 我方 v0.3.3 | 本次处理 |
|---|---|---|---|
| 周期性设备 I/O | GUI 通过服务/HAL 下发；不把高频刷新放在 GUI 主循环里 | v0.3.1 每 5 秒 `0x00` 探测；v0.3.2 每 500 ms 重发颜色帧 | **v0.3.3 已全部移除**；连接后不再有周期 I/O |
| Overlapped I/O 等待时序 | `AacHal_x64.dll` 每次 write/read 后 `Sleep(50)` 再 `GetOverlappedResult` | GUI 默认 `wait_ms = 0` | **v0.3.4：GUI 使用 `HAL_WAIT_MS = 50`**，与官方 HAL 一致；CLI 仍保留 `--wait-ms` |
| 睡眠唤醒后的恢复延迟 | `GlobalConfig.ResumeDelay` 默认 **15000 ms**；`FormLoad` 把 `ResumeDelay {0}` 发给服务，服务再恢复任务 | `handle_resume` 固定 **800 ms** 后重开设备 | **v0.3.4：改为 15000 ms**，并只在真正处理过 suspend 后才响应 resume |
| 单实例 | 字符串 `MaxsunSync2_SingleInstance`，GUI 只允许一个实例 | 无单实例保护；可启动多个 GUI，第二个会持续尝试打开被独占的设备 | **v0.3.4：新增 `Local\stc-led-gui-single-instance` 命名互斥量** |
| 断开后的重试 | 服务按 worker/任务管理，不存在 GUI 里固定 2 秒的无限重试循环 | 未连接时每 2 秒重试一次，无限持续 | **v0.3.4：2s → 5s → 10s → 30s 指数退避**；成功后归零 |
| 重复 resume 通知 | 服务单独处理 S3/S4 恢复 | `PBT_APMRESUMEAUTOMATIC` 和 `PBT_APMRESUMESUSPEND` 都可能设置同一标志，可能唤醒后重复释放/重开 | **v0.3.4：仅当 `suspended == true` 才执行 resume 处理** |

## 仍存在的差异/风险

1. **架构不同**：官方是 GUI（管理员）+ 服务 `MaxsunSyncService` + COM HAL；我方是用户态 GUI 直接调用 `\\.\STC0001` 的 STC IOCTL。官方服务有独立的 worker、设备生命周期和 S3/S4 停止/恢复逻辑。我们没有复制服务架构；当前范围只需要 ARGB 灯控，但隔离性确实更弱。
2. **CLI 仍可高频 I/O**：`stc-led.exe repl` 可由脚本快速连续发送颜色帧；README 曾记录约 28 fps。它走的也是同一个 `Device`/STC 驱动。在驱动根因未由 minidump 栈确认前，**不建议用 CLI 做长时间高频动画/压力测试**；GUI 本身已经不做周期 I/O。CLI 默认 `wait_ms=0` 也与官方 HAL 的 50 ms 不同，可用 `--wait-ms 50` 暂时对齐。
3. **自启时机**：官方计划任务在用户登录后延迟 30 秒启动；我方 HKCU Run 是登录即启动（隐藏窗口）。这不是已确认的蓝屏原因，但启动时更早接触设备；目前本机 Run 值仍为空，建议稳定观察后再决定是否恢复自启。
4. **权限不同**：官方 GUI manifest 是 `requireAdministrator`；我方不需要管理员。驱动本身允许当前用户访问；这不是功能问题，但官方有更高权限/服务隔离。
5. **配置位置不同**：官方 `C:\ProgramData\Maxsun\MaxsunSync2\config.json`（JSON，含 `ResumeDelay`、`AutoStart`、`Effects` 等）；我方 `%LOCALAPPDATA%\stc-led\state.txt`（仅颜色）。对于本工具只存颜色是够用的。
6. **官方服务持续流式帧**：服务 worker 会持续向设备发帧（这是之前推测“静态色需要刷新”的依据）。但本机 v0.3.2 的 2 Hz keepalive 后连续蓝屏，说明**不能简单照搬流式发送**；在驱动问题未查清前，我方选择“零周期 I/O”。官方流式是否也会触发该驱动问题，未在本机测试。

## 本次结论

- 最可能直接相关的两项差异——**周期性 I/O** 和 **比官方 HAL 更激进的 I/O 时序**——已分别由 v0.3.3 和 v0.3.4 处理。
- 另外补齐了官方已有、我方缺失的**单实例**和**更保守的唤醒延迟**。
- 仍需你手动启动后观察；驱动函数级根因仍需管理员 `!analyze -v` 的 minidump 栈。若 v0.3.4 仍蓝屏，就不能再归因于我们的周期 I/O，需查 `StcMcuI2cDriver.sys` 或 Intel I2C/GPIO 驱动。
