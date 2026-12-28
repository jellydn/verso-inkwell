#!/usr/bin/env bash
# Names the functions, files and lines in a crash report from the Android app.
#
#   scripts/symbolicate-android.sh <report-dir> <symbols-dir>
#
# <report-dir> is one report as the reports server stores it. Next to each of
# these files that it has, the script writes a readable copy:
#   crash.txt     Kotlin    -> crash-symbolicated.txt      (R8's retrace)
#   panic.txt     Rust      -> panic-symbolicated.txt      (llvm-symbolizer)
#   tombstone.pb  C++, Rust -> tombstone-symbolicated.txt  (llvm-symbolizer)
#
# <symbols-dir> is searched for libverso_mobile.so with symbols and for R8's
# mapping.txt. A release or optimized build files both in
# mobile/androidApp/build/outputs/symbols/<build ID>/<build type>; the build ID
# is build_id in the report's meta.json, with a dash for its colon. A folder of
# many builds works too: files are chosen by the IDs inside them (the library's
# GNU build ID, R8's map ID), never by name. Without a match the frames stay as
# they are, and the script says so and ends with status 1.
#
# Needs python3, the Android NDK's LLVM tools and the SDK's retrace (from
# ANDROID_HOME, otherwise from PATH). The report is untrusted input: nothing in
# it names a file or becomes an option of a tool.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

usage() {
    sed -n '2,22p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
}

die() {
    echo "$0: $*" >&2
    exit 2
}

case "${1:-}" in
    -h | --help) usage; exit 0 ;;
