#!/usr/bin/env bash
# Exercise the actual platform selector offline, including both sides of the hand-off.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
export FIXTURE="$tmp" GITHUB_OUTPUT="$tmp/output" GITHUB_STEP_SUMMARY="$tmp/summary"
export PR_NUMBER=42 GITHUB_REPOSITORY=example/project
export HEAD_SHA=aaaaaaaabbbbbbbbccccccccddddddddeeeeeeee
export BASE_SHA=1111111122222222333333334444444455555555
export GITHUB_SHA=0000000011111111222222223333333344444444
export TREE=ffffffffeeeeeeeeddddddddccccccccbbbbbbbb
export BUILD_MODE=true-false GATEWAY=false MAC_GATEWAY=false
export EXPECT="-draft-$PR_NUMBER-$BASE_SHA-$HEAD_SHA-$TREE-$BUILD_MODE"

git() {
    case "$*" in
        'rev-parse --verify HEAD') echo "$GITHUB_SHA" ;;
        'rev-parse --verify HEAD^1') echo "$BASE_SHA" ;;
        'rev-parse --verify HEAD^2') echo "$HEAD_SHA" ;;
        'rev-parse --verify HEAD^{tree}') echo "$TREE" ;;
        'diff --quiet HEAD^2 HEAD') [[ ${DRIFT:-false} == false ]] ;;
        'diff --quiet HEAD^1 HEAD -- crates/*.rs scripts/ci-linux-coverage.sh desktop/ui/app.js') [[ ${RUST:-false} == false ]] ;;
        *) return 1 ;;
    esac
}

gh() {
    case "$1 $2" in
        'api repos/example/project/actions/workflows/ci-ready.yml/runs?'*)
            cat "$FIXTURE/runs" ;;
        'api repos/example/project/actions/runs/123/jobs?per_page=100')
            cat "$FIXTURE/jobs" ;;
        'run download')
            [[ $3 == 123 && $4 == --repo && $5 == example/project && $6 == --name &&
               $8 == --dir && $IS_DRAFT == false ]] || return 1
            local os
            case "$7" in
                "coverage-rust-windows$EXPECT") os=windows ;;
                "coverage-rust-macos$EXPECT") os=macos ;;
                *) return 1 ;;
            esac
            mkdir -p "$9"
            cp "$FIXTURE/$os/"*.lcov "$9/"
            ;;
        *) return 1 ;;
    esac
}
export -f git gh

check() {
    : > "$GITHUB_OUTPUT"
    RUNNER_TEMP=$(mktemp -d "$tmp/runner.XXXXXX")
    export RUNNER_TEMP
    IS_DRAFT=$1 bash scripts/ci-ready-platforms.sh
    if [[ $(cat "$GITHUB_OUTPUT") != "$2" ]]; then
        echo "Unexpected platform decision for $3" >&2
        cat "$GITHUB_OUTPUT" >&2
        exit 1
    fi
}
check true "early=$EXPECT"$'\nworkspace=true' workflow
RUST=true check true "early=$EXPECT" rust
DRIFT=true check true "early=$EXPECT" changed-base
PR_NUMBER=incorrect check true '' bad-pr
HEAD_SHA=missing check true '' bad-head
BASE_SHA=missing check true '' bad-base
mkdir "$tmp/windows" "$tmp/macos"
for report in "$tmp/windows/coverage-rust-windows.lcov" "$tmp/macos/coverage-rust-macos"{,-reply}.lcov; do
    printf 'SF:src/file.rs\r\nDA:1,1\r\nend_of_record\r\n' > "$report"
done
jq -n '{
    workflow_runs: [{id: 123, status: "completed", conclusion: "success", event: "pull_request",
        head_sha: env.HEAD_SHA, head_repository: {full_name: env.GITHUB_REPOSITORY}, run_attempt: 1,
        pull_requests: [{number: 42, base: {sha: env.BASE_SHA}}]}]
}' > "$tmp/good-runs"
jq -n '{
    total_count: 8, jobs: (["windows-test","macos-test", "macos-build (macos-latest, aarch64-apple-darwin)",
        "macos-build (macos-latest, x86_64-apple-darwin)", "cross-build (x86_64-unknown-linux-gnu)",
        "cross-build (aarch64-unknown-linux-gnu)", "cross-build (x86_64-unknown-linux-musl)",
        "cross-build (x86_64-pc-windows-gnu)"] |
        map({name: ., conclusion: "success"}))
}' > "$tmp/good-jobs"
cp "$tmp/good-jobs" "$tmp/jobs"
printf 'invalid response\n' > "$tmp/runs"
check false '' unavailable 2>/dev/null
for edit in '.head_sha="other"' '.head_repository.full_name="fork/project"' '.event="push"' \
    '.pull_requests[0].base.sha="old"' '.pull_requests[0].number=43' '.status="in_progress"' \
    '.conclusion="failure"' '.run_attempt=2' '.id="invalid"'; do
    jq ".workflow_runs[0] |= ($edit)" "$tmp/good-runs" > "$tmp/runs"
    check false '' "$edit"
done
cp "$tmp/good-runs" "$tmp/runs"
for edit in '.jobs[0].conclusion="skipped"' '.jobs[1].conclusion="cancelled"' \
    '.jobs[2].conclusion="failure"' '.jobs[4]=.jobs[5]' '.total_count=9'; do
    jq "$edit" "$tmp/good-jobs" > "$tmp/jobs"
    check false '' "$edit"
done
cp "$tmp/good-jobs" "$tmp/jobs"
TREE=$BASE_SHA check false '' changed-tree
BUILD_MODE=true-true check false '' release-changed
BUILD_MODE=false-false check false '' targets-changed
BUILD_MODE=invalid check false '' invalid-plan
GATEWAY=true check false '' missing-gateways
MAC_GATEWAY=true check false '' missing-mac-gateway
jq '.jobs += (["ubuntu-latest","windows-latest","macos-latest"] |
    map({name: ("desktop-gateway (" + . + ")"), conclusion: "success"})) | .total_count += 3' "$tmp/good-jobs" > "$tmp/jobs"
GATEWAY=true MAC_GATEWAY=true check false 'run=123' all-gateways
cp "$tmp/good-jobs" "$tmp/jobs"
printf 'SF:src/file.rs\n' > "$report"
check false '' truncated
printf 'SF:src/file.rs\nend_of_record\n' > "$report"
check false '' no-lines
rm "$report"
check false '' missing-reply
cp "$tmp/macos/coverage-rust-macos.lcov" "$report"
check false 'run=123' matched
jq '.jobs += [{name: "coverage", conclusion: "success"}] | .total_count += 1' "$tmp/good-jobs" > "$tmp/jobs"
check false $'run=123\nworkspace_run=123' workspace
for origin in "$tmp/windows/"*.lcov "$tmp/macos/"*.lcov; do
    cmp "$origin" "$RUNNER_TEMP/draft-platforms/${origin##*/}"
done
echo 'Platform reuse checks passed'
