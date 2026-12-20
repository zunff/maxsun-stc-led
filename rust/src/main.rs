//! stc-led - minimal user-mode controller for the Maxsun STC motherboard ARGB MCU.
//!
//! The tool talks to Maxsun's signed StcMcuI2cDriver through \\.\STC0001,
//! using the same small command subset as the vendor's Aac_StcMcuMBLight HAL:
//!   probe:  WriteFile([00]) then ReadFile(64), expect "ISK" ... "AP".
//!   colour: WriteFile([00,'S',02,count1,count2, G,R,B, G,R,B, ...]).
//!
//! Safety boundary: this program has no raw-command command. It only uses the
//! STC LED device path, the open/close transaction IOCTLs, and the two LED
//! protocol frames above. It never touches fan PWM, SMBus, the EC, WMI, BIOS
//! variables, or any UEFI setting.
//!
//! Build: cargo build --release   (run from the rust/ directory)

use std::ffi::c_void;
use std::io;
use std::ptr;

type Handle = *mut c_void;
type Bool = i32;
type Dword = u32;

const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
const GENERIC_READ: Dword = 0x8000_0000;
const GENERIC_WRITE: Dword = 0x4000_0000;
const OPEN_ALWAYS: Dword = 4;
const FILE_FLAG_OVERLAPPED: Dword = 0x4000_0000;
const ERROR_IO_PENDING: Dword = 997;

const IOCTL_OPEN_PERIPHERAL: Dword = 0x4001_C00;
const IOCTL_CLOSE_PERIPHERAL: Dword = 0x4001_C04;
const MAX_REPORTED_LEDS: u32 = 255;

#[repr(C)]
struct Overlapped {
    internal: usize,
    internal_high: usize,
    offset: Dword,
    offset_high: Dword,
    h_event: Handle,
}

#[allow(non_snake_case)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileW(
        lp_file_name: *const u16,
        dw_desired_access: Dword,
        dw_share_mode: Dword,
        lp_security_attributes: *mut c_void,
        dw_creation_disposition: Dword,
        dw_flags_and_attributes: Dword,
        h_template_file: Handle,
    ) -> Handle;
    fn CreateEventW(
        lp_event_attributes: *mut c_void,
        b_manual_reset: Bool,
        b_initial_state: Bool,
        lp_name: *const u16,
    ) -> Handle;
    fn ResetEvent(h_event: Handle) -> Bool;
    fn DeviceIoControl(
        h_device: Handle,
        dw_io_control_code: Dword,
        lp_in_buffer: *mut c_void,
        n_in_buffer_size: Dword,
        lp_out_buffer: *mut c_void,
        n_out_buffer_size: Dword,
        lp_bytes_returned: *mut Dword,
        lp_overlapped: *mut Overlapped,
    ) -> Bool;
    fn WriteFile(
        h_file: Handle,
        lp_buffer: *const c_void,
        n_number_of_bytes_to_write: Dword,
        lp_number_of_bytes_written: *mut Dword,
        lp_overlapped: *mut Overlapped,
    ) -> Bool;
    fn ReadFile(
        h_file: Handle,
        lp_buffer: *mut c_void,
        n_number_of_bytes_to_read: Dword,
        lp_number_of_bytes_read: *mut Dword,
        lp_overlapped: *mut Overlapped,
    ) -> Bool;
    fn GetOverlappedResult(
        h_file: Handle,
        lp_overlapped: *mut Overlapped,
        lp_number_of_bytes_transferred: *mut Dword,
        b_wait: Bool,
    ) -> Bool;
    fn Sleep(dw_milliseconds: Dword);
    fn CloseHandle(h_object: Handle) -> Bool;
}

fn last_error() -> Dword {
    io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(0)
        .max(0) as Dword
}

fn os_error(code: Dword) -> String {
    io::Error::from_raw_os_error(code as i32).to_string()
}

struct Device {
    handle: Handle,
    event: Handle,
    ov: Overlapped,
    wait_ms: Dword,
}

