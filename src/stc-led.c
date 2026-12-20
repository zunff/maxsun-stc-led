/*
 * stc-led.exe - minimal user-mode controller for the Maxsun STC motherboard
 * RGB MCU (the controller behind the 3-pin ARGB header on MS-Challenger
 * H610M-H V1 WIFI).
 *
 * It talks to Maxsun's signed StcMcuI2cDriver through \\.\STC0001, the same
 * transport used by the vendor's Aac_StcMcuMBLight\AacHal_x64.dll.
 *
 * Protocol recovered from AacHal_x64.dll 1.08.00 (SHA-256 977971cd...):
 *   probe:  WriteFile([00]) then ReadFile(64), expect "ISK" at 0,
 *           'A' at 0x0d, 'P' at 0x0e. If atoi(resp+9) >= 5 the channel
 *           LED counts are resp[0x26], resp[0x27]; otherwise 128, 0.
 *   colors: WriteFile([00,'S',02,count1,count2, G,R,B, G,R,B, ...])
 *
 * Colour-order note: the vendor HAL takes a Windows COLORREF (0x00BBGGRR)
 * and writes (color>>8), (color&0xff), (color>>16), i.e. G,R,B on the wire.
 * An earlier build of this tool wrote G,B,R, which made FF6600 look blue
 * on the real hardware. The corrected order is G,R,B.
 *
 * This is an independent, clean-room reimplementation of the tiny subset
 * needed for a solid colour / two-colour gradient. It is not affiliated
 * with Maxsun.
 *
 * Build (x64 Native Tools Command Prompt):
 *   cl /nologo /O2 /MT /W4 /Fe:stc-led.exe stc-led.c
 */

#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <ctype.h>

#define IOCTL_OPEN_PERIPHERAL  0x4001C00u
#define IOCTL_CLOSE_PERIPHERAL 0x4001C04u
#define MAX_REPORTED_LEDS      255u
#define MAX_FRAME_BYTES        (5u + 2u * MAX_REPORTED_LEDS * 3u)

typedef struct StcDevice {
    HANDLE handle;
    HANDLE event;
    OVERLAPPED ov;
} StcDevice;

static void print_win32(const char *what, DWORD err)
{
    LPSTR msg = NULL;
    DWORD n = FormatMessageA(FORMAT_MESSAGE_ALLOCATE_BUFFER | FORMAT_MESSAGE_FROM_SYSTEM |
                                 FORMAT_MESSAGE_IGNORE_INSERTS,
                             NULL, err, 0, (LPSTR)&msg, 0, NULL);
    if (n && msg) {
        while (n > 0 && (msg[n - 1] == '\r' || msg[n - 1] == '\n')) msg[--n] = 0;
        fprintf(stderr, "[-] %s failed: %lu (%s)\n", what, (unsigned long)err, msg);
        LocalFree(msg);
    } else {
        fprintf(stderr, "[-] %s failed: %lu\n", what, (unsigned long)err);
    }
}

static void reset_overlapped(StcDevice *d)
{
    /* Keep hEvent, clear the per-operation status/offset fields. */
    d->ov.Internal = 0;
    d->ov.InternalHigh = 0;
    d->ov.Offset = 0;
    d->ov.OffsetHigh = 0;
    ResetEvent(d->event);
}

static int wait_overlapped(StcDevice *d, const char *what, DWORD *transferred)
{
    DWORD got = 0;
    if (!GetOverlappedResult(d->handle, &d->ov, &got, TRUE)) {
        print_win32(what, GetLastError());
        return -1;
    }
    if (transferred) *transferred = got;
    return 0;
}

static int stc_open(StcDevice *d, const char *path)
{
    ZeroMemory(d, sizeof(*d));
    d->handle = INVALID_HANDLE_VALUE;
    d->event = CreateEventW(NULL, TRUE, FALSE, NULL);
    if (!d->event) {
        print_win32("CreateEventW", GetLastError());
        return -1;
    }
    d->ov.hEvent = d->event;

    /* Match the vendor HAL: GENERIC_READ|GENERIC_WRITE, no sharing,
       OPEN_ALWAYS, FILE_FLAG_OVERLAPPED. */
    d->handle = CreateFileA(path, GENERIC_READ | GENERIC_WRITE, 0, NULL,
                            OPEN_ALWAYS, FILE_FLAG_OVERLAPPED, NULL);
    if (d->handle == INVALID_HANDLE_VALUE) {
        DWORD e = GetLastError();
        fprintf(stderr, "[-] Cannot open %s\n", path);
        print_win32("CreateFileA", e);
        CloseHandle(d->event);
        d->event = NULL;
        return -1;
    }
    return 0;
}

