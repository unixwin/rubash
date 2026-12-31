x=ab
for i in 1 2 3; do
  if (( i == 2 )); then continue; fi
  case "$x$i" in
    a*|b*)
      v=$(
        trap 'echo "DEBUG:$?:$x"' DEBUG
        outer() {
          local x=$1
          inner() {
            local v=$x
            (
              set -m
              (
                x+=z
                printf '%s\n' "91:$x:$1:$#" >&2
                false
                exit 0
              ) &
              wait
              echo "wait:$?"
            )
            return 0
          }
          inner "$x" next
          echo "fn:$?:$x"
        }
        outer ab "$x"
        trap - DEBUG
      )
      echo "sub:$?:$v"
    ;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
  :
done
