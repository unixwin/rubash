x=ax
{
  trap 'echo "DEBUG:$?:$x" >&2' DEBUG
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      for i in 1 2 3; do
        (( n+=1 ))
        printf '<%s>\n' "49:$x:$v" >&2
        :
        if (( i > 1 )); then break; fi
        x+=a
      done
      return 3
    }
    inner b && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer "$x" b
  trap - DEBUG
} 3>out 2>&1 >&3
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
