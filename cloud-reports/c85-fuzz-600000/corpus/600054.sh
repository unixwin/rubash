x=ab
if (( $# == 0 )); then
  (
    (
      {
        read -r v
        outer() {
          local x=$1
          inner() {
            local v=$x
            case "$x$1" in
              a|b?)
                (( n+=1 ))
                printf '%s\n' "7:$x:$i:$j" >&2
                (( n % 2 ))
              ;&
              b*|*a) echo "also:$?:$x" ;;&
              *) echo "other:$x" ;;
            esac
            return 0
          }
          inner "$x" next
          echo "fn:$?:$x"
        }
        outer bx
      } 2>&1 >out <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      exit 3
    ) &
    wait
    echo "wait:$?"
  )
else
  echo "no:$x"
fi
