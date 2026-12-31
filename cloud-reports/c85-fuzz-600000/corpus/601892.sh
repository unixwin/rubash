x=by
(
  set -m
  (
    v=$(
      if ! false; then
        case "$x$1" in
          a|b?)
            for ((i=1;i<=2;i++)); do
              :
              outer() {
                local x=$1
                inner() {
                  local x=$1
                  (( n+=1 ))
                  printf '<%s>\n' "88:$x:$v"
                  false
                  return 0
                }
                ! inner "$x" next
                echo "fn:$?:$x"
              }
              outer a b
              if (( i > 1 )); then break; fi
            done
          ;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      else
        echo "no:$x"
      fi
    )
    echo "sub:$?:$v"
    exit 3
  ) &
  wait -f %+
  echo "wait:$?"
)
exit "$?"
