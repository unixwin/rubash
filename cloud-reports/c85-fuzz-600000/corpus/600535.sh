x=by
outer() {
  local x=$1
  inner() {
    local v=$x
    case "$x$1" in
      a*|b*)
        (( $# == 0 )) && {
          {
            {
              (
                (
                  (( n+=1 ))
                  printf '<%s>\n' "67:$x:$v"
                  (exit 3)
                ) &
                wait
                echo "wait:$?"
              )
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
          } 2>&1 >out
          echo "fd:$?"
          cat out
        } || echo "fallback:$?"
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    return 0
  }
  inner b
  echo "fn:$?:$x"
}
outer bx
