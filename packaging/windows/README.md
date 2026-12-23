# stc-led v{{VERSION}} — Windows x64

铭瑄 MS-Challenger H610M-H V1 WIFI 的 STC ARGB 灯控工具。只控制 ARGB LED，不访问风扇 PWM / 温控。

![stc-led GUI](gui.png)

## 运行

```powershell
.\stc-led-gui.exe
```

- 颜色：色块 / RGB 滑条 / Hex 输入 / 预设 → “应用颜色”；“关灯”发黑色帧。
- 关闭窗口 = 隐藏到右下角通知区域（系统托盘），灯控继续运行；托盘右键“退出”才真正退出。
- 托盘图标左键单击 = 打开控制面板；右键菜单 = 打开控制面板 / 重新连接 / 关灯 / 退出。Windows 11 可能把图标放进右下角 `^` 溢出区。
- **再次从桌面打开**（双击快捷方式或再次运行 `stc-led-gui.exe`）：如果已有实例正在运行（包括隐藏到托盘的），会直接显示并置前已有窗口；第二个进程随即退出，不会多开。
- 上次颜色保存在 `%LOCALAPPDATA%\stc-led\state.txt`；启动 / 重连 / 睡眠唤醒后自动重放。
- 日志：`%LOCALAPPDATA%\stc-led\gui.log`。
- 开机自启：GUI 里的“开机自启”复选框会写 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 的 `stc-led` 值，登录后以 `--autostart` 隐藏启动并恢复上次颜色。

## CLI

```powershell
.\stc-led.exe status --verbose
.\stc-led.exe fill 00FF00
.\stc-led.exe gradient 0000FF FF0000
.\stc-led.exe off
.\stc-led.exe selftest
```

## 文件

| 文件 | 说明 |
|---|---|
| `stc-led-gui.exe` | egui 图形界面 + 系统托盘 |
| `stc-led.exe` | CLI（status / fill / gradient / off / repl / selftest） |
| `README.md` | 本文件 |
| `SHA256SUMS.txt` | 两个 exe 的 SHA-256 |
| `gui.png`、`stc-led.png` | 界面截图 / 图标 |

## 安全边界

只调用 `\\.\STC0001`、STC LED 事务 IOCTL 和固定的探测 / 颜色帧。不访问风扇 PWM、EC、SMBus、WMI、BIOS/UEFI 变量，也不写任何风扇曲线或温控设置。

驱动前提：I2C0 使用 Intel `iaLPSS2_I2C_ADL` 驱动，且 `StcMcuI2cDriver` 服务正在运行。详见仓库 README。

文档与源码：<https://github.com/zunff/maxsun-stc-led>
