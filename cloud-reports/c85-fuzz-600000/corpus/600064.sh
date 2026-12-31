x=ab
trap 'echo "ERR:$?:$x" >&2' ERR
if ! false; then
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    for j in a b; do
      echo "iter:$?:$i"
      (
        set -m
        (
          (( n+=1 ))
          printf '<%s>\n' "77:$?:$x"
          [[ $x = a* ]]
          exit 3
        ) &
        wait
        echo "wait:$?"
      )
      if (( i > 1 )); then continue 2; fi
    done
  done
else
  echo "no:$x"
fi
trap - ERR
echo "end:$?:$x"
