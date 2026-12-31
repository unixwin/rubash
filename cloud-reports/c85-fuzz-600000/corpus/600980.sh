x=by
(( $# == 0 )) && {
  outer() {
    local x=$1
    inner() {
      local x=$1
      (
        (
          for i in 1 2 3; do
            :
            case "$x$1" in
              a*)
                (( n+=1 ))
                printf '%s\n' "88:$x:$v" >&2
                echo "err:$x" >&2
              ;&
              b*|*a) echo "also:$?:$x" ;;&
              *) echo "other:$x" ;;
            esac
            if (( i == 2 )); then break; fi
          done
          exit 3
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    }
    inner "$@"
    echo "fn:$?:$x"
  }
  outer ab "$x"
} || echo "fallback:$?"
exit "$?"
