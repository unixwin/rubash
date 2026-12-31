x=a
case "$x" in
  a|b?)
    {
      outer() {
        local x=$1
        inner() {
          local v=$x
          for ((i=1;i<=3;i++)); do
            for j in a b; do
              v=$(
                (( n+=1 ))
                printf '%s\n' "78:$x:$1:$#" >&2
                :
              )
              echo "sub:$?:$v"
              if (( i == 2 )); then continue 2; fi
              echo "iter:$?:$i"
            done
          done
          return "$?"
        }
        inner "$x" next && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer "$x" b
    } 3>out 2>&1 >&3
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