static void stc_close(StcDevice *d)
{
    if (d->handle && d->handle != INVALID_HANDLE_VALUE) CloseHandle(d->handle);
    if (d->event) CloseHandle(d->event);
    d->handle = INVALID_HANDLE_VALUE;
    d->event = NULL;
}

static int stc_open_peripheral(StcDevice *d)
{
    DWORD got = 0;
    BOOL ok;
    reset_overlapped(d);
    ok = DeviceIoControl(d->handle, IOCTL_OPEN_PERIPHERAL, NULL, 0, NULL, 0, &got, &d->ov);
    if (!ok) {
        DWORD e = GetLastError();
        if (e != ERROR_IO_PENDING) {
            print_win32("DeviceIoControl(open peripheral)", e);
            return -1;
        }
    }
    return wait_overlapped(d, "GetOverlappedResult(open peripheral)", &got);
}

static int stc_close_peripheral(StcDevice *d)
{
    DWORD got = 0;
    BOOL ok;
    reset_overlapped(d);
    ok = DeviceIoControl(d->handle, IOCTL_CLOSE_PERIPHERAL, NULL, 0, NULL, 0, &got, &d->ov);
    if (!ok) {
        DWORD e = GetLastError();
        if (e != ERROR_IO_PENDING) {
            print_win32("DeviceIoControl(close peripheral)", e);
            return -1;
        }
    }
    return wait_overlapped(d, "GetOverlappedResult(close peripheral)", &got);
}

static int stc_write(StcDevice *d, const unsigned char *buf, DWORD len)
{
    DWORD written = 0;
    BOOL ok;
    reset_overlapped(d);
    ok = WriteFile(d->handle, buf, len, &written, &d->ov);
    if (!ok) {
        DWORD e = GetLastError();
        if (e != ERROR_IO_PENDING) {
            print_win32("WriteFile", e);
            return -1;
        }
    }
    /* The vendor HAL waits 50 ms before harvesting the overlapped result. */
    Sleep(50);
    if (wait_overlapped(d, "GetOverlappedResult(write)", &written) != 0) return -1;
    if (written != len) {
        fprintf(stderr, "[-] Short write: %lu of %lu bytes\n", (unsigned long)written, (unsigned long)len);
        return -1;
    }
    return 0;
}

static int stc_read(StcDevice *d, unsigned char *buf, DWORD len)
{
    DWORD got = 0;
    BOOL ok;
    reset_overlapped(d);
    ok = ReadFile(d->handle, buf, len, &got, &d->ov);
    if (!ok) {
        DWORD e = GetLastError();
        if (e != ERROR_IO_PENDING) {
            print_win32("ReadFile", e);
            return -1;
        }
    }
    Sleep(50);
    if (wait_overlapped(d, "GetOverlappedResult(read)", &got) != 0) return -1;
    if (got != len) {
        fprintf(stderr, "[-] Short read: %lu of %lu bytes\n", (unsigned long)got, (unsigned long)len);
        return -1;
    }
    return 0;
}

static int try_open_device(StcDevice *d, const char *explicit_path, const char **used_path)
{
    static const char *paths[] = {"\\\\.\\STC0001", "\\\\.\\MXLC0001"};
    int i;
    if (explicit_path) {
        if (stc_open(d, explicit_path) == 0) {
            *used_path = explicit_path;
            return 0;
        }
        return -1;
    }
    for (i = 0; i < 2; ++i) {
        if (stc_open(d, paths[i]) == 0) {
            *used_path = paths[i];
            return 0;
        }
    }
    fprintf(stderr, "\nNo STC MCU device path could be opened.\n"
                    "Check first:\n"
                    "  1) ACPI\\STC0001 exists and StcMcuI2cDriver is attached;\n"
                    "  2) Intel Serial IO I2C driver is installed and I2C0 is working;\n"
                    "  3) the BIOS is in External Control mode (STCARGB SSDT loaded).\n"
                    "Run Diagnose-StcLed.ps1 for a checklist.\n");
    return -1;
}