impl Device {
    fn open(path: &str) -> Result<Self, String> {
        let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        let event = unsafe { CreateEventW(ptr::null_mut(), 1, 0, ptr::null()) };
        if event.is_null() {
            let e = last_error();
            return Err(format!("CreateEventW failed: {e} ({})", os_error(e)));
        }

        // Same CreateFileA parameters as the vendor HAL:
        // GENERIC_READ|GENERIC_WRITE, no sharing, OPEN_ALWAYS, FILE_FLAG_OVERLAPPED.
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                ptr::null_mut(),
                OPEN_ALWAYS,
                FILE_FLAG_OVERLAPPED,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            let e = last_error();
            unsafe { CloseHandle(event) };
            return Err(format!("Cannot open {path}: {e} ({})", os_error(e)));
        }

        Ok(Self {
            handle,
            event,
            ov: Overlapped {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                h_event: event,
            },
            wait_ms: 0,
        })
    }

    fn set_wait_ms(&mut self, ms: u32) {
        self.wait_ms = ms;
    }

    fn reset_ov(&mut self) -> Result<(), String> {
        if unsafe { ResetEvent(self.event) } == 0 {
            let e = last_error();
            return Err(format!("ResetEvent failed: {e} ({})", os_error(e)));
        }
        self.ov.internal = 0;
        self.ov.internal_high = 0;
        self.ov.offset = 0;
        self.ov.offset_high = 0;
        Ok(())
    }

    fn wait(&mut self, what: &str, transferred: &mut Dword) -> Result<(), String> {
        if unsafe { GetOverlappedResult(self.handle, &mut self.ov, transferred, 1) } == 0 {
            let e = last_error();
            return Err(format!("{what} failed: {e} ({})", os_error(e)));
        }
        Ok(())
    }

    fn open_peripheral(&mut self) -> Result<(), String> {
        let mut returned: Dword = 0;
        self.reset_ov()?;
        let ok = unsafe {
            DeviceIoControl(
                self.handle,
                IOCTL_OPEN_PERIPHERAL,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                0,
                &mut returned,
                &mut self.ov,
            )
        };
        if ok == 0 {
            let e = last_error();
            if e != ERROR_IO_PENDING {
                return Err(format!(
                    "DeviceIoControl(open peripheral) failed: {e} ({})",
                    os_error(e)
                ));
            }
        }
        let mut transferred: Dword = 0;
        self.wait("GetOverlappedResult(open peripheral)", &mut transferred)
    }

    fn close_peripheral(&mut self) -> Result<(), String> {
        let mut returned: Dword = 0;
        self.reset_ov()?;
        let ok = unsafe {
            DeviceIoControl(
                self.handle,
                IOCTL_CLOSE_PERIPHERAL,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                0,
                &mut returned,
                &mut self.ov,
            )
        };
        if ok == 0 {
            let e = last_error();
            if e != ERROR_IO_PENDING {
                return Err(format!(
                    "DeviceIoControl(close peripheral) failed: {e} ({})",
                    os_error(e)
                ));
            }
        }
        let mut transferred: Dword = 0;
        self.wait("GetOverlappedResult(close peripheral)", &mut transferred)
    }

    fn write(&mut self, buf: &[u8]) -> Result<(), String> {
        if buf.len() > Dword::MAX as usize {
            return Err("Buffer too large".to_string());
        }
        let len = buf.len() as Dword;
        let mut written: Dword = 0;
        self.reset_ov()?;
        let ok = unsafe {
            WriteFile(
                self.handle,
                buf.as_ptr() as *const c_void,
                len,
                &mut written,
                &mut self.ov,
            )
        };
        if ok == 0 {
            let e = last_error();
            if e != ERROR_IO_PENDING {
                return Err(format!("WriteFile failed: {e} ({})", os_error(e)));
            }
        }
        // The vendor HAL sleeps 50 ms before harvesting the overlapped result.
        // The wait is configurable for tuning; see --wait-ms.
        unsafe { Sleep(self.wait_ms) };
        let mut got: Dword = 0;
        self.wait("GetOverlappedResult(write)", &mut got)?;
        if got != len {
            return Err(format!("Short write: {got} of {len} bytes"));
        }
        Ok(())
    }

    fn read(&mut self, buf: &mut [u8]) -> Result<(), String> {
        if buf.len() > Dword::MAX as usize {
            return Err("Buffer too large".to_string());
        }
        let len = buf.len() as Dword;
        let mut got: Dword = 0;
        self.reset_ov()?;
        let ok = unsafe {
            ReadFile(
                self.handle,
                buf.as_mut_ptr() as *mut c_void,
                len,
                &mut got,
                &mut self.ov,
            )
        };
        if ok == 0 {
            let e = last_error();
            if e != ERROR_IO_PENDING {
                return Err(format!("ReadFile failed: {e} ({})", os_error(e)));
            }
        }
        unsafe { Sleep(self.wait_ms) };
        let mut transferred: Dword = 0;
        self.wait("GetOverlappedResult(read)", &mut transferred)?;
        if transferred != len {
            return Err(format!("Short read: {transferred} of {len} bytes"));
        }
        Ok(())
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        unsafe {
            if self.handle != INVALID_HANDLE_VALUE {
                CloseHandle(self.handle);
            }
            if !self.event.is_null() {
                CloseHandle(self.event);
            }
        }
    }
}

