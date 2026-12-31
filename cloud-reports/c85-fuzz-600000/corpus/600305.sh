x=b
for i in 1 2 3; do
  if (( $# == 0 )); then
    {
      (
        set -m
        (
          (( n+=1 ))
          printf '<%s>\n' "84:$x"
          :
          exit "$?"
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
    } 2>out
    echo "fd:$?"
    cat out
  else
    echo "no:$x"
  fi
  if (( i > 1 )); then continue; fi
  x+=a
done
echo "end:$?:$x"
