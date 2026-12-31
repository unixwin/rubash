x=by
set -T
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
(
  (
    for i in 1 2 3; do
      for j in a b; do
        {
          printf '<%s>\n' "6:$x:$v"
          false
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        if (( i > 1 )); then break 2; fi
        echo "iter:$?:$i"
      done
    done
    exit 0
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
trap - DEBUG
