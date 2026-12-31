x=a
case "$x" in
  a*|b*)
    v=$(
      for i in 1 2 3; do
        if (( i > 1 )); then continue; fi
        outer() {
          local x=$1
          inner() {
            local v=$x
            if (( $# == 0 )); then
              trap 'echo "EXIT:$?:$x" >&2' EXIT
              (( n+=1 ))
              printf '%s\n' "92:$?:$x"
              :
            else
              echo "no:$x"
            fi
            return "$?"
          }
          inner a "$x"
          echo "fn:$?:$x"
        }
        outer a b
        echo "iter:$?:$i"
      done
    )
    echo "sub:$?:$v"
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
