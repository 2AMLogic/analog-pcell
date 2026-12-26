#!/usr/bin/env bash
set -euo pipefail

SELFTEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly SELFTEST_DIR GATE="${SELFTEST_DIR}/licence-gate.sh" DENY_TOML="${SELFTEST_DIR}/../deny.toml"

usage() {
    cat <<'EOF'
usage: scripts/licence-gate-selftest.sh

Runs scripts/licence-gate.sh against disposable repositories created under a
temporary directory. Nothing in this checkout is written: every fixture is
built there at run time, so no copyleft notice and no disallowed dependency is
ever tracked. Fixture text that would match a notice rule is assembled from
pieces, which is what lets this file itself pass the gate.

Needs git, cargo and cargo-deny (or CARGO_DENY naming its binary). The scratch
workspaces contain path dependencies only, so no network access happens.

Exit codes
  0  every case behaved as expected
  1  at least one case failed
  2  the self-test could not run
EOF
}

for argument in "$@"; do
    case $argument in
        -h|--help) usage; exit 0 ;;
        *) usage >&2; printf 'licence gate selftest: error: unknown argument: %s\n' "$argument" >&2; exit 2 ;;
    esac
done

for file in "$GATE" "$DENY_TOML"; do
    if [[ ! -f $file ]]; then
        printf 'licence gate selftest: error: %s not found\n' "$file" >&2
        exit 2
    fi
done
for tool in git cargo; do
    command -v "$tool" >/dev/null 2>&1 || {
        printf 'licence gate selftest: error: %s is not on PATH\n' "$tool" >&2
        exit 2
    }
done
CARGO_DENY="${CARGO_DENY:-cargo-deny}"
command -v "$CARGO_DENY" >/dev/null 2>&1 || {
    printf 'licence gate selftest: error: cargo-deny is not installed; set CARGO_DENY to its binary\n' >&2
    exit 2
}
export CARGO_DENY CARGO_NET_OFFLINE=true

WORK="$(mktemp -d "${TMPDIR:-/tmp}/analog-pcell-licence-gate-selftest.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

PASSED=0
FAILED=0
CURRENT=''
CASE_FAILED=0
OUT=''
STATUS=0
CASE_ERRORS=''
BASE_REPO="${WORK}/base"

begin_case() {
    CURRENT=$1
    CASE_FAILED=0
    CASE_ERRORS=''
    OUT=''
}

end_case() {
    if ((!CASE_FAILED)); then
        PASSED=$((PASSED + 1))
        printf 'ok      %s\n' "$CURRENT"
        return 0
    fi
    FAILED=$((FAILED + 1))
    printf 'FAILED  %s\n' "$CURRENT" >&2
    printf '%s' "$CASE_ERRORS" >&2
    if [[ -n $OUT ]]; then
        printf '%s\n' "$OUT" | sed 's/^/        | /' >&2
    fi
}

case_fail() {
    CASE_FAILED=1
    CASE_ERRORS+="        ${1}"$'\n'
}

run_gate() {
    STATUS=0
    OUT="$("$@" 2>&1)" || STATUS=$?
}

expect_exit() {
    local want=$1
    if ((STATUS != want)); then
        case_fail "expected exit ${want}, got ${STATUS}"
    fi
}

expect_output() {
    grep -qF -- "$1" <<<"$OUT" || case_fail "output does not contain: $1"
}

reject_output() {
    if grep -qF -- "$1" <<<"$OUT"; then
        case_fail "output contains: $1"
    fi
}

gate_in() {
    local dir=$1
    shift
    (cd "$dir" && scripts/licence-gate.sh "$@")
}

# Without an expected diagnostic, the entire gate must pass.
check_notice_case() {
    local dir=$1 description=$2 diagnostic=${3:-}
    begin_case "$description"
    run_gate gate_in "$dir"
    if [[ -n $diagnostic ]]; then
        expect_exit 1
        expect_output "notices: FAIL ${diagnostic}"
    else
        expect_exit 0
        expect_output 'notices: ok'
    fi
    end_case
}

sgit() {
    local dir=$1
    shift
    git -C "$dir" -c user.name='Licence Gate Selftest' -c user.email='licence-gate-selftest@example.invalid' \
        -c commit.gpgsign=false -c core.hooksPath=/dev/null -c advice.detachedHead=false "$@"
}

