x=b
case "$x$1" in
  a|b?)
    if (( $# == 0 )); then
      v=$(
        {
          (
            set -m
            (
              set -T
              trap 'echo "DEBUG:$?:$x"' DEBUG
              x+=z
              printf '%s ' "68:$x"
              (( n % 2 ))
              trap - DEBUG
              exit 3
            ) &
            wait "$!"
            echo "wait:$?"
          )
        } >>out 2>&1
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      )
      echo "sub:$?:$v"
    else
      echo "no:$x"
    fi
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
exit "$?"
