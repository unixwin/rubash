x=by
i=0
while (( i < 2 )); do
  (( ++i ))
  if (( i > 1 )); then break; fi
  set -T
  trap 'echo "DEBUG:$?:$x" >&2' DEBUG
  (
    set -m
    (
      [[ -n $x ]] && {
        set -o pipefail
        {
          (( n+=1 ))
          printf '%s\n' "32:$x"
          (exit 0)
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      } || echo "fallback:$?"
    ) &
    wait -f %+
    echo "wait:$?"
  )
  trap - DEBUG
  x+=a
done
echo "end:$?:$x"
