x=ax
trap 'echo "RETURN:$?:$x" >&2' RETURN
{
  read -r v
  outer() {
    local x=$1
    inner() {
      local v=$x
      (
        (
          [[ $x = a* ]] && {
            x+=z
            printf '%s ' "25:$x:$i:$j"
            false
          } || echo "fallback:$?"
          exit 3
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    }
    inner "$x" next
    echo "fn:$?:$x"
  }
  outer "$x" b
} >out 2>&1 <<<"in-$x"
echo "fd:$?"
cat out
trap - RETURN
