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
# An apparently successful matrix job can have run just the placeholder.
# Check the steps selected by this plan and reject jobs from a later attempt.
jq -e --argjson run "$run" --arg workflow "$workflow" --arg arm "Tests$suffix" '
    .jobs as $jobs |
    def passed($job; $step):
        any($jobs[]; .name == $job and .conclusion == "success" and
            any(.steps[]?; .name == $step and .conclusion == "success"));
    select(.total_count == ($jobs | length) and
        all($jobs[]; .run_id == $run and .run_attempt == 1 and .head_sha == env.HEAD_SHA)) |
    if $workflow == "ci-arm64" then passed("test-linux-arm64"; $arm)
    else
        (env.BUILD_MODE | split("-")) as [$cross, $release] |
        (if $cross == "true" then "Cross build hermes" else "Pass the required check without a build" end) as $build |
        (if $release == "true" then "Build hermes" else "Pass the required check without a Mac" end) as $arm_mac |
        passed("windows-test"; "Native tests with line coverage") and
        passed("macos-test"; "Native tests with line coverage") and
        passed("macos-test"; "Reply recovery and media cache tests with line coverage") and
        passed("macos-build (macos-latest, aarch64-apple-darwin)"; $arm_mac) and
        passed("macos-build (macos-latest, x86_64-apple-darwin)"; "Check hermes") and
        all("x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu", "x86_64-unknown-linux-musl", "x86_64-pc-windows-gnu";
            passed("cross-build (\(.))"; $build)) and
        (env.GATEWAY == "false" or (passed("desktop-gateway (ubuntu-latest)"; "Desktop gateway tests") and
                                    passed("desktop-gateway (windows-latest)"; "Desktop gateway tests"))) and
        (env.MAC_GATEWAY == "false" or passed("desktop-gateway (macos-latest)"; "Desktop gateway tests"))
    end
' <<< "$jobs" > /dev/null || exit 0
if [[ $workflow == ci-arm64 ]]; then
    echo "Verified Arm test run $run for PR #$PR_NUMBER at $HEAD_SHA on $BASE_SHA." >> "$GITHUB_STEP_SUMMARY"
    echo "run=$run" >> "$GITHUB_OUTPUT"
    exit 0
fi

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
