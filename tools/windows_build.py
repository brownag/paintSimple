"""Cross-builds paintSimple.exe for Windows from Linux, or tests it under Wine.

    python3 tools/windows_build.py          the release executable, checked to
        import only Windows' own DLLs and to hold no local path
    python3 tools/windows_build.py --test   the unit tests of paint-core and
        the program, run under Wine

Needs g++-mingw-w64-x86-64, cmake, the Rust target x86_64-pc-windows-gnu and,
for --test, wine. Everything goes into target/windows, Wine's prefix
included, so ~/.wine is never touched.
"""
import json
import os
import pathlib
import platform
import re
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True  # No tools/__pycache__ in the tree.
import release  # noqa: E402  tools/release.py: the folders to map away and the path check.

REPO = release.REPO
TRIPLE = "x86_64-pc-windows-gnu"
TARGET = REPO / "target" / "windows"
EXE = TARGET / TRIPLE / "release" / "paintSimple.exe"
# All part of Windows. A new one fails the build until someone has looked at
# it and added it here; libgcc, libstdc++ or libwinpthread must never be.
DLLS = {
    "advapi32.dll", "api-ms-win-core-synch-l1-2-0.dll", "bcryptprimitives.dll", "gdi32.dll", "imm32.dll",
    "kernel32.dll", "msvcrt.dll", "ntdll.dll", "ole32.dll", "setupapi.dll", "shell32.dll", "user32.dll",
    "version.dll", "winmm.dll",
}
# Asks for Arial, which Wine does not have.
KNOWN_FAILURE = "codec::svg::tests::text_patterns_masks_and_filters_render"
# The tests that use the real file system, counted in the report. Those named
# True are compiled differently on Windows and have no other run here.
GROUPS = {"files::": False, "recovery::": True, "settings::": False, "paths::": True}


def run(cmd, **kw):
    done = subprocess.run(cmd, cwd=REPO, **kw)
    if done.returncode:
        sys.exit(done.returncode)
    return done


def cargo(*args, env=None, **kw):
    """Runs cargo for Windows. The program's own build output is removed
    first: a build script's result cached from another source tree can pass
    for fresh. SDL's is kept."""
    profile = ["--release"] if "--release" in args else []
    for target in ([], ["--target", TRIPLE]):
        run(["cargo", "clean", "-q", "-p", "paintsimple", "--target-dir", TARGET, *profile, *target])
    return run(["cargo", *args, "--target", TRIPLE, "--target-dir", TARGET], env=env, **kw)


