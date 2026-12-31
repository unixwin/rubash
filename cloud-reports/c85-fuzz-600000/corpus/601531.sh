x=by
{
  read -r v
  v=$(
    case "$x$1" in
      a*)
        for i in 1 2 3; do
          for j in a b; do
            echo "iter:$?:$i"
            outer() {
              local x=$1
              inner() {
                local v=$x
                [[ $x = a* ]] && {
                  x+=z
                  printf '%s ' "38:$?:$x"
                  echo "err:$x" >&2
                } || echo "fallback:$?"
              }
              inner "$x" next && echo "yes:$x"
              echo "fn:$?:$x"
            }
            outer ab "$x"
            if (( i > 1 )); then continue 2; fi
          done
        done
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  )
  echo "sub:$?:$v"
} 2>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
