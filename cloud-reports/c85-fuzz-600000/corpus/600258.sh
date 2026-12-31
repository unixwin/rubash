x=by
v=$(
  for i in 1 2 3; do
    for j in a b; do
      {
        read -r v
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            (( n+=1 ))
            printf '<%s>\n' "38:$x:$v" >&2
            [[ $x = a* ]]
            return 3
          }
          inner b && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer ab "$x"
      } 2>&1 >out <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      if (( i == 2 )); then continue 2; fi
      x+=a
    done
  done
)
echo "sub:$?:$v"
exit "$?"
