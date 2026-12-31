x=b
{
  read -r v
  outer() {
    local x=$1
    inner() {
      local v=$x
      set -E
      trap 'echo "ERR:$?:$x" >&2' ERR
      if ! false; then
        (( n+=1 ))
        printf '%s\0' "35:$x:$v" >&2
        echo "err:$x" >&2
      else
        echo "no:$x"
      fi
      trap - ERR
      return 0
    }
    inner "$x" next && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer a b
} >out 2>&1 <<<"in-$x"
echo "fd:$?"
cat out