/* Returns 0 on success and fills counts. Mirrors checkI2cStcMcuExist(). */
static int stc_probe(StcDevice *d, unsigned char *count1, unsigned char *count2, int verbose)
{
    unsigned char cmd = 0;
    unsigned char resp[64];
    char vbuf[5];
    int ver;
    int i;

    memset(resp, 0, sizeof(resp));
    if (stc_write(d, &cmd, 1) != 0) return -1;
    if (stc_read(d, resp, sizeof(resp)) != 0) return -1;

    if (verbose) {
        printf("MCU response (%u bytes):\n", (unsigned)sizeof(resp));
        for (i = 0; i < (int)sizeof(resp); i += 16) {
            int j;
            printf("  %04x: ", i);
            for (j = 0; j < 16 && i + j < (int)sizeof(resp); ++j) printf("%02X ", resp[i + j]);
            printf(" |");
            for (j = 0; j < 16 && i + j < (int)sizeof(resp); ++j) {
                unsigned char c = resp[i + j];
                putchar(c >= 0x20 && c <= 0x7e ? c : '.');
            }
            printf("|\n");
        }
    }

    if (resp[0] != 'I' || resp[1] != 'S' || resp[2] != 'K' ||
        resp[0x0d] != 'A' || resp[0x0e] != 'P') {
        fprintf(stderr, "[-] The device path opened, but the MCU response was not an ISK...AP signature.\n");
        return -1;
    }

    memcpy(vbuf, resp + 9, 4);
    vbuf[4] = 0;
    ver = atoi(vbuf);
    printf("MCU response version field: '%s' (atoi=%d)\n", vbuf, ver);

    if (ver >= 5) {
        *count1 = resp[0x26];
        *count2 = resp[0x27];
        if (*count1 == 0 && *count2 == 0) {
            fprintf(stderr, "[-] MCU reports zero LEDs on both channels; refusing to guess.\n");
            return -1;
        }
    } else {
        /* Same fallback as the vendor HAL. */
        *count1 = 128;
        *count2 = 0;
    }
    return 0;
}

static int parse_hex6(const char *s, unsigned *out)
{
    unsigned v = 0;
    int i;
    if (s && *s == '#') ++s;
    if (!s || strlen(s) != 6) return -1;
    for (i = 0; i < 6; ++i) {
        unsigned char c = (unsigned char)s[i];
        if (!isxdigit(c)) return -1;
        v <<= 4;
        if (c >= '0' && c <= '9') v |= (unsigned)(c - '0');
        else if (c >= 'a' && c <= 'f') v |= (unsigned)(c - 'a' + 10);
        else v |= (unsigned)(c - 'A' + 10);
    }
    *out = v;
    return 0;
}

static int parse_counts(const char *s, unsigned char *a, unsigned char *b)
{
    unsigned x = 0, y = 0;
    char tail = 0;
    if (sscanf(s, "%u,%u%c", &x, &y, &tail) != 2) return -1;
    if (x > MAX_REPORTED_LEDS || y > MAX_REPORTED_LEDS) return -1;
    if (x + y == 0) return -1;
    *a = (unsigned char)x;
    *b = (unsigned char)y;
    return 0;
}

static int build_color_frame(unsigned char *buf, size_t cap,
                             unsigned char count1, unsigned char count2,
                             unsigned rgb1, int have_rgb2, unsigned rgb2)
{
    unsigned total = (unsigned)count1 + (unsigned)count2;
    size_t need = 5 + (size_t)total * 3;
    unsigned i;
    if (total == 0 || need > cap) return -1;
    buf[0] = 0x00;
    buf[1] = 'S';
    buf[2] = 0x02;
    buf[3] = count1;
    buf[4] = count2;
    for (i = 0; i < total; ++i) {
        unsigned r, g, b;
        if (!have_rgb2 || total == 1) {
            r = (rgb1 >> 16) & 0xff; g = (rgb1 >> 8) & 0xff; b = rgb1 & 0xff;
        } else {
            /* Endpoints are exact; integer interpolation in between. */
            unsigned t1 = i, t2 = total - 1 - i, den = total - 1;
            r = (((rgb1 >> 16) & 0xff) * t2 + ((rgb2 >> 16) & 0xff) * t1) / den;
            g = (((rgb1 >> 8) & 0xff) * t2 + ((rgb2 >> 8) & 0xff) * t1) / den;
            b = ((rgb1 & 0xff) * t2 + (rgb2 & 0xff) * t1) / den;
        }
        /* Vendor wire order: G, R, B. The HAL input dword is COLORREF
           (0x00BBGGRR), so it emits (d>>8), (d&0xff), (d>>16). */
        buf[5 + i * 3 + 0] = (unsigned char)g;
        buf[5 + i * 3 + 1] = (unsigned char)r;
        buf[5 + i * 3 + 2] = (unsigned char)b;
    }
    return (int)need;
}

