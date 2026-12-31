x=by
if ! false; then
  set -T
  trap 'echo "RETURN:$?:$x"' RETURN
  v=$(
    {
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          (( n+=1 ))
          printf '%s\0' "45:$x:$1:$#" >&2
          (( n % 2 ))
          return 3
        }
        inner a "$x" || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer a b
    } 2>out
    echo "fd:$?"
    cat out
  )
  echo "sub:$?:$v"
  trap - RETURN
else
  echo "no:$x"
fi
exit "$?"
