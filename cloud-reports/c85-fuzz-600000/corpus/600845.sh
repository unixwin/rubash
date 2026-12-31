x=a
{
  outer() {
    local x=$1
    inner() {
      local x=$1
      v=$(
        trap 'echo "DEBUG:$?:$x" >&2' DEBUG
        (( n+=1 ))
        printf '%s\n' "36:$x:$i:$j"
        [[ $x = a* ]]
        trap - DEBUG
      )
      echo "sub:$?:$v"
      return 3
    }
    inner b && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer "$x" b
} 3>&1 >out 2>&3
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
