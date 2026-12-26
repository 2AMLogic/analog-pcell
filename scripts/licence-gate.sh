#!/usr/bin/env bash
set -euo pipefail

readonly NAME='licence gate'
readonly SPEC_ROUTE_DIR='docs/specs'
readonly SPEC_ROUTE_SOURCES='docs/sources.md'
readonly SELF='scripts/licence-gate.sh'

usage() {
    cat <<'EOF'
usage: scripts/licence-gate.sh [--base <ref> [--head <ref>]]

Clean-room licence gate for the repository containing the current directory.
The policy is CONTRIBUTING.md. Exit codes: 0 every check passed, 1 the gate
rejected the content, 2 a usage or environment error.

Checks
  dependencies
      cargo-deny `check licenses` over the resolved workspace graph
      (Cargo.lock, --locked). Every crate must be satisfied by the permissive
      allowlist in deny.toml; a crate with no licence, an unparsable licence
      expression or any other licence is rejected by name. Needs cargo-deny:
      on PATH, or CARGO_DENY set to its binary.
  notices
      Scan tracked files with git grep. Reject copyleft SPDX identifiers,
      plain single-line "licensed under" declarations, notice boilerplate and
      copied copyleft licence text. Also reject a Licence: or License: field
      naming a copyleft licence outside the spec route.
  spec-route
      With --base, compare the PR head (--head, default HEAD) to its merge
      base with the given base ref. All changed paths, including deletions and
      both sides of renames, must lie wholly inside docs/specs/ and
      docs/sources.md or wholly outside them. The dependency and notice checks
      always use the checkout.

scripts/licence-gate.sh itself is not scanned for notices; it holds the
patterns.
EOF
}

die() {
    printf '%s: error: %s\n' "$NAME" "$*" >&2
    exit 2
}

say() {
    printf '%s: %s\n' "$NAME" "$*"
}

indent() {
    if [[ -n $1 ]]; then
        printf '%s\n' "$1" | sed 's/^/      /'
    fi
}