#[derive(Debug)]
struct ProbeInfo {
    version_text: String,
    version: i32,
    count1: u8,
    count2: u8,
}

fn atoi_prefix(s: &str) -> i32 {
    let t = s.trim_start();
    let bytes = t.as_bytes();
    let mut i = 0;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let digit_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == digit_start {
        return 0;
    }
    t[..i].parse::<i32>().unwrap_or(0)
}

fn parse_probe_response(resp: &[u8; 64]) -> Result<ProbeInfo, String> {
    if resp[0] != b'I'
        || resp[1] != b'S'
        || resp[2] != b'K'
        || resp[0x0d] != b'A'
        || resp[0x0e] != b'P'
    {
        return Err(
            "the device path opened, but the MCU response was not an ISK...AP signature"
                .to_string(),
        );
    }
    let version_text = String::from_utf8_lossy(&resp[9..13]).to_string();
    let version = atoi_prefix(&version_text);

    let (count1, count2) = if version >= 5 {
        let c1 = resp[0x26];
        let c2 = resp[0x27];
        if c1 == 0 && c2 == 0 {
            return Err("MCU reports zero LEDs on both channels; refusing to guess".to_string());
        }
        (c1, c2)
    } else {
        // Same fallback as the vendor HAL.
        (128, 0)
    };

    Ok(ProbeInfo {
        version_text,
        version,
        count1,
        count2,
    })
}

fn dump_response(resp: &[u8; 64]) {
    println!("MCU response (64 bytes):");
    for i in (0..64).step_by(16) {
        print!("  {i:04x}: ");
        for j in 0..16 {
            print!("{:02X} ", resp[i + j]);
        }
        print!(" |");
        for j in 0..16 {
            let c = resp[i + j];
            let ch = if (0x20..=0x7e).contains(&c) {
                c as char
            } else {
                '.'
            };
            print!("{ch}");
        }
        println!("|");
    }
}

fn probe(device: &mut Device, verbose: bool) -> Result<ProbeInfo, String> {
    let cmd = [0u8; 1];
    device.write(&cmd)?;
    let mut resp = [0u8; 64];
    device.read(&mut resp)?;
    if verbose {
        dump_response(&resp);
    }
    let info = parse_probe_response(&resp)?;
    println!(
        "MCU response version field: '{}' (atoi={})",
        info.version_text, info.version
    );
    Ok(info)
}

fn probe_with_open(device: &mut Device, verbose: bool) -> Result<ProbeInfo, String> {
    device.open_peripheral()?;
    let result = probe(device, verbose);
    let close_result = device.close_peripheral();
    let info = result?;
    close_result?;
    Ok(info)
}

fn parse_hex6(s: &str) -> Option<u32> {
    let s = s.strip_prefix('#').unwrap_or(s);
    if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(s, 16).ok()
}

