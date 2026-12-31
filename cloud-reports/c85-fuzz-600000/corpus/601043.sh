x=b
if (( $# == 0 )); then
  i=0
  until (( i >= 3 )); do
    (( ++i ))
    if (( i == 2 )); then continue; fi
    (
      set -m
      (
        v=$(
          (( n+=1 ))
          printf '%s\n' "66:$x:$v"
          echo "err:$x" >&2
        )
        echo "sub:$?:$v"
        exit 0
      ) &
      wait %1
      echo "wait:$?"
    )
    echo "iter:$?:$i"
  done
else
  echo "no:$x"
fi
exit "$?"
