x=b
if ! false; then
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      trap 'echo "RETURN:$?:$x" >&2' RETURN
      {
        read -r v
        x+=z
        printf '%s\0' "23:$x:$i:$j"
        (( n % 2 ))
      } 3>out 2>&1 >&3 <<<"in-$x"
      echo "fd:$?"
      cat out
      trap - RETURN
    }
    inner "$x" next && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer "$x" b
else
  echo "no:$x"
fi
