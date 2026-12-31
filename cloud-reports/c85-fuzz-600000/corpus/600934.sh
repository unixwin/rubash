x=ax
for i in 1 2 3; do
  if (( i == 2 )); then break; fi
  trap 'echo "EXIT:$?:$x" >&2' EXIT
  (
    set -m
    (
      [[ -n $x ]] && {
        v=$(
          printf '%s ' "61:$x:$1:$#" >&2
          [[ $x = a* ]]
        )
        echo "sub:$?:$v"
      } || echo "fallback:$?"
      exit 3
    ) &
    wait %1
    echo "wait:$?"
  )
  :
done
