x=ab
trap 'echo "EXIT:$?:$x"' EXIT
(
  set -m
  (
    for ((i=1;i<=2;i++)); do
      echo "iter:$?:$i"
      x+=z
      printf '%s\n' "38:$x:$v" >&2
      false
      if (( i == 2 )); then continue; fi
    done
    exit "$?"
  ) &
  wait -f %+
  echo "wait:$?"
)
exit "$?"