commit_all() {
    sgit "$1" add -A
    sgit "$1" commit -qm "$2"
}

new_case() {
    local dir="${WORK}/$1"
    git clone -q "$BASE_REPO" "$dir"
    sgit "$dir" checkout -q -b feature
    printf '%s\n' "$dir"
}

write_spec() {
    {
        printf 'Source:    Qucs (https://github.com/Qucs/qucs)\n'
        printf 'Revision:  0.0.19S\n'
        printf 'Licence:   %s\n' "$2"
        printf 'Read on:   2026-01-05\n'
        printf 'Scope:     Touchstone writer ordering\n'
    } > "$1"
}

write_sources() {
    {
        printf '# Sources read under the spec route\n'
        printf '\n'
        printf '%s:   %s\n' Licence 'GPL-2.0-or-later'
        printf 'Project:  Qucs\n'
        printf 'Revision: 0.0.19S\n'
        printf '\n'
        printf '| Project | Revision | Licence | Specification |\n'
        printf '|---|---|---|---|\n'
        printf '| Qucs | 0.0.19S | GPL-2.0-or-later | docs/specs/legacy.md |\n'
    } > "$1"
}

add_dependency() {
    local dir=$1 name=$2 licence=$3
    local manifest="${dir}/deps/${name}/Cargo.toml"
    mkdir -p "${dir}/deps/${name}/src"
    {
        printf '[package]\n'
        printf 'name = "%s"\n' "$name"
        printf 'version = "0.1.0"\n'
        if [[ -n $licence ]]; then
            printf 'license = "%s"\n' "$licence"
        fi
        printf 'edition = "2021"\n'
    } > "$manifest"
    printf 'pub fn d() {}\n' > "${dir}/deps/${name}/src/lib.rs"
    printf '%s = { path = "../deps/%s" }\n' "$name" "$name" >> "${dir}/crate-a/Cargo.toml"
    (cd "$dir" && cargo generate-lockfile --offline --quiet)
}

add_dev_dependency() {
    local dir=$1 name=$2 licence=$3
    local manifest="${dir}/deps/${name}/Cargo.toml"
    mkdir -p "${dir}/deps/${name}/src"
    {
        printf '[package]\nname = "%s"\nversion = "0.1.0"\nlicense = "%s"\nedition = "2021"\n' "$name" "$licence"
    } > "$manifest"
    printf 'pub fn d() {}\n' > "${dir}/deps/${name}/src/lib.rs"
    printf '\n[dev-dependencies]\n%s = { path = "../deps/%s" }\n' "$name" "$name" >> "${dir}/crate-a/Cargo.toml"
    # A path crate inside the workspace root is an implicit member; excluding it
    # leaves the dev-dependency edge as the only way the crate is reached.
    sed -i 's|^members = \["crate-a"\]$|&\nexclude = ["deps"]|' "${dir}/Cargo.toml"
    (cd "$dir" && cargo generate-lockfile --offline --quiet)
}

notice_spdx() {
    printf '// %s: %s\n' 'SPDX-License-Identifier' "$2" > "$1"
}

notice_fsf() {
    {
        printf '/*\n'
        printf ' * This %s is free software: you can %s it\n' program redistribute
        printf ' * under the terms of the %s as published by the Free Software Foundation;\n' \
            'GNU Lesser General Public License'
        printf ' * %s %s of the License, or (at your option) any later version.\n' 'either version' 2.1
        printf ' */\n'
    } > "$1"
}

notice_fsf_tail() {
    local fsf address
    fsf="$(printf 'write to the Free Software %s, Inc.,' Foundation)"
    address="$(printf '51 Franklin Street, %s' 'Fifth Floor')"
    {
        printf ' * You should have received a copy of the %s\n' 'GNU General Public License'
        printf ' * along with this %s; if not, %s\n' library "$fsf"
        printf ' * %s, Boston, MA 02110-1301 USA.\n' "$address"
        printf ' * %s %s of the License, or (at your option) any later version.\n' 'either version' 3
    } > "$1"
}

licence_text() {
    {
        printf 'GNU %s\n' 'GENERAL PUBLIC LICENSE'
        printf 'Version 3, 29 June 2007\n'
    } > "$1"
}

licence_field() {
    printf '%s %s: %s\n' "$2" Licence 'GPL-2.0-or-later' > "$1"
}

