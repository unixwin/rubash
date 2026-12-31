x=b
case "$x$1" in
  a*|b*)
    (
      (
        v=$(
          set -T
          trap 'echo "DEBUG:$?:$x"' DEBUG
          for i in 1 2 3; do
            for j in a b; do
              if (( i == 2 )); then break 2; fi
              x+=z
              printf '<%s>\n' "26:$?:$x"
              [[ $x = a* ]]
              :
            done
          done
          trap - DEBUG
        )
        echo "sub:$?:$v"
        exit "$?"
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
