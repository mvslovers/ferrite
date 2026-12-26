#!/bin/bash
# Whether each commit of BASE..HEAD is signed off by its author and by
# everyone it names in a Co-authored-by trailer (CONTRIBUTING.md, "Developer
# Certificate of Origin"). Merge commits are left out. With no commit in
# BASE..HEAD (main itself), HEAD is checked.
#
# A co-author's sign-off is known by its mail address, in upper or lower
# case; the name may be spelled otherwise. What a trailer is, git says: a
# line of the message's last paragraph. The same words further up are text.
#
#   tools/commit-check.sh BASE [HEAD]
#
# tools/check.sh runs it with BASE = origin/main, and its test,
# tools/commit-check-test.sh. Exit code 1 if a sign-off is missing; each
# commit is named with whose.
set -u
# address: the mail address of each "Name <address>" line, in lower case; a
# line without one stays as it is.
address() {
    sed 's/.*<[[:space:]]*\([^<>]*[^<>[:space:]]\)[[:space:]]*>.*/\1/' | tr '[:upper:]' '[:lower:]'
}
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
    signed=$(git log -1 --format='%(trailers:key=Signed-off-by,valueonly,unfold)' "$c" | address)
    coauthors=$(git log -1 --format='%(trailers:key=Co-authored-by,valueonly,unfold)' "$c")
    while IFS= read -r who; do
        [ -n "$who" ] || continue
        mail=$(printf '%s\n' "$who" | address)
        if ! printf '%s\n' "$signed" | grep -qxF -e "$mail"; then
            echo "$short: not signed off by its co-author ($who)"
            bad=1
        fi
    done <<< "$coauthors"
done
exit $bad
