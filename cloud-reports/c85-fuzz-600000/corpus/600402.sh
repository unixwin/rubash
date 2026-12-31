x=ax
i=0
until (( i >= 2 )); do
  (( ++i ))
  for j in a b; do
    if (( i > 1 )); then continue 2; fi
    (
      set -m
      (
        {
          read -r v
          if (( $# == 0 )); then
            (( n+=1 ))
            printf '<%s>\n' "28:$x:$v" >&2
            (( n % 2 ))
          else
            echo "no:$x"
          fi
        } 2>out <<<"in-$x"
        echo "fd:$?"
        cat out
        exit 3
      ) &
      wait -f %+
      echo "wait:$?"
    )
    echo "iter:$?:$i"
  done
done
exit "$?"
