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

Needs git, Perl, cargo and cargo-deny (or CARGO_DENY naming its binary). The scratch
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
    local dir spec_path quoted_path identifier prefix licence clause path verb subject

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

    dir="$(new_case explicit-declaration)"
    printf '// Licensed under the terms of the %s, version 3.\n' 'GNU General Public License' > "${dir}/crate-a/src/lib.rs"
    commit_all "$dir" 'add an explicit source licence declaration'
    begin_case 'an explicit copyleft licence declaration in a source header is rejected'
    run_gate gate_in "$dir"
    expect_exit 1
    expect_output 'notices: FAIL copyleft-boilerplate: crate-a/src/lib.rs:1:'
    end_case

    dir="$(new_case standalone-declaration)"
    printf 'Licensed under the %s, version 3.\n' 'GNU General Public License' > "${dir}/crate-a/LICENSE"
    sgit "$dir" add crate-a/LICENSE
    check_notice_case "$dir" 'a standalone declaration in a licence file is rejected' \
        'copyleft-boilerplate: crate-a/LICENSE:1:'

    printf 'Distributed under %s.\n' GPL-3.0-or-later > "${dir}/crate-a/LICENSE"
    check_notice_case "$dir" 'a standalone distribution declaration with an SPDX version is rejected' \
        'copyleft-boilerplate: crate-a/LICENSE:1:'

    dir="$(new_case declaration-with-continuation)"
    while IFS='|' read -r licence clause; do
        printf '// Licensed under %s, %s.\n' "$licence" "$clause" > "${dir}/crate-a/src/lib.rs"
        check_notice_case "$dir" "a declaration of ${licence} followed by '${clause}' is rejected" \
            'copyleft-boilerplate: crate-a/src/lib.rs:1:'
    done <<'EOF'
