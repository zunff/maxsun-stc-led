"""Small x64 PE function/xref helper for the Maxsun STC HAL DLL.

Usage:
  python analyze_hal.py summary
  python analyze_hal.py func <function_rva_hex>
  python analyze_hal.py ref <string substring>
  python analyze_hal.py callers <function_rva_hex>
"""
from __future__ import annotations

import json
import re
import struct
import sys
from collections import defaultdict
from pathlib import Path

import pefile
from capstone import Cs, CS_ARCH_X86, CS_MODE_64
from capstone.x86 import X86_OP_IMM, X86_OP_MEM, X86_REG_RIP

ROOT = Path(__file__).resolve().parent
DEFAULT_DLL = ROOT.parent / "extracted" / "stc-hal-admin-x64" / "MaxSun" / "LightControlModule" / "Aac_StcMcuMBLight" / "AacHal_x64.dll"
CACHE = ROOT / "hal_analysis.json"


def build(dll: Path):
    pe = pefile.PE(str(dll), fast_load=False)
    base = pe.OPTIONAL_HEADER.ImageBase
    md = Cs(CS_ARCH_X86, CS_MODE_64)
    md.detail = True

    # ASCII and UTF-16LE strings in non-executable data sections.
    strings = {}
    for sec in pe.sections:
        name = sec.Name.rstrip(b"\0").decode(errors="replace")
        if name.lower() in (".text", ".fptable"):
            continue
        data = sec.get_data()
        for enc, pat in (("ascii", rb"[ -~]{4,}"), ("utf16", rb"(?:[ -~]\x00){4,}")):
            for m in re.finditer(pat, data):
                text = m.group().decode("utf-16le" if enc == "utf16" else "ascii")
                strings[base + sec.VirtualAddress + m.start()] = text

    # Imports -> absolute IAT slot addresses.
    iat = {}
    for entry in getattr(pe, "DIRECTORY_ENTRY_IMPORT", []):
        dllname = entry.dll.decode(errors="replace")
        for imp in entry.imports:
            name = imp.name.decode(errors="replace") if imp.name else f"ordinal_{imp.ordinal}"
            iat[imp.address] = f"{dllname}!{name}"

    # Function ranges from .pdata (RUNTIME_FUNCTION entries).
    funcs = []
    for sec in pe.sections:
        if sec.Name.rstrip(b"\0") == b".pdata":
            data = sec.get_data()
            for off in range(0, len(data) - 11, 12):
                begin, end, unwind = struct.unpack_from("<III", data, off)
                if begin and end > begin and end < pe.OPTIONAL_HEADER.SizeOfImage:
                    funcs.append((begin, end))
    funcs.sort()
    func_starts = {b: e for b, e in funcs}

    def find_func(rva):
        # Small linear search is fine for this 180KB image.
        lo, hi = 0, len(funcs) - 1
        while lo <= hi:
            mid = (lo + hi) // 2
            b, e = funcs[mid]
            if rva < b:
                hi = mid - 1
            elif rva >= e:
                lo = mid + 1
            else:
                return b, e
        return None

    code = next(s for s in pe.sections if s.Name.rstrip(b"\0") == b".text")
    code_rva = code.VirtualAddress
    code_va = base + code_rva
    code_bytes = code.get_data()
    insns = {}
    refs = defaultdict(list)
    calls = defaultdict(set)
    callers = defaultdict(set)

    for insn in md.disasm(code_bytes, code_va):
        rva = insn.address - base
        fe = find_func(rva)
        if not fe:
            continue
        fb = fe[0]
        ops = []
        for op in insn.operands:
            if op.type == X86_OP_MEM and op.mem.base == X86_REG_RIP:
                target = insn.address + insn.size + op.mem.disp
                if target in strings:
                    refs[fb].append((rva, "string", strings[target]))
                elif target in iat:
                    refs[fb].append((rva, "iat", iat[target]))
            elif op.type == X86_OP_IMM and insn.mnemonic in ("call", "jmp"):
                target = op.imm & ((1 << 64) - 1)
                trva = target - base
                if trva in func_starts:
                    calls[fb].add(trva)
                    callers[trva].add(fb)
        ops.append((rva, insn.mnemonic, insn.op_str))
        insns.setdefault(fb, []).append((rva, insn.mnemonic, insn.op_str, insn.bytes.hex()))

    out = {
        "dll": str(dll),
        "base": base,
        "functions": {f"{b:x}": {"end": f"{e:x}", "refs": refs.get(b, []), "calls": [f"{x:x}" for x in sorted(calls.get(b, []))], "callers": [f"{x:x}" for x in sorted(callers.get(b, []))], "insns": insns.get(b, [])} for b, e in funcs},
        "strings": {f"{k:x}": v for k, v in strings.items()},
    }
    CACHE.write_text(json.dumps(out), encoding="utf-8")
    return out


def main():
    has_dll = len(sys.argv) > 1 and sys.argv[1].endswith(".dll")
    dll = Path(sys.argv[1]) if has_dll else DEFAULT_DLL
    if not CACHE.exists() or dll != DEFAULT_DLL:
        data = build(dll)
    else:
        data = json.loads(CACHE.read_text(encoding="utf-8"))
    argv = sys.argv[2:] if has_dll else sys.argv[1:]
    cmd = argv[0] if argv else "summary"
    if cmd == "summary":
        for fb, f in data["functions"].items():
            interesting = [r for r in f["refs"] if r[1] == "string" and not r[2].startswith(".")]
            if interesting:
                print(f"FUNC {fb} end={f['end']} calls={len(f['calls'])} callers={f['callers']}")
                for rva, kind, val in interesting:
                    print(f"  {rva}: {val[:200]!r}")
    elif cmd == "func":
        fb = argv[1].lower().removeprefix("0x")
        f = data["functions"][fb]
        print(f"FUNC {fb}-{f['end']} callers={f['callers']} calls={f['calls']}")
        for rva, kind, val in f["refs"]:
            print(f"  REF {rva} {kind} {val!r}")
        for rva, mnem, ops, raw in f["insns"]:
            print(f"{rva:06x}: {mnem:8} {ops}")
    elif cmd == "ref":
        needle = argv[1].lower()
        for fb, f in data["functions"].items():
            for rva, kind, val in f["refs"]:
                if needle in val.lower():
                    print(f"{fb} ({rva}) {kind}: {val!r}")
    elif cmd == "callers":
        fb = argv[1].lower().removeprefix("0x")
        f = data["functions"].get(fb)
        if not f:
            print("unknown function")
            return
        print(f"{fb} callers: {f['callers']}")
        for c in f["callers"]:
            cf = data["functions"][c]
            print(f"--- caller {c} refs:")
            for rva, kind, val in cf["refs"]:
                print(f"  {rva} {kind} {val!r}")
    else:
        print(__doc__)


if __name__ == "__main__":
    main()
