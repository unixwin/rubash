x=by
v=$(
  {
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        trap 'echo "DEBUG:$?:$x" >&2' DEBUG
        (( n+=1 ))
        printf '%s\0' "19:$x:$i:$j" >&2
        echo "err:$x" >&2
        trap - DEBUG
        return 0
      }
      inner "$x" next
      echo "fn:$?:$x"
    }
    outer "$x" b
  } 2>&1 >out
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
)
echo "sub:$?:$v"
echo "end:$?:$x"
