x=by
[[ -n $x ]] && {
  outer() {
    local x=$1
    inner() {
      local v=$x
      i=0
      while (( i < 3 )); do
        (( ++i ))
        {
          printf '%s ' "73:$x:$1:$#"
          [[ $x = a* ]]
        } 2>&1 >out
        echo "fd:$?"
        cat out
        if (( i == 2 )); then break; fi
        :
      done
    }
    inner "$@"
    echo "fn:$?:$x"
  }
  outer a b
} || echo "fallback:$?"
