#!/bin/bash
# Whether each commit of BASE..HEAD is signed off by its author and by
# everyone it names as Co-authored-by (CONTRIBUTING.md, "Developer
# Certificate of Origin"). Merge commits are left out. With no commit in
# BASE..HEAD (main itself), HEAD is checked.
#
# A co-author is named by a line that begins with "Co-authored-by:", in upper
# or lower case, indented or not, anywhere in the message: a blank line below
# it or a squash of commits does not hide it. Within a sentence the words are
# text. A sign-off is git's trailer alone, a line of the last paragraph. The
# two belong together by the mail address, in upper or lower case; the name
# may be spelled otherwise. A co-author's line without exactly one address
# fails.
#
#   tools/commit-check.sh BASE [HEAD]
#
# tools/check.sh runs it with BASE = origin/main, and its test,
# tools/commit-check-test.sh. Exit code 1 if a sign-off is missing; each
# commit is named with whose.
set -u
# address: the mail address of each "Name <address>" line, in lower case;
# nothing for a line with none or with several.
address() {
    LC_ALL=C sed -n 's/^[^<]*<[[:space:]]*\([^<>]*[^<>[:space:]]\)[[:space:]]*>[^<]*$/\1/p' |
        LC_ALL=C tr '[:upper:]' '[:lower:]'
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
    signed=$(printf '%s\n' "$trailers" | LC_ALL=C grep -i '^signed-off-by:' | address)
    coauthors=$(git log -1 --format='%B' "$c" |
        LC_ALL=C grep -i '^[[:space:]]*co-authored-by[[:space:]]*:')
    while IFS= read -r line; do
        [ -n "$line" ] || continue
        who=$(printf '%s\n' "${line#*:}" | LC_ALL=C sed 's/^[[:space:]]*//; s/[[:space:]]*$//')
        mail=$(printf '%s\n' "$who" | address)
        if [ -z "$mail" ] || ! printf '%s\n' "$signed" | grep -qxF -e "$mail"; then
            echo "$short: not signed off by its co-author ($who)"
            bad=1
        fi
    done <<< "$coauthors"
done
exit $bad