change_implementation() {
    printf 'pub fn a() {}\npub fn b() {}\n' > "${1}/crate-a/src/lib.rs"
}

change_specification() {
    write_spec "${1}/docs/specs/touchstone.md" 'MIT'
    write_sources "${1}/docs/sources.md"
}

build_base() {
    mkdir -p "${BASE_REPO}/crate-a/src" "${BASE_REPO}/deps/mit-dep/src" "${BASE_REPO}/docs/specs"
    cp "$DENY_TOML" "${BASE_REPO}/deny.toml"
    cat > "${BASE_REPO}/Cargo.toml" <<'EOF'
[workspace]
resolver = "2"
members = ["crate-a"]
EOF
    cat > "${BASE_REPO}/crate-a/Cargo.toml" <<'EOF'
[package]
name = "crate-a"
version = "0.0.0"
license = "MIT"
edition = "2021"

[dependencies]
mit-dep = { path = "../deps/mit-dep" }
EOF
    cat > "${BASE_REPO}/deps/mit-dep/Cargo.toml" <<'EOF'
[package]
name = "mit-dep"
version = "0.1.0"
license = "MIT"
edition = "2021"
EOF
    printf 'pub fn a() {}\n' > "${BASE_REPO}/crate-a/src/lib.rs"
    printf 'pub fn m() {}\n' > "${BASE_REPO}/deps/mit-dep/src/lib.rs"
    cat > "${BASE_REPO}/CONTRIBUTING.md" <<'EOF'
# Contributing

No code, comments or test fixtures are copied from another tool.

| Source | Licence | Rule |
|---|---|---|
| Qucs, GPL RF/EM toolkits, or any copyleft vector-fitting implementation | GPL / LGPL / AGPL | Run as external black-box programs only |
EOF
    cat > "${BASE_REPO}/docs/specs/README.md" <<'EOF'
# Specifications

A specification starts with a header:

    Source:    <project and URL>
    Revision:  <tag or commit read>
    Licence:   <licence of the source>
EOF
    write_spec "${BASE_REPO}/docs/specs/legacy.md" 'GPL-2.0-or-later'
    mkdir -p "${BASE_REPO}/scripts"
    cp "$GATE" "${BASE_REPO}/scripts/licence-gate.sh"
    (cd "${BASE_REPO}" && cargo generate-lockfile --offline --quiet)
    sgit "$BASE_REPO" init --quiet -b main
    commit_all "$BASE_REPO" base
}

checkout_status() {
    git -C "$SELFTEST_DIR" status --porcelain 2>/dev/null || true
}

gate_with_missing_deny() {
    CARGO_DENY="${WORK}/missing/cargo-deny" gate_in "$@"
}

branch_against_moved_base() {
    local dir=$1 on_feature=$2 on_main=$3
    "$on_feature" "$dir"
    commit_all "$dir" 'change on the pull request branch'
    sgit "$dir" checkout -q main
    "$on_main" "$dir"
    commit_all "$dir" 'the base branch moves on'
    sgit "$dir" checkout -q feature
}

