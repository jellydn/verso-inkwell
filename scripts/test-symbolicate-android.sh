#!/usr/bin/env bash
# Checks scripts/symbolicate-android.sh with stand-ins for llvm-readelf,
# llvm-symbolizer and retrace, so it needs only bash and python3: each file gets
# its readable copy, symbols of another build are refused, and a hostile report
# reaches neither a tool's options nor a file outside its folder.
#
#   scripts/test-symbolicate-android.sh
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
W="$(mktemp -d "${TMPDIR:-/tmp}/verso-symbolicate-test.XXXXXX")" || exit 1
trap 'rm -rf "$W"' EXIT
export VERSO_SYMBOL_TOOLS="$W/tools"
FAILED=0

ok() { echo "ok   $1"; }
fail() { echo "FAIL $1"; FAILED=1; }
# has NAME FILE TEXT / lacks NAME FILE TEXT
has() { if grep -qF -- "$3" "$2" 2>/dev/null; then ok "$1"; else fail "$1: no '$3' in: $(cat "$2" 2>&1)"; fi; }
lacks() { if grep -qF -- "$3" "$2"; then fail "$1: '$3' in: $(cat "$2")"; else ok "$1"; fi; }
# run NAME STATUS ARGS...: the script's output goes to $W/out.
run() {
    local name="$1" status="$2" got=0
    shift 2
    "$ROOT/scripts/symbolicate-android.sh" "$@" >"$W/out" 2>&1 || got=$?
    if [ "$got" -eq "$status" ]; then ok "$name"; else fail "$name: status $got, not $status: $(cat "$W/out")"; fi
}

# A stand-in library is a text file: its build ID, then its sections.
mkdir -p "$W/tools" "$W/symbols/0-abc/release/arm64-v8a" "$W/symbols/0-old/release/arm64-v8a"
cat >"$W/tools/llvm-readelf" <<'EOF'
#!/usr/bin/env bash
cat -- "${@: -1}"
EOF
cat >"$W/tools/llvm-symbolizer" <<'EOF'
#!/usr/bin/env bash
echo "$*" >>"${0%/*}/calls"
while read -r pc; do
    echo '{"Address":"'"$pc"'","Symbol":[{"FunctionName":"inner'"$pc"'","FileName":"/rustc/00ff/library/core/a.rs","Line":7},{"FunctionName":"outer","FileName":"/x/b.cpp","Line":9}]}'
done
EOF
cat >"$W/tools/retrace" <<'EOF'
#!/usr/bin/env bash
echo "$*" >>"${0%/*}/calls"
echo "retraced with $1"
sed 's/r8-map-id-[0-9a-f]*:12/Real.kt:345/' "$2"
EOF
chmod +x "$W/tools/"*
printf 'Build ID: aaaaaaaa11\n.debug_line\n' >"$W/symbols/0-abc/release/arm64-v8a/libverso_mobile.so"
printf 'Build ID: bbbbbbbb22\n.debug_line\n' >"$W/symbols/0-old/release/arm64-v8a/libverso_mobile.so"
printf '# compiler: R8\n# pg_map_id: cccccccc33\na.A -> a.A:\n' >"$W/symbols/0-abc/release/mapping.txt"
printf '# compiler: R8\n# pg_map_id: dddddddd44\na.A -> a.A:\n' >"$W/symbols/0-old/release/mapping.txt"

# tombstone FILE BUILD-ID: what the app's filter keeps of a crash in thread 12.
tombstone() {
    python3 -I - "$1" "$2" <<'PY'
import sys
def varint(n):
    out = b""
    while n > 127:
        out, n = out + bytes([n & 127 | 128]), n >> 7
    return out + bytes([n])
def i(field, n): return varint(field << 3) + varint(n)
def b(field, data): return varint(field << 3 | 2) + varint(len(data)) + data
ours = i(1, 0x1234) + b(6, b"base.apk!libverso_mobile.so") + b(8, sys.argv[2].encode())
libc = i(1, 0x99) + b(4, b"abort") + i(5, 164) + b(6, b"libc.so") + b(8, b"ee")
def thread(tid, name, *frames): return b(16, i(1, tid) + b(2, i(1, tid) + b(2, name) + b"".join(b(4, f) for f in frames)))
open(sys.argv[1], "wb").write(
    i(5, 11) + i(6, 12) + b(9, b"app.versoreader") + b(10, i(1, 11) + b(2, b"SIGSEGV") + i(3, 1) + b(4, b"SEGV_MAPERR"))
    + b(14, b"bad\x1b[2Jbook") + thread(11, b"main", libc) + thread(12, b"verso-book", libc, ours))
PY
}

run "no arguments is a usage error" 2
run "a missing report folder is one too" 2 "$W/none" "$W/symbols"
run "and a missing symbols folder" 2 "$W/symbols" "$W/none"

R="$W/report"
mkdir "$R"
echo '{"build_id":"0:abc"}' >"$R/meta.json"
run "a report without stacks is fine" 0 "$R" "$W/symbols"
has "and says so" "$W/out" "Nothing to symbolicate"

cat >"$R/crash.txt" <<'EOF'
Exception in thread "main" java.lang.IllegalStateException: no
	at a.A.run(r8-map-id-cccccccc33:12)
EOF
cat >"$R/panic.txt" <<'EOF'
thread verso-book panicked at crates/x.rs:1:2:
no
Backtrace:
  #00 pc 0000000000001234  libverso_mobile.so (BuildId: aaaaaaaa11)
  #01 pc 0000000000000099  libc.so (BuildId: ee)
