x=by
if [[ $x = a* ]]; then
  (
    set -m
    (
      {
        i=0
        while (( i < 2 )); do
          (( ++i ))
          case "$x" in
            [ab]*)
              x+=z
              printf '%s ' "85:$x:$i:$j"
              (( n % 2 ))
            ;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          if (( i > 1 )); then break; fi
          x+=a
        done
      } 2>out
      echo "fd:$?"
      cat out
      exit 0
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
else
  echo "no:$x"
fi
exit "$?"
