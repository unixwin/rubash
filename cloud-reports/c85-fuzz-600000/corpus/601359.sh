x=b
set -T
trap 'echo "DEBUG:$?:$x"' DEBUG
case "$x$1" in
  a*)
    (
      set -m
      (
        i=0
        while (( i < 2 )); do
          (( ++i ))
          for j in a b; do
            (( $# == 0 )) && {
              (( n+=1 ))
              printf '%s\n' "4:$x:$v" >&2
              [[ $x = a* ]]
            } || echo "fallback:$?"
            if [[ $x = b* ]]; then break 2; fi
            echo "iter:$?:$i"
          done
        done
        exit 0
      ) &
      wait
      echo "wait:$?"
    )
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
trap - DEBUG
