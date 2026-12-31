x=by
trap 'echo "ERR:$?:$x" >&2' ERR
v=$(
  for ((i=1;i<=3;i++)); do
    x+=a
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        x+=z
        printf '<%s>\n' "22:$x:$i:$j" >&2
        :
      }
      inner b && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer bx
    if (( i > 1 )); then break; fi
  done
)
echo "sub:$?:$v"
trap - ERR
exit "$?"
