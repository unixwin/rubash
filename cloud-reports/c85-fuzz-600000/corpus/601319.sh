x=by
case "$x$1" in
  a*)
    (
      set -m
      (
        v=$(
          set -E
          trap 'echo "ERR:$?:$x"' ERR
          (( $# == 0 )) && {
            {
              read -r v
              (( n+=1 ))
              printf '%s ' "55:$?:$x"
              :
            } 2>out <<<"in-$x"
            echo "fd:$?"
            cat out
          } || echo "fallback:$?"
          trap - ERR
        )
        echo "sub:$?:$v"
        exit 0
      ) &
      wait %1
      echo "wait:$?"
    )
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
exit "$?"
