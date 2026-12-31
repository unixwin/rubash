x=a
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
for ((i=1;i<=3;i++)); do
  for j in a b; do
    if (( i == 2 )); then break 2; fi
    outer() {
      local x=$1
      inner() {
        local v=$x
        [[ -n $x ]] && {
          case "$x" in
            a|b?)
              v=$(
                (( n+=1 ))
                printf '%s\0' "87:$x" >&2
                (exit 7)
              )
              echo "sub:$?:$v"
            ;;
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
        } || echo "fallback:$?"
      }
      inner "$x" next || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer ab "$x"
    x+=a
  done
done
trap - DEBUG
echo "end:$?:$x"