fn parse_counts(s: &str) -> Result<(u8, u8), String> {
    let (a, b) = s
        .split_once(',')
        .ok_or_else(|| format!("Bad --counts A,B (expected two comma-separated numbers): {s}"))?;
    let a: u32 = a.parse().map_err(|_| format!("Bad --counts A,B: {s}"))?;
    let b: u32 = b.parse().map_err(|_| format!("Bad --counts A,B: {s}"))?;
    if a > MAX_REPORTED_LEDS || b > MAX_REPORTED_LEDS || a + b == 0 {
        return Err(format!(
            "Bad --counts A,B (0..255 each, not both zero): {s}"
        ));
    }
    Ok((a as u8, b as u8))
}

fn build_color_frame(
    count1: u8,
    count2: u8,
    rgb1: u32,
    rgb2: Option<u32>,
) -> Result<Vec<u8>, String> {
    let total = count1 as usize + count2 as usize;
    if total == 0 {
        return Err("LED count is zero".to_string());
    }
    let mut frame = Vec::with_capacity(5 + total * 3);
    frame.extend_from_slice(&[0x00, b'S', 0x02, count1, count2]);

    for i in 0..total {
        let (r, g, b) = match rgb2 {
            Some(rgb2) if total > 1 => {
                // Endpoints are exact; integer interpolation in between.
                let t1 = i as u32;
                let t2 = (total - 1 - i) as u32;
                let den = (total - 1) as u32;
                let mix = |shift: u32| -> u8 {
                    ((((rgb1 >> shift) & 0xff) * t2 + ((rgb2 >> shift) & 0xff) * t1) / den) as u8
                };
                (mix(16), mix(8), mix(0))
            }
            _ => (
                ((rgb1 >> 16) & 0xff) as u8,
                ((rgb1 >> 8) & 0xff) as u8,
                (rgb1 & 0xff) as u8,
            ),
        };
        // Wire order is G, R, B. The vendor HAL takes a Windows COLORREF
        // (0x00BBGGRR) and emits (d>>8), (d&0xff), (d>>16).
        frame.push(g);
        frame.push(r);
        frame.push(b);
    }
    Ok(frame)
}

fn print_frame_summary(frame: &[u8], total: usize) {
    println!(
        "Frame: {} bytes ({} LEDs, channel counts {} + {})",
        frame.len(),
        total,
        frame[3],
        frame[4]
    );
    println!(
        "Header: {:02X} {:02X} {:02X} {:02X} {:02X}",
        frame[0], frame[1], frame[2], frame[3], frame[4]
    );
    let first = total.min(3);
    for i in 0..first {
        let o = 5 + i * 3;
        println!(
            "  LED {}: G={:02X} R={:02X} B={:02X} (RGB={:02X}{:02X}{:02X})",
            i,
            frame[o],
            frame[o + 1],
            frame[o + 2],
            frame[o + 1],
            frame[o],
            frame[o + 2]
        );
    }
    if total > first {
        let i = total - 1;
        let o = 5 + i * 3;
        println!(
            "  LED {}: G={:02X} R={:02X} B={:02X} (RGB={:02X}{:02X}{:02X})",
            i,
            frame[o],
            frame[o + 1],
            frame[o + 2],
            frame[o + 1],
            frame[o],
            frame[o + 2]
        );
    }
}

fn send_frame(device: &mut Device, frame: &[u8], verbose: bool) -> Result<(), String> {
    device.open_peripheral()?;
    let write_result = device.write(frame);
    let close_result = device.close_peripheral();
    write_result?;
    close_result?;
    if verbose {
        println!("Frame written successfully.");
    }
    Ok(())
}

fn open_device(explicit: Option<&str>) -> Result<(Device, String), String> {
    if let Some(path) = explicit {
        let device = Device::open(path).map_err(|e| format!("[-] {e}"))?;
        return Ok((device, path.to_string()));
    }
    let paths = ["\\\\.\\STC0001", "\\\\.\\MXLC0001"];
    let mut last_error = String::new();
    for path in paths {
        match Device::open(path) {
            Ok(device) => return Ok((device, path.to_string())),
            Err(e) => last_error = e,
        }
    }
    Err(format!(
        "[-] {last_error}\n\nNo STC MCU device path could be opened.\nCheck first:\n  1) ACPI\\STC0001 exists and StcMcuI2cDriver is attached;\n  2) Intel Serial IO I2C driver is installed and I2C0 is working;\n  3) the STC ACPI child device is present under I2C0.\nRun Diagnose-StcLed.ps1 for a checklist."
    ))
}