BASE=''
HEAD_REF=''
while (($#)); do
    case $1 in
        --base)
            [[ $# -ge 2 && -n $2 ]] || die '--base needs a reference'
            BASE=$2
            shift 2
            ;;
        --base=*)
            BASE=${1#--base=}
            [[ -n $BASE ]] || die '--base needs a reference'
            shift
            ;;
        --head)
            [[ $# -ge 2 && -n $2 ]] || die '--head needs a reference'
            HEAD_REF=$2
            shift 2
            ;;
        --head=*)
            HEAD_REF=${1#--head=}
            [[ -n $HEAD_REF ]] || die '--head needs a reference'
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            usage >&2
            die "unknown argument: $1"
            ;;
    esac
done
[[ -z $HEAD_REF || -n $BASE ]] || die '--head requires --base'

ROOT="$(git rev-parse --show-toplevel 2>/dev/null)" || die 'not inside a git repository'
[[ -f "${ROOT}/Cargo.toml" ]] || die "${ROOT}/Cargo.toml is missing"
[[ -f "${ROOT}/Cargo.lock" ]] || die "${ROOT}/Cargo.lock is missing; the dependency check reads the committed lockfile"
[[ -f "${ROOT}/deny.toml" ]] || die "${ROOT}/deny.toml is missing"

CARGO_DENY="${CARGO_DENY:-cargo-deny}"
command -v "$CARGO_DENY" >/dev/null 2>&1 \
    || die 'cargo-deny is not installed: put cargo-deny on PATH or set CARGO_DENY to its binary'

readonly MARK="^([[:blank:]_]|[/>#*+|;:\"'!<,@{-])*"
readonly COPYLEFT='((A|L)?GPL|GFDL|(Affero |Lesser |Library )?General Public Licen[cs]e|Mozilla Public Licen[cs]e|MPL[-[:blank:]v]*[0-9]|Eclipse Public Licen[cs]e|EPL[-[:blank:]v]*[0-9]|CDDL|Common Development and Distribution Licen[cs]e|EUPL|European Union Public Licen[cs]e|SISSL|Sun Industry Standards Source Licen[cs]e|SSPL|Server Side Public Licen[cs]e|OSL-[0-9]|Open Software Licen[cs]e|CERN-OHL-[SW]-[0-9]|CC[-[:blank:]]BY[-[:blank:]]SA|CC[-[:blank:]]BY[-[:blank:]]NC)'
readonly FSF_NOTICE='this (program|file|software|library|package) is free software[:;,]|is free software[:;,][[:space:]]*you can (re)?distribute|you should have received a copy of the GNU|write to the Free Software Foundation, Inc|51 Franklin Street, Fifth Floor|along with this (program|file|software|library|package)[.;,]? if not|if not, see .*gnu\.org/licen[cs]es|either version [0-9.]+ of the (gnu )?(affero |lesser |library )?(general public )?licen[cs]e'
readonly OTHER_NOTICE='this source code form is subject to the terms of|made available under the terms of the Eclipse Public License'
readonly VERSION_NUMBER='[0-9]+([.][0-9]+)*'
readonly TITLE_VERSION="([, -]+([Vv]ersion |v[.]? ?)?${VERSION_NUMBER})?"
readonly LICENCE_TITLE="(GNU (AFFERO |LESSER |LIBRARY )?GENERAL PUBLIC LICENSE|GNU FREE DOCUMENTATION LICENSE|COMMON DEVELOPMENT AND DISTRIBUTION LICENSE|EUROPEAN UNION PUBLIC LICEN[CS]E)${TITLE_VERSION}|Mozilla Public License Version ${VERSION_NUMBER}|Eclipse Public License - v ${VERSION_NUMBER}|Creative Commons Attribution-(ShareAlike|NonCommercial)[A-Za-z-]* ${VERSION_NUMBER}( International)?"
readonly LICENCE_BODY='TERMS AND CONDITIONS FOR COPYING, DISTRIBUTION AND MODIFICATION|Everyone is permitted to copy and distribute verbatim copies of this license document|Copyright \([Cc]\).*Free Software Foundation'
# The value of a licence field is scanned as a whole: an SPDX-style expression
# may name a copyleft licence after permissive terms or inside parentheses. A
# full stop only continues a token when an alphanumeric follows it, so the
# sentence "License: MIT. GPL tools may be run externally." still passes.
readonly FIELD_VALUE="([A-Za-z0-9+-]+([.][A-Za-z0-9]+)*[[:blank:]\"')]+|[(\"'])*"
readonly LICENCE_FIELD="${MARK}licen[cs]e[_\"'[:space:]]*([:=][[:space:]]*${FIELD_VALUE}|(the[[:space:]]+)?(gnu[[:space:]]+)?(version[[:space:]]+|v[.]?[[:space:]]*)?)${COPYLEFT}"
# Anchor the declaration at both ends so a licence mentioned in a longer
# sentence (for example, about an external tool) can pass.
readonly LICENSED_UNDER="${MARK}(this[[:blank:]]+(file|code)[[:blank:]]+is[[:blank:]]+)?licen[cs]ed[[:blank:]]+under[[:blank:]]+(the[[:blank:]]+)?(GNU[[:blank:]]+)?"
readonly DECLARATION_VERSION="([.,[:blank:]-]*(version[[:blank:]]+|v)?${VERSION_NUMBER})?(-only|-or-later|[+])?"
readonly -a NOTICE_RULES=(
    $'spdx-declaration\tall\ti\t'"SPDX-License-Identifier:.*${COPYLEFT}"
    $'licensed-under\tall\ti\t'"${LICENSED_UNDER}${COPYLEFT}${DECLARATION_VERSION}[.]?[[:blank:]]*(\*/|-->)?[[:space:]]*$"
    $'copyleft-boilerplate\tall\ti\t'"${FSF_NOTICE}|${OTHER_NOTICE}"
    $'copyleft-licence-text\tall\tc\t'"${MARK}(${LICENCE_TITLE})[[:space:][:punct:]]*$|${LICENCE_BODY}"
    $'licence-field\tnon-spec\ti\t'"${LICENCE_FIELD}"
)

check_dependencies() {
    local version out status=0
    version="$("$CARGO_DENY" --version 2>/dev/null || printf 'unknown version')"
    say "dependencies: ${version}, check licenses with ${ROOT}/deny.toml"
    out="$("$CARGO_DENY" --color never --manifest-path "${ROOT}/Cargo.toml" --config "${ROOT}/deny.toml" \
        --locked check licenses -A license-not-encountered 2>&1)" || status=$?
    if ((status != 0)); then
        indent "$out"
        say "dependencies: FAIL (cargo-deny exited ${status}; the report above names each offending crate and its licence expression)"
        return 1
    fi
    say "dependencies: ok"
}

scan_rule() {
    local name=$1 scope=$2 mode=$3 regex=$4
    local -a options=(-n -I -E)
    local -a pathspecs=('.' ":(exclude)${SELF}")
    if [[ $mode == i ]]; then
        options+=(-i)
    fi
    if [[ $scope == non-spec ]]; then
        pathspecs+=(":(exclude)${SPEC_ROUTE_DIR}" ":(exclude)${SPEC_ROUTE_SOURCES}")
    fi
    local matches status=0 line
    matches="$(git -C "$ROOT" -c core.quotePath=false grep "${options[@]}" -e "$regex" -- "${pathspecs[@]}" 2>&1)" \
        || status=$?
    case $status in
        0)
            while IFS= read -r line; do
                say "notices: FAIL ${name}: ${line}"
            done <<<"$matches"
            return 1
            ;;
        1)
            return 0
            ;;
        *)
            die "git grep failed for notice rule ${name}: ${matches}"
            ;;
    esac
}

check_notices() {
    local record name scope mode regex failed=0 scanned
    for record in "${NOTICE_RULES[@]}"; do
        IFS=$'\t' read -r name scope mode regex <<<"$record"
        scan_rule "$name" "$scope" "$mode" "$regex" || failed=1
    done
    scanned="$(git -C "$ROOT" ls-files | wc -l)"
    if ((failed)); then
        say "notices: FAIL copyleft licence notice(s) in tracked files (CONTRIBUTING.md: copyleft sources are read through the spec route and never copied)"
        return 1
    fi
    say "notices: ok (${scanned} tracked files)"
}

check_spec_route() {
    local base=$1 head=$2 records=$3 base_sha head_sha merge_base status path entry
    base_sha="$(git -C "$ROOT" rev-parse --verify --quiet --end-of-options "${base}^{commit}")" \
        || die "cannot resolve base reference: ${base}"
    head_sha="$(git -C "$ROOT" rev-parse --verify --quiet --end-of-options "${head}^{commit}")" \
        || die "cannot resolve head reference: ${head}"
    merge_base="$(git -C "$ROOT" merge-base "$base_sha" "$head_sha")" \
        || die "no common ancestor between ${base} and ${head}"
    say "spec-route: base ${base} at ${base_sha:0:12}, merge base ${merge_base:0:12}, head ${head_sha:0:12}"
    git -C "$ROOT" diff --name-status --no-renames -z "$merge_base" "$head_sha" -- > "$records" || die 'git diff failed'
    local -a spec=() other=()
    while IFS= read -r -d '' status && IFS= read -r -d '' path; do
        printf -v entry '%s %q' "$status" "$path"
        if [[ $path == "$SPEC_ROUTE_SOURCES" || $path == "${SPEC_ROUTE_DIR}/"* ]]; then
            spec+=("$entry")
        else
            other+=("$entry")
        fi
    done < "$records"
    local route="${SPEC_ROUTE_DIR}/ or ${SPEC_ROUTE_SOURCES}"
    if ((${#other[@]} == 0)); then
        if ((${#spec[@]} > 0)); then
            say "spec-route: ok (spec-route change: ${#spec[@]} path(s), all under ${route})"
        else
            say "spec-route: ok (no changes)"
        fi
        return 0
    fi
    if ((${#spec[@]} == 0)); then
        say "spec-route: ok (ordinary change: ${#other[@]} path(s), none under ${route})"
        return 0
    fi
    say "spec-route: FAIL mixed change: ${#spec[@]} path(s) under ${route} and ${#other[@]} outside it"
    for entry in "${spec[@]}"; do
        say "spec-route:     spec-route ${entry}"
    done
    for entry in "${other[@]}"; do
        say "spec-route:     outside    ${entry}"
    done
    say "spec-route:     CONTRIBUTING.md: a spec-route pull request touches ${route} only"
    return 1
}

say "repository: ${ROOT}"
failures=0
check_dependencies || failures=$((failures + 1))
check_notices || failures=$((failures + 1))
if [[ -n $BASE ]]; then
    diff_file="$(mktemp "${TMPDIR:-/tmp}/analog-pcell-licence-paths.XXXXXX")" || die 'cannot create temporary diff file'
    trap 'rm -f -- "$diff_file"' EXIT
    check_spec_route "$BASE" "${HEAD_REF:-HEAD}" "$diff_file" || failures=$((failures + 1))
else
    say 'spec-route: skipped (no --base; pass the pull request'"'"'s base branch to check its path isolation)'
fi
if ((failures > 0)); then
    say "FAIL (${failures} check(s) failed)"
    exit 1
fi
say 'PASS'
