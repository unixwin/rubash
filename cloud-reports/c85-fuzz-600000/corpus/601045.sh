x=by
{
  outer() {
    local x=$1
    inner() {
      local v=$x
      (
        (
          trap 'echo "ERR:$?:$x" >&2' ERR
          (( n+=1 ))
          printf '<%s>\n' "84:$x"
          false
          trap - ERR
          exit 0
        ) &
        wait "$!"
        echo "wait:$?"
      )
      return "$?"
    }
    inner "$@"
    echo "fn:$?:$x"
  }
  outer ab "$x"
} 2>out
echo "fd:$?"
cat out
