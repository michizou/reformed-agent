#!/usr/bin/env bash
# A lookup miss leaves every platform enabled. Run before installing Rust.
set -euo pipefail

[[ $PR_NUMBER =~ ^[1-9][0-9]*$ && $HEAD_SHA =~ ^[0-9a-f]{40}$ && $BASE_SHA =~ ^[0-9a-f]{40}$ ]] || exit 0
[[ $(git rev-parse --verify HEAD) == "$GITHUB_SHA" &&
   $(git rev-parse --verify HEAD^1) == "$BASE_SHA" &&
   $(git rev-parse --verify HEAD^2) == "$HEAD_SHA" ]] || exit 0
tree=$(git rev-parse --verify 'HEAD^{tree}') || exit 0
[[ $tree =~ ^[0-9a-f]{40}$ ]] || exit 0
suffix="-draft-$PR_NUMBER-$BASE_SHA-$HEAD_SHA-$tree"
workflow=${1:-ci-ready}
case "$workflow" in
    ci-ready)
        # A failed classifier can request more targets than the draft built.
        [[ ${BUILD_MODE:-} =~ ^(true|false)-(true|false)$ ]] || exit 0
        suffix+="-$BUILD_MODE"
        ;;
    ci-arm64) ;;
    *) exit 1 ;;
esac
if [[ $IS_DRAFT == true ]]; then
    echo "early=$suffix" >> "$GITHUB_OUTPUT"
    # Let Sonar measure changed Rust on the same tree. Otherwise cover
    # the merge now. Reader changes add extra records to the Sonar report.
    if [[ $workflow == ci-arm64 ]]; then exit 0; fi
    if ! git diff --quiet HEAD^2 HEAD ||
        ! git diff --quiet HEAD^1 HEAD -- '.github/sonar/*.rs' ||
        git diff --quiet HEAD^1 HEAD -- 'crates/*.rs' scripts/ci-linux-coverage.sh; then
        echo 'workspace=true' >> "$GITHUB_OUTPUT"
    fi
    exit 0
fi

# Look up this workflow, never an artifact by itself. A rerun can mix attempts.
api="repos/$GITHUB_REPOSITORY/actions"
runs=$(gh api "$api/workflows/$workflow.yml/runs?event=pull_request&status=success&head_sha=$HEAD_SHA&per_page=10") || exit 0
run=$(jq -er --arg path ".github/workflows/$workflow.yml" --arg repo "$GITHUB_REPOSITORY" --arg head "$HEAD_SHA" --arg base "$BASE_SHA" --argjson pr "$PR_NUMBER" '
    first(.workflow_runs[]? |
        select(.path == $path and .event == "pull_request" and .conclusion == "success" and .status == "completed" and
            .run_attempt == 1 and .head_repository.full_name == $repo and .head_sha == $head and
            any(.pull_requests[]?; .number == $pr and .base.sha == $base and .head.sha == $head)) | .id)' <<< "$runs") || exit 0
[[ $run =~ ^[1-9][0-9]*$ ]] || exit 0
jobs=$(gh api "$api/runs/$run/jobs?per_page=100") || exit 0
if [[ $workflow == ci-arm64 ]]; then
    # The job can succeed without running tests. Match the test step itself.
    jq -e --arg step "Tests$suffix" '
        .total_count == (.jobs | length) and
        any(.jobs[]?; .name == "test-linux-arm64" and .conclusion == "success" and
            any(.steps[]?; .name == $step and .conclusion == "success"))
    ' <<< "$jobs" > /dev/null || exit 0
    echo "Verified Arm test run $run for PR #$PR_NUMBER at $HEAD_SHA on $BASE_SHA." >> "$GITHUB_STEP_SUMMARY"
    echo "run=$run" >> "$GITHUB_OUTPUT"
    exit 0
fi
jq -e '
    .total_count == (.jobs | length) and
    ((["windows-test", "macos-test",
       "cross-build (x86_64-unknown-linux-gnu)", "cross-build (aarch64-unknown-linux-gnu)",
       "cross-build (x86_64-unknown-linux-musl)", "cross-build (x86_64-pc-windows-gnu)",
       "macos-build (macos-latest, aarch64-apple-darwin)", "macos-build (macos-latest, x86_64-apple-darwin)",
       (if env.GATEWAY == "true" then "desktop-gateway (ubuntu-latest)", "desktop-gateway (windows-latest)" else empty end),
       (if env.MAC_GATEWAY == "true" then "desktop-gateway (macos-latest)" else empty end)]
      - [.jobs[]? | select(.conclusion == "success") | .name]) == [])
' <<< "$jobs" > /dev/null || exit 0

dir="$RUNNER_TEMP/draft-platforms"
mkdir "$dir" || exit 0
for os in windows macos; do
    gh run download "$run" --repo "$GITHUB_REPOSITORY" --name "coverage-rust-$os$suffix" --dir "$dir/$os" || exit 0
done
for file in "$dir/windows/coverage-rust-windows.lcov" "$dir/macos/coverage-rust-macos"{,-reply}.lcov; do
    [[ -f $file && ! -L $file ]] || exit 0
    grep -q '^SF:.' "$file" && grep -qE '^DA:[0-9]+,[0-9]+' "$file" || exit 0
    [[ $(tail -n 1 "$file" | tr -d '\r') == end_of_record ]] || exit 0
    cp "$file" "$dir/" || exit 0
done
echo "Verified draft platform run $run for PR #$PR_NUMBER at $HEAD_SHA on $BASE_SHA." >> "$GITHUB_STEP_SUMMARY"
echo "run=$run" >> "$GITHUB_OUTPUT"
if jq -e 'any(.jobs[]; .name == "coverage" and .conclusion == "success")' <<< "$jobs" > /dev/null; then
    echo "workspace_run=$run" >> "$GITHUB_OUTPUT"
fi
