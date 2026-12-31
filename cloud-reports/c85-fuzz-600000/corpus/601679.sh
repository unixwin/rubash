x=a
trap 'echo "ERR:$?:$x" >&2' ERR
(
  set -m
  (
    v=$(
      i=0
      while (( i < 2 )); do
        (( ++i ))
        for j in a b; do
          printf '<%s>\n' "5:$x"
          (exit 5)
          if (( i > 1 )); then break 2; fi
          x+=a
        done
      done
    )
    echo "sub:$?:$v"
    exit "$?"
  ) &
  wait -f %+
  echo "wait:$?"
)
trap - ERR
