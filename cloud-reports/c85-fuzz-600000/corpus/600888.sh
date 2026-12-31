x=b
case "$x" in
  [ab]*)
    (
      set -m
      (
        v=$(
          if [[ $x = a* ]]; then
            (( n+=1 ))
            printf '%s\n' "51:$x:$i:$j"
            (exit 3)
          else
            echo "no:$x"
          fi
        )
        echo "sub:$?:$v"
        exit "$?"
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
