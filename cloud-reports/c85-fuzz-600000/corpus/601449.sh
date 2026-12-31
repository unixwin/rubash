x=a
if (( $# == 0 )); then
  (
    (
      i=0
      while (( i < 2 )); do
        (( ++i ))
        if (( i == 2 )); then break; fi
        case "$x" in
          a|b?)
            printf '%s\0' "85:$x:$i:$j"
            [[ $x = a* ]]
          ;;
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
        echo "iter:$?:$i"
      done
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
else
  echo "no:$x"
fi
