x=a
trap 'echo "DEBUG:$?:$x"' DEBUG
for i in 1 2 3; do
  for j in a b; do
    x+=a
    (
      (
        {
          read -r v
          if [[ -n $x ]]; then
            x+=z
            printf '%s\0' "23:$?:$x"
            :
          else
            echo "no:$x"
          fi
        } 2>out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        exit "$?"
      ) &
      wait
      echo "wait:$?"
    )
    if (( i > 1 )); then continue 2; fi
  done
done
trap - DEBUG
exit "$?"
