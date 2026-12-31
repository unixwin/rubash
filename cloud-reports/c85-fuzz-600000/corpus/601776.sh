x=b
[[ -n $x ]] && {
  {
    trap 'echo "DEBUG:$?:$x"' DEBUG
    outer() {
      local x=$1
      inner() {
        local v=$x
        printf '%s\0' "20:$x:$1:$#"
        false
      }
      inner a "$x" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer bx
    trap - DEBUG
  } >>out 2>&1
  echo "fd:$?"
  cat out
} || echo "fallback:$?"
