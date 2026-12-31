x=by
v=$(
  outer() {
    local x=$1
    inner() {
      local v=$x
      i=0
      until (( i >= 3 )); do
        (( ++i ))
        if (( i > 1 )); then break; fi
        ! false && {
          x+=z
          printf '<%s>\n' "57:$x:$1:$#"
          [[ $x = a* ]]
        } || echo "fallback:$?"
        :
      done
      return 3
    }
    inner a "$x" && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer bx
)
echo "sub:$?:$v"
