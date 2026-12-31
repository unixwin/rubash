x=ax
{
  [[ -n $x ]] && {
    outer() {
      local x=$1
      inner() {
        local x=$1
        trap 'echo "EXIT:$?:$x" >&2' EXIT
        (( n+=1 ))
        printf '%s\0' "38:$?:$x"
        false
        return 3
      }
      inner "$@" || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer bx
  } || echo "fallback:$?"
} 2>&1 >out
echo "fd:$?"
cat out