EOF
tombstone "$R/tombstone.pb" aaaaaaaa11
run "a report of a known build" 0 "$R" "$W/symbols"
has "crash.txt goes through retrace" "$R/crash-symbolicated.txt" "at a.A.run(Real.kt:345)"
has "with its own build's mapping" "$R/crash-symbolicated.txt" "0-abc/release/mapping.txt"
has "panic.txt gets the inlined call" "$R/panic-symbolicated.txt" "  #00 inner0x1234 at library/core/a.rs:7"
has "and its caller" "$R/panic-symbolicated.txt" "      outer at /x/b.cpp:9"
has "another library's frame stays" "$R/panic-symbolicated.txt" "  #01 pc 0000000000000099  libc.so"
has "the message stays" "$R/panic-symbolicated.txt" "panicked at crates/x.rs:1:2:"
has "the tombstone has the signal" "$R/tombstone-symbolicated.txt" "Signal: 11 (SIGSEGV), code 1 (SEGV_MAPERR)"
has "and lines" "$R/tombstone-symbolicated.txt" "  #01 inner0x1234 at library/core/a.rs:7"
has "and Android's own names" "$R/tombstone-symbolicated.txt" "libc.so (abort+164)"
has "no control characters" "$R/tombstone-symbolicated.txt" "Abort message: bad?[2Jbook"
if [ "$(grep -n 'Thread 12 "verso-book" crashed' "$R/tombstone-symbolicated.txt" | cut -d: -f1)" -lt \
    "$(grep -n 'Thread 11 "main"' "$R/tombstone-symbolicated.txt" | cut -d: -f1)" ]; then
    ok "the crashed thread is first"
else
    fail "the crashed thread is first"
fi

cp "$R/panic.txt" "$W/panic.txt"
sed -i 's/libverso_mobile/lib<redacted>_mobile/' "$R/panic.txt"
run "a library whose name was redacted" 0 "$R" "$W/symbols"
has "is known by its build ID" "$R/panic-symbolicated.txt" "  #00 inner0x1234"
mv "$W/panic.txt" "$R/panic.txt"

run "another build's symbols are refused" 1 "$R" "$W/symbols/0-old"
has "naming the report's" "$W/out" "from build 0:abc"
has "the library's" "$W/out" "has the build ID aaaaaaaa11, but the symbols folder has bbbbbbbb22"
has "and the mapping's" "$W/out" "needs the R8 mapping cccccccc33, but the symbols folder has dddddddd44"
lacks "without names from the wrong library" "$R/panic-symbolicated.txt" "inner"
has "and with the reason in the file" "$R/tombstone-symbolicated.txt" "NOTE: libverso_mobile.so has the build ID aaaaaaaa11"
lacks "or lines from the wrong mapping" "$R/crash-symbolicated.txt" "Real.kt"

printf 'Build ID: aaaaaaaa11\n' >"$W/symbols/0-abc/release/arm64-v8a/libverso_mobile.so"
run "a stripped library isn't symbols" 1 "$R" "$W/symbols/0-abc"
printf 'Build ID: aaaaaaaa11\n.debug_line\n' >"$W/symbols/0-abc/release/arm64-v8a/libverso_mobile.so"

# A debug build's own lines must not go through a mapping.
printf 'Exception in thread "main" x\n\tat a.A.run(A.kt:12)\n' >"$R/crash.txt"
rm "$R/panic.txt" "$R/tombstone.pb" "$W/tools/calls"
run "a stack that isn't R8's" 0 "$R" "$W/symbols"
has "keeps its lines" "$R/crash-symbolicated.txt" "at a.A.run(A.kt:12)"
if [ -e "$W/tools/calls" ]; then fail "and no tool runs"; else ok "and no tool runs"; fi

# A hostile report.
H="$W/-hostile \$(touch pwned)"
mkdir "$H"
cat >"$H/panic.txt" <<EOF
\$(touch $W/pwned) --obj=/etc/passwd
  #00 pc 0000000000001234  ../../../etc/libverso_mobile.so (BuildId: --help)
  #01 pc 0000000000001234  libverso_mobile.so (BuildId: aaaaaaaa11)
EOF
printf '\x82\x01\xff\xff\xff\xff\x0f' >"$H/tombstone.pb"
echo untouched >"$W/outside"
ln -s "$W/outside" "$H/crash.txt"
ln -s "$W/outside" "$H/panic-symbolicated.txt"
run "a hostile report" 1 "$H" "$W/symbols"
has "a damaged tombstone is skipped" "$W/out" "tombstone.pb is damaged"
has "a link isn't read" "$W/out" "crash.txt can't be read"
has "or written through" "$W/outside" "untouched"
has "its good frame is still named" "$H/panic-symbolicated.txt" "  #01 inner0x1234"
if [ -z "$(find "$W" -name 'pwned*')" ]; then ok "nothing in it runs"; else fail "nothing in it runs"; fi
if [ "$(cat "$W/tools/calls")" = "--obj=$W/symbols/0-abc/release/arm64-v8a/libverso_mobile.so --output-style=JSON --inlines --demangle" ]; then
    ok "or reaches a tool's options"
else
    fail "or reaches a tool's options: $(cat "$W/tools/calls")"
fi
exit "$FAILED"
