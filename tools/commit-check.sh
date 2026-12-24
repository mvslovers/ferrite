#!/bin/bash
# Whether each commit of BASE..HEAD is signed off by its author
# (CONTRIBUTING.md, "Developer Certificate of Origin"). Merge commits are
# left out. With no commit in BASE..HEAD (main itself), HEAD is checked.
#
#   tools/commit-check.sh BASE [HEAD]
#
# tools/check.sh runs it with BASE = origin/main. Exit code 1 if a commit is
# not signed off; each one is named.
set -u
base=$1
head=${2:-HEAD}
commits=$(git rev-list --no-merges "$base..$head") || exit 1
[ -n "$commits" ] || commits=$(git rev-parse "$head") || exit 1
bad=0
for c in $commits; do
    short=$(git rev-parse --short "$c")
    author=$(git log -1 --format='%an <%ae>' "$c")
    trailers=$(git log -1 --format='%(trailers:only,unfold)' "$c")
    if ! printf '%s\n' "$trailers" | grep -qxF "Signed-off-by: $author"; then
        echo "$short: not signed off by its author ($author)"
        bad=1
    fi
done
exit $bad
