#!/usr/bin/env bash
# Print the CHANGELOG section of one version, without its heading. The heading is "## VERSION" or
# "## VERSION - DATE". Exits 1 when the section is missing or empty.
#
# usage: changelog-section.sh VERSION [CHANGELOG]
set -euo pipefail

version=${1:?usage: changelog-section.sh VERSION [CHANGELOG]}
file=${2:-CHANGELOG.md}

section=$(awk -v version="$version" '
    { sub(/\r$/, "") }
    /^## / { found = ($2 == version && (NF == 2 || $3 == "-")); next }
    found
' "$file" | sed '/./,$!d')

[[ -n $section ]] || exit 1
printf '%s\n' "$section"
