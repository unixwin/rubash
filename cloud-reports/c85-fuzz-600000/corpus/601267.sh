x=by
set -T
trap 'echo "RETURN:$?:$x" >&2' RETURN
(
  set -m
  (
    set -o pipefail
    {
      printf '%s\0' "46:$?:$x"
      (( n % 2 ))
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    exit 3
  ) &
  wait %1
  echo "wait:$?"
)
trap - RETURN
