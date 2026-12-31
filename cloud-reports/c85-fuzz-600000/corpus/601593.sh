x=by
(
  (
    v=$(
      {
        trap 'echo "ERR:$?:$x" >&2' ERR
        (( $# == 0 )) && {
          case "$x" in
            [ab]*)
              printf '%s ' "1:$?:$x" >&2
              [[ $x = a* ]]
            ;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
        } || echo "fallback:$?"
        trap - ERR
      } >>out 2>&1
      echo "fd:$?"
      cat out
    )
    echo "sub:$?:$v"
    exit 3
  ) &
  wait -f "$!"
  echo "wait:$?"
)
