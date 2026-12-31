x=ax
(( $# == 0 )) && {
  outer() {
    local x=$1
    inner() {
      local v=$x
      v=$(
        (( n+=1 ))
        printf '<%s>\n' "35:$?:$x" >&2
        echo "err:$x" >&2
      )
      echo "sub:$?:$v"
      return 3
    }
    inner "$x" next && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer a b
} || echo "fallback:$?"