fn usage() -> &'static str {
    "stc-led - Maxsun STC MCU ARGB controller (H610M-H V1 WIFI)\n\n\
Usage:\n  \
  stc-led status [--wait-ms N] [--verbose]\n  \
  stc-led fill RRGGBB [--counts A,B] [--wait-ms N] [--dry-run] [--verbose]\n  \
  stc-led off [--counts A,B] [--wait-ms N] [--dry-run] [--verbose]\n  \
  stc-led gradient RRGGBB RRGGBB [--counts A,B] [--wait-ms N] [--dry-run] [--verbose]\n  \
  stc-led repl [--counts A,B] [--wait-ms N] [--device PATH] [--verbose]\n  \
  stc-led selftest\n\n\
RRGGBB is six hex digits (e.g. FF6600). With no --counts, fill/gradient ask\n\
the MCU for its LED counts first. --dry-run only prints the frame.\n\
--wait-ms N controls the Sleep(N) after each overlapped write/read (default 0;\n\
use 50 to mirror the vendor HAL if troubleshooting).\n\
repl keeps the device open and accepts fill/gradient/off/status/counts/wait/quit\n\
commands from stdin, avoiding a probe and process start for every frame.\n\
This tool only sends the STC LED colour/probe protocol to \\\\.\\STC0001; it\n\
does not access fan PWM, the EC, SMBus, WMI or UEFI variables.\n"
}

fn self_test() -> Result<(), String> {
    // Red fill in G,R,B wire order is 00,FF,00.
    let frame = build_color_frame(2, 1, 0xFF0000, None)?;
    if frame.len() != 14
        || frame[0] != 0
        || frame[1] != b'S'
        || frame[2] != 2
        || frame[3] != 2
        || frame[4] != 1
    {
        return Err("selftest: wrong header or length".to_string());
    }
    if frame[5..8] != [0x00, 0xFF, 0x00] || frame[11..14] != [0x00, 0xFF, 0x00] {
        return Err("selftest: wrong GRB fill bytes".to_string());
    }

    // Gradient red -> blue over 3 LEDs: red, purple, blue.
    let frame = build_color_frame(3, 0, 0xFF0000, Some(0x0000FF))?;
    if frame.len() != 14
        || frame[5..8] != [0x00, 0xFF, 0x00]
        || frame[8..11] != [0x00, 0x7F, 0x7F]
        || frame[11..14] != [0x00, 0x00, 0xFF]
    {
        return Err("selftest: wrong gradient bytes".to_string());
    }

    // Probe parser with a synthetic 64-byte response.
    let mut resp = [0u8; 64];
    resp[0] = b'I';
    resp[1] = b'S';
    resp[2] = b'K';
    resp[0x0d] = b'A';
    resp[0x0e] = b'P';
    resp[9..13].copy_from_slice(b"0012");
    resp[0x26] = 64;
    resp[0x27] = 64;
    let info = parse_probe_response(&resp)?;
    if info.version != 12 || info.count1 != 64 || info.count2 != 64 {
        return Err("selftest: wrong parsed probe response".to_string());
    }

    let mut old = [0u8; 64];
    old[..3].copy_from_slice(b"ISK");
    old[0x0d] = b'A';
    old[0x0e] = b'P';
    old[9..13].copy_from_slice(b"0004");
    let old_info = parse_probe_response(&old)?;
    if old_info.count1 != 128 || old_info.count2 != 0 {
        return Err("selftest: old firmware fallback failed".to_string());
    }

    Ok(())
}

