#!/bin/bash
# Sets the status `review` of a pull request's newest commit on GitHub.
#
#   tools/review-status.sh [--print] OWNER/REPOSITORY COMMIT
#
# One OK is enough, a person's or the automatic review's. The first of
# these that holds decides:
#
#   failure  someone who may write to the repository has asked for changes,
#            and has neither approved since nor dropped the request;
#   success  someone who may write has approved this commit;
#   (as is)  someone has set the status by hand;
#   success  the automatic review found nothing to repair in this commit;
#   failure  the automatic review found something to repair;
#   pending  none of these: a review is missing.
#
# The automatic review does not count for a pull request from a fork, nor
# for one that changes the review itself: .github/, REVIEW.md, this script,
# or, in any directory, a file that instructs the program that reviews or
# hides text from it. That guards against a mistake, not against someone who
# may write to the repository: they can set the status by hand as well.
#
# An OK is for its commit alone, so a new commit needs a new one. Whoever
# reviewed in another way, and may write, sets the status by hand:
#
#   gh api repos/OWNER/REPOSITORY/statuses/COMMIT \
#     -f context=review -f state=success -f description='Reviewed by ...'
#
# --print shows the status and sets nothing; without it the script runs in
# GitHub Actions alone, as what a person's login sets counts as set by hand.
# It needs gh.
set -euo pipefail
print=0
[ "${1:-}" = --print ] && print=1 && shift
if [ $# != 2 ]; then
    echo "usage: tools/review-status.sh [--print] OWNER/REPOSITORY COMMIT" >&2
    exit 2
fi
repo=$1 sha=$2
if [ $print = 0 ] && [ -z "${GITHUB_ACTIONS:-}" ]; then
    echo "only GitHub Actions sets the status with this script: --print shows it" >&2
    exit 2
fi

# Two pull requests can have the same newest commit: the one from a branch
# of the repository goes before a fork's.
pulls=$(gh api --paginate "repos/$repo/pulls?state=open&per_page=100" \
    --jq ".[] | select(.head.sha == \"$sha\") | \"\(.number) \(.head.repo.full_name)\"")
pull=$(awk -v repo="$repo" '$2 == repo { own = $0 } NR == 1 { first = $0 }
    END { print own ? own : first }' <<< "$pulls")
if [ -z "$pull" ]; then
    echo "no open pull request has $sha as its newest commit"
    exit 0
fi
number=${pull%% *} from=${pull#* }

# Whether a user may write to the repository. GitHub does not know a program
# there (404); any other error ends the script.
error=$(mktemp)
trap 'rm -f "$error"' EXIT
writes() {
    local may
    if ! may=$(gh api "repos/$repo/collaborators/$1/permission" --jq .permission 2> "$error"); then
        grep -q "HTTP 404" "$error" && return 1
        echo "the rights of $1: $(cat "$error")" >&2
        exit 1
    fi
    [ "$may" = admin ] || [ "$may" = write ]
}

# The last word of each reviewer; a comment does not change it.
reviews=$(gh api --paginate "repos/$repo/pulls/$number/reviews?per_page=100" \
    --jq '.[] | select(.user != null and .state != "COMMENTED" and .state != "PENDING")
        | "\(.state) \(.commit_id) \(.user.login)"')
approved='' refused=''
while read -r state commit user; do
    [ -n "$user" ] && writes "$user" || continue
    case $state in
    CHANGES_REQUESTED) refused=$user ;;
    APPROVED) [ "$commit" = "$sha" ] && approved=$user ;;
    *) ;; # DISMISSED: no word any more
    esac
done < <(awk 'NF { last[$3] = $0 } END { for (u in last) print last[u] }' <<< "$reviews")

# The automatic review of this commit: of all its runs, as a run for a
# person's review skips the job, the last one with a verdict. A fork could
# name a job of its own so, and a change of the review its own verdict: there
# it does not count, nor where GitHub does not list all files (3000 at most).
automatic=''
own='^(\.github/|REVIEW\.md$|tools/review-status\.sh$)'
own+='|(^|/)(\.claude|CLAUDE[^/]*$|AGENTS[^/]*$|\.mcp\.json$|\.gitattributes$)'
files=$(gh api --paginate "repos/$repo/pulls/$number/files?per_page=100" \
    --jq '.[] | .filename, .previous_filename // empty')
if [ "$from" = "$repo" ] && ! grep -qE "$own" <<< "$files" &&
    [ "$(wc -l <<< "$files")" -lt 3000 ]; then
    runs=$(gh api --paginate "repos/$repo/commits/$sha/check-runs?check_name=automatic%20review&filter=all&per_page=100" \
        --jq '.check_runs[] | select(.app.slug == "github-actions")
            | select(.conclusion == "success" or .conclusion == "failure")
            | "\(.completed_at) \(.conclusion)"')
    automatic=$(sort <<< "$runs" | sed -n '$s/.* //p')
fi
# The last word set by hand, and who set the status last.
statuses=$(gh api --paginate "repos/$repo/commits/$sha/statuses?per_page=100" \
    --jq '.[] | select(.context == "review") | "\(.creator.type) \(.state)"')
hand=$(sed -n 's/^User //p' <<< "$statuses" | sed -n 1p)
last=${statuses%% *}

if [ -n "$refused" ]; then
    state=failure text="$refused asks for changes"
elif [ -n "$approved" ]; then
    state=success text="Approved by $approved"
elif [ -n "$hand" ]; then
    state=$hand text="Set by hand"
elif [ "$automatic" = success ]; then
    state=success text="The automatic review found nothing to repair"
elif [ "$automatic" = failure ]; then
    state=failure text="The automatic review found something or failed"
else
    state=pending text="Waiting for a review"
fi
echo "review of $sha (pull request $number): $state, $text"
[ $print = 1 ] && exit 0
# What was set by hand stays with its own words while it is the last.
[ "$text" = "Set by hand" ] && [ "$last" = User ] && exit 0
gh api "repos/$repo/statuses/$sha" -f context=review -f state=$state \
    -f description="$text" -f target_url="https://github.com/$repo/pull/$number" --silent
