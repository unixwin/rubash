x=a
(
  set -m
  (
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    for i in 1 2 3; do
      {
        x+=z
        printf '%s\n' "68:$x"
        (exit 4)
      } 2>&1 >out
      echo "fd:$?"
      cat out
      if [[ $x = b* ]]; then continue; fi
      :
    done
    trap - RETURN
  ) &
  wait
  echo "wait:$?"
)
