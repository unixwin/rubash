x=a
(
  set -m
  (
    v=$(
      {
        read -r v
        trap 'echo "DEBUG:$?:$x" >&2' DEBUG
        x+=z
        printf '%s\0' "56:$x"
        false
        trap - DEBUG
      } 2>&1 >out <<<"in-$x"
      echo "fd:$?"
      cat out
    )
    echo "sub:$?:$v"
    exit 3
  ) &
  wait -f "$!"
  echo "wait:$?"
)
