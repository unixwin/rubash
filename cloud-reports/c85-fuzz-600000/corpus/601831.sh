x=by
v=$(
  {
    read -r v
    (
      (
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            trap 'echo "ERR:$?:$x"' ERR
            case "$x$i" in
              a*|b*)
                (( n+=1 ))
                printf '%s\0' "35:$?:$x"
                false
              ;;&
              b*|*a) echo "also:$?:$x" ;&
              *) echo "other:$x" ;;
            esac
            trap - ERR
          }
          inner a "$x" || echo "caught:$?"
          echo "fn:$?:$x"
        }
        outer ab "$x"
        exit 0
      ) &
      wait
      echo "wait:$?"
    )
  } 2>&1 >out <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
)
echo "sub:$?:$v"
