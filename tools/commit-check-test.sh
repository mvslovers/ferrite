#!/bin/bash
# The test of tools/commit-check.sh: commits with and without the sign-offs
# it asks for, made in a repository of their own in a temporary directory.
#
#   tools/commit-check-test.sh
#
# tools/check.sh runs it. Exit code 1 if a case fails; each one is named.
# It runs under bash 3.2, macOS's /bin/bash.
set -u
check=$(cd "$(dirname "$0")" && pwd)/commit-check.sh
dir=$(mktemp -d) || exit 1
trap 'rm -rf "$dir"' EXIT
# Neither the caller's repository nor the host's settings (hooks, signing,
# trailers) have a part in it.
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE
export HOME=$dir XDG_CONFIG_HOME=$dir GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
export GIT_AUTHOR_NAME="Ann Author" GIT_AUTHOR_EMAIL=ann@example.org
export GIT_COMMITTER_NAME="Ann Author" GIT_COMMITTER_EMAIL=ann@example.org
cd "$dir" && git init -q . || exit 1
git commit -q --allow-empty -m "Base" -m "Signed-off-by: Ann Author <ann@example.org>" || exit 1
base=$(git rev-parse HEAD)

failed=0
# expect passes|WHOM NAME TRAILERS [TEXT]: a commit with TEXT above its last
# paragraph, TRAILERS. The check passes, or fails and names WHOM alone.
expect() {
    local want=$1 name=$2 said code wrong=
    git reset -q --hard "$base"
    printf 'Subject\n\n%s\n\n%s\n' "${4:-Text.}" "$3" | git commit -q --allow-empty -F - || exit 1
    said=$("$check" "$base")
    code=$?
    if [ "$want" = passes ]; then
        [ $code = 0 ] && [ -z "$said" ] || wrong=1
    else
        [ $code = 1 ] && [ "$said" = "$(git rev-parse --short HEAD): not signed off by its $want" ] || wrong=1
    fi
    if [ -n "$wrong" ]; then
        echo "FAIL  $name: exit code $code, expected: $want"
        [ -z "$said" ] || printf '%s\n' "$said"
        failed=1
    fi
}

ann="Signed-off-by: Ann Author <ann@example.org>"
bob="Signed-off-by: Bob Helper <bob@example.org>"
with_bob="Co-authored-by: Bob Helper <bob@example.org>"
no_bob="co-author (Bob Helper <bob@example.org>)"

expect passes "the author alone" "$ann"
expect "author (Ann Author <ann@example.org>)" "no sign-off of the author" "$with_bob
$bob"
expect passes "a co-author who signed off" "$with_bob
$ann
$bob"
expect "$no_bob" "a co-author who did not" "$with_bob
$ann"
expect "$no_bob" "the co-author below the sign-off" "$ann
$with_bob"
expect passes "the co-author below the sign-offs" "$ann
$bob
$with_bob"
expect "$no_bob" "the key in other letters" "CO-AUTHORED-BY: Bob Helper <bob@example.org>
$ann"
expect passes "the address in other letters, another name" "Co-Authored-By: Bob <Bob@Example.org>
$ann
$bob"
expect "co-author (Ann Author <other@example.org>)" "the author's name with another address" \
    "Co-authored-by: Ann Author <other@example.org>
$ann"
expect "co-author (Bob Helper <ob@example.org>)" "an address that is part of another" \
    "Co-authored-by: Bob Helper <ob@example.org>
$ann
$bob"
expect "co-author (Bob Helper)" "a co-author without an address" "Co-authored-by: Bob Helper
$ann
$bob"
expect passes "two co-authors who signed off" "$with_bob
Co-authored-by: Cy Third <cy@example.org>
$ann
$bob
Signed-off-by: Cy Third <cy@example.org>"
expect "co-author (Cy Third <cy@example.org>)" "one of two co-authors did not" "$with_bob
Co-authored-by: Cy Third <cy@example.org>
$ann
$bob"
expect "co-author (Bob Helper)" "neither line has an address" "Co-authored-by: Bob Helper
$ann
Signed-off-by: Bob Helper"
expect "co-author (Bob Helper <bob@example.org>, Ann Author <ann@example.org>)" "two co-authors on one line" \
    "Co-authored-by: Bob Helper <bob@example.org>, Ann Author <ann@example.org>
$ann
$bob"

# The whole message counts for a co-author, its last paragraph for a sign-off.
expect "$no_bob" "a blank line below the co-author" "$ann" "$with_bob"
expect passes "a blank line below the co-author, who signed off" "$ann
$bob" "$with_bob"
expect "$no_bob" "a line in the middle of the message" "$ann" "A line of the text:
$with_bob
More text."
expect "$no_bob" "an indented line, as in a squash" "$ann" "Squashed commit of the following:

    A change

    $with_bob
    $bob"
expect "$no_bob" "a sign-off above the last paragraph" "$with_bob
$ann" "$bob

More text."
expect passes "the words within a sentence" "$ann" "Whoever is named as $with_bob
has to sign off, and Co-authored-by alone is a word."

# Every commit of the range counts, not the newest alone.
git reset -q --hard "$base"
git commit -q --allow-empty -m "First" -m "$with_bob
$ann" || exit 1
first=$(git rev-parse --short HEAD)
git commit -q --allow-empty -m "Second" -m "$ann" || exit 1
if [ "$("$check" "$base")" != "$first: not signed off by its $no_bob" ]; then
    echo "FAIL  an earlier commit of the range"
    failed=1
fi
exit $failed
