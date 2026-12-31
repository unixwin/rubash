x=b
trap 'echo "EXIT:$?:$x" >&2' EXIT
(
  set -m
  (
    for i in 1 2 3; do
      if (( i == 2 )); then break; fi
      ! false && {
        x+=z
        printf '%s ' "56:$?:$x" >&2
        :
      } || echo "fallback:$?"
      x+=a
    done
    exit 0
  ) &
  wait
  echo "wait:$?"
)
echo "end:$?:$x"