fn run_repl(
    device_path: Option<&str>,
    verbose: bool,
    wait_ms: Option<u32>,
    explicit_counts: Option<(u8, u8)>,
) -> i32 {
    let (mut device, used_path) = match open_device(device_path) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{e}");
            return 3;
        }
    };
    println!("Opened: {used_path}");
    if let Some(ms) = wait_ms {
        device.set_wait_ms(ms);
    }

    let (mut count1, mut count2) = match explicit_counts {
        Some(v) => v,
        None => match probe_with_open(&mut device, verbose) {
            Ok(info) => (info.count1, info.count2),
            Err(e) => {
                eprintln!("[-] {e}");
                return 5;
            }
        },
    };
    println!("MCU present. LED counts: channel1={count1} channel2={count2}");
    println!(
        "REPL ready. Commands: fill RRGGBB | gradient A B | off | status | counts A,B | wait MS | quit"
    );

    let stdin = io::stdin();
    let mut line = String::new();
    loop {
        line.clear();
        match stdin.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => {
                eprintln!("stdin read error: {e}");
                return 4;
            }
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        match parts[0] {
            "quit" | "exit" => break,
            "help" => {
                println!("fill RRGGBB | gradient A B | off | status | counts A,B | wait MS | quit")
            }
            "wait" => {
                if parts.len() != 2 {
                    eprintln!("usage: wait MS");
                    continue;
                }
                match parts[1].parse::<u32>() {
                    Ok(ms) => {
                        device.set_wait_ms(ms);
                        println!("wait_ms={ms}");
                    }
                    Err(_) => eprintln!("Bad wait value: {}", parts[1]),
                }
            }
            "counts" => {
                if parts.len() != 2 {
                    eprintln!("usage: counts A,B");
                    continue;
                }
                match parse_counts(parts[1]) {
                    Ok((a, b)) => {
                        count1 = a;
                        count2 = b;
                        println!("counts={a},{b}");
                    }
                    Err(e) => eprintln!("{e}"),
                }
            }
            "status" => match probe_with_open(&mut device, verbose) {
                Ok(info) => {
                    count1 = info.count1;
                    count2 = info.count2;
                    println!("MCU present. LED counts: channel1={count1} channel2={count2}");
                }
                Err(e) => eprintln!("[-] {e}"),
            },
            "fill" | "color" => {
                if parts.len() != 2 {
                    eprintln!("usage: fill RRGGBB");
                    continue;
                }
                let rgb = match parse_hex6(parts[1]) {
                    Some(v) => v,
                    None => {
                        eprintln!("Bad RRGGBB colour: {}", parts[1]);
                        continue;
                    }
                };
                let frame = match build_color_frame(count1, count2, rgb, None) {
                    Ok(f) => f,
                    Err(e) => {
                        eprintln!("Could not build frame: {e}");
                        continue;
                    }
                };
                if verbose {
                    print_frame_summary(&frame, count1 as usize + count2 as usize);
                }
                if let Err(e) = send_frame(&mut device, &frame, verbose) {
                    eprintln!("[-] {e}");
                    return 4;
                }
                if verbose {
                    println!("OK fill {rgb:06X}");
                }
            }
            "gradient" => {
                if parts.len() != 3 {
                    eprintln!("usage: gradient RRGGBB RRGGBB");
                    continue;
                }
                let a = match parse_hex6(parts[1]) {
                    Some(v) => v,
                    None => {
                        eprintln!("Bad RRGGBB colour: {}", parts[1]);
                        continue;
                    }
                };
                let b = match parse_hex6(parts[2]) {
                    Some(v) => v,
                    None => {
                        eprintln!("Bad second RRGGBB colour: {}", parts[2]);
                        continue;
                    }
                };
                let frame = match build_color_frame(count1, count2, a, Some(b)) {
                    Ok(f) => f,
                    Err(e) => {
                        eprintln!("Could not build frame: {e}");
                        continue;
                    }
                };
                if verbose {
                    print_frame_summary(&frame, count1 as usize + count2 as usize);
                }
                if let Err(e) = send_frame(&mut device, &frame, verbose) {
                    eprintln!("[-] {e}");
                    return 4;
                }
                if verbose {
                    println!("OK gradient {a:06X} {b:06X}");
                }
            }
            "off" => {
                if parts.len() != 1 {
                    eprintln!("usage: off");
                    continue;
                }
                let frame = match build_color_frame(count1, count2, 0, None) {
                    Ok(f) => f,
                    Err(e) => {
                        eprintln!("Could not build frame: {e}");
                        continue;
                    }
                };
                if verbose {
                    print_frame_summary(&frame, count1 as usize + count2 as usize);
                }
                if let Err(e) = send_frame(&mut device, &frame, verbose) {
                    eprintln!("[-] {e}");
                    return 4;
                }
                if verbose {
                    println!("OK off");
                }
            }
            other => eprintln!("Unknown REPL command: {other}"),
        }
    }
    0
}

