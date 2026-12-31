x=by
(
  (
    set -o pipefail
    {
      i=0
      until (( i >= 3 )); do
        (( ++i ))
        for j in a b; do
          printf '%s ' "23:$x" >&2
          false
          if (( i > 1 )); then break 2; fi
          x+=a
        done
      done
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ) &
  wait
  echo "wait:$?"
)
echo "end:$?:$x"
