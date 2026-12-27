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

# Read one hook answer from its runtime's own decision field: deny, ask, allow
# (including the neutral answers) or error.
decision() {  # <claude|agy> <stdout>
    local filter
    case "$1" in
        # No output, or an object with no hookSpecificOutput, is neutral. Claude
        # Code discards a hookSpecificOutput that does not name the event.
        claude) filter='if length == 0 then "allow"
            elif length != 1 then "error"
            elif .[0].hookSpecificOutput == null then .[0] | if type == "object" then "allow" else "error" end
            elif .[0].hookSpecificOutput.hookEventName != "PreToolUse" then "error"
            else .[0].hookSpecificOutput.permissionDecision // "allow" end' ;;
        # Antigravity needs a JSON answer; {} is neutral.
        agy) filter='if length != 1 then "error"
            elif .[0] == {} then "allow"
            else .[0].decision // "error" end' ;;
    esac
    jq -rs "($filter) | if . == \"deny\" or . == \"ask\" or . == \"allow\" then . else \"error\" end" \
        <<<"$2" 2>/dev/null || echo error
}

# Fold two verdicts: error beats deny beats ask beats allow.
stricter() {
    local v
    for v in error deny ask; do
        if [[ "$1" == "$v" || "$2" == "$v" ]]; then echo "$v"; return; fi
    done
    echo allow
}

# Run one hook command and print its verdict. A hook that fails to run or gives
# an unreadable answer is "error", never "allow".
run_hook() {  # <claude|agy> <dir> <command> <event>
    local out got rc=0
    out="$(cd "$2" && bash -c "$3" <<<"$4")" || rc=$?
    if ((rc != 0)); then
        echo "hook exited $rc: ${3:0:120}" >&2
        echo error
        return
    fi
    got="$(decision "$1" "$out")"
    [[ "$got" != error ]] || echo "unreadable hook answer: ${3:0:120}: ${out:0:200}" >&2
    echo "$got"
}

# Claude Code runs every hook on a matcher; any one deny blocks the call.
claude_verdict() {
    local event cmd verdict=allow
    event="$(jq -nc --arg c "$1" --arg w "$COPY" \
        '{tool_name:"Bash",tool_input:{command:$c},cwd:$w,hook_event_name:"PreToolUse"}')"
    while IFS= read -r -d '' cmd; do
        verdict="$(stricter "$verdict" "$(run_hook claude "$COPY" "$cmd" "$event")")"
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
        verdict="$(stricter "$verdict" "$(run_hook agy "$COPY/.agents" "$cmd" "$event")")"
    done < <(jq -r '.[].PreToolUse[]? | select(.matcher == "run_command" or .matcher == "*")
        | .hooks[].command' "$COPY/.agents/hooks.json")
    echo "$verdict"
}

failed=0

# The classifier itself: an untranslated denial or an ask must not pass as the
# decision the assertions below look for.
while IFS='|' read -r runtime want answer; do
    got="$(decision "$runtime" "$answer")"
    [[ "$got" == "$want" ]] ||
        { echo "FAIL: $runtime answer $answer read as $got (want $want)" >&2; failed=1; }
done <<'FIXTURES'
claude|allow|
claude|allow|{}
claude|deny|{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny"}}
claude|ask|{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"deny"}}
claude|allow|{"hookSpecificOutput":{"hookEventName":"PreToolUse","additionalContext":"deny"}}
claude|error|{"hookSpecificOutput":{"permissionDecision":"deny"}}
claude|error|{"hookSpecificOutput":{"hookEventName":"PostToolUse","permissionDecision":"deny"}}
agy|allow|{}
agy|allow|{"decision":"allow","reason":"deny"}
agy|deny|{"decision":"deny"}
agy|ask|{"decision":"ask"}
agy|error|{"hookSpecificOutput":{"permissionDecision":"deny"}}
agy|error|
FIXTURES

for entry in claude agy; do
    for case in "allow target" "deny /dev/shm/cargo-target"; do
        read -r want dir <<<"$case"
        got="$("${entry}_verdict" "cargo build --target-dir $dir")"
        echo "$entry --target-dir $dir: $got (want $want)"
        [[ "$got" == "$want" ]] || failed=1
    done
done
exit "$failed"