fn run(args: &[String]) -> i32 {
    if args.is_empty() {
        print!("{}", usage());
        return 2;
    }
    let command = args[0].as_str();
    if matches!(command, "-h" | "--help" | "help") {
        print!("{}", usage());
        return 0;
    }
    if command == "selftest" {
        return match self_test() {
            Ok(()) => {
                println!("selftest OK");
                0
            }
            Err(e) => {
                eprintln!("selftest failed: {e}");
                1
            }
        };
    }

    let mut verbose = false;
    let mut dry_run = false;
    let mut counts_arg: Option<String> = None;
    let mut device_path: Option<String> = None;
    let mut wait_ms_arg: Option<u32> = None;
    let mut positional: Vec<String> = Vec::new();

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--verbose" | "-v" => verbose = true,
            "--dry-run" => dry_run = true,
            "--counts" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("--counts needs A,B");
                    return 2;
                }
                counts_arg = Some(args[i].clone());
            }
            "--device" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("--device needs a path");
                    return 2;
                }
                device_path = Some(args[i].clone());
            }
            "--wait-ms" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("--wait-ms needs a number of milliseconds");
                    return 2;
                }
                match args[i].parse::<u32>() {
                    Ok(v) => wait_ms_arg = Some(v),
                    Err(_) => {
                        eprintln!("Bad --wait-ms value: {}", args[i]);
                        return 2;
                    }
                }
            }
            s if s.starts_with('-') => {
                eprintln!("Unknown option: {s}");
                return 2;
            }
            s => positional.push(s.to_string()),
        }
        i += 1;
    }

    if command == "status" {
        if dry_run || !positional.is_empty() {
            eprintln!("status takes no positional arguments and does not support --dry-run");
            return 2;
        }
        let (mut device, used_path) = match open_device(device_path.as_deref()) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("{e}");
                return 3;
            }
        };
        println!("Opened: {used_path}");
        if let Some(ms) = wait_ms_arg {
            device.set_wait_ms(ms);
        }
        return match probe_with_open(&mut device, verbose) {
            Ok(info) => {
                println!(
                    "MCU present. LED counts: channel1={} channel2={}",
                    info.count1, info.count2
                );
                0
            }
            Err(e) => {
                eprintln!("[-] {e}");
                5
            }
        };
    }

    if command == "repl" {
        if dry_run || !positional.is_empty() {
            eprintln!("repl takes no positional arguments and does not support --dry-run");
            return 2;
        }
        let explicit_counts = match counts_arg.as_deref().map(parse_counts) {
            None => None,
            Some(Ok(v)) => Some(v),
            Some(Err(e)) => {
                eprintln!("{e}");
                return 2;
            }
        };
        return run_repl(
            device_path.as_deref(),
            verbose,
            wait_ms_arg,
            explicit_counts,
        );
    }

    let (rgb1, rgb2) = match command {
        "fill" => {
            if positional.len() != 1 {
                eprintln!("fill needs exactly one RRGGBB colour");
                return 2;
            }
            match parse_hex6(&positional[0]) {
                Some(v) => (v, None),
                None => {
                    eprintln!("Bad RRGGBB colour: {}", positional[0]);
                    return 2;
                }
            }
        }
        "gradient" => {
            if positional.len() != 2 {
                eprintln!("gradient needs two RRGGBB colours");
                return 2;
            }
            let a = match parse_hex6(&positional[0]) {
                Some(v) => v,
                None => {
                    eprintln!("Bad RRGGBB colour: {}", positional[0]);
                    return 2;
                }
            };
            let b = match parse_hex6(&positional[1]) {
                Some(v) => v,
                None => {
                    eprintln!("Bad second RRGGBB colour: {}", positional[1]);
                    return 2;
                }
            };
            (a, Some(b))
        }
        "off" => {
            if !positional.is_empty() {
                eprintln!("off takes no positional arguments");
                return 2;
            }
            (0, None)
        }
        other => {
            eprintln!("Unknown command: {other}");
            print!("{}", usage());
            return 2;
        }
    };

    let explicit_counts = match counts_arg.as_deref().map(parse_counts) {
        None => None,
        Some(Ok(v)) => Some(v),
        Some(Err(e)) => {
            eprintln!("{e}");
            return 2;
        }
    };

    if dry_run {
        let (count1, count2) = explicit_counts.unwrap_or((128, 0));
        let frame = match build_color_frame(count1, count2, rgb1, rgb2) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("Could not build frame: {e}");
                return 6;
            }
        };
        print_frame_summary(&frame, count1 as usize + count2 as usize);
        println!("Dry run: no device I/O performed.");
        return 0;
    }

    let (mut device, used_path) = match open_device(device_path.as_deref()) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{e}");
            return 3;
        }
    };
    println!("Opened: {used_path}");
    if let Some(ms) = wait_ms_arg {
        device.set_wait_ms(ms);
    }

    let (count1, count2) = match explicit_counts {
        Some(v) => v,
        None => match probe_with_open(&mut device, verbose) {
            Ok(info) => {
                println!(
                    "MCU present. LED counts: channel1={} channel2={}",
                    info.count1, info.count2
                );
                (info.count1, info.count2)
            }
            Err(e) => {
                eprintln!("[-] {e}");
                return 5;
            }
        },
    };

    let frame = match build_color_frame(count1, count2, rgb1, rgb2) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("Could not build frame: {e}");
            return 6;
        }
    };
    if verbose {
        print_frame_summary(&frame, count1 as usize + count2 as usize);
    }
    if let Err(e) = send_frame(&mut device, &frame, verbose) {
        eprintln!("[-] {e}");
        return 4;
    }
    println!(
        "Sent {} bytes for {} LEDs.",
        frame.len(),
        count1 as usize + count2 as usize
    );
    0
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = run(&args);
    // Let Drop close the device handle before exiting.
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_red_uses_grb_order() {
        let frame = build_color_frame(2, 1, 0xFF0000, None).unwrap();
        assert_eq!(frame.len(), 14);
        assert_eq!(&frame[..5], &[0, b'S', 2, 2, 1]);
        assert_eq!(&frame[5..8], &[0x00, 0xFF, 0x00]);
        assert_eq!(&frame[11..14], &[0x00, 0xFF, 0x00]);
    }

    #[test]
    fn gradient_red_to_blue() {
        let frame = build_color_frame(3, 0, 0xFF0000, Some(0x0000FF)).unwrap();
        assert_eq!(&frame[5..8], &[0x00, 0xFF, 0x00]);
        assert_eq!(&frame[8..11], &[0x00, 0x7F, 0x7F]);
        assert_eq!(&frame[11..14], &[0x00, 0x00, 0xFF]);
    }

    #[test]
    fn probe_parsing_and_old_fallback() {
        let mut resp = [0u8; 64];
        resp[..3].copy_from_slice(b"ISK");
        resp[0x0d] = b'A';
        resp[0x0e] = b'P';
        resp[9..13].copy_from_slice(b"0012");
        resp[0x26] = 64;
        resp[0x27] = 64;
        let info = parse_probe_response(&resp).unwrap();
        assert_eq!((info.version, info.count1, info.count2), (12, 64, 64));

        resp[9..13].copy_from_slice(b"0004");
        resp[0x26] = 0;
        resp[0x27] = 0;
        let old = parse_probe_response(&resp).unwrap();
        assert_eq!((old.count1, old.count2), (128, 0));
    }

    #[test]
    fn hex_and_counts() {
        assert_eq!(parse_hex6("FF6600"), Some(0xFF6600));
        assert_eq!(parse_hex6("#00ff00"), Some(0x00FF00));
        assert_eq!(parse_hex6("12345"), None);
        assert_eq!(parse_counts("64,64"), Ok((64, 64)));
        assert!(parse_counts("256,0").is_err());
        assert!(parse_counts("0,0").is_err());
    }
}
