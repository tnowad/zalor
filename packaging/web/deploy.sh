#!/usr/bin/env bash
# Build the WebAssembly demo locally and publish it as a static site on the `gh-pages` branch.
#
# GitHub Actions is not used for the site: this script builds with trunk on this machine, then
# commits the contents of `apps/zalor-web/dist/` to `gh-pages` and pushes it. GitHub Pages serves
# that branch as https://tnowad.github.io/zalor/.
#
# Usage:
#   packaging/web/deploy.sh            # build and push to origin
#   packaging/web/deploy.sh my-remote  # build and push to a different remote
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
site=$root/apps/zalor-web/dist
branch=gh-pages
remote=${1:-origin}

echo "==> building $site"
(cd "$root/apps/zalor-web" && trunk build --release)

# GitHub Pages runs the output through Jekyll unless this file is present; it also ignores
# unknown files, but `_`-prefixed names (trunk hashes never start with `_`) would be dropped.
touch "$site/.nojekyll"
# trunk's own build lock is not part of the site.
rm -f "$site/.trunk-lock"

wt=$(mktemp -d "${TMPDIR:-/tmp}/zalor-gh-pages.XXXXXX")
cleanup() {
    git -C "$root" worktree remove --force "$wt" 2>/dev/null || rm -rf "$wt"
}
trap cleanup EXIT

# Start from the published branch when it exists so the branch keeps its history; otherwise
# create an orphan (the site does not belong to the app's history).
if git -C "$root" fetch --quiet "$remote" "$branch" 2>/dev/null; then
    git -C "$root" worktree add --force -B "$branch" "$wt" FETCH_HEAD
else
    git -C "$root" worktree add --force --detach "$wt" HEAD
    git -C "$wt" checkout --orphan "$branch"
    git -C "$wt" rm -rf --cached . >/dev/null
fi

# Replace the worktree's contents with the fresh build.
find "$wt" -mindepth 1 -maxdepth 1 ! -name .git -exec rm -rf {} +
cp -a "$site"/. "$wt"/
touch "$wt/.nojekyll"

git -C "$wt" add -A
if git -C "$wt" diff --cached --quiet; then
    echo "==> $branch is already up to date"
    exit 0
fi

git -C "$wt" commit --quiet -m "Deploy web demo ($(date -u +%Y-%m-%dT%H:%M:%SZ))"
git -C "$wt" push --quiet "$remote" "$branch"
echo "==> pushed $branch to $remote"
