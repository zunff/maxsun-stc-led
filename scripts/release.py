#!/usr/bin/env python3
"""stc-led 的唯一打包/发版入口（参考 communicator 的 scripts/release.py）。

    python scripts/release.py build
        跑 cargo test -> cargo build --release 一次 -> 原子替换 bin/ 桌面副本
        -> 生成 dist/stc-led-v<版本>-win-x64/ 与同名 zip。
        只改本地产物，不提交、不推送、不碰 GitHub。

    python scripts/release.py release 0.3.5 --notes docs/releases/v0.3.5.md
        更新版本号 -> 测试与构建 -> 刷新 bin 桌面副本与 dist 归档
        -> 提交、打 tag、推送 -> 发布 GitHub Release（只上传同一批 zip）。

只依赖 Python 3.10+ 标准库，以及 cargo / git / gh（gh 仅发布时需要）。
本机 cargo 不在默认 PATH 时脚本会自动把 %USERPROFILE%\\.cargo\\bin 补上。
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import zipfile
from pathlib import Path


def _use_utf8_stdio() -> None:
    """Windows 非交互管道默认可能是 cp1252；日志含中文时会 UnicodeEncodeError。"""
    for stream in (sys.stdout, sys.stderr):
        reconfigure = getattr(stream, "reconfigure", None)
        if reconfigure is not None:
            try:
                reconfigure(encoding="utf-8", errors="replace")
            except (AttributeError, ValueError, OSError):
                pass


_use_utf8_stdio()

ROOT = Path(__file__).resolve().parent.parent
RUST_DIR = ROOT / "rust"
DIST = ROOT / "dist"
BIN = ROOT / "bin"
TARGET = RUST_DIR / "target" / "release"
CARGO_TOML = RUST_DIR / "Cargo.toml"
CARGO_LOCK = RUST_DIR / "Cargo.lock"
README = ROOT / "README.md"
RUST_README = RUST_DIR / "README.md"
PACKAGE_README_TEMPLATE = ROOT / "packaging" / "windows" / "README.md"
GUI_README_PNG = ROOT / "docs" / "gui.png"
CLI_README_PNG = RUST_DIR / "assets" / "stc-led.png"

GUI_EXE = "stc-led-gui.exe"
CLI_EXE = "stc-led.exe"
GUI_NAME = "stc-led-gui"
CLI_NAME = "stc-led"

VERSION_RE = re.compile(r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$")
ZIP_RE = "stc-led-v{version}-win-x64.zip"
STAGE_RE = "stc-led-v{version}-win-x64"


class ReleaseError(RuntimeError):
    pass


def info(message: str) -> None:
    print(f"==> {message}", flush=True)


def warn(message: str) -> None:
    print(f"warning: {message}", file=sys.stderr, flush=True)


def short_error(error: object, limit: int = 500) -> str:
    text = " ".join(str(error).split())
    return text if len(text) <= limit else text[: limit - 3] + "..."


def run_cmd(
    cmd: list[str],
    *,
    cwd: Path = ROOT,
    env: dict[str, str] | None = None,
    capture: bool = False,
    check: bool = True,
    show: bool = True,
) -> subprocess.CompletedProcess[str]:
    if show:
        info("$ " + " ".join(str(part) for part in cmd))
    if capture:
        result = subprocess.run(
            cmd,
            cwd=cwd,
            env=env,
            text=True,
            encoding="utf-8",
            errors="replace",
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
    else:
        result = subprocess.run(cmd, cwd=cwd, env=env)
    if check and result.returncode != 0:
        if capture:
            detail = (result.stderr or result.stdout or "").strip()
            raise ReleaseError(
                f"命令失败（exit {result.returncode}）：{' '.join(str(p) for p in cmd)}"
                + (f"\n{detail}" if detail else "")
            )
        raise ReleaseError(
            f"命令失败（exit {result.returncode}）：{' '.join(str(p) for p in cmd)}"
        )
    return result


def git(*args: str, check: bool = True) -> subprocess.CompletedProcess[str]:
    return run_cmd(["git", *args], capture=True, check=check, show=False)


def retry_network(label: str, action, *, attempts: int = 4, base_delay: float = 2.0):
    last: Exception | None = None
    for attempt in range(1, attempts + 1):
        try:
            return action()
        except ReleaseError as error:
            last = error
            if attempt == attempts:
                break
            delay = base_delay * attempt
            warn(
                f"{label} 失败（{short_error(error, 220)}），"
                f"{delay:.0f}s 后重试（{attempt}/{attempts - 1}）"
            )
            time.sleep(delay)
    assert last is not None
    raise ReleaseError(f"{label} 重试 {attempts} 次后仍失败：{short_error(last)}")


def run_network(cmd: list[str], *, attempts: int = 4, show: bool = True):
    if show:
        info("$ " + " ".join(cmd))

    def attempt():
        result = run_cmd(cmd, capture=True, check=False, show=False)
        if result.returncode == 0:
            return result
        detail = (result.stderr or result.stdout or "").strip()
        raise ReleaseError(detail or f"exit {result.returncode}")

    return retry_network(" ".join(cmd[:3]), attempt, attempts=attempts)


def gh_capture(args: list[str], *, allow_not_found: bool = False, attempts: int = 4):
    cmd = ["gh", *args]
    info("$ " + " ".join(cmd))

    def attempt():
        result = run_cmd(cmd, capture=True, check=False, show=False)
        if result.returncode == 0:
            return result
        detail = (result.stderr or result.stdout or "").strip()
        lowered = detail.lower()
        if allow_not_found and ("not found" in lowered or "http 404" in lowered):
            return None
        raise ReleaseError(detail or f"exit {result.returncode}")

    return retry_network("gh " + args[0], attempt, attempts=attempts)


def ensure_cargo_on_path() -> None:
    """本机 cargo 装在 %USERPROFILE%\\.cargo\\bin，默认不在 PATH 里。"""
    if shutil.which("cargo") is not None:
        return
    candidate = Path.home() / ".cargo" / "bin"
    exe = candidate / ("cargo.exe" if os.name == "nt" else "cargo")
    if exe.is_file():
        os.environ["PATH"] = str(candidate) + os.pathsep + os.environ.get("PATH", "")
        info(f"已将 {candidate} 加入 PATH")


def require_tool(name: str) -> None:
    if name == "cargo":
        ensure_cargo_on_path()
    if shutil.which(name) is None:
        if name == "cargo":
            raise ReleaseError(
                "找不到 `cargo`；本机它在 %USERPROFILE%\\.cargo\\bin，"
                "可先执行 $env:Path=\"$env:USERPROFILE\\.cargo\\bin;$env:Path\"。"
            )
        raise ReleaseError(f"找不到 `{name}`，请先安装并确保它在 PATH 中。")


# ---------------------------------------------------------------------------
# 版本号与版本化文件
# ---------------------------------------------------------------------------


def parse_version(version: str) -> tuple[int, int, int]:
    match = VERSION_RE.match(version)
    if not match:
        raise ReleaseError(f"版本号必须是 X.Y.Z（例如 0.3.5），收到：{version!r}")
    return int(match.group(1)), int(match.group(2)), int(match.group(3))


def read_text_exact(path: Path) -> str:
    return path.read_bytes().decode("utf-8")


def write_text_exact(path: Path, text: str) -> None:
    path.write_bytes(text.encode("utf-8"))


def read_package_version() -> str:
    text = read_text_exact(CARGO_TOML)
    match = re.search(r"(?ms)^\[package\]\s*$(.*?)(?=^\[|\Z)", text)
    if not match:
        raise ReleaseError("rust/Cargo.toml 里找不到 [package]。")
    version = re.search(r'(?m)^version\s*=\s*"([^"]+)"', match.group(1))
    if not version:
        raise ReleaseError("rust/Cargo.toml 的 [package] 里找不到 version。")
    return version.group(1)


def _sub_once(pattern: str, repl, text: str, what: str) -> str:
    updated, count = re.subn(pattern, repl, text)
    if count == 0:
        raise ReleaseError(f"更新版本号失败：在 {what} 中找不到预期的版本字段。")
    return updated


def bump_version_files(old: str, new: str) -> list[Path]:
    """把 old 改成 new；任何一步失败都会恢复原文。返回实际改动的文件。"""
    originals: dict[Path, str] = {}
    updated: dict[Path, str] = {}
    try:
        # rust/Cargo.toml：只改 [package] 里的 version。
        text = read_text_exact(CARGO_TOML)
        originals[CARGO_TOML] = text
        pattern = re.compile(r"(?ms)^\[package\]\s*$(.*?)(?=^\[|\Z)")
        match = pattern.search(text)
        if not match:
            raise ReleaseError("rust/Cargo.toml 里找不到 [package]。")
        section = _sub_once(
            r'(?m)^version\s*=\s*"[^"]+"',
            f'version = "{new}"',
            match.group(1),
            "rust/Cargo.toml",
        )
        updated[CARGO_TOML] = text[: match.start(1)] + section + text[match.end(1) :]

        # rust/Cargo.lock：stc-led 这个包的 version。
        text = read_text_exact(CARGO_LOCK)
        originals[CARGO_LOCK] = text
        pattern = re.compile(
            r'(\[\[package\]\]\r?\nname = "stc-led"\r?\nversion = ")[^"]+(")'
        )
        lock_text, count = pattern.subn(lambda m: m.group(1) + new + m.group(2), text)
        if count != 1:
            raise ReleaseError(
                f"Cargo.lock 里预期有 1 个 stc-led 包，实际匹配到 {count} 个。"
            )
        updated[CARGO_LOCK] = lock_text

        # README.md：只改“主程序版本”那一处标记；历史叙述里的旧版本号保持原样。
        text = read_text_exact(README)
        originals[README] = text
        old_marker = f"Rust 主程序已到 **v{old}**"
        if old_marker not in text:
            raise ReleaseError(f"README.md 里找不到「{old_marker}」。")
        updated[README] = text.replace(old_marker, f"Rust 主程序已到 **v{new}**")

        # rust/README.md：标题里的版本。
        text = read_text_exact(RUST_README)
        originals[RUST_README] = text
        old_header = f"# stc-led (Rust, v{old})"
        if old_header not in text:
            raise ReleaseError(f"rust/README.md 里找不到「{old_header}」。")
        updated[RUST_README] = text.replace(old_header, f"# stc-led (Rust, v{new})", 1)

        changed: list[Path] = []
        for path in (CARGO_TOML, CARGO_LOCK, README, RUST_README):
            if updated[path] != originals[path]:
                write_text_exact(path, updated[path])
                changed.append(path)
        return changed
    except Exception:
        for path, original in originals.items():
            try:
                write_text_exact(path, original)
            except OSError:
                pass
        raise


def restore_from_git(paths: list[Path]) -> None:
    relative = [str(path.relative_to(ROOT)).replace("\\", "/") for path in paths]
    if relative:
        git("checkout", "--", *relative, check=False)


# ---------------------------------------------------------------------------
# 构建、桌面副本与打包
# ---------------------------------------------------------------------------


def ensure_not_locked(path: Path, what: str) -> None:
    """Windows 上正在运行的 exe 不能被覆盖；在构建前就给出明确提示。"""
    if os.name != "nt" or not path.exists():
        return
    try:
        with open(path, "r+b"):
            pass
    except PermissionError as error:
        raise ReleaseError(
            f"{path} 正在被占用（很可能 {what} 还开着）。"
            "关闭窗口只是隐藏到托盘，请在托盘右键选择「退出」，再重新运行。"
        ) from error
    except OSError as error:
        if getattr(error, "winerror", None) == 32:
            raise ReleaseError(
                f"{path} 正在被占用（很可能 {what} 还开着）。"
                "关闭窗口只是隐藏到托盘，请在托盘右键选择「退出」，再重新运行。"
            ) from error
        raise ReleaseError(f"无法检查 {path} 是否可写：{error}") from error


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def human_size(size: int) -> str:
    return f"{size:,} B ({size / (1024 * 1024):.2f} MiB)"


def copy_atomic(source: Path, destination: Path) -> None:
    if source.resolve() == destination.resolve():
        return
    destination.parent.mkdir(parents=True, exist_ok=True)
    temporary = destination.with_name(destination.name + ".new")
    try:
        shutil.copy2(source, temporary)
        os.replace(temporary, destination)
    except PermissionError as error:
        raise ReleaseError(
            f"无法写入 {destination}：文件可能正在被 stc-led 占用。"
            "请在托盘右键选择「退出」后重新运行。"
        ) from error
    finally:
        if temporary.exists():
            temporary.unlink()


def run_tests(skip_tests: bool) -> None:
    if skip_tests:
        warn("已按 --skip-tests 跳过测试。")
        return
    info("运行测试（rust/ 下 cargo test）")
    run_cmd(["cargo", "test"], cwd=RUST_DIR)


def build_release_binary() -> None:
    info("release 构建（只构建这一次）")
    run_cmd(["cargo", "build", "--release"], cwd=RUST_DIR)
    for name in (GUI_EXE, CLI_EXE):
        if not (TARGET / name).is_file():
            raise ReleaseError(
                f"构建结束但找不到产物：{TARGET / name}。"
                "请确认 rust/Cargo.toml 的 [[bin]] 里有 stc-led-gui 与 stc-led。"
            )


def render_package_readme(version: str) -> str:
    template = read_text_exact(PACKAGE_README_TEMPLATE)
    return template.replace("{{VERSION}}", version)


def package_windows(dist_dir: Path, version: str) -> list[Path]:
    """把同一批 bin 副本放进版本文件夹并打成 zip（zip 内顶层是版本文件夹）。"""
    dist_dir.mkdir(parents=True, exist_ok=True)
    folder_name = STAGE_RE.format(version=version)
    staging = dist_dir / (folder_name + ".new")
    if staging.exists():
        shutil.rmtree(staging)
    staging.mkdir(parents=True)

    try:
        shutil.copy2(BIN / GUI_EXE, staging / GUI_EXE)
        shutil.copy2(BIN / CLI_EXE, staging / CLI_EXE)
        shutil.copy2(GUI_README_PNG, staging / "gui.png")
        shutil.copy2(CLI_README_PNG, staging / "stc-led.png")
        write_text_exact(staging / "README.md", render_package_readme(version))
        write_text_exact(
            staging / "SHA256SUMS.txt",
            "".join(
                f"{sha256_file(staging / name)}  {name}\n"
                for name in (CLI_EXE, GUI_EXE)
            ),
        )

        folder = dist_dir / folder_name
        if folder.exists():
            shutil.rmtree(folder)
        os.replace(staging, folder)
    except Exception:
        if staging.exists():
            shutil.rmtree(staging, ignore_errors=True)
        raise

    archive = dist_dir / ZIP_RE.format(version=version)
    temporary = archive.with_name(archive.name + ".tmp")
    try:
        with zipfile.ZipFile(
            temporary, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6
        ) as bundle:
            for path in sorted(folder.iterdir(), key=lambda p: p.name):
                if path.is_file():
                    bundle.write(path, arcname=f"{folder_name}/{path.name}")
        os.replace(temporary, archive)
    finally:
        if temporary.exists():
            temporary.unlink()

    info(f"桌面副本已更新：{BIN / GUI_EXE} 与 {BIN / CLI_EXE}")
    info(f"版本文件夹：{folder}")
    info(f"Windows 发布包：{archive}（{human_size(archive.stat().st_size)}）")
    return [BIN / GUI_EXE, BIN / CLI_EXE, archive]


def build_and_stage(version: str, dist_dir: Path, skip_tests: bool) -> list[Path]:
    # 桌面快捷方式指向 bin/stc-led-gui.exe：被占用时就别启动一次注定失败的构建。
    ensure_not_locked(BIN / GUI_EXE, "bin/stc-led-gui.exe（桌面快捷方式指向它）")
    ensure_not_locked(BIN / CLI_EXE, "bin/stc-led.exe")
    ensure_not_locked(TARGET / GUI_EXE, "rust/target/release/stc-led-gui.exe")
    ensure_not_locked(TARGET / CLI_EXE, "rust/target/release/stc-led.exe")
    run_tests(skip_tests)
    build_release_binary()
    # 原子刷新桌面副本：先写 .new 再 os.replace；失败前不会留下半个 exe。
    copy_atomic(TARGET / GUI_EXE, BIN / GUI_EXE)
    copy_atomic(TARGET / CLI_EXE, BIN / CLI_EXE)
    return package_windows(dist_dir, version)


def cmd_build(args: argparse.Namespace) -> int:
    require_tool("cargo")
    if sys.platform != "win32":
        raise ReleaseError("stc-led 目前只支持 Windows x64 打包。")
    version = read_package_version()
    parse_version(version)
    dist_dir = Path(args.dist_dir).expanduser().resolve() if args.dist_dir else DIST
    assets = build_and_stage(version, dist_dir, args.skip_tests)
    info(f"构建完成：{version}")
    for asset in assets:
        info(f"  {asset}  sha256={sha256_file(asset)}")
    return 0


# ---------------------------------------------------------------------------
# GitHub Release
# ---------------------------------------------------------------------------


def release_view(tag: str) -> dict | None:
    result = gh_capture(
        ["release", "view", tag, "--json", "isDraft,assets,url"],
        allow_not_found=True,
    )
    if result is None:
        return None
    try:
        return json.loads(result.stdout)
    except json.JSONDecodeError as error:
        raise ReleaseError(f"无法解析 gh release view 输出：{error}") from error


def render_release_notes(notes: str, assets: list[Path]) -> str:
    lines = [notes.strip(), "", "## 下载与校验（scripts/release.py 自动生成）", ""]
    for asset in assets:
        name = asset.name
        if name.endswith("-win-x64.zip"):
            description = "Windows x64（stc-led-gui.exe + stc-led.exe + README + 截图）"
        else:
            description = "附加产物"
        size = asset.stat().st_size
        lines.append(
            f"- `{name}` — {description}，{size:,} B（{size / (1024 * 1024):.2f} MiB），"
            f"SHA-256：`{sha256_file(asset)}`"
        )
    lines.append("")
    return "\n".join(lines)


def _must_succeed(cmd: list[str]) -> None:
    result = run_cmd(cmd, capture=True, check=False, show=False)
    if result.returncode != 0:
        detail = (result.stderr or result.stdout or "").strip()
        raise ReleaseError(detail or f"exit {result.returncode}")


def publish_release(tag: str, title: str, notes: str, assets: list[Path]) -> str:
    notes_handle = tempfile.NamedTemporaryFile(
        "w", encoding="utf-8", newline="\n", suffix=".md", delete=False
    )
    notes_path = Path(notes_handle.name)
    try:
        notes_handle.write(notes)
        notes_handle.close()

        existing = release_view(tag)
        if existing is None:
            info(f"创建草稿 Release {tag}")
        else:
            info(f"更新已有 Release {tag}（草稿={existing.get('isDraft')}）")

        def ensure_draft() -> None:
            if release_view(tag) is not None:
                return
            created = run_cmd(
                [
                    "gh",
                    "release",
                    "create",
                    tag,
                    "--draft",
                    "--verify-tag",
                    "--title",
                    title,
                    "--notes-file",
                    str(notes_path),
                ],
                capture=True,
                check=False,
                show=False,
            )
            if created.returncode != 0 and release_view(tag) is None:
                detail = (created.stderr or created.stdout or "").strip()
                raise ReleaseError(detail or f"gh release create exit {created.returncode}")

        retry_network("创建 GitHub Release 草稿", ensure_draft, attempts=5)
        info("$ gh release edit " + tag + " --title --notes-file")
        retry_network(
            "更新 Release 标题与说明",
            lambda: _must_succeed(
                [
                    "gh",
                    "release",
                    "edit",
                    tag,
                    "--title",
                    title,
                    "--notes-file",
                    str(notes_path),
                ]
            ),
            attempts=5,
        )
        for asset in assets:
            info(f"上传 {asset.name}（{human_size(asset.stat().st_size)}）")
            retry_network(
                f"上传 {asset.name}",
                lambda asset=asset: _must_succeed(
                    ["gh", "release", "upload", tag, str(asset), "--clobber"]
                ),
                attempts=5,
                base_delay=3.0,
            )
        retry_network(
            "发布 Release",
            lambda: _must_succeed(
                ["gh", "release", "edit", tag, "--draft=false", "--latest"]
            ),
            attempts=5,
        )
        final = release_view(tag)
        if final is None:
            raise ReleaseError(f"发布后找不到 Release {tag}")
        if final.get("isDraft"):
            raise ReleaseError(f"Release {tag} 仍处于草稿状态。")
        uploaded = {a.get("name"): a.get("state") for a in final.get("assets", [])}
        for asset in assets:
            state = uploaded.get(asset.name)
            if state not in ("uploaded", "starter"):
                raise ReleaseError(f"Release 资产 {asset.name} 状态异常：{state!r}")
        url = str(final.get("url") or "")
        info(f"GitHub Release 已发布：{url}")
        return url
    finally:
        try:
            notes_path.unlink()
        except OSError:
            pass


# ---------------------------------------------------------------------------
# 完整发布流程
# ---------------------------------------------------------------------------


def check_git_prerequisites(version: str, resuming: bool) -> str:
    branch = git("rev-parse", "--abbrev-ref", "HEAD").stdout.strip()
    if branch != "main":
        raise ReleaseError(f"发布必须在 main 分支进行，当前在 {branch!r}。")
    dirty = git("status", "--porcelain").stdout.strip()
    if dirty:
        raise ReleaseError(
            "工作区不干净。请先提交或清理以下改动，再运行发布：\n" + dirty
        )
    run_network(["gh", "auth", "status"])
    run_network(["git", "fetch", "origin", "main"])
    ancestor = run_cmd(
        ["git", "merge-base", "--is-ancestor", "origin/main", "HEAD"],
        capture=True,
        check=False,
        show=False,
    )
    if ancestor.returncode != 0:
        raise ReleaseError("本地 main 落后于 origin/main，请先同步（pull/rebase）再发布。")

    head = git("rev-parse", "HEAD").stdout.strip()
    tag = f"v{version}"
    local = git("rev-parse", "-q", "--verify", f"refs/tags/{tag}", check=False)
    if local.returncode == 0:
        if not resuming:
            raise ReleaseError(f"本地已存在 tag {tag}，但当前版本是 {read_package_version()}。")
        tagged = git("rev-list", "-n", "1", tag).stdout.strip()
        if tagged != head:
            raise ReleaseError(f"本地 tag {tag} 指向 {tagged[:12]}，不是当前 HEAD {head[:12]}。")

    remote = run_network(
        ["git", "ls-remote", "--tags", "origin", f"refs/tags/{tag}", f"refs/tags/{tag}^{{}}"]
    )
    remote_lines = [line.split() for line in remote.stdout.splitlines() if line.strip()]
    if remote_lines:
        remote_commit = remote_lines[-1][0]
        if remote_commit != head:
            raise ReleaseError(
                f"远端 tag {tag} 已存在并指向 {remote_commit[:12]}，不能重发到 {head[:12]}。"
            )
        if not resuming:
            raise ReleaseError(f"远端 tag {tag} 已存在。")

    existing = release_view(tag)
    if existing is not None and not resuming:
        raise ReleaseError(f"GitHub Release {tag} 已存在；只有续传同版本发布时才允许复用。")
    return head


def cmd_release(args: argparse.Namespace) -> int:
    version = args.version
    parse_version(version)
    for tool in ("cargo", "git", "gh"):
        require_tool(tool)
    if sys.platform != "win32":
        raise ReleaseError("stc-led 目前只支持 Windows x64 发布。")

    title = args.title or f"stc-led v{version}"
    notes_path = (
        Path(args.notes).expanduser().resolve()
        if args.notes
        else (ROOT / "docs" / "releases" / f"v{version}.md")
    )
    if not notes_path.is_file():
        raise ReleaseError(
            f"找不到发布说明：{notes_path}。请先写好并提交，或用 --notes 指定文件。"
        )
    notes = notes_path.read_text(encoding="utf-8-sig").strip()
    if not notes:
        raise ReleaseError(f"发布说明是空的：{notes_path}")

    current = read_package_version()
    old_tuple = parse_version(current)
    new_tuple = parse_version(version)
    if new_tuple < old_tuple:
        raise ReleaseError(f"不能从 {current} 降级发布到 {version}。")
    resuming = current == version

    info(f"目标版本 {version}（当前 rust/Cargo.toml 版本 {current}）")
    head = check_git_prerequisites(version, resuming)
    ensure_not_locked(DIST / STAGE_RE.format(version=version) / GUI_EXE, "dist 里的发布包")
    ensure_not_locked(BIN / GUI_EXE, "bin/stc-led-gui.exe（桌面快捷方式指向它）")

    bumped: list[Path] = []
    if not resuming:
        info(f"更新版本号 {current} -> {version}（Cargo.toml / Cargo.lock / README / rust/README）")
        bumped = bump_version_files(current, version)
    try:
        assets = build_and_stage(version, DIST, args.skip_tests)
    except Exception:
        if bumped:
            warn("构建或打包失败，恢复被脚本改写的版本文件。")
            restore_from_git(bumped)
        raise

    if bumped:
        # bin 里的桌面副本也被 build 原子替换了（它在 git 里是受跟踪文件），
        # 所以允许它和版本文件一起进入版本提交；其他任何改动都视为意外。
        allowed = {
            str(path.relative_to(ROOT)).replace("\\", "/"): path
            for path in [*bumped, BIN / GUI_EXE, BIN / CLI_EXE]
        }
        status_lines = [
            line for line in git("status", "--porcelain").stdout.splitlines() if line.strip()
        ]
        unexpected = [
            line for line in status_lines if line[3:].strip() not in allowed
        ]
        if unexpected:
            restore_from_git(bumped)
            raise ReleaseError(
                "打包过程改动了版本文件之外的内容，已恢复版本文件，请检查：\n"
                + "\n".join(unexpected)
            )
        changed = [line[3:].strip() for line in status_lines]
        if not changed:
            restore_from_git(bumped)
            raise ReleaseError("版本文件没有产生任何变化，已恢复。")
        git("add", "--", *changed)
        info(f"$ git commit -m 'chore(release): v{version}'")
        commit = run_cmd(
            ["git", "commit", "-m", f"chore(release): v{version}"],
            capture=True,
            check=False,
            show=False,
        )
        if commit.returncode != 0:
            detail = (commit.stderr or commit.stdout or "").strip()
            raise ReleaseError(f"版本提交失败：{detail}")
        info(f"已提交版本变更：chore(release): v{version}")
        head = git("rev-parse", "HEAD").stdout.strip()

    tag = f"v{version}"
    local_tag = git("rev-parse", "-q", "--verify", f"refs/tags/{tag}", check=False)
    if local_tag.returncode != 0:
        info(f"创建附注 tag {tag}")
        git("tag", "-a", tag, "-m", title)
    else:
        info(f"复用已有 tag {tag}")

    info("推送 main 与 tag 到 origin")
    run_network(["git", "push", "origin", "HEAD:main"])
    run_network(["git", "push", "origin", tag])

    # 同一批 dist 产物既留给桌面，也原样上传到 GitHub Release。
    zip_asset = next(path for path in assets if path.suffix == ".zip")
    unique_assets = [zip_asset]
    final_notes = render_release_notes(notes, unique_assets)
    url = publish_release(tag, title, final_notes, unique_assets)

    info("完成。产物只来自同一批构建：")
    info(f"  桌面快捷方式目标：{BIN / GUI_EXE}")
    for asset in unique_assets:
        info(f"  Release 资产：{asset.name}  {human_size(asset.stat().st_size)}  sha256={sha256_file(asset)}")
    info(f"  Release：{url}")
    return 0


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="release.py",
        description="stc-led 的唯一打包/发版入口：构建一次，同时服务桌面副本与 GitHub Release。",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=(
            "示例：\n"
            "  python scripts/release.py build\n"
            "  python scripts/release.py build --skip-tests\n"
            "  python scripts/release.py release 0.3.5 --title \"stc-led v0.3.5\" "
            "--notes docs/releases/v0.3.5.md\n"
        ),
    )
    sub = parser.add_subparsers(dest="command", required=True)

    build = sub.add_parser(
        "build",
        help="测试 + release 构建一次，刷新 bin 桌面副本并生成 dist 版本文件夹/zip（不碰 Git/GitHub）",
    )
    build.add_argument("--skip-tests", action="store_true", help="跳过测试（只在明确需要省时间时用）")
    build.add_argument(
        "--dist-dir",
        help="把版本文件夹和 zip 写到别的目录（CI/试跑用；bin 桌面副本仍会刷新；默认是仓库的 dist/）",
    )
    build.set_defaults(func=cmd_build)

    release = sub.add_parser(
        "release",
        help="完整发版：更新版本号 -> 测试与构建 -> 刷新 bin/dist -> 提交/tag/推送 -> GitHub Release",
    )
    release.add_argument("version", help="目标版本号 X.Y.Z（脚本自动写进所有版本文件）")
    release.add_argument("--title", help="Release 标题与附注 tag 的消息（默认 stc-led vX.Y.Z）")
    release.add_argument(
        "--notes",
        help="发布说明 Markdown 路径（默认 docs/releases/vX.Y.Z.md）；下载列表与 SHA-256 由脚本追加",
    )
    release.add_argument("--skip-tests", action="store_true", help="跳过测试（不建议）")
    release.set_defaults(func=cmd_release)
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    try:
        return int(args.func(args))
    except ReleaseError as error:
        print(f"error: {error}", file=sys.stderr, flush=True)
        return 1
    except KeyboardInterrupt:
        print("interrupted", file=sys.stderr)
        return 130


if __name__ == "__main__":
    raise SystemExit(main())
