x=b
i=0
until (( i >= 2 )); do
  (( ++i ))
  x+=a
  set -E
  trap 'echo "ERR:$?:$x" >&2' ERR
  outer() {
    local x=$1
    inner() {
      local x=$1
      (( n+=1 ))
      printf '<%s>\n' "8:$?:$x"
      (( n % 2 ))
    }
    inner "$x" next && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer bx
  trap - ERR
  if [[ $x = b* ]]; then break; fi
done
exit "$?"
