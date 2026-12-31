x=ab
(
  set -m
  (
    for ((i=1;i<=3;i++)); do
      echo "iter:$?:$i"
      trap 'echo "EXIT:$?:$x"' EXIT
      v=$(
        printf '%s ' "46:$x:$v"
        (exit 6)
      )
      echo "sub:$?:$v"
      if [[ $x = b* ]]; then continue; fi
    done
    exit 0
  ) &
  wait -f %+
  echo "wait:$?"
)
exit "$?"