the GNU General Public License, version 3|as published by the Free Software Foundation
the GPL, version 3|and provided without warranty
the GPL v3|Copyright 2020 Example Corp
the GPL|with no warranty of any kind
the GPL-3.0-only|derived from an upstream project
the AGPL-3.0|Copyright 2021
the GNU General Public License, version 3|or (at your option) any later version
EOF

    for path in crate-a/LICENSE docs/specs/legacy.md; do
        dir="$(new_case "declaration-with-continuation-${path##*/}")"
        printf 'Licensed under the %s, version 3, as published by the Free Software Foundation.\n' \
            'GNU General Public License' > "${dir}/${path}"
        sgit "$dir" add -- "$path"
        check_notice_case "$dir" "a declaration with a publisher clause in ${path} is rejected" \
            "copyleft-boilerplate: ${path}:1:"
    done

    dir="$(new_case qualified-declaration)"
    printf '// Licensed under the %s (GPL), version 3 or later; see COPYING.\n' 'GNU General Public License' > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a source declaration with an abbreviation and licence details is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// Licensed under the %s as published by the Free Software Foundation.\n' 'GNU General Public License' > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a source declaration qualified by the licence publisher is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    dir="$(new_case wrapped-declaration)"
    printf '// This file is licensed under the terms of the\n// %s, version 3.\n' 'GNU General Public License' > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a copyleft declaration wrapped across source comment lines is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is distributed under the %s\n// License.\n' 'Mozilla Public' > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a copyleft licence name can wrap across comment lines' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    for clause in 'licensed under' 'distributed under' 'released under' 'available under' 'subject to' 'governed by'; do
        printf '// The contents of this file are\n// %s the %s.\n' "$clause" GPL > "${dir}/crate-a/src/lib.rs"
        check_notice_case "$dir" "the wrapped '${clause}' declaration applies to the file contents" \
            'copyleft-boilerplate: crate-a/src/lib.rs:1:'

        printf '// Portions of this file are\n// %s the %s.\n' "$clause" GPL > "${dir}/crate-a/src/lib.rs"
        check_notice_case "$dir" "the wrapped '${clause}' notice applies to portions of the file" \
            'copyleft-boilerplate: crate-a/src/lib.rs:2:'
    done

    printf '// All files in this directory are\n// %s under the %s.\n' distributed GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a wrapped directory-wide licence is reported on the licence line' \
        'copyleft-boilerplate: crate-a/src/lib.rs:2:'

    printf '// Generator\n// Licensed under the %s.\n' GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a tool heading can precede a standalone file licence' \
        'copyleft-boilerplate: crate-a/src/lib.rs:2:'

    printf '// This module is\n// %s under the %s.\n' licensed GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a wrapped declaration about this module is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// Generated\n// This source file is %s under the %s.\n' licensed GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a generated-file banner can precede a direct file declaration' \
        'copyleft-boilerplate: crate-a/src/lib.rs:2:'

    dir="$(new_case distribution-declaration)"
    printf '// This file is distributed under the terms of the %s, version 3.\n' 'GNU General Public License' > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a copyleft distribution declaration is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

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

    dir="$(new_case policy-bullet)"
    printf -- '- Licensed under the %s, Qucs may be run as an external oracle.\n' GPL >> "${dir}/CONTRIBUTING.md"
    check_notice_case "$dir" 'a policy bullet naming an external tool'"'"'s licence is accepted'

    dir="$(new_case external-tool-policy)"
    for prefix in '' '- '; do
        printf '%sLicensed under the %s, Qucs provides a reference implementation.\n' "$prefix" GPL > "${dir}/CONTRIBUTING.md"
        check_notice_case "$dir" "a policy line starting with '${prefix}Licensed under' may describe an external tool"
    done
    printf -- '- Distributed under the %s, version 3, the tool supplies test data.\n' 'GNU General Public License' > "${dir}/CONTRIBUTING.md"
    check_notice_case "$dir" 'a versioned licence in the introductory clause of a policy bullet is accepted'
    printf 'Licensed under the %s, as an external program Qucs can generate reference data.\n' GPL > "${dir}/CONTRIBUTING.md"
    check_notice_case "$dir" 'an external-tool sentence with an introductory as clause is accepted'

    dir="$(new_case policy-after-sentence)"
    printf 'Sources are never copied. Licensed under the %s, Qucs may be run as an external oracle.\n' GPL > "${dir}/CONTRIBUTING.md"
    check_notice_case "$dir" 'a declaration after a sentence boundary that introduces an external tool is accepted'

    dir="$(new_case policy-after-abbreviation)"
    for abbreviation in 'e.g.' 'i.e.'; do
        printf 'Sources are never copied, %s licensed under the %s.\n' "$abbreviation" GPL > "${dir}/CONTRIBUTING.md"
        check_notice_case "$dir" "a licence fragment after the abbreviation '${abbreviation}' is accepted"
    done

    dir="$(new_case policy-declaration-verbs)"
    while IFS='|' read -r verb particle; do
        printf '%s %s the %s, Qucs may be run as an external oracle.\n' "$verb" "$particle" GPL > "${dir}/CONTRIBUTING.md"
        check_notice_case "$dir" "a policy line starting with '${verb} ${particle} the GPL' may describe an external tool"
    done <<'EOF'
Released|under
Available|under
Subject|to
Governed|by
EOF

    dir="$(new_case declaration-after-copyright)"
    printf '// Copyright (C) 2020 Example Corp. Licensed under the %s.\n' AGPL-3.0 > "${dir}/crate-a/src/lib.rs"
    commit_all "$dir" 'add a licence declaration after a copyright notice'
    check_notice_case "$dir" 'a licence declaration after a copyright notice on the same line is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    dir="$(new_case declaration-after-copyright-version)"
    printf '// Copyright 2020 Foo Ltd.  Licensed under the %s, version 3.\n' 'GNU General Public License' > "${dir}/crate-a/src/lib.rs"
    commit_all "$dir" 'add a versioned licence declaration after a copyright notice'
    check_notice_case "$dir" 'a versioned licence declaration after a copyright notice on the same line is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    dir="$(new_case release-declaration)"
    printf '// Released under the %s, version 3.\n' 'GNU General Public License' > "${dir}/crate-a/src/lib.rs"
    commit_all "$dir" 'add a release declaration'
    check_notice_case "$dir" 'a release declaration in a source header is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    dir="$(new_case availability-declaration)"
    printf '// This file is available under the %s licence.\n' GPL-3.0-only > "${dir}/crate-a/src/lib.rs"
    commit_all "$dir" 'add an availability declaration'
    check_notice_case "$dir" 'an availability declaration in a source header is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    dir="$(new_case subject-to-declaration)"
    printf '// Use of this file is subject to the %s v2.\n' 'GNU General Public License' > "${dir}/crate-a/src/lib.rs"
    commit_all "$dir" 'add a declaration that use of the file is subject to a copyleft licence'
    check_notice_case "$dir" 'a declaration that use of a file is subject to a copyleft licence is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    dir="$(new_case governed-by-declaration)"
    printf '// Governed by the terms of the %s, version 3.\n' 'GNU General Public License' > "${dir}/crate-a/src/lib.rs"
    commit_all "$dir" 'add a declaration that the file is governed by copyleft terms'
    check_notice_case "$dir" 'a declaration that a file is governed by the terms of a copyleft licence is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    dir="$(new_case source-code-declaration)"
    printf '// Use of this %s is %s the terms of the %s, v. 2.0.\n' 'source code' 'governed by' 'Mozilla Public License' > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a source code header governed by the terms of a copyleft licence is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// Use of this %s is %s the %s licence that can be found in the LICENSE file.\n' 'source code' 'governed by' MPL-2.0 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a source code header governed by a copyleft licence identifier is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    dir="$(new_case dual-licence-declaration)"
    printf '// This file is %s under MIT or %s.\n' dual-licensed GPL-3.0 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a dual licence declaration with a hyphen and a copyleft alternative is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is %s under either MIT or %s.\n' 'dual licensed' GPL-3.0 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a dual licence declaration with a copyleft alternative is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is %s under MIT or %s.\n' dual-licensed Apache-2.0 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a dual licence declaration naming permissive licences only is accepted'

    for subject in 'This source file is licensed' 'This file is dual-licensed' 'Copyright 2020 X. The file is licensed'; do
        printf '// %s under the %s MIT license.\n' "$subject" GPL-compatible > "${dir}/crate-a/src/lib.rs"
        check_notice_case "$dir" "a compatibility adjective in '${subject}' qualifies the MIT licence"
    done

    printf '// This file is %s under Apache-2.0 or the %s MIT license.\n' dual-licensed GPL-3.0-compatible > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a versioned compatibility adjective on the second permissive alternative is accepted'

    printf '// This file is %s under the %s MIT license or the %s.\n' dual-licensed GPL-compatible LGPL-3.0 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a compatibility adjective on MIT preserves a later copyleft alternative' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    dir="$(new_case file-subject-after-copyright)"
    printf '// Copyright 2020 X. The file is %s under the %s.\n' licensed GPL-3.0 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a file named as the subject after a copyright notice is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// Copyright 2020 X. The source file is %s under the %s.\n' licensed GPL-3.0 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a source file named as the subject after a copyright notice is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '/*\n * Copyright 2020 X. The source code is %s under the %s.\n */\n' licensed GPL-3.0 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a copyright notice on a block comment line can introduce a file declaration' \
        'copyleft-boilerplate: crate-a/src/lib.rs:2:'

    dir="$(new_case tool-subject)"
    printf '// Copyright 2020 X. %s is licensed under the %s.\n' Qucs GPL > "${dir}/CONTRIBUTING.md"
    check_notice_case "$dir" 'an external tool named as the subject after a copyright notice is accepted'

    printf '// Copyright 2020 X. The program is %s under the %s, as an external oracle.\n' licensed GPL > "${dir}/CONTRIBUTING.md"
    check_notice_case "$dir" 'a program named as the subject after a copyright notice may describe an external tool'

    printf '%s is licensed under the %s.\n' Qucs GPL > "${dir}/CONTRIBUTING.md"
    check_notice_case "$dir" 'an external tool named as the subject of a licence sentence is accepted'

    dir="$(new_case tool-copyright-attribution)"
    printf 'External reference tool: Qucs (copyright 2020 the Qucs team), licensed under the %s.\n' GPL > "${dir}/docs/specs/oracle.md"
    sgit "$dir" add docs/specs/oracle.md
    check_notice_case "$dir" 'a parenthesised external tool copyright attribution before a licence clause is accepted'

    printf 'Qucs ships a reference data file (copyright 2020 the Qucs team). The file is licensed under the %s.\n' GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a parenthesised external file copyright attribution before a file subject is accepted'

    printf 'Copyright 2020 X; tests use Qucs, licensed under the %s.\n' GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a tool licence in a separate clause after a copyright notice is accepted'

    printf 'Copyright 2020 X; Qucs ships a reference data file. The file is licensed under the %s.\n' GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a file subject introduced by an external tool after a copyright notice is accepted'

    printf 'This file is part of the test harness for %s-licensed tools.\n' GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a licence adjective describing external tools used by the test harness is accepted'

    printf 'This file is part of the test harness for %s-licensed\ntools.\n' GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'wrapping before the external tool noun preserves its attribution'

    printf 'The external reference tool Qucs is\n%s-licensed.\n' GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'wrapping after the external tool subject preserves its attribution'

    while IFS='|' read -r verb licence; do
        printf 'The external simulator is\n%s under %s.\n' "$verb" "$licence" > "${dir}/docs/specs/oracle.md"
        check_notice_case "$dir" "a wrapped '${verb}' clause describes the external simulator"

        printf '// This file is\n// %s under %s.\n' "$verb" "$licence" > "${dir}/docs/specs/oracle.md"
        check_notice_case "$dir" "a wrapped '${verb}' file declaration is rejected at its subject" \
            'copyleft-boilerplate: docs/specs/oracle.md:1:'
    done <<'EOF'
dual-licensed|MIT or GPL-3.0
tri-licensed|MIT or GPL-3.0
made available|the GPL
EOF

    for subject in 'this module' 'this script' 'this source file' 'this source code'; do
        printf 'The compiler for %s is %s under the %s.\n' "$subject" licensed GPL > "${dir}/docs/specs/oracle.md"
        check_notice_case "$dir" "the compiler for ${subject} can declare its licence"

        printf '%s is %s under the %s.\n' "${subject^}" licensed GPL > "${dir}/docs/specs/oracle.md"
        check_notice_case "$dir" "a direct declaration about ${subject} is rejected" \
            'copyleft-boilerplate: docs/specs/oracle.md:1:'
    done

    printf 'The compiler for\nthis module is\n%s under the %s.\n' licensed GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'wrapping the compiler attribution preserves its subject'

    printf 'The build system that processes this script is %s under the %s.\n' licensed GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a script used as a verb object does not declare its licence'

    printf 'The build system that processes\nthis script is %s under the %s.\n' licensed GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'wrapping before the script object preserves the build system attribution'

    printf 'The parser for this file is %s under MIT or %s.\n' dual-licensed GPL-3.0 > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a dual licence can describe the parser for the file'

    printf 'The build system that processes\nthis script is\n%s under the %s.\n' licensed GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a second wrap before the licence verb still describes the build system'

    printf 'The tool that reads this file is %s under MIT or %s.\n' dual-licensed GPL-3.0 > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a dual licence can describe the tool that reads the file'

    printf 'The tool that reads\nthis script is %s under the %s.\n' licensed GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'wrapping before the script object preserves the reader attribution'

    printf 'The tool bundled with this file is %s under MIT or %s.\n' dual-licensed GPL-3.0 > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a dual licence requires the file phrase to begin a clause'

    printf 'The compiler for this module is %s under the %s. This module is %s under the %s.\n' \
        licensed MIT licensed GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a new sentence can declare the module licence after a compiler attribution' \
        'copyleft-boilerplate: docs/specs/oracle.md:1:'

    for subject in 'this source file' 'this source code'; do
        printf 'The simulator that generated %s is %s under the %s.\n' "$subject" licensed GPL > "${dir}/docs/specs/oracle.md"
        check_notice_case "$dir" "the simulator that generated ${subject} can declare its own licence"

        printf 'The generator that produced\n%s is\n%s under MIT or %s.\n' "$subject" dual-licensed GPL-3.0 > "${dir}/docs/specs/oracle.md"
        check_notice_case "$dir" "a wrapped dual licence describes the generator of ${subject}"

        printf 'The simulator that generated %s is %s under the %s.\nBut %s is %s under MIT or %s.\n' \
            "$subject" licensed GPL "$subject" dual-licensed GPL-3.0 > "${dir}/docs/specs/oracle.md"
        check_notice_case "$dir" "a subsequent declaration about ${subject} is rejected" \
            'copyleft-boilerplate: docs/specs/oracle.md:2:'
    done

    printf 'The tool used to generate this source file is %s under the %s.\n' licensed GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'an infinitive identifies the generated file as the tool output'

    printf 'The spec uses a simulator made\navailable under the %s.\n' GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a wrap inside a compound licence verb preserves the simulator attribution'

    printf '// This file is dual-\n// licensed under MIT or %s.\n' GPL-3.0 > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a wrap inside a dual-licence declaration still reports the file subject' \
        'copyleft-boilerplate: docs/specs/oracle.md:1:'

    printf 'The external simulator is\nlicensed under the %s.\n' GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a bare licence verb after a wrapped simulator subject stays an attribution'

    printf 'The spec describes a simulator.\n%s under the %s.\n' 'Made available' GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a completed sentence can precede a standalone licence notice on the next line' \
        'copyleft-boilerplate: docs/specs/oracle.md:2:'

    printf 'This file is part of the test harness; Qucs is %s-licensed.\n' GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a change of subject ends the declaration about the file'

    printf 'This file is part of the test harness; Qucs is %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a licence verb after a change to a tool subject is accepted'

    printf 'This file is part of the test harness for Qucs, which is %s-licensed.\n' GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a relative clause about an external tool used by the harness is accepted'

    printf 'This source file is part of the test harness for Qucs, which is %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a relative clause licence about an external tool used by the harness is accepted'

    printf 'This source file is part of the test harness for Qucs, a simulator %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'an appositive licence clause about an external tool is accepted'

    printf 'This source file is part of a GUI for Qucs, a simulator %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'an appositive describes the simulator used by a GUI'

    printf 'This source file is part of a GUI for Qucs, which is %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a relative clause describes the simulator used by a GUI'

    printf 'This source file is part of a GUI for Qucs; it is %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a pronoun can refer to the simulator used by a GUI'

    printf 'This source file is part of the GUI for Qucs (which is %s under the GPL).\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a parenthesised relative clause can describe an external simulator'

    printf 'This source file is part of Foo, a GUI for Qucs %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'an appositive describing the parent can introduce a separately licensed tool'

    printf 'This source file is part of Foo, an MIT-licensed project built on a simulator %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a simulator used by the parent project can carry its own licence'

    printf 'This source file is part of Foo, a project not %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a negated licence in an appositive is accepted'

    printf 'This source file is part of Foo, a project %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'an affirmative licence in the same appositive is rejected' \
        'copyleft-boilerplate: docs/specs/oracle.md:1:'

    printf 'This source file is part of a wrapper around Qucs, which is %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a relative clause describing the tool wrapped by the parent is accepted'

    printf 'This source file is part of a wrapper around Qucs, a simulator %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'an appositive licence clause describing the wrapped tool is accepted'

    printf 'This source file is part of the test harness using Qucs, which is %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a relative clause about a tool used by the harness is accepted'

    printf 'This source file is part of the test harness using Qucs, a simulator %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'an appositive clause about a tool used by the harness is accepted'

    printf 'This source file is part of the integration tests against Qucs, which is %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a relative clause can describe the external tool tested against'

    printf 'This source file is part of the integration tests against Qucs, a simulator %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'an appositive can describe the external tool tested against'

    printf 'This source file is part of the integration tests against Qucs (it is %s under the GPL).\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a parenthesised pronoun can refer to the external tool tested against'

    for modifier in with via; do
        printf 'This source file is part of the test harness %s Qucs, which is %s under the GPL.\n' "$modifier" licensed > "${dir}/docs/specs/oracle.md"
        check_notice_case "$dir" "a tool attribution introduced by ${modifier} is accepted"
    done

    printf 'This source file is part of the test harness using\nQucs, which is %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'wrapping a tool modifier preserves its attribution'

    printf 'This source file is part of the test harness using Qucs, and Qucs is %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a coordinated clause with an external tool subject is accepted'

    printf 'This source file is part of a GUI for Qucs, and it is %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a coordinated pronoun after a tool modifier can refer to the tool'

    printf 'This source file is part of the test harness for an external simulator that runs on Linux and is %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'coordinated predicates in a relative clause describe the external simulator'

    printf 'This source file is part of the test harness for a simulator which runs on Linux\nand is %s-licensed.\n' GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a wrapped coordinated licence adjective in a relative clause describes the external simulator'

    printf 'This source file is part of Foo, which is a test harness for tools %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a descriptive parent clause can introduce tools with their own licence'

    printf 'This source file is part of a project which is MIT-licensed and uses a tool %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a permissively licensed parent can use a copyleft tool'

    printf 'This source file is part of a project which is not %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'an explicitly negated parent licence is accepted'

    printf 'This source file is part of an MIT-licensed project and uses a tool %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a direct parent description cannot consume a conjunction before a tool licence'

    printf 'This source file is part of a project not %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a direct parent description cannot consume a negation'

    printf 'This source file is part of the test harness for Qucs; it is %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a pronoun after a tool modifier can refer to the external tool'

    printf 'This file is part of the test harness for Qucs: it is %s under the %s.\n' licensed GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a colon before a pronoun preserves its possible tool antecedent'

    printf 'This file is part of Foo: Qucs may be %s under the %s.\n' distributed GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a named tool after a colon can have its own distribution terms'

    printf 'This file is part of Foo and may not be %s under the %s.\n' distributed GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a negated modal does not declare a distribution licence'

    printf 'This file is part of Foo and is not separately %s under the %s.\n' licensed GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a negated separate licence does not declare the file licence'

    while IFS= read -r clause; do
        printf '// This file is part of %s under the %s.\n' "$clause" GPL > "${dir}/crate-a/src/lib.rs"
        check_notice_case "$dir" "an affirmative modifier before 'be' in '${clause}' still declares a licence" \
            'copyleft-boilerplate: crate-a/src/lib.rs:1:'
    done <<EOF2
Foo and may also be distributed
Foo, which may also be distributed
Foo; it may also be distributed
Foo; the file may also be distributed
EOF2

    printf '// This file is part of Foo and may also not be %s under the %s.\n' distributed GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a modifier before a negated modal does not declare a distribution licence'

    while IFS= read -r clause; do
        for verb in uses runs; do
            printf 'This source file is part of the test harness and %s Qucs%s\n' "$verb" "$clause" > "${dir}/docs/specs/oracle.md"
            check_notice_case "$dir" "a second verb keeps the licence with the tool in '${verb} Qucs${clause}'"
        done
    done <<EOF2
, which is licensed under the GPL.
 (which is licensed under the GPL).
 (it is licensed under the GPL).
; it is licensed under the GPL.
, and it is licensed under the GPL.
, a simulator licensed under the GPL.
EOF2

    for action in 'and runs Qucs' 'and can run Qucs' 'and launched Qucs' 'and depends on Qucs' \
        'or runs an external tool' 'and invokes ngspice' 'and runs gcc' 'and runs ngspice' \
        'and called gcc' 'and can run ngspice' 'and depends on gcc' 'and wraps Qucs' \
        'and loads Qucs' 'but not Qucs'; do
        printf 'This source file is part of the build and test suite %s, which is %s under the GPL.\n' "$action" licensed > "${dir}/docs/specs/oracle.md"
        check_notice_case "$dir" "a compound parent can be followed by a tool attribution after '${action}'"
    done

    while IFS= read -r action; do
        printf 'This source file is part of the test harness and %s, which is %s under the GPL.\n' \
            "$action" licensed > "${dir}/docs/specs/oracle.md"
        check_notice_case "$dir" "the command in '$action' retains its own licence attribution"
    done <<'EOF'
runs gcc
runs `gcc`
runs `ngspice`
runs ``gcc -v``
runs `gcc`, version 2
links to Qucs
linked against ngspice
can link to `gcc`
EOF

    printf 'This source file is part of the test harness and runs embedded simulators, which are %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a coordinated action can introduce a described group of tools'

    printf 'This source file is part of Foo and Qucs has been %s under the GPL.\n' released > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a new subject can have a separate perfect-tense licence'

    printf 'This file is part of Foo, which has not been %s under the GPL.\n' released > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a negated perfect-tense predicate does not declare a licence'

    printf 'This source file is part of the harness but calls Qucs; it was %s under the GPL.\n' released > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a tool introduced by a contrasting action can have a past-tense licence'

    printf 'This source file is part of Foo and Qucs is %s under the GPL.\n' licensed > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a coordinated clause with a new subject stays a tool attribution without a comma'

    printf '%s-licensed\ntools generate the reference data.\n' GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'a licence adjective at the start of a paragraph can modify a noun on the next line'

    printf 'This file is part of the test harness for %s-licensed and MIT-licensed tools.\n' GPL > "${dir}/docs/specs/oracle.md"
    check_notice_case "$dir" 'coordinated licence adjectives describing external tools are accepted'

    dir="$(new_case part-of-declaration)"
    while IFS= read -r clause; do
        printf '// This file is part of %s %s under the GPL.\n' "$clause" licensed > "${dir}/crate-a/src/lib.rs"
        check_notice_case "$dir" "the file or parent declares its licence after '$clause'" \
            'copyleft-boilerplate: crate-a/src/lib.rs:1:'
    done <<'EOF'
Foo, version 2, and is
Foo, version 2, which is
Foo, version 2.1.0-rc.1, and is
Git for Windows, v2.1, which is
the harness and runs `gcc`, and is
EOF

    printf '// This %s is part of Foo, which is %s under the %s, version 3.\n' 'source file' licensed 'GNU General Public License' > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a source file declared part of a project licensed under a copyleft licence is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo (which is %s under the %s).\n' licensed GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a parenthesised relative clause declares the parent licence' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    while IFS= read -r clause; do
        printf '// This file is part of %s\n' "$clause" > "${dir}/crate-a/src/lib.rs"
        check_notice_case "$dir" "a compound parent retains its licence in '${clause}'" \
            'copyleft-boilerplate: crate-a/src/lib.rs:1:'
    done <<'EOF'
the build and test suite, which is licensed under the GPL.
the build and test suite (which is licensed under the GPL).
the build and test suite (it is licensed under the GPL).
the build and test suite; it is licensed under the GPL.
the build and test suite, and it is licensed under the GPL.
the build and test suite, licensed under the GPL.
the inputs and outputs module, which is licensed under the GPL.
the build or test suite, a project licensed under the GPL.
the small but comprehensive test suite, which is licensed under the GPL.
the desktop and embedded Linux project, which is licensed under the GPL.
the desktop and embedded Linux project (it is licensed under the GPL).
the desktop and embedded Linux project, licensed under the GPL.
the desktop and distributed Linux project, which is licensed under the GPL.
the drivers and utilities Linux project, which is licensed under the GPL.
the tests and runs module, which is licensed under the GPL.
the API and calls subsystem, which is licensed under the GPL.
the new and used equipment library, which is licensed under the GPL.
EOF

    printf '// This file is part of Foo (which is %s-licensed).\n' GPLv3 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a licence adjective can end a parenthesised relative clause' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo, which is %s-licensed.\n' GPLv3 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a licence adjective declaring the named parent project licence is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of GNU Emacs, which is %s under the %s.\n' licensed GPL-3.0 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a relative clause declaring a multi-word parent project licence is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Git for Windows, which is %s under the %s.\n' licensed GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a relative clause can declare the licence of a parent whose name contains a preposition' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Git for Windows, a project %s under the %s.\n' licensed GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'an appositive clause can declare the licence of a parent whose name contains a preposition' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of the Git for Windows project, which is %s under the %s.\n' licensed GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a definite article can introduce an explicitly named parent project' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Git for Windows; it is %s under the %s.\n' licensed GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a pronoun can refer to the file or a parent whose name contains a preposition' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo, free software %s under the %s.\n' distributed GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'free software after a project name declares the parent licence' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo, free and open source software %s under the %s.\n' licensed GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a compound modifier can describe software after a project name' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo, which is free software %s under the %s.\n' licensed GPL-3.0 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a descriptive relative clause still declares the parent licence' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo, which is free and open source software %s under the %s.\n' licensed GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'free and open source describes the parent carrying the licence' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of a free and open source project %s under the GPL.\n' licensed > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'free and open source also describes a directly licensed parent' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo, which is not MIT-licensed but is %s under the %s.\n' licensed GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a parent can deny one licence and declare another' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo which is a library\n// %s under the %s.\n' distributed GPL-3.0 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a restrictive relative clause still declares the parent licence' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo, which is free software, and is %s-licensed.\n' GPLv3 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a coordinated licence adjective still declares the parent licence' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo, which is free software, %s under the %s.\n' licensed GPL-3.0 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a licence clause following a parent description and comma is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo that runs on Linux and is %s under the %s.\n' licensed GPL-3.0 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'coordinated predicates in a relative clause can declare a direct parent licence' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of GNU\n// Emacs, which is %s-licensed.\n' GPLv3 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a licence adjective declaring a wrapped parent project licence is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo, a library %s under the %s.\n' licensed GPL-3.0 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'an appositive licence clause about the parent project is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo, and is %s under the %s.\n' licensed GPL-3.0 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a coordinated predicate declaring the file licence is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo and is also %s under the %s.\n' licensed GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a coordinated predicate with a licence adverb still declares the file licence' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    while IFS= read -r clause; do
        printf '// This file is part of %s under the terms of the %s.\n' "$clause" 'GNU General Public License' > "${dir}/crate-a/src/lib.rs"
        check_notice_case "$dir" "the membership clause '${clause}' introduces a file or parent licence" \
            'copyleft-boilerplate: crate-a/src/lib.rs:1:'
    done <<'EOF'
Foo and may be distributed
Foo and is free software distributed
Foo and is free and open source software released
Foo and is therefore licensed
Foo and was released
Foo and has been released
Foo, which has been released
Foo; it has been released
Foo; the file has been released
Foo, which had also been released
Foo; it may also have been released
the integration tests, which were released
Research and Development, which has been released
a free and open source project, which was released
Foo, which may be distributed
Foo: licensed
Foo: it is licensed
EOF

    printf '// This file is part of an MIT-licensed project but is separately %s under the %s.\n' licensed GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a coordinated predicate can declare a separate file licence' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo and is itself %s under the %s.\n' licensed GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'an intensifier can identify the file in a coordinated licence declaration' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo; the file itself is separately %s under the %s.\n' licensed GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'an explicit subject after a semicolon can declare a separate file licence' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo (it is %s under the %s).\n' licensed GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a parenthesised pronoun can declare a file or direct parent licence' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of the integration tests against Qucs and is itself separately %s under the %s.\n' licensed GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a coordinated declaration can return to the file after mentioning an external tool' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo, and is made available under the %s.\n' GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a coordinated predicate with made available declares the file licence' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of GNU Emacs\n// and is %s-licensed.\n' GPLv3 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a wrapped coordinated predicate still declares the file licence' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This source file is part of the test harness using Qucs, and is %s under the %s.\n' licensed GPL-3.0 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a coordinated file predicate after a tool modifier is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo; %s under the %s-3.0.\n' licensed GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a licence verb after a semicolon still declares the file licence' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo; the file itself is %s under the %s.\n' licensed GPL-3.0 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'an explicit file subject after a semicolon declares the file licence' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo; it is %s under the %s.\n' licensed GPL-3.0 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a pronoun after a semicolon resumes the file declaration' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo, and it is %s under the %s.\n' licensed GPL > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a coordinated pronoun resumes the file declaration' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of Foo; it is %s-licensed.\n' GPLv3 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a pronoun can introduce a licence adjective after a semicolon' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is part of the test harness for Qucs; the source code is %s-licensed.\n' GPLv3 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'an explicit file subject can declare its licence after mentioning a tool' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    dir="$(new_case declaration-after-copyright-comma)"
    printf '// Copyright 2020 X, %s under the %s, version 3.\n' Licensed 'GNU General Public License' > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a licence declaration after a copyright notice and a comma is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// Copyright 2020 X \xe2\x80\x94 %s under the %s, version 3.\n' Licensed 'GNU General Public License' > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a licence declaration after a copyright notice and a dash is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    dir="$(new_case licence-adjective-after-copyright)"
    printf '// Copyright 2020 X. %s-licensed.\n' GPLv3 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a copyleft licence used as a postpositive adjective after a copyright notice is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// Copyright 2019, 2020 X.\n// %s-licensed.\n' GPLv3 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a standalone licence adjective below a copyright line is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:2:'

    printf '// This file is %s-licensed.\n' GPLv3 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a copyleft licence adjective declaring the file licence is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// This file is\n// %s-licensed.\n' GPLv3 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a wrapped licence adjective still declares the file licence' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '/*\n * %s-licensed\n */\n' GPLv3 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a standalone licence adjective in a comment header is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:2:'

    dir="$(new_case hereby-declaration)"
    printf '// Copyright 2020 X. This file is %s %s under the %s.\n' hereby licensed GPL-3.0 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a declaration introduced by hereby is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    dir="$(new_case lesser-licence-after-copyright)"
    printf '// Copyright 2020 X. This file is %s under the %s, version 3.\n' licensed 'GNU Lesser General Public License' > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a file declared under the GNU Lesser General Public License is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    printf '// These files are made available under the terms of the Eclipse %s %s.\n' Public 'License 2.0' > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'the Eclipse Public License availability sentence is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

    dir="$(new_case alternative-licences)"
    printf '// This file is part of a library licensed under either MIT or %s.\n' OSL-3.0 > "${dir}/crate-a/src/lib.rs"
    check_notice_case "$dir" 'a copyleft alternative in an explicit source declaration is rejected' \
        'copyleft-boilerplate: crate-a/src/lib.rs:1:'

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
