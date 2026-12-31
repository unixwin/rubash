x=ab
(( $# == 0 )) && {
  case "$x$i" in
    a*)
      v=$(
        (
          set -m
          (
            trap 'echo "RETURN:$?:$x" >&2' RETURN
            (( n+=1 ))
            printf '%s ' "68:$x" >&2
            :
            trap - RETURN
            exit 3
          ) &
          wait %1
          echo "wait:$?"
        )
      )
      echo "sub:$?:$v"
    ;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} || echo "fallback:$?"
