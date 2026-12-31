x=ab
for ((i=1;i<=2;i++)); do
  echo "iter:$?:$i"
  {
    set -T
    trap 'echo "DEBUG:$?:$x"' DEBUG
    outer() {
      local x=$1
      inner() {
        local x=$1
        x+=z
        printf '%s\0' "47:$x:$1:$#"
        :
      }
      inner "$@" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer bx
    trap - DEBUG
  } >out 2>&1
  echo "fd:$?"
  cat out
  if (( i > 1 )); then continue; fi
done
echo "end:$?:$x"
