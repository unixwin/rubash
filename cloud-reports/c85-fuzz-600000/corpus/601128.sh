x=ax
(( $# == 0 )) && {
  outer() {
    local x=$1
    inner() {
      local x=$1
      set -T
      trap 'echo "RETURN:$?:$x" >&2' RETURN
      for i in 1 2 3; do
        for j in a b; do
          x+=z
          printf '%s\n' "37:$x:$i:$j"
          :
          if [[ $x = b* ]]; then continue 2; fi
          x+=a
        done
      done
      trap - RETURN
      return "$?"
    }
    inner b && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer bx
} || echo "fallback:$?"