def build():
    sysroot = run(["rustc", "--print", "sysroot"], capture_output=True, text=True).stdout.strip()
    # When several prefixes match, the last one given wins.
    remaps = [(release.HOME, "~"), (sysroot, "rust"), (release.CARGO / "registry" / "src", "crates"), (REPO, ".")]
    rustflags = ", ".join(f"'--remap-path-prefix={a}={b}'" for a, b in remaps)
    env = {k: v for k, v in os.environ.items() if k not in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS")}
    # SDL's C sources, should they ever use __FILE__. These variables are split
    # at spaces, so a folder with one in its name would stop the C compiler.
    cflags = " ".join(f"-ffile-prefix-map={a}={b}" for a, b in remaps)
    env["CFLAGS_x86_64_pc_windows_gnu"] = env["CXXFLAGS_x86_64_pc_windows_gnu"] = cflags
    cargo("build", "--release", "-p", "paintsimple", "--config", f"target.{TRIPLE}.rustflags=[{rustflags}]", env=env)


def check(exe):
    headers = run(["x86_64-w64-mingw32-objdump", "-p", exe], capture_output=True, text=True).stdout
    dlls = re.findall(r"DLL Name: (\S+)", headers)
    foreign = [d for d in dlls if d.lower() not in DLLS]
    if foreign or not dlls:
        sys.exit(f"windows_build: {exe} imports {', '.join(foreign) or 'nothing that objdump shows'}")
    data = exe.read_bytes()
    for folder in (b".cargo/registry", b".rustup/toolchains"):
        if folder in data:
            sys.exit(f"windows_build: {exe} holds a path with {folder.decode()}")
    os.environ["COMPUTERNAME"] = platform.node()
    release.check(exe)


def judge(name, status, output):
    """What is wrong with one test binary's run, and the tests it passed."""
    tests = re.findall(r"^test (\S+)(?: - should panic)? \.\.\. (ok|FAILED)\r?$", output, re.M)
    passed = [t for t, result in tests if result == "ok"]
    failed = [t for t, result in tests if result == "FAILED"]
    wrong = [f"{name}: {t} failed" for t in failed if t != KNOWN_FAILURE]
    total = re.search(r"^test result: \w+\. (\d+) passed; (\d+) failed", output, re.M)
    if not total:
        wrong.append(f"{name}: no test result, exit status {status}")
    elif (int(total[1]), int(total[2])) != (len(passed), len(failed)):
        wrong.append(f"{name}: {total[0]}, but {len(passed)} and {len(failed)} were read")
    elif status and not failed:
        wrong.append(f"{name}: exit status {status} with no failed test")
    if KNOWN_FAILURE in failed:
        print(f"windows_build: known failure, Wine has no Arial: {KNOWN_FAILURE}")
    return wrong, passed


def wine_env(runtime):
    """An environment in which Wine reaches no desktop and no file of the
    user's: a prefix and a home of its own, and no display or D-Bus."""
    home = TARGET / "home"
    home.mkdir(parents=True, exist_ok=True)
    env = {k: v for k, v in os.environ.items() if k not in ("DISPLAY", "WAYLAND_DISPLAY") and not k.startswith("XDG_")}
    env.update(
        HOME=str(home),
        XDG_RUNTIME_DIR=runtime,
        DBUS_SESSION_BUS_ADDRESS="disabled:",
        WINEPREFIX=str(TARGET / "wineprefix"),
        WINEDEBUG="-all",
        # No installers of Mono or Gecko, and no entries in the desktop's menus.
        WINEDLLOVERRIDES="mscoree,mshtml,winemenubuilder.exe=d",
    )
    return env


def test():
    built = cargo("test", "--no-run", "--message-format=json-render-diagnostics", "-p", "paint-core", "-p",
                  "paintsimple", stdout=subprocess.PIPE, text=True)
    binaries = [m for m in map(json.loads, built.stdout.splitlines())
                if m["reason"] == "compiler-artifact" and m["profile"]["test"] and m["executable"]]
    logs = TARGET / "test-logs"
    logs.mkdir(exist_ok=True)
    wrong, passed = [], []
    with tempfile.TemporaryDirectory() as runtime:
        env = wine_env(runtime)
        run(["wineboot", "-i"], env=env, capture_output=True)
        running = []
        try:
            for m in binaries:
                exe = pathlib.Path(m["executable"])
                log = logs / f"{exe.stem}.log"
                with open(log, "w") as out, open(log.with_suffix(".err"), "w") as err:
                    crate = pathlib.Path(m["manifest_path"]).parent
                    running.append((exe.stem, log, subprocess.Popen(["wine", exe], cwd=crate, env=env,
                                                                    stdin=subprocess.DEVNULL, stdout=out, stderr=err)))
            for name, log, process in running:
                try:
                    status = process.wait(timeout=600)
                except subprocess.TimeoutExpired:
                    process.kill()
                    status = "none, stopped after ten minutes"
                output = log.read_text(errors="replace")
                bad, good = judge(name, status, output)
                if bad:
                    print(output[output.find("\nfailures:"):] if "\nfailures:" in output else output[-3000:])
                wrong += bad
                passed += good
        finally:
            subprocess.run(["wineserver", "-k"], env=env)
    for group, needed in GROUPS.items():
        count = sum(t.startswith(group) for t in passed)
        print(f"windows_build: {group} {count} passed")
        if needed and not count:
            wrong.append(f"no {group} test ran")
    if wrong or not binaries:
        sys.exit("\n".join(["windows_build: failed", *wrong]))
    print(f"windows_build: {len(passed)} tests passed in {len(binaries)} binaries, logs in {logs}")


if __name__ == "__main__":
    if sys.argv[1:] == ["--test"]:
        test()
    elif not sys.argv[1:]:
        build()
        check(EXE)
        print(EXE)
    else:
        sys.exit(__doc__)
