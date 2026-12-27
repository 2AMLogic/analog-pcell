#!/usr/bin/env bash
# Check that the installed command hooks still deny Cargo build output on a
# RAM-backed tmpfs mount. The commands are hook input only and never run.
#
# The hooks run against a throwaway repository holding a copy of the tracked files:
# from a linked worktree they would otherwise resolve to the main checkout and
# test its guards instead of these. The copy lives under target/, not TMPDIR:
# direct-exec hooks cannot run on a noexec mount, and the "allow" case needs disk.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
[[ "$(stat -f -c %T /dev/shm)" == tmpfs ]] || { echo "FAIL: /dev/shm is not tmpfs" >&2; exit 1; }

# A later Repo Skills resync only refreshes the guard while this is not false.
for meta in .claude/skills/repo .agents/skills/repo; do
    jq -e '.guardHookInstalled != false' "$ROOT/$meta/install-metadata.json" >/dev/null ||
        { echo "FAIL: $meta/install-metadata.json: resync would skip the guard" >&2; exit 1; }
done

mkdir -p "$ROOT/target"
COPY="$(mktemp -d "$ROOT/target/guard-tmpfs.XXXXXX")"
trap 'rm -rf "$COPY"' EXIT
(cd "$ROOT" && git ls-files -z .claude .agents .loom | tar --null -T - -cf -) | tar -xf - -C "$COPY"
git init -q "$COPY"
unset REPO_GUARD_ENGINE LOOM_GUARD_ENGINE LOOM_GUARD_WIRING_FAILOPEN
export CLAUDE_PROJECT_DIR="$COPY"

# Run one hook command and fold its answer into the caller's $verdict. A hook
# that fails to run is "error", never "allow".
run_hook() {  # <dir> <command> <event>
    local out rc=0
    out="$(cd "$1" && bash -c "$2" <<<"$3")" || rc=$?
    if ((rc != 0)); then
        echo "hook exited $rc: ${2:0:120}" >&2
        verdict=error
    elif [[ "$out" == *'"deny"'* && "$verdict" != error ]]; then
        verdict=deny
    fi
}

# Claude Code runs every hook on a matcher; any one deny blocks the call.
claude_verdict() {
    local event cmd verdict=allow
    event="$(jq -nc --arg c "$1" --arg w "$COPY" \
        '{tool_name:"Bash",tool_input:{command:$c},cwd:$w,hook_event_name:"PreToolUse"}')"
    while IFS= read -r -d '' cmd; do
        run_hook "$COPY" "$cmd" "$event"
    done < <(jq -j '.hooks.PreToolUse[] | select(.matcher == "Bash") | .hooks[].command + "\u0000"' \
        "$COPY/.claude/settings.json")
    echo "$verdict"
}

# Antigravity runs hook commands from .agents/.
agy_verdict() {
    local event cmd verdict=allow
    event="$(jq -nc --arg c "$1" --arg w "$COPY" \
        '{hookEventName:"PreToolUse",cwd:$w,toolCall:{name:"run_command",args:{CommandLine:$c,Cwd:$w}},workspacePaths:[$w]}')"
    while IFS= read -r cmd; do
        run_hook "$COPY/.agents" "$cmd" "$event"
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