run_cases() {
    local dir spec_path quoted_path identifier

    dir="${WORK}/clean-workspace"
    git clone -q "$BASE_REPO" "$dir"
    begin_case 'clean workspace passes: policy prose and spec metadata may name copyleft licences, isolation is skipped without a diff'
    run_gate gate_in "$dir"
    expect_exit 0
    expect_output 'dependencies: ok'
    expect_output 'notices: ok'
    expect_output 'spec-route: skipped'
    end_case

    dir="$(new_case dependency-copyleft)"
    add_dependency "$dir" gpl-dep 'GPL-3.0-or-later'
    commit_all "$dir" 'add a dependency under a copyleft licence'
    begin_case 'dependency under a copyleft licence is rejected and the crate is named'
    run_gate gate_in "$dir"
    expect_exit 1
    expect_output 'dependencies: FAIL'
    expect_output 'gpl-dep'
    end_case

    dir="$(new_case dependency-unlicensed)"
    add_dependency "$dir" unlicensed-dep ''
    commit_all "$dir" 'add a dependency without a licence'
    begin_case 'dependency without a licence expression is rejected and the crate is named'
    run_gate gate_in "$dir"
    expect_exit 1
    expect_output 'dependencies: FAIL'
    expect_output 'unlicensed-dep'
    end_case

    dir="$(new_case dependency-permissive)"
    add_dependency "$dir" permissive-dep '(MIT OR Apache-2.0) AND Unicode-DFS-2016'
    commit_all "$dir" 'add a dependency under a compound permissive licence'
    begin_case 'dependency under a compound permissive licence expression is accepted'
    run_gate gate_in "$dir"
    expect_exit 0
    expect_output 'dependencies: ok'
    end_case

    dir="$(new_case dependency-stale-lockfile)"
    add_dependency "$dir" permissive-dep 'MIT'
    sgit "$dir" checkout -q -- Cargo.lock
    commit_all "$dir" 'add a dependency without updating Cargo.lock'
    begin_case 'a lockfile out of step with the manifests is rejected and left untouched'
    run_gate gate_in "$dir"
    expect_exit 1
    expect_output 'dependencies: FAIL'
    if [[ -n "$(sgit "$dir" status --porcelain -- Cargo.lock)" ]]; then
        case_fail 'the gate rewrote Cargo.lock'
    fi
    end_case

    dir="$(new_case dependency-dev-only)"
    add_dev_dependency "$dir" dev-gpl-dep 'GPL-3.0-only'
    commit_all "$dir" 'add a dev-dependency under a copyleft licence'
    begin_case 'dev-dependency under a copyleft licence is rejected and the crate is named'
    run_gate gate_in "$dir"
    expect_exit 1
    expect_output 'dependencies: FAIL'
    expect_output 'dev-gpl-dep'
    end_case

    for identifier in GPL-3.0-or-later OSL-3.0 CERN-OHL-S-2.0 CERN-OHL-W-2.0; do
        dir="$(new_case "notice-spdx-${identifier}")"
        notice_spdx "${dir}/crate-a/src/lib.rs" "$identifier"
        commit_all "$dir" 'add a copyleft licence identifier'
        check_notice_case "$dir" "copyleft SPDX identifier ${identifier} in tracked source is rejected" \
            'spdx-declaration: crate-a/src/lib.rs:1:'
    done

    dir="$(new_case notice-boilerplate)"
    notice_fsf "${dir}/crate-a/src/notice.rs"
    commit_all "$dir" 'add a copyleft licence notice'
    begin_case 'copyleft licence notice text is rejected without an SPDX identifier'
    run_gate gate_in "$dir"
    expect_exit 1
    expect_output 'notices: FAIL copyleft-boilerplate: crate-a/src/notice.rs:2:'
    end_case

    dir="$(new_case notice-eclipse)"
    printf '// These files are made available under the terms of the Eclipse %s %s.\n' Public 'License 2.0' > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'the Eclipse Public License availability sentence is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    dir="$(new_case notice-tail)"
    notice_fsf_tail "${dir}/crate-a/src/tail.rs"
    commit_all "$dir" 'paste the tail of a copyleft licence notice'
    begin_case 'copyleft licence notice tail sentences are rejected on their own'
    run_gate gate_in "$dir"
    expect_exit 1
    expect_output 'notices: FAIL copyleft-boilerplate: crate-a/src/tail.rs:1:'
    end_case

    dir="$(new_case notice-licence-text)"
    licence_text "${dir}/COPYING"
    commit_all "$dir" 'add a copy of a copyleft licence'
    begin_case 'copyleft licence text is rejected'
    run_gate gate_in "$dir"
    expect_exit 1
    expect_output 'notices: FAIL copyleft-licence-text: COPYING:1:'
    end_case

    dir="$(new_case notice-field)"
    licence_field "${dir}/crate-a/src/lib.rs" '//!'
    commit_all "$dir" 'declare a copyleft licence outside the spec route'
    begin_case 'licence field naming a copyleft licence is rejected outside the spec route'
    run_gate gate_in "$dir"
    expect_exit 1
    expect_output 'notices: FAIL licence-field: crate-a/src/lib.rs:1:'
    end_case

    dir="$(new_case notice-field-lookalike)"
    licence_field "${dir}/docs/specs-notes.md" ''
    commit_all "$dir" 'declare a copyleft licence in a path that only starts like the spec route'
    begin_case 'licence field naming a copyleft licence is rejected in a path that merely starts with docs/specs'
    run_gate gate_in "$dir"
    expect_exit 1
    expect_output 'notices: FAIL licence-field: docs/specs-notes.md:1:'
    end_case

    dir="$(new_case notice-in-spec)"
    notice_fsf "${dir}/docs/specs/pasted.md"
    commit_all "$dir" 'paste a licence notice into a specification'
    begin_case 'copyleft licence notice text is rejected inside the spec route'
    run_gate gate_in "$dir"
    expect_exit 1
    expect_output 'notices: FAIL copyleft-boilerplate: docs/specs/pasted.md:2:'
    end_case

    dir="$(new_case spelled-out-metadata)"
    write_spec "${dir}/docs/specs/measurement.md" 'Mozilla Public License Version 2.0'
    commit_all "$dir" 'record the full source licence name'
    begin_case 'a spelled-out copyleft licence name in source metadata is accepted'
    run_gate gate_in "$dir"
    expect_exit 0
    expect_output 'notices: ok'
    end_case

    printf '# %s\n' 'Mozilla Public License Version 2.0' >> "${dir}/docs/specs/measurement.md"
    commit_all "$dir" 'paste a licence title below the metadata'
    begin_case 'a copied licence title in the same spec is rejected'
    run_gate gate_in "$dir"
    expect_exit 1
    expect_output 'notices: FAIL copyleft-licence-text: docs/specs/measurement.md:6:'
    end_case

    dir="$(new_case plain-declaration)"
    printf '// This file is licensed under %s.\n' GPL-3.0-only > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a plain file declaration naming a copyleft identifier is rejected' \
        'licensed-under: crate-a/src/lib.rs:1:'

    printf '/* This code is licensed under the %s. */\n' 'GNU Lesser General Public License' > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a plain code declaration naming a copyleft licence is rejected' \
        'licensed-under: crate-a/src/lib.rs:1:'

    printf '// This file is licensed under %s.\n' MIT > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a plain file declaration naming a permissive licence is accepted'

    printf '// This file is licensed under\n// the %s.\n' GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a declaration split across lines is accepted'

    printf '// This file is part of a project which is licensed under the %s.\n' GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a licence declaration in a relative clause is accepted'

    dir="$(new_case plain-declaration-in-spec)"
    printf 'Licensed under the %s, version 3.\n' 'GNU General Public License' > "${dir}/docs/specs/legacy.md"
    check_notice_case "$dir" 'a standalone copyleft declaration in a specification is rejected' \
        'licensed-under: docs/specs/legacy.md:1:'

    dir="$(new_case policy-with-declaration)"
    printf 'This library is licensed under %s. %s tools may be run as external programs.\n' MIT GPL >> "${dir}/CONTRIBUTING.md"
    check_notice_case "$dir" 'a separate sentence mentioning copyleft tools after a permissive declaration is accepted'

    dir="$(new_case policy-with-title)"
    printf '%s sources must go through the spec route.\n' 'Mozilla Public License Version 2.0' >> "${dir}/CONTRIBUTING.md"
    check_notice_case "$dir" 'policy prose starting with a licence title is accepted'

    dir="$(new_case compound-field)"
    printf '// %s: %s AND %s\n' License MIT GPL-3.0-only > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a copyleft licence after a permissive term in a non-spec licence field is rejected' \
        'licence-field: crate-a/src/lib.rs:1:'

    dir="$(new_case parenthesised-field)"
    printf '// %s: (%s)\n' License GPL-3.0-only > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a parenthesised copyleft licence in a non-spec licence field is rejected' \
        'licence-field: crate-a/src/lib.rs:1:'

    dir="$(new_case compound-field-in-spec)"
    write_spec "${dir}/docs/specs/measurement.md" 'MIT AND GPL-2.0-or-later'
    sgit "$dir" add -- docs/specs/measurement.md
    check_notice_case "$dir" 'a compound copyleft licence in spec-route source metadata is accepted'

    dir="$(new_case field-then-prose)"
    printf '// %s: MIT. %s tools may be run externally.\n' License GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a permissive licence field followed by a sentence about copyleft tools is accepted'

    dir="$(new_case policy-about-tool-licence)"
    printf 'Licensed under the %s, Qucs may be run as an external oracle.\n' GPL >> "${dir}/CONTRIBUTING.md"
    check_notice_case "$dir" 'policy prose naming an external tool'"'"'s licence is accepted'

    dir="$(new_case hardware-licence-field)"
    printf '// %s: %s\n' License CERN-OHL-S-2.0 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a reciprocal hardware licence in a non-spec licence field is rejected' \
        'licence-field: crate-a/src/lib.rs:1:'

    dir="$(new_case permissive-spdx)"
    notice_spdx "${dir}/crate-a/src/lib.rs" CERN-OHL-P-2.0
    check_notice_case "$dir" 'the permissive CERN identifier in a source file is accepted'

    dir="$(new_case spec-only)"
    write_spec "${dir}/docs/specs/touchstone.md" 'GPL-2.0-or-later'
    write_spec "${dir}/docs/specs/two ports.md" 'MIT'
    write_sources "${dir}/docs/sources.md"
    sgit "$dir" rm -q docs/specs/legacy.md
    commit_all "$dir" 'add a specification and the source log'
    begin_case 'spec-route pull request touching docs/specs/ and docs/sources.md only is accepted'
    run_gate gate_in "$dir" --base origin/main
    expect_exit 0
    expect_output 'notices: ok'
    expect_output 'spec-route: ok'
    end_case

    dir="$(new_case implementation-only)"
    change_implementation "$dir"
    commit_all "$dir" 'change the implementation'
    begin_case 'ordinary implementation pull request is accepted'
    run_gate gate_in "$dir" --base origin/main
    expect_exit 0
    expect_output 'spec-route: ok'
    reject_output 'spec-route: FAIL'
    end_case

    dir="$(new_case mixed)"
    write_spec "${dir}/docs/specs/touchstone.md" 'MIT'
    change_implementation "$dir"
    commit_all "$dir" 'mix a specification with implementation'
    begin_case 'mixed spec/code pull request is rejected and names the path outside the spec route'
    run_gate gate_in "$dir" --base origin/main
    expect_exit 1
    expect_output 'spec-route: FAIL'
    expect_output 'M crate-a/src/lib.rs'
    end_case

    dir="$(new_case mixed-control-characters)"
    spec_path=$'docs/specs/port\036name\nmeasurement.md'
    write_spec "${dir}/${spec_path}" 'MIT'
    printf 'pub fn measure() {}\n' > "${dir}/measurement.rs"
    commit_all "$dir" 'add an implementation and a spec with control characters in its name'
    begin_case 'a newline and a record separator in a filename preserve both paths of a mixed change'
    run_gate gate_in "$dir" --base main
    expect_exit 1
    expect_output 'spec-route: FAIL mixed change: 1 path(s)'
    expect_output 'and 1 outside it'
    printf -v quoted_path '%q' "$spec_path"
    expect_output "A ${quoted_path}"
    expect_output 'A measurement.rs'
    end_case

    sgit "$dir" config diff.orderFile missing-order-file
    begin_case 'a failed git diff is an environment error'
    run_gate gate_in "$dir" --base main
    expect_exit 2
    expect_output 'git diff failed'
    reject_output 'spec-route: ok'
    end_case

    dir="$(new_case mixed-deletion)"
    write_spec "${dir}/docs/specs/touchstone.md" 'MIT'
    sgit "$dir" rm -q crate-a/src/lib.rs
    commit_all "$dir" 'delete the implementation beside a specification'
    begin_case 'mixed change whose implementation path is deleted is rejected'
    run_gate gate_in "$dir" --base origin/main
    expect_exit 1
    expect_output 'spec-route: FAIL'
    expect_output 'D crate-a/src/lib.rs'
    end_case

    dir="$(new_case mixed-rename)"
    sgit "$dir" mv crate-a/src/lib.rs docs/specs/lib.rs
    commit_all "$dir" 'rename the implementation into docs/specs/'
    begin_case 'mixed change whose implementation path is renamed into docs/specs/ is rejected on both sides'
    if sgit "$dir" diff --name-only --find-renames origin/main | grep -qx 'crate-a/src/lib.rs'; then
        case_fail 'fixture no longer hides the old path from a rename-aware diff'
    fi
    run_gate gate_in "$dir" --base origin/main
    expect_exit 1
    expect_output 'spec-route: FAIL'
    expect_output 'D crate-a/src/lib.rs'
    expect_output 'A docs/specs/lib.rs'
    end_case

    dir="$(new_case mixed-lookalike)"
    write_spec "${dir}/docs/specs/touchstone.md" 'MIT'
    printf 'notes\n' > "${dir}/docs/specs-notes.md"
    commit_all "$dir" 'add a path that only starts like the spec route'
    begin_case 'a path that merely starts with docs/specs counts as outside the spec route'
    run_gate gate_in "$dir" --base origin/main
    expect_exit 1
    expect_output 'spec-route: FAIL'
    expect_output 'A docs/specs-notes.md'
    end_case

    dir="$(new_case mixed-without-diff)"
    write_spec "${dir}/docs/specs/touchstone.md" 'MIT'
    change_implementation "$dir"
    commit_all "$dir" 'mix a specification with implementation'
    begin_case 'path isolation is not applied when no pull request diff is given'
    run_gate gate_in "$dir"
    expect_exit 0
    expect_output 'spec-route: skipped'
    end_case

    dir="$(new_case moved-base-tip-implementation)"
    branch_against_moved_base "$dir" change_implementation change_specification
    begin_case 'unmerged branch, moved base: implementation change is diffed from the merge base and accepted'
    run_gate gate_in "$dir" --base main
    expect_exit 0
    expect_output 'spec-route: ok'
    reject_output 'docs/specs/touchstone.md'
    end_case

    dir="$(new_case moved-base-tip-specification)"
    branch_against_moved_base "$dir" change_specification change_implementation
    begin_case 'unmerged branch, moved base: spec-route change is diffed from the merge base and accepted'
    run_gate gate_in "$dir" --base main
    expect_exit 0
    expect_output 'spec-route: ok'
    reject_output 'crate-a/src/lib.rs'
    end_case

    dir="$(new_case moved-base-merge-implementation)"
    branch_against_moved_base "$dir" change_implementation change_specification
    sgit "$dir" checkout -q -b ci-merge main
    sgit "$dir" merge --quiet --no-ff feature
    begin_case 'test merge commit, moved base: implementation change is diffed from the merge base and accepted'
    run_gate gate_in "$dir" --base main --head feature
    expect_exit 0
    expect_output 'spec-route: ok'
    reject_output 'docs/specs/touchstone.md'
    end_case

    dir="$(new_case moved-base-merge-specification)"
    branch_against_moved_base "$dir" change_specification change_implementation
    sgit "$dir" checkout -q -b ci-merge main
    sgit "$dir" merge --quiet --no-ff feature
    begin_case 'test merge commit, moved base: spec-route change is diffed from the merge base and accepted'
    run_gate gate_in "$dir" --base main --head feature
    expect_exit 0
    expect_output 'spec-route: ok'
    reject_output 'crate-a/src/lib.rs'
    end_case

    dir="$(new_case mixed-merge-overlap)"
    branch_against_moved_base "$dir" change_specification change_implementation
    change_implementation "$dir"
    commit_all "$dir" 'make the same implementation edit on the feature branch'
    sgit "$dir" checkout -q -b ci-merge main
    sgit "$dir" merge --quiet --no-ff feature
    begin_case 'a test merge cannot hide a mixed PR when the base landed the same code edit'
    run_gate gate_in "$dir" --base main --head feature
    expect_exit 1
    expect_output 'spec-route: FAIL mixed change'
    expect_output 'M crate-a/src/lib.rs'
    end_case

    dir="$(new_case unknown-base)"
    begin_case 'unknown base reference is an error'
    run_gate gate_in "$dir" --base no-such-ref
    expect_exit 2
    end_case

    begin_case 'unknown PR head is an error'
    run_gate gate_in "$dir" --base main --head no-such-ref
    expect_exit 2
    expect_output 'cannot resolve head reference'
    end_case

    begin_case 'a head without a base is an error'
    run_gate gate_in "$dir" --head feature
    expect_exit 2
    expect_output '--head requires --base'
    end_case

    begin_case 'missing cargo-deny is an error'
    run_gate gate_with_missing_deny "$WORK/clean-workspace"
    expect_exit 2
    expect_output 'cargo-deny'
    end_case
}

status_before="$(checkout_status)"
build_base
run_cases
status_after="$(checkout_status)"
if [[ "$status_before" != "$status_after" ]]; then
    printf 'licence gate selftest: the checkout changed while the self-test ran\n' >&2
    exit 1
fi

if ((FAILED > 0)); then
    printf 'licence gate selftest: %d case(s) failed, %d passed\n' "$FAILED" "$PASSED" >&2
    exit 1
fi
printf 'licence gate selftest: %d cases passed\n' "$PASSED"
