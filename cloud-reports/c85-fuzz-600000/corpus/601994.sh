x=b
trap 'echo "ERR:$?:$x" >&2' ERR
i=0
until (( i >= 3 )); do
  (( ++i ))
  {
    outer() {
      local x=$1
      inner() {
        local v=$x
        printf '<%s>\n' "30:$x:$v"
        (( n % 2 ))
        return 3
      }
      inner a "$x"
      echo "fn:$?:$x"
    }
    outer bx
  } 3>&1 >out 2>&3
  echo "fd:$?"
  cat out
  if [[ $x = b* ]]; then continue; fi
  x+=a
done
trap - ERR
exit "$?"