static void print_frame_summary(const unsigned char *buf, size_t len, int total)
{
    size_t i;
    printf("Frame: %zu bytes (%d LEDs, channel counts %u + %u)\n",
           len, total, (unsigned)buf[3], (unsigned)buf[4]);
    printf("Header: %02X %02X %02X %02X %02X\n", buf[0], buf[1], buf[2], buf[3], buf[4]);
    for (i = 0; i < 3 && (size_t)(5 + i * 3 + 2) < len; ++i) {
        size_t o = 5 + i * 3;
        printf("  LED %zu: G=%02X R=%02X B=%02X (RGB=%02X%02X%02X)\n",
               i, buf[o], buf[o + 1], buf[o + 2], buf[o + 1], buf[o], buf[o + 2]);
    }
    if (len > 8) {
        size_t o = len - 3;
        printf("  LED %d: G=%02X R=%02X B=%02X (RGB=%02X%02X%02X)\n",
               total - 1, buf[o], buf[o + 1], buf[o + 2], buf[o + 1], buf[o], buf[o + 2]);
    }
}

static int send_frame(StcDevice *d, const unsigned char *frame, size_t len, int verbose)
{
    if (stc_open_peripheral(d) != 0) return -1;
    if (stc_write(d, frame, (DWORD)len) != 0) {
        stc_close_peripheral(d);
        return -1;
    }
    if (stc_close_peripheral(d) != 0) {
        fprintf(stderr, "[-] Color frame was written, but closing the MCU transaction failed.\n");
        return -1;
    }
    if (verbose) printf("Frame written successfully.\n");
    return 0;
}

static void usage(void)
{
    printf("stc-led - Maxsun STC MCU ARGB controller (H610M-H V1 WIFI)\n\n"
           "Usage:\n"
           "  stc-led status [--verbose]\n"
           "  stc-led fill RRGGBB [--counts A,B] [--dry-run] [--verbose]\n"
           "  stc-led off [--counts A,B] [--dry-run] [--verbose]\n"
           "  stc-led gradient RRGGBB RRGGBB [--counts A,B] [--dry-run] [--verbose]\n"
           "  stc-led selftest\n\n"
           "RRGGBB is six hex digits (e.g. FF6600). With no --counts, fill/gradient\n"
           "ask the MCU for its LED counts first. --dry-run only prints the frame.\n"
           "Run from an elevated prompt if opening \\\\.\\STC0001 returns access denied.\n");
}

static int self_test(void)
{
    unsigned char frame[MAX_FRAME_BYTES];
    int n;
    unsigned char a = 2, b = 1;

    /* Red fill in G,R,B wire order is 00,FF,00. */
    n = build_color_frame(frame, sizeof(frame), a, b, 0xFF0000u, 0, 0);
    if (n != 14) { fprintf(stderr, "selftest: wrong fill length %d\n", n); return 1; }
    if (frame[0] != 0 || frame[1] != 'S' || frame[2] != 2 || frame[3] != 2 || frame[4] != 1) {
        fprintf(stderr, "selftest: wrong header\n"); return 1;
    }
    if (frame[5] != 0 || frame[6] != 0xFF || frame[7] != 0 ||
        frame[11] != 0 || frame[12] != 0xFF || frame[13] != 0) {
        fprintf(stderr, "selftest: wrong GRB fill bytes\n"); return 1;
    }

    /* Gradient red -> blue over 3 LEDs: red, purple, blue. */
    n = build_color_frame(frame, sizeof(frame), 3, 0, 0xFF0000u, 1, 0x0000FFu);
    if (n != 14) { fprintf(stderr, "selftest: wrong gradient length %d\n", n); return 1; }
    if (frame[5] != 0 || frame[6] != 0xFF || frame[7] != 0 ||
        frame[8] != 0x00 || frame[9] != 0x7F || frame[10] != 0x7F ||
        frame[11] != 0x00 || frame[12] != 0x00 || frame[13] != 0xFF) {
        fprintf(stderr, "selftest: wrong gradient bytes %02X%02X%02X %02X%02X%02X %02X%02X%02X\n",
                frame[5], frame[6], frame[7], frame[8], frame[9], frame[10], frame[11], frame[12], frame[13]);
        return 1;
    }
    printf("selftest OK\n");
    return 0;
}

