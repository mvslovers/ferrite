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
# An OK is for its commit alone, so a new commit needs a new one. Whoever
# reviewed in another way, and may write, sets the status by hand:
#
#   gh api repos/OWNER/REPOSITORY/statuses/COMMIT \
#     -f context=review -f state=success -f description='Reviewed by ...'
#
# --print shows the status and sets nothing. It needs gh and its login.
set -euo pipefail
print=0
[ "${1:-}" = --print ] && print=1 && shift
if [ $# != 2 ]; then
    echo "usage: tools/review-status.sh [--print] OWNER/REPOSITORY COMMIT" >&2
    exit 2
fi
repo=$1 sha=$2

pull=$(gh api --paginate "repos/$repo/pulls?state=open&per_page=100" \
    --jq ".[] | select(.head.sha == \"$sha\") | \"\(.number) \(.head.repo.full_name)\"" | sed -n 1p)
if [ -z "$pull" ]; then
    echo "no open pull request has $sha as its newest commit"
    exit 0
fi
number=${pull%% *} from=${pull#* }

# Whether a user may write to the repository.
writes() {
    case $(gh api "repos/$repo/collaborators/$1/permission" --jq .permission 2> /dev/null) in
    admin | write) return 0 ;;
    *) return 1 ;;
    esac
}

# The last word of each reviewer; a comment does not change it.
approved='' refused=''
while read -r state commit user; do
    [ -n "$user" ] && writes "$user" || continue
    case $state in
    CHANGES_REQUESTED) refused=$user ;;
    APPROVED) [ "$commit" = "$sha" ] && approved=$user ;;
    esac
done < <(gh api --paginate "repos/$repo/pulls/$number/reviews?per_page=100" \
    --jq '.[] | select(.user != null and .state != "COMMENTED" and .state != "PENDING")
        | "\(.state) \(.commit_id) \(.user.login)"' |
    awk '{ last[$3] = $0 } END { for (u in last) print last[u] }')

# The automatic review of this commit. A fork could name a job of its own so.
automatic=''
if [ "$from" = "$repo" ]; then
    automatic=$(gh api --paginate "repos/$repo/commits/$sha/check-runs?check_name=automatic%20review&per_page=100" \
        --jq '.check_runs[] | select(.app.slug == "github-actions") | "\(.completed_at) \(.conclusion)"' |
        grep -E ' (success|failure)$' | sort | sed -n '$s/.* //p' || true)
fi
# The last word set by hand.
hand=$(gh api "repos/$repo/commits/$sha/statuses?per_page=100" \
    --jq '[.[] | select(.context == "review" and .creator.type == "User")][0].state // ""')

if [ -n "$refused" ]; then
    state=failure text="$refused asks for changes"
elif [ -n "$approved" ]; then
    state=success text="Approved by $approved"
elif [ -n "$hand" ]; then
    echo "review of $sha: $hand, set by hand"
    exit 0
elif [ "$automatic" = success ]; then
    state=success text="The automatic review found nothing to repair"
elif [ "$automatic" = failure ]; then
    state=failure text="The automatic review: see its comment"
else
    state=pending text="Waiting for a review"
fi
echo "review of $sha (pull request $number): $state, $text"
[ $print = 1 ] && exit 0
gh api "repos/$repo/statuses/$sha" -f context=review -f state=$state \
    -f description="$text" -f target_url="https://github.com/$repo/pull/$number" --silent
