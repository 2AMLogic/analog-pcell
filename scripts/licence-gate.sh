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
      Reject copyleft licence declarations (SPDX or prose), notice
      boilerplate and copied copyleft licence text in tracked files using Perl
      and Git. Also reject a Licence: or License: field naming a copyleft
      licence outside the spec route. Prose and spec source metadata may name
      licences.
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
readonly -a NOTICE_RULES=(
    $'spdx-declaration\tall\ti\t'"SPDX-License-Identifier:.*${COPYLEFT}"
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

# git grep selects tracked text files. Inspect each candidate separately so a
# declaration can wrap across comment lines without crossing a file boundary.
scan_declarations() (
    cd "$ROOT" || exit 2
    # Short identifiers fit on one line. The long names in COPYLEFT that can
    # wrap across comment lines all contain the word "licence" or "license".
    { git grep -Iilz -E "${COPYLEFT}|licen[cs]e" -- . ":(exclude)${SELF}" || [[ $? == 1 ]]; } |
        perl -0 -e '
            use strict;
            use warnings;
            my ($mark, $name) = @ARGV;
            # Whitespace between words can include a continued source comment.
            my $gap = qr/(?:\h+|\h*\r?\n\h*(?:\/\/[\/!]?|\*|\#|;|--)?\h*)/;
            $name =~ s/ /$gap/g;
            # A copyright notice at the start of a line (after comment marks)
            # can introduce a licence declaration about the scanned file.
            # In-line copyright attributions may describe external tools.
            # The dashes are the UTF-8 em and en dashes. Bounded gaps keep
            # a long line mentioning a copyright year from being rescanned.
            my $separator = qr/[.,;:]|(?:-|\xE2\x80[\x93\x94])(?=\h)/;
            # Stop at the first clause boundary, even if a later clause
            # contains another separator and a licence. Keep hyphenated names.
            my $copyright_char = qr/(?!$separator)[^.!?\r\n]/;
            my $copyright = qr{
                ${mark}\bcopyright\b ${copyright_char}{0,12}? \d{4}(?:,\h*\d{4})* ${copyright_char}{0,80}?
                (?: $separator\h+ | $separator?\h*\r?\n\K$mark )
            }imx;
            # A copyright notice can introduce a definite file or source-code
            # subject. A subject such as "the program" may name an external tool.
            my $file_noun = qr/(?:source${gap})?(?:file|code)(?:${gap}itself)?/i;
            # Positive modifiers may be combined, as in "is itself separately
            # licensed". Negation and changes of subject end the predicate.
            my $modifiers = qr/(?:(?:hereby|also|therefore|itself|separately|independently)${gap})*/i;
            my $predicate = qr/${gap}is${gap}$modifiers/i;
            my $bare_noun = qr/(?:file|program|software|library|package|code|work|document)/i;
            my $bare_subject = qr/\bthis${gap}$bare_noun${gap}is${gap}/i;
            my $artifact = qr{
                \bthis${gap}(?:source${gap})?(?:$bare_noun|module|script)\b
            }ix;
            # A new subject can start a line or a clause. In running prose
            # "this module" may instead be the object of a verb or preposition.
            my $clause_start = qr{ $mark | (?<=[.,;:!?])\h+ | \b(?:and|but)$gap }imx;
            my $subject = qr{
                (?: $clause_start (?:use${gap}of${gap})? $artifact
                    | $copyright (?: $artifact | \bthe${gap}$file_noun )
                ) $predicate
                | $clause_start (?:the$gap)? contents${gap}of${gap}$artifact ${gap}are${gap}$modifiers
            }ix;
            # A tool can generate or read the file. The artifact is then
            # the object of a relative clause or infinitive, even across lines.
            my $tool_object = qr{
                \b(?:that|which|who|to) $gap (?: (?:has|had) $gap )? (?:[\w-]+ly $gap)*
                (?: (?:generat|produc|creat)(?:e[ds]?|ing) | emit(?:s|ted|ting)? | writ(?:es?|ing) | wrote
                    | process(?:es|ed|ing)? | read(?:s|ing)? )
                $gap $artifact
            }ix;
            my $verb_prefix = qr{
                (?:dual|tri)(?:[-\h]+|-?$gap)(?=licen[cs]ed\b) | made$gap(?=available\b)
            }ix;
            # In "GPL-compatible MIT or LGPL", MIT is the first option.
            # A version or SPDX suffix may precede "-compatible".
            my $compatibility_suffix = qr/[\w.+-]*-compatible\b/i;
            my $option_prefix = qr{
                (?:(?:the|a)$gap)? (?:(?:GNU$gap)? $name $compatibility_suffix $gap)?
            }ix;
            my $basic_terms = qr{
                (?:
                    (?:licen[cs]ed|distributed|released|available)${gap}under
                    | subject${gap}to
                    | governed${gap}by
                )${gap}
                (?:the${gap})? (?:terms${gap}(?:and${gap}conditions${gap})?of${gap})?
                (?:version${gap}\d+(?:\.\d+)*${gap}of${gap})?
                (?:(?:either|both)${gap})?
                (?: $option_prefix [\w+-]+(?:\.[\w+-]+)* (?:${gap}Licen[cs]e)? ${gap}(?:or|and)${gap} )*
                $option_prefix (?:GNU${gap})? $name (?!$compatibility_suffix)
            }ix;
            my $terms = qr/(?:$verb_prefix)?$basic_terms/;
            # Keep a tool and its licence together across a soft wrap. A
            # copula alone cannot identify the subject of the following line.
            my $tool_phrase = qr{
                (?: (?:an?|the)$gap )? (?:(?:external|reference)$gap)*
                (?:compiler|generator|parser|simulator|tool|build$gap system)s?\b
                (?: \h+ (?-i:[A-Z][\w-]*) )?
                (?: $gap (?: for $gap $artifact | (?:used $gap)? $tool_object ) )?
            }ix;
            my $tool_attribution = qr{
                (?: $clause_start $tool_phrase $gap (?:is|are|was|were) $gap $modifiers
                    | \b(?:uses?|using)$gap $tool_phrase $gap
                ) $terms
            }ix;
            # A comma can introduce the subject of an external-tool sentence.
            # Match only notice clauses that qualify the implicit declaration.
            my $continuation = qr{
                (?:and${gap}(?:is${gap})?)?
                (?:
                    as${gap}(?:published|issued|released)${gap}by
                    | (?:provided${gap})?(?:with${gap}no|without)${gap}(?:any${gap})?warranty
                    | derived${gap}from
                    | copyright${gap}(?:\(c\)${gap})?\d{4}
                    | or${gap}(?:\(at${gap}your${gap}option\)${gap})?(?:any${gap})?later${gap}version
                    | see
                )\b
            }ix;
            my $clause_end = qr{[.!?](?!\w) | ; | ,(?:$gap)?$continuation}ix;
            my $notice_end = qr{\h*(?:$clause_end | (?:\*/|-->)?\h*\r?$)}mx;
            # Without an explicit subject or copyright, an adjective must
            # start a paragraph. A soft wrap can put its subject on the
            # preceding line or the noun it modifies on the following line.
            my $paragraph_start = qr/(?:\A|$mark\r?\n)\K$mark/m;
            my $licence_adjective = qr{
                $name(?:v\.?\d+(?:\.\d+)*)?(?:[-.]\w+)*[-\h]+licen[cs]ed
            }ix;
            my $adjective = qr{
                $licence_adjective
                \h*(?:$clause_end | (?:\*/|-->)\h*\r?$ | (?=\r?\n$mark\r?$) | (?:\r?\n)?\z)
            }imx;
            my $licence_end = qr{
                (?:[-.]\w+)* \+?   # rest of an SPDX identifier
                (?:\h+licen[cs]e)?
                (?:\h*\([^()\r\n]+\))?
                (?:,?\h*(?:version\h+|v\.?\h*)?\d+(?:\.\d+)*\+?)?
                (?:\h+(?:or|and|with|as)(?:\h+[\w()+-]+(?:\.[\w+-]+)*)+)?
                (?:\h*\([^()\r\n]+\))?
                $notice_end
            }imx;
            # A membership noun phrase ends at a relative clause or a new
            # finite copula. Coordination inside a relative clause can
            # describe its own subject, such as a simulator used by a harness.
            # A comma-delimited version qualifies the preceding name. Other
            # comma clauses may introduce a new subject and stay separate.
            my $version = qr/(?:version $gap v? | v) \d[\w+-]*(?:\.[\w+-]+)*/ix;
            my $membership_word = qr{
                (?! (?:that|which|who|whom|whose|where|when|is|are|was|were)\b )
                [^\s,.!?;:]+(?:\.[^\s,.!?;:]+)* (?: , $gap $version )?
            }ix;
            # The file or parent can declare its licence in the present,
            # past or perfect tense, with affirmative modifiers between auxiliaries.
            my $modal = qr/(?:may|can|must|shall|should|will|could|would|might)/i;
            my $been = qr/$gap${modifiers}been/i;
            my $copula = qr{
                (?: is | are | was | were | (?:has|have|had)$been
                    | $modal$gap$modifiers (?:be|have$been)
                )\b
            }ix;
            # Conjunctions can join noun modifiers ("build and test suite").
            # A coordinated verb or an exclusion can introduce a different
            # licence subject ("and runs Qucs", "but not Qucs").
            # Markdown can delimit a command with one or more backticks.
            my $code_span = qr/(`++) [^`\r\n]++ \g{-1} (?!`)/x;
            my $action_object = qr{
                (?-i:[A-Z]) | $code_span | (?:an?|the|this|that|these|those|it|them)\b | $tool_phrase
            }ix;
            # Recognise tool-use predicates explicitly. A word ending in
            # "s" or "ed" can be a noun or modifier in a project description
            # ("desktop and embedded Linux project"). Command objects can
            # start with either case, including bare names such as gcc.
            my $tool_action = qr{
                (?-i: runs | ran | calls | called | invokes | invoked
                    | executes | executed | launches | launched | uses | used
                    | starts | started | wraps | wrapped | loads | loaded
                )
                | (?-i:depends|depended|relies|relied) $gap on
                | (?-i:links|linked) $gap (?:to|with|against)
                | $modal $gap $modifiers (?:
                    (?-i:run|call|invoke|execute|launch|use|start|wrap|load)
                    | (?-i:depend|rely) $gap on
                    | (?-i:link) $gap (?:to|with|against)
                )
            }ix;
            # A bare lower-case command can precede its licence clause.
            # Ordinary parent head nouns ("tests and runs module") and
            # longer noun phrases are still part of the parent description.
            my $command_object = qr{
                $action_object | [\w-]+ $gap $tool_phrase
                | (?! (?:$bare_noun|module|project|suite|system|subsystem|harness|script)\b )
                    (?-i:[a-z][\w.+/-]*)
                    (?= \h* [,;:(] | $gap (?:
                        (?:which|that|who|whom|whose|where|when|licen[cs]ed|distributed
                            |released|available|subject|governed|made|dual|tri|[\w.-]+-licen[cs]ed)\b
                    ) )
            }ix;
            my $coordinated_action = qr{
                (?:and|but|or|nor) $gap (?:[\w-]+ly $gap)* (?:
                    $tool_action $gap $command_object
                    | $modal $gap $modifiers [\w-]+ $gap
                        (?:(?:on|to|from|through|into)$gap)? $action_object
                    | (?:not|never) $gap $action_object
                )
            }ix;
            my $open_source = qr/open(?:-|$gap)source\b/i;
            my $free_and_open = qr/free $gap and $gap $open_source/ix;
            my $parent_word = qr{
                (?! (?:for|around|uses?|using|with|via|against|(?:built|based)$gap on)\b
                    | $coordinated_action | $copula
                ) $membership_word
            }ix;
            my $description = qr/$parent_word(?:$gap$parent_word)*?/;
            my $project_word = qr/(?=[A-Z])$parent_word/;
            my $name_words = qr/$project_word(?:$gap$project_word)*/;
            my $joined_name = qr{
                (?! (?:an?|the)\b ) $name_words (?:$gap(?:for|around)$gap$name_words)+
            }ix;
            my $parent = qr{
                $description | $joined_name (?:$gap$description)?
                | the$gap $joined_name $gap (?:project|library|package)\b
            }ix;
            # A negated description cannot introduce an affirmative licence.
            my $descriptor = qr/(?! (?:not|never|no|neither|without)\b ) $parent_word/ix;
            my $affirmative_description = qr/$descriptor(?:$gap$descriptor)*?/;
            my $direct_parent = qr{
                $affirmative_description | $joined_name (?:$gap$affirmative_description)?
                | the$gap $joined_name $gap (?:project|library|package)\b
            }ix;
            # Count nouns normally take an article in an appositive. The
            # mass noun "software" can describe the named parent without one.
            my $software = qr/(?: (?:free|$free_and_open|$open_source) $gap )? software\b/ix;
            my $appositive = qr{
                (?=(?:an?|the)$gap) $direct_parent
                | $software
            }ix;
            my $licence = qr/(?:$terms|$adjective)/;
            # A coordinated file predicate can follow a membership noun
            # phrase even when that phrase includes a tool modifier.
            my $membership = qr/$membership_word(?:$gap$membership_word)*?/;
            my $conjunction = qr/(?:and|but)/i;
            my $member_predicate = qr/$gap$copula$gap$modifiers/i;
            my $coordinated = qr/$conjunction(?:$member_predicate(?:$software,?$gap)?|$gap$modifiers)/;
            my $relative = qr{
                (?:which|that) (?:
                    $member_predicate (?:
                        $affirmative_description ,? $gap (?:$coordinated)?
                        # An explicit second copula starts an affirmative
                        # predicate even after a negated first predicate.
                        | $parent ,? $gap $conjunction $member_predicate
                    )?
                    | $gap $membership ,? $gap $coordinated
                )
            }ix;
            # Compound licence verbs without a subject need a notice boundary.
            # A physical line start alone may be a soft wrap in prose.
            my $implicit_start = qr{
                $copyright | $paragraph_start
                | (?<![ei]\.[ge]\.) (?<=[.!?]) (?:\h+ | \h*\r?\n\K$mark)
            }imx;
            my $declaration = qr{
                (?: $tool_attribution | $tool_object ) (*SKIP)(*FAIL)
                | $subject $licence
                # Preserve the original simple predicate in running prose.
                # Compound verbs and modifiers require a declaration context.
                | $bare_subject $basic_terms
                | (?: $subject | $bare_subject ) part${gap}of${gap}(?:
                    $parent (?:
                        ,?$gap $relative $licence
                        | (?:$gap)? \( (?:$gap)? (?: $relative | it $member_predicate ) (?:
                            $licence | $licence_adjective \h* \)
                        )
                    )
                    | $direct_parent (?:
                        $gap | , $gap (?: $appositive ,? $gap )?
                    ) $terms
                    | $membership ,? $gap $coordinated $licence
                    # After a direct parent, a pronoun refers to the
                    # file or its parent. A tool modifier introduces
                    # another possible antecedent.
                    | $parent (?: [:;] | ,? $gap $conjunction ) $gap it $member_predicate $licence
                    # A colon or semicolon can resume the declaration
                    # with an implicit or explicit file subject.
                    | [^.!?;\r\n]+? [:;] $gap (?:(?:the|this)${gap}$file_noun$member_predicate)? $licence
                )
                | (?: $implicit_start (?:$verb_prefix)? | $mark ) $basic_terms $licence_end
                | (?: $copyright | $paragraph_start ) $adjective
            }imx;
            while (defined(my $path = <STDIN>)) {
                chomp $path;
                open my $file, "<", $path or die "open $path: $!";
                my @lines = do { local $/ = "\n"; <$file> };
                close $file or die "close $path: $!";
                my $text = join "", @lines;
                # Every declaration contains a copyleft name. Check that
                # necessary condition before trying the full clause grammar.
                next unless $text =~ /$name/ix;
                my ($line, $previous) = (1, 0);
                while ($text =~ /$declaration/g) {
                    my $start = $-[0];
                    $line += substr($text, $previous, $start - $previous) =~ tr/\n//;
                    $previous = $start;
                    (my $source = $lines[$line - 1]) =~ s/\r?\n\z//;
                    print "$path:$line:$source\n";
                }
            }
        ' "$MARK" "$COPYLEFT"
)

check_notices() {
    local record name scope mode regex failed=0 scanned
    for record in "${NOTICE_RULES[@]}"; do
        IFS=$'\t' read -r name scope mode regex <<<"$record"
        scan_rule "$name" "$scope" "$mode" "$regex" || failed=1
    done
    local declarations line
    declarations="$(scan_declarations)" || die 'cannot scan source licence declarations'
    if [[ -n $declarations ]]; then
        while IFS= read -r line; do
            say "notices: FAIL copyleft-boilerplate: ${line}"
        done <<<"$declarations"
        failed=1
    fi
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
