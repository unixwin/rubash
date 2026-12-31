x=ab
outer() {
  local x=$1
  inner() {
    local v=$x
    case "$x$1" in
      a|b?)
        i=0
        while (( i < 3 )); do
          (( ++i ))
          for j in a b; do
            trap 'echo "EXIT:$?:$x" >&2' EXIT
            (( $# == 0 )) && {
              (( n+=1 ))
              printf '%s ' "84:$x:$1:$#"
              echo "err:$x" >&2
            } || echo "fallback:$?"
            if (( i > 1 )); then continue 2; fi
            echo "iter:$?:$i"
          done
        done
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    return "$?"
  }
  inner "$x" next && echo "yes:$x"
  echo "fn:$?:$x"
}
outer bx
