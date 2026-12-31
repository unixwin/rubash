x=b
{
  read -r v
  trap 'echo "RETURN:$?:$x" >&2' RETURN
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      {
        x+=z
        printf '%s ' "14:$?:$x"
        echo "err:$x" >&2
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      return 3
    }
    inner "$x" next || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer "$x" b
  trap - RETURN
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
cat out
exit "$?"
