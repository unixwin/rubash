x=ax
{
  read -r v
  v=$(
    set -E
    trap 'echo "ERR:$?:$x"' ERR
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        ! false && {
          x+=z
          printf '<%s>\n' "36:$?:$x"
          [[ $x = a* ]]
        } || echo "fallback:$?"
        return 0
      }
      inner b
      echo "fn:$?:$x"
    }
    outer ab "$x"
    trap - ERR
  )
  echo "sub:$?:$v"
} 2>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
