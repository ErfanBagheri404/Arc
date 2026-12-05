#!/usr/bin/env bash
# Run Arc and record everything that can explain a crash or hang.
#   ./tools/watch-run.sh                         # release build, live log
#   BIN=target/debug/arc.exe ./tools/watch-run.sh
# Per run: timestamped log, hang probes every 15 s, exit code, WER dump list,
# newest Application Error event. A crash/hang also copies the tail to
# crash-<stamp>.txt so it survives later runs.
set -u
cd "$(dirname "$0")/.."

BIN=${BIN:-./target/release/arc.exe}
OUT=${OUT:-"$LOCALAPPDATA/Temp/arc-watch"}
mkdir -p "$OUT"
STAMP=$(date +%Y%m%d-%H%M%S)
LOG="$OUT/arc-$STAMP.log"
CRASH="$OUT/crash-$STAMP.txt"
HUNG="$OUT/hung-$STAMP.txt"
: >"$LOG"
DUMPS_BEFORE=$(ls "$LOCALAPPDATA/CrashDumps" 2>/dev/null | sort)

echo "log: $LOG"
echo "bin: $BIN"
START=$(date +%s)
RUST_BACKTRACE=${RUST_BACKTRACE:-full} "$BIN" >>"$LOG" 2>&1 &
PID=$!
WINPID=$(cat "/proc/$PID/winpid" 2>/dev/null || true)
echo "pid: $PID (winpid ${WINPID:-?})"

# live view, timestamped
tail -n +1 -f "$LOG" | awk '{ print strftime("%H:%M:%S"), $0; fflush() }' &
TAILPID=$!

# hang probe: a wedged message loop freezes the island without killing it
( while kill -0 "$PID" 2>/dev/null; do
    sleep 15
    [ -n "$WINPID" ] || continue
    R=$(powershell -NoProfile -Command "(Get-Process -Id $WINPID -ErrorAction SilentlyContinue).Responding" 2>/dev/null | tr -d '\r\n')
    if [ "$R" = "False" ]; then
      printf '%s NOT RESPONDING (message loop hung >15s)\n' "$(date +%H:%M:%S)" >>"$LOG"
      printf 'hung %s\n' "$(date +%H:%M:%S)" >>"$HUNG"
    fi
  done ) &
PROBE=$!

wait "$PID"
CODE=$?
sleep 1
kill "$PROBE" "$TAILPID" 2>/dev/null
echo
echo "=== exited: $CODE after $(( $(date +%s) - START ))s ==="
tail -30 "$LOG"

PANIC=0
grep -qE 'panicked at|STATUS_|access violation|0xc0000005|RUST_BACKTRACE' "$LOG" && PANIC=1
if [ "$CODE" -ne 0 ] || [ "$PANIC" -eq 1 ]; then
  { echo "exit=$CODE panic=$PANIC log=$LOG"; tail -80 "$LOG"; } >"$CRASH"
  echo "crash report: $CRASH"
fi

NEW_DUMPS=$(ls "$LOCALAPPDATA/CrashDumps" 2>/dev/null | sort | comm -13 <(printf '%s\n' "$DUMPS_BEFORE") - 2>/dev/null)
[ -n "$NEW_DUMPS" ] && { echo "new WER dumps:"; echo "$NEW_DUMPS"; }

echo "--- newest Application Error events (arc only) ---"
wevtutil qe Application /q:"*[System[(EventID=1000)]]" /c:20 /rd:true /f:text 2>/dev/null \
  | tr -d '\000' | grep -iE 'Date:|Faulting application|Faulting module|Exception|Event ID' \
  | grep -iB1 -A3 'arc.exe' | head -20
