#!/usr/bin/env bash
# Questions release.yml asks GitHub about other runs on the tagged commit.
#
# usage: release-wait.sh find-build REPO SHA
#            Print the id of a Release run of main that built, or is building, the packages of
#            SHA; print nothing when there is none to use.
#        release-wait.sh built REPO RUN_ID
#            Wait for that run; fail unless its Linux, macOS and Windows packages were built.
#        release-wait.sh ci REPO SHA
#            Wait until CI has run every job on SHA; fail if it did not pass.
#
# Needs gh with GH_TOKEN and "actions: read". WAIT_SECONDS (default 30) is the time between looks.
set -euo pipefail

command=${1:?usage: release-wait.sh find-build|built|ci REPO ID}
repo=${2:?}
id=${3:?}
pause=${WAIT_SECONDS:-30}

# Whether every package the release cannot do without was built by run $1.
packages_built() {
    local names
    names=$(gh api --paginate "repos/$repo/actions/runs/$1/jobs?per_page=100" \
        --jq '.jobs[] | select(.conclusion == "success") | .name')
    for job in "linux (x86_64)" "linux (aarch64)" "macos (universal)" "windows (x86_64)"; do
        grep -qxF "$job" <<<"$names" || return 1
    done
}

case $command in
find-build)
    runs=$(gh api "repos/$repo/actions/workflows/release.yml/runs?head_sha=$id&branch=main&event=push" \
        --jq '.workflow_runs[] | "\(.id) \(.status)"')
    while read -r run status; do
        [[ -n $run ]] || continue
        if [[ $status != completed ]] || packages_built "$run"; then
            echo "$run"
            break
        fi
    done <<<"$runs"
    ;;
built)
    while true; do
        status=$(gh api "repos/$repo/actions/runs/$id" --jq .status)
        [[ $status != completed ]] || break
        echo "run $id is still building ($status)"
        sleep "$pause"
    done
    if ! packages_built "$id"; then
        echo "::error::run $id did not build all packages: re-run it, then re-run this job"
        exit 1
    fi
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
