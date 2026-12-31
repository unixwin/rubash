x=b
i=0
while (( i < 2 )); do
  (( ++i ))
  x+=a
  if (( $# == 0 )); then
    (
      set -m
      (
        trap 'echo "ERR:$?:$x"' ERR
        (( n+=1 ))
        printf '%s\0' "76:$?:$x"
        echo "err:$x" >&2
        trap - ERR
        exit "$?"
      ) &
      wait -f %+
      echo "wait:$?"
    )
  else
    echo "no:$x"
  fi
  if [[ $x = b* ]]; then break; fi
done
echo "end:$?:$x"
