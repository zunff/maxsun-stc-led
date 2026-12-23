# stc-led (Rust, v0.3.5)

Rust implementation of the Maxsun STC MCU ARGB controller for
`MS-Challenger H610M-H V1 WIFI`.

The tool only uses `\\.\STC0001` and the STC LED protocol recovered from
`AacHal_x64.dll`:

- probe: `WriteFile([00])` + `ReadFile(64)`
- colour: `WriteFile([00,'S',02,count1,count2, G,R,B, ...])`
- transaction IOCTLs: `0x4001C00` (open), `0x4001C04` (close)

It has no raw-command interface and does not touch fan PWM, the EC, SMBus,
WMI, BIOS/UEFI variables, or fan curves.

## Binaries

- `stc-led.exe` — CLI / persistent REPL. No third-party crates; Win32
  functions are declared directly with `extern "system"` FFI.
- `stc-led-gui.exe` — egui/eframe page plus a system-tray icon. It uses the
  same `stc_led::cli` device library as the CLI.

The GUI uses **egui / eframe 0.38.1** (wgpu backend), the same versions as
`C:\code\communicator`, plus `tray-icon 0.28.0` for the notification-area
icon. The Cargo registry cache is shared with communicator; the two projects
remain separate workspaces with separate default `target` directories.

## Build

On this machine the Rust toolchain is installed but its `bin` directory is
not on PowerShell's default PATH:

```powershell
$env:Path="$env:USERPROFILE\.cargo\bin;$env:Path"
cd C:\code\maxsun-fan-led\rust
cargo test
cargo build --release
Copy-Item .\target\release\stc-led.exe ..\bin\stc-led.exe -Force
Copy-Item .\target\release\stc-led-gui.exe ..\bin\stc-led-gui.exe -Force
```

`build.rs` embeds `assets/stc-led.ico` into both Windows executables via
`winresource`. The 256/32 px raw RGBA assets are used for the window/tray
icon and the page header.

## CLI usage

```powershell
.\bin\stc-led.exe status --verbose
.\bin\stc-led.exe fill FF6600
.\bin\stc-led.exe gradient 0000FF FF0000
.\bin\stc-led.exe off
.\bin\stc-led.exe selftest

# v0.2.0: wait override and persistent stdin mode
.\bin\stc-led.exe fill FF0000 --wait-ms 50
"fill 00FF00" | .\bin\stc-led.exe repl --counts 64,64
```

Wire order is **G,R,B** because the vendor HAL converts a Windows COLORREF
(`0x00BBGGRR`) into G,R,B bytes. This was confirmed by the real hardware
feedback: an early G,B,R build sent `FF6600` and the fan lit blue.

v0.2.0 changes the default post-I/O wait from 50 ms to 0 ms (validated by
20/20 probe runs; a red colour test was sent for visual confirmation) and
adds a persistent `repl` mode. It accepts `fill RRGGBB`, `gradient A B`,
`off`, `status`, `counts A,B`, `wait MS`, and `quit` from stdin.

## GUI usage

```powershell
.\bin\stc-led-gui.exe
```

- Pick a colour with the swatch, RGB sliders, Hex field, or presets, then
  click **应用颜色**. **关灯** sends black. **重新连接** re-opens the device.
- v0.3.1 fixes tray events: tray-icon/muda deliver to the handler *or* the
  receiver channel, never both. v0.3.0 installed handlers but read the channel,
  so tray clicks and menu actions (including **退出**) were ignored. v0.3.1
  queues the action in the handler and wakes `logic`; the actual tray left
  click, right-click **退出**, and hidden-window exit were tested.
- v0.3.3 **withdraws** v0.3.2's 500 ms colour-frame keepalive and removes the
  v0.3.1 5-second `0x00` probe. Both caused continuous device I/O while the GUI
  was idle. Local Windows bugchecks on 2026-12-21 (Wdf01000.sys /
  StcMcuI2cDriver.sys related) correlated strongly with that I/O. v0.3.3 does
  **no periodic device I/O**: the STC device is touched only by explicit user
  actions, reconnect attempts after a disconnect, and sleep/resume recovery.
  Do not reintroduce a keepalive without driver/hardware validation.
- v0.3.4 aligns conservative timing with official MaxsunSync2 2.0.13.17:
  GUI overlapped I/O now uses the vendor HAL's 50 ms wait; the resume delay
  is the official default 15000 ms; a single-instance mutex prevents two
  GUIs; duplicate automatic/user resume notifications are ignored unless a
  suspend was actually handled; reconnect attempts back off 2/5/10/30 s.
- Closing the window hides it to the system tray; the LED controller keeps
  running. Use the tray menu's **退出** to quit.
- Tray left click opens the page. The right-click menu has
  **打开控制面板 / 重新连接 / 关灯 / 退出**.
- Windows 11 may place the new icon in the bottom-right `^` overflow area.
  Open `^` to find `stc-led`; it can be dragged onto the taskbar to pin it.
- Suspend/resume: the app registers
  `PowerRegisterSuspendResumeNotification`. On suspend it releases the device
  handle. On resume (only if a suspend was handled) it waits 15000 ms, reopens `\\.\STC0001`, probes the MCU,
  and re-applies the last colour requested by the user. There is **no**
  periodic probe or keepalive; disconnected state retries at 2/5/10/30 s
  intervals.
- Log file: `%LOCALAPPDATA%\stc-led\gui.log` (startup, connection, power
  callbacks, reconnects). Startup logs on the test machine showed
  `power_notification=true; tray=true` and `connected; counts=64,64; fw=12`.
- Last colour persistence (v0.3.1): every apply/preset/**关灯** writes
  `%LOCALAPPDATA%\stc-led\state.txt`. Startup, reconnect and resume replay it.
- Autostart (v0.3.1): the page checkbox writes
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` value `stc-led` as
  `"<exe>" --autostart`. `--autostart` starts hidden with only the tray icon,
  loads `state.txt`, and replays it after the MCU connects. On this machine
  autostart is currently disabled (the Run value was removed during the
  2026-12-21 bugcheck investigation) and the saved colour is `000000`.
- Boot-time limit: BIOS/POST runs before Windows, the driver and any user-mode
  app. The MCU resets to BIOS lighting each boot. The saved colour can only be
  replayed after Windows logon (our Run-key start is earlier than the official
  MaxsunSync2 logon task, which has a 30-second delay and `-autostart`). Keeping
  the custom colour before Windows would require BIOS/UEFI or MCU firmware
  persistence; neither was changed here.
- The GUI uses the same safety boundary as the CLI: only LED transaction
  IOCTLs, probe and colour frames.

GUI memory measured locally: about 160 MB working set / 370 MB private
(eframe/wgpu and driver overhead); release exe about 12.4 MiB. The CLI stays
lightweight.
