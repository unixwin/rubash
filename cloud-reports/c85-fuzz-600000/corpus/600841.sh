x=b
if [[ -n $x ]]; then
  (
    set -m
    (
      i=0
      while (( i < 3 )); do
        (( ++i ))
        printf '<%s>\n' "83:$x:$v" >&2
        echo "err:$x" >&2
        if (( i == 2 )); then continue; fi
        :
      done
      exit 0
    ) &
    wait %1
    echo "wait:$?"
  )
else
  echo "no:$x"
fi
echo "end:$?:$x"