int main(int argc, char **argv)
{
    const char *cmd;
    const char *explicit_path = NULL;
    const char *counts_arg = NULL;
    int dry_run = 0, verbose = 0;
    unsigned rgb1 = 0, rgb2 = 0;
    int have_rgb2 = 0;
    unsigned char count1 = 128, count2 = 0;
    unsigned char frame[MAX_FRAME_BYTES];
    int frame_len, i;
    StcDevice dev;
    const char *used_path = NULL;

    if (argc < 2) { usage(); return 2; }
    cmd = argv[1];
    if (!strcmp(cmd, "-h") || !strcmp(cmd, "--help") || !strcmp(cmd, "help")) { usage(); return 0; }
    if (!strcmp(cmd, "selftest")) return self_test();

    for (i = 2; i < argc; ++i) {
        if (!strcmp(argv[i], "--verbose") || !strcmp(argv[i], "-v")) verbose = 1;
        else if (!strcmp(argv[i], "--dry-run")) dry_run = 1;
        else if (!strcmp(argv[i], "--counts") && i + 1 < argc) counts_arg = argv[++i];
        else if (!strcmp(argv[i], "--device") && i + 1 < argc) explicit_path = argv[++i];
        else if (argv[i][0] == '-') { fprintf(stderr, "Unknown option: %s\n", argv[i]); return 2; }
    }

    if (!strcmp(cmd, "status")) {
        if (dry_run) { fprintf(stderr, "status does not support --dry-run\n"); return 2; }
        if (try_open_device(&dev, explicit_path, &used_path) != 0) return 3;
        printf("Opened: %s\n", used_path);
        if (stc_open_peripheral(&dev) != 0) { stc_close(&dev); return 4; }
        if (stc_probe(&dev, &count1, &count2, verbose) != 0) {
            stc_close_peripheral(&dev); stc_close(&dev); return 5;
        }
        printf("MCU present. LED counts: channel1=%u channel2=%u\n", (unsigned)count1, (unsigned)count2);
        if (stc_close_peripheral(&dev) != 0) { stc_close(&dev); return 4; }
        stc_close(&dev);
        return 0;
    }

    if (!strcmp(cmd, "fill") || !strcmp(cmd, "gradient")) {
        if (argc < 3) { usage(); return 2; }
        if (parse_hex6(argv[2], &rgb1) != 0) { fprintf(stderr, "Bad RRGGBB colour: %s\n", argv[2]); return 2; }
        if (!strcmp(cmd, "gradient")) {
            if (argc < 4) { usage(); return 2; }
            if (parse_hex6(argv[3], &rgb2) != 0) { fprintf(stderr, "Bad second RRGGBB colour: %s\n", argv[3]); return 2; }
            have_rgb2 = 1;
        }
    } else if (!strcmp(cmd, "off")) {
        rgb1 = 0; have_rgb2 = 0;
    } else {
        fprintf(stderr, "Unknown command: %s\n", cmd);
        usage();
        return 2;
    }

    if (counts_arg) {
        if (parse_counts(counts_arg, &count1, &count2) != 0) {
            fprintf(stderr, "Bad --counts A,B (0..255 each, not both zero): %s\n", counts_arg);
            return 2;
        }
    }

    if (dry_run) {
        if (!counts_arg) { count1 = 128; count2 = 0; }
    } else {
        if (try_open_device(&dev, explicit_path, &used_path) != 0) return 3;
        printf("Opened: %s\n", used_path);
        if (stc_open_peripheral(&dev) != 0) { stc_close(&dev); return 4; }
        if (!counts_arg) {
            if (stc_probe(&dev, &count1, &count2, verbose) != 0) {
                stc_close_peripheral(&dev); stc_close(&dev); return 5;
            }
            printf("MCU present. LED counts: channel1=%u channel2=%u\n", (unsigned)count1, (unsigned)count2);
            /* Mirror the vendor: close the probe transaction, then open a
               fresh one for the colour write. */
            if (stc_close_peripheral(&dev) != 0) { stc_close(&dev); return 4; }
            if (stc_open_peripheral(&dev) != 0) { stc_close(&dev); return 4; }
        }
        frame_len = build_color_frame(frame, sizeof(frame), count1, count2, rgb1, have_rgb2, rgb2);
        if (frame_len < 0) { fprintf(stderr, "Could not build frame.\n"); stc_close_peripheral(&dev); stc_close(&dev); return 6; }
        if (verbose) print_frame_summary(frame, (size_t)frame_len, (int)count1 + (int)count2);
        if (stc_write(&dev, frame, (DWORD)frame_len) != 0) {
            stc_close_peripheral(&dev); stc_close(&dev); return 4;
        }
        if (stc_close_peripheral(&dev) != 0) { stc_close(&dev); return 4; }
        stc_close(&dev);
        printf("Sent %d bytes for %u LEDs.\n", frame_len, (unsigned)count1 + (unsigned)count2);
        return 0;
    }

    frame_len = build_color_frame(frame, sizeof(frame), count1, count2, rgb1, have_rgb2, rgb2);
    if (frame_len < 0) { fprintf(stderr, "Could not build frame.\n"); return 6; }
    print_frame_summary(frame, (size_t)frame_len, (int)count1 + (int)count2);
    printf("Dry run: no device I/O performed.\n");
    return 0;
}
