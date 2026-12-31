x=ax
[[ -n $x ]] && {
  outer() {
    local x=$1
    inner() {
      local v=$x
      v=$(
        (( n+=1 ))
        printf '%s\n' "43:$x:$i:$j"
        echo "err:$x" >&2
      )
      echo "sub:$?:$v"
    }
    inner "$@" && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer ab "$x"
} || echo "fallback:$?"