esac
[ $# -eq 2 ] || { usage >&2; exit 2; }
REPORT="$(cd -- "$1" 2>/dev/null && pwd)" || die "no report folder at $1"
SYMBOLS="$(cd -- "$2" 2>/dev/null && pwd)" || die "no symbols folder at $2"

# VERSO_SYMBOL_TOOLS is for scripts/test-symbolicate-android.sh only: a folder
# with stand-ins for the tools.
SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
NDK="$(sed -n 's/^ANDROID_NDK_VERSION=//p' "$ROOT/mobile/toolchain.env")"
tool() {
    local path
    for path in "${VERSO_SYMBOL_TOOLS:-/nonexistent}/$1" \
        "$SDK/ndk/$NDK/toolchains/llvm/prebuilt/"*"/bin/$1" "$SDK/cmdline-tools/latest/bin/$1"; do
        [ ! -x "$path" ] || { printf '%s\n' "$path"; return; }
    done
    command -v "$1" || die "$1 not found (set ANDROID_HOME, with NDK $NDK and the command-line tools)"
}
READELF="$(tool llvm-readelf)"
SYMBOLIZER="$(tool llvm-symbolizer)"
RETRACE="$(tool retrace)"

exec python3 -I - "$REPORT" "$SYMBOLS" "$ROOT" "$READELF" "$SYMBOLIZER" "$RETRACE" <<'PY'
import json, os, re, stat, subprocess, sys, tempfile

REPORT, SYMBOLS, ROOT, READELF, SYMBOLIZER, RETRACE = sys.argv[1:]
LIBRARY = "libverso_mobile.so"
LIMIT = 1024 * 1024  # the server takes at most 512 KiB per file
HEX = re.compile(r"[0-9a-f]{8,128}")
PANIC_FRAME = re.compile(r"\s*#(\d{1,4}) pc ([0-9a-f]{1,16})  (.{1,200}?) \(BuildId: ([0-9a-z]{1,128})\)")
MAP_ID = re.compile(r"\(r8-map-id-([0-9a-f]{7,64})(?::\d+)?\)")
problems = []


def problem(text):
    if text not in problems:
        problems.append(text)


def run(*command, **options):
    try:
        return subprocess.run(command, capture_output=True, text=True, errors="replace", timeout=600, **options)
    except subprocess.TimeoutExpired:
        return subprocess.CompletedProcess(command, 1, "", "it took too long")


def read(name):
    """The report's file, or None. Never through a link."""
    try:
        fd = os.open(os.path.join(REPORT, name), os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    except FileNotFoundError:
        return None
    except OSError as error:
        problem(f"{name} can't be read: {error.strerror}")
        return None
    with os.fdopen(fd, "rb") as file:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            problem(f"{name} isn't a regular file")
            return None
        data = file.read(LIMIT + 1)
    if len(data) > LIMIT:
        problem(f"{name} is larger than any report's")
        return None
    return data


def clean(text):
    """Without what a terminal would act on."""
    return "".join(c if c in "\n\t" or c.isprintable() else "?" for c in text)


def write(name, notes, text):
    # Replaces a link of that name instead of following it.
    fd, path = tempfile.mkstemp(dir=REPORT, prefix=".symbolicated-")
    with os.fdopen(fd, "w", encoding="utf-8", errors="replace") as file:
        file.write(clean("".join(f"NOTE: {note}\n" for note in notes) + text.rstrip("\n") + "\n"))
    os.chmod(path, 0o644)
    os.replace(path, os.path.join(REPORT, name))
    print(os.path.join(REPORT, name))


def candidates(name):
    for folder, folders, files in os.walk(SYMBOLS):
        folders.sort()
        if name in files:
            yield os.path.join(folder, name)


_libraries = None


def libraries():
    """Path by build ID, for each library that has line tables."""
    global _libraries
    if _libraries is None:
        _libraries = {}
        for path in candidates(LIBRARY):
            out = run(READELF, "--notes", "--section-headers", path).stdout
            found = re.search(r"Build ID: ([0-9a-f]+)", out)
            if found and ".debug_line" in out:
                _libraries[found[1]] = path
    return _libraries


def short(path):
    # The last: crates/ and third_party/ of any checkout, as the C libraries' build cache is shared by worktrees.
    for known in (r"^/rustc/[0-9a-f]+/", r"^.*/\.?cargo/registry/src/[^/]+/", r"^.*/lib/rustlib/src/rust/",
                  "^" + re.escape(ROOT) + "/", r"^/.*?/(?=(?:crates|third_party)/)"):
        path = re.sub(known, "", path)
    return path


def ours(library, build):
    # Android names a library inside the package "base.apk!libverso_mobile.so". A login that is also
    # part of the name, such as "verso", is redacted from it, but the build ID still tells.
    return library.rsplit("!", 1)[-1].rsplit("/", 1)[-1] == LIBRARY or build in libraries()


def symbolize(frames, notes):
    """The lines for each (address, library, build ID): several where calls were inlined."""
    wanted = {}
    for pc, library, build in frames:
        if ours(library, build):
            wanted.setdefault(build, set()).add(pc)
    names = {}
    for build, pcs in wanted.items():
        path = libraries().get(build)
        if path is None:
            what = f"has the build ID {build}" if HEX.fullmatch(build) else "has no build ID in this report"
            have = ", ".join(sorted(libraries())) or "no library with symbols"
            notes.append(f"{LIBRARY} {what}, but the symbols folder has {have}. Its frames are left as addresses.")
            continue
        pcs = sorted(pcs)
        done = run(SYMBOLIZER, f"--obj={path}", "--output-style=JSON", "--inlines", "--demangle",
                   input="".join(f"0x{pc:x}\n" for pc in pcs))
        answers = [json.loads(line) for line in done.stdout.splitlines() if line.strip()]
        if done.returncode != 0 or len(answers) != len(pcs):
            notes.append(f"llvm-symbolizer failed on {path}: {done.stderr.strip()[:300]}")
            continue
        for pc, answer in zip(pcs, answers):
            lines = []
            for symbol in answer.get("Symbol", []):
                if symbol.get("FunctionName"):
                    place = f"{short(symbol['FileName'])}:{symbol.get('Line', 0)}" if symbol.get("FileName") else "??"
                    lines.append(f"{symbol['FunctionName']} at {place}")
            names[pc, build] = lines
    for note in notes:
        problem(note)
    return [names.get((pc, build), []) for pc, _, build in frames]


def frame_text(number, raw, lines):
    if not lines:
        return f"  #{number:02} {raw}\n"
    return "".join(f"  {f'#{number:02}' if i == 0 else '   '} {line}\n" for i, line in enumerate(lines))


def panic(data):
    text, notes = data.decode("utf-8", "replace"), []
    lines = text.splitlines()
    parsed = [PANIC_FRAME.fullmatch(line) for line in lines]
    frames = [(int(m[2], 16), m[3], m[4]) for m in parsed if m]
    if not any(ours(library, build) for _, library, build in frames):
        notes.append(f"panic.txt has no addresses in {LIBRARY}, so there is nothing to look up.")
    found = iter(symbolize(frames, notes))
    out = "".join(
        frame_text(int(m[1]), f"pc {m[2]}  {m[3]}", next(found)) if m else line + "\n"
        for line, m in zip(lines, parsed)
    )
    write("panic-symbolicated.txt", notes, out)


class Damaged(Exception):
    pass


def varint(data, at):
    value = 0
    for shift in range(0, 70, 7):
        if at >= len(data):
            raise Damaged
        value |= (data[at] & 127) << shift
        at += 1
        if data[at - 1] < 128:
            return value & (1 << 64) - 1, at
    raise Damaged


def fields(data):
    """A protobuf message as {field number: [values]}."""
    out, at = {}, 0
    while at < len(data):
        tag, at = varint(data, at)
        if tag & 7 == 0:
            value, at = varint(data, at)
        elif tag & 7 == 2:
            size, at = varint(data, at)
            if size > len(data) - at:
                raise Damaged
            value, at = data[at : at + size], at + size
        else:
            raise Damaged  # the app's filter keeps no other kind
        out.setdefault(tag >> 3, []).append(value)
    return out


def number(message, field):
    value = message.get(field, [0])[0]
    if not isinstance(value, int):
        raise Damaged
    return value


def string(message, field):
    value = message.get(field, [b""])[0]
    if not isinstance(value, bytes):
        raise Damaged
    return value.decode("utf-8", "replace")


def messages(message, field):
    values = message.get(field, [])
    if not all(isinstance(value, bytes) for value in values):
        raise Damaged
    return [fields(value) for value in values]


def tombstone(data):
    # The fields of AOSP's tombstone.proto that the app's filter keeps (crates/verso-mobile/src/reports/tombstone.rs).
    try:
        top = fields(data)
        signal = (messages(top, 10) or [{}])[0]
        crashed = number(top, 6)
        threads, frames = [], []
        for entry in messages(top, 16):
            for thread in messages(entry, 2):
                stack = [
                    (number(f, 1), string(f, 6), string(f, 8) or "none", string(f, 4), number(f, 5))
                    for f in messages(thread, 4)
                ]
                threads.append((number(entry, 1), string(thread, 2), stack))
        out = f"Process: {string(top, 9)}, pid {number(top, 5)}, crashed thread {crashed}\n"
        out += f"Android: {string(top, 2)}\n"
        out += f"Signal: {number(signal, 1)} ({string(signal, 2)}), code {number(signal, 3)} ({string(signal, 4)})"
        out += f", fault address 0x{number(signal, 9):x}\n" if number(signal, 8) else "\n"
        out += f"Abort message: {string(top, 14)}\n" if 14 in top else ""
        out += "Only frames in .so libraries are in the report, so callers can be missing between two lines.\n"
    except Damaged:
        problem("tombstone.pb is damaged, so it was skipped")
        return
    threads.sort(key=lambda thread: thread[0] != crashed)
    frames = [(pc, library, build) for _, _, stack in threads for pc, library, build, _, _ in stack]
    notes = []
    found = iter(symbolize(frames, notes))
    for tid, name, stack in threads:
        out += f"\nThread {tid} \"{name}\"{' crashed' if tid == crashed else ''}:\n"
        for index, (pc, library, _, function, offset) in enumerate(stack):
            raw = f"pc {pc:016x}  {library}" + (f" ({function}+{offset})" if function else "")
            out += frame_text(index, raw, next(found))
    write("tombstone-symbolicated.txt", notes, out)


def crash(data):
    text = clean(data.decode("utf-8", "replace"))
    ids = set(MAP_ID.findall(text))
    if not ids:
        # Not from R8 (a debug build), or only Android's frames: a mapping would make up other lines.
        write("crash-symbolicated.txt", ["No frame names an R8 mapping, so the lines are as reported."], text)
        return
    mappings = {}
    for path in candidates("mapping.txt"):
        with open(path, encoding="utf-8", errors="replace") as file:
            for line in file:
                if not line.startswith("#"):
                    break
                if line.startswith("# pg_map_id: "):
                    mappings[line.split(": ", 1)[1].strip()] = path
    notes = []
    if len(ids) > 1 or not ids <= set(mappings):
        have = ", ".join(sorted(mappings)) or "none"
        notes.append(f"crash.txt needs the R8 mapping {', '.join(sorted(ids))}, but the symbols folder has {have}. "
                     "Its lines are R8's, not the source's.")
        problem(notes[0])
    else:
        with tempfile.NamedTemporaryFile("w", suffix=".txt", encoding="utf-8", errors="replace") as stack:
            stack.write(text)
            stack.flush()
            done = run(RETRACE, mappings[ids.pop()], stack.name)
        if done.returncode == 0 and done.stdout.strip():
            text = done.stdout
        else:
            notes.append(f"retrace failed: {done.stderr.strip()[:300]}")
            problem(notes[0])
    write("crash-symbolicated.txt", notes, text)


def build():
    """What the report's symbols are filed under."""
    try:
        meta = json.loads(read("meta.json") or b"{}")
        return meta["build_id"] if isinstance(meta["build_id"], str) else "unknown"
    except (ValueError, KeyError, TypeError, RecursionError):
        return "unknown"


present = 0
for name, handle in (("crash.txt", crash), ("panic.txt", panic), ("tombstone.pb", tombstone)):
    data = read(name)
    if data is not None:
        present += 1
        handle(data)
if not present and not problems:
    print("Nothing to symbolicate: the report has no crash.txt, panic.txt or tombstone.pb.")
if problems:
    print(f"symbolicate-android.sh: the report is from build {clean(build())[:64]}", file=sys.stderr)
for text in problems:
    print(f"symbolicate-android.sh: {clean(text)}", file=sys.stderr)
sys.exit(1 if problems else 0)
PY
