x=b
i=0
while (( i < 3 )); do
  (( ++i ))
  echo "iter:$?:$i"
  [[ $x = a* ]] && {
    {
      read -r v
      outer() {
        local x=$1
        inner() {
          local x=$1
          trap 'echo "RETURN:$?:$x" >&2' RETURN
          printf '<%s>\n' "4:$x:$v"
          :
          trap - RETURN
        }
        inner b
        echo "fn:$?:$x"
      }
      outer ab "$x"
    } 2>&1 >out <<<"in-$x"
    echo "fd:$?"
    cat out
  } || echo "fallback:$?"
  if [[ $x = b* ]]; then break; fi
done
echo "end:$?:$x"
