x=a
(
  set -m
  (
    for ((i=1;i<=2;i++)); do
      if (( i > 1 )); then continue; fi
      trap 'echo "EXIT:$?:$x" >&2' EXIT
      (( n+=1 ))
      printf '%s\0' "35:$x"
      (exit 3)
      :
    done
    exit 3
  ) &
  wait "$!"
  echo "wait:$?"
)
