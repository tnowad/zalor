#!/usr/bin/env bash
# Questions release.yml asks GitHub about other runs on the tagged commit.
#
# usage: release-wait.sh main-run REPO SHA
#            Print the id of the Release run of main for SHA, once it has finished, if it compiled
#            anything; print nothing when there is none.
#        release-wait.sh passed REPO RUN_ID JOB
#            Whether that job of the run passed.
#        release-wait.sh ci REPO SHA
#            Wait until CI has run every job on SHA; fail if it did not pass.
#
# Needs gh with GH_TOKEN and "actions: read". WAIT_SECONDS (default 30) is the time between looks.
set -euo pipefail

command=${1:?usage: release-wait.sh main-run|passed|ci REPO ID [JOB]}
repo=${2:?}
id=${3:?}
pause=${WAIT_SECONDS:-30}

# Whether the job named $2 of run $1 passed.
passed() {
    local names
    names=$(gh api --paginate "repos/$repo/actions/runs/$1/jobs?per_page=100" \
        --jq '.jobs[] | select(.conclusion == "success") | .name')
    grep -qxF "$2" <<<"$names"
}

case $command in
main-run)
    run=$(gh api "repos/$repo/actions/workflows/release.yml/runs?head_sha=$id&branch=main&event=push" \
        --jq '.workflow_runs[0].id // empty')
    [[ -n $run ]] || exit 0
    while [[ $(gh api "repos/$repo/actions/runs/$run" --jq .status) != completed ]]; do
        echo "main's run $run is still building" >&2
        sleep "$pause"
    done
    # A run that found the version tagged already has nothing.
    for job in "linux (x86_64)" "linux (aarch64)" "macos (universal)" "windows (x86_64)"; do
        if passed "$run" "$job"; then
            echo "$run"
            break
        fi
    done
    ;;
passed)
    passed "$id" "${4:?}"
    ;;
ci)
    # A run counts when all of its jobs passed and none was skipped: a branch run leaves out
    # what its change cannot affect, so only a run of main, or a "full" one, can count.
    looks=0
    while true; do
        runs=$(gh api "repos/$repo/actions/workflows/ci.yml/runs?head_sha=$id&per_page=100" \
            --jq '.workflow_runs[] | select(.event != "pull_request") | "\(.id) \(.status) \(.conclusion)"')
        pending=0
        while read -r run status conclusion; do
            [[ -n $run ]] || continue
            if [[ $status != completed ]]; then
                pending=1
            elif [[ $conclusion == success ]]; then
                left_out=$(gh api --paginate "repos/$repo/actions/runs/$run/jobs?per_page=100" \
                    --jq '.jobs[] | select(.conclusion != "success") | .name')
                # macOS does not show as skipped when the plan leaves it out: ask for it.
                mac=$(gh api --paginate "repos/$repo/actions/runs/$run/jobs?per_page=100" \
                    --jq '.jobs[] | select(.name == "test (macos-latest)" and .conclusion == "success") | .name')
                if [[ -z $left_out && -n $mac ]]; then
                    echo "CI run $run passed every job on $id"
                    exit 0
                fi
            fi
        done <<<"$runs"
        looks=$((looks + 1))
        # A run of a commit just pushed takes a moment to appear.
        if ((pending == 0 && looks > 10)); then
            echo "::error::no CI run has passed every job on $id. Run CI on it (on a branch: tick \"full\"), then re-run this job."
            exit 1
        fi
        echo "waiting for CI on $id"
        sleep "$pause"
    done
    ;;
*)
    echo "unknown command: $command" >&2
    exit 2
    ;;
esac
