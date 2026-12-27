#!/usr/bin/env bash
# Check that the installed command hooks still deny Cargo build output on a
# RAM-backed tmpfs mount. The commands are hook input only and never run.
#
# The hooks run against a throwaway repository holding a copy of the tracked files:
# from a linked worktree they would otherwise resolve to the main checkout and
# test its guards instead of these.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
[[ "$(stat -f -c %T /dev/shm)" == tmpfs ]] || { echo "FAIL: /dev/shm is not tmpfs" >&2; exit 1; }

COPY="$(mktemp -d)"
trap 'rm -rf "$COPY"' EXIT
(cd "$ROOT" && git ls-files -z .claude .agents .loom | tar --null -T - -cf -) | tar -xf - -C "$COPY"
git init -q "$COPY"
unset REPO_GUARD_ENGINE LOOM_GUARD_ENGINE LOOM_GUARD_WIRING_FAILOPEN
export CLAUDE_PROJECT_DIR="$COPY"

# Claude Code runs every hook on a matcher; any one deny blocks the call.
claude_verdict() {
    local event cmd out verdict=allow
    event="$(jq -nc --arg c "$1" --arg w "$COPY" \
        '{tool_name:"Bash",tool_input:{command:$c},cwd:$w,hook_event_name:"PreToolUse"}')"
    while IFS= read -r -d '' cmd; do
        out="$(cd "$COPY" && bash -c "$cmd" <<<"$event" 2>/dev/null)" || true
        [[ "$out" != *'"deny"'* ]] || verdict=deny
    done < <(jq -j '.hooks.PreToolUse[] | select(.matcher == "Bash") | .hooks[].command + "\u0000"' \
        "$COPY/.claude/settings.json")
    echo "$verdict"
}

# Antigravity runs hook commands from .agents/.
agy_verdict() {
    local event cmd out verdict=allow
    event="$(jq -nc --arg c "$1" --arg w "$COPY" \
        '{hookEventName:"PreToolUse",cwd:$w,toolCall:{name:"run_command",args:{CommandLine:$c,Cwd:$w}},workspacePaths:[$w]}')"
    while IFS= read -r cmd; do
        out="$(cd "$COPY/.agents" && bash -c "$cmd" <<<"$event" 2>/dev/null)" || true
        [[ "$out" != *'"deny"'* ]] || verdict=deny
    done < <(jq -r '.[].PreToolUse[]? | select(.matcher == "run_command" or .matcher == "*")
        | .hooks[].command' "$COPY/.agents/hooks.json")
    echo "$verdict"
}

failed=0
for entry in claude agy; do
    for case in "allow target" "deny /dev/shm/cargo-target"; do
        read -r want dir <<<"$case"
        got="$("${entry}_verdict" "cargo build --target-dir $dir")"
        echo "$entry --target-dir $dir: $got (want $want)"
        [[ "$got" == "$want" ]] || failed=1
    done
done
exit "$failed"
