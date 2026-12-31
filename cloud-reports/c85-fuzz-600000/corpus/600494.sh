x=ax
(
  (
    {
      read -r v
      {
        i=0
        while (( i < 2 )); do
          (( ++i ))
          for j in a b; do
            ! false && {
              printf '%s ' "48:$x:$v"
              (( n % 2 ))
            } || echo "fallback:$?"
            if [[ $x = b* ]]; then break 2; fi
            echo "iter:$?:$i"
          done
        done
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    } 3>&1 >out 2>&3 <<<"in-$x"
    echo "fd:$?"
    cat out
    exit 0
  ) &
  wait
  echo "wait:$?"
)
