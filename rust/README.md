# stc-led (Rust, v0.2.0)

Rust implementation of the Maxsun STC MCU ARGB controller for
`MS-Challenger H610M-H V1 WIFI`.

The tool only uses `\\.\STC0001` and the STC LED protocol recovered from
`AacHal_x64.dll`:

- probe: `WriteFile([00])` + `ReadFile(64)`
- colour: `WriteFile([00,'S',02,count1,count2, G,R,B, ...])`
- transaction IOCTLs: `0x4001C00` (open), `0x4001C04` (close)

It has no raw-command interface and does not touch fan PWM, the EC, SMBus,
WMI, BIOS/UEFI variables, or fan curves.

## Build

On this machine the Rust toolchain is installed but its `bin` directory is
not on PowerShell's default PATH:

```powershell
$env:Path="$env:USERPROFILE\.cargo\bin;$env:Path"
cd C:\code\maxsun-fan-led\rust
cargo test
cargo build --release
Copy-Item .\target\release\stc-led.exe ..\bin\stc-led.exe -Force
```

There are no third-party crates; the Win32 functions are declared directly
with `extern "system"` FFI. The built binary is copied to `bin\stc-led.exe`.

## Usage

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
