cat <(set -o pipefail; false | cat)
wait "$!"
